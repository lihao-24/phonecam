# PhoneCam v1 技术架构与实施设计方案

> **项目路径**：`/Users/hao/Desktop/code/phonecam`  
> **技术栈**：Tauri v2（Rust 后端 + React / TypeScript / Tailwind CSS 前端）  
> **目标平台**：macOS（Apple Silicon 优先，本地真机验收）+ Windows 10/11（标准跨平台代码与构建脚本/CI，供游戏机使用）  
> **阶段目标（v1）**：优先把所有核心功能扎实做通、做稳；UI 以清晰实用、结构干净为主，视觉深度打磨放到后续阶段。

---

## 1. 产品定位与范围边界

### 1.1 核心定位
将闲置 Android 手机（Android 12+，如小米 12 Pro，甚至屏幕已损坏/漏液的机器）改造为 **跨平台（macOS + Windows）低延迟 4K 摄像头 + 通话降噪无线麦克风 + 坏屏遥控终端**，通过单一图形化桌面 App 统一控制。

核心卖点：
- **手机端零 App**：完全基于 `adb` + `scrcpy` / `scrcpy-server`，即使手机屏幕彻底黑屏、触控失灵也能持续工作。
- **免费、无水印、真 4K 超采样**：H.265（HEVC）20Mbps 硬件编码 + 1080p 点对点捕获，端到端视频延迟 < 50ms。
- **不改系统默认扬声器即可无线开麦**：纯 Rust 音频引擎直连手机麦克风 PCM 流，定向写入虚拟声卡，打游戏戴耳机听脚步声与开麦完全不冲突。
- **双端无线无缝切换**：同局域网 Wi-Fi（`adb tcpip 5555`）下，Mac 停止后 Windows 一键接管同一台手机，无需拔插线或挪动支架。

### 1.2 v1 明确包含（In Scope）
1. **设备发现与连接管理**：自动发现 USB / 已记忆 Wi-Fi 设备；实时展示型号、连接方式、电量、温度、支持镜头列表；一键激活无线调试并持久化 IP。
2. **三大核心运行模式（互斥状态机）**：
   - **游戏纯开麦（Mic Only）**：仅启动原生音频引擎（不拉视频、不启动 OBS），极低 CPU/GPU 占用，延迟 < 30ms。
   - **超清摄像头（Video Only）**：启动低延迟视频采集 + 自动联动虚拟摄像头。
   - **音视频全开（Cam + Mic）**：摄像头与降噪麦克风同时运行，独立通道互不阻塞。
3. **辅助工具**：一键 **坏屏遥控**（打开可交互 `scrcpy` 投屏控制窗口）。
4. **参数配置与持久化**：镜头选择、分辨率（4K/1080p/720p）、编码（H.265/H.264）、码率、旋转/镜像、变焦、音频源（通话降噪/原声）、麦克风输出目标设备、软件静音/增益/噪声门限。
5. **环境体检与引导**：自动检测 `adb`、`scrcpy`、`scrcpy-server`、虚拟声卡（macOS `BlackHole 2ch` / Windows `VB-Cable`）、OBS Studio 及 macOS 权限状态（屏幕录制 / 相机扩展），提供清晰状态和一键修复引导。
6. **系统托盘与完整生命周期清理**：关闭主窗口默认最小化到系统托盘；支持托盘快捷切换模式、静音、停止、退出；退出时 100% 清理子进程与端口转发。

### 1.3 v1 明确不包含（Out of Scope）
- 不自研 macOS CoreMediaIO Camera Extension（需 Apple Developer $99/年付费签名证书），v1 统一抽象 `VideoSink` trait 并先实现 `ObsVirtualCamSink`。
- 不自研 Windows DirectShow/MediaFoundation 虚拟摄像头驱动（预留 `VideoSink` 扩展点给 v2）。
- 不支持 iOS 设备、不做公网远程穿透、不做美颜/虚拟背景特效。
- v1 不追求重度视觉动效和复杂多套皮肤，聚焦功能完整、状态反馈清晰、操作顺手。

---

## 2. 总体架构设计

