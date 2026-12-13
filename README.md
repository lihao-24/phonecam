# PhoneCam

PhoneCam 通过 ADB 将 Android 12 及以上手机接到桌面应用。纯开麦通过虚拟声卡输出，视频通过独立的 scrcpy 窗口和 OBS 虚拟摄像机输出。手机无需安装常驻应用。坏屏遥控需要手机已经授权当前电脑进行 USB 调试。

## 安装运行依赖

两端都需要 Android SDK Platform Tools 中的 adb、官方 scrcpy 5.1 和同包的 scrcpy-server。将可执行文件目录加入 PATH，并用 adb version、scrcpy --version 核实。程序会核验官方 5.1 服务端的 SHA-256。自定义 SCRCPY_SERVER_PATH 应指向同一个版本的文件。

| 平台 | 设备工具与视频 | 虚拟麦克风 |
| --- | --- | --- |
| macOS | 使用 Homebrew 安装 android-platform-tools 和 scrcpy，核对版本，或解压官方 5.1。将 OBS Studio 33 安装到 /Applications/OBS.app | 手动运行下面的安装命令，输出和会议输入均选择 BlackHole 2ch |
| Windows 10/11 | 解压官方 scrcpy 5.1 Windows 包，保留随包 adb 和 server，将目录加入 PATH。安装 OBS Studio 33 或在环境体检填入包含 bin/64bit/obs64.exe 的可写便携根目录 | 从 VB-Audio 官方安装 VB-CABLE 并按提示重启。PhoneCam 输出选 CABLE Input，游戏或会议输入选 CABLE Output |


```sh
brew install --cask android-platform-tools
brew install scrcpy
brew install --cask blackhole-2ch
```

保持系统默认扬声器为耳机或音箱。首次使用先点「环境体检」。没有虚拟声卡时自动选择会报错，手动选择扬声器可能引发回声。虚拟声卡两侧优先配置 48 kHz 双声道。

## 连接和模式

1. 打开手机开发者选项和 USB 调试，接入电脑并允许调试。首次授权需要手机端确认。部分小米机型还需开启允许模拟输入的调试选项。
2. 选择在线设备。使用无线时，在可信局域网内点击「无线连接」从 USB 启用 5555 端口，或手动输入手机 IPv4 地址。程序不会自动连接记忆地址。传统 ADB TCP 连接不提供加密，请勿在公共网络使用。完成后可在已授权终端运行 adb -s 手机IP:5555 usb 关闭该通道。
3. 纯开麦不启动 OBS。视频和双通道模式需要先退出已有 OBS，避免干扰原会话。4K 指手机采集，窗口和 OBS 输出为 1080p 或 720p。镜头、帧率和编码需设备支持。切换模式会先回收旧会话。
4. 保持采集窗口可见，不要最小化。在会议软件里选择 OBS Virtual Camera。音视频全开模式启动完成后，**即使视频待确认，麦克风也会按当前静音设置工作**。随时可通过音频面板或托盘切换静音。核实画面并在 OBS 启动虚拟摄像机后，回到 PhoneCam 点「已在 OBS 开启」。这个按钮只确认视频状态。
5. 关闭主窗口会隐藏到托盘，音视频仍可能在工作。使用「停止全部」释放会话及遥控，使用托盘「退出」彻底退出。

## OBS 安全设置

- 「OBS 启动到托盘」仅在 OBS 已启用带密码的 WebSocket 且端口有效时生效。勾选后，自动开播成功会将 PhoneCam 带回前台。如果核验失败，请从托盘打开 OBS，检查画面并手动开播。
- macOS 体检中的录屏权限说明仅供参考。PhoneCam 无法直接判断 OBS 的授权状态，已授权可忽略。
- macOS 在系统设置的「隐私与安全性」中允许 OBS 录屏，并在「登录项与扩展」允许 OBS 相机扩展。按系统提示重启 OBS。源尺寸正常也可能出现黑屏，请先检查预览。
- PhoneCam 使用专用的 PhoneCam 配置和场景集合。不要在其中添加其他素材。若出现 OBS_CONFLICT_UNMANAGED_PROFILE，请在 OBS 中先备份并重命名同名个人配置，勿直接删除文件。OBS_EXTERNAL_RUNNING 表示有外部实例，保存工作并手动退出该实例后重试。
- 可选自动开播需要用户自行在 OBS「工具 → WebSocket 服务器设置」开启服务器、启用认证、设置强密码，保存并退出 OBS。请限制防火墙入站访问，服务器可能监听多个网络接口。PhoneCam 仅连接本机，不更改密码或自动开启该服务。缺少认证、输入源、窗口、几何尺寸或虚拟摄像机输出路由不匹配时，请在 OBS 内检查节目画面、来源和虚拟摄像机的节目输出后手动启动。运行中不要切换 OBS 场景和输出路由。
- 配置保存在系统应用配置目录 top.lihao66.phonecam 下，包括偏好、设备连接记录、受管 UUID 和待清理任务。设备离线时，待设备重新上线且会话空闲后重试回收。强制结束进程无法保证全部资源即时释放。

## 开发与打包

使用 Node.js 24、pnpm 10、Rust stable。macOS 需 Xcode Command Line Tools。Windows 需 Visual Studio C++ 桌面工具、Windows SDK 和 WebView2 Runtime。

```sh
pnpm install --frozen-lockfile
pnpm tauri dev
# 开发窗口退出后
pnpm build
cargo test --locked --manifest-path src-tauri/Cargo.toml
pnpm tauri build
```

macOS 产物在 src-tauri/target/release/bundle/macos 和 dmg。若 Finder 处理磁盘映像时超时，可使用 CI=true pnpm tauri build 跳过 Finder 布局，或用 pnpm tauri build --bundles app 只生成应用。未配置发行签名和公证。

Windows 在 PowerShell 中执行 ./scripts/build-windows.ps1，NSIS 安装包位于 src-tauri/target/release/bundle/nsis。GitHub Actions 在两个平台构建并上传构建产物，不自动发布版本。

## 故障与验收

- 设备未授权时检查手机提示和数据线。「重置 ADB」仅空闲可用，会影响其他调试工具。若摄像头无法启动，先尝试后置 0、1080p、30 fps、H.264，关闭其他占用相机的应用。
- 默认测试不访问真机。设置 PHONECAM_TEST_SERIAL 为已授权设备的 ADB 序列号后，可运行 cargo test --manifest-path src-tauri/Cargo.toml phone_ -- --ignored --nocapture --test-threads=1。测试会短暂采集麦克风并打开相机预览，不保存媒体，不启动 OBS。音频经过 DSP 后丢弃。
- 实机验收还包括虚拟声卡回录、延迟与长时间漂移、USB 和 Wi-Fi 断线重连、快速切换、OBS 二次启动与退出后用户配置、Windows 100% / 125% / 150% 缩放和多显示器窗口捕获。
