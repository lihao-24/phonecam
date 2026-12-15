# PhoneCam v2 · macOS / Windows 无头直出视频管线

v2.1 定稿 · 2026-12-15 · 仓库基线 `3c73f73` · Android 12+ · scrcpy-server 5.1 · OBS Studio 33.0.3 的虚拟摄像头组件

## 1. 交付边界与决策

用户点击「超清摄像头」或「音视频全开」后，只需在会议应用选择 **OBS Virtual Camera**。PhoneCam 在后台解码、缩放、推帧。隐藏 PhoneCam、切换桌面和遮挡窗口都不影响视频。全程不启动 OBS 主程序或 scrcpy 桌面程序，不读写 OBS 配置，不截屏，不要求录屏权限。首次安装或激活驱动可能需要用户操作。仅「坏屏遥控」显式启动交互式 scrcpy 窗口。

| 决策 | macOS | Windows 10/11 x64 |
|---|---|---|
| 4K30 手机编码起点 | H.265 Main 8-bit，20 Mbps，保留 H.264 可选 | H.264 8-bit，30 Mbps，不依赖 HEVC 扩展 |
| 解码与处理 | VideoToolbox 解码，VTPixelTransferSession 等比缩放及颜色转换 | Media Foundation H.264 解码器，Video Processor MFT，优先 D3D11，支持系统内存路径 |
| 输出 | IOSurface BGRA 1920×1080，CMIO Sink | 紧凑 NV12 1920×1080，命名共享内存 |
| 时序 | 事件驱动，新图转换完成立即推送，不翻倍 | 固定 30 Hz，间隔 333333 个 100 ns 单位 |
| 方向 | 手机先镜像再顺时针旋转 | 手机仅镜像，主机缩放后旋转，避免竖向 4K 解码高度超限 |

首版统一 1080p 画布，默认 Fit 保全画面。采集仍可选 4K / 1080p / 720p。会议应用的协商尺寸、手机请求尺寸、实际码流尺寸和写入画布是四个不同概念。码率是调优起点，弱网络优先手选 1080p30，H.264 可从 12 Mbps、H.265 从 8 Mbps 起试。保持现有手动码率控件。默认值、保活阈值、内存预算和验收目标均为设计选择，需通过下文试验校准。

**证据边界**　已有独立写入 PoC 在 M4、macOS 26.3.1、未运行 OBS / scrcpy、无录屏权限时成功入队 180 帧，队列满 0 次，移除回调 180 次，开始和停止状态均为 0。这证明该环境允许第三方进程写 Sink。真实压缩流解码、长时引用归属、并发写者、会议端成像和 Windows 真机仍需分开验收。设计阶段仅核对源码、SDK 和本地工具。2.0.0 实现阶段另用 4K 合成流验证解码与 CMIO，未连接手机。下文第 9 节区分已执行检查和后续验收。

## 2. 数据流与模块职责

```text
SessionManager (generation, session_id, revision, cancel)
 ├─ AudioEngine ─ scrcpy_session(Audio) ─ raw PCM ─ DSP / CPAL ─ BlackHole / CABLE
 ├─ VideoEngine
 │   Android Camera2 → MediaCodec → scrcpy_session(Video) → TCP reader
 │     → video_stream::Demuxer → Annex-B / 参数集 / 等待随机接入点
 │     → platform::Decoder → 可见区域、色彩与等比缩放 → 最新完成帧
 │     → 单写者 → macOS CMIO Sink 或 Windows OBSVirtualCamVideo
 └─ Job::Screen（用户手动）→ scrcpy --no-audio --window-title=PhoneCam Control
```

在 `src-tauri/src/core/` 内拆分，复用已有 `adb.rs`、`tools.rs`、`state.rs`，保持 Tauri 单实例和托盘共用入口。

| 文件 | 职责和约束 |
|---|---|
| `scrcpy_session.rs` | 从 `audio_engine.rs` 移入 `scid`、`Remote`、启动、PID、TCP、取消和回收。`open(kind, cfg, token)` 返回租约所有者及 socket，音频和视频各一份。另有短命令 `list_cameras`。 |
| `audio_engine.rs` | 保留声卡选择、RAW 校验、reader、DSP、CPAL。音频回调只访问自身 ring 和原子量。 |
| `video_stream.rs` | `Demuxer<R: Read>::next() → Unit`，内部消费 Session / Config，返回带格式与 epoch 的 AU，纯 Rust，无平台依赖。NAL 校验、参数集、时间基和方向计算可独立测试。 |
| `video_engine.rs` | 创建读流、解码处理、按平台输出，统一监督超时和首帧确认，通过 `Controls`、线程作用域与 `Stats` 管理取消、回收与统计。测试直接注入 `Read`，单测独立检查帧龄阈值。 |
| `video/macos.rs` + `native/video_macos.m` | Objective-C/C 窄 ABI，封装 VT、CV、CMIO 对象与回调，Rust 只持有不透明句柄和状态码。 |
| `video/windows.rs` + `video/obs_queue.rs` | MTA 线程持有 MF、D3D 对象。输出为有所有权的紧凑 NV12。队列布局和序列化与 Win32 映射分开。 |
| `video/mod.rs` | `cfg` 选择具体实现。`Decoder::decode(&Unit)`、`Sink::open / push / healthy / close`。平台帧类型不同，禁止为了统一接口把 macOS 表面转成 Rust 字节数组。 |

只在 macOS 用 `build.rs` 的 `cc` 编译 ARC 桥，链接 Foundation、AppKit（进程检测）、CoreMedia、CoreVideo、VideoToolbox、CoreMediaIO、IOSurface。保留 `tauri_build::build()`。Windows 优先对齐锁文件的 `windows 0.62.2`，启用 COM、MediaFoundation、D3D11、DXGI、Registry、Memory、Foundation、Security 等实际使用的 feature。原生句柄在所属线程释放，禁止跨线程裸传 COM 指针。任何 FFI 回调都不得跨 ABI 抛异常或 unwind。

**背压**　读流和解码共用专用线程，一次处理一个受大小限制的 AU，不增加压缩队列，按 TCP 背压保持参考帧顺序。写者独立运行，使用容量为 1 的唤醒通道。解码输出仅保留最新完整帧，交换时只移动引用，旧帧立即释放。输出者不在锁内缩放、等待 GPU、调用驱动或发 IPC。帧计数用原子量，UI 每秒采样一次。

## 3. 共享 scrcpy_session 与启动命令

### 3.1 工具发现与租约

