# PhoneCam v1 技术架构与实施设计方案（v1.2 评审定稿）

> **项目路径**：`/Users/hao/Desktop/code/phonecam`  
> **技术栈**：Tauri v2（Rust 后端 + React / TypeScript / Tailwind CSS 前端）  
> **目标平台**：macOS（Apple Silicon 优先，本地真机完整验收）+ Windows 10/11（完整跨平台代码、构建脚本与 CI，实机项按清单验收）  
> **阶段目标（v1）**：优先把所有核心功能与安全/稳定性边界做扎实；UI 以清晰实用为主，视觉精修放到后续阶段。

---

## 1. 产品定位与 v1 范围边界

### 1.1 核心定位
将闲置 Android 手机（Android 12+，如小米 12 Pro，即便屏幕漏液/黑屏）改造为 **跨平台（macOS + Windows）低延迟高清摄像头 + 通话降噪无线麦克风 + 坏屏遥控终端**，由单一桌面图形化 App 统一管理。

### 1.2 v1 明确包含（In Scope）
1. **设备发现与手动连接管理**：
   - 展示 USB 与已记忆 Wi-Fi 设备（型号、Android 版本、连接方式、电量、温度、支持镜头列表）；
   - 用户手动点击「启用无线模式」（通过 USB 执行 `adb tcpip 5555` 并记忆 IP）或手动输入 IP 连接，**不做未经确认的后台自动无线抢占接管**。
2. **三大核心模式（单一互斥状态机）**：
   - **游戏纯开麦（`MicOnly`）**：仅启动原生 Rust 音频引擎（不开视频、不启动 OBS），不改动系统默认扬声器。
   - **超清摄像头（`VideoOnly`）**：启动无边框 `scrcpy` 采集窗口 + OBS 虚拟摄像头安全联动。
   - **音视频全开（`Both`）**：先起音频再起视频（串行启动、独立 `scid`），任一路失败默认全停回滚（Fail-Closed）。
3. **辅助工具**：一键 **坏屏遥控**（独立交互式 `scrcpy --no-audio` 投屏控制窗口）。
4. **清晰分离的音视频参数配置与持久化**：
   - 视频参数显式拆分为 **手机端采集分辨率（`capture_size`：4K 3840×2160 / 1080p / 720p）** 与 **输出/捕获窗口分辨率（`output_size`：1080p 1920×1080 / 720p）**；另含镜头 ID、帧率、编码（H.265/H.264）、码率、旋转/镜像、变焦。
   - 音频参数含音频源（`mic-voice-communication` 通话降噪 / `mic` 原声）、目标虚拟声卡设备、软件静音、增益（0.0x–3.0x）、噪声门限（dB）。
5. **环境体检与清晰指引**：检测固定配套工具链、虚拟声卡、OBS 状态及平台权限边界（给出准确状态与手动安装/授权引导，v1 不做自动静默下载安装驱动）。
6. **系统托盘、单实例保护与零残留清理**：托盘与 UI 共用同一 `SessionManager` 状态机；单实例防多开；退出时回收全部子进程与转发端口。

### 1.3 v1 明确不包含 / 延后项（Out of Scope）
- 延后全版本 `scrcpy` 兼容：v1 锁定要求配套 **`scrcpy 5.1`**（及其同源 `scrcpy-server`），低版本/不匹配版本在体检中明确提示升级。
- 延后一键自动安装驱动/自动修复工具链：v1 仅提供准确体检与复制命令/打开说明。
- 延后自研 macOS CoreMediaIO 相机扩展（需 Apple $99/年开发者证书）及 Windows 无 OBS 虚拟摄像头驱动（预留 `VideoSink` trait 给 v2）。
- 延后 iOS 支持、美颜/背景虚化与重度 UI 视觉打磨。

---

## 2. 总体架构与状态机设计

