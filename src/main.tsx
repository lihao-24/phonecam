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
  ["VideoOnly", "超清摄像头", "通过 OBS 输出视频", Video],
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
  OBS_EXTERNAL_RUNNING: "检测到外部 OBS，请先关闭该实例。",
  OBS_CONFLICT_UNMANAGED_PROFILE:
    "OBS 同名配置或场景归属不明，已取消操作并保留原文件。",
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
  const manual = state?.video_state === "ManualActionRequired";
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
  useEffect(() => {
    let valid = true;
    setCams([]);
    if (!device) {
      setLoadingCam(false);
      return;
    }
    setLoadingCam(true);
    invoke<string[]>("list_cameras", { serial: device.serial })
      .then((a) => {
        if (valid) setCams(a);
      })
      .catch((e) => valid && fail(e))
      .finally(() => valid && setLoadingCam(false));
    return () => {
      valid = false;
    };
  }, [device?.serial]);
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
  const min = Number(zoom?.[1] ?? 1),
    max = Number(zoom?.[2] ?? 1);
  const message =
    error || errorText[state.error_message] || state.error_message;
  return (
    <main>
      <header className="row">
        <div className="flex items-center gap-2">
          <img width={36} src={logo} />
          <h1>PhoneCam</h1>
          <span className={"badge " + (manual ? "waiting" : state.phase)}>
            {manual ? "视频待确认" : phases[state.phase]}
          </span>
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
      {manual && (
        <section className="manual row">
          <div>
            <b>
              视频待确认：请在 OBS 中核实画面并手动点击「启动虚拟摄像机」，确认后点右侧完成
              {active && (cfg.muted ? "（麦克风已静音）" : "（麦克风已正常工作）")}
            </b>
            <small>
              如需全自动开播，可在 OBS 中开启带密码的 WebSocket。
              {cfg.obs_tray && "若未看到 OBS 窗口，请从系统托盘打开。"}
            </small>
          </div>
          <button
            onClick={() =>
              act("confirm_manual", { sessionId: state.session_id })
            }
          >
            已在 OBS 开启
          </button>
        </section>
      )}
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
            <span className="small">
              {state.obs_source_size?.join(" × ") ?? "OBS Virtual Camera"}
            </span>
          </div>
          <fieldset disabled={!idle} className="video">
            <label className="col-span-2">
              镜头
              <select
                disabled={!cams.length}
                value={cfg.camera_id}
                onChange={(e) => save({ camera_id: e.target.value, zoom: 1 })}
              >
                {!cams.length && (
                  <option>{loadingCam ? "读取镜头中…" : "等待设备连接"}</option>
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
            {(["capture_size", "output_size"] as const).map((k) => (
              <label key={k}>
                {k === "capture_size" ? "手机采集" : "窗口输出"}
                <select
                  value={cfg[k]}
                  onChange={(e) => save({ [k]: e.target.value })}
                >
                  {sizes.map((v, i) =>
                    k === "output_size" && i === 0 ? null : (
                      <option value={v} key={v}>
                        {labels[i]}
                      </option>
                    ),
                  )}
                </select>
              </label>
            ))}
            <label>
              编码
              <select
                value={cfg.codec}
                onChange={(e) => save({ codec: e.target.value })}
              >
                <option value="h265">H.265</option>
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
                  <option key={n} value={n}>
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
            <div className="flex gap-6 col-span-2">
              <label>
                <input
                  type="checkbox"
                  checked={cfg.mirror}
                  onChange={(e) => save({ mirror: e.target.checked })}
                />
                镜像
              </label>
              <label>
                <input
                  type="checkbox"
                  checked={cfg.obs_tray}
                  aria-describedby="obs-tray-hint"
                  onChange={(e) => save({ obs_tray: e.target.checked })}
                />
                OBS 启动到托盘
              </label>
            </div>
            <small id="obs-tray-hint" className="col-span-2">
              仅在 OBS 已开启带密码的 WebSocket 时生效，方便手动开播时找到窗口。
            </small>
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
        {navigator.userAgent.includes("Windows") && (
          <label>
            便携 OBS 根目录（留空使用标准安装）
            <input
              disabled={!idle}
              value={cfg.portable}
              onChange={(e) => save({ portable: e.target.value })}
            />
          </label>
        )}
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