```text
+-----------------------------------------------------------------------+
|                     Frontend (React + TS + Tailwind)                  |
|  - 设备栏 / 电量温度 / 一键切换 Wi-Fi                                    |
|  - 三模式主控 (游戏纯开麦 / 超清摄像头 / 音视频全开) + 坏屏遥控            |
|  - 实时音量电平条 / 一键静音 / 增益 / 噪声门限 / 视频参数面板              |
|  - 环境体检向导 (依赖 + 权限绿黄红状态)                                   |
+--------------------------+-----------------------------+--------------+
                           | Tauri IPC Commands          ^ Tauri Events
                           v                             | (state/level/log)
+-----------------------------------------------------------------------+
|                       Backend (Rust / Tauri v2)                       |
|                                                                       |
|  [SessionManager]  状态机: Idle -> Starting -> Running -> Stopping    |
|     |                         |                        |              |
|     v                         v                        v              |
|  [DeviceManager]        [AudioEngine]            [VideoEngine]        |
|  - ADB CLI 封装         - 推送 scrcpy-server     - 启动无边框 scrcpy   |
|  - 强制 ADB_LIBUSB=1    - adb forward 动态端口   - 独立预览/捕获窗     |
|  - USB/Wi-Fi 自动发现   - TcpStream 读 48kHz PCM - 抽象 VideoSink:    |
|  - 电量/温度/镜头查询   - DSP: Gain/Mute/Gate/RMS  ObsVirtualCamSink  |
|  - 一键 tcpip 5555      - ringbuf 漂移水位控制     * macOS: CGWindowID|
|                         - cpal 定向写虚拟声卡      * Win: WGC 窗口匹配 |
|                                                                       |
|  [EnvChecker]           [ConfigStore]            [TrayController]     |
|  - 工具链/驱动/权限体检  - JSON 持久化配置        - 托盘菜单与热切      |
+-----------------------------------------------------------------------+
```

---

## 3. 核心模块工程细节

### 3.1 工具链解析与版本匹配（`core/tools.rs`）
- 需定位三个外部依赖：`adb`、`scrcpy`、`scrcpy-server`（以及可选的 OBS 可执行文件）。
- **查找顺序**：
  1. 用户自定义路径（配置覆盖）；
  2. 应用资源目录（未来打包随附绿色二进制时无缝接管）；
  3. 系统标准安装路径 + `PATH`（macOS 显式补充 `/opt/homebrew/bin:/usr/local/bin`；Windows 补充常见安装目录及 `winget`/本地 `bin/`）。
- **`scrcpy-server` 路径与版本号动态解析**：
  - 通过 `scrcpy --version` 解析主版本号（如 `5.1`、`3.3.1`），绝不写死版本号；
  - `scrcpy-server` 按以下顺序发现：环境变量 `SCRCPY_SERVER_PATH` → 与 `scrcpy` 同目录（Windows 绿色包标准布局）→ `scrcpy` 真实路径（resolve symlink）对应的 `../share/scrcpy/scrcpy-server`（Homebrew 标准布局）。

### 3.2 ADB 与设备管理（`core/adb.rs`, `core/device.rs`）
- **macOS 26 兼容性强制保障**：
  - 在 macOS 上所有调用 `adb` 或 `scrcpy` 的子进程统一设置 `ADB_LIBUSB=1`（已实测证实：macOS 26 默认 IOKit 后端在 USB Hub 场景下会丢失设备，`ADB_LIBUSB=1` 稳定）。
  - **严格禁止后台轮询执行 `adb kill-server`**（防止误杀正在推流的会话）；仅在 `SessionManager == Idle` 且用户主动点「重置 ADB」或明确检测到 daemon 假死时才重启。
- **设备发现与 Wi-Fi 记忆**：
  - 每 3 秒后台刷新设备列表（当存在活跃推流时降低到每 8 秒查一次电量/温度，避免频繁 `adb shell` 干扰）。
  - 当检测到 USB 在线设备时，可一键点击「启用无线模式」：读取 `wlan0` IPv4 → 执行 `adb -s <usb> tcpip 5555` → `adb connect <ip>:5555` → 将 `serial -> ip` 持久化到本地配置。
  - 下次启动即使未插 USB，也会自动尝试 `adb connect <last_ip>:5555`（带 2s 短超时，不阻塞 UI）。
