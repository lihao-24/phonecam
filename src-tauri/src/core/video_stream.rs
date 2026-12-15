//! scrcpy 5.1. A session record and a packet header share the same 12 bytes.
mod params;
use anyhow::{bail, ensure, Context, Result};
use std::io::Read;
const CONFIG: u64 = 1 << 62;
const KEY: u64 = 1 << 61;
const MAX_CONFIG: usize = 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Codec {
    Avc,
    Hevc,
}
impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Self::Avc => "h264",
            Self::Hevc => "h265",
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    pub codec: Codec,
    pub size: [u32; 2],
    pub params: Vec<Vec<u8>>,
    pub epoch: u64,
}
pub struct Unit {
    pub format: Format,
    pub pts: i64,
    pub key: bool,
    pub data: Vec<u8>,
}
pub struct Demuxer<R> {
    reader: R,
    format: Format,
    base: Option<u64>,
    length_prefix: bool,
}
fn header(r: &mut impl Read, codec: Codec) -> Result<()> {
    let mut h = [0; 5];
    r.read_exact(&mut h).context("VIDEO_HANDSHAKE")?;
    ensure!(h[0] == 0, "VIDEO_HANDSHAKE");
    match &h[1..] {
        [0, 0, 0, 0] => bail!("VIDEO_DISABLED"),
        [0, 0, 0, 1] => bail!("REMOTE_START_FAILED"),
        id => ensure!(id == codec.name().as_bytes(), "VIDEO_CODEC_MISMATCH"),
    }
    Ok(())
}
fn nals(data: &[u8]) -> Result<Vec<&[u8]>> {
    // An extra zero before 00 00 01 belongs to the start code or trailing_zero_8bits.
    let mut parts = vec![];
    let mut start = None;
    let mut zeros = 0;
    for (i, &v) in data.iter().enumerate() {
        if v == 0 {
            zeros += 1;
            continue;
        }
        if v == 1 && zeros >= 2 {
            if let Some(begin) = start {
                ensure!(i - zeros > begin && parts.len() < 1023, "VIDEO_PROTOCOL");
                parts.push(&data[begin..i - zeros]);
            } else {
                ensure!(i == zeros, "VIDEO_PROTOCOL")
            }
            start = Some(i + 1);
        }
        zeros = 0;
    }
    let begin = start.context("VIDEO_PROTOCOL")?;
    ensure!(data.len() - zeros > begin, "VIDEO_PROTOCOL");
    parts.push(&data[begin..data.len() - zeros]);
    Ok(parts)
}
impl<R: Read> Demuxer<R> {
    pub fn new(mut reader: R, codec: Codec, length_prefix: bool) -> Result<Self> {
        header(&mut reader, codec)?;
        Ok(Self {
            reader,
            format: Format {
                codec,
                size: [0; 2],
                params: vec![vec![]; if codec == Codec::Avc { 2 } else { 3 }],
                epoch: 0,
            },
            base: None,
            length_prefix,
        })
    }
    pub fn next(&mut self) -> Result<Unit> {
        loop {
            let mut h = [0; 12];
            self.reader
                .read_exact(&mut h)
                .context("VIDEO_DISCONNECTED")?;
            let word = |i| u32::from_be_bytes(h[i..i + 4].try_into().unwrap());
            if h[0] & 128 != 0 {
                let size = [word(4), word(8)];
                ensure!(
                    matches!(word(0), 0x80000000 | 0x80000001)
                        && size.iter().all(|v| (2..=4096).contains(v) && v % 2 == 0),
                    "VIDEO_PROTOCOL"
                );
                self.format.size = size;
                self.format.epoch += 1;
                self.base = None;
                for p in &mut self.format.params {
                    p.clear()
                }
                continue;
            }
            ensure!(self.format.epoch > 0, "VIDEO_PROTOCOL");
            let flags = u64::from_be_bytes(h[..8].try_into().unwrap());
            let config = flags & CONFIG != 0;
            let size = word(8) as usize;
            ensure!(!config || flags == CONFIG, "VIDEO_PROTOCOL");
            ensure!(
                size > 0 && size <= if config { MAX_CONFIG } else { 16 * 1024 * 1024 },
                "VIDEO_PROTOCOL"
            );
            let mut buf = vec![0; size];
            self.reader.read_exact(&mut buf).context("VIDEO_PROTOCOL")?;
            if let Some(unit) = self.parse(flags, &buf)? {
                return Ok(unit);
            }
        }
    }
    fn parse(&mut self, flags: u64, buf: &[u8]) -> Result<Option<Unit>> {
        let mut idr = None;
        let mut picture = false;
        let mut media = vec![];
        let mut changed = false;
        for nal in nals(buf)? {
            ensure!(nal[0] & 128 == 0, "VIDEO_PROTOCOL");
            let (param, is_vcl, is_idr) = match self.format.codec {
                Codec::Avc => {
                    let ty = nal[0] & 31;
                    ensure!(ty != 0 && ty <= 23 && nal.len() >= 2, "VIDEO_PROTOCOL");
                    (
                        match ty {
                            7 => Some(0),
                            8 => Some(1),
                            _ => None,
                        },
                        ty <= 5,
                        ty == 5,
                    )
                }
                Codec::Hevc => {
                    ensure!(
                        nal.len() >= 3 && nal[1] & 7 != 0 && nal[0] & 1 == 0 && nal[1] & 0xf8 == 0,
                        "VIDEO_PROTOCOL"
                    );
                    let ty = (nal[0] >> 1) & 63;
                    (
                        match ty {
                            32..=34 => Some((ty - 32) as usize),
                            _ => None,
                        },
                        ty < 32,
                        matches!(ty, 19 | 20),
                    )
                }
            };
            if let Some(i) = param {
                ensure!((2..=65535).contains(&nal.len()), "VIDEO_PROTOCOL");
                if self.format.params[i] != nal {
                    self.format.params[i] = nal.to_vec();
                    changed = true
                }
            } else {
                ensure!(!is_vcl || flags != CONFIG, "VIDEO_PROTOCOL");
                picture |= is_vcl;
                if is_idr && idr.is_none() {
                    idr = Some(nal);
                }
                media.push(nal);
            }
        }
        if changed {
            self.format.epoch += 1;
            self.base = None;
        }
        if flags == CONFIG || !picture {
            return Ok(None);
        }
        let key = flags & KEY != 0 && idr.is_some();
        if self.base.is_none() && !key {
            return Ok(None);
        }
        ensure!(
            self.format.params.iter().all(|p| !p.is_empty()),
            "VIDEO_NO_IDR"
        );
        if let Some(slice) = idr {
            params::check(&self.format, slice)?;
        }
        let pts = flags & (KEY - 1);
        let delta = pts as i64 - *self.base.get_or_insert(pts) as i64;
        ensure!(delta.checked_mul(10).is_some(), "VIDEO_PROTOCOL");
        let mut data = Vec::with_capacity(buf.len() + 4096);
        if key && !self.length_prefix {
            for param in &self.format.params {
                data.extend([0, 0, 0, 1]);
                data.extend(param);
            }
        }
        for n in media {
            data.extend(if self.length_prefix {
                (n.len() as u32).to_be_bytes()
            } else {
                [0, 0, 0, 1]
            });
            data.extend(n);
        }
        Ok(Some(Unit {
            format: self.format.clone(),
            data,
            pts: delta,
            key,
        }))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const H: &[u8] = b"\0h264\x80\0\0\0\0\0\x0f\0\0\0\x08\x70";
    const P:&[u8]=b"\x00\x00\x01\x67\x42\xc0\x33\xda\x00\xf0\x01\x0f\xb0\x11\x00\x00\x03\x00\x01\x00\x00\x03\x00\x3c\x8f\x18\x32\xa0\x00\x00\x00\x01\x68\xce\x0f\xc8";
    const I: &[u8] = b"\x00\x00\x01\x65\x88\x84\x3a";
    fn push(v: &mut Vec<u8>, flags: u64, p: &[u8]) {
        v.extend(flags.to_be_bytes());
        v.extend((p.len() as u32).to_be_bytes());
        v.extend(p)
    }
    struct Short<'a>(&'a [u8]);
    impl Read for Short<'_> {
        fn read(&mut self, v: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(&mut v[..1])
        }
    }
    #[test]
    fn golden_short_reads_and_rebuild() {
        let mut v = H.to_vec();
        push(&mut v, 1 << 62, P);
        push(&mut v, 0, b"\0\0\x01\x41\x11");
        push(&mut v, (1 << 61) | 99, I);
        push(&mut v, 100, b"\0\0\x01\x41\x11");
        v.extend(&H[5..]);
        push(&mut v, CONFIG, P);
        push(&mut v, KEY, I);
        let mut d = Demuxer::new(Short(&v), Codec::Avc, true).unwrap();
        let u = d.next().unwrap();
        assert!(u.key);
        assert_eq!(u.pts, 0);
        assert_eq!(u.format.size, [3840, 2160]);
        assert_eq!(u.data, [0, 0, 0, 4, 0x65, 0x88, 0x84, 0x3a]);
        assert_eq!(d.next().unwrap().pts, 1);
        assert!(d.next().unwrap().format.epoch > u.format.epoch);
        let mut d = Demuxer::new(&v[..], Codec::Avc, false).unwrap();
        assert_eq!(&d.next().unwrap().data[..5], &[0, 0, 0, 1, 103]);
    }
    #[test]
    fn hevc_inline_and_parameter_change() {
        let mut v = H.to_vec();
        v[4] = b'5';
        for n in [1, 2] {
            let mut p=b"\x00\x00\x01\x40\x01\x0c\x01\xff\xff\x01\x60\x00\x00\x03\x00\x90\x00\x00\x03\x00\x00\x03\x00\x96\xba\x02\x40\x00\x00\x01\x42\x01\x01\x01\x60\x00\x00\x03\x00\x90\x00\x00\x03\x00\x00\x03\x00\x96\xa0\x01\xe0\x20\x02\x1c\x59\x6e\x92\x93\x0b\xc0\x5a\x02\x00\x00\x03\x00\x02\x00\x00\x03\x00\x3c\x10\x00\x00\x01\x44\x01\xc0\x71\x83\x12\x00\x00\x01\x28\x01\xad\xc0".to_vec();
            p[8] = n;
            push(&mut v, KEY, &p)
        }
        let mut d = Demuxer::new(&v[..], Codec::Hevc, true).unwrap();
        let u = d.next().unwrap();
        assert_eq!(u.data, [0, 0, 0, 4, 40, 1, 0xad, 0xc0]);
        assert!(d.next().unwrap().format.epoch > u.format.epoch);
    }
    #[test]
    fn resizes_only_on_new_session_and_valid_parameter_chain() {
        let mut wire = H.to_vec();
        push(&mut wire, CONFIG, P);
        push(&mut wire, KEY | 999, I);
        // A client resize, new 64x64 baseline SPS and PPS split across two records.
        wire.extend([128, 0, 0, 1, 0, 0, 0, 64, 0, 0, 0, 64]);
        push(
            &mut wire,
            CONFIG,
            b"\0\0\x01\x67\x42\xc0\x0a\xdc\x42\x6c\x04\x40\0\0\x03\0\x40\0\0\x0f\x23\xc4\x89\xe0",
        );
        push(&mut wire, CONFIG, b"\0\0\x01\x68\xce\x0f\xc8");
        // A false key hint cannot start the new epoch.
        push(&mut wire, KEY | 1, b"\0\0\x01\x41\x11");
        push(&mut wire, KEY | 3, I);
        let mut d = Demuxer::new(&wire[..], Codec::Avc, true).unwrap();
        let first = d.next().unwrap();
        let next = d.next().unwrap();
        assert_eq!(next.format.size, [64, 64]);
        assert!(next.format.epoch > first.format.epoch);
        assert_eq!(next.pts, 0);
        assert_eq!(next.data, first.data);
    }
    #[test]
    fn rejects_legacy_flags_oversized_config_and_unresolved_idr() {
        let fail = |v: &[u8]| {
            let mut d = Demuxer::new(v, Codec::Avc, true).unwrap();
            assert_eq!(d.next().err().unwrap().to_string(), "VIDEO_PROTOCOL")
        };
        let mut v = H.to_vec();
        push(&mut v, 1 << 63, P);
        push(&mut v, 1 << 62, I);
        fail(&v);
        let mut v = H.to_vec();
        v.extend(CONFIG.to_be_bytes());
        v.extend((MAX_CONFIG as u32 + 1).to_be_bytes());
        fail(&v);
        let mut v = H.to_vec();
        push(&mut v, CONFIG, P);
        // first_mb=0, slice_type=2, pic_parameter_set_id=1, while PPS has ID 0.
        push(&mut v, KEY, b"\0\0\x01\x65\xb5");
        fail(&v);
        let mut v = H[..5].to_vec();
        push(&mut v, CONFIG, P);
        fail(&v);
    }
    #[test]
    fn malformed_packets_are_bounded() {
        let bad = |v: &[u8]| {
            assert!(Demuxer::new(v, Codec::Avc, true)
                .and_then(|mut d| d.next())
                .is_err())
        };
        for v in [
            b"\x01h264".as_slice(),
            b"\0h265",
            b"\0\0\0\0\0",
            b"\0\0\0\0\x01",
            &H[..12],
        ] {
            bad(v)
        }
        for i in [5, 8, 9, 12] {
            let mut v = H.to_vec();
            v[i] = 0xff;
            bad(&v)
        }
        for (flag, p) in [
            (CONFIG | KEY, P),
            (CONFIG, I),
            (KEY, I),
            (KEY, &[][..]),
            (0, &[1, 2, 3][..]),
            (0, b"\0\0\x01\0\0\x01"),
            (0, b"\0\0\x01\xff\x10"),
        ] {
            let mut v = H.to_vec();
            push(&mut v, flag, p);
            bad(&v)
        }
        let mut v = H.to_vec();
        v.extend([0; 8]);
        v.extend(u32::MAX.to_be_bytes());
        bad(&v);
        let mut v = H.to_vec();
        push(&mut v, CONFIG, P);
        v.pop();
        bad(&v);
        assert!(nals(&[0, 0, 1, 1, 2].repeat(1025)).is_err());
    }
}
