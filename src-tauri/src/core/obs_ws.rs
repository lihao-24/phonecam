use super::{obs_files::*, tools::read_json};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{net::TcpStream, path::Path, time::Duration};
use tungstenite::{Message, WebSocket};
pub struct Client(WebSocket<TcpStream>, u32);
fn string<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().context("OBS 响应字段缺失")
}
fn hash(a: &str, b: &str) -> String {
    STANDARD.encode(Sha256::digest(format!("{a}{b}")))
}
impl Client {
    pub fn connect(cfg: &Value) -> Result<Self> {
        ensure!(
            cfg["server_enabled"] == true && cfg["auth_required"] == true,
            "OBS 未启用认证服务"
        );
        let pw = string(cfg, "server_password")?;
        ensure!(!pw.is_empty(), "OBS 未设置密码");
        let port = u16::try_from(cfg["server_port"].as_u64().context("port")?)?;
        let wait = Duration::from_secs(2);
        let socket = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), wait)?;
        socket.set_read_timeout(Some(wait))?;
        socket.set_write_timeout(Some(wait))?;
        let (mut ws, _) = tungstenite::client(format!("ws://127.0.0.1:{port}"), socket)
            .map_err(|_| anyhow::anyhow!("OBS 握手失败"))?;
        let hello: Value = serde_json::from_str(ws.read()?.to_text()?)?;
        let a = &hello["d"]["authentication"];
        let auth = hash(&hash(pw, string(a, "salt")?), string(a, "challenge")?);
        ws.send(Message::text(
            json!({"op":1,"d":{"rpcVersion":1,"eventSubscriptions":0,"authentication":auth}})
                .to_string(),
        ))?;
        let ack: Value = serde_json::from_str(ws.read()?.to_text()?)?;
        ensure!(ack["op"] == 2, "OBS 认证失败");
        Ok(Self(ws, 0))
    }
    fn call(&mut self, method: &str, data: Value) -> Result<Value> {
        self.1 += 1;
        let id = self.1.to_string();
        self.0.send(Message::text(
            json!({"op":6,"d":{"requestId":id,"requestType":method,"requestData":data}})
                .to_string(),
        ))?;
        for _ in 0..10 {
            let msg = self.0.read()?;
            if !msg.is_text() {
                continue;
            }
            let res: Value = serde_json::from_str(msg.to_text()?)?;
            let d = &res["d"];
            if res["op"] == 7 && d["requestId"] == id {
                ensure!(
                    d["requestStatus"]["result"] == true,
                    "OBS 请求失败 {method}"
                );
                return Ok(d["responseData"].clone());
            }
        }
        anyhow::bail!("OBS 请求超时")
    }
    pub fn verify(&mut self, root: &Path, m: &Manifest, target: &Target) -> Result<[u64; 2]> {
        ensure!(
            self.call("GetSceneCollectionList", json!({}))?["currentSceneCollectionName"] == NAME,
            "集合不匹配"
        );
        let program = self.call("GetCurrentProgramScene", json!({}))?;
        ensure!(
            program["currentProgramSceneName"] == NAME
                && program["currentProgramSceneUuid"] == m.scene_uuid,
            "节目场景不匹配"
        );
        let list = self.call("GetSceneItemList", json!({"sceneName":NAME}))?;
        let items = list["sceneItems"].as_array().context("无场景源")?;
        ensure!(
            items.len() == 1
                && items[0]["sourceName"] == CAMERA
                && items[0]["sourceUuid"] == m.source_uuid
                && items[0]["sceneItemEnabled"] == true,
            "场景源不匹配"
        );
        let input = self.call("GetInputSettings", json!({"inputName":CAMERA}))?;
        ensure!(
            target.matches(&input["inputKind"], &input["inputSettings"]),
            "窗口不匹配"
        );
        let t = self.call(
            "GetSceneItemTransform",
            json!({"sceneName":NAME,"sceneItemId":items[0]["sceneItemId"]}),
        )?;
        let size = ["sourceWidth", "sourceHeight"]
            .map(|k| t["sceneItemTransform"][k].as_f64().unwrap_or_default() as u64);
        ensure!(
            size.iter().all(|n| *n > 0)
                && route(&read_json(&root.join("basic/scenes/PhoneCam.json"))?),
            "尺寸或路由无效"
        );
        Ok(size)
    }
    pub fn stop(&mut self) {
        let _ = self.call("StopVirtualCam", json!({}));
    }
    pub fn active(&mut self) -> Result<bool> {
        self.call("GetVirtualCamStatus", json!({}))?["outputActive"]
            .as_bool()
            .context("无法确认虚拟摄像头")
    }
    pub fn start(&mut self, check: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        ensure!(!self.active()?, "虚拟摄像头已启用");
        guarded(check, |on| {
            if on {
                self.call("StartVirtualCam", json!({}))?;
            } else {
                self.stop();
            }
            Ok(())
        })?;
        if !self.active().unwrap_or(false) || check().is_err() {
            self.stop();
            anyhow::bail!("启动未确认")
        }
        Ok(())
    }
}
fn guarded(
    check: &mut dyn FnMut() -> Result<()>,
    mut set: impl FnMut(bool) -> Result<()>,
) -> Result<()> {
    check()?;
    let result = set(true).and_then(|_| check());
    if result.is_err() {
        let _ = set(false);
    }
    result
}
#[test]
fn cancel_in_flight() {
    use std::cell::Cell;
    let gen = Cell::new(1);
    let mut check = || {
        ensure!(gen.get() == 1, "cancelled");
        Ok(())
    };
    let mut ops = vec![];
    assert!(guarded(&mut check, |on| {
        ops.push(on);
        gen.set(2);
        Ok(())
    })
    .is_err());
    assert_eq!(ops, [true, false]);
    assert!(guarded(&mut check, |_| panic!()).is_err());
}