- **摄像头能力探测**：
  - 缓存 `scrcpy -s <serial> --list-cameras` 输出，解析 `camera-id`、朝向（`back`/`front`）、最高分辨率与支持变焦范围，驱动前端镜头下拉框与变焦滑块边界。

### 3.3 原生 Rust 音频引擎（`core/audio_engine.rs`）——核心亮点
> 已在小米 12 Pro（Android 13）真机实测验证：`scrcpy-server` 原生支持 `video=false audio_source=mic-voice-communication audio_codec=raw control=false tunnel_forward=true raw_stream=true`，通过 `adb forward` TCP 吐出纯净 48kHz / 2ch / 16-bit LE PCM（实测约 150–192 KB/s，低延迟稳定）。

#### 音频管线设计
1. **启动手机端音频服务**：
   - 生成随机 8 位十六进制 `scid`（例如 `7a3f1c02`）与本地空闲 TCP 端口（`TcpListener::bind("127.0.0.1:0")` 获取后释放，或指定端口段重试）。
   - `adb -s <serial> push <scrcpy-server> /data/local/tmp/phonecam-server.jar`（可通过比较文件大小跳过重复推送，启动更快）。
   - `adb -s <serial> forward tcp:<port> localabstract:scrcpy_<scid>`。
   - 启动子进程：`adb -s <serial> shell CLASSPATH=/data/local/tmp/phonecam-server.jar app_process / com.genymobile.scrcpy.Server <version> scid=<scid> video=false audio_source=<source> audio_codec=raw control=false tunnel_forward=true raw_stream=true cleanup=false`。
   - 轮询 `TcpStream::connect("127.0.0.1:<port>")`（最多等待 4s，每 100ms 重试，直到首包到达）。
2. **输出设备定向打开（`cpal`）**：
   - 通过 `cpal::default_host().output_devices()` 枚举全部音频输出设备；
   - 默认自动选择规则：
     - macOS：名称包含 `BlackHole`（优先 `BlackHole 2ch`）
     - Windows：名称包含 `CABLE Input`（VB-Audio Virtual Cable）
   - **完全不修改操作系统默认输出设备**，用户耳机/音箱照常播放游戏与会议声音。
   - **采样率与声道适配**：
     - 优先向 `cpal` 请求 `48000 Hz, 2 channels`（匹配 `scrcpy-server` 输出）；
     - 若目标虚拟声卡当前被固定在非 48kHz（如 44.1kHz）或单声道，使用轻量线性重采样器 + 声道混缩（stereo↔mono）实时转换，确保不报错、不变调。
3. **实时 DSP 与时钟漂移控制**：
   - TCP 读线程将 `i16` LE 字节流转为 `f32`（`[-1.0, 1.0]`），支持：
     - `AtomicBool` 一键静音（Mute）
     - `AtomicU32` 软件增益（`0.0x ~ 3.0x`，硬限幅 `clamp(-1.0, 1.0)` 防爆音）
     - 简易平滑噪声门限（Noise Gate：可设阈值 dB，带 10ms attack / 120ms release 包络平滑，减少打游戏键盘敲击底噪）
     - 实时 RMS 电平计算（每 50ms 通过 Tauri Event `audio-level` 推送给前端）
   - **Ring Buffer（`ringbuf`）防漂移策略**：
     - 缓冲区总容量 200ms；目标稳态水位 30ms；
     - 写入侧若发现积压 > 80ms（因 Android 与 PC 时钟频偏或 Wi-Fi 抖动），主动丢弃最老数据回到 30ms 水位，彻底防止越用延迟越高；
     - `cpal` 音频回调线程严格 **无锁、无内存分配、无阻塞**，欠载时平滑输出 `0.0` 防咔哒声。
4. **干净清理**：
   - 停止时设置取消标志 → 断开 `TcpStream` → 关闭 `cpal::Stream` → kill 本地 `adb shell` 子进程 → 执行 `adb -s <serial> forward --remove tcp:<port>`。