```text
+------------------------------------------------------------------------+
|                     Frontend (React + TS + Tailwind)                   |
|  - 设备栏 (USB / 手动 Wi-Fi / 电量温度)                                  |
|  - 三模式主控 (MicOnly / VideoOnly / Both) + 坏屏遥控 + 停止             |
|  - 音频面板 (输出设备 / 实时电平条 / 瞬时静音 / 增益 / 噪声门限)           |
|  - 视频面板 (镜头 / 采集分辨率 vs 输出分辨率 / 编码码率 / 旋转 / 变焦)    |
|  - 环境体检弹窗 + 可折叠日志抽屉                                         |
+----------------------------+--------------------------------+----------+
                             | Tauri IPC Commands             ^ Events
                             v                                | (state/level/log)
+------------------------------------------------------------------------+
|                       Backend (Rust / Tauri v2)                        |
|  Plugin order: tauri-plugin-single-instance FIRST                      |
|                                                                        |
|  [SessionManager]  <--- IPC 与系统托盘共用唯一状态机与互斥锁             |
|    - 单调递增 generation (u64) + 唯一 session_id (String) + revision    |
|    - 任意阶段检查 generation 取消；失败分步回滚；Both 任一失败默认全停   |
|     |                          |                           |           |
|     v                          v                           v           |
|  [DeviceManager]         [AudioEngine]              [VideoEngine]      |
|  - ADB CLI (macOS强制    - 独立 JAR + 31位 scid     - scrcpy --no-audio|
|    ADB_LIBUSB=1)         - adb forward tcp:0        - 唯一窗口标题      |
|  - 轮询绝不 kill-server  - dummy=0x00 + 4B 0x00726177 - VideoSink trait|
|  - 手动 tcpip 5555       - 4B PCM 帧尾数对齐        - ObsVirtualCamSink|
|  - 镜头与电量/温度查询   - 连续状态重采样 + 水位微调    * 禁盲启虚拟相机 |
|                          - cpal 消费端瞬时静音         * obs-websocket  |
|                          - 优雅停机 + scid核实回收       核验后再开播    |
+------------------------------------------------------------------------+
```

### 2.1 单一状态机与代号取消机制（`core/state.rs`）
- **唯一入口与无长锁原则**：前端 IPC（`start_session` / `stop_session` / `set_audio_controls`）与系统托盘菜单全部路由到同一个 `SessionManager`。**互斥锁绝不跨慢 I/O（网络/子进程/文件/睡眠）**：锁内仅做状态校验、递增 `generation`/`revision`、登记或移出待停止句柄；所有慢 I/O 均在锁外执行，每步关键节点重新获取短锁核对 `generation`。
- **代号与版本**：
  - `session_id`: 每次启动生成的短唯一标识（如 `pc_7a3f1c02`），用于日志追踪、窗口唯一标题、远端 JAR 隔离。
  - `generation: u64`: 每次 `start_session` 或 `stop_session` 单调递增；异步启动的每一步（push JAR、forward、TCP 握手、启动 scrcpy、查窗口句柄、启动 OBS、websocket 核验、`StartVirtualCam` 前后）都检查 `current_gen == my_gen`，一旦过期立刻中止并执行已创建资源的逆序回滚（若刚调用了 `StartVirtualCam` 发现过期，立即执行补偿 `StopVirtualCam`）。
  - `revision: u64`: 每次 `SessionSnapshot` 变化时递增，前端按 `revision` 丢弃乱序旧事件。
- **分路状态与原子语义**：
  - `SessionSnapshot` 独立报告 `phase`（`Idle | Starting | Running | Stopping | Error`）、`mode`、`session_id`、`revision`、`video_state`（`Inactive | Starting | Running | ManualActionRequired | Error`）、`audio_state`（`Inactive | Starting | Running | Error`）、`error_code`、`error_message`。
  - **`Both` 模式**先启动 `AudioEngine`，再启动 `VideoEngine`。任一路致命失败时全停回滚并报告错误。启动中、停止中和异常停机时保持 `hold = true`。两路启动成功后立即解除 `hold`，视频进入 `ManualActionRequired` 也不影响音频。麦克风按用户的 `mute` 设置输出，面板和托盘均可切换静音。「已在 OBS 开启」仅确认当前会话的视频状态。

---

## 3. 核心模块工程细节（v1.1 修订定稿）

### 3.1 工具链发现与版本锁定（`core/tools.rs`）
- 定位 `adb`、`scrcpy`、`scrcpy-server`、OBS 可执行文件（macOS 显式补充 `/opt/homebrew/bin:/usr/local/bin`；Windows 补充应用同级 `bin/`、`Program Files` 等路径）。
- **版本强校验**：
  - 运行 `scrcpy --version` 提取完整版本字符串（如 `5.1`），v1 强制校验主次版本为 **`5.1`**（或与 `scrcpy-server` 完整版本严格一致），避免向 `com.genymobile.scrcpy.Server` 传错版本串。
  - `scrcpy-server` 必须与 `scrcpy` 同源配套（按 `SCRCPY_SERVER_PATH` → `scrcpy` 同目录 → `realpath(scrcpy)/../share/scrcpy/scrcpy-server` 顺序解析并验证文件存在）。