1. `tools::server_51()` 独立寻找服务端。显式 `SCRCPY_SERVER_PATH` 优先，错误直接报出。否则搜索应用资源或同目录 `bin/scrcpy-server`、独立工具目录、Homebrew 的 `/opt/homebrew/share/scrcpy/scrcpy-server`、`/usr/local/share/scrcpy/scrcpy-server`、已安装包的真实路径及 Windows 解压目录。允许只放官方 `scrcpy-server-v5.1`，同时支持无后缀名称。安装指引给出单文件位置和环境变量。核对现有 SHA-256 `7adb82c9634e015df3b34d7eef44a2a0fde4cd2a5d302a886e438e47f15c1739`（本机 Cellar 文件一致）。无需启动客户端探测版本。ADB 仍可单独安装。独立服务端可从官方 5.1 发布页下载，初版不在运行时自动下载。仅 `Job::Screen` 走 `Scrcpy::discover` 并核验 5.1。
2. 每路独占 `Lease {serial, scid, pid, port}`。随机非零正 31 位整数，八位小写十六进制，最高位 0–7。原子保留未被活动集合及 `pending_cleanup` 使用的 ID，碰撞重选。`adb -s <serial>` 必须显式选定设备。保持 macOS `ADB_LIBUSB=1` 与 Windows 隐藏控制台。禁止自动切无线、重置 ADB、杀其他客户端、全量删除 forward。
3. 先落盘租约，再 push 独立 `/data/local/tmp/phonecam-server-<scid>.jar`，再 `forward tcp:0 localabstract:scrcpy_<scid>`，保存实际端口。`shell` 先将 PID 写入本路 JAR 同名 `.pid` 文件，再回显 `PHONECAM_PID=$$` 再 `exec`，校验 PID > 1 并立即保存。每个有副作用的步骤先登记结果再检查取消。stdout/stderr 持续限量排空，屏蔽序列号、地址和原始内容。仅在 loopback 连接尚未收到 dummy 时重试短暂拒绝或空 EOF。收到协议字节后禁止盲重连。
4. 沿用 push 12 s、普通 ADB 6 s、PID 4 s、连接 5 s 的上限，检查分片 ≤ 100 ms。子进程用可取消等待并回收，TCP 读超时保留部分头和载荷进度，取消通过克隆 socket 的 `shutdown(Both)` 唤醒。视频收到 dummy 后 8 s 内必须准备好首个可发布帧。超时、错误、用户停止和退出走同一幂等回收。
5. 停发、关 socket、等待本路 shell 自退（最多 250 ms，之后远端清理命令共享 3 s 预算）。只在对应设备 `/proc/<pid>/cmdline` 中按 NUL 分隔精确匹配 Server 类和完整 `scid=...` 参数后对该 PID 发 TERM，复查并防 PID 复用。仅移除精确匹配 serial、端口和 abstract 名的 forward 及自有 JAR。端口尚未落盘时按唯一 serial + abstract 反查。PID 未知时只用对应 `.pid` 提供的候选，仍须验证两个参数，无法证明归属则保留待清理记录，不猜 PID。某步失败仍尝试其余独立步骤，最后回收本地 child 和管道线程。离线时保留租约，`recover` 只在无启动、无活动、无清理、无枚举占用且设备在线时执行，不与新租约竞争。兼容 v1 租约格式。

### 3.2 精确参数

下列为逻辑命令，换行仅为排版。实际把服务端参数逐个安全引用后拼成单条远端脚本，版本串是第一个参数。`camera_id` 只允许已枚举或校验过的非空值，含空格也必须保持单个参数。数值由验证后的类型格式化，禁止直接拼用户字符串。

```text
echo PHONECAM_PID=$$; exec env CLASSPATH=/data/local/tmp/phonecam-server-<scid>.jar
app_process / com.genymobile.scrcpy.Server 5.1
scid=<scid> log_level=info tunnel_forward=true cleanup=false
video=true audio=false control=false video_source=camera
send_dummy_byte=true send_device_meta=false send_stream_meta=true send_frame_meta=true
camera_id=0 camera_size=3840x2160 camera_fps=30 camera_zoom=1.0
video_codec=h265 video_bit_rate=20000000 capture_orientation=0
video_codec_options=frame-rate=30,i-frame-interval=1 downsize_on_error=false
```

- 例为 Mac 默认。Windows 改 `video_codec=h264 video_bit_rate=30000000`。`video_bit_rate` 是十进制 bps，以 Mbps 乘 1,000,000 并检查溢出。`camera_size` 是 `宽x高`，`camera_fps` 指定相机 AE 目标范围，用户可选 15/24/30/60，需镜头支持。Windows 4K 首版限制 ≤ 30 fps，超限提示降档，避免超出 H.264 Level 5.1。`camera_zoom` 缺省 1，可传有限十进制浮点。显式尺寸失败不暗降。`raw_stream=true` 会关掉所需元数据，禁止使用。
- `SurfaceEncoder` 默认编码器 `frame-rate=60`、I 帧间隔 10 s、请求 limited range，可在 100 ms 无新帧时重复。`CodecOption` 默认解析 int，首版用上例覆盖编码器帧率为所选 fps、请求 1 s GOP，避免长时间等 IDR。厂商未必遵守，实际按码流判断。`control=false` 没有请求新关键帧的控制通道。
- 音频保持 `video=false audio=true audio_source=<source> audio_codec=raw control=false tunnel_forward=true send_dummy_byte=true send_device_meta=false send_stream_meta=true send_frame_meta=false cleanup=false`，独立 dummy 后 `00 72 61 77` 再接 PCM，禁止套用视频 session 头。
- `device::cameras` 复用独立 JAR 和短租约执行 `Server 5.1 scid=<scid> cleanup=false list_cameras=true`，可选 `list_camera_sizes=true`。`Server.main` 在开 socket 前输出并退出，无 forward、无采集。保留 `--camera-id=` 行解析。改为用户打开镜头选项时按需查询，按设备缓存，启动时取消并回收旧查询，失败保留已配置 ID。后台轮询不得触发相机枚举。

## 4. 线协议与解码输入

### 4.1 以 5.1 两端源码为准

**bit 63 是 session，bit 62 是 config，bit 61 是 keyframe**（最低位为 bit 0）。旧版的 63/62 配置与关键帧布局会使读指针错位。`Streamer.writeVideoHeader` 只写 4 字节 codec ID。分辨率来自独立的、可重复出现的 12 字节 session 记录。所有多字节整数为大端。

| 顺序 | 字段 | 处理 |
|---|---|---|
| 每条 forward 视频连接一次 | `u8 dummy = 0` | 非零报握手错误。关闭 device meta 后没有设备名。 |
| 紧接一次 | `u32 codec_id` | `68 32 36 34` / `68 32 36 35` 为 ASCII h264 / h265，须与请求相符。0 为 disabled、1 为配置错误。也可能在给出 ID 前直接 EOF。 |
| 首条必为 session，之后任意记录边界可再出现 | `u32 flags, u32 width, u32 height` | 先看 `header[0] & 0x80`。`flags = 0x80000000 或 0x80000001`，低位为 client resize。没有后续 payload，不读第二次 codec。 |
| 其他记录 | `u64 pts_flags, u32 size, u8[size]` | bit 63 必为 0。配置包值恰为 `1<<62`，无有效 PTS。普通包 `key = flags & (1<<61) != 0`，`pts_us = flags & ((1<<61)-1)`。配置与 key 组合或未知 session 标志按协议错误处理。 |

下方十六进制金样按字段分行，两个载荷以占位符表示。

```text
00 68 32 36 34                               dummy + h264
80 00 00 00 00 00 0f 00 00 00 08 70          session 3840 × 2160
40 00 00 00 00 00 00 00 00 00 00 12          config，随后 18 字节
<18 bytes>
20 00 00 00 00 00 82 35 00 00 01 00          key，33333 µs，随后 256 字节
<256 bytes>
```

`read_exact` 等价循环需处理 TCP 短读、粘包、Interrupted、超时、EOF。每个头固定读满 12 字节再分支。尺寸非零、偶数、每边 ≤ 4096，支持横竖，按平台再限制。`size` 非零，上游上限 64 MiB，PhoneCam 对 4K SDR 先限媒体 16 MiB、累计配置 1 MiB、每 AU 1024 NAL。超限在申请内存前终止，所有长度、步幅、时间单位转换使用 checked 运算和可失败分配。截断、非预期 codec 和丢失边界直接停该路，禁止在载荷中猜下一包头。

### 4.2 Annex-B、参数集和重建

