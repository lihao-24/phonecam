use super::{
    config::Config,
    dsp::Controls,
    scrcpy_session::{Kind, Remote},
    video::{self, Decoder, Frame, Sink},
    video_stream::{Codec, Demuxer},
};
use anyhow::{ensure, Result};
use serde::Serialize;
use std::{
    net::{Shutdown, TcpStream},
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        mpsc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
#[derive(Clone, Serialize, Default)]
pub struct Stats {
    pub codec: String,
    pub size: [u32; 2],
    pub backend: &'static str,
    pub received_fps: f32,
    pub decoded_fps: f32,
    pub output_fps: f32,
    pub repeats: u64,
    pub black: u64,
    pub drops: u64,
    pub age_ms: u64,
}
struct Picture {
    frame: Frame,
    size: [u32; 2],
    backend: &'static str,
    at: Instant,
}
#[derive(Default)]
struct Latest {
    slot: Mutex<Option<Picture>>,
    received: AtomicU64,
    decoded: AtomicU64,
}
fn decode(
    sock: TcpStream,
    c: &Config,
    latest: &Latest,
    wake: mpsc::SyncSender<()>,
    ctl: &Controls,
) -> Result<()> {
    let codec = if c.codec == "h264" {
        Codec::Avc
    } else {
        Codec::Hevc
    };
    let mut input = Demuxer::new(sock, codec, cfg!(target_os = "macos"))?;
    let mut decoder = None;
    let mut epoch = 0;
    let mut last = i64::MIN;
    while !ctl.cancelled.load(SeqCst) {
        let u = input.next()?;
        latest.received.fetch_add(1, SeqCst);
        if epoch != u.format.epoch {
            epoch = u.format.epoch;
            last = i64::MIN;
            latest.slot.lock().unwrap().take();
            decoder = Some(Decoder::new(&u, c.rotation, c.fps, false)?);
        }
        let d = decoder.as_mut().unwrap();
        if let Some(frame) = d.decode(&u)? {
            if u.pts <= last {
                continue;
            }
            last = u.pts;
            latest.decoded.fetch_add(1, SeqCst);
            let pic = Picture {
                frame,
                size: u.format.size,
                backend: d.backend(),
                at: Instant::now(),
            };
            latest.slot.lock().unwrap().replace(pic);
            let _ = wake.try_send(());
        }
    }
    Ok(())
}
fn freshness(ms: u64) -> Result<&'static str> {
    ensure!(ms < 2000, "VIDEO_TIMEOUT");
    Ok(match ms {
        750.. => "Recovering",
        250.. => "Delayed",
        _ => "Running",
    })
}
impl Stats {
    pub fn state(&self) -> &'static str {
        freshness(self.age_ms).unwrap_or("Recovering")
    }
}
pub fn run(
    dir: &Path,
    c: &Config,
    ctl: &Controls,
    stats: &Mutex<Option<Stats>>,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    video::probe()?;
    let remote = Remote::open(dir, c, Kind::Video, check)?;
    let sock = remote.socket.as_ref().unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(8)))?;
    let reader = sock.try_clone()?;
    let latest = Latest::default();
    let (tx, rx) = mpsc::sync_channel(1);
    thread::scope(|scope| {
        let handle = scope.spawn(|| {
            let result = decode(reader, c, &latest, tx, ctl);
            ctl.video_ended.store(true, SeqCst);
            result
        });
        let mut sink: Option<Sink> = None;
        let result = (|| -> Result<()> {
            let mut picture = None;
            let black = Frame::black()?;
            let mut metrics = Stats {
                codec: c.codec.clone(),
                ..Stats::default()
            };
            let start = Instant::now();
            let mut rate = start;
            let mut tick = start;
            let mut dark = start;
            let mut last = None;
            let mut new = false;
            let mut sent = 0;
            let mut prev_state = "";
            loop {
                check()?;
                if handle.is_finished() {
                    break;
                }
                let now = Instant::now();
                if let Some(pic) = latest.slot.lock().unwrap().take() {
                    metrics.backend = pic.backend;
                    metrics.size = pic.size;
                    last = Some(pic.at);
                    picture = Some(pic.frame);
                    new = true;
                }
                if let Some(at) = last {
                    let age = at.elapsed().as_millis() as u64;
                    let state = freshness(age)?;
                    metrics.age_ms = age;
                    if age >= 750 {
                        picture = None;
                        new = false;
                    }
                    if ctl.audio_ready.load(SeqCst) && sink.is_none() && new && age < 250 {
                        check()?;
                        sink = Some(Sink::open(c.fps, false)?);
                        tick = now;
                    }
                    if let Some(s) = sink.as_mut() {
                        let is_black = picture.is_none();
                        let due = if cfg!(windows) {
                            now >= tick
                        } else if is_black {
                            now >= dark
                        } else {
                            new
                        };
                        if due {
                            check()?;
                            if s.push(picture.as_ref().unwrap_or(&black))? {
                                if is_black {
                                    metrics.black += 1
                                } else if new {
                                    sent += 1
                                } else {
                                    metrics.repeats += 1
                                }
                            } else {
                                metrics.drops += 1
                            }
                            new = false;
                            if cfg!(windows) {
                                let step = Duration::from_nanos(1_000_000_000 / 30);
                                tick += step;
                                if tick <= now {
                                    tick = now + step;
                                }
                            } else if is_black {
                                dark = now + Duration::from_millis(67);
                            }
                        }
                        if s.healthy()? && !is_black {
                            ctl.video_ready.store(true, SeqCst);
                        }
                    }
                    let dt = rate.elapsed().as_secs_f32();
                    if dt >= 1. || prev_state != state {
                        if dt >= 1. {
                            metrics.received_fps = latest.received.swap(0, SeqCst) as f32 / dt;
                            metrics.decoded_fps = latest.decoded.swap(0, SeqCst) as f32 / dt;
                            metrics.output_fps = sent as f32 / dt;
                            sent = 0;
                            rate = now;
                        }
                        prev_state = state;
                        *stats.lock().unwrap() = Some(metrics.clone());
                    }
                } else {
                    ensure!(start.elapsed() < Duration::from_secs(8), "VIDEO_NO_IDR");
                }
                let wait = Duration::from_millis(10);
                let wait = if cfg!(windows) && sink.is_some() {
                    wait.min(tick.saturating_duration_since(Instant::now()))
                } else {
                    wait
                };
                if let Err(mpsc::RecvTimeoutError::Disconnected) = rx.recv_timeout(wait) {
                    break;
                }
            }
            Ok(())
        })();
        // Close the audio gate before waiting on the native writer, decoder or remote cleanup.
        ctl.video_ended.store(true, SeqCst);
        ctl.hold.store(true, SeqCst);
        let _ = sock.shutdown(Shutdown::Both);
        let closed = sink.as_mut().map_or(Ok(()), Sink::close);
        let decoded = handle
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("VIDEO_DECODE_FAILED")));
        result.and(closed).and(decoded)
    })
}
#[test]
fn watchdog_never_credits_repeats() {
    for (ms, want) in [
        (0, "Running"),
        (249, "Running"),
        (250, "Delayed"),
        (749, "Delayed"),
        (750, "Recovering"),
        (1999, "Recovering"),
    ] {
        assert_eq!(freshness(ms).unwrap(), want);
    }
    assert!(freshness(2000).is_err());
}