- **Windows 控制台隐藏边界**：
  - `CREATE_NO_WINDOW`（`0x08000000`）**仅用于无 GUI 控制台子进程**（`adb`、版本探测、`scrcpy --list-cameras`）；
  - **绝不对带可视捕获窗口的 `scrcpy` 或 `OBS` 进程设置 `CREATE_NO_WINDOW` 以外破坏窗口可见性的标志**（注意：`CREATE_NO_WINDOW` 仅抑制 console 宿主窗口，不会隐藏 SDL GUI 窗口；实际实现中对无控制台需求的 `adb` 设 `CREATE_NO_WINDOW`，对 GUI `scrcpy` 在 Windows 下确认窗口正常可见且不弹出黑框 CMD）。

### 3.2 ADB 与设备管理（`core/adb.rs`, `core/device.rs`）
- **macOS 强制 `ADB_LIBUSB=1`**：所有 `adb` / `scrcpy` 子进程在 macOS 上统一注入 `ADB_LIBUSB=1`。
- **绝不后台误杀 `adb server`**：设备轮询与状态读取为纯只读操作，永不调用 `adb kill-server`；仅暴露显式 `reset_adb_server()` 命令且仅在 `SessionManager == Idle` 时允许执行。
- **不主动自动无线抢占**：持久化保存 `usb_serial -> last_wifi_ip`，前端列表展示已记忆 Wi-Fi 设备条目，由用户点击连接或点击「开启无线调试（`adb tcpip 5555`）」，不擅自替用户切换连接通道。
- **离线待回收队列**：维护 `pending_cleanup`（记录因设备突然拔线未能清理的 `(serial, forward_port, remote_jar_path, remote_pid, scid)`），设备重新上线时优先回收。

### 3.3 原生 Rust 音频引擎（`core/audio_engine.rs`）
> 已在小米 12 Pro（Android 13）+ `scrcpy 5.1` 真机实测验证全部握手字节流：
> `send_dummy_byte=true send_device_meta=false send_frame_meta=false send_stream_meta=true` → 首字节 `0x00`（dummy），紧接 4 字节大端 **`0x00726177`**（`raw` codec 确认），随后持续输出 48kHz / 2ch / S16LE PCM。

#### 3.3.1 启动与协议握手（彻底修复 P0 协议风险）
1. **31 位有符号安全 `scid`**：生成 `scid = rand::random::<u32>() & 0x7FFF_FFFF`（避开 `0`），格式化为 8 位小写十六进制 `%08x`（如 `0123456a`），100% 满足 Java `Integer.parseInt(s, 16)` 有符号 32 位约束。
2. **独立远端 JAR 路径**：推送至 `/data/local/tmp/phonecam-server-<scid>.jar`（不与用户手动 `scrcpy` 争抢 `/data/local/tmp/scrcpy-server.jar`），并带 `cleanup=false`（由 PhoneCam 自己负责生命周期回收）。
3. **原子端口分配**：执行 `adb -s <serial> forward tcp:0 localabstract:scrcpy_<scid>`，解析 stdout 返回的真实端口号（零 TOCTOU 竞态）。
4. **启动远端音频服务并记录精确远端 PID**：
   - 命令：`adb -s <serial> shell "echo PHONECAM_PID=$$; exec env CLASSPATH=/data/local/tmp/phonecam-server-<scid>.jar app_process / com.genymobile.scrcpy.Server <exact_version> scid=<scid> log_level=info video=false audio_source=<source> audio_codec=raw control=false tunnel_forward=true send_dummy_byte=true send_device_meta=false send_frame_meta=false send_stream_meta=true cleanup=false"`。
   - 读取第一行提取 `remote_pid`（用于超时强制回收时的精确校验）。
5. **TCP 握手与失败检测**：
   - 轮询连接 `127.0.0.1:<port>`（每 100ms 重试，超时 5s）：每次连上先尝试 `read_exact(&mut dummy_1b)`；若立即返回 `EOF`（说明远端 server 尚未 `bind(localabstract)`），关闭并继续重试；读到 1 字节 `0x00` 才算真正连上 `scrcpy-server`。
   - 紧接 `read_exact(&mut codec_hdr_4b)` 并按大端解析 `u32`：
     - **`0x00726177`**：确认 `raw` PCM 编码器已就绪；
     - **`0x00000000` / `0x00000001` 或其他非预期值**：立刻判定音频捕获启动失败（如麦克风被占/拒绝），报错并触发完整回滚，绝不静默播放 0 字节。

