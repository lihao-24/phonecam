use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    pub schema: u32,
    pub serial: String,
    pub wifi: BTreeMap<String, String>,
    pub source: String,
    pub output: String,
    pub gain: f32,
    pub noise_gate_db: f32,
    pub muted: bool,
    pub camera_id: String,
    pub capture_size: String,
    pub fps: u32,
    pub codec: String,
    pub bitrate: u32,
    pub rotation: u16,
    pub mirror: bool,
    pub zoom: f32,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            schema: 2,
            serial: String::new(),
            wifi: BTreeMap::new(),
            source: "mic-voice-communication".into(),
            output: String::new(),
            gain: 1.,
            noise_gate_db: -60.,
            muted: false,
            camera_id: "0".into(),
            capture_size: "3840x2160".into(),
            fps: 30,
            codec: if cfg!(windows) { "h264" } else { "h265" }.into(),
            bitrate: if cfg!(windows) { 30 } else { 20 },
            rotation: 0,
            mirror: false,
            zoom: 1.,
        }
    }
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.source.as_str(), "mic" | "mic-voice-communication")
                && (0.0..=3.0).contains(&self.gain)
                && (-90.0..=0.0).contains(&self.noise_gate_db),
            "音频参数无效"
        );
        ensure!(
            matches!(
                self.capture_size.as_str(),
                "3840x2160" | "1920x1080" | "1280x720"
            ) && matches!(self.codec.as_str(), "h264" | "h265")
                && matches!(self.rotation, 0 | 90 | 180 | 270)
                && (1..=120).contains(&self.fps)
                && (1..=100).contains(&self.bitrate)
                && (0.1..=100.).contains(&self.zoom)
                && !self.camera_id.trim().is_empty()
                && self.camera_id.len() <= 128
                && self
                    .camera_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_- .".contains(&b)),
            "视频参数无效"
        );
        Ok(())
    }
    pub fn load(dir: &Path) -> Result<Self> {
        let p = dir.join("config.json");
        if !p.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read(&p)?;
        let v: serde_json::Value = serde_json::from_slice(&raw)?;
        let version = v.get("schema").and_then(|n| n.as_u64()).unwrap_or(1);
        ensure!(version <= 2, "配置版本过新，已保留原文件");
        let mut c: Self = serde_json::from_value(v)?;
        c.validate()?;
        if version < 2 || (cfg!(windows) && c.codec == "h265") {
            let backup = dir.join("config.v1.backup.json");
            if !backup.exists() {
                atomic(&backup, &raw)?;
            } else if fs::read(&backup)? != raw {
                atomic(
                    &dir.join(format!("config.{}.backup.json", uuid::Uuid::new_v4())),
                    &raw,
                )?;
            }
            c.schema = 2;
            if cfg!(windows) {
                if c.capture_size == "3840x2160" {
                    c.fps = c.fps.min(30);
                }
                c.codec = "h264".into();
            }
            c.save(dir)?;
        }
        Ok(c)
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        self.validate()?;
        write_json(&dir.join("config.json"), self)
    }
}
pub fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
    fs::write(&tmp, data)?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(tmp);
        return Err(e.into());
    }
    Ok(())
}
pub fn write_json(path: &Path, data: &impl Serialize) -> Result<()> {
    atomic(path, &serde_json::to_vec_pretty(data)?)
}

#[test]
fn migrates_once_without_touching_legacy_backup() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path();
    let old=br#"{"obs_tray":true,"portable":"legacy","output_size":"1280x720","codec":"h265","gain":1.75,"wifi":{"mock":"test"},"muted":true,"camera_id":"3"}"#;
    fs::write(p.join("config.json"), old).unwrap();
    for _ in 0..2 {
        let c = Config::load(p).unwrap();
        assert!(c.muted);
        assert_eq!(c.gain, 1.75);
        assert_eq!(c.wifi["mock"], "test");
        assert_eq!(c.camera_id, "3");
        assert_eq!(fs::read(p.join("config.v1.backup.json")).unwrap(), old);
        assert!(!fs::read_to_string(p.join("config.json"))
            .unwrap()
            .contains("obs_tray"));
    }
    assert_eq!(fs::read_dir(p).unwrap().count(), 2);
}