1. 5.1 原样转发 MediaCodec buffer，帧头给出 AU 边界。仅接受有 `00 00 01` 或 `00 00 00 01` 的 Annex-B，逐包扫描，保留防竞争字节，解析 RBSP 时才去 `03`。验证 NAL 长度、forbidden bit、HEVC 两字节头和 temporal_id_plus1。无起始码时报告格式不支持，不启发式混读长度前缀。
2. config 和媒体内都提取参数集。H.264 为 SPS 7 / PPS 8 / IDR 5，H.265 为 VPS 32 / SPS 33 / PPS 34 / IDR 19、20。每种类型保留一个活动参数集，在 IDR 验证 PPS → SPS → VPS（HEVC）引用链和首个 IDR slice 的 PPS ID、位深、显示裁切与编码尺寸，保护 Exp-Golomb 长度。使用有界解析器，首版只接收逐行 8-bit 4:2:0 SDR。相同参数集去重。同一配置分多包要合并。保留 SEI 与必要非 VCL 数据，不把纯配置当图像。拒绝缺片、空 NAL、超出支持的层或 HDR，错误不穿透 FFI。
3. `AwaitSession → AwaitConfig → AwaitIDR → Decoding`。首帧和恢复均须完整参数集及真实 IDR，key 标志是提示，单靠它不放行普通 I 帧或 HEVC CRA。首版不解 CRA 前导图像。只产 CRA 或 GOP 过长触发 `VIDEO_NO_IDR`，提示换 H.264 / 1080p。发送顺序按解码顺序，媒体 PTS 减首个有效 PTS，用有符号差，允许 B 帧重排。输出按 PTS 抛弃迟到旧图像，不倒退。Mac 用 `CMTime(value: Δus, timescale: 1000000)`，MF 用 `Δus × 10`。输出驱动时间另取本机单调时钟。
4. 新 session 即使同尺寸也增 `epoch`、清旧配置、清最新帧并等待新参数。活动参数集改变则保留经验证的新链，增 epoch，立即检查当前包是否可用 IDR。隔离旧回调，停止旧输入，flush / invalidate，重建解码和转换器。允许编码对齐填充，以 clean aperture 为准，尺寸与 session 无法解释地冲突则拒绝。输出画布和设备保持不变。结构错误和解码失败立即停止。重建期间超过 2 s 无新画面也终止。重复 config、session 或心跳不能重置超时。
5. Mac 给 `CMVideoFormatDescriptionCreateFromH264ParameterSets` 或 `CMVideoFormatDescriptionCreateFromHEVCParameterSets` 传去起始码的参数集，`nalUnitHeaderLength=4`。每个媒体 NAL 单独写 `u32be(len) + NAL`，去掉已入描述的参数集，拼成一份 AVCC/HVCC 风格 sample，保留多个 slice。保证 `CMBlockBuffer` 拥有数据直到同步提交完成。Windows 保留 Annex-B，按 `packet_merger.c` 思路在关键 AU 前补齐未内联的 SPS/PPS，单个 sample 连同起始码一起送解码器。

## 5. 画面、颜色和时钟

### 5.1 只变换一次

`Orientation.java` 的合法值为 `0/90/180/270/flip0/flip90/flip180/flip270`。`VideoFilter.addOrientation` 先水平镜像再顺时针旋转。Mac 直接使用该值，不再对解码画面旋转。Windows 固定发 `0` 或 `flip0`，在本地做余下顺时针旋转。这样 Windows 编码始终横向，避免 2160×3840 超出微软 H.264 解码器公布的 4096×2304 上限。收到竖向输入仍按实际宽高处理，超限在解码前拒绝。不得由宽高再次推测镜像或方向。

从有效区域和像素宽高比得到旋转后的显示尺寸 `w,h`。画布 `W,H=1920,1080`，Fit 用 `min(W/w,H/h)` 居中补黑，Fill 用 `max(W/w,H/h)` 居中裁剪后缩放。默认 Fit，无新增控件，Fill 保留为布局算法测试项。NV12 的裁剪原点、尺寸和目标边界向偶数对齐，余数分给另一边，允许至多 2 px 舍入差。4:3 Fit 得 1440×1080，左右各 240。9:16 Fit 约 608×1080，左右各 656。Windows 90°/270° 先把目标有效矩形反向映射为 1080×608 等尺寸，在小图上分块旋转 Y 平面和 UV 二字节对，最后填入画布。180° 同样保持 UV 对内顺序。用不对称角标验证镜像与旋转顺序。

### 5.2 色彩契约

以解码输出的实际像素格式、range、矩阵、原色、transfer、可见区域和 chroma siting 为准，使用系统解码器从码流解析的颜色属性。未标记的 HD SDR 按 BT.709 limited 处理。scrcpy 请求 limited 不能代替码流检查。明确标为 601 时按其矩阵转换到 709，矛盾且无法可靠解释则报 `VIDEO_COLOR_UNSUPPORTED`。PQ、HLG、10-bit、BT.2020 首版拒绝，不做静默截断。

- macOS 区分 `420v` 与 `420f`，保留解码器附件，显式配置目标 709 原色、传递函数和方形像素。VT 按输入矩阵转全范围 BGRA，黑边 `0,0,0,255`，不可再作一次范围扩展。
- Windows 在两端 media type 写 `MF_MT_YUV_MATRIX`、`MF_MT_VIDEO_PRIMARIES`、`MF_MT_TRANSFER_FUNCTION`、`MF_MT_VIDEO_NOMINAL_RANGE`。目标 709 limited，Y 16–235，UV 16–240，中性 128。Full→limited 只做一次，灰阶参考 `Y'=16+round(219×Y/255)`、`C'=128+round(224×(C-128)/255)` 并夹紧。保守软件路径只接受可证明的 709 NV12，颜色变换无法保证时拒绝。共享内存无色彩标签，消费端需独立验色。

### 5.3 稳态与真实故障

Mac 有新图立即唤醒单写者，独立 watchdog 负责延迟、切黑和超时。Windows 使用绝对单调 deadline，落后跳过过期 tick，禁止补发突发帧。以最新一次**新解码成功且 PTS 前进**的时刻计算帧龄，另记最近完整媒体包、最后一次真实写入和 CMIO 回调时间。首帧前禁止输出占位图。正常 15/24/30/60 fps 输入在 Mac 逐帧直出，在 Windows 按目标时钟重复或择最新帧，重复计数与真实帧率分开。

| 条件 | 动作 |
|---|---|
| 新帧年龄 < 250 ms | Mac 只推新帧。Windows 每 tick 使用最新帧。Windows 每次都递增序号，即使像素相同。 |
| 250 ms 至不足 750 ms | 显示「视频延迟」，仅 Windows 允许有限重复，时钟独立于解码阻塞。 |
| ≥ 750 ms | 清掉相机旧图，进入 `Recovering`。到 2 s 前仅可发本地纯黑帧（Mac 15 Hz，Windows 30 Hz），单独计数，不计健康，恢复须收到新解码图像。 |
| ≥ 2 s 无进展、明确 EOF、child 退出或设备丢失 | 超时或明确错误立即关输出并回收，EOF 不等待 2 s。始终保留首个错误原因。 |

Windows 上游第 10 次连续读到相同 `read_idx` 时读失败，30 Hz 约 333 ms，按实际读取次数判断。滤镜会关映射并尝试重开，映射仍 READY 时可能重读旧帧，不能指望它自动永久切到占位图。正常由独立 30 Hz writer 保活，真正故障发布 STOPPING。若手机编码器持续发带新 PTS 的静态画面，传输层无法判定镜头冻结，不能用内容相同判掉线。音频仍用原有水位控制，无共享设备时基，首版不承诺逐帧唇音同步。