#### 3.3.2 PCM 对齐、重采样、时钟漂移与消费端静音
1. **4 字节帧尾数保留（防止跨包错位爆音）**：
   - 源格式固定为 `48000 Hz, 2ch, i16 LE`（每立体声帧 4 字节）。
   - TCP 读线程维护 `carry: [u8; 3]` 与 `carry_len: usize`，将上次未凑齐 4 字节的 0–3 字节尾数拼接到本次读取前部，只消费 `4` 的整数倍字节；任何断连或重建时立刻清空 `carry_len = 0`。
2. **`cpal` 格式与声道协商**：
   - 枚举输出设备，支持 `SampleFormat::F32` / `I16` / `U16` 与实际输出声道数（1ch 单声道自动 `(L+R)*0.5` 下混；2ch 直通；>2ch 填充前两声道其余置零）。
   - 优先请求 `48000 Hz, 2ch`，若虚拟声卡被固定在其他采样率（如 44.1kHz），记录实际 `out_rate`。
3. **连续状态重采样 + 自适应水位微调（消除时钟漂移）**：
   - 维护跨回调连续重采样状态（`frac_pos: f64`、`prev_l/prev_r: f32` 线性插值，连续无接缝）。
   - Ring buffer 总容量 200ms，目标稳态水位 **30ms**（1440 stereo frames）；
   - **平滑微调**：根据当前缓冲水位偏离 30ms 的程度，对重采样步进率施加 ±0.3% 以内的微小比例调节（人耳完全无感），长期运行 2 小时+ 不积压也不欠载；
   - **消费端保护**：
     - 极端积压（网络突发抖动 > 80ms）：在消费端每次限量快进/丢弃少量帧回归 30ms 水位；
     - 欠载（underrun）：平滑淡出至静音零点并进入短时「重缓冲状态」，待缓冲重新蓄满至 30ms 后平滑淡入恢复，避免高频咔哒爆音；
     - **瞬时静音（消费端生效且持续丢弃积压）**：`muted: AtomicBool` 在 `cpal` 回调消费端直接生效——静音期间**仍按正常节奏从 ringbuf 读取并丢弃静音期间的数据**（避免取消静音时突然喷出旧积压声音！），同时按协商格式输出精确静音零点（`F32 => 0.0`, `I16 => 0`, **`U16 => 32768 (0x8000)` 绝不写 0**）！
4. **实时电平与 DSP**：
   - 增益（`gain: AtomicU32`，f32 bits，0.0–3.0x + `clamp(-1.0, 1.0)`）与平滑噪声门限（attack 10ms / release 120ms）在入队或消费前应用；
   - **仅在主窗口可见时**每 50ms（20Hz）发射 `audio-level` 事件，窗口隐藏到托盘时自动停止推送节省 CPU/IPC。
5. **物理延迟诚实目标**：
   - 稳态缓冲 30ms + Android AudioRecord 采集 + 局域网传输 + 声卡输出，**端到端音频延迟目标 < 80ms**（验收阶段实测记录真实延迟）。

#### 3.3.3 优雅停机与防远端残留占麦
1. 将 `muted = true` 并停止/销毁 `cpal::Stream`；
2. 对 `TcpStream` 执行 `shutdown(Shutdown::Both)` 后 drop，等待远端 `scrcpy-server` 收到写错误/EOF **自然退出并释放麦克风**（最多等待 1.5s）；
3. 若超时未退出，仅在同时核实 `remote_pid` 与 `scid` 的前提下执行精确清理：
   `adb -s <serial> shell "grep -a 'scid=<scid>' /proc/<remote_pid>/cmdline >/dev/null 2>&1 && kill -TERM <remote_pid>"`（绝不盲目 `pkill`）；
4. 清理远端临时 JAR `/data/local/tmp/phonecam-server-<scid>.jar`；
5. 查询 `adb -s <serial> forward --list`，核实 `tcp:<port> localabstract:scrcpy_<scid>` 确实属于本会话后执行 `adb -s <serial> forward --remove tcp:<port>`；若设备已离线则入队 `pending_cleanup` 待重连回收。

