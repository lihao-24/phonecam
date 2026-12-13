use super::{
    config::{atomic, write_json},
    tools::read_json,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;
pub const NAME: &str = "PhoneCam";
pub const CAMERA: &str = "PhoneCam Camera";
const CONFLICT: &str = "OBS_CONFLICT_UNMANAGED_PROFILE";
#[derive(Serialize, Deserialize)]
pub struct Manifest {
    pub scene_uuid: String,
    pub source_uuid: String,
    scene_collection_name: String,
    profile_name: String,
    root: PathBuf,
}
pub struct Target {
    pub kind: &'static str,
    pub settings: Value,
}
impl Target {
    pub fn matches(&self, kind: &Value, s: &Value) -> bool {
        kind == self.kind
            && s["window"] == self.settings["window"]
            && match self.kind {
                "screen_capture" => s["type"] == 1,
                "window_capture" => s["priority"] == 1 && s["method"] == 2,
                _ => false,
            }
    }
}
pub fn route(v: &Value) -> bool {
    v["virtual-camera"]["type2"] == 3
}
fn owned(m: &Manifest, v: &Value) -> bool {
    let Some(src) = v["sources"].as_array() else {
        return false;
    };
    src.len() == 2
        && v["name"] == NAME
        && v["groups"].as_array().is_none_or(Vec::is_empty)
        && src.iter().any(|s| {
            s["uuid"] == m.source_uuid
                && s["name"] == CAMERA
                && matches!(s["id"].as_str(), Some("screen_capture" | "window_capture"))
        })
        && src.iter().any(|s| {
            s["uuid"] == m.scene_uuid
                && s["id"] == "scene"
                && s["name"] == NAME
                && s["settings"]["items"]
                    .as_array()
                    .is_some_and(|a| a.len() == 1 && a[0]["source_uuid"] == m.source_uuid)
        })
}
pub fn prepare(
    dir: &Path,
    root: &Path,
    target: &Target,
    w: u32,
    h: u32,
    fps: u32,
) -> Result<Manifest> {
    let private = dir.join("managed_obs.json");
    let path = root.join("basic/scenes/PhoneCam.json");
    let profile = root.join("basic/profiles/PhoneCam/basic.ini");
    let exists = path.try_exists()? || profile.parent().unwrap().try_exists()?;
    let m: Manifest = if private.try_exists()? {
        serde_json::from_slice(&fs::read(&private)?).context(CONFLICT)?
    } else {
        ensure!(!exists, CONFLICT);
        Manifest {
            scene_uuid: Uuid::new_v4().to_string(),
            source_uuid: Uuid::new_v4().to_string(),
            scene_collection_name: NAME.into(),
            profile_name: NAME.into(),
            root: root.into(),
        }
    };
    ensure!(
        m.root == root && m.profile_name == NAME && m.scene_collection_name == NAME,
        CONFLICT
    );
    for entry in [&path, &profile, profile.parent().unwrap()] {
        ensure!(!entry.is_symlink(), CONFLICT);
    }
    if path.try_exists()? {
        ensure!(owned(&m, &read_json(&path).context(CONFLICT)?), CONFLICT);
    }
    if profile.parent().unwrap().try_exists()? {
        let s = fs::read_to_string(&profile).context(CONFLICT)?;
        ensure!(
            s.replace("\r\n", "\n").contains("[PhoneCam]\nManaged=true"),
            CONFLICT
        );
    }
    let item = json!({"name":CAMERA,"source_uuid":m.source_uuid,"visible":true,"locked":true,"id":1,"align":5,"bounds_type":2,"bounds_align":0,"bounds":{"x":w,"y":h},"scale":{"x":1.,"y":1.},"pos":{"x":0.,"y":0.},"scale_filter":"lanczos"});
    let scene = json!({"name":NAME,"current_scene":NAME,"current_program_scene":NAME,"scene_order":[{"name":NAME}],"virtual-camera":{"type2":3},"resolution":{"x":w,"y":h},"sources":[{"name":CAMERA,"id":target.kind,"versioned_id":target.kind,"settings":target.settings,"uuid":m.source_uuid,"muted":true},{"id":"scene","name":NAME,"uuid":m.scene_uuid,"settings":{"id_counter":1,"items":[item]}}]});
    let ini=format!("[General]\nName=PhoneCam\n\n[Video]\nBaseCX={w}\nBaseCY={h}\nOutputCX={w}\nOutputCY={h}\nFPSType=1\nFPSInt={fps}\n\n[PhoneCam]\nManaged=true\n");
    write_json(&private, &m)?;
    atomic(&profile, ini.as_bytes())?;
    write_json(&path, &scene)?;
    Ok(m)
}
const KEYS: [&str; 4] = [
    "Profile",
    "ProfileDir",
    "SceneCollection",
    "SceneCollectionFile",
];
type Pointers = BTreeMap<String, String>;
fn pointers(text: &str) -> Pointers {
    let mut basic = false;
    let mut result = Pointers::new();
    for line in text.lines() {
        if line.starts_with('[') {
            basic = line.trim() == "[Basic]";
        }
        if basic {
            if let Some((k, v)) = line.split_once('=') {
                if KEYS.contains(&k.trim()) {
                    result.insert(k.trim().into(), v.into());
                }
            }
        }
    }
    result
}
#[derive(Serialize, Deserialize)]
pub struct Backup {
    root: PathBuf,
    old: Pointers,
}
impl Backup {
    pub fn take(dir: &Path, root: &Path) -> Result<()> {
        let file = root.join("user.ini");
        if !file.try_exists()? {
            atomic(&file, b"[General]\nFirstRun=true\n")?;
            return Ok(());
        }
        let old = pointers(&fs::read_to_string(file)?);
        write_json(
            &dir.join("obs_restore.json"),
            &Self {
                root: root.into(),
                old,
            },
        )
    }
    pub fn restore(dir: &Path, external: bool) -> Result<()> {
        let saved = dir.join("obs_restore.json");
        if external || !saved.try_exists()? {
            return Ok(());
        }
        let b: Self = serde_json::from_slice(&fs::read(&saved)?)?;
        let p = b.root.join("user.ini");
        let current = fs::read_to_string(&p)?;
        let map = pointers(&current);
        if KEYS.iter().all(|k| map.get(*k).is_some_and(|s| s == NAME)) {
            let mut basic = false;
            let mut result = String::new();
            for line in current.split_inclusive('\n') {
                if line.starts_with('[') {
                    basic = line.trim() == "[Basic]";
                }
                if basic {
                    if let Some((k, _)) = line.split_once('=') {
                        if KEYS.contains(&k.trim()) {
                            if let Some(v) = b.old.get(k.trim()) {
                                result.push_str(&format!(
                                    "{k}={v}{}",
                                    if line.ends_with("\r\n") { "\r\n" } else { "\n" }
                                ));
                            }
                            continue;
                        }
                    }
                }
                result.push_str(line);
            }
            ensure!(fs::read_to_string(&p)? == current, "OBS 配置同时被修改");
            atomic(&p, result.as_bytes())?;
        }
        fs::remove_file(saved)?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ownership() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let t = Target {
            kind: "screen_capture",
            settings: json!({"type":1,"window":7}),
        };
        let create = || prepare(r, r, &t, 1920, 1080, 30);
        let m = create().unwrap();
        let second = create().unwrap();
        assert_eq!(second.scene_uuid, m.scene_uuid);
        assert_eq!(second.source_uuid, m.source_uuid);
        let path = r.join("basic/scenes/PhoneCam.json");
        let mut v = read_json(&path).unwrap();
        assert!(route(&v));
        let mut extra = v.clone();
        extra["sources"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"display_capture"}));
        write_json(&path, &extra).unwrap();
        assert!(create().is_err());
        assert_eq!(read_json(&path).unwrap(), extra);
        v["virtual-camera"]["type2"] = json!(2);
        assert!(!route(&v));
        assert!(!t.matches(&json!("screen_capture"), &json!({"type":1,"window":8})));
        v["sources"][0]["uuid"] = json!("other");
        write_json(&path, &v).unwrap();
        assert!(create().is_err());
        assert_eq!(read_json(&path).unwrap(), v);
        fs::remove_file(r.join("managed_obs.json")).unwrap();
        assert!(create().is_err());
    }
    #[test]
    fn restore_if_owned() {
        for (external, other) in [(true, false), (false, true), (false, false)] {
            let d = tempfile::tempdir().unwrap();
            let r = d.path();
            let p = r.join("user.ini");
            let orig = "[Basic]\nProfile=old\n[General]\nFoo=1\n";
            fs::write(&p, orig).unwrap();
            Backup::take(r, r).unwrap();
            let current=format!("[Basic]\nProfile={}\nProfileDir=PhoneCam\nSceneCollection=PhoneCam\nSceneCollectionFile=PhoneCam\n[General]\nFoo=1\n",if other{"new"}else{NAME});
            fs::write(&p, &current).unwrap();
            Backup::restore(r, external).unwrap();
            assert_eq!(
                fs::read_to_string(&p).unwrap(),
                if external || other { &current } else { orig }
            );
        }
    }
}