### 3.4 视频引擎与 OBS 联动（`core/video_engine.rs`, `core/obs_sink.rs`）
抽象 `VideoSink` trait，以便 v2 未来扩展 Windows 无 OBS 驱动：
```rust
#[async_trait]
pub trait VideoSink: Send + Sync {
    async fn start(&mut self, target: CaptureTarget, cfg: &VideoConfig) -> Result<()>;
    async fn stop(&mut self) -> Result<()>;
    fn is_running(&self) -> bool;
}
```

#### v1 默认实现：`ObsVirtualCamSink`
1. **`scrcpy` 捕获窗口启动**：
   - 始终传 `--no-audio`（音频全权交由 `AudioEngine` 处理，避免双端抢占或串音）；
   - 参数：`scrcpy -s <serial> --video-source=camera --camera-id=<id> --camera-size=<size> --camera-fps=<fps> --video-codec=<codec> --video-bit-rate=<bitrate> --no-audio --window-title=PhoneCam-Capture --window-borderless --window-width=1920 --window-height=1080 --window-x=0 --window-y=0`（外加可选 `--camera-zoom`、`--capture-orientation`）；
   - 编码器策略：用户选 `h265` 时传 `--video-codec=h265`（不写死高通专属 encoder 名，由 `scrcpy-server` 自动选当前机型最优硬件 H.265 编码器，兼顾三星/联发科/像素等所有安卓机型！）。
