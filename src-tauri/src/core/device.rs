use super::{adb, scrcpy_session::Remote};
use anyhow::{ensure, Result};
use serde::Serialize;
use std::{net::Ipv4Addr, thread, time::Duration};
#[derive(Serialize, Clone)]
pub struct Device {
    pub serial: String,
    pub model: String,
    pub android: String,
    pub battery: Option<u8>,
    pub temp: Option<f32>,
    pub status: String,
}
pub fn list() -> Result<Vec<Device>> {
    let mut result = vec![];
    for line in adb::run("", &["devices", "-l"])?.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let (Some(serial), Some(status)) = (fields.next(), fields.next()) else {
            continue;
        };
        let model = fields
            .find_map(|x| x.strip_prefix("model:"))
            .unwrap_or(serial)
            .replace('_', " ");
        let data = if status == "device" {
            adb::run(
                serial,
                &["shell", "getprop ro.build.version.release; dumpsys battery"],
            )
            .unwrap_or_default()
        } else {
            String::new()
        };
        let val = |k: &str| {
            data.lines()
                .find_map(|l| l.trim().strip_prefix(k))
                .map(str::trim)
        };
        result.push(Device {
            serial: serial.into(),
            model,
            android: data.lines().next().unwrap_or("").into(),
            battery: val("level:").and_then(|s| s.parse().ok()),
            temp: val("temperature:")
                .and_then(|s| s.parse::<f32>().ok())
                .map(|t| t / 10.),
            status: status.into(),
        });
    }
    Ok(result)
}
pub fn cameras(
    dir: &std::path::Path,
    s: &str,
    check: &dyn Fn() -> Result<()>,
) -> Result<Vec<String>> {
    let data = Remote::cameras(dir, s, check)?;
    let cams = data
        .lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("--camera-id=")
                .map(|v| v.split_whitespace().collect::<Vec<_>>().join(" "))
        })
        .collect::<Vec<_>>();
    ensure!(
        !cams.is_empty(),
        "未发现可用镜头，请检查 Android 12+ 和相机授权"
    );
    Ok(cams)
}
pub fn connect(ip: &str) -> Result<Device> {
    let ip: Ipv4Addr = ip.parse()?;
    let serial = format!("{ip}:5555");
    adb::run("", &["connect", &serial])?;
    for _ in 0..5 {
        if let Some(d) = list()?
            .into_iter()
            .find(|d| d.serial == serial && d.status == "device")
        {
            return Ok(d);
        }
        thread::sleep(Duration::from_millis(300));
    }
    anyhow::bail!("无线设备未连接，请检查 IP、USB 授权和 5555 端口")
}
pub fn enable(serial: &str) -> Result<Device> {
    ensure!(
        !serial.is_empty() && !serial.contains(':'),
        "请选择 USB 设备"
    );
    let info = adb::run(serial, &["shell", "ip -4 addr show wlan0"])?;
    let ip = info
        .split_whitespace()
        .find_map(|t| {
            t.split_once('/')
                .and_then(|(ip, _)| ip.parse::<Ipv4Addr>().ok())
        })
        .ok_or_else(|| anyhow::anyhow!("请先在手机上连接 Wi-Fi"))?;
    adb::run(serial, &["tcpip", "5555"])?;
    thread::sleep(Duration::from_millis(1500));
    connect(&ip.to_string())
}
