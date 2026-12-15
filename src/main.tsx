import { useEffect, useState, useRef } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  Mic,
  MicOff,
  Video,
  Radio,
  Smartphone,
  Activity,
  RefreshCw,
  MonitorSmartphone,
  Square,
  Wifi,
  Terminal,
  AudioLines,
  Settings2,
  ChevronRight,
  BatteryMedium,
  Thermometer,
  CheckCircle2,
  Info,
  X,
  Usb,
} from "lucide-react";
import type {
  Config,
  Device,
  Mode,
  Snapshot,
  Check,
  Level,
  Log,
} from "./types";
import logo from "./mark.svg";
import "./style.css";

const modes = [
  ["MicOnly", "游戏纯开麦", "仅传输手机麦克风", Mic],
  ["VideoOnly", "超清摄像头", "直出 1080p 虚拟摄像头", Video],
  ["Both", "音视频全开", "同步启动两条通道", Radio],
] as const;
const phases: Record<string, string> = {
  Idle: "待机",
  Starting: "正在连接",
  Running: "运行中",
  Stopping: "正在停止",
  Error: "已停止",
};
const sizes = ["3840x2160", "1920x1080", "1280x720"];
const labels = ["4K · 3840 × 2160", "1080p · 1920 × 1080", "720p · 1280 × 720"];
const errorText: Record<string, string> = {
  VCAM_BUSY: "虚拟摄像头被占用，请停止其他输出并退出 OBS。",
  VCAM_MISSING: "未发现虚拟摄像头驱动，请打开环境体检。",
  VCAM_INCOMPATIBLE: "相机扩展格式不兼容，请检查驱动版本。",
  VCAM_ACCESS_DENIED: "无法访问虚拟摄像头，请检查系统权限。",
  VCAM_SINK_STALLED: "虚拟摄像头未及时接收画面，请重新启动会话。",
  VIDEO_HANDSHAKE: "未收到视频握手，请检查镜头是否被占用。",
  VIDEO_NO_IDR: "未收到可解码的关键帧，请切换至 H.264 或降低分辨率。",
  VIDEO_FORMAT_UNSUPPORTED: "当前视频格式不受支持，请选用 1080p 30 fps。",
  VIDEO_DECODER_UNAVAILABLE: "解码器不可用，请检查媒体组件或改用 H.264。",
  VIDEO_DECODE_FAILED: "视频解码失败，请降低分辨率或切换编码。",
  VIDEO_DISCONNECTED: "手机视频连接已断开，会话已停止。",
  AUDIO_DISCONNECTED: "音频连接已断开，会话已停止。",
  VIDEO_TIMEOUT: "超过 2 秒未收到新画面，会话已停止。",
  SERVER_MISSING: "缺少 scrcpy-server 5.1，请查看环境体检。",
  SERVER_HASH_MISMATCH: "服务端文件与官方 5.1 不一致。",
  REMOTE_START_FAILED: "手机服务启动失败，请检查调试授权、相机和麦克风。",
};
function OutputMeter({ active }: { active: boolean }) {
  const [level, set] = useState<Level>();
  useEffect(() => {
    if (!active) {
      set(undefined);
      return;
    }
    const off = listen<Level>("audio-level", (e) => set(e.payload));
    return () => {
      void off.then((f) => f());
    };
  }, [active]);
  return (
    <div className="meter">
      <div className="row">
        <span className="flex items-center gap-2">
          <AudioLines size={16} />
          输出电平
        </span>
        <b>
          {level && level.rms_db > -95 ? level.rms_db.toFixed(1) : "−∞"} dBFS
        </b>
      </div>
      <div className="track">
        <i
          style={{
            width:
              Math.max(
                0,
                Math.min(100, (((level?.rms_db ?? -60) + 60) / 60) * 100),
              ) + "%",
          }}
        />
      </div>
      <div className="row small">
        <span>缓冲 {level?.buffer_ms.toFixed(0) ?? "—"} ms</span>
        <span>
          {level?.gated ? "噪声门关闭 · " : ""}欠载 {level?.underruns ?? 0} 次
        </span>
      </div>
    </div>
  );
}
function App() {
  const [cfg, setCfg] = useState<Config>(),
    [windows, setWindows] = useState(navigator.userAgent.includes("Windows")),
    [devices, setDevices] = useState<Device[]>([]),
    [state, setState] = useState<Snapshot>(),
    [cams, setCams] = useState<string[]>([]),
    [outputs, setOutputs] = useState<string[]>([]),
    [checks, setChecks] = useState<Check[]>([]),
    [logs, setLogs] = useState<Log[]>([]),
    [error, setError] = useState(""),
    [ip, setIp] = useState(""),
    [busy, setBusy] = useState(false),
    [loadingCam, setLoadingCam] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null),
    wifi = useRef<HTMLDialogElement>(null);
  const append = (entry: Log) =>
    setLogs((old) => [entry, ...old].slice(0, 100));
  const fail = (e: unknown) => {
    setError(String(e));
    append({ ts: Date.now(), message: String(e) });
  };
  const receive = (s: Snapshot) =>
    setState((old) => (old && old.revision > s.revision ? old : s));
  const refresh = async () => {
    setBusy(true);
    setError("");
    try {
      await Promise.all([
        invoke<Device[]>("list_devices").then(setDevices),
        invoke<string[]>("list_audio_output_devices").then(setOutputs),
        invoke<Check[]>("check_environment").then(setChecks),
      ]);
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };
  useEffect(() => {
    const off = [
      listen<Snapshot>("session-state-changed", (e) => {
        receive(e.payload);
        void invoke<Config>("get_config").then(setCfg).catch(fail);
      }),
      listen<Device[]>("devices-updated", (e) => setDevices(e.payload)),
      listen<Log>("app-log", (e) => append(e.payload)),
    ];
    void invoke<Config>("get_config").then(setCfg).catch(fail);
    void invoke<Snapshot>("get_session_state").then(receive).catch(fail);
    void invoke<boolean>("windows_host").then(setWindows).catch(fail);
    void refresh();
    const visibility = () =>
      void invoke("set_window_visible", { visible: !document.hidden });
    document.addEventListener("visibilitychange", visibility);
    return () => {
      off.forEach((p) => void p.then((f) => f()));
      document.removeEventListener("visibilitychange", visibility);
    };
  }, []);
  const online = devices.filter((d) => d.status === "device");
  const device = online.find((d) => d.serial === cfg?.serial);
  const idle = state?.phase === "Idle" || state?.phase === "Error";
  const video = state?.video_stats;
  const active = state?.audio_state === "Running";
  function save(delta: Partial<Config>) {
    if (!cfg) return;
    const next = { ...cfg, ...delta };
    setCfg(next);
    void invoke("save_config", { cfg: next }).catch(fail);
  }
  function audio(delta: Partial<Config>) {
    if (!cfg) return;
    const next = { ...cfg, ...delta };
    setCfg(next);
    void invoke("set_audio_controls", {
      muted: next.muted,
      gain: next.gain,
      noiseGateDb: next.noise_gate_db,
    }).catch(fail);
  }
  useEffect(() => {
    if (cfg && !cfg.serial && online.length === 1)
      save({ serial: online[0].serial });
  }, [cfg?.serial, devices]);
  const cameraRequest = useRef(0);
  useEffect(() => setCams([]), [device?.serial]);
  useEffect(() => {
    cameraRequest.current++;
    setLoadingCam(false);
  }, [device?.serial, idle]);
  const loadCameras = async () => {
    if (!device || !idle || loadingCam || cams.length) return;
    const id = ++cameraRequest.current;
    setLoadingCam(true);
    try {
      const list = await invoke<string[]>("list_cameras", {
        serial: device.serial,
      });
      if (id === cameraRequest.current) setCams(list);
    } catch (e) {
      if (id === cameraRequest.current && !String(e).includes("CANCELLED"))
        fail(e);
    } finally {
      if (id === cameraRequest.current) setLoadingCam(false);
    }
  };
  const join = async (usb: boolean) => {
    if (!cfg) return;
    setBusy(true);
    setError("");
    try {
      const d = await invoke<Device>(
        usb ? "enable_wifi_mode" : "connect_wifi_ip",
        usb ? { usbSerial: cfg.serial } : { ip: ip.trim() },
      );
      const saved = await invoke<Config>("get_config");
      save({ serial: d.serial, wifi: saved.wifi });
      wifi.current?.close();
      await refresh();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };
  if (!cfg || !state) return <main>{error || "正在读取 PhoneCam 配置…"}</main>;
  const start = (mode: Mode) => {
    setError("");
    void invoke<Snapshot>("start_session", { mode, serial: cfg.serial })
      .then(receive)
      .catch(fail);
  };
  const act = (id: string, args?: Record<string, unknown>) => {
    setError("");
    void invoke(id, args).catch(fail);
  };
  const zoom = cams
    .find((c) => c.startsWith(cfg.camera_id + " "))
    ?.match(/zoom-range=\[([\d.]+), ([\d.]+)\]/);
  const min = Number(zoom?.[1] ?? cfg.zoom),
    max = Number(zoom?.[2] ?? cfg.zoom);
  const message = error || errorText[state.error_code] || state.error_message;
  return (
    <main>
      <header className="row">
        <div className="flex items-center gap-2">
          <img width={36} src={logo} />
          <h1>PhoneCam</h1>
          <span className={"badge " + state.phase}>{phases[state.phase]}</span>
        </div>
        <button
          onClick={() => {
            dialog.current?.showModal();
            void refresh();
          }}
        >
          <Activity />
          环境体检
          {checks.some((x) => x.status === "missing") && <i className="dot" />}
        </button>
      </header>
      <section className="device row">
        <div className="flex items-center gap-3 min-w-0">
          <Smartphone className="device-icon" />
          <div>
            <select
              className="device-name"
              aria-label="选择手机"
              disabled={!idle}
              value={device?.serial ?? ""}
              onChange={(e) =>
                save({ serial: e.target.value, camera_id: "0", zoom: 1 })
              }
            >
              <option disabled value="">
                {devices.length ? "请选择已授权设备" : "等待连接手机"}
              </option>
              {devices.map((d) => (
                <option
                  key={d.serial}
                  disabled={d.status !== "device"}
                  value={d.serial}
                >
                  {d.model} · {d.serial} {d.status === "device" ? "" : d.status}
                </option>
              ))}
            </select>
            <div className="flex gap-3 items-center small">
              {device ? (
                <>
                  <span>
                    {device.serial.includes(":") ? "Wi-Fi" : "USB"} · Android{" "}
                    {device.android}
                  </span>
                  <span>
                    <BatteryMedium />
                    {device.battery ?? "—"}%
                  </span>
                  <span>
                    <Thermometer />
                    {device.temp ?? "—"} °C
                  </span>
                </>
              ) : (
                <span>连接 USB 并允许调试，或手动连接 Wi-Fi</span>
              )}
            </div>
          </div>
        </div>
        <div className="flex gap-2">
          <button
            title="刷新设备"
            aria-label="刷新设备"
            disabled={busy}
            onClick={refresh}
          >
            <RefreshCw className={busy ? "animate-spin" : ""} />
          </button>
          <button disabled={!idle} onClick={() => wifi.current?.showModal()}>
            <Wifi />
            无线连接
          </button>
          <button
            disabled={!device}
            onClick={() => act("open_screen_control", { serial: cfg.serial })}
          >
            <MonitorSmartphone />
            坏屏遥控
          </button>
        </div>
      </section>
      <div className="row title">
        <h2>工作模式</h2>
        <button className="stop" onClick={() => act("stop_session")}>
          <Square size={13} />
          停止全部
        </button>
      </div>
      <div className="grid grid-cols-3 gap-3">
        {modes.map(([id, label, detail, Icon]) => (
          <button
            className={"mode " + (state.mode === id && !idle ? "selected" : "")}
            disabled={
              !device ||
              state.phase === "Stopping" ||
              (!idle && state.mode === id)
            }
            key={id}
            onClick={() => start(id)}
          >
            <span className="tile">
              <Icon />
            </span>
            <span>
              <strong>{label}</strong>
              <small>{detail}</small>
            </span>
            <ChevronRight className="ml-auto" />
          </button>
        ))}
      </div>
      {message && <p role="alert">{message}</p>}
      <div className="panels">
        <section>
          <div className="row">
            <h2>
              <Mic />
              音频
            </h2>
            <button
              className={cfg.muted ? "stop" : ""}
              onClick={() => audio({ muted: !cfg.muted })}
            >
              {cfg.muted ? <MicOff /> : <Mic />}
              {cfg.muted ? "取消静音" : "静音"}
            </button>
          </div>
          <fieldset disabled={!idle}>
            <label>
              输出设备
              <select
                value={cfg.output}
                onChange={(e) => save({ output: e.target.value })}
              >
                <option value="">自动选择虚拟声卡</option>
                {outputs.map((o) => (
                  <option key={o}>{o}</option>
                ))}
                {cfg.output && !outputs.includes(cfg.output) && (
                  <option value={cfg.output}>{cfg.output} · 离线</option>
                )}
              </select>
            </label>
            <label>
              麦克风源
              <select
                value={cfg.source}
                onChange={(e) => save({ source: e.target.value })}
              >
                <option value="mic-voice-communication">通话降噪</option>
                <option value="mic">原声</option>
              </select>
            </label>
          </fieldset>
          <OutputMeter active={active} />
          <Slider
            name="增益"
            value={cfg.gain}
            min={0}
            max={3}
            step={0.05}
            unit="×"
            onChange={(gain) => audio({ gain })}
          />
          <Slider
            name="噪声门限"
            min={-90}
            max={0}
            value={cfg.noise_gate_db}
            unit=" dB"
            onChange={(noise_gate_db) => audio({ noise_gate_db })}
          />
        </section>
        <section>
          <div className="row">
            <h2>
              <Video />
              视频
            </h2>
            <span className="small">OBS Virtual Camera · 1920 × 1080</span>
          </div>
          {video && (
            <div className="video-stats">
              <div className="row">
                <strong>
                  {video.codec === "h265" ? "H.265" : "H.264"} ·{" "}
                  {video.size.join(" × ")}
                </strong>
                <span>{video.backend}</span>
              </div>
              <div className="row">
                <span>实收 {video.received_fps.toFixed(1)} fps</span>
                <span>解码 {video.decoded_fps.toFixed(1)} fps</span>
                <span>直出 {video.output_fps.toFixed(1)} fps</span>
              </div>
              {state.video_state === "Delayed" && (
                <b className="warn">视频延迟，正在等待新画面</b>
              )}
              {state.video_state === "Recovering" && (
                <b className="warn">画面中断，已暂时切换为黑屏</b>
              )}
            </div>
          )}
          <fieldset disabled={!idle} className="video">
            <label className="col-span-2">
              镜头
              <select
                disabled={!device}
                onFocus={loadCameras}
                onPointerDown={loadCameras}
                value={cfg.camera_id}
                onChange={(e) => save({ camera_id: e.target.value, zoom: 1 })}
              >
                {!cams.some((c) => c.split(" ")[0] === cfg.camera_id) && (
                  <option value={cfg.camera_id}>
                    {loadingCam
                      ? "读取镜头中…"
                      : device
                        ? `镜头 ${cfg.camera_id} · 点击选择`
                        : "等待设备连接"}
                  </option>
                )}
                {cams.map((c) => (
                  <option key={c} value={c.split(" ")[0]}>
                    {c
                      .replace("back", "后置")
                      .replace("front", "前置")
                      .split(", fps")[0]
                      .replace("(", "· ")}
                  </option>
                ))}
              </select>
            </label>
            <label>
              手机采集
              <select
                value={cfg.capture_size}
                onChange={(e) =>
                  save({
                    capture_size: e.target.value,
                    fps:
                      windows && e.target.value === sizes[0]
                        ? Math.min(30, cfg.fps)
                        : cfg.fps,
                  })
                }
              >
                {sizes.map((v, i) => (
                  <option value={v} key={v}>
                    {labels[i]}
                  </option>
                ))}
              </select>
            </label>
            <label>
              编码
              <select
                value={cfg.codec}
                onChange={(e) => save({ codec: e.target.value })}
              >
                {!windows && <option value="h265">H.265</option>}
                <option value="h264">H.264</option>
              </select>
            </label>
            <label>
              帧率
              <select
                value={cfg.fps}
                onChange={(e) => save({ fps: +e.target.value })}
              >
                {[15, 24, 30, 60].map((n) => (
                  <option
                    key={n}
                    value={n}
                    disabled={
                      windows && cfg.capture_size === sizes[0] && n > 30
                    }
                  >
                    {n} fps
                  </option>
                ))}
              </select>
            </label>
            <label>
              码率
              <select
                value={cfg.bitrate}
                onChange={(e) => save({ bitrate: +e.target.value })}
              >
                {[5, 8, 12, 16, 20, 25, 30, 40, 60].map((n) => (
                  <option key={n} value={n}>
                    {n} Mbps
                  </option>
                ))}
              </select>
            </label>
            <label>
              旋转
              <select
                value={cfg.rotation}
                onChange={(e) => save({ rotation: +e.target.value })}
              >
                {[0, 90, 180, 270].map((n) => (
                  <option key={n} value={n}>
                    {n}°
                  </option>
                ))}
              </select>
            </label>
            <label className="mirror">
              <input
                type="checkbox"
                checked={cfg.mirror}
                onChange={(e) => save({ mirror: e.target.checked })}
              />
              镜像
            </label>
            <div className="col-span-2">
              <Slider
                name="变焦"
                value={cfg.zoom}
                min={min}
                max={max}
                step={0.05}
                unit="×"
                onChange={(zoom) => save({ zoom })}
              />
            </div>
          </fieldset>
        </section>
      </div>
      <details>
        <summary>
          <Terminal />
          运行日志 · {logs.length}
        </summary>
        {logs.length === 0
          ? "暂无记录"
          : logs.map((l, i) => (
              <div key={i}>
                {new Date(l.ts).toLocaleTimeString()}　{l.message}
              </div>
            ))}
      </details>
      <dialog ref={dialog}>
        <div className="row">
          <h2>
            <Settings2 />
            环境体检
          </h2>
          <button aria-label="关闭" onClick={() => dialog.current?.close()}>
            <X />
          </button>
        </div>
        {checks.map((x) => (
          <div className="check" key={x.name}>
            <b className={x.status}>
              {x.status === "info" ? <Info /> : <CheckCircle2 />}
              {x.name}
            </b>
            <small>{x.detail}</small>
          </div>
        ))}
        <button disabled={busy} onClick={refresh}>
          重新检查
        </button>
      </dialog>
      <dialog ref={wifi}>
        <div className="row">
          <h2>
            <Wifi />
            无线连接
          </h2>
          <button aria-label="关闭" onClick={() => wifi.current?.close()}>
            <X />
          </button>
        </div>
        <p>
          仅在可信局域网使用。开启无线调试会让手机通过 5555 端口接受 ADB 连接。
        </p>
        <button
          disabled={!device || busy || device.serial.includes(":")}
          onClick={() => join(true)}
        >
          <Usb />
          通过当前 USB 设备开启无线
        </button>
        <label>
          手机 IPv4 地址
          <input
            placeholder="192.168.x.x"
            list="known"
            value={ip}
            onChange={(e) => setIp(e.target.value)}
          />
        </label>
        <datalist id="known">
          {Object.entries(cfg.wifi).map(([s, v]) => (
            <option key={s} value={v}>
              {s}
            </option>
          ))}
        </datalist>
        {error && <p role="alert">{error}</p>}
        <div className="row">
          <button disabled={busy || !ip} onClick={() => join(false)}>
            连接手机
          </button>
          <button
            disabled={busy || state.phase !== "Idle"}
            onClick={() => {
              if (confirm("重置 ADB 会断开其他调试会话，继续吗？")) {
                void invoke("reset_adb_server").then(refresh).catch(fail);
              }
            }}
          >
            重置 ADB
          </button>
        </div>
      </dialog>
    </main>
  );
}
function Slider({
  name,
  min,
  max,
  step = 1,
  value,
  unit,
  onChange,
}: {
  name: string;
  min: number;
  max: number;
  step?: number;
  value: number;
  unit: string;
  onChange: (x: number) => void;
}) {
  return (
    <label className="range">
      <span className="row">
        {name}
        <b>
          {value}
          {unit}
        </b>
      </span>
      <input
        type="range"
        value={value}
        min={min}
        max={max}
        step={step}
        disabled={min === max}
        onChange={(e) => onChange(+e.target.value)}
      />
    </label>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