## 6. macOS · VideoToolbox 到 CMIO

### 6.1 解码与缩放

1. `VTDecompressionSessionCreate` 传 `kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder`，使用 IOSurface-backed NV12。读取 `kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder` 区分硬解、软件和未知。硬解验收必须设 `RequireHardwareAcceleratedVideoDecoder` 并证实 true。产品默认优先硬解，失败只允许一次明确标记的软件初始化，持续追不上则报性能不足并建议降档。设置支持的低延迟/实时属性，记录返回值。
2. `CMSampleBufferCreateReady` 封装压缩数据和时间。专属线程用 `VTDecompressionSessionDecodeFrameWithOutputHandler` 同步提交，flags 为 0，一次仅一帧在途，避免异步回调持有 Rust 借用。回调 retain 图像，调用返回后在本线程 `@autoreleasepool` 内转换，释放本地引用。解码错误直接返回，空图像不更新帧龄。
3. 创建一个可复用 `VTPixelTransferSession`，Fit 设置 `kVTScalingMode_Letterbox`，Fill 对应 `kVTScalingMode_Trim`，指定目标完整 clean aperture、1:1 像素比。`VTPixelTransferSessionTransferImage` 写入 `CVPixelBufferPool` 的 1920×1080 `kCVPixelFormatType_32BGRA`，`kCVPixelBufferIOSurfacePropertiesKey={}`。每次分配用带 threshold 的 API，上限先设 5。池耗尽丢当前输出并计数，禁止无界分配。只在转换成功、尺寸和 IOSurface 校验通过后交换最新帧。
4. 输出前确保每个可见像素、黑边、alpha 和可共享行 padding 已初始化。新取出的自有表面按实际 bytesPerRow × height 加锁清零，设置不透明黑底，解锁后再交 VT，转换后验证边界。复用前移除陈旧附件，按本帧重设。不得擦写仍被 CMIO、解码器或消费者引用的表面。停止释放引用并 flush 空闲池。系统管理的 IOSurface 不能承诺物理内存安全擦除。

### 6.2 驱动识别与写者冲突

体检只读 `systemextensionsctl list` 中 `com.obsproject.obs-studio.mac-camera-extension` 的激活状态，结合 CMIO 设备枚举确认 UID `7626645E-4425-469E-9D8B-97E0FA59AC75`、`kCMIOStreamPropertyDirection == 0`、BGRA 1080p 与帧时长。按属性选择流，不依赖数组下标。官方 Sink UUID `A3F16177-7044-4DD8-B900-72E2419F7A9A` 可辅助诊断。扩展声明 60 fps、队列容量和启动需求均为 1，定时消费为 3 × 60 Hz。Source 有读者时才转发。仅「已激活」而无 Sink 报不可用，提示用户安装官方 OBS、首次启用虚拟摄像头、在系统设置允许相机扩展，按系统提示重启，然后停止 OBS 输出并退出。体检不注册回调、不启流。

**无法保证跨进程独占。** `authorizedToStartStream` 始终允许，且扩展持有单个 client。`DeviceIsRunningSomewhere` 也会被 Source 读者置位。启动前取得 PhoneCam 进程内独占租约，检查可用的 HogMode、设备存活、系统中 OBS 主程序（按 bundle ID `com.obsproject.obs-studio` 及主进程识别）。保守策略是只要 macOS 上 OBS 主程序运行就拒绝开视频，提示「请停止 OBS 虚拟摄像头并退出 OBS 后重试」。不结束外部进程，不写 HogMode，不通过试推抢占。实测 FaceTime 待机时设备级 DeviceIsRunningSomewhere 为 1，流级不支持该属性，HogMode 为 -1。不得因该标志拒绝启动。仅拦截本进程重复申请、DeviceIsAlive 失效、HogMode 被其他 PID 占用或 OBS 主程序正在运行，占用报 `VCAM_BUSY`。启动前再次复核，运行中监听 OBS 启动、设备失效和队列停滞，发生冲突仅停止自己的流。即便如此，未协作的其他写者和竞态仍无法完全排除。

### 6.3 队列与所有权

- 首个有效画面准备好后，`CMIOStreamCopyBufferQueue` 注册移除回调，确认容量，`CMIODeviceStartStream` 成功才标记已启动。单线程检查空位，`CMVideoFormatDescriptionCreateForImageBuffer` 与 `CMSampleBufferCreateForImageBuffer` 包装最新转换帧。每次发布新建 sample，PTS 取 `CMClockGetTime(CMClockGetHostTimeClock())`，duration 按输入帧率，DTS invalid。`CMSimpleQueueEnqueue` 满则释放未提交 sample 并丢此次 tick，不与消费者并行 dequeue。首个成功入队且收到本代 queue altered 才报告视频 Running。持续 500 ms 有待消费帧却无进展报 `VCAM_SINK_STALLED`。
- `CMSimpleQueue` 本身只存指针，不 retain 元素。按 OBS `plugin-main.mm` 的路径，将成功入队的 sample 的一份 +1 交给 CMIO 消费端，失败仍由生产者释放。创建 sample 后释放本地临时 pixel 引用，最新帧另持有一份。移除回调只递增计数和唤醒，**不解引用或再 release token**。该策略依赖具体 CMIO 消费行为，通用队列头文件不保证最终释放。以真实 Sink 的 sample 失效/释放探针、pixel pool 循环复用、Leaks/Allocations 和启停压力为发布前提。发现线性增长或悬挂必须先核清所有权，禁止靠猜测补 release。
- 停止时冻结生产并等待在途 publish 退出，尽量等队列排空（≤ 100 ms），仅对本路启动成功的流调用 `CMIODeviceStopStream`。再次 `CMIOStreamCopyBufferQueue(stream, NULL, NULL, &q2)` 注销回调，释放 q2 和原队列各自的 Copy 引用。回调使用进程寿命的原子计数器，高 32 位是会话 cookie，低 32 位是移除次数。切代后旧 cookie 的回调不再记账，回调从不访问会话内存。停止不主动 dequeue 或重复回收已移除 token。失败时隔离句柄并阻止再次启流，记录错误。
- 切代先禁止再提交，`VTDecompressionSessionWaitForAsynchronousFrames` 后 invalidate 并释放 session、format、传输器、最新帧、pool。正常测试 EOS 可先 FinishDelayedFrames。取消时不再推余帧。回调上下文寿命必须覆盖 drain，禁止超时后释放仍在回调中的对象。

## 7. Windows · Media Foundation 到 DirectShow

### 7.1 解码与缩放

