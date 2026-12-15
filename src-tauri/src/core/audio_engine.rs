use super::{
    config::Config,
    dsp::*,
    scrcpy_session::{Kind, Remote},
};
use anyhow::{ensure, Context, Result};
use cpal::{traits::*, Device, SampleFormat, Stream};
use ringbuf::{traits::*, HeapRb};
use std::{
    io::Read,
    path::Path,
    sync::{atomic::Ordering::Relaxed, Arc},
    thread,
};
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
        let mut remote = Remote::open(dir, cfg, Kind::Audio, check)?;
        ensure!(handshake(remote.socket.as_mut().unwrap())?, "音频握手失败");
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
                    status.audio_ready.store(true, Relaxed);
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
        let cams = super::super::device::cameras(tmp.path(), &cfg.serial, &|| Ok(())).unwrap();
        println!("camera count {}", cams.len());
        let mut r = Remote::open(tmp.path(), &cfg, Kind::Audio, &|| Ok(())).unwrap();
        assert!(handshake(r.socket.as_mut().unwrap()).unwrap());
        let (mut tx, rx) = HeapRb::new(CAPACITY).split();
        let c = Arc::new(Controls::default());
        c.set(false, 1., -90.);
        let mut m = Mixer::new(rx, c.clone(), 48000, 2);
        let mut dec = Decoder::default();
        let mut peak = 0f32;
        let mut bytes = 0;
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(3) {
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
