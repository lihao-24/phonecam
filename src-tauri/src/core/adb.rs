use super::{config, tools};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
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
    fn path(&self, dir: &Path) -> PathBuf {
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
        if let Some(pid) = self.pid.filter(|p| *p > 1) {
            let script = format!(
                r#"if [ -r /proc/{pid}/cmdline ] && grep -a 'scid={}' /proc/{pid}/cmdline >/dev/null; then kill -TERM {pid} && sleep 0.2 && ! grep -a 'scid={}' /proc/{pid}/cmdline >/dev/null 2>&1; fi"#,
                self.scid, self.scid
            );
            run(&self.serial, &["shell", &script])?;
        }
        run(&self.serial, &["shell", "rm", "-f", &self.jar()])?;
        let list = run(&self.serial, &["forward", "--list"])?;
        let target = format!("localabstract:scrcpy_{}", self.scid);
        for line in list.lines() {
            let f: Vec<_> = line.split_whitespace().collect();
            if f.len() == 3
                && f[0] == self.serial
                && f[2] == target
                && f[1].starts_with("tcp:")
                && self.port.is_none_or(|p| f[1] == format!("tcp:{p}"))
            {
                run(&self.serial, &["forward", "--remove", f[1]])?;
            }
        }
        fs::remove_file(self.path(dir))?;
        Ok(())
    }
}
// Called only by the session owner when no audio lease is active.
pub fn recover(dir: &Path, online: &[String]) {
    if let Ok(files) = fs::read_dir(dir.join("pending_cleanup")) {
        for f in files.flatten() {
            if f.path().extension().is_none_or(|x| x != "json") {
                continue;
            }
            if let Ok(l) = fs::read(f.path())
                .ok()
                .and_then(|b| serde_json::from_slice::<Lease>(&b).ok())
                .ok_or(())
            {
                if online.contains(&l.serial) {
                    let _ = l.cleanup(dir);
                }
            }
        }
    }
}
