use super::{
    adb, audio_engine::AudioEngine, config::Config, device, dsp::Controls, tools,
    video_engine::VideoEngine,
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
    pub obs_source_size: Option<[u64; 2]>,
    pub error_code: String,
    pub error_message: String,
}
impl Snapshot {
    fn started(&mut self, ctl: &Controls, size: Option<[u64; 2]>) {
        // Only initialization and teardown hold the audio output. OBS confirmation is video-only.
        self.phase = "Running";
        self.obs_source_size = size;
        if self.mode != Some(Mode::MicOnly) {
            self.video_state = if size.is_some() {
                "Running"
            } else {
                "ManualActionRequired"
            };
        }
        ctl.hold.store(false, SeqCst);
        self.muted = ctl.muted();
    }

    fn confirm_video(&mut self, id: &str) -> Result<()> {
        ensure!(
            self.session_id == id
                && self.phase == "Running"
                && self.video_state == "ManualActionRequired",
            "会话已变化"
        );
        self.video_state = "Running";
        Ok(())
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
            obs_source_size: None,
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
    pub fn confirm(&self, id: String) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.snap.confirm_video(&id)?;
        s.snap.revision += 1;
        let snap = s.snap.clone();
        drop(s);
        self.publish(snap);
        Ok(())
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
        self.inner.lock().unwrap().ctl.hold.store(true, SeqCst);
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
                        adb::recover(&self.dir, &online)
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
                    match self.start(g, mode, &c, ctl, id) {
                        Ok(session) => active = Some(session),
                        Err(e) => self.fail(g, e.to_string()),
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if let Some(s) = active.as_mut() {
                if last.elapsed() >= Duration::from_millis(50) {
                    last = Instant::now();
                    if let Some(a) = &s.audio {
                        if self.visible.load(Relaxed) {
                            let _ = self.app.emit("audio-level", a.ctl.level());
                        }
                    }
                    if s.audio.as_ref().is_some_and(|a| a.ctl.failed.load(Relaxed))
                        || s.video.as_mut().is_some_and(|v| !v.healthy())
                    {
                        let g = s.g;
                        if let Some(a) = &s.audio {
                            a.ctl.hold.store(true, SeqCst);
                        }
                        self.update(g, |s| {
                            s.phase = "Stopping";
                            s.muted = true;
                        });
                        drop(active.take());
                        self.fail(g, "音视频连接已中断，会话已停止".into());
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
            s.error_code = if error.starts_with("OBS_") {
                error.clone()
            } else {
                "SESSION_FAILED".into()
            };
            s.error_message = error;
        })
    }
    fn start(
        &self,
        g: u64,
        mode: Mode,
        c: &Config,
        ctl: Arc<Controls>,
        id: String,
    ) -> Result<Session> {
        let check = || {
            self.check(g)?;
            ensure!(!ctl.failed.load(Relaxed), "音频已断开");
            Ok(())
        };
        let mut session = Session {
            g,
            audio: None,
            video: None,
        };
        if mode != Mode::VideoOnly {
            session.audio = Some(AudioEngine::start(&self.dir, c, ctl.clone(), &check)?);
            check()?;
            self.update(g, |s| s.audio_state = "Running");
        }
        let mut manual = false;
        let mut size = None;
        if mode != Mode::MicOnly {
            let v = VideoEngine::start(&self.dir, c, &id, &check)?;
            size = v.obs.as_ref().and_then(|o| o.size);
            manual = size.is_none();
            session.video = Some(v);
        }
        check()?;
        ensure!(!ctl.failed.load(Relaxed), "音频已断开");
        self.update(g, |s| s.started(&ctl, size));
        if c.obs_tray && size.is_some() && self.check(g).is_ok() {
            crate::show(&self.app);
        }
        self.log(if manual {
            "视频待确认，请在 OBS 中核实画面并启动虚拟摄像机"
        } else {
            "会话已启动"
        });
        Ok(session)
    }
}
struct Session {
    g: u64,
    audio: Option<AudioEngine>,
    video: Option<VideoEngine>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_video_does_not_gate_audio_or_change_mute_preference() {
        for muted in [false, true] {
            let ctl = Controls::default();
            ctl.hold.store(true, SeqCst);
            ctl.set(muted, 1., -60.);
            assert!(ctl.muted());
            let mut snap = Snapshot::new(Some(Mode::Both));
            snap.audio_state = "Running";
            snap.started(&ctl, None);
            assert_eq!(snap.video_state, "ManualActionRequired");
            assert_eq!(snap.audio_state, "Running");
            assert_eq!(snap.muted, muted);
            assert_eq!(ctl.muted(), muted);
            ctl.set(!muted, 1., -60.);
            snap.muted = ctl.muted();
            assert!(snap.confirm_video("stale").is_err());
            snap.confirm_video(&snap.session_id.clone()).unwrap();
            assert_eq!(snap.video_state, "Running");
            assert_eq!(snap.muted, !muted);
            assert_eq!(ctl.muted(), !muted);
        }
    }

    #[test]
    fn stopping_rejects_late_confirmation() {
        let mut snap = Snapshot::new(Some(Mode::Both));
        snap.phase = "Stopping";
        snap.video_state = "ManualActionRequired";
        snap.muted = true;
        assert!(snap.confirm_video(&snap.session_id.clone()).is_err());
        assert!(snap.muted);
    }
}
