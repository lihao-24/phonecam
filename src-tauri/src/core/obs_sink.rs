use super::{config::Config, obs_files::*, obs_ws::Client, tools, video_engine::VideoSink};
use anyhow::{ensure, Result};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};
use wait_timeout::ChildExt;
fn root(c: &Config) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let _ = c;
        PathBuf::from(std::env::var_os("HOME").unwrap())
            .join("Library/Application Support/obs-studio")
    }
    #[cfg(windows)]
    {
        if c.portable.is_empty() {
            PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("obs-studio")
        } else {
            Path::new(&c.portable).join("config/obs-studio")
        }
    }
}
pub fn running() -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        let s = tools::run(tools::command("/bin/ps").args(["-A", "-o", "comm="]), 3)?;
        Ok(s.lines()
            .any(|l| l.trim().rsplit('/').next() == Some("OBS")))
    }
    #[cfg(windows)]
    {
        let s = tools::run(
            tools::command("tasklist.exe").args(["/FO", "CSV", "/NH"]),
            5,
        )?
        .to_lowercase();
        Ok(s.contains("\"obs64.exe\"") || s.contains("\"obs32.exe\""))
    }
}
pub struct ObsVirtualCamSink {
    child: Child,
    dir: PathBuf,
    client: Option<Client>,
    pub size: Option<[u64; 2]>,
    stopped: bool,
}

fn websocket_settings(root: &Path) -> Option<Value> {
    let cfg = tools::read_json(&root.join("plugin_config/obs-websocket/config.json")).ok()?;
    (cfg["server_enabled"] == true
        && cfg["auth_required"] == true
        && cfg["server_password"]
            .as_str()
            .is_some_and(|p| !p.trim().is_empty())
        && matches!(cfg["server_port"].as_u64(), Some(1..=65535)))
    .then_some(cfg)
}

impl ObsVirtualCamSink {
    fn verify(
        &mut self,
        cfg: &Value,
        r: &Path,
        m: &Manifest,
        t: &Target,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        for _ in 0..32 {
            check()?;
            ensure!(self.child.try_wait()?.is_none(), "OBS 已退出");
            if let Ok(mut ws) = Client::connect(cfg) {
                for _ in 0..10 {
                    check()?;
                    if let Ok(size) = ws.verify(r, m, t) {
                        let child = &mut self.child;
                        ws.start(&mut || {
                            check()?;
                            ensure!(child.try_wait()?.is_none(), "OBS 已退出");
                            Ok(())
                        })?;
                        self.client = Some(ws);
                        self.size = Some(size);
                        return Ok(());
                    }
                    thread::sleep(Duration::from_millis(250));
                }
                break;
            }
            thread::sleep(Duration::from_millis(300));
        }
        anyhow::bail!("请手动核实 OBS 画面")
    }
}
impl VideoSink for ObsVirtualCamSink {
    fn start(dir: &Path, c: &Config, t: &Target, check: &dyn Fn() -> Result<()>) -> Result<Self> {
        let exe = tools::obs(&c.portable)?;
        let r = root(c);
        check()?;
        ensure!(!running()?, "OBS_EXTERNAL_RUNNING");
        Backup::restore(dir, false)?;
        let (w, h) = c.output_size.split_once('x').unwrap();
        let m = prepare(dir, &r, t, w.parse()?, h.parse()?, c.fps)?;
        check()?;
        ensure!(!running()?, "OBS_EXTERNAL_RUNNING");
        Backup::take(dir, &r)?;
        let mut cmd = Command::new(&exe);
        cmd.current_dir(exe.parent().unwrap())
            .args([
                "--profile",
                NAME,
                "--collection",
                NAME,
                "--disable-updater",
                "--disable-missing-files-check",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let ws = websocket_settings(&r);
        if c.obs_tray && ws.is_some() {
            cmd.arg("--minimize-to-tray");
        }
        #[cfg(windows)]
        if !c.portable.is_empty() {
            cmd.arg("--portable");
        }
        let mut this = Self {
            child: cmd.spawn()?,
            dir: dir.to_owned(),
            client: None,
            size: None,
            stopped: false,
        };
        if let Some(cfg) = ws {
            let _ = this.verify(&cfg, &r, &m, t, check);
        }
        check()?;
        ensure!(this.child.try_wait()?.is_none(), "OBS 进程启动失败");
        Ok(this)
    }
    fn healthy(&mut self) -> bool {
        self.child.try_wait().is_ok_and(|x| x.is_none())
    }
    fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        if let Some(mut client) = self.client.take() {
            client.stop();
        }
        if self.healthy() {
            let id = self.child.id().to_string();
            #[cfg(target_os = "macos")]
            {
                let script=format!("ObjC.import('AppKit'); $.NSRunningApplication.runningApplicationWithProcessIdentifier({id}).terminate");
                let _ = tools::run(
                    tools::command("/usr/bin/osascript").args(["-l", "JavaScript", "-e", &script]),
                    3,
                );
            }
            #[cfg(windows)]
            let _ = tools::run(tools::command("taskkill.exe").args(["/PID", &id]), 3);
            if self
                .child
                .wait_timeout(Duration::from_secs(5))
                .ok()
                .flatten()
                .is_none()
            {
                tools::terminate(&mut self.child);
            }
        }
        let _ = Backup::restore(&self.dir, running().unwrap_or(true));
    }
}
impl Drop for ObsVirtualCamSink {
    fn drop(&mut self) {
        self.stop()
    }
}

#[test]
fn tray_requires_configured_authenticated_websocket() {
    use serde_json::json;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("plugin_config/obs-websocket/config.json");
    assert!(websocket_settings(root.path()).is_none());
    let good = json!({"server_enabled":true,"auth_required":true,"server_password":"test-only","server_port":4455});
    for (key, invalid) in [
        ("server_enabled", json!(false)),
        ("auth_required", json!(false)),
        ("server_password", json!("")),
        ("server_port", json!(0)),
        ("server_port", json!(65536)),
    ] {
        let mut cfg = good.clone();
        cfg[key] = invalid;
        super::config::write_json(&path, &cfg).unwrap();
        assert!(websocket_settings(root.path()).is_none());
    }
    super::config::write_json(&path, &good).unwrap();
    assert!(websocket_settings(root.path()).is_some());
}
