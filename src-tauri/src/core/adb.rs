use super::{config, tools};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
pub fn cmd(serial: &str) -> Result<Command> {
    let mut c = tools::command(tools::adb()?);
    if !serial.is_empty() {
        c.args(["-s", serial]);
    }
    Ok(c)
}
pub fn run(serial: &str, args: &[&str]) -> Result<String> {
    tools::run(cmd(serial)?.args(args), 6)
}
#[derive(Serialize, Deserialize, Debug)]
pub struct Lease {
    pub serial: String,
    pub scid: String,
    pub pid: Option<u32>,
    pub port: Option<u16>,
}
impl Lease {
    pub fn jar(&self) -> String {
        format!("/data/local/tmp/phonecam-server-{}.jar", self.scid)
    }
    pub(super) fn path(&self, dir: &Path) -> PathBuf {
        dir.join("pending_cleanup")
            .join(format!("{}.json", self.scid))
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        config::write_json(&self.path(dir), self)
    }
    pub fn cleanup(&self, dir: &Path) -> Result<()> {
        ensure!(
            self.scid.len() == 8 && self.scid.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid scid"
        );
        ensure!(
            !self.serial.is_empty() && i32::from_str_radix(&self.scid, 16).is_ok_and(|n| n > 0),
            "invalid lease"
        );
        // A lost shell handshake can leave no local PID. The private pidfile is only
        // a hint; never signal a PID without both exact NUL-delimited arguments.
        let jar = self.jar();
        let pid = self
            .pid
            .filter(|p| *p > 1)
            .map(|p| p.to_string())
            .unwrap_or_else(|| format!("$(cat {jar}.pid 2>/dev/null)"));
        let script = format!(
            r#"pid={pid}
case "$pid" in ''|*[!0-9]*|0|1) exit 0;; esac
owned() {{
    [ -r /proc/$pid/cmdline ] &&
    tr '\000' '\n' < /proc/$pid/cmdline | grep -Fxq 'com.genymobile.scrcpy.Server' &&
    tr '\000' '\n' < /proc/$pid/cmdline | grep -Fxq 'scid={}'
}}
if owned; then kill -TERM "$pid" && sleep 0.2 && ! owned; fi"#,
            self.scid
        );
        // A disconnected device must not multiply the shutdown delay by the
        // number of cleanup commands. Keep the durable lease for the next poll.
        let deadline = Instant::now() + Duration::from_secs(3);
        let cleanup = |args: &[&str]| {
            tools::run_checked(cmd(&self.serial)?.args(args), 3, &|| {
                ensure!(Instant::now() < deadline, "CLEANUP_TIMEOUT");
                Ok(())
            })
        };
        let proc_result = cleanup(&["shell", &script]);
        let jar_result = if proc_result.is_ok() {
            cleanup(&["shell", "rm", "-f", &jar, &format!("{jar}.pid")])
        } else {
            Ok(String::new())
        };
        let list = cleanup(&["forward", "--list"])?;
        let target = format!("localabstract:scrcpy_{}", self.scid);
        for line in list.lines() {
            let f: Vec<_> = line.split_whitespace().collect();
            if f.len() == 3
                && f[0] == self.serial
                && f[2] == target
                && f[1].starts_with("tcp:")
                && self.port.is_none_or(|p| f[1] == format!("tcp:{p}"))
            {
                cleanup(&["forward", "--remove", f[1]])?;
            }
        }
        proc_result?;
        jar_result?;
        fs::remove_file(self.path(dir))?;
        Ok(())
    }
}
// Called only by the session owner when no media lease is active.
pub fn recover(dir: &Path, online: &[String]) {
    if let Ok(files) = fs::read_dir(dir.join("pending_cleanup")) {
        for f in files.flatten() {
            if f.path().extension().is_none_or(|x| x != "json") {
                continue;
            }
            if let Some(l) = fs::read(f.path())
                .ok()
                .and_then(|b| serde_json::from_slice::<Lease>(&b).ok())
            {
                if online.contains(&l.serial) {
                    let _ = l.cleanup(dir);
                }
            }
        }
    }
}