1. 专用线程 `CoInitializeEx(COINIT_MULTITHREADED)`，`MFStartup` 成功后创建同步 `IMFTransform`。`CLSID_CMSH264DecoderMFT` 为 `{62CE7E72-4C71-4D20-B15D-452831A87D9D}`，绑定缺少该符号时按 SDK `wmcodecdsp.h` 用 `GUID::from_u128` 定义并测试。`CLSID_VideoProcessorMFT` 为 `{88753B26-5B24-49BD-B2E7-0C445C78C982}`。Windows N 或裁剪系统可能缺 MF，体检提示安装 Media Feature Pack 或修复系统媒体组件。标准 H.264 支持不等于 4K 硬解保证。
2. 创建支持 VIDEO_SUPPORT 的硬件 D3D11 device，启用多线程保护，`MFCreateDXGIDeviceManager` 和 `ResetDevice`。仅对 `MF_SA_D3D11_AWARE` 的 MFT 在协商前发送 `MFT_MESSAGE_SET_D3D_MANAGER`，优先两级共享 manager。`MF_LOW_LATENCY` 尽力启用。识别 `IMFDXGIBuffer`、设备类型和输出存储，UI 显示「MF / D3D11 表面」或「MF / 系统内存」。单凭创建 D3D 设备不能断言硬解，验收用 GPU Video Decode 引擎或 ETW 核实。4K 可能回退软件。
3. 设置输入 `MFMediaType_Video + MFVideoFormat_H264`，附帧尺寸、帧率、像素比与逐行信息。按 AU 写 `IMFSample` 的有效长度、100 ns 时间、duration、CleanPoint 和首次/重建后的 Discontinuity。枚举输出类型选 NV12，使用真实 stride、coded height、display aperture。支持首个 SPS 后才确定输出。两级都按 `GetOutputStreamInfo` 处理 `PROVIDES_SAMPLES / CAN_PROVIDE_SAMPLES`、cbSize、cbAlignment 和事件释放。
4. 发送 BEGIN_STREAMING、START_OF_STREAM。`ProcessInput` 若返回 `MF_E_NOTACCEPTING`，先拉输出再重送同一输入。`ProcessOutput` 循环至 `MF_E_TRANSFORM_NEED_MORE_INPUT`，处理多输出。`MF_E_TRANSFORM_STREAM_CHANGE` 重选 NV12 并重建处理器，检查尺寸和 epoch。无进展循环受超时与取消约束。优先同步内置 MFT，不把异步 MFT 套入此循环。
5. VP 输入 NV12，通过输出媒体类型指定偶数对齐的 Fit 有效图像大小，按第 5.1 节反向映射，再由 Rust 写入黑底和旋转。优先用 `IMF2DBuffer::ContiguousCopyTo` 将纹理或二维缓冲规范化到连续内存，避免把 GPU RowPitch 当成紧凑宽度。否则读 `ConvertToContiguousBuffer`，按 `MF_MT_DEFAULT_STRIDE` 和编码高度定位 UV，校验两平面容量。超出步幅范围或负 stride 拒绝处理。
6. DXGI 协商失败或设备丢失时，在本代限一次无 manager 重建，回到 IDR。VP 不支持时用双线性或 2×2 area 降采样分别处理 Y 与交错 UV，按第 5 节处理 range、裁剪及旋转，性能不足报错。实时流遇 EOF 按断线处理，不发布迟到帧。退出发 FLUSH，停止向下游发布。END_STREAMING、解绑 manager，释放所有 sample、事件、纹理、MFT，最后配对 `MFShutdown` 和 `CoUninitialize`。

### 7.2 驱动安装与协商

官方 33.0.3 `CMakePresets.json` 设置 `VIRTUALCAM_GUID`，经 `virtualcam-guid.h.in` 生成 `CLSID_OBS_VirtualVideo = {A3FCE0F5-3493-419F-958A-ABA1250EC20B}`，自编译可能不同。只读查询 `HKCR\CLSID\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}\InprocServer32` 默认路径，在 64 位视图检查 `obs-virtualcam-module64.dll` 是否存在。32 位消费者另查 WOW64 视图和 32 位 DLL。用 `CLSID_VideoInputDeviceCategory` 的 moniker 枚举交叉验证，不加载未知 DLL。缺失时提示安装或修复官方 OBS 的 Virtual Camera，或让用户以管理员身份执行官方完整包中 win-dshow 数据目录内随附的 `virtualcam-install.bat`（保持配套 DLL 在原位），重启会议应用。PhoneCam 不自动提权、注册或修改注册表。

`VCamFilter` 构造时先开映射，仅 READY 时读取宽、高和 interval。**只有打开映射失败**才尝试读 `%APPDATA%\obs-virtualcam.txt`，格式为 `1920x1080x333333`，第三项为 100 ns 间隔。OBS 自身启动输出时会写该文件，PhoneCam 不读写它。滤镜可为该尺寸添加 NV12、I420、YUY2 三种格式并首选 NV12。运行中进入 READY 后刷新来源信息，一般按接收方已协商的输出尺寸和像素格式再缩放。在 OBS 进程内另有 `SetVideoFormat` 分支。建议先启动 PhoneCam 再选摄像头。已经打开的应用可能需重新选择，不能保证协商为 1080p。停止后留存映射的读者可能阻止立即重启。

### 7.3 共享内存 ABI 与发布顺序

同一登录会话内的名称为 `L"OBSVirtualCamVideo"`，无 Global 前缀。体检仅短暂 `OpenFileMappingW(FILE_MAP_READ)` 并关闭。启动时在首帧已就绪后检查，存在则报占用，仅 FILE_NOT_FOUND 允许继续。用默认安全描述符、`INVALID_HANDLE_VALUE`、PAGE_READWRITE 创建，**成功返回也须立即查 GetLastError**，遇 ERROR_ALREADY_EXISTS 关闭并退出，禁止映射写入已有对象。权限失败单列，不放宽 ACL。仅此 writer 持有可写视图，不对外泄露 handle。共享名称为驱动既有接口，同会话有权读映射的程序可读取画面，不能承诺仅某个会议程序可见。

小端，按固定偏移序列化，或 `#[repr(C)]` 加显式 padding 和布局断言，禁止 packed 非对齐访问。所有索引是 32 位无符号数。

| 字节偏移 | 字段 | 初值或约定 |
|---|---|---|
| 0 / 4 / 8 | write_idx / read_idx / state | 0 / 0 / STARTING=1，INVALID=0，READY=2，STOPPING=3 |
| 12 / 16 / 20 | offsets[0..3] | 每槽头相对视图首地址的偏移 |
| 24 / 28 / 32 | type / cx / cy | VIDEO=0 / 1920 / 1080 |
| 36–39 | padding | 4 字节全零 |
| 40–47 | interval，u64 | `floor(10_000_000 × fps_den / fps_num)` |
| 48–79 | reserved[8] | 8 个 u32，全零 |
| 80–95 | 对齐空隙 | 首槽起点为 96 |

```text
align32(n) = (n + 31) & ~31
bytes      = W × H × 3 / 2                          = 3,110,400
stride     = align32(FRAME_HEADER_SIZE + bytes)      = 3,110,432
offset[i]  = align32(sizeof(queue_header)) + i×stride
           = [96, 3,110,528, 6,220,960]
mapping    = 96 + 3×stride                           = 9,331,392
```

单写者先初始化其余头字段和保留区，再发布 STARTING。对每次写入做 `inc = write_idx.wrapping_add(1)`，设置 write_idx，`i = inc % 3`，首槽次序 1、2、0。槽头前 8 字节为单调主机时间戳 **ns**，其余 24 字节清零。`offset[i]+32` 后写 W×H 字节紧凑 Y，再写 W×H/2 字节 UV，每行均为 W 字节，按源行拷贝。写完以对齐的 32 位 Interlocked 操作或具有发布语义的原子写依次公布 `read_idx=inc`、`state=READY`，不能先公布再 memcpy。滤镜没有读者确认，三槽只能降低慢读者撕裂概率。禁止同时在 Rust 中创建覆盖写入区的长寿命引用。

