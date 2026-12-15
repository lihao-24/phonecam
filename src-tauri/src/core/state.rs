use super::{
    adb,
    audio_engine::AudioEngine,
    config::Config,
    device,
    dsp::Controls,
    tools,
    video_engine::{self, Stats},
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    process::{Child, Stdio},
    sync::{
        atomic::{
            AtomicBool,
            Ordering::{Relaxed, SeqCst},
        },
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter};
#[derive(Serialize, Deserialize, Copy, Clone, Debug, PartialEq)]
pub enum Mode {
    MicOnly,
    VideoOnly,
    Both,
}
#[derive(Serialize, Clone)]
pub struct Snapshot {
    pub phase: &'static str,
    pub session_id: String,
    pub mode: Option<Mode>,
    pub revision: u64,
    pub video_state: &'static str,
    pub audio_state: &'static str,
    pub muted: bool,
    pub video_stats: Option<Stats>,
    pub error_code: String,
    pub error_message: String,
}
impl Snapshot {
    fn commit(&mut self, ctl: &Controls, id: &str) -> bool {
        if self.phase != "Starting"
            || self.session_id != id
            || ctl.cancelled.load(SeqCst)
            || ctl.failed.load(SeqCst)
            || ctl.video_ended.load(SeqCst)
            || !ctl.audio_ready.load(SeqCst)
            || !ctl.video_ready.load(SeqCst)
        {
            return false;
        }
        self.phase = "Running";
        if self.mode != Some(Mode::MicOnly) {
            self.video_state = "Running";
        }
        if self.mode != Some(Mode::VideoOnly) {
            self.audio_state = "Running";
            ctl.hold.store(false, SeqCst);
        }
        self.muted = ctl.muted();
        true
    }
    fn new(mode: Option<Mode>) -> Self {
        Self {
            phase: "Idle",
            session_id: uuid::Uuid::new_v4().simple().to_string(),
            mode,
            revision: 0,
            video_state: "Inactive",
            audio_state: "Inactive",
            muted: false,
            video_stats: None,
            error_code: String::new(),
            error_message: String::new(),
        }
    }
}
struct State {
    generation: u64,
    snap: Snapshot,
    cfg: Config,
    ctl: Arc<Controls>,
    maintenance: bool,
}
enum Job {
    Change(u64, Option<Mode>, Box<Config>, Arc<Controls>, String),
    Screen(String),
    Save(Box<Config>),
    Recover(Vec<String>),
    Quit,
}
pub struct SessionManager {
    inner: Mutex<State>,
    cameras: Mutex<std::collections::HashMap<String, Vec<String>>>,
    tx: mpsc::Sender<Job>,
    app: AppHandle,
    dir: PathBuf,
    pub visible: AtomicBool,
    pub exiting: AtomicBool,
    done: Mutex<Option<mpsc::Receiver<()>>>,
}
impl SessionManager {
    pub fn init(app: AppHandle, dir: PathBuf) -> Result<Arc<Self>> {
        let cfg = Config::load(&dir)?;
        let (tx, rx) = mpsc::channel();
        let (end, done) = mpsc::channel();
        let s = Arc::new(Self {
            cameras: Mutex::default(),
            inner: Mutex::new(State {
                generation: 0,
                snap: Snapshot::new(None),
                cfg,
                ctl: Arc::default(),
                maintenance: false,
            }),
            tx,
            app,
            dir,
            visible: AtomicBool::new(true),
            exiting: AtomicBool::new(false),
            done: Mutex::new(Some(done)),
        });
        let t = s.clone();
        thread::spawn(move || {
            t.worker(rx);
            let _ = end.send(());
        });
        let t = s.clone();
        thread::spawn(move || {
            while !t.exiting.load(SeqCst) {
                if let Ok(list) = device::list() {
                    let _ = t.app.emit("devices-updated", &list);
                    if t.dir.join("pending_cleanup").is_dir() {
                        let _ = t.tx.send(Job::Recover(
                            list.into_iter()
                                .filter(|d| d.status == "device")
                                .map(|d| d.serial)
                                .collect(),
                        ));
                    }
                }
                thread::sleep(Duration::from_secs(if t.snapshot().phase == "Idle" {
                    4
                } else {
                    8
                }));
            }
        });
        Ok(s)
    }
    pub fn log(&self, message: &str) {
        let _=self.app.emit("app-log",serde_json::json!({"ts":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()as u64,"level":"info","message":message}));
    }
    pub fn config(&self) -> Config {
        self.inner.lock().unwrap().cfg.clone()
    }
    pub fn save(&self, c: Config) -> Result<Config> {
        c.validate()?;
        let mut s = self.inner.lock().unwrap();
        s.cfg = c.clone();
        self.tx.send(Job::Save(Box::new(c.clone())))?;
        Ok(c)
    }
    pub fn snapshot(&self) -> Snapshot {
        self.inner.lock().unwrap().snap.clone()
    }
    fn publish(&self, snap: Snapshot) -> Snapshot {
        let _ = self.app.emit("session-state-changed", &snap);
        snap
    }
    fn check(&self, g: u64) -> Result<()> {
        ensure!(
            self.inner.lock().unwrap().generation == g && !self.exiting.load(SeqCst),
            "CANCELLED"
        );
        Ok(())
    }
    fn update(&self, g: u64, change: impl FnOnce(&mut Snapshot)) {
        let snap = {
            let mut s = self.inner.lock().unwrap();
            if s.generation != g || self.exiting.load(SeqCst) {
                return;
            }
            change(&mut s.snap);
            s.snap.revision += 1;
            s.snap.clone()
        };
        self.publish(snap);
    }
    pub fn change(&self, mode: Option<Mode>, serial: String) -> Result<Snapshot> {
        let mut s = self.inner.lock().unwrap();
        ensure!(
            !s.maintenance && !self.exiting.load(SeqCst),
            "请等待设备操作完成"
        );
        ensure!(mode.is_none() || !serial.is_empty(), "请先在主窗口选择设备");
        s.ctl.cancelled.store(true, SeqCst);
        s.ctl.hold.store(true, SeqCst);
        s.generation += 1;
        let mut cfg = s.cfg.clone();
        cfg.serial = serial;
        let mut snap = Snapshot::new(mode);
        snap.revision = s.snap.revision + 1;
        snap.phase = if mode.is_some() {
            "Starting"
        } else {
            "Stopping"
        };
        if matches!(mode, Some(Mode::Both | Mode::MicOnly)) {
            snap.audio_state = "Starting"
        }
        if matches!(mode, Some(Mode::Both | Mode::VideoOnly)) {
            snap.video_state = "Starting"
        }
        s.ctl = Arc::default();
        s.ctl.hold.store(true, SeqCst);
        s.ctl.set(cfg.muted, cfg.gain, cfg.noise_gate_db);
        snap.muted = true;
        s.snap = snap.clone();
        self.tx.send(Job::Change(
            s.generation,
            mode,
            Box::new(cfg),
            s.ctl.clone(),
            snap.session_id.clone(),
        ))?;
        drop(s);
        Ok(self.publish(snap))
    }
    pub fn controls(&self, mute: bool, gain: f32, gate: f32) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        let mut c = s.cfg.clone();
        c.muted = mute;
        c.gain = gain;
        c.noise_gate_db = gate;
        c.validate()?;
        s.cfg = c.clone();
        s.ctl.set(mute, gain, gate);
        s.snap.muted = s.ctl.muted();
        s.snap.revision += 1;
        let snap = s.snap.clone();
        self.tx.send(Job::Save(Box::new(c)))?;
        drop(s);
        self.publish(snap);
        Ok(())
    }
    pub fn cameras(&self, serial: &str) -> Result<Vec<String>> {
        let mut cache = self.cameras.lock().unwrap();
        if let Some(c) = cache.get(serial) {
            return Ok(c.clone());
        }
        let g = {
            let s = self.inner.lock().unwrap();
            ensure!(matches!(s.snap.phase, "Idle" | "Error"), "请先停止会话");
            s.generation
        };
        let list = device::cameras(&self.dir, serial, &|| self.check(g))?;
        cache.insert(serial.into(), list.clone());
        Ok(list)
    }
    pub fn maintenance<T>(&self, op: impl FnOnce() -> Result<T>) -> Result<T> {
        {
            let mut s = self.inner.lock().unwrap();
            ensure!(s.snap.phase == "Idle" && !s.maintenance, "请先停止会话");
            s.maintenance = true;
        }
        let r = op();
        self.inner.lock().unwrap().maintenance = false;
        r
    }
    pub fn screen(&self, serial: String) -> Result<()> {
        ensure!(!serial.is_empty(), "未选择设备");
        self.tx.send(Job::Screen(serial))?;
        Ok(())
    }
    pub fn shutdown_all(&self) {
        if self.exiting.swap(true, SeqCst) {
            return;
        }
        let ctl = self.inner.lock().unwrap().ctl.clone();
        ctl.hold.store(true, SeqCst);
        ctl.cancelled.store(true, SeqCst);
        let _ = self.tx.send(Job::Quit);
        let rx = self.done.lock().unwrap().take();
        if let Some(rx) = rx {
            let _ = rx.recv();
        }
    }
    fn worker(&self, rx: mpsc::Receiver<Job>) {
        let mut active: Option<Session> = None;
        let mut control: Option<Child> = None;
        let mut last = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Job::Quit) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Job::Save(c)) => {
                    if c.save(&self.dir).is_err() {
                        self.log("配置写入失败，请检查数据目录权限")
                    }
                }
                Ok(Job::Recover(online)) => {
                    if active.is_none() {
                        if let Ok(mut cache) = self.cameras.try_lock() {
                            cache.retain(|serial, _| online.contains(serial));
                            adb::recover(&self.dir, &online);
                        }
                    }
                }
                Ok(Job::Screen(serial)) => {
                    if let Some(mut ch) = control.take() {
                        tools::terminate(&mut ch)
                    }
                    let spawn = || -> Result<Child> {
                        Ok(tools::Scrcpy::discover()?
                            .cmd(&serial)?
                            .args(["--no-audio", "--window-title=PhoneCam Control"])
                            .stderr(Stdio::null())
                            .stdout(Stdio::null())
                            .spawn()?)
                    };
                    match spawn() {
                        Ok(ch) => control = Some(ch),
                        Err(e) => self.log(&e.to_string()),
                    }
                }
                Ok(Job::Change(g, mode, c, ctl, id)) => {
                    drop(active.take());
                    if self.check(g).is_err() {
                        continue;
                    }
                    let Some(mode) = mode else {
                        if let Some(mut ch) = control.take() {
                            tools::terminate(&mut ch)
                        }
                        self.update(g, |s| s.phase = "Idle");
                        self.log("会话已停止");
                        continue;
                    };
                    self.log("正在建立设备连接");
                    drop(self.cameras.lock().unwrap());
                    if self.check(g).is_ok() {
                        active = Some(Session::start(g, mode, *c, ctl, id, self.dir.clone()));
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if let Some(s) = active.as_mut() {
                if last.elapsed() >= Duration::from_millis(40) {
                    last = Instant::now();
                    if self.visible.load(Relaxed) && s.mode != Mode::VideoOnly {
                        let _ = self.app.emit("audio-level", s.ctl.level());
                    }
                    if let Some(e) = s.error() {
                        let g = s.g;
                        s.cancel();
                        self.update(g, |s| {
                            s.phase = "Stopping";
                            s.muted = true;
                        });
                        drop(active.take());
                        self.fail(g, e);
                    } else if s.ctl.audio_ready.load(SeqCst) && s.ctl.video_ready.load(SeqCst) {
                        let stats = s.stats.lock().unwrap().take();
                        if !s.running || stats.is_some() {
                            self.update(s.g, |snap| {
                                if !s.running {
                                    s.running = snap.commit(&s.ctl, &s.id);
                                }
                                if let Some(v) = stats {
                                    if s.running {
                                        snap.video_state = v.state();
                                        snap.video_stats = Some(v);
                                    }
                                }
                            });
                        }
                    }
                }
            }
            if control
                .as_mut()
                .is_some_and(|c| c.try_wait().ok().flatten().is_some())
            {
                control.take();
            }
        }
        drop(active);
        if let Some(mut ch) = control {
            tools::terminate(&mut ch)
        }
    }
    fn fail(&self, g: u64, error: String) {
        if self.check(g).is_err() {
            return;
        }
        self.log(&error);
        self.update(g, |s| {
            s.phase = "Error";
            s.audio_state = "Inactive";
            s.video_state = "Inactive";
            s.muted = true;
            s.video_stats = None;
            s.error_code = error
                .split_whitespace()
                .next()
                .unwrap_or("SESSION_FAILED")
                .to_owned();
            s.error_message = error;
        })
    }
}
struct Session {
    g: u64,
    id: String,
    mode: Mode,
    ctl: Arc<Controls>,
    tasks: Vec<thread::JoinHandle<()>>,
    failures: mpsc::Receiver<String>,
    stats: Arc<Mutex<Option<Stats>>>,
    start: Instant,
    running: bool,
}
impl Session {
    fn start(g: u64, mode: Mode, c: Config, ctl: Arc<Controls>, id: String, dir: PathBuf) -> Self {
        let (tx, failures) = mpsc::channel();
        let stats = Arc::new(Mutex::new(None));
        let mut tasks = vec![];
        ctl.audio_ready.store(mode == Mode::VideoOnly, SeqCst);
        ctl.video_ready.store(mode == Mode::MicOnly, SeqCst);
        for audio in [true, false] {
            if (audio && mode == Mode::VideoOnly) || (!audio && mode == Mode::MicOnly) {
                continue;
            }
            let ctl = ctl.clone();
            let tx = tx.clone();
            let stats = stats.clone();
            let c = c.clone();
            let dir = dir.clone();
            tasks.push(thread::spawn(move || {
                let check = || {
                    ensure!(!ctl.cancelled.load(SeqCst), "CANCELLED");
                    ensure!(!ctl.failed.load(SeqCst), "AUDIO_DISCONNECTED");
                    Ok(())
                };
                let run = || -> Result<()> {
                    if audio {
                        let _engine = AudioEngine::start(&dir, &c, ctl.clone(), &check)?;
                        loop {
                            check()?;
                            thread::sleep(Duration::from_millis(20));
                        }
                    } else {
                        video_engine::run(&dir, &c, &ctl, &stats, &check)
                    }
                };
                let result = run();
                if !ctl.cancelled.load(SeqCst) {
                    ctl.hold.store(true, SeqCst);
                    let msg = result
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "VIDEO_DISCONNECTED".into());
                    let _ = tx.send(msg);
                }
            }));
        }
        Self {
            g,
            id,
            mode,
            ctl,
            tasks,
            failures,
            stats,
            start: Instant::now(),
            running: false,
        }
    }
    fn error(&self) -> Option<String> {
        if let Ok(e) = self.failures.try_recv() {
            return Some(e);
        }
        if self.ctl.failed.load(SeqCst) {
            return Some("AUDIO_DISCONNECTED".into());
        }
        if !self.running && self.start.elapsed() > Duration::from_secs(35) {
            return Some("REMOTE_START_FAILED".into());
        }
        if self.tasks.iter().any(|t| t.is_finished()) {
            return Some(
                self.failures
                    .try_recv()
                    .unwrap_or_else(|_| "SESSION_FAILED".into()),
            );
        }
        None
    }
    fn cancel(&self) {
        self.ctl.hold.store(true, SeqCst);
        self.ctl.cancelled.store(true, SeqCst);
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.cancel();
        for t in self.tasks.drain(..) {
            let _ = t.join();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_commits_only_after_audio_and_first_video_ack() {
        for reverse in [true, false] {
            let ctl = Controls::default();
            ctl.hold.store(true, SeqCst);
            let mut snap = Snapshot::new(Some(Mode::Both));
            snap.phase = "Starting";
            let id = snap.session_id.clone();
            ctl.audio_ready.store(reverse, SeqCst);
            ctl.video_ready.store(!reverse, SeqCst);
            assert!(!snap.commit(&ctl, &id));
            assert!(ctl.muted());
            ctl.audio_ready.store(true, SeqCst);
            ctl.video_ready.store(true, SeqCst);
            assert!(!snap.commit(&ctl, "old"));
            assert!(ctl.muted());
            ctl.set(reverse, 1., -60.);
            assert!(snap.commit(&ctl, &id));
            assert_eq!(snap.muted, reverse);
            assert_eq!((snap.video_state, snap.audio_state), ("Running", "Running"));
        }
    }
    #[test]
    fn cancellation_or_failure_never_unmutes() {
        let ctl = Controls::default();
        ctl.hold.store(true, SeqCst);
        let mut snap = Snapshot::new(Some(Mode::Both));
        snap.phase = "Starting";
        let id = snap.session_id.clone();
        ctl.audio_ready.store(true, SeqCst);
        ctl.video_ready.store(true, SeqCst);
        ctl.cancelled.store(true, SeqCst);
        assert!(!snap.commit(&ctl, &id));
        ctl.cancelled.store(false, SeqCst);
        ctl.failed.store(true, SeqCst);
        assert!(!snap.commit(&ctl, &id));
        ctl.failed.store(false, SeqCst);
        ctl.video_ended.store(true, SeqCst);
        assert!(!snap.commit(&ctl, &id));
        // Even a concurrent late readiness store cannot override a terminal failure.
        ctl.hold.store(false, SeqCst);
        assert!(ctl.muted());
    }
}
