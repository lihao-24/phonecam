use super::{
    adb::{self, Lease},
    config::Config,
    tools,
};
use anyhow::{ensure, Context, Result};
use std::{
    io::{BufRead, BufReader, Read},
    net::{Shutdown, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

#[derive(Clone, Copy)]
pub enum Kind {
    Audio,
    Video,
    Cameras,
}

fn reserve(dir: &Path, serial: &str) -> Result<Lease> {
    ensure!(!serial.is_empty(), "未选择设备");
    std::fs::create_dir_all(dir.join("pending_cleanup"))?;
    loop {
        let scid = format!(
            "{:08x}",
            ((uuid::Uuid::new_v4().as_u128() as u32) & 0x7fff_ffff).max(1)
        );
        let lease = Lease {
            scid,
            serial: serial.into(),
            pid: None,
            port: None,
        };
        match std::fs::File::create_new(lease.path(dir)) {
            Ok(f) => {
                serde_json::to_writer(f, &lease)?;
                return Ok(lease);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
}
fn script(l: &Lease, c: &Config, kind: Kind) -> Result<String> {
    let jar = l.jar();
    // exec preserves the shell's PID. Record it on both ends before the server can open a socket.
    let base = format!(
        "echo $$ > {jar}.pid && echo PHONECAM_PID=$$ && exec env CLASSPATH={jar} \
         app_process / com.genymobile.scrcpy.Server 5.1 scid={} cleanup=false log_level=info",
        l.scid
    );
    if matches!(kind, Kind::Cameras) {
        return Ok(format!("{base} list_cameras=true"));
    }
    c.validate()?;
    let args = match kind {
        Kind::Audio => format!(
            "video=false audio=true audio_source={} audio_codec=raw send_frame_meta=false",
            c.source
        ),
        Kind::Video => {
            let rotation = if cfg!(windows) { 0 } else { c.rotation };
            let flip = if c.mirror { "flip" } else { "" };
            let fps = c.fps;
            ensure!(
                !cfg!(windows)
                    || (c.codec == "h264" && (c.capture_size != "3840x2160" || fps <= 30)),
                "VIDEO_FORMAT_UNSUPPORTED"
            );
            format!("video=true audio=false video_source=camera send_frame_meta=true 'camera_id={}' camera_size={} camera_fps={fps} camera_zoom={} capture_orientation={flip}{rotation} video_codec={} video_bit_rate={} video_codec_options=frame-rate={fps},i-frame-interval=1 downsize_on_error=false",c.camera_id,c.capture_size,c.zoom,c.codec,c.bitrate*1_000_000)
        }
        Kind::Cameras => unreachable!(),
    };
    Ok(format!("{base} control=false tunnel_forward=true send_dummy_byte=true send_device_meta=false send_stream_meta=true {args}"))
}
pub struct Remote {
    dir: PathBuf,
    lease: Lease,
    child: Option<Child>,
    pub socket: Option<TcpStream>,
    drain: Option<thread::JoinHandle<Vec<u8>>>,
}
impl Remote {
    fn launch(dir: &Path, c: &Config, kind: Kind, check: &dyn Fn() -> Result<()>) -> Result<Self> {
        check()?;
        let server = tools::server_51()?;
        let mut r = Self {
            dir: dir.into(),
            lease: reserve(dir, &c.serial)?,
            child: None,
            socket: None,
            drain: None,
        };
        let l = &mut r.lease;
        let command = script(l, c, kind)?;
        tools::run_checked(
            adb::cmd(&c.serial)?.arg("push").arg(server).arg(l.jar()),
            12,
            check,
        )
        .context("REMOTE_START_FAILED")?;
        if !matches!(kind, Kind::Cameras) {
            let port = tools::run_checked(
                adb::cmd(&c.serial)?.args([
                    "forward",
                    "tcp:0",
                    &format!("localabstract:scrcpy_{}", l.scid),
                ]),
                6,
                check,
            )
            .context("REMOTE_START_FAILED")?
            .parse::<u16>()?;
            ensure!(port > 0, "REMOTE_START_FAILED");
            l.port = Some(port);
            l.save(dir)?;
        }
        check()?;
        let mut child = adb::cmd(&c.serial)?
            .args(["shell", &command])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        r.child = Some(child);
        let (tx, rx) = mpsc::sync_channel(1);
        r.drain = Some(thread::spawn(move || {
            let mut line = String::new();
            let _ = stdout.by_ref().take(128).read_line(&mut line);
            let _ = tx.send(line);
            let mut bytes = vec![];
            if matches!(kind, Kind::Cameras) {
                let _ = stdout.by_ref().take(128 * 1024).read_to_end(&mut bytes);
            }
            let _ = std::io::copy(&mut stdout, &mut std::io::sink());
            bytes
        }));
        let limit = Instant::now() + Duration::from_secs(4);
        let line = loop {
            match rx.recv_timeout(Duration::from_millis(75)) {
                Ok(line) => break line,
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < limit => check()?,
                _ => anyhow::bail!("REMOTE_START_FAILED"),
            }
        };
        l.pid = line
            .trim()
            .strip_prefix("PHONECAM_PID=")
            .and_then(|s| s.parse().ok())
            .filter(|n| *n > 1);
        ensure!(l.pid.is_some(), "REMOTE_START_FAILED");
        l.save(dir)?;
        check()?;
        Ok(r)
    }
    pub fn cameras(dir: &Path, serial: &str, check: &dyn Fn() -> Result<()>) -> Result<String> {
        let mut r = Self::launch(
            dir,
            &Config {
                serial: serial.into(),
                ..Config::default()
            },
            Kind::Cameras,
            check,
        )?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            check()?;
            if let Some(status) = r
                .child
                .as_mut()
                .unwrap()
                .wait_timeout(Duration::from_millis(75))?
            {
                ensure!(status.success(), "镜头查询失败");
                let bytes = r.drain.take().unwrap().join().unwrap_or_default();
                return Ok(String::from_utf8_lossy(&bytes).into_owned());
            }
            ensure!(Instant::now() < deadline, "镜头查询超时")
        }
    }
    pub fn open(
        dir: &Path,
        c: &Config,
        kind: Kind,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        let mut r = Self::launch(dir, c, kind, check)?;
        let port = r.lease.port.unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            check()?;
            ensure!(
                r.child.as_mut().unwrap().try_wait()?.is_none(),
                "REMOTE_START_FAILED"
            );
            if let Ok(s) = TcpStream::connect_timeout(
                &([127, 0, 0, 1], port).into(),
                Duration::from_millis(150),
            ) {
                s.set_read_timeout(Some(Duration::from_millis(100)))?;
                let mut b = [0];
                loop {
                    check()?;
                    ensure!(Instant::now() < until, "REMOTE_START_FAILED");
                    match s.peek(&mut b) {
                        Ok(0) => break,
                        Ok(_) => {
                            s.set_read_timeout(Some(Duration::from_secs(3)))?;
                            r.socket = Some(s);
                            return Ok(r);
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            continue
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
            }
            thread::sleep(Duration::from_millis(60));
        }
        anyhow::bail!("REMOTE_START_FAILED")
    }
}
impl Drop for Remote {
    fn drop(&mut self) {
        if let Some(s) = self.socket.take() {
            let _ = s.shutdown(Shutdown::Both);
        }
        if let Some(c) = self.child.as_mut() {
            let _ = c.wait_timeout(Duration::from_millis(250));
        }
        if self.lease.cleanup(&self.dir).is_err() {
            eprintln!("设备资源待重连后回收");
        }
        if let Some(c) = self.child.as_mut() {
            tools::terminate(c)
        }
        if let Some(t) = self.drain.take() {
            let _ = t.join();
        }
    }
}
#[test]
fn independent_servers_without_desktop_processes() {
    let t = tempfile::tempdir().unwrap();
    let mut ids = std::collections::HashSet::new();
    for kind in [Kind::Audio, Kind::Video, Kind::Cameras] {
        let l = reserve(t.path(), "mock").unwrap();
        assert!(ids.insert(l.scid.clone()));
        assert_eq!(l.scid.len(), 8);
        assert!(i32::from_str_radix(&l.scid, 16).unwrap() > 0);
        let cmd = script(&l, &Config::default(), kind).unwrap();
        assert!(cmd.starts_with(&format!(
            "echo $$ > {}.pid && echo PHONECAM_PID=$$ && exec ",
            l.jar()
        )));
        assert!(cmd.contains("app_process / com.genymobile.scrcpy.Server 5.1"));
        assert!(!cmd.contains("obs") && !cmd.contains("--"));
        match kind {
            Kind::Audio => assert!(
                cmd.contains("video=false audio=true") && cmd.contains("send_frame_meta=false")
            ),
            Kind::Video => assert!(
                cmd.contains("video=true audio=false") && cmd.contains("send_frame_meta=true")
            ),
            Kind::Cameras => assert!(cmd.ends_with("list_cameras=true")),
        }
    }
    for code in [
        include_str!("video_engine.rs"),
        include_str!("audio_engine.rs"),
        include_str!("device.rs"),
    ] {
        assert!(
            !code.contains("Scrcpy::discover")
                && !code.contains("Command::new")
                && !code.contains("tools::obs")
        );
    }
}
