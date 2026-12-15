# PhoneCam 2.0

把 Android 12 及以上手机接入 macOS 或 Windows 10/11 x64 的会议、直播和游戏。手机无需安装常驻应用。视频由 PhoneCam 在后台解码并直写 **OBS Virtual Camera**，可隐藏主窗口。使用时无需打开 OBS、保持投屏窗可见或授权屏幕录制。只有「坏屏遥控」会打开 scrcpy 桌面窗口。

## 初次安装

1. 安装 Android SDK Platform Tools，将 `adb` 所在目录加入 PATH。macOS 可运行 `brew install --cask android-platform-tools`。
2. 从 [scrcpy 5.1 官方发布页](https://github.com/Genymobile/scrcpy/releases/tag/v5.1) 下载 `scrcpy-server-v5.1`，放入 PhoneCam 能找到的 PATH 目录，或将 **PhoneCam 启动环境**中的 `SCRCPY_SERVER_PATH` 设为该文件的绝对路径。Finder 启动的程序通常不继承终端里的临时变量。macOS 也可放在 `/opt/homebrew/bin/scrcpy-server-v5.1` 或 `/usr/local/bin/scrcpy-server-v5.1`。Windows 可用官方 5.1 解压包，保留同目录下的 adb、服务端和 DLL。只在需要遥控时安装 5.1 桌面客户端。PhoneCam 启动媒体前核验服务端 SHA-256，版本必须匹配。
3. 根据需要安装下表中的虚拟设备，打开 PhoneCam 的「环境体检」。视频和音频可以单独使用。

```text
scrcpy-server 5.1 SHA-256
7adb82c9634e015df3b34d7eef44a2a0fde4cd2a5d302a886e438e47f15c1739
```

| 平台 | 视频驱动 | 虚拟麦克风 |
| --- | --- | --- |
| macOS | 安装官方 OBS Studio 33 至「应用程序」，首次在 OBS 启用虚拟摄像头，按系统提示在「登录项与扩展」允许 OBS 相机扩展。确认激活后停止输出并退出 OBS，保留应用和扩展。 | `brew install --cask blackhole-2ch`，PhoneCam 输出和会议输入均选 BlackHole 2ch。 |
| Windows | 安装或修复官方 OBS Studio 33 的 Virtual Camera 组件。使用完整便携包时，可由管理员运行随包的 `data\obs-plugins\win-dshow\virtualcam-install.bat` 并保留相关文件。重启会议客户端。Windows N 需启用媒体功能包。 | 安装 VB-Audio 的 VB-CABLE 并按提示重启。PhoneCam 输出选 CABLE Input，游戏或会议输入选 CABLE Output。 |

保留耳机或音箱为系统默认扬声器，虚拟声卡两端优先使用 48 kHz 双声道。选择扬声器作为 PhoneCam 输出可能产生回声。PhoneCam 不自动安装或注册驱动，不修改 OBS 场景、配置或 WebSocket。

## 连接与使用

1. 打开手机开发者选项和 USB 调试，接入电脑，在手机上允许调试。坏屏遥控需提前授权这台电脑，部分小米机型还需允许模拟输入。
2. 选择在线设备。可在可信局域网内通过「无线连接」从 USB 开启 5555 端口，或手动填入已启用无线 ADB 的手机 IPv4 地址。程序不会自动连接记忆地址。传统 ADB TCP 通道没有加密，勿在公共网络使用。使用结束后可在已授权终端执行 `adb -s 手机IP:5555 usb` 关闭该通道。
3. 选「游戏纯开麦」「超清摄像头」或「音视频全开」。打开镜头列表才会查询该设备的镜头。视频运行时在会议软件选择 **OBS Virtual Camera**。可以先打开会议软件。音视频全开并行准备两路，麦克风保持静音，直到有 PCM 且首帧已提交到虚拟摄像头，再按用户静音设置工作。任一路发生致命错误时两路都停。
4. 关闭主窗口仅隐藏到托盘，音视频仍可能工作。切换模式会回收旧会话。「停止全部」同时结束媒体和遥控，托盘「退出」彻底退出。虚拟摄像头可能被其他本机应用读取，请在离开前确认停止。

### 视频选择与排障

两端均等比适配至 **1920 × 1080**，竖屏和非 16:9 画面保留黑边。4K 指手机采集尺寸。状态面板显示实收尺寸、实收和解码帧率、新画面输出帧率及后端。会议应用可能另行协商尺寸与帧率。

- **macOS** 默认 4K30 H.265、20 Mbps，可选 H.264。手机完成镜像与旋转，VideoToolbox 优先硬解，按新帧直推 CMIO。请保持 OBS 主程序退出。
- **Windows** 默认 4K30 H.264、30 Mbps。手机镜像，主机先缩放再旋转。Media Foundation 优先使用 D3D11，支持系统内存路径。虚拟摄像头以 30 Hz 发布，低帧率时会重复最近一帧。4K 采集最多 30 fps。
- **连接或镜头失败** 请检查 USB 授权、线缆和相机占用。可尝试后置 0、1080p、30 fps、H.264、12 Mbps。「重置 ADB」会影响其他调试工具，只能在空闲时使用。
- **VCAM_BUSY** 请停止其他虚拟摄像头输出，macOS 还需退出 OBS。**VCAM_MISSING** 请按上表检查驱动和扩展。**VCAM_SINK_STALLED** 表示相机扩展未及时接收画面。
- **视频延迟** 超过 250 ms 没有新解码帧会提示，750 ms 起输出黑屏，2 秒后停止。已知连接断开会直接结束会话。请检查网络或降低采集分辨率和码率。

配置保存在系统应用配置目录下的 `top.lihao66.phonecam` 中，含设备标识和无线记录。升级前的原始配置备份为 `config.v1.backup.json`，已有不同备份时另存带 UUID 的文件。保留音频、镜头、方向和码率偏好，Windows 将旧 HEVC 配置改为 H.264，4K 帧率上限调为 30。旧 OBS 场景文件不作改动。设备离线时待清理记录保留至设备重新上线且会话空闲。强制结束进程无法保证资源即时释放。

## 开发、测试与打包

使用 Node.js 24、pnpm 10、Rust stable。macOS 需 Xcode Command Line Tools。Windows 需 Visual Studio C++ 桌面工具、Windows SDK 和 WebView2 Runtime。应用启动后会轮询 ADB。仅做离线验证时请使用下面的构建和测试命令，跳过 `pnpm tauri dev`。

```sh
pnpm install --frozen-lockfile
pnpm build
pnpm exec tsc --noEmit
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml
```

默认测试不访问手机。Apple Silicon 可安装带 libx264 / libx265 的 `/opt/homebrew/bin/ffmpeg`，分别运行下列合成测试。第一条只验内存。第二条会向真实 OBS Virtual Camera 发布测试图，请先退出 OBS 和 PhoneCam，确认没有其他写者、没有会议正在使用该输出。只执行精确测试名，避免触发另设的真机测试。

```sh
cargo test --locked --manifest-path src-tauri/Cargo.toml core::video::macos::tests::synthetic_memory_4k -- --exact --ignored --nocapture --test-threads=1
PHONECAM_TEST_CMIO=1 cargo test --locked --manifest-path src-tauri/Cargo.toml core::video::macos::tests::synthetic_cmio_4k -- --exact --ignored --nocapture --test-threads=1
```

macOS 用 `CI=true pnpm tauri build` 跳过 Finder 布局，产物位于 `src-tauri/target/release/bundle/{macos,dmg}`。只需应用可用 `pnpm tauri build --bundles app`。项目未配置发行签名和公证。Windows 在 PowerShell 执行 `./scripts/build-windows.ps1`，NSIS 安装包位于 `src-tauri/target/release/bundle/nsis`。GitHub Actions 对 main 推送构建双端产物，仅在 v 开头的版本标签上执行发布流程。

协议、驱动 ABI、资源所有权和分层验收见 [v2.1 设计](docs/DESIGN_V2.md)。
