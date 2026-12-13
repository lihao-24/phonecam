use anyhow::{anyhow, ensure, Result};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};
use wait_timeout::ChildExt;

pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    #[cfg(target_os = "macos")]
    c.env("ADB_LIBUSB", "1");
    c.stdin(Stdio::null());
    c
}
pub fn run(c: &mut Command, secs: u64) -> Result<String> {
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    fn drain(mut r: impl Read + Send + 'static) -> thread::JoinHandle<String> {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).trim().to_owned()
        })
    }
    let out = drain(child.stdout.take().unwrap());
    let err = drain(child.stderr.take().unwrap());
    let Some(status) = child.wait_timeout(Duration::from_secs(secs))? else {
        terminate(&mut child);
        anyhow::bail!("工具执行超时")
    };
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    ensure!(
        status.success(),
        "{}",
        if err.is_empty() { out } else { err }
            .chars()
            .take(360)
            .collect::<String>()
    );
    Ok(out)
}
pub fn terminate(child: &mut Child) {
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }
    let _ = child.wait();
}
fn dirs() -> Vec<PathBuf> {
    let mut d = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    if let Ok(p) = env::current_exe() {
        if let Some(parent) = p.parent() {
            d.push(parent.join("bin"));
            d.push(parent.to_owned())
        }
    }
    if let Some(path) = env::var_os("PATH") {
        d.extend(env::split_paths(&path));
    }
    #[cfg(windows)]
    {
        if let Some(p) = env::var_os("LOCALAPPDATA") {
            d.push(PathBuf::from(p).join("Android/Sdk/platform-tools"));
        }
        d.push(PathBuf::from("C:/Program Files/scrcpy"));
    }
    d
}
fn find(name: &str) -> Result<PathBuf> {
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);
    dirs()
        .into_iter()
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
        .ok_or_else(|| anyhow!("未找到 {name}"))
}
pub fn adb() -> Result<PathBuf> {
    find("adb").or_else(|_| {
        let p = find("scrcpy")?.canonicalize()?.with_file_name("adb.exe");
        ensure!(p.is_file(), "未找到 adb");
        Ok(p)
    })
}
pub fn obs(portable: &str) -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    let p = {
        let _ = portable;
        PathBuf::from("/Applications/OBS.app/Contents/MacOS/OBS")
    };
    #[cfg(windows)]
    let p = if portable.is_empty() {
        PathBuf::from(env::var_os("ProgramFiles").unwrap_or_else(|| "C:/Program Files".into()))
            .join("obs-studio/bin/64bit/obs64.exe")
    } else {
        Path::new(portable).join("bin/64bit/obs64.exe")
    };
    ensure!(p.is_file(), "找不到 OBS Studio");
    Ok(p)
}
pub struct Scrcpy {
    pub exe: PathBuf,
    pub server: PathBuf,
}
impl Scrcpy {
    pub fn discover() -> Result<Self> {
        let exe = find("scrcpy")?.canonicalize()?;
        let version = run(command(&exe).arg("--version"), 4)?;
        ensure!(
            version.split_whitespace().nth(1) == Some("5.1"),
            "需要 scrcpy 5.1"
        );
        let bin = exe.parent().unwrap();
        let server = env::var_os("SCRCPY_SERVER_PATH")
            .map(PathBuf::from)
            .or_else(|| {
                [
                    bin.join("scrcpy-server"),
                    bin.join("../share/scrcpy/scrcpy-server"),
                ]
                .into_iter()
                .find(|p| p.is_file())
            })
            .ok_or_else(|| anyhow!("缺少 scrcpy-server"))?
            .canonicalize()?;
        // Official 5.1 release, also used by Homebrew and Windows packages.
        ensure!(
            format!("{:x}", Sha256::digest(fs::read(&server)?))
                == "7adb82c9634e015df3b34d7eef44a2a0fde4cd2a5d302a886e438e47f15c1739",
            "scrcpy-server 与官方 5.1 不一致"
        );
        Ok(Self { exe, server })
    }
    pub fn cmd(&self, serial: &str) -> Result<Command> {
        let mut c = command(&self.exe);
        c.env("ADB", adb()?)
            .env("SCRCPY_SERVER_PATH", &self.server)
            .args(["-s", serial]);
        Ok(c)
    }
}
pub fn read_json(path: &Path) -> Result<serde_json::Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
