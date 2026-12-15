//! OBS 33.x win-dshow ABI. A single producer publishes complete compact NV12 slots.
use anyhow::{ensure, Result};
use std::sync::atomic::{AtomicU32, Ordering};
pub const W: usize = 1920;
pub const H: usize = 1080;
pub const FRAME: usize = W * H * 3 / 2;
const STEP: usize = (FRAME + 32 + 31) & !31;
const FIRST: usize = 96;
pub const SIZE: usize = FIRST + 3 * STEP;

#[repr(C, align(8))]
struct Header {
    write: AtomicU32,
    read: AtomicU32,
    state: AtomicU32,
    offsets: [u32; 3],
    kind: u32,
    w: u32,
    h: u32,
    pad: u32,
    interval: u64,
    reserved: [u32; 8],
}
const _: () = assert!(size_of::<Header>() == 80 && std::mem::offset_of!(Header, interval) == 40);
pub struct Queue {
    base: *mut u8,
}
impl Queue {
    /// # Safety
    /// Caller owns an exclusively created 8-byte aligned, zeroed SIZE-byte mapping until stop().
    pub unsafe fn init(base: *mut u8) -> Self {
        let header = Header {
            write: 0.into(),
            read: 0.into(),
            state: 0.into(),
            offsets: std::array::from_fn(|i| (FIRST + i * STEP) as u32),
            kind: 0,
            w: W as u32,
            h: H as u32,
            pad: 0,
            interval: 333333,
            reserved: [0; 8],
        };
        base.cast::<Header>().write(header);
        (*base.cast::<Header>()).state.store(1, Ordering::Release);
        Self { base }
    }
    pub fn write(&mut self, frame: &[u8], timestamp: u64) -> Result<()> {
        ensure!(frame.len() == FRAME, "VIDEO_PROCESS_FAILED");
        unsafe {
            let h = &*self.base.cast::<Header>();
            let inc = h.write.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
            let slot = self.base.add(FIRST + (inc % 3) as usize * STEP);
            slot.cast::<u64>().write(timestamp);
            std::ptr::copy_nonoverlapping(frame.as_ptr(), slot.add(32), FRAME);
            h.read.store(inc, Ordering::Release);
            h.state.store(2, Ordering::Release);
        }
        Ok(())
    }
    pub fn stop(&mut self) {
        unsafe {
            (*self.base.cast::<Header>())
                .state
                .store(3, Ordering::Release)
        }
    }
}
pub struct Frame(pub Vec<u8>);
impl Frame {
    pub fn black() -> Result<Self> {
        let mut v = vec![128; FRAME];
        v[..W * H].fill(16);
        Ok(Self(v))
    }
}
pub fn fit(w: usize, h: usize, rotation: u16) -> (usize, usize) {
    let (mw, mh) = if matches!(rotation, 90 | 270) {
        (H, W)
    } else {
        (W, H)
    };
    if w * mh > h * mw {
        (mw, (((h * mw + w / 2) / w) & !1).clamp(2, mh))
    } else {
        ((((w * mh + h / 2) / h) & !1).clamp(2, mw), mh)
    }
}
pub struct Nv12<'a> {
    pub y: &'a [u8],
    pub uv: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub y_stride: usize,
    pub uv_stride: usize,
    pub full: bool,
}
fn limited(c: u8, chroma: bool) -> u8 {
    let (low, span) = if chroma { (16, 224) } else { (16, 219) };
    (low + (u32::from(c) * span + 127) / 255) as u8
}
fn axis(i: usize, src: usize, dst: usize) -> (usize, usize, u32) {
    let pos = ((2 * i + 1) * src * 128 / dst).saturating_sub(128);
    let a = (pos >> 8).min(src - 1);
    (a, (a + 1).min(src - 1), (pos & 255) as u32)
}
impl Nv12<'_> {
    pub fn render(&self, rotation: u16) -> Result<Frame> {
        let (w, h) = (self.width, self.height);
        ensure!(
            (2..=4096).contains(&w)
                && (2..=4096).contains(&h)
                && w % 2 == 0
                && h % 2 == 0
                && self.y_stride >= w
                && self.uv_stride >= w
                && self.y.len() / self.y_stride >= h
                && self.uv.len() / self.uv_stride >= h / 2,
            "VIDEO_PROCESS_FAILED"
        );
        let (dw, dh) = fit(w, h, rotation);
        let (rw, rh) = if matches!(rotation, 90 | 270) {
            (dh, dw)
        } else {
            (dw, dh)
        };
        let (ox, oy) = (((W - rw) / 2) & !1, ((H - rh) / 2) & !1);
        let mut out = Frame::black()?;
        for (src, stride, base, b) in [
            (self.y, self.y_stride, 0, 1),
            (self.uv, self.uv_stride, W * H, 2),
        ] {
            let (sw, sh, tw, th) = (w / b, h / b, dw / b, dh / b);
            let start = base + oy / b * W + ox;
            let xs: Vec<_> = (0..tw).map(|i| axis(i, sw, tw)).collect();
            for j in 0..th {
                let (y0, y1, fy) = axis(j, sh, th);
                if sw == tw && sh == th && rotation == 0 && !self.full {
                    out.0[start + j * W..start + j * W + dw]
                        .copy_from_slice(&src[j * stride..j * stride + dw]);
                    continue;
                }
                for (i, &(x0, x1, fx)) in xs.iter().enumerate() {
                    let (x, y) = match rotation {
                        90 => (th - 1 - j, i),
                        180 => (tw - 1 - i, th - 1 - j),
                        270 => (j, tw - 1 - i),
                        _ => (i, j),
                    };
                    let dst = start + y * W + x * b;
                    for k in 0..b {
                        let pixel = |x: usize, y: usize| src[y * stride + x * b + k] as u32;
                        let v = if sw == tw && sh == th {
                            pixel(i, j)
                        } else if sw == 2 * tw && sh == 2 * th {
                            (pixel(i * 2, j * 2)
                                + pixel(i * 2 + 1, j * 2)
                                + pixel(i * 2, j * 2 + 1)
                                + pixel(i * 2 + 1, j * 2 + 1)
                                + 2)
                                / 4
                        } else {
                            let row = |y| pixel(x0, y) * (256 - fx) + pixel(x1, y) * fx;
                            (row(y0) * (256 - fy) + row(y1) * fy + 32768) >> 16
                        } as u8;
                        out.0[dst + k] = if self.full { limited(v, b == 2) } else { v };
                    }
                }
            }
        }
        Ok(out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_publish_wrap_and_stop() {
        assert_eq!(
            (
                size_of::<Header>(),
                align_of::<Header>(),
                std::mem::offset_of!(Header, interval)
            ),
            (80, 8, 40)
        );
        assert_eq!(SIZE, 9_331_392);
        let mut memory = vec![0u64; SIZE / 8 + 1];
        let ptr = memory.as_mut_ptr().cast::<u8>();
        let mut q = unsafe { Queue::init(ptr) };
        let u32at = |i: usize| unsafe { ptr.add(i).cast::<u32>().read_volatile() };
        let u64at = |i: usize| unsafe { ptr.add(i).cast::<u64>().read_volatile() };
        assert_eq!(u32at(8), 1);
        assert_eq!(u32at(36), 0);
        assert_eq!(u64at(40), 333333);
        assert_eq!(
            [u32at(12), u32at(16), u32at(20)],
            [96, 3_110_528, 6_220_960]
        );
        assert!(q.write(&[0], 0).is_err());
        assert_eq!(u32at(4), 0);
        for n in 1..=4 {
            q.write(&vec![n as u8; FRAME], n as u64 * 777).unwrap();
            let off = u32at(12 + (n % 3) as usize * 4) as usize;
            assert_eq!((u32at(0), u32at(4), u32at(8)), (n, n, 2));
            assert_eq!(u64at(off), n as u64 * 777);
            assert_eq!(u32at(off + 32 + FRAME - 4), n * 0x01010101);
        }
        unsafe {
            (*ptr.cast::<Header>())
                .write
                .store(u32::MAX, Ordering::Relaxed)
        };
        q.write(&vec![0; FRAME], 100).unwrap();
        assert_eq!(u32at(4), 0);
        assert_eq!(u64at(96), 100);
        q.stop();
        assert_eq!(u32at(8), 3);
        assert_eq!(memory[SIZE / 8], 0);
    }
    #[test]
    fn area_downsample_and_full_range() {
        let mut y = vec![255; 3840 * 2160];
        y[..2].copy_from_slice(&[0, 100]);
        y[3840..3842].copy_from_slice(&[20, 80]);
        let uv = [0, 255].repeat(1920 * 1080);
        let mut src = Nv12 {
            y: &y,
            uv: &uv,
            width: 3840,
            height: 2160,
            y_stride: 3840,
            uv_stride: 3840,
            full: true,
        };
        let f = src.render(0).unwrap();
        assert_eq!(&f.0[..2], &[59, 235]);
        assert_eq!(&f.0[W * H..W * H + 2], &[16, 240]);
        src.uv_stride = 3839;
        assert!(src.render(0).is_err());
    }
    #[test]
    fn rotations_keep_uv_pairs_and_ignore_padding() {
        let y = [
            20, 20, 40, 40, 255, 255, 20, 20, 40, 40, 255, 255, 60, 60, 80, 80, 255, 255, 60, 60,
            80, 80, 255, 255,
        ];
        let uv = [
            10, 11, 20, 21, 255, 255, 255, 255, 30, 31, 40, 41, 255, 255, 255, 255,
        ];
        let src = Nv12 {
            y: &y,
            uv: &uv,
            width: 4,
            height: 4,
            y_stride: 6,
            uv_stride: 8,
            full: false,
        };
        for (rot, c) in [(0, 10), (90, 30), (180, 40), (270, 20)] {
            let f = src.render(rot).unwrap();
            assert_eq!(f.0[0], 16);
            assert_eq!(f.0[420], 2 * c);
            assert_eq!(&f.0[W * H + 420..W * H + 422], &[c, c + 1]);
        }
        assert_eq!(fit(3840, 2160, 0), (1920, 1080));
        assert_eq!(fit(3840, 2160, 90), (1080, 608));
        assert_eq!(
            [
                limited(0, false),
                limited(255, false),
                limited(128, true),
                limited(255, true)
            ],
            [16, 235, 128, 240]
        );
    }
}