2. **OBS 配置完全隔离（保护用户原有 OBS 场景！）**：
   - 绝不覆盖用户现有的其他 Profile 或 Scene Collection，仅读写独立路径：
     - macOS：`~/Library/Application Support/obs-studio/`
     - Windows：`%APPDATA%\obs-studio\`
   - 仅当 `user.ini` 不存在时才初始化 `FirstRun=true`（跳过首次向导）；若用户已有 `user.ini`，**不覆盖用户的默认配置**，仅通过 CLI 参数 `--profile PhoneCam --collection PhoneCam` 显式指定加载我们的专属配置！
   - 生成/更新独立 Profile `basic/profiles/PhoneCam/basic.ini`（1920x1080@30fps）与独立 Scene `basic/scenes/PhoneCam.json`（`scale_filter: "lanczos"`，`bounds_type: 2`）：
     - **macOS**：使用 Rust `core-graphics` crate 按 `scrcpy` 子进程 PID 轮询窗口（`kCGWindowLayer == 0`, `Width >= 100`, `Height >= 100`），拿到精确 `CGWindowID` 后写入 `PhoneCam.json` 的 `screen_capture`（`type: 1`）源。
     - **Windows**：在 `PhoneCam.json` 中写入 `window_capture` 源（`method: 2` 即 Windows Graphics Capture，`window: "PhoneCam-Capture:SDL_app:scrcpy.exe"`，`priority: 0` 按标题优先匹配），无需动态查 HWND 即可稳定抓取无边框窗口。
3. **OBS 进程管理防竞态**：
   - 若 PhoneCam 自身管理的 OBS 实例仍在运行，先优雅退出它并等待进程完全结束（避免旧 OBS 退出时覆写磁盘场景），再写 `PhoneCam.json`，最后启动 OBS：
     `obs --profile PhoneCam --collection PhoneCam --startvirtualcam --disable-updater --disable-missing-files-check [--minimize-to-tray]`。
   - **重要保护**：如果检测到用户自己正在运行非 PhoneCam 的 OBS（例如正在直播/录屏），不强杀用户的 OBS，而是给出清晰提示。

### 3.5 环境体检模块（`core/env_check.rs`）
提供统一结构 `EnvReport`，返回每项检查的 `status (ok | warn | missing)`、详情文本与修复指引：
1. **ADB (`adb`)**：检查可执行路径与版本。
2. **scrcpy & scrcpy-server**：检查版本（要求 >= 2.2 支持 camera 与 audio）。
3. **虚拟麦克风驱动**：
   - macOS：用 `cpal` 检查是否存在名称含 `BlackHole` 的输出设备；缺失时给出 `brew install --cask blackhole-2ch` 提示/按钮。
   - Windows：用 `cpal` 检查是否存在 `CABLE Input`；缺失时给出 VB-Cable 官方下载指引。
4. **OBS Studio**：检查 `/Applications/OBS.app`（macOS）或常见安装路径（Windows）。
5. **macOS 专属权限体检**：
   - 屏幕录制权限：调用 `CGPreflightScreenCaptureAccess()` 检测；
   - 相机系统扩展：解析 `systemextensionsctl list` 检查 `com.obsproject.obs-studio.mac-camera-extension` 是否为 `[activated enabled]`。

### 3.6 配置持久化与托盘（`core/config.rs`, `core/tray.rs`）
- 配置文件保存于 Tauri 标准 `app_config_dir()/config.json`（含设备 Wi-Fi IP 记忆表、视频/音频默认参数、托盘行为、OBS 静默启动开关）。
- 系统托盘支持：
  - 实时标题/状态提示（如 `PhoneCam - 运行中 (音视频全开)`）；
  - 菜单项：打开主界面 / 游戏纯开麦 / 超清摄像头 / 音视频全开 / 一键静音 / 停止全部 / 退出 PhoneCam；
  - 主窗口点击关闭按钮默认隐藏至托盘（托盘点「退出」才真正退出并释放全部进程）。

---

## 4. Tauri v2 前后端 IPC 契约

### Commands（前端调用后端）
- `check_environment() -> EnvReport`
- `list_devices() -> Vec<DeviceInfo>`
- `enable_wifi_mode(usb_serial: String) -> DeviceInfo`
- `connect_wifi_ip(ip: String) -> DeviceInfo`
- `list_cameras(serial: String) -> Vec<CameraInfo>`
- `list_audio_output_devices() -> Vec<AudioDeviceInfo>`
- `get_config() -> AppConfig`
- `save_config(cfg: AppConfig) -> ()`
- `get_session_state() -> SessionSnapshot`
- `start_session(mode: RunMode, serial: String) -> SessionSnapshot`（`RunMode = MicOnly | VideoOnly | Both`）
- `stop_session() -> SessionSnapshot`
- `set_audio_controls(muted: bool, gain: f32, noise_gate_db: f32) -> ()`
- `open_screen_control(serial: String) -> ()`（坏屏遥控，独立于音视频会话）
- `reset_adb_server() -> ()`（仅允许在 `Idle` 时调用）

### Events（后端推送前端）
- `session-state-changed`: `SessionSnapshot`（状态变更、当前模式、错误原因）
- `devices-updated`: `Vec<DeviceInfo>`（设备插拔、电量、温度更新）
- `audio-level`: `{ rms_db: f32, peak: f32, gated: bool, buffer_ms: f32 }`（20Hz 实时电平）
- `app-log`: `{ ts: u64, level: String, message: String }`（运行日志流，便于排障）

---

## 5. 目录结构规划

```text
/Users/hao/Desktop/code/phonecam/
├── docs/
│   └── DESIGN_V1.md
├── package.json
├── pnpm-lock.yaml
├── vite.config.ts
├── tsconfig.json
├── tailwind.config.ts
├── index.html
├── src/                        # React + TS + Tailwind 前端（功能优先、结构清晰）
│   ├── main.tsx
│   ├── App.tsx
│   ├── types/ipc.ts
│   ├── api/tauri.ts
│   └── components/
│       ├── DeviceBar.tsx       # 设备选择 / Wi-Fi 切换 / 电量温度
│       ├── ModeControls.tsx    # 三大模式按钮 + 坏屏遥控 + 停止
│       ├── AudioPanel.tsx      # 输出设备选择 / 实时电平条 / 静音 / 增益 / 噪声门限
│       ├── VideoPanel.tsx      # 镜头 / 分辨率 / 编码 / 码率 / 旋转 / 变焦
│       ├── EnvCheckModal.tsx   # 环境体检与一键修复指引
│       └── LogDrawer.tsx       # 可折叠运行日志面板
├── src-tauri/
│   ├── Cargo.toml
│   ├── tauri.conf.json
│   ├── capabilities/default.json
│   ├── icons/
│   └── src/
│       ├── main.rs
│       ├── lib.rs
│       ├── commands.rs
│       ├── state.rs
│       └── core/
│           ├── mod.rs
│           ├── types.rs
│           ├── config.rs
│           ├── tools.rs
│           ├── adb.rs
│           ├── device.rs
│           ├── audio_engine.rs
│           ├── video_engine.rs
│           ├── obs_sink.rs
│           ├── env_check.rs
│           └── tray.rs
├── scripts/
│   └── build-windows.ps1       # Windows 本地一键构建脚本
└── .github/
    └── workflows/
        └── release.yml         # macOS + Windows 双端自动构建 CI