---

### 3.4 视频引擎与 OBS 零误播联动（`core/video_engine.rs`, `core/obs_sink.rs`）

#### 3.4.1 `scrcpy` 采集窗口启动
- 视频与音频使用各自独立的 `scid`（`scrcpy` CLI 自身生成独立 `scid`），且视频与坏屏遥控均强制 `--no-audio`。
- 唯一窗口标题：`PhoneCam-Capture-<session_id>`。
- 完整 `scrcpy` 采集参数（缺一不可）：
  - `scrcpy -s <serial> --video-source=camera --camera-id=<camera_id> --camera-size=<capture_size> --camera-fps=<fps> --video-codec=<h265|h264> --video-bit-rate=<bitrate> --no-audio --window-title=PhoneCam-Capture-<session_id> --window-borderless --window-width=<output_w> --window-height=<output_h> --window-x=0 --window-y=0`（外加可选 `--camera-zoom=<zoom>`、`--capture-orientation=<orient>`）；
  - 采集与输出清晰分离：`capture_size` 默认 `3840x2160`（4K 超采样，可选 `1920x1080` / `1280x720`）；`output_w x output_h` 默认 `1920x1080`（可选 `1280x720`）；
  - 编码不硬编码厂商专属 encoder 名，跨安卓机型通用。
- 窗口可见性核实：
  - **macOS**：按 `scrcpy` 子进程 PID 通过 `core-graphics` 轮询定位 `kCGWindowLayer == 0`、`kCGWindowIsOnscreen == true` 且宽高 >= 100 的可见 `CGWindowID`；
  - **Windows**：通过 Win32 `EnumWindows` + `GetWindowThreadProcessId` 按 `scrcpy` PID 核实可见、非最小化（`!IsIconic`）顶层 `HWND` 与实际标题匹配。

#### 3.4.2 OBS 配置安全隔离与「先核验、后开播」零误播门禁（彻底修复 P0 隐私风险）
1. **绝不接管或强杀非自有 OBS**：
   - 启动前检测系统是否存在运行中的 OBS 进程；若存在且非 PhoneCam 当前管理的 PID，**直接拒绝接管并报错 `OBS_EXTERNAL_RUNNING`**（提示用户先关闭自己的 OBS，避免破坏用户直播/录屏）。
2. **私有清单 + 持久 UUID 双核验（解决 OBS 保存重建 JSON 剥离顶层字段的问题）与原子写入**：
   - OBS 保存场景集合时会重建 JSON 并剥离自定义顶层键，因此**不依赖顶层自定义字段**，改用双核验机制：
     - PhoneCam 在 `app_config_dir()/managed_obs.json` 私有清单中记录受管的固定 `scene_uuid`、`source_uuid`、`scene_collection_name`、`profile_name`；
     - 写入 `PhoneCam.json` 时固定使用清单中的 `scene_uuid` 和 `source_uuid`（OBS 持久化并原样保留场景与源的 UUID）；写入 `basic.ini` 时保留专属节标记；
     - 二次启动前若磁盘已存在 `PhoneCam.json`，必须核验其场景与源 UUID 与私有清单匹配（若无私有清单或 UUID 不匹配、或混入了非受管源），**拒绝覆盖并报错 `OBS_CONFLICT_UNMANAGED_PROFILE`**！
   - 仅在确认自有 OBS 进程完全退出后，使用 **写 `.tmp` → `fs::rename` 原子替换** 更新场景和配置。
3. **平台配置隔离策略**：
   - **Windows**：若用户配置了便携可写目录的 OBS，优先以 `--portable` 彻底隔离配置；若使用标准安装的 OBS，则与 macOS 一致使用独立 `PhoneCam` Profile/Collection + 退出还原策略。
   - **macOS（共享 OBS 配置目录）**：
     - 启动 OBS 时始终显式传 `--profile PhoneCam --collection PhoneCam --disable-updater --disable-missing-files-check`（不传 `--startvirtualcam`）；
     - 若 `~/Library/Application Support/obs-studio/user.ini` 已存在，启动前记录用户原本的 `[Basic] Profile / ProfileDir / SceneCollection / SceneCollectionFile`；在 `stop_session` 确认**无外部 OBS 运行且当前 `user.ini` 指针仍指向 `PhoneCam`** 时，才将指针还原为用户原值（避免覆盖用户在别处修改过的配置）；
     - 若 `user.ini` 不存在，提示并初始化最小配置（`FirstRun=true`），首次需用户完成 OBS 相机扩展与屏幕录制授权。
