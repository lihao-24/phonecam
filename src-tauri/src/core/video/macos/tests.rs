use super::*;
use crate::core::video_stream::{Codec, Demuxer};
use std::{collections::HashSet, process::Command};

fn generate(codec: Codec, source: &str, n: usize) -> Vec<u8> {
    let hevc = codec == Codec::Hevc;
    let (enc, opts, fmt) = if hevc {
        ("libx265", "-x265-params", "hevc")
    } else {
        ("libx264", "-x264-params", "h264")
    };
    let settings = if hevc {
        "aud=1:repeat-headers=1:keyint=30:scenecut=0:bframes=0:open-gop=0:log-level=error:pools=4"
    } else {
        "aud=1:repeat-headers=1:keyint=30:scenecut=0:bframes=0"
    };
    let out = Command::new("/opt/homebrew/bin/ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            source,
            "-frames:v",
            &n.to_string(),
            "-an",
            "-pix_fmt",
            "yuv420p",
            "-color_range",
            "tv",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-c:v",
            enc,
            "-preset",
            "ultrafast",
            "-tune",
            "zerolatency",
            "-b:v",
            if hevc { "20M" } else { "30M" },
            opts,
            settings,
            "-f",
            fmt,
            "pipe:1",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}
// Independent Annex-B fixture writer. Never uses the production demuxer's flags or NAL parser.
fn wire(codec: Codec, src: &str, w: u32, h: u32, n: usize) -> Vec<u8> {
    let data = generate(codec, src, n);
    let mut wire = vec![0];
    wire.extend(codec.name().as_bytes());
    for word in [0x80000000, w, h] {
        wire.extend(word.to_be_bytes());
    }
    let mut indices: Vec<_> = data
        .windows(3)
        .enumerate()
        .filter_map(|(i, p)| (p == [0, 0, 1]).then_some(i))
        .collect();
    indices.push(data.len());
    let mut frames = 0;
    let mut config = vec![];
    let mut au = vec![];
    let mut key = false;
    let mut emit = |c: &mut Vec<u8>, a: &mut Vec<u8>, idr: bool| {
        if a.is_empty() {
            return;
        }
        if !c.is_empty() {
            wire.extend(0x4000000000000000_u64.to_be_bytes());
            wire.extend((c.len() as u32).to_be_bytes());
            wire.append(c);
        }
        let pts = frames as u64 * 1_000_000 / 30;
        wire.extend((pts | if idr { 0x2000000000000000 } else { 0 }).to_be_bytes());
        wire.extend((a.len() as u32).to_be_bytes());
        wire.append(a);
        frames += 1;
    };
    for ix in indices.windows(2) {
        let nal = &data[ix[0] + 3..ix[1]];
        let (av, ps, idr) = if codec == Codec::Avc {
            let t = nal[0] & 31;
            (t == 9, t == 7 || t == 8, t == 5)
        } else {
            let t = (nal[0] >> 1) & 63;
            (t == 35, (32..=34).contains(&t), t == 19 || t == 20)
        };
        if av {
            emit(&mut config, &mut au, key);
            key = false;
            continue;
        }
        key |= idr;
        let target = if ps { &mut config } else { &mut au };
        target.extend([0, 0, 0, 1]);
        target.extend(nal);
    }
    emit(&mut config, &mut au, key);
    assert_eq!(frames, n);
    wire
}
fn pixel(f: &Frame, x: i32, y: i32) -> (u32, [u8; 4]) {
    let mut b = [0; 4];
    let id = unsafe { pc_inspect(f.0, x, y, b.as_mut_ptr()) };
    assert_ne!(id, 0);
    (id, b)
}
fn counts() -> [u64; 5] {
    let mut a = [0; 5];
    unsafe { pc_counts(a.as_mut_ptr()) };
    a
}
fn stream(c: Codec, live: bool) {
    let data = wire(c, "testsrc2=size=3840x2160:rate=30", 3840, 2160, 180);
    let mut input = Demuxer::new(data.as_slice(), c, true).unwrap();
    let mut ids = HashSet::new();
    let mut dec = None;
    let mut sink = live.then(|| Sink::open(30, true).unwrap());
    let before = counts();
    let mut start = Instant::now();
    let mut colors = HashSet::new();
    for i in 0..180 {
        let au = input.next().unwrap();
        let d = dec.get_or_insert_with(|| Decoder::new(&au, 0, 30, true).unwrap());
        assert!(d.hardware);
        let frame = d.decode(&au).unwrap().unwrap();
        let (id, color) = pixel(&frame, 960, 540);
        ids.insert(id);
        colors.insert(color);
        if let Some(s) = &mut sink {
            if i == 0 {
                start = Instant::now();
            }
            thread::sleep(
                (start + Duration::from_secs_f64(i as f64 / 30.))
                    .saturating_duration_since(Instant::now()),
            );
            assert!(s.push(&frame).unwrap());
            s.healthy().unwrap();
        }
    }
    assert!(ids.len() <= 5);
    assert!(colors.len() > 1, "test pattern is frozen");
    println!(
        "{c:?} hardware=true converted=180 1920x1080 BGRA IOSurfaces={}",
        ids.len()
    );
    if let Some(mut s) = sink.take() {
        s.close().unwrap();
        assert_eq!(s.sent, 180);
        assert_eq!(s.full, 0);
        assert_eq!(unsafe { pc_removed() }, s.sent);
        let after = counts();
        assert_eq!(after[4], 0);
        println!("{c:?} sent={} callbacks={} queueFull={} stopErr=0 invalidated={} released={} RSS={} ports={}",s.sent,unsafe{pc_removed()},s.full,after[0]-before[0],after[1]-before[1],after[2],after[3]);
        assert_eq!(after[1] - before[1], 180);
    }
}
#[test]
#[ignore = "requires Apple hardware and local ffmpeg, no camera"]
fn synthetic_memory_4k() {
    for c in [Codec::Hevc, Codec::Avc] {
        stream(c, false);
        let data = wire(c, "color=white:size=1440x1080:rate=30", 1440, 1080, 1);
        let u = Demuxer::new(data.as_slice(), c, true)
            .unwrap()
            .next()
            .unwrap();
        let f = Decoder::new(&u, 0, 30, true)
            .unwrap()
            .decode(&u)
            .unwrap()
            .unwrap();
        for x in [0, 220, 1700, 1919] {
            let b = pixel(&f, x, 500).1;
            assert_eq!(b, [0, 0, 0, 255]);
        }
        for x in [260, 960, 1660] {
            let b = pixel(&f, x, 500).1;
            assert!(b.iter().all(|v| *v >= 250), "{b:?}");
        }
        let red = wire(
            c,
            "color=red:size=640x480:rate=30,colorspace=iall=bt601-6-625:all=bt709:fast=1",
            640,
            480,
            1,
        );
        let u = Demuxer::new(red.as_slice(), c, true)
            .unwrap()
            .next()
            .unwrap();
        let f = Decoder::new(&u, 0, 30, true)
            .unwrap()
            .decode(&u)
            .unwrap()
            .unwrap();
        let bgra = pixel(&f, 960, 540).1;
        assert!(
            bgra[0] < 8 && bgra[1] < 8 && bgra[2] >= 247 && bgra[3] == 255,
            "{bgra:?}"
        );
        println!("{c:?} 4:3 Fit black borders, white reference and BT.709 red {bgra:?} passed");
    }
}
#[test]
#[ignore = "publishes synthetic patterns to the installed OBS CMIO sink only"]
fn synthetic_cmio_4k() {
    assert_eq!(std::env::var("PHONECAM_TEST_CMIO").as_deref(), Ok("1"));
    probe().unwrap();
    for c in [Codec::Hevc, Codec::Avc] {
        stream(c, true);
    }
    let f = Frame::black().unwrap();
    let before = counts();
    let mut samples = vec![];
    for _ in 0..20 {
        let mut s = Sink::open(30, true).unwrap();
        for _ in 0..3 {
            assert!(s.push(&f).unwrap());
            thread::sleep(Duration::from_millis(34));
        }
        s.close().unwrap();
        assert_eq!(unsafe { pc_removed() }, 3);
        let sample = counts();
        assert_eq!(sample[4], 0);
        samples.push(sample);
    }
    let end = counts();
    println!(
        "20 starts × 3 frames, stopErr=0 full=0 released={} rss/ports/active {:?} → {:?}, series {:?}",
        end[1] - before[1],
        &before[2..],
        &end[2..],
        samples.iter().map(|s| (s[2], s[3])).collect::<Vec<_>>()
    );
    assert_eq!(end[1] - before[1], 60);
    assert!(end[2] <= samples[3][2] + 16 * 1024 * 1024);
    assert!(end[3] <= samples[3][3] + 8);
}
