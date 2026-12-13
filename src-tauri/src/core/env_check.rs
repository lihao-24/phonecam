use super::{audio_engine, obs_sink, tools};
use serde::Serialize;
#[derive(Clone, Serialize)]
pub struct Check {
    name: &'static str,
    status: &'static str,
    detail: String,
}
pub fn report(portable: &str) -> Vec<Check> {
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
    let tool = tools::Scrcpy::discover();
    add(
        "scrcpy 5.1",
        tool.is_ok(),
        "已核对官方配套 server 的 SHA-256".into(),
        "安装官方 scrcpy 5.1 与同一发行包的 scrcpy-server",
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
    let obs = tools::obs(portable);
    add(
        "OBS Studio",
        obs.is_ok(),
        "已找到 OBS，可手动启动虚拟摄像机".into(),
        "安装 OBS Studio 33 或检查便携目录",
    );
    #[cfg(target_os = "macos")]
    {
        let enabled =
            tools::run(tools::command("systemextensionsctl").arg("list"), 4).is_ok_and(|s| {
                s.lines().any(|l| {
                    l.contains("com.obsproject.obs-studio.mac-camera-extension")
                        && l.contains("[activated enabled]")
                })
            });
        add(
            "OBS 相机扩展",
            enabled,
            "已激活".into(),
            "打开 OBS 启用虚拟摄像机，在系统设置中允许相机扩展",
        );
        v.push(Check {
            name: "屏幕录制权限",
            status: "info",
            detail: "macOS 无法跨应用检测 OBS 的录屏权限；若已在「系统设置 → 隐私与安全性 → 录屏与系统录音」允许 OBS，可直接忽略".into(),
        });
    }
    if obs_sink::running().unwrap_or(true) {
        v.push(Check {
            name: "OBS 进程",
            status: "warn",
            detail: "启动视频前请先关闭外部 OBS，PhoneCam 不接管已有实例".into(),
        })
    }
    v
}
