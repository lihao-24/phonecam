use cpal::{FromSample, Sample};
use ringbuf::{traits::*, HeapCons};
use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    Arc,
};
pub type Frame = [f32; 2];
pub const TARGET: usize = 1440;
pub const CAPACITY: usize = 9600;
#[derive(Default)]
pub struct Decoder {
    tail: [u8; 4],
    len: usize,
}
impl Decoder {
    pub fn feed(&mut self, bytes: &[u8], mut write: impl FnMut(Frame)) {
        for &b in bytes {
            self.tail[self.len] = b;
            self.len += 1;
            if self.len == 4 {
                let [a, b, c, d] = self.tail;
                write([
                    i16::from_le_bytes([a, b]) as f32 / 32768.,
                    i16::from_le_bytes([c, d]) as f32 / 32768.,
                ]);
                self.len = 0;
            }
        }
    }
}
#[derive(Default)]
pub struct Controls {
    pub mute: AtomicBool,
    pub hold: AtomicBool,
    pub failed: AtomicBool,
    pub video_ended: AtomicBool,
    pub cancelled: AtomicBool,
    pub audio_ready: AtomicBool,
    pub video_ready: AtomicBool,
    gain: AtomicU32,
    threshold: AtomicU32,
    rms: AtomicU32,
    peak: AtomicU32,
    frames: AtomicU32,
    underruns: AtomicU64,
    gated: AtomicBool,
}
#[derive(Serialize, Clone)]
pub struct Level {
    pub rms_db: f32,
    pub peak: f32,
    gated: bool,
    buffer_ms: f32,
    underruns: u64,
}
impl Controls {
    pub fn set(&self, mute: bool, gain: f32, db: f32) {
        self.mute.store(mute, Relaxed);
        self.gain.store(gain.to_bits(), Relaxed);
        self.threshold
            .store(10f32.powf(db / 20.).to_bits(), Relaxed);
    }
    pub fn muted(&self) -> bool {
        self.mute.load(Relaxed)
            || self.hold.load(Relaxed)
            || self.failed.load(Relaxed)
            || self.video_ended.load(Relaxed)
            || self.cancelled.load(Relaxed)
    }
    pub fn level(&self) -> Level {
        Level {
            rms_db: 10. * f32::from_bits(self.rms.load(Relaxed)).max(1e-10).log10(),
            peak: f32::from_bits(self.peak.swap(0, Relaxed)),
            gated: self.gated.load(Relaxed),
            buffer_ms: self.frames.load(Relaxed) as f32 / 48.,
            underruns: self.underruns.load(Relaxed),
        }
    }
}
fn step(rate: f64, frames: usize) -> f64 {
    48000. / rate * (1. + ((frames as f64 - TARGET as f64) * 0.000002).clamp(-0.003, 0.003))
}
pub struct Mixer {
    rx: HeapCons<Frame>,
    ctl: Arc<Controls>,
    rate: f64,
    channels: usize,
    playing: bool,
    pos: f64,
    a: Frame,
    b: Frame,
    last: Frame,
    fade: f32,
    env: f32,
    was_muted: bool,
}
impl Mixer {
    pub fn new(rx: HeapCons<Frame>, ctl: Arc<Controls>, rate: u32, channels: u16) -> Self {
        Self {
            rx,
            ctl,
            rate: rate.into(),
            channels: channels.into(),
            playing: false,
            pos: 0.,
            a: [0.; 2],
            b: [0.; 2],
            last: [0.; 2],
            fade: 0.,
            env: 0.,
            was_muted: false,
        }
    }
    pub fn render<T: Sample + FromSample<f32>>(&mut self, data: &mut [T]) {
        let frames = self.rx.occupied_len();
        self.ctl.frames.store(frames as u32, Relaxed);
        data.fill(T::from_sample(0.0f32));
        let muted = self.ctl.muted();
        if muted || self.was_muted {
            self.rx.skip(frames);
            self.playing = false;
            self.last = [0.; 2];
            self.was_muted = muted;
            self.ctl.rms.store(0, Relaxed);
            return;
        }
        if frames > 3840 {
            self.rx.skip((frames - TARGET).min(480));
        }
        let gain = f32::from_bits(self.ctl.gain.load(Relaxed));
        let threshold = f32::from_bits(self.ctl.threshold.load(Relaxed));
        let delta = step(self.rate, frames);
        let mut power = 0.;
        let mut peak = 0f32;
        for out in data.chunks_exact_mut(self.channels) {
            if !self.playing && self.rx.occupied_len() >= TARGET {
                self.a = self.rx.try_pop().unwrap();
                self.b = self.rx.try_pop().unwrap();
                self.pos = 0.;
                self.fade = 0.;
                self.playing = true;
            }
            if self.playing {
                let mut s = [0.; 2];
                for (i, x) in s.iter_mut().enumerate() {
                    *x = self.a[i] + (self.b[i] - self.a[i]) * self.pos as f32;
                }
                let amp = s[0].abs().max(s[1].abs());
                let dt = self.rate as f32;
                self.env += if amp >= threshold {
                    (1. - self.env) / (0.01 * dt)
                } else {
                    -self.env / (0.12 * dt)
                };
                self.fade = (self.fade + 1. / (0.004 * dt)).min(1.);
                self.last = s.map(|x| (x * self.env * gain * self.fade).clamp(-1., 1.));
                self.pos += delta;
                while self.pos >= 1. {
                    self.pos -= 1.;
                    self.a = self.b;
                    if let Some(x) = self.rx.try_pop() {
                        self.b = x;
                    } else {
                        self.playing = false;
                        self.ctl.underruns.fetch_add(1, Relaxed);
                        break;
                    }
                }
            } else {
                self.last = self.last.map(|x| x * 0.96);
            }
            let [l, r] = self.last;
            power += l * l + r * r;
            peak = peak.max(l.abs()).max(r.abs());
            if self.channels == 1 {
                out[0] = T::from_sample((l + r) * 0.5)
            } else {
                out[0] = T::from_sample(l);
                out[1] = T::from_sample(r);
            }
        }
        self.ctl.gated.store(self.env < 0.1, Relaxed);
        self.ctl.rms.store(
            (power * self.channels as f32 / (2. * data.len().max(1) as f32)).to_bits(),
            Relaxed,
        );
        self.ctl.peak.fetch_max(peak.to_bits(), Relaxed);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use ringbuf::HeapRb;
    #[test]
    fn split_pcm() {
        let bytes = [1, 0, 2, 0, 3, 0, 4, 0];
        for n in 1..=8 {
            let mut d = Decoder::default();
            let mut out = vec![];
            for x in bytes.chunks(n) {
                d.feed(x, |s| out.push(s))
            }
            assert_eq!(
                out,
                [[1. / 32768., 2. / 32768.], [3. / 32768., 4. / 32768.]]
            );
            d.feed(&[1, 2, 3], |_| panic!());
            d = Decoder::default();
            d.feed(&bytes[..4], |f| assert_eq!(f, out[0]));
        }
    }
    #[test]
    fn mute_unsigned_and_no_replay() {
        let (mut tx, rx) = HeapRb::new(CAPACITY).split();
        let c = Arc::new(Controls::default());
        c.set(true, 1., -60.);
        let mut m = Mixer::new(rx, c.clone(), 48000, 2);
        let mut buf = [1u16; 480];
        for _ in 0..4 {
            tx.push_slice(&[[1.; 2]; 2000]);
            m.render(&mut buf);
            assert!(buf.iter().all(|&x| x == 0x8000));
            assert_eq!(tx.occupied_len(), 0);
        }
        c.set(false, 1., -60.);
        m.render(&mut buf);
        assert!(buf.iter().all(|&x| x == 32768));
    }
    #[test]
    fn drift_and_refill() {
        assert!(step(48000., 100) < 1. && step(48000., 5000) > 1.);
        let (mut tx, rx) = HeapRb::new(CAPACITY).split();
        let c = Arc::new(Controls::default());
        c.set(false, 1., -60.);
        let mut m = Mixer::new(rx, c.clone(), 44100, 1);
        tx.push_slice(&[[0.5; 2]; TARGET]);
        m.render(&mut [0f32; 1800]);
        assert!(!m.playing);
        assert_eq!(c.level().underruns, 1);
        tx.push_slice(&[[0.5; 2]; TARGET - 1]);
        m.render(&mut [0f32; 20]);
        assert!(!m.playing);
        tx.try_push([0.5; 2]).unwrap();
        m.render(&mut [0i16; 40]);
        assert!(m.playing);
    }
}