4. **平台专属窗口捕获源参数**：
   - **macOS (`screen_capture`)**：`type: 1`, `window: <cg_window_id>`, `show_cursor: false`, `show_hidden_windows: true`，`scale_filter: "lanczos"`，`bounds_type: 2`。
   - **Windows (`window_capture`)**：
     - 显式设置 **`priority: 1`**（按窗口标题优先匹配，规避 OBS 33 `priority: 0` 类匹配与 `SDL_app` 特判的不确定性）；
     - `window`: `"PhoneCam-Capture-<session_id>:SDL_app:scrcpy.exe"`（配合按 PID 核实后的真实类名/标题拼接）；
     - `method: 2`（Windows Graphics Capture）、`client_area: true`、`cursor: false`、`scale_filter: "lanczos"`、`bounds_type: 2`。
5. **彻底去掉 `--startvirtualcam` 盲启 → 只读复用已启用且带密码的 `obs-websocket` 严格核验后开播**：
   - 启动 OBS 时**绝不传 `--startvirtualcam`**！
   - 仅在用户勾选「OBS 启动到托盘」、WebSocket 已启用认证、密码非空且端口有效时传 `--minimize-to-tray`。自动开播成功后，若已勾选该选项则将 PhoneCam 带回前台。核验失败时提示用户从托盘打开 OBS 手动开播。
   - **安全红线**：因 OBS 33 `obs-websocket` 5.7.6 底层按协议族监听无法保证仅绑定回环网卡，**PhoneCam 绝不替未配置的用户默认开启 `obs-websocket`**！
   - 仅当用户已在 OBS 中主动开启 `obs-websocket` 且启用认证密码（读取 OBS 自身 `plugin_config/obs-websocket/config.json` 中 `server_enabled == true && auth_required == true && server_password` 非空）时，PhoneCam 才在确认自有 OBS 进程存活的前提下连接本机 `127.0.0.1:<port>` 并完成 SHA256 鉴权，**依次严格核验 5 项**：
     1. `GetSceneCollectionList` → `currentSceneCollectionName == "PhoneCam"`；
     2. `GetCurrentProgramScene` → `currentProgramSceneName == "PhoneCam"`；
     3. `GetSceneItemList` → 场景内仅包含预期的 `PhoneCam Camera` 源（核对 `sourceUuid` 与私有清单一致）且 `sceneItemEnabled == true`；
     4. `GetInputSettings` → 核验真实输入类型与本会话目标窗口一致（macOS：`screen_capture`, `type == 1`, `window == <本会话 CGWindowID>`；Windows：`window_capture`, `window` 含 `PhoneCam-Capture-<session_id>`, `priority == 1`, `method == 2`），且 `PhoneCam.json` 中 `virtual-camera.type2 == 3`（确认受控 Program 输出路由，不指向其他场景/源），并检查 `GetSceneItemTransform` 几何尺寸 `sourceWidth > 0 && sourceHeight > 0`（注：仅作几何有效性核查，不作为画面非黑屏的绝对证明）；
     5. 调用 `StartVirtualCam` 前后双次复查 `generation`（若过期立即执行补偿 `StopVirtualCam`），再用 `GetVirtualCamStatus` 确认 `outputActive == true`！
   - **Fail-Closed 降级**：如果 `obs-websocket` 未启用、未设密码或以上任一项无法核实，**绝不自动启动虚拟摄像头**；状态置为 `video_state = ManualActionRequired`，在界面明确提示用户在 OBS 窗口里确认画面无误后手动点击「启动虚拟摄像机」（若想以后全自动开播，可按界面指引在 OBS 设置中自行开启带密码的 WebSocket）。

---

### 3.5 环境体检与权限真实边界（`core/env_check.rs`）
- 体检项：
  1. `adb` 路径与版本；
  2. `scrcpy`（要求 `5.1`）与同源 `scrcpy-server` 存在性；
  3. 虚拟声卡输出设备（macOS `BlackHole` / Windows `CABLE Input`），由 `cpal` 实际枚举确认；
  4. OBS Studio 安装路径；
  5. **macOS 专属权限诚实边界**：
     - OBS 相机扩展：解析 `systemextensionsctl list` 核实 `com.obsproject.obs-studio.mac-camera-extension` 为 `[activated enabled]`；
     - **OBS 屏幕录制权限**使用中性蓝灰色 `info` 提示。macOS 无法跨应用检测 OBS 的录屏权限，已在系统设置允许 OBS 时可忽略。源尺寸仅用于几何检查。