上游 `virtualcam.c` 传入 OBS `frame->timestamp`（ns），滤镜 `ShowOBSFrame` 只读到临时变量，实际 `UnlockSampleData(ts, ts + obs_interval)` 用滤镜自己的 100 ns 时钟。切勿混用 slot ns、interval 100 ns 和 scrcpy µs。停止先关 writer 并等待最后一次写结束，原子置 STOPPING，再 UnmapViewOfFile、CloseHandle。不得覆盖仍被读者持有的映射，短暂等待旧对象消失（≤ 500 ms）后仍存在就提示关闭旧预览。崩溃残留同样处理，绝不强制接管。

## 8. 会话、错误与界面迁移

### 8.1 状态机与取消

v1 的 `state.rs` 在同一个 worker 中先同步开音频再开视频，`Snapshot::started` 用 OBS 源尺寸决定人工确认。v2 保留单一状态所有者和 `Job::Change`，将慢启动移至两个独立任务，不让一个启动阻塞另一个的失败通知或停止命令。CPAL Stream 如不可 Send，留在创建它的音频线程，manager 只持有控制和 join 句柄。

| 事件 | 对外状态与操作 |
|---|---|
| Change / Stop / Quit | 短锁内先置旧 `ctl.hold=true`、撤销旧发布许可、递增 generation，新建 session_id、递增 revision。锁外唤醒和回收旧任务，先关旧输出，再允许下一代占设备。仅启动队列中仍有效的最后请求。 |
| Starting | 仅启动目标路。Both 并发开两个租约，各有独立 channel、socket 和工作线程。音频 CPAL play 且首批 PCM 有效后 Ready，视频准备好转换帧后 Ready。音频 hold 期间持续消费并丢弃旧 PCM。 |
| Ready → Running | Both 两路 Ready 后才准许首个视频发布。Mac 等首次移除回调，Windows 等首帧 READY，检查两路健康与当前代，再原子提交 Running 并解除 hold，保留用户 mute。单路只等自身。首个视频样本可早于状态通知，不能保证驱动消费者与音频同时起播。 |
| Running / Recovering | 保持主 phase，显示独立视频子状态。短暂抖动不阻塞 DSP、静音、托盘或配置保存。错误和超时直接通知 manager，不靠 UI 可见性驱动健康检查。 |
| Fatal | 首个致命错误锁存，立即 hold、撤销输出、取消两路，`Stopping → Error`，保留故障路、错误码和可操作建议。Both 沿用 v1 全停，不静默切到只开麦。用户 Stop 回 Idle，主动取消不弹错。 |

任一回报携带 `(generation, session_id)`，解码回调再带 epoch。manager 只接受匹配当前身份、合法子状态的事件，旧成功句柄就地回收，不能解除新 hold。首个 publish 和后续 publish 均须原子取得本代许可，取消禁止新许可，在途调用结束前不复用输出。状态锁不跨 I/O、IPC、join 或阻塞等候。清理结果另行跟踪，旧事件不能阻止释放资源。视频准备好首帧后继续更新最新图像。Both 等待音频 Ready，VideoOnly 直接放行。等待期间也执行帧龄检查，过期首帧不得用于就绪。获准后 500 ms 内确认输出。每路启动总预算 35 s，两路并行共用总截止时间，超时取消。停止目标 100 ms 内禁止新输出，远端清理单独限时并落盘。原生调用若卡住不得强杀线程或释放活跃内存，隔离旧实例、显示清理超时并禁止重复占用。退出时先停媒体，再结束自己启动的遥控窗口，保留 v1 的显式重置维护互斥。

### 8.2 错误和体检

`error_code` 使用类型化枚举映射，附 `stage`、可选原生 OSStatus/HRESULT/Win32 code，`error_message` 只显示脱敏信息。移除 `starts_with("OBS_")` 的推断。正常运行和故障都不得记录帧内容、原始命令行或设备标识。

| 错误码 | 提示或操作 |
|---|---|
| `ADB_MISSING / SERVER_MISSING / SERVER_HASH_MISMATCH` | 安装 Platform Tools 或指定官方 5.1 服务端。 |
| `REMOTE_START_FAILED / VIDEO_HANDSHAKE / VIDEO_CODEC_MISMATCH / VIDEO_PROTOCOL` | 区分相机启动、dummy、codec ID、截断和越界，先检查设备权限、镜头组合与版本。 |
| `VIDEO_NO_IDR / VIDEO_FORMAT_UNSUPPORTED / VIDEO_COLOR_UNSUPPORTED` | 显示实际尺寸、编码或参数问题，提示降至 1080p30 H.264 SDR。 |
| `VIDEO_DECODER_UNAVAILABLE / VIDEO_DECODE_FAILED / VIDEO_PROCESS_FAILED` | 区分缺媒体组件、设备丢失与缩放失败，显示发生的后端。 |
| `VCAM_MISSING / VCAM_INCOMPATIBLE / VCAM_BUSY / VCAM_ACCESS_DENIED` | 区分安装、格式、已占用、访问被拒。只提供手动修复指引。 |
| `VIDEO_DISCONNECTED / VIDEO_TIMEOUT / VCAM_SINK_STALLED / CLEANUP_TIMEOUT` | 区分上游断流、无新图像、输出不消费和清理卡住。停止后允许在资源释放完成时重开。 |

`env_check::report()` 去掉 portable 参数，按模式列必要项。公共检查仅 ADB、server 文件和摘要。音频检查 BlackHole / CABLE 与用户所选设备。视频检查上述驱动、格式和解码组件。macOS 用 VT 能力查询，Windows 尝试初始化 MF 和创建内置 MFT 后释放，不实际采集。坏屏遥控单列可选客户端，仅文件发现，用户点击时才运行版本检查。缺视频组件不能阻止 MicOnly，反之亦然。体检无录屏权限项、无 OBS 主程序路径依赖、无 WebSocket。

### 8.3 收敛 v1 与 IPC

- 删除 `obs_files.rs`、`obs_ws.rs`、`obs_sink.rs` 及模块注册和专用测试，重写 `video_engine.rs`。删除 CGWindowID、ScreenCaptureKit 场景源、EnumWindows / WGC、窗口标题定位、OBS 拉起退出和窗口健康轮询。macOS 冲突检测单独放入平台模块。不保留 v1 隐式 fallback，避免重新引入可见窗口、录屏 TCC 和用户配置写入。回滚使用上一版本安装包。
- 删除 `tools::obs/read_json`、无其他直接用途的 `tungstenite`、`base64`、`core-graphics`、`core-foundation` 和旧窗口枚举依赖，保留 `sha2`、`wait-timeout` 等在用依赖。按目标平台重新生成锁文件、检查 feature。旧 OBS 场景、profile、`managed_obs.json` 和 `obs_restore.json` 一概保留，不运行 v1 自动还原。发现待还原记录仅提示备份后按 v1 流程人工核查。
- `Config` 新增版本标记，先以旧结构读取，迁移前保留原文件备份，首次保存原子写 v2。去掉 `obs_tray`、`portable` 和可编辑 `output_size`。旧 720p 输出提示改为固定 1080p，手机采集选项保留。Mac 保留既有 codec。Windows v1 h265 转 h264 并提示，旧默认 4K/20 Mbps 组合建议 30 Mbps，已保存码率不擅改。新默认按第 1 节，Windows 隐藏 HEVC 选项。音频设置、Wi-Fi 记录、镜头和方向保留。按模式验证实际使用的参数，旧视频设置不能拖死纯开麦。
- 同步 `main.rs`、`state.rs`、`src/types.ts`、`src/main.tsx`、`src/style.css` 和 README。删除 `confirm_manual`、`ManualActionRequired`、`obs_source_size`、托盘启动 OBS、便携目录、人工确认、保持窗口可见及旧错误文案。保留 PhoneCam 自己的托盘、静音与遥控。新展示示例为「H.265 · 实收 3840×2160 29.9 fps → OBS Virtual Camera 1920×1080 · VT 硬解」。快照增加 `video_stats?`，含 coded/visible/output size、codec、decoder、实际接收/解码/新图发布 fps、重复/黑帧/丢帧数、最近帧龄、写入节奏。1 s 滚动差分，隐藏时减事件、不停媒体，恢复显示重新取 snapshot。`revision` 全局递增，停机清空统计。驱动已写入不显示为「会议已收到」。

