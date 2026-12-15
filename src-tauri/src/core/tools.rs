use anyhow::{anyhow, ensure, Result};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Read,
    path::PathBuf,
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
    run_checked(c, secs, &|| Ok(()))
}
pub fn run_checked(c: &mut Command, secs: u64, check: &dyn Fn() -> Result<()>) -> Result<String> {
    check()?;
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    fn drain(mut r: impl Read + Send + 'static) -> thread::JoinHandle<String> {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.by_ref().take(128 * 1024).read_to_end(&mut buf);
            let _ = std::io::copy(&mut r, &mut std::io::sink());
            String::from_utf8_lossy(&buf).trim().to_owned()
        })
    }
    let out = drain(child.stdout.take().unwrap());
    let err = drain(child.stderr.take().unwrap());
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    let status = loop {
        if let Some(s) = child.wait_timeout(Duration::from_millis(75))? {
            break s;
        }
        if let Err(e) = check() {
            terminate(&mut child);
            return Err(e);
        }
        if std::time::Instant::now() >= deadline {
            terminate(&mut child);
            anyhow::bail!("工具执行超时")
        }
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
pub fn desktop_available() -> bool {
    find("scrcpy").is_ok()
}
pub fn server_51() -> Result<PathBuf> {
    let server = if let Some(p) = env::var_os("SCRCPY_SERVER_PATH") {
        PathBuf::from(p)
    } else {
        let mut roots = dirs();
        if let Ok(exe) = find("scrcpy").and_then(|p| Ok(p.canonicalize()?)) {
            if let Some(bin) = exe.parent() {
                roots.push(bin.into());
            }
        }
        roots
            .into_iter()
            .flat_map(|p| {
                [
                    p.join("scrcpy-server"),
                    p.join("scrcpy-server-v5.1"),
                    p.join("../share/scrcpy/scrcpy-server"),
                    p.join("../Resources/scrcpy-server"),
                ]
            })
            .find(|p| p.is_file())
            .ok_or_else(|| anyhow!("SERVER_MISSING"))?
    };
    ensure!(server.is_file(), "SERVER_MISSING");
    ensure!(
        format!("{:x}", Sha256::digest(fs::read(&server)?))
            == "7adb82c9634e015df3b34d7eef44a2a0fde4cd2a5d302a886e438e47f15c1739",
        "SERVER_HASH_MISMATCH"
    );
    Ok(server.canonicalize()?)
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
        Ok(Self {
            exe,
            server: server_51()?,
        })
    }
    pub fn cmd(&self, serial: &str) -> Result<Command> {
        let mut c = command(&self.exe);
        c.env("ADB", adb()?)
            .env("SCRCPY_SERVER_PATH", &self.server)
            .args(["-s", serial]);
        Ok(c)
    }
}