---

## 4. Tauri v2 IPC 契约（修订版）

### Commands
- `check_environment() -> EnvReport`
- `list_devices() -> Vec<DeviceInfo>`
- `enable_wifi_mode(usb_serial: String) -> DeviceInfo`
- `connect_wifi_ip(ip: String) -> DeviceInfo`
- `list_cameras(serial: String) -> Vec<CameraInfo>`
- `list_audio_output_devices() -> Vec<AudioDeviceInfo>`
- `get_config() -> AppConfig`
- `save_config(cfg: AppConfig) -> AppConfig`
- `get_session_state() -> SessionSnapshot`
- `start_session(mode: RunMode, serial: String) -> SessionSnapshot`
- `stop_session() -> SessionSnapshot`
- `confirm_manual(session_id: String) -> ()`（仅确认当前运行会话的视频状态）
- `set_audio_controls(muted: bool, gain: f32, noise_gate_db: f32) -> ()`
- `open_screen_control(serial: String) -> ()`
- `reset_adb_server() -> ()`（仅 `Idle` 时允许）
- `set_window_visible(visible: bool) -> ()`（控制 `audio-level` 20Hz 推送开关）

### Events
- `session-state-changed`: `SessionSnapshot`（含 `session_id`, `revision`, `phase`, `mode`, `video_state`, `audio_state`, `obs_source_size`, `error_code`, `error_message`）
- `devices-updated`: `Vec<DeviceInfo>`
- `audio-level`: `{ rms_db: f32, peak: f32, gated: bool, buffer_ms: f32, underruns: u64 }`（仅主窗口可见时 20Hz 推送）
- `app-log`: `{ ts: u64, level: String, message: String }`

---

## 5. 插件注册与跨平台验收清单

### 5.1 Tauri v2 关键工程要求
- `tauri-plugin-single-instance` **必须作为第一个 plugin 注册**；二次启动时唤醒并聚焦已有主窗口。
- `RunEvent::ExitRequested` / `RunEvent::Exit` 与 Ctrl-C 信号确保调用 `SessionManager::shutdown_all()`，回收所有子进程、远端 PID、`adb forward`、OBS 实例及 `user.ini` 还原。

### 5.2 验收矩阵（区分本机实测与 Windows 待实机验收边界）
- **macOS 本机真机必验项（实施阶段在 Mac mini + 小米 12 Pro + BlackHole 2ch + OBS 33.0.3 上完成）**：
  1. `cargo test` 单元测试（必含：4B PCM 拆包对齐、31位 scid、消费端静音丢弃积压与 U16 `0x8000` 静音零点、ringbuf 漂移/欠载重缓冲、OBS 私有清单+UUID 二次启动双核验、同名未受管/错误源拒绝覆盖、错误 `virtual-camera.type2` 路由拒绝自动开播、启动等待中取消并补偿 `StopVirtualCam`、无外部 OBS 且指针仍属本会话时才还原 `user.ini`）；
  2. `MicOnly` 真机实测：不改系统默认扬声器，说话电平实时跳动，消费端瞬时静音生效，实测音频延迟并记录；
  3. `VideoOnly` & `Both` 真机实测：obs-websocket 4 项核验通过（`sourceWidth > 0 && sourceHeight > 0`）后自动开启 `OBS Virtual Camera`；无误播其他 OBS 场景；
  4. 故障恢复实测：运行中拔线/断 Wi-Fi、存在外部 OBS 时拒绝接管、快速切换模式、退出 App 后检查 `ps` / `adb forward --list` / 手机端 `ps` 零残留；
  5. `pnpm tauri build` 生成 macOS `.app` / `.dmg` 安装包。
- **Windows 端构建与实机验收清单（代码完整实现 + CI 自动构建 + 交付给主机实机验证）**：
  1. `scripts/build-windows.ps1` 与 `.github/workflows/release.yml`（`windows-latest`）编译通过；
  2. 实机待验项：VB-Cable 音频延迟与无爆音、OBS WGC (`priority: 1`, `method: 2`, `client_area: true`) 在 100%/125%/150% DPI 缩放下的实际源尺寸与画质、拔线恢复、外部 OBS 拒绝接管与零残留。