## 9. 无手机验证与发布门槛

本节为分层验收计划。2.0.0 已在本机执行默认测试、双编码内存与真实 Sink 两项精确合成测试、20 次快速启停及模拟 IPC。两种编码各 180 帧，强制硬解为真，CMIO 每路入队、移除、释放均为 180 次，队列满和停止错误均为 0。正常释放不会触发 `CMSampleBufferSetInvalidateCallback`，本机 invalidated 为 0，另以不传播的附件对象 `dealloc` 统计释放。此结果限于测试路径。Windows 目标仅完成视频模块交叉类型检查，真机与会议应用端到端、长时和额外故障注入均待单独验证。测试入口必须直接构造 `Demuxer / Decoder / Sink`，禁止调用 `SessionManager::init`（它会启动设备轮询）、`device::list`、真实 `adb` 或启动 Tauri 应用。测试使用临时目录和内存输入，命令启动器默认拒绝外部进程，生成器只允许指定 ffmpeg。不得执行笼统的 `--ignored` 真机测试。

### 9.1 可重复的 4K 夹具

本机 `/opt/homebrew/bin/ffmpeg` 已列出 libx264、libx265。以下命令分别生成 180 帧、30 fps、8-bit、带 AUD 和重复参数集、关闭 B 帧的裸流。测试 runner 用参数数组启动，stdout 二进制管道接封包器，stderr 单独排空并检查退出码。先生成再回放，避免编码速度影响实时测量，不将二进制直接打印到终端。以下为 runner 的子进程参数示意，手动试验时须将 stdout 接入封包器或临时文件。

```sh
/opt/homebrew/bin/ffmpeg -nostdin -v error -f lavfi -i testsrc2=size=3840x2160:rate=30 -frames:v 180 -an -pix_fmt yuv420p -color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709 -c:v libx264 -preset ultrafast -tune zerolatency -b:v 30M -x264-params aud=1:repeat-headers=1:keyint=30:min-keyint=30:scenecut=0:bframes=0 -f h264 pipe:1
/opt/homebrew/bin/ffmpeg -nostdin -v error -f lavfi -i testsrc2=size=3840x2160:rate=30 -frames:v 180 -an -pix_fmt yuv420p -color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709 -c:v libx265 -preset ultrafast -tune zerolatency -b:v 20M -x265-params aud=1:repeat-headers=1:keyint=30:min-keyint=30:scenecut=0:bframes=0:open-gop=0 -f hevc pipe:1
```

封包器作为**独立测试代码**，不用生产 demux 的常量和 NAL 拆分函数自证正确。按 AUD（AVC 9 / HEVC 35）切 AU，保留同帧所有 slice 和关联 SEI，收集首个 AUD 前的参数，末尾 flush。验证恰有 180 个含 VCL 的 AU。可用 ffprobe packet 数交叉核对。第一组分离配置，第二组保留内联与重复配置，另拼接 1080p session 以触发重建。

```text
write 00 + ASCII("h264" 或 "h265")
write be32(0x80000000) + be32(3840) + be32(2160)
for AU n in decode order:
    if config: emit(be64(0x4000000000000000), be32(config.len), config_annex_b)
    pts = floor(n * 1000000 / 30)
    emit(be64(pts | (is_idr ? 0x2000000000000000 : 0)), be32(media.len), media_annex_b)
```

将字节经 `Cursor`、随机分片 `Read` 和仅绑定 loopback 的测试 socket 三种方式回放，实时版按绝对 PTS 放行。快速单测另用短小固定金样，模拟 1 字节读取、半包超时、恶意长度、老协议、错误 dummy、无 session、流中 session、无参数集、变更 SPS、多 slice、IDR 丢失、PTS 回退、取消时晚到回调。伪时钟验证 250/750/2000 ms、重复帧和黑帧不续命。用 mock ADB 逐步注入 push/forward/PID/握手失败，断言精确所有权、两路不同 scid、陈旧代不复活、旧音频 hold 不解除。

### 9.2 Mac mini 分层验收

1. 默认测试用内存 sink 和合成驱动，零设备访问。第二层在本机用两组 4K 真实流 → 生产 demux → VT 强制硬解 → VTPixelTransfer → 内存检查。非实时模式关闭择最新丢帧和节流，完全 drain，分别验证 180 帧、1080p BGRA、IOSurface、递增时间、移动区域变化和最后一帧。单独输入 BT.709 全/限幅色阶、黑白块和非对称方向标识，与参考像素比较，平坦区允许压缩误差（均值偏差初限 5/255），检查 4:3 和竖屏黑边。
2. 真实驱动测试是单独显式选择的集成项，标记 `#[ignore]` 且要求 `PHONECAM_TEST_CMIO=1`，仅运行精确名称，例如 `cargo test --locked --manifest-path src-tauri/Cargo.toml core::video::macos::tests::synthetic_cmio_4k -- --exact --ignored --test-threads=1`，核实确实运行 1 个测试。预检驱动存在、OBS 未运行、无其他 PhoneCam 会话。不以消费者已打开为由中止，不把跳过算通过。只在隔离时段使用无隐私测试图。真实 Sink 会暂时向系统消费者公开测试图，无法承诺绝对零可见副作用。禁止更改 TCC、安装驱动、启动 OBS、读物理摄像头或调整默认设备。
3. 同一生产解码路径接真实 CMIO，两个 codec 串行各跑 6 s。断言硬解为 true，真实新图稳态 ≥ 29 fps、无长停顿、入队和移除回调配平（停止前排空）、无连续满队列、stopErr=0。30 Hz 输入只发布 180 次，单独报告 180 源帧、实际新图数和重复次数。记录首帧、队列年龄 p95、丢帧、在途上限。本地门槛为连续 20 次启停，长测再做 100 次启停与 30 分钟循环，检查回调余额、池复用、句柄和 RSS 无线性增长。失败也必须执行清理并复查流可再次启动。
4. 回调成功只能证明队列消费。独立的消费端验收在已有授权的隔离环境中，仅打开指定 UID 的 Source，核对移动图、颜色、时间戳、遮挡/隐藏和停止恢复。无授权则标记未测，不能自动请求权限。并发冲突默认注入模拟，禁止为测试强行接管实际用户输出。

### 9.3 Windows 与 CI

