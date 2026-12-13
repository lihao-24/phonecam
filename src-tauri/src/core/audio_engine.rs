use super::{
    adb::{self, Lease},
    config::Config,
    dsp::*,
    tools,
};
use anyhow::{ensure, Context, Result};
use cpal::{traits::*, Device, SampleFormat, Stream};
use ringbuf::{traits::*, HeapRb};
use std::{
    io::{BufRead, BufReader, Read},
    net::{Shutdown, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{atomic::Ordering::Relaxed, mpsc, Arc},
    thread,
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;
fn scid() -> String {
    format!(
        "{:08x}",
        ((uuid::Uuid::new_v4().as_u128() as u32) & 0x7fff_ffff).max(1)
    )
}
pub fn devices() -> Vec<String> {
    let mut list = cpal::default_host()
        .output_devices()
        .into_iter()
        .flatten()
        .filter_map(|d| d.name().ok())
        .collect::<Vec<_>>();
    list.sort_by_key(|s| {
        if s.contains("BlackHole 2ch") || s.contains("CABLE Input") {
            0
        } else if s.contains("BlackHole") {
            1
        } else {
            2
        }
    });
    list
}
pub fn virtual_device(s: &str) -> bool {
    s.contains("BlackHole") || s.contains("CABLE Input")
}
fn select(name: &str) -> Result<(Device, cpal::SupportedStreamConfig)> {
    let mut devices = cpal::default_host().output_devices()?;
    let target = if name.is_empty() {
        self::devices()
            .into_iter()
            .find(|s| virtual_device(s))
            .context("未找到 BlackHole 或 CABLE Input，请在音频面板选择输出")?
    } else {
        name.into()
    };
    let d = devices
        .find(|d| d.name().is_ok_and(|s| s == target))
        .context("所选声卡已离线，已停止输出")?;
    let cfg = d
        .supported_output_configs()?
        .filter(|s| {
            matches!(
                s.sample_format(),
                SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16
            )
        })
        .map(|s| {
            let r = cpal::SampleRate(48000).clamp(s.min_sample_rate(), s.max_sample_rate());
            s.with_sample_rate(r)
        })
        .min_by_key(|s| {
            (
                s.sample_rate().0.abs_diff(48000),
                s.channels().abs_diff(2),
                s.sample_format() != SampleFormat::F32,
            )
        })
        .context("声卡格式不支持")?;
    Ok((d, cfg))
}
fn handshake(s: &mut impl Read) -> Result<bool> {
    let mut b = [0];
    if s.read(&mut b)? == 0 {
        return Ok(false);
    }
    ensure!(b == [0], "音频握手标记无效");
    let mut codec = [0; 4];
    s.read_exact(&mut codec)?;
    ensure!(
        u32::from_be_bytes(codec) == 0x00726177,
        "手机麦克风启动失败，检查权限或占用"
    );
    Ok(true)
}
struct Remote {
    dir: PathBuf,
    lease: Lease,
    child: Option<Child>,
    socket: Option<TcpStream>,
}
impl Remote {
    fn open(dir: &Path, cfg: &Config, check: &dyn Fn() -> Result<()>) -> Result<Self> {
        cfg.validate()?;
        let tool = tools::Scrcpy::discover()?;
        check()?;
        let mut r = Self {
            dir: dir.into(),
            lease: Lease {
                serial: cfg.serial.clone(),
                scid: scid(),
                port: None,
                pid: None,
            },
            child: None,
            socket: None,
        };
        let l = &mut r.lease;
        l.save(dir)?;
        tools::run(
            adb::cmd(&cfg.serial)?
                .arg("push")
                .arg(&tool.server)
                .arg(l.jar()),
            12,
        )?;
        check()?;
        let port = adb::run(
            &cfg.serial,
            &[
                "forward",
                "tcp:0",
                &format!("localabstract:scrcpy_{}", l.scid),
            ],
        )?
        .parse::<u16>()?;
        l.port = Some(port);
        l.save(dir)?;
        check()?;
        let script=format!("echo PHONECAM_PID=$$; exec env CLASSPATH={} app_process / com.genymobile.scrcpy.Server 5.1 scid={} log_level=info video=false audio_source={} audio_codec=raw control=false tunnel_forward=true send_dummy_byte=true send_device_meta=false send_frame_meta=false send_stream_meta=true cleanup=false",l.jar(),l.scid,cfg.source);
        let mut child = adb::cmd(&cfg.serial)?
            .args(["shell", &script])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        r.child = Some(child);
        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut line = String::new();
            let _ = stdout.read_line(&mut line);
            let _ = tx.send(line);
            let _ = std::io::copy(&mut stdout, &mut std::io::sink());
        });
        l.pid = Some(
            rx.recv_timeout(Duration::from_secs(4))?
                .trim()
                .strip_prefix("PHONECAM_PID=")
                .context("音频服务未返回 PID")?
                .parse()?,
        );
        l.save(dir)?;
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            check()?;
            if let Ok(mut socket) = TcpStream::connect_timeout(
                &([127, 0, 0, 1], port).into(),
                Duration::from_millis(250),
            ) {
                socket.set_read_timeout(Some(Duration::from_secs(3)))?;
                if handshake(&mut socket)? {
                    r.socket = Some(socket);
                    return Ok(r);
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
        anyhow::bail!("连接手机音频超时")
    }
}
impl Drop for Remote {
    fn drop(&mut self) {
        if let Some(s) = self.socket.take() {
            let _ = s.shutdown(Shutdown::Both);
        }
        if let Some(c) = self.child.as_mut() {
            let _ = c.wait_timeout(Duration::from_millis(1500));
        }
        if self.lease.cleanup(&self.dir).is_err() {
            eprintln!("音频资源待设备重连后回收");
        }
        if let Some(c) = self.child.as_mut() {
            tools::terminate(c);
        }
    }
}
pub struct AudioEngine {
    stream: Option<Stream>,
    remote: Option<Remote>,
    reader: Option<thread::JoinHandle<()>>,
    pub ctl: Arc<Controls>,
}
impl AudioEngine {
    pub fn start(
        dir: &Path,
        cfg: &Config,
        ctl: Arc<Controls>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        let (d, format) = select(&cfg.output)?;
        let remote = Remote::open(dir, cfg, check)?;
        check()?;
        let (mut tx, rx) = HeapRb::<Frame>::new(CAPACITY).split();
        let mut mixer = Mixer::new(rx, ctl.clone(), format.sample_rate().0, format.channels());
        let err = ctl.clone();
        let on_error = move |_| err.failed.store(true, Relaxed);
        macro_rules! stream {
            ($t:ty) => {
                d.build_output_stream(
                    &format.config(),
                    move |out: &mut [$t], _| mixer.render(out),
                    on_error,
                    None,
                )?
            };
        }
        let stream = match format.sample_format() {
            SampleFormat::F32 => stream!(f32),
            SampleFormat::I16 => stream!(i16),
            SampleFormat::U16 => stream!(u16),
            _ => unreachable!(),
        };
        stream.play()?;
        let mut sock = remote.socket.as_ref().unwrap().try_clone()?;
        let status = ctl.clone();
        let reader = thread::spawn(move || {
            let mut dec = Decoder::default();
            let mut buf = [0; 8192];
            while let Ok(n) = sock.read(&mut buf) {
                if n == 0 {
                    break;
                }
                dec.feed(&buf[..n], |frame| {
                    let _ = tx.try_push(frame);
                });
            }
            status.failed.store(true, Relaxed);
        });
        Ok(Self {
            stream: Some(stream),
            remote: Some(remote),
            reader: Some(reader),
            ctl,
        })
    }
}
impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.ctl.hold.store(true, Relaxed);
        self.stream.take();
        self.remote.take();
        if let Some(t) = self.reader.take() {
            let _ = t.join();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids() {
        for _ in 0..1000 {
            let s = scid();
            assert_eq!(s.len(), 8);
            assert_eq!(s, s.to_lowercase());
            assert!(i32::from_str_radix(&s, 16).unwrap() > 0);
        }
    }
    #[test]
    fn protocol() {
        assert!(!handshake(&mut &[][..]).unwrap());
        assert!(handshake(&mut &[0, 0, b'r', b'a', b'w'][..]).unwrap());
        assert!(handshake(&mut &[0; 5][..]).is_err());
    }
    #[test]
    #[ignore = "requires an authorized Android device"]
    fn phone_pcm() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = Config {
            serial: std::env::var("PHONECAM_TEST_SERIAL").unwrap(),
            ..Config::default()
        };
        assert!(super::super::device::list()
            .unwrap()
            .iter()
            .any(|d| d.serial == cfg.serial && d.status == "device"));
        let cams = super::super::device::cameras(&cfg.serial).unwrap();
        println!("camera count {}", cams.len());
        let mut r = Remote::open(tmp.path(), &cfg, &|| Ok(())).unwrap();
        let (mut tx, rx) = HeapRb::new(CAPACITY).split();
        let c = Arc::new(Controls::default());
        c.set(false, 1., -90.);
        let mut m = Mixer::new(rx, c.clone(), 48000, 2);
        let mut dec = Decoder::default();
        let mut peak = 0f32;
        let mut bytes = 0;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            let mut b = [0; 4095];
            let n = r.socket.as_mut().unwrap().read(&mut b).unwrap();
            assert_ne!(n, 0);
            bytes += n;
            dec.feed(&b[..n], |s| tx.try_push(s).unwrap());
            while tx.occupied_len() >= TARGET {
                m.render(&mut [0f32; 960]);
                peak = peak.max(c.level().peak);
            }
        }
        println!("PCM bytes {bytes}, DSP peak {peak}");
        drop(r);
        assert_eq!(
            std::fs::read_dir(tmp.path().join("pending_cleanup"))
                .unwrap()
                .count(),
            0
        );
        assert!(bytes > 150000 && peak > 0.);
    }
}
