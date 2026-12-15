//! Validate the active parameter chain before asking the OS to allocate a decode surface.
//! Android camera encoders supply a single active chain. Reject unresolved references.
use super::{Codec, Format};
use anyhow::{bail, ensure, Context, Result};

struct Bits {
    data: Vec<u8>,
    pos: usize,
}
impl Bits {
    fn new(data: &[u8]) -> Self {
        let mut bytes = Vec::new();
        let mut zeros = 0;
        for &b in data.iter().take(65535) {
            if b == 3 && zeros >= 2 {
                zeros = 0;
                continue;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            bytes.push(b);
        }
        Self {
            data: bytes,
            pos: 0,
        }
    }
    fn read(&mut self, n: usize) -> Result<u32> {
        ensure!(n <= 32, "VIDEO_PROTOCOL");
        let mut v = 0;
        for _ in 0..n {
            let b = *self.data.get(self.pos / 8).context("VIDEO_PROTOCOL")?;
            v = (v << 1) | ((b >> (7 - self.pos % 8)) & 1) as u32;
            self.pos += 1;
        }
        Ok(v)
    }
    fn ue(&mut self) -> Result<u32> {
        let mut n = 0;
        while self.read(1)? == 0 {
            n += 1;
            ensure!(n <= 24, "VIDEO_PROTOCOL");
        }
        Ok((1 << n) - 1 + self.read(n)?)
    }
    fn crop(&mut self, w: u32, h: u32) -> Result<[u32; 2]> {
        ensure!(w <= 4096 && h <= 4096, "VIDEO_FORMAT_UNSUPPORTED");
        let (mut dx, mut dy) = (0, 0);
        if self.read(1)? != 0 {
            dx = 2 * (self.ue()? + self.ue()?);
            dy = 2 * (self.ue()? + self.ue()?);
        }
        ensure!(w > dx && h > dy, "VIDEO_PROTOCOL");
        Ok([w - dx, h - dy])
    }
    fn avc(&mut self) -> Result<(u32, [u32; 2])> {
        let profile = self.read(8)?;
        self.read(16)?;
        let id = self.ue()?;
        ensure!(id <= 31, "VIDEO_PROTOCOL");
        match profile {
            66 | 77 | 88 => {}
            100 | 110 | 122 | 244 => {
                ensure!(
                    self.ue()? == 1 && self.ue()? == 0 && self.ue()? == 0,
                    "VIDEO_FORMAT_UNSUPPORTED"
                );
                self.read(1)?;
                if self.read(1)? != 0 {
                    for i in 0..8 {
                        if self.read(1)? == 0 {
                            continue;
                        }
                        let mut scale = 8i32;
                        for _ in 0..if i < 6 { 16 } else { 64 } {
                            if scale == 0 {
                                break;
                            }
                            let n = self.ue()? as i32;
                            let delta = if n % 2 == 0 { -n / 2 } else { (n + 1) / 2 };
                            scale = (scale + delta).rem_euclid(256);
                        }
                    }
                }
            }
            _ => bail!("VIDEO_FORMAT_UNSUPPORTED"),
        }
        self.ue()?;
        match self.ue()? {
            0 => {
                self.ue()?;
            }
            1 => {
                self.read(1)?;
                self.ue()?;
                self.ue()?;
                let n = self.ue()?;
                ensure!(n <= 255, "VIDEO_PROTOCOL");
                for _ in 0..n {
                    self.ue()?;
                }
            }
            2 => {}
            _ => bail!("VIDEO_PROTOCOL"),
        }
        self.ue()?;
        self.read(1)?;
        let w = 16 * (self.ue()? + 1);
        let h = 16 * (self.ue()? + 1);
        ensure!(self.read(1)? == 1, "VIDEO_FORMAT_UNSUPPORTED");
        self.read(1)?;
        Ok((id, self.crop(w, h)?))
    }
    fn hevc(&mut self, vps: u32) -> Result<(u32, [u32; 2])> {
        ensure!(self.read(4)? == vps, "VIDEO_PROTOCOL");
        let layers = self.read(3)? as usize;
        ensure!(layers <= 6, "VIDEO_PROTOCOL");
        self.read(1)?;
        // profile_tier_level: general profile + constraints + level, then sublayer flags.
        self.pos += 96;
        let mut skip = 0;
        for _ in 0..layers {
            skip += 88 * self.read(1)? + 8 * self.read(1)?;
        }
        if layers > 0 {
            self.pos += (8 - layers) * 2;
        }
        self.pos += skip as usize;
        let id = self.ue()?;
        ensure!(id < 16 && self.ue()? == 1, "VIDEO_FORMAT_UNSUPPORTED");
        let w = self.ue()?;
        let h = self.ue()?;
        let size = self.crop(w, h)?;
        ensure!(
            self.ue()? == 0 && self.ue()? == 0,
            "VIDEO_FORMAT_UNSUPPORTED"
        );
        Ok((id, size))
    }
}
pub(super) fn check(f: &Format, slice: &[u8]) -> Result<()> {
    let p = &f.params;
    let mut pic = Bits::new(&slice[..slice.len().min(32)]);
    let (id, size, mut pps) = match f.codec {
        Codec::Avc => {
            let (id, size) = Bits::new(&p[0][1..]).avc()?;
            pic.read(8)?;
            pic.ue()?;
            pic.ue()?;
            (id, size, Bits::new(&p[1][1..]))
        }
        Codec::Hevc => {
            let vps = Bits::new(&p[0][2..]).read(4)?;
            let (id, size) = Bits::new(&p[1][2..]).hevc(vps)?;
            pic.read(18)?;
            (id, size, Bits::new(&p[2][2..]))
        }
    };
    ensure!(size == f.size, "VIDEO_FORMAT_UNSUPPORTED");
    let pps_id = pps.ue()?;
    ensure!(
        pps_id < 256 && pps.ue()? == id && pic.ue()? == pps_id,
        "VIDEO_PROTOCOL"
    );
    Ok(())
}
#[test]
fn truncated_and_overlong_golomb() {
    assert!(Bits::new(&[0; 20]).ue().is_err());
    assert!(Bits::new(&[0]).avc().is_err());
    assert!(Bits::new(&[0; 2]).hevc(0).is_err());
}
