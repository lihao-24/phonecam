#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod core;
use crate::core::{
    adb, audio_engine,
    config::Config,
    device::{self, Device},
    env_check::{self, Check},
    state::{Mode, SessionManager, Snapshot},
};
use std::sync::{atomic::Ordering::Relaxed, Arc};
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    AppHandle, Manager, RunEvent, State, WindowEvent,
};
type Shared = Arc<SessionManager>;
type Rpc<T> = Result<T, String>;
fn err(e: anyhow::Error) -> String {
    e.to_string()
}
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Rpc<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
        .map_err(err)
}
#[tauri::command]
async fn list_devices() -> Rpc<Vec<Device>> {
    blocking(device::list).await
}
#[tauri::command]
async fn list_cameras(serial: String) -> Rpc<Vec<String>> {
    blocking(move || device::cameras(&serial)).await
}
#[tauri::command]
async fn list_audio_output_devices() -> Rpc<Vec<String>> {
    blocking(|| Ok(audio_engine::devices())).await
}
#[tauri::command]
async fn check_environment(s: State<'_, Shared>) -> Rpc<Vec<Check>> {
    let p = s.config().portable;
    blocking(move || Ok(env_check::report(&p))).await
}
#[tauri::command]
async fn reset_adb_server(s: State<'_, Shared>) -> Rpc<()> {
    let s = s.inner().clone();
    blocking(move || {
        s.maintenance(|| {
            adb::run("", &["kill-server"])?;
            adb::run("", &["start-server"])?;
            Ok(())
        })
    })
    .await
}
#[tauri::command]
async fn enable_wifi_mode(usb_serial: String, s: State<'_, Shared>) -> Rpc<Device> {
    let s = s.inner().clone();
    blocking(move || {
        s.maintenance(|| {
            let d = device::enable(&usb_serial)?;
            let mut c = s.config();
            c.wifi
                .insert(usb_serial, d.serial.trim_end_matches(":5555").into());
            s.save(c)?;
            Ok(d)
        })
    })
    .await
}
#[tauri::command]
async fn connect_wifi_ip(ip: String) -> Rpc<Device> {
    blocking(move || device::connect(&ip)).await
}
#[tauri::command]
fn get_config(s: State<Shared>) -> Config {
    s.config()
}
#[tauri::command]
fn save_config(cfg: Config, s: State<Shared>) -> Rpc<Config> {
    s.save(cfg).map_err(err)
}
#[tauri::command]
fn get_session_state(s: State<Shared>) -> Snapshot {
    s.snapshot()
}
#[tauri::command]
fn start_session(mode: Mode, serial: String, s: State<Shared>) -> Rpc<Snapshot> {
    s.change(Some(mode), serial).map_err(err)
}
#[tauri::command]
fn stop_session(s: State<Shared>) -> Rpc<Snapshot> {
    s.change(None, String::new()).map_err(err)
}
#[tauri::command]
fn confirm_manual(session_id: String, s: State<Shared>) -> Rpc<()> {
    s.confirm(session_id).map_err(err)
}
#[tauri::command]
fn set_audio_controls(muted: bool, gain: f32, noise_gate_db: f32, s: State<Shared>) -> Rpc<()> {
    s.controls(muted, gain, noise_gate_db).map_err(err)
}
#[tauri::command]
fn open_screen_control(serial: String, s: State<Shared>) -> Rpc<()> {
    s.screen(serial).map_err(err)
}
#[tauri::command]
fn set_window_visible(visible: bool, s: State<Shared>) {
    s.visible.store(visible, Relaxed)
}
fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        app.state::<Shared>().visible.store(true, Relaxed);
    }
}
fn tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = Menu::new(app)?;
    for (id, label) in [
        ("open", "打开 PhoneCam"),
        ("mic", "游戏纯开麦"),
        ("video", "超清摄像头"),
        ("both", "音视频全开"),
        ("mute", "静音 / 取消静音"),
        ("stop", "停止全部"),
        ("exit", "退出 PhoneCam"),
    ] {
        menu.append(&MenuItem::with_id(app, id, label, true, None::<&str>)?)?;
    }
    TrayIconBuilder::new()
        .icon(app.default_window_icon().unwrap().clone())
        .tooltip("PhoneCam")
        .menu(&menu)
        .on_menu_event(|app, event| {
            let s = app.state::<Shared>();
            let c = s.config();
            let result = match event.id.as_ref() {
                "open" => return show(app),
                "exit" => return app.exit(0),
                "mute" => s.controls(!c.muted, c.gain, c.noise_gate_db),
                "stop" => s.change(None, String::new()).map(drop),
                id => {
                    let mode = match id {
                        "mic" => Mode::MicOnly,
                        "video" => Mode::VideoOnly,
                        "both" => Mode::Both,
                        _ => return,
                    };
                    s.change(Some(mode), c.serial).map(drop)
                }
            };
            if let Err(e) = result {
                show(app);
                s.log(&e.to_string());
            }
        })
        .build(app)?;
    Ok(())
}
fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .setup(|app| {
            let handle = app.handle().clone();
            let dir = app.path().app_config_dir()?;
            app.manage(SessionManager::init(handle.clone(), dir)?);
            tray(&handle)?;
            ctrlc::set_handler(move || handle.exit(0))?;
            Ok(())
        })
        .on_window_event(|w, e| {
            if let WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                let _ = w.hide();
                w.state::<Shared>().visible.store(false, Relaxed);
            }
        })
        .invoke_handler(tauri::generate_handler![
            list_devices,
            list_cameras,
            list_audio_output_devices,
            check_environment,
            enable_wifi_mode,
            connect_wifi_ip,
            reset_adb_server,
            get_config,
            save_config,
            start_session,
            stop_session,
            get_session_state,
            confirm_manual,
            set_audio_controls,
            open_screen_control,
            set_window_visible
        ])
        .build(tauri::generate_context!())
        .expect("PhoneCam startup")
        .run(|app, event| match event {
            RunEvent::ExitRequested { .. } | RunEvent::Exit => {
                if let Some(s) = app.try_state::<Shared>() {
                    s.shutdown_all()
                }
            }
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => show(app),
            _ => {}
        });
}
