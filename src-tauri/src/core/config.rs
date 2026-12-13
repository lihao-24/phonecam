use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    pub serial: String,
    pub wifi: BTreeMap<String, String>,
    pub source: String,
    pub output: String,
    pub gain: f32,
    pub noise_gate_db: f32,
    pub muted: bool,
    pub camera_id: String,
    pub capture_size: String,
    pub output_size: String,
    pub fps: u32,
    pub codec: String,
    pub bitrate: u32,
    pub rotation: u16,
    pub mirror: bool,
    pub zoom: f32,
    pub obs_tray: bool,
    pub portable: String,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            serial: String::new(),
            wifi: BTreeMap::new(),
            source: "mic-voice-communication".into(),
            output: String::new(),
            gain: 1.,
            noise_gate_db: -60.,
            muted: false,
            camera_id: "0".into(),
            capture_size: "3840x2160".into(),
            output_size: "1920x1080".into(),
            fps: 30,
            codec: "h265".into(),
            bitrate: 20,
            rotation: 0,
            mirror: false,
            zoom: 1.,
            obs_tray: false,
            portable: String::new(),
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
            ) && matches!(self.output_size.as_str(), "1920x1080" | "1280x720")
                && matches!(self.codec.as_str(), "h264" | "h265")
                && matches!(self.rotation, 0 | 90 | 180 | 270)
                && (1..=120).contains(&self.fps)
                && (1..=100).contains(&self.bitrate)
                && (0.1..=100.).contains(&self.zoom)
                && !self.camera_id.is_empty()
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
        let c: Self = serde_json::from_slice(&fs::read(p)?)?;
        c.validate()?;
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