- 跨平台单测断言 `size_of=80`、align=8、interval 偏移 40、每个字段及 padding 和三槽绝对位置，用独立小端读取器校验序号 1→2→0、u32 回绕、STOPPING 和第 10 次重复失效。用带毒 padding 的 Y、UV 不同步幅及 coded height > visible height 测试，检查每行内容、槽外哨兵、范围和 UV 旋转。模拟新帧 15 fps、输出 30 Hz、抖动、硬 EOF 和卡住，覆盖读者持有旧映射的冲突。
- Windows 测试只用随机 `Local\PhoneCamTest-<uuid>` 映射，两进程写读，覆盖已存在、权限失败和创建竞态。禁止占用正式名称、写 txt 或注册 DLL。MF 集成用小型内置 Annex-B H.264 夹具（生成来源为上述命令的低分辨率变体），强制系统内存解码、NV12 缩放、验色、重协商、flush/drain 和重复销毁，不依赖手机、GPU、驱动或 ffmpeg 安装。
- 沿用 `.github/workflows/release.yml` 的 `macos-latest / windows-latest` 和 `scripts/build-windows.ps1`。每个平台执行 `cargo test --locked --manifest-path src-tauri/Cargo.toml`、前端类型检查和 Tauri 打包，Windows 验证 NSIS。要求 Windows 编译、布局、映射、状态机和纯软件用例全绿。MF 可用时必须实际跑解码。若托管镜像缺媒体组件，单列能力检查与未测原因，并在具备 MF 的专用 Windows 环境补跑作为合并门槛，不用空测试或忽略失败冒充全绿。
- 实机另测 Win10/11、4K30、D3D11 与软件回退、显卡重置、横竖、真实 DirectShow 的先开/后开、NV12/I420/YUY2、旧 txt、32/64 位消费者及快速重开。无对应硬件不得把交叉编译或 CI 成功写成硬解和会议端通过。

## 10. 实施顺序与评审项

1. 先锁定协议金样、解析器、纯布局和取消单测，同时提取共享租约，确保原 PCM 和 DSP 回归。用假进程捕获 argv，断言 VideoOnly / Both / 镜头枚举从未调用桌面 scrcpy 或 OBS。
2. 两平台同步实现解码、转换、内存输出和驱动适配。先通过合成流、占用和生命周期测试，再接入同一状态机。完成 v1 删除、配置迁移与 UI 改造，检索残留入口、前端类型和锁文件。构建包不得携带 OBS 主程序、驱动 DLL 或运行期 ffmpeg 依赖。
3. 两端 CI 通过，再分别完成真实驱动与消费端验收。真机编码、双路无线稳定性、延迟、唇音漂移和厂商编码兼容独立列为日后获授权的实机项目。当前阶段不碰手机。OBS 驱动协议属于实现细节，升级 OBS 时重核版本、GUID、ABI、像素格式与回调生命周期，未知布局禁止写入。

| 已拍板 | 建议与代价 |
|---|---|
| Mac 写者互斥 | 拦截 OBS 主程序、独占 PID 与本进程双写，允许会议预览先开。 |
| 编码与方向 | Mac 默认 HEVC，Windows 固定 AVC、缩放后旋转。Windows 带宽更高，4K 硬解和软件路径需分别定性能门槛。 |
| 输出画布与节奏 | 两端固定 1080p Fit，Mac 按新帧直推，Windows 30 Hz。放弃 v1 720p 输出选项。 |
| Both 语义 | 并发准备、联合放行、致命错误全停。视频故障会终止麦克风，保留 v1 的可预期隐私边界。 |
| 驱动兼容性 | 将 CMIO 引用归属和 Windows 真实滤镜读回作为发布门槛，合成测试只覆盖可观测的层次。 |

## 附录 · 上游核验入口

以下链接固定了核对时的两个仓库提交。实现变动时按同一版本复查发送端、接收端与安装配置，避免混用不同年代的协议说明。

- scrcpy v5.1 启动与参数见 [Options](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/server/src/main/java/com/genymobile/scrcpy/Options.java#L328-L579)、[DesktopConnection](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/server/src/main/java/com/genymobile/scrcpy/device/DesktopConnection.java#L49-L94)、[Server](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/server/src/main/java/com/genymobile/scrcpy/Server.java#L239-L269)、[CodecOption](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/server/src/main/java/com/genymobile/scrcpy/model/CodecOption.java#L69-L108)。
- 码流布局见 [Streamer](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/server/src/main/java/com/genymobile/scrcpy/device/Streamer.java#L16-L125)、[VideoCodec](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/server/src/main/java/com/genymobile/scrcpy/video/VideoCodec.java#L8-L15)、[SurfaceEncoder](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/server/src/main/java/com/genymobile/scrcpy/video/SurfaceEncoder.java#L106-L153)、[编码默认值](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/server/src/main/java/com/genymobile/scrcpy/video/SurfaceEncoder.java#L319-L350)、[demuxer.c](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/app/src/demuxer.c#L12-L189)、[packet_merger.c](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/app/src/packet_merger.c#L20-L50)。
- 相机尺寸、滤镜和方向见 [CameraCapture](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/server/src/main/java/com/genymobile/scrcpy/video/CameraCapture.java#L140-L170)、[VideoFilter](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/server/src/main/java/com/genymobile/scrcpy/video/VideoFilter.java#L75-L89)、[Orientation](https://github.com/Genymobile/scrcpy/blob/3d624f8bab1295f3e8afc104296024128f62189a/server/src/main/java/com/genymobile/scrcpy/model/Orientation.java#L5-L14)。
- OBS 33.0.3 的标识见 [CMakePresets](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/CMakePresets.json#L104-L201)、[GUID 生成](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/plugins/win-dshow/virtualcam-module/virtualcam-guid.h.in)、[COM 注册](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/plugins/win-dshow/virtualcam-module/virtualcam-module.cpp#L154-L221)、[注册脚本](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/plugins/win-dshow/virtualcam-module/virtualcam-install.bat.in)。
- Windows 读写双方见 [队列实现](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/shared/obs-shared-memory-queue/shared-memory-queue.c#L5-L218)、[枚举值](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/shared/obs-shared-memory-queue/shared-memory-queue.h#L15-L20)、[virtualcam.c](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/plugins/win-dshow/virtualcam.c#L35-L109)、[滤镜构造](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/plugins/win-dshow/virtualcam-module/virtualcam-filter.cpp#L45-L99)、[协商和时间戳](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/plugins/win-dshow/virtualcam-module/virtualcam-filter.cpp#L169-L317)、[OBS 视频时钟](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/libobs/obs-video.c#L813-L844)。
- macOS 见 [OBSCameraStreamSink](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/plugins/mac-virtualcam/src/camera-extension/OBSCameraStreamSink.swift#L59-L110)、[OBSCameraDeviceSource](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/plugins/mac-virtualcam/src/camera-extension/OBSCameraDeviceSource.swift#L242-L305)、[OBS 入队代码](https://github.com/obsproject/obs-studio/blob/f2aa9ce69caa7239ef26660b5889de4f53d9880e/plugins/mac-virtualcam/src/obs-plugin/plugin-main.mm#L530-L548)。另核对本机 macOS SDK 的 `CMIOHardwareStream.h`、`CMIOHardwareDevice.h`、`CMSimpleQueue.h`、`VTPixelTransferProperties.h`，尤其是 callback 注销、Copy 引用释放及通用队列不管理元素寿命的规定。
- Microsoft Learn 的 [H.264 Video Decoder](https://learn.microsoft.com/en-us/windows/win32/medfound/h-264-video-decoder)、[Video Processor MFT](https://learn.microsoft.com/en-us/windows/win32/medfound/video-processor-mft)、[MFT 处理模型](https://learn.microsoft.com/en-us/windows/win32/medfound/basic-mft-processing-model)、[D3D11 与 MF](https://learn.microsoft.com/en-us/windows/win32/medfound/supporting-direct3d-11-video-decoding-in-media-foundation) 及 [SDK CLSID](https://github.com/microsoft/win32metadata/blob/main/generation/WinSDK/RecompiledIdlHeaders/um/wmcodecdsp.h)。
