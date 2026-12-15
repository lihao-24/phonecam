use super::{audio_engine, tools, video};
use serde::Serialize;
#[derive(Clone, Serialize)]
pub struct Check {
    name: &'static str,
    status: &'static str,
    detail: String,
}
pub fn report() -> Vec<Check> {
    let mut v = vec![];
    let mut add = |name, ok, detail: String, guide: &str| {
        v.push(Check {
            name,
            status: if ok { "ok" } else { "missing" },
            detail: if ok { detail } else { guide.into() },
        })
    };
    let adb = tools::adb().and_then(|p| tools::run(tools::command(p).arg("version"), 3));
    add(
        "Android Debug Bridge",
        adb.is_ok(),
        adb.unwrap_or_default()
            .lines()
            .nth(1)
            .unwrap_or("adb")
            .into(),
        "安装 Android SDK Platform Tools 并加入 PATH",
    );
    let server = tools::server_51();
    add(
        "scrcpy-server 5.1",
        server.is_ok(),
        "已核对官方 SHA-256".into(),
        "设置 SCRCPY_SERVER_PATH 指向官方 5.1 服务端文件",
    );
    let out = audio_engine::devices()
        .into_iter()
        .find(|n| audio_engine::virtual_device(n));
    add(
        "虚拟麦克风",
        out.is_some(),
        out.unwrap_or_default(),
        if cfg!(windows) {
            "安装 VB-CABLE，输出选 CABLE Input，会议输入选 CABLE Output"
        } else {
            "运行 brew install --cask blackhole-2ch，会议输入选 BlackHole 2ch"
        },
    );
    #[cfg(target_os = "macos")]
    {
        let active =
            tools::run(tools::command("systemextensionsctl").arg("list"), 4).is_ok_and(|s| {
                s.lines().any(|l| {
                    l.contains("com.obsproject.obs-studio.mac-camera-extension")
                        && l.contains("[activated enabled]")
                })
            });
        add(
            "OBS 相机扩展",
            active,
            "已激活".into(),
            "首次启用后在系统设置中允许 OBS 相机扩展。",
        );
    }
    let driver = video::probe();
    let guide = if cfg!(windows) {
        "安装或修复 OBS Virtual Camera，或以管理员身份运行官方包的 virtualcam-install.bat。Windows N 需安装媒体功能包。"
    } else {
        "安装 OBS 并首次启用虚拟摄像头，在系统设置允许相机扩展，然后退出 OBS。"
    };
    let err = driver.as_ref().err().map(ToString::to_string);
    if err.as_deref() == Some("VCAM_BUSY") {
        v.push(Check {
            name: "OBS Virtual Camera",
            status: "warn",
            detail: "虚拟摄像头已被占用，请先停止其他输出并退出 OBS".into(),
        });
    } else {
        add(
            "OBS Virtual Camera",
            driver.is_ok(),
            "已找到虚拟摄像头驱动".into(),
            guide,
        );
    }
    v.push(Check {
        name: "坏屏遥控（可选）",
        status: "info",
        detail: if tools::desktop_available() {
            "已发现 scrcpy 客户端，使用时核对版本"
        } else {
            "仅遥控需另装 scrcpy 5.1 桌面客户端"
        }
        .into(),
    });
    v
}