```

---

## 6. 分阶段实施与验证计划

### Milestone 1：工程骨架 + 设备与体检模块
- 初始化 Tauri v2 + Vite + React + Tailwind v4 工程。
- 实现 `tools`、`adb`、`device`、`config`、`env_check`。
- 验收：`cargo test` 通过；可列出本机小米 12 Pro、读取电量温度与镜头列表、正确输出环境体检报告。

### Milestone 2：原生 Rust 音频引擎（含 Mac 真机联调）
- 在本机安装 `blackhole-2ch`（验证权限与系统音频设备可见）。
- 实现 `AudioEngine`（`scrcpy-server` raw PCM TCP 拉流 + DSP + `ringbuf` 漂移水位控制 + `cpal` 定向写入虚拟声卡）。
- 验收：运行 `MicOnly` 模式，**不改动系统默认扬声器**，实时 RMS 电平条随说话跳动，macOS 系统设置「输入 → BlackHole 2ch」能清晰收到小米 12 Pro 麦克风声音且无爆音、延迟 < 50ms。

### Milestone 3：视频引擎 + OBS 联动 + 三模式状态机 + 托盘
- 实现 `VideoEngine`、`ObsVirtualCamSink`（macOS `CGWindowID` 精准绑定 + Windows `window_capture` 适配）、`SessionManager`、`TrayController`、`open_screen_control`。
- 验收：`VideoOnly` 与 `Both` 模式均能稳定点亮 4K/1080p 画面并激活 `OBS Virtual Camera`；`Both` 模式下视频+麦克风并发稳定运行；切换模式、关闭窗口缩托盘、彻底退出均零僵尸进程、零端口转发残留。

### Milestone 4：完整前端功能页面 + 打包与跨平台构建文件
- 完成实用清晰的前端界面（设备栏、三模式控制、音视频参数、实时电平条、体检面板、日志抽屉）。
- 完成 macOS 本地 `pnpm tauri build` 验证（生成 `.app`/`.dmg`），补充 Windows 构建脚本与 GitHub Actions workflow。
- 编写 `README.md`（含 Mac 与 Windows 安装步骤、依赖说明与故障排查）。

---

## 7. 待 Codex 评审重点关注的问题

1. **音频引擎稳定性与边界**：
   - `scrcpy-server` `raw_stream=true` 的 PCM 字节对齐（TCP `read` 可能读到奇数字节导致 `i16` 错位！）与断线重连处理；
   - `cpal` 跨平台（CoreAudio / WASAPI）非 48kHz 设备兼容策略及 `ringbuf` 欠载/溢出抖动控制；
   - `adb shell` 启动的远端 `app_process` 在本地进程被 kill 时是否会在 Android 上残留占用麦克风（需评估是否用 `kill`/`pkill` 或关闭 TCP socket 让 `scrcpy-server` 自行退出）。
2. **OBS 配置隔离与并发竞态**：
   - 当用户本机已运行自己的 OBS 实例时，如何准确区分并安全提示而不破坏用户环境；
   - OBS 退出后磁盘写回与写入 `PhoneCam.json` 的时序保障；
   - Windows `window_capture`（WGC）对无边框 SDL3 窗口的精确匹配字符串与多显示器兼容性。
3. **Tauri v2 工程结构与权限安全**：
   - Tauri v2 capabilities、托盘行为、单实例防多开（`tauri-plugin-single-instance`）、Mac 窗口焦点与权限处理；
   - Windows 端 `adb`/`scrcpy` 子进程创建时隐藏黑色 CMD 弹窗（`CREATE_NO_WINDOW`）。
4. **遗漏项或过度设计检查**：
   - 哪些设计在 v1 过于复杂可以简化？哪些隐藏坑点尚未覆盖？
