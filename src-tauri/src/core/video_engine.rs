use super::{config::Config, obs_files::Target, obs_sink::ObsVirtualCamSink, tools};
use anyhow::{ensure, Result};
use serde_json::json;
use std::{
    path::Path,
    process::{Child, Stdio},
    thread,
    time::Duration,
};
#[cfg(target_os = "macos")]
fn locate(pid: u32, _title: &str) -> Option<Target> {
    use core_foundation::{
        base::{CFType, TCFType},
        dictionary::CFDictionary,
        number::CFNumber,
        string::CFString,
    };
    use core_graphics::window::*;
    type Dict = CFDictionary<CFString, CFType>;
    fn num(d: &Dict, k: &str) -> Option<i64> {
        d.find(CFString::new(k))?.downcast::<CFNumber>()?.to_i64()
    }
    // WindowServer supplies the owner, number and bounds even when the title is private.
    let windows = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        0,
    )?;
    for p in windows.iter() {
        let d = unsafe { Dict::wrap_under_get_rule((*p).cast()) };
        if num(&d, "kCGWindowOwnerPID") != Some(pid as i64) || num(&d, "kCGWindowLayer") != Some(0)
        {
            continue;
        }
        let bb = d
            .find(CFString::new("kCGWindowBounds"))?
            .downcast::<CFDictionary>()?;
        let b = unsafe { Dict::wrap_under_get_rule(bb.as_concrete_TypeRef()) };
        if num(&b, "Width")? >= 100 && num(&b, "Height")? >= 100 {
            let id = num(&d, "kCGWindowNumber")?;
            return Some(Target {
                kind: "screen_capture",
                settings: json!({"type":1,"window":id,"show_cursor":false,"show_hidden_windows":true}),
            });
        }
    }
    None
}
#[cfg(windows)]
fn locate(pid: u32, title: &str) -> Option<Target> {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::*,
    };
    struct Lookup {
        pid: u32,
        title: String,
        class: Option<String>,
    }
    unsafe extern "system" fn visit(h: HWND, p: LPARAM) -> i32 {
        let ctx = &mut *(p as *mut Lookup);
        let mut owner = 0;
        GetWindowThreadProcessId(h, &mut owner);
        if owner != ctx.pid || IsWindowVisible(h) == 0 || IsIconic(h) != 0 {
            return 1;
        }
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), 512);
        if String::from_utf16_lossy(&buf[..n as usize]) != ctx.title {
            return 1;
        }
        let n = GetClassNameW(h, buf.as_mut_ptr(), 512);
        if n > 0 {
            ctx.class = Some(String::from_utf16_lossy(&buf[..n as usize]));
            return 0;
        }
        1
    }
    let mut ctx = Lookup {
        pid,
        title: title.into(),
        class: None,
    };
    unsafe {
        EnumWindows(Some(visit), &mut ctx as *mut Lookup as isize);
    }
    Some(Target {
        kind: "window_capture",
        settings: json!({"window":format!("{title}:{}:scrcpy.exe",ctx.class?),"priority":1,"method":2,"client_area":true,"cursor":false,"capture_audio":false}),
    })
}
pub trait VideoSink {
    fn start(dir: &Path, c: &Config, t: &Target, check: &dyn Fn() -> Result<()>) -> Result<Self>
    where
        Self: Sized;
    fn stop(&mut self);
    fn healthy(&mut self) -> bool;
}
pub struct VideoEngine {
    child: Child,
    pub obs: Option<ObsVirtualCamSink>,
}
impl VideoEngine {
    pub fn start(dir: &Path, c: &Config, id: &str, check: &dyn Fn() -> Result<()>) -> Result<Self> {
        ensure!(!super::obs_sink::running()?, "OBS_EXTERNAL_RUNNING");
        let (mut v, target, title) = Self::capture(c, id, check)?;
        v.obs = Some(ObsVirtualCamSink::start(dir, c, &target, &|| {
            check()?;
            ensure!(
                locate(v.child.id(), &title).is_some_and(|t| t.settings == target.settings),
                "捕获窗口丢失"
            );
            Ok(())
        })?);
        Ok(v)
    }
    fn capture(
        c: &Config,
        id: &str,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<(Self, Target, String)> {
        let tool = tools::Scrcpy::discover()?;
        let title = format!("PhoneCam-Capture-{id}");
        let (w, h) = c.output_size.split_once('x').unwrap();
        let mut cmd = tool.cmd(&c.serial)?;
        cmd.args([
            "--video-source=camera",
            "--no-audio",
            "--window-borderless",
            "--window-x=0",
            "--window-y=0",
        ])
        .args([
            format!("--window-title={title}"),
            format!("--camera-id={}", c.camera_id),
            format!("--camera-size={}", c.capture_size),
            format!("--camera-fps={}", c.fps),
            format!("--video-codec={}", c.codec),
            format!("--video-bit-rate={}M", c.bitrate),
            format!("--window-width={w}"),
            format!("--window-height={h}"),
            format!(
                "--capture-orientation={}{}",
                if c.mirror { "flip" } else { "" },
                c.rotation
            ),
        ]);
        if c.zoom != 1. {
            cmd.arg(format!("--camera-zoom={}", c.zoom));
        }
        check()?;
        let mut v = Self {
            child: cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn()?,
            obs: None,
        };
        for _ in 0..150 {
            check()?;
            ensure!(
                v.child.try_wait()?.is_none(),
                "相机采集失败，请检查镜头、编码和分辨率"
            );
            if let Some(target) = locate(v.child.id(), &title) {
                return Ok((v, target, title));
            }
            thread::sleep(Duration::from_millis(100));
        }
        anyhow::bail!("未找到 scrcpy 可见窗口")
    }
    pub fn healthy(&mut self) -> bool {
        self.child.try_wait().is_ok_and(|x| x.is_none())
            && self.obs.as_mut().is_some_and(VideoSink::healthy)
    }
}
impl Drop for VideoEngine {
    fn drop(&mut self) {
        if let Some(mut obs) = self.obs.take() {
            obs.stop();
        }
        tools::terminate(&mut self.child)
    }
}
#[test]
#[ignore = "opens a visible camera preview on an authorized Android device"]
fn phone_camera() {
    let cfg = Config {
        serial: std::env::var("PHONECAM_TEST_SERIAL").unwrap(),
        ..Config::default()
    };
    let (mut v, t, _) = VideoEngine::capture(&cfg, "windowtest", &|| Ok(())).unwrap();
    thread::sleep(Duration::from_millis(750));
    assert!(v.child.try_wait().unwrap().is_none());
    println!("visible {} target found", t.kind);
}
