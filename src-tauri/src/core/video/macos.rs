use super::super::video_stream::Unit;
use anyhow::{bail, ensure, Result};
use std::{
    ffi::c_void,
    ptr, thread,
    time::{Duration, Instant},
};
type Handle = *mut c_void;
extern "C" {
    fn pc_probe() -> i32;
    fn pc_decoder(
        p: *const *const u8,
        s: *const usize,
        n: i32,
        w: i32,
        h: i32,
        force: bool,
        d: *mut Handle,
        hw: *mut bool,
    ) -> i32;
    fn pc_decode(
        d: Handle,
        data: *const u8,
        n: usize,
        pts: i64,
        key: bool,
        out: *mut Handle,
    ) -> i32;
    fn pc_free(d: Handle);
    fn pc_black(out: *mut Handle) -> i32;
    fn pc_pixel_free(b: Handle);
    fn pc_open(s: *mut Handle, probe: bool) -> i32;
    fn pc_push(s: Handle, b: Handle, fps: i32) -> i32;
    fn pc_check(s: Handle) -> i32;
    fn pc_close(s: Handle) -> i32;
    fn pc_removed() -> u32;
    #[cfg(test)]
    fn pc_inspect(b: Handle, x: i32, y: i32, p: *mut u8) -> u32;
    #[cfg(test)]
    fn pc_counts(p: *mut u64);
}
fn status(n: i32, stage: &str) -> Result<()> {
    match n {
        0 => Ok(()),
        -20 => bail!("VCAM_MISSING"),
        -21 => bail!("VCAM_BUSY"),
        -22 => bail!("VCAM_INCOMPATIBLE"),
        -13 => bail!("VIDEO_COLOR_UNSUPPORTED"),
        _ => bail!("{stage} ({n})"),
    }
}
pub fn probe() -> Result<()> {
    status(unsafe { pc_probe() }, "VCAM_MISSING")
}
pub struct Frame(Handle);
// Only completed, immutable CVPixelBuffers cross to the single writer. The +1 moves with Frame.
unsafe impl Send for Frame {}
impl Frame {
    pub fn black() -> Result<Self> {
        let mut f = Self(ptr::null_mut());
        status(unsafe { pc_black(&mut f.0) }, "VIDEO_PROCESS_FAILED")?;
        Ok(f)
    }
}
impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { pc_pixel_free(self.0) }
    }
}
pub struct Decoder {
    d: Handle,
    hardware: bool,
}
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { pc_free(self.d) }
    }
}
impl Decoder {
    pub fn new(u: &Unit, _rotation: u16, _fps: u32, force: bool) -> Result<Self> {
        let params = &u.format.params;
        let p: Vec<_> = params.iter().map(|p| p.as_ptr()).collect();
        let sizes: Vec<_> = params.iter().map(Vec::len).collect();
        let [w, h] = u.format.size;
        let mut d = Self {
            d: ptr::null_mut(),
            hardware: false,
        };
        status(
            unsafe {
                pc_decoder(
                    p.as_ptr(),
                    sizes.as_ptr(),
                    p.len() as i32,
                    w as i32,
                    h as i32,
                    force,
                    &mut d.d,
                    &mut d.hardware,
                )
            },
            "VIDEO_DECODER_UNAVAILABLE",
        )?;
        Ok(d)
    }
    pub fn backend(&self) -> &'static str {
        if self.hardware {
            "VideoToolbox 硬解"
        } else {
            "VideoToolbox 软件"
        }
    }
    pub fn decode(&mut self, u: &Unit) -> Result<Option<Frame>> {
        let mut frame = Frame(ptr::null_mut());
        status(
            unsafe {
                pc_decode(
                    self.d,
                    u.data.as_ptr(),
                    u.data.len(),
                    u.pts,
                    u.key,
                    &mut frame.0,
                )
            },
            "VIDEO_DECODE_FAILED",
        )?;
        Ok((!frame.0.is_null()).then_some(frame))
    }
}
pub struct Sink {
    s: Handle,
    fps: u32,
    pub sent: u32,
    pub full: u32,
    progress: Instant,
    last: u32,
    check: Instant,
}
fn stalled(sent: u32, removed: u32, elapsed: Duration) -> bool {
    (removed == 0 || removed != sent) && elapsed >= Duration::from_millis(500)
}

#[test]
fn first_ack_and_stalled_queue_deadlines() {
    let limit = Duration::from_millis(500);
    assert!(stalled(0, 0, limit));
    assert!(stalled(1, 0, limit));
    assert!(!stalled(1, 1, limit));
    assert!(!stalled(2, 1, Duration::from_millis(499)));
    assert!(stalled(2, 1, limit));
}
impl Sink {
    pub fn open(fps: u32, probe: bool) -> Result<Self> {
        let now = Instant::now();
        let mut sink = Self {
            s: ptr::null_mut(),
            fps,
            sent: 0,
            full: 0,
            last: 0,
            progress: now,
            check: now,
        };
        status(unsafe { pc_open(&mut sink.s, probe) }, "VCAM_BUSY")?;
        Ok(sink)
    }
    pub fn push(&mut self, b: &Frame) -> Result<bool> {
        let n = unsafe { pc_push(self.s, b.0, self.fps as i32) };
        if n == 1 {
            self.full += 1;
            return Ok(false);
        }
        status(n, "VCAM_SINK_STALLED")?;
        if self.sent == self.last && self.last != 0 {
            self.progress = Instant::now();
        }
        self.sent = self.sent.wrapping_add(1);
        Ok(true)
    }
    pub fn healthy(&mut self) -> Result<bool> {
        let removed = unsafe { pc_removed() };
        if self.last != removed {
            self.last = removed;
            self.progress = Instant::now();
        }
        ensure!(
            !stalled(self.sent, self.last, self.progress.elapsed()),
            "VCAM_SINK_STALLED"
        );
        if self.check.elapsed() >= Duration::from_millis(200) {
            status(unsafe { pc_check(self.s) }, "VCAM_MISSING")?;
            self.check = Instant::now();
        }
        Ok(removed != 0)
    }
    pub fn close(&mut self) -> Result<()> {
        if !self.s.is_null() {
            let s = std::mem::replace(&mut self.s, ptr::null_mut());
            let deadline = Instant::now() + Duration::from_millis(100);
            while unsafe { pc_removed() } != self.sent && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            status(unsafe { pc_close(s) }, "VCAM_STOP_FAILED")?;
        }
        Ok(())
    }
}
impl Drop for Sink {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests;
