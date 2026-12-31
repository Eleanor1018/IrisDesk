# 上游代码与依赖

| 组件 | 采用的能力 | IrisDesk 的集成边界 |
| --- | --- | --- |
| [MiniRTC 6bda65e](https://github.com/kunkundi/minirtc/tree/6bda65efdcaf49f95e30c7b12147d963dcdfd1c6) | H.264、ICE、DTLS-SRTP、KCP、拥塞控制 | [版本固定和补丁](../scripts/native.py)，强制所有流加密及 WSS 主机名验证。[桌面提前准备 TURN](../native/ice-early-turn.patch)只在自动模式提前申请每个地址族的首个 UDP 中继。[连接就绪统计](../native/secure-ready-stats.patch)提前报告实际路径。[关闭重试](../native/turn-drain.patch)只作用于旧连接。[流畅模式补丁](../native/smooth-latency.patch)限制运动画面的预估排队时间 |
| [libnice 0.1.24](https://gitlab.freedesktop.org/libnice/libnice/-/tree/0.1.24) | ICE 连接检查 | [桌面双栈检查](../native/ice-dual-stack.patch)与[并行检查补丁](../native/ice-parallel-checks.patch)分别调度 IPv4 主机、IPv4 映射及 IPv6 候选，限制等待单条可用中继的时间。[高延迟双端中继补丁](../native/relay-nomination.patch)仅针对强制中继的单组件普通提名，仍要求合法提名和双方同意。[关闭时清理未确认的 UDP 分配](../native/pending-turn.patch)只针对已发鉴权请求的候选 |
| [CrossDesk Server v1.1.54](https://github.com/kunkundi/crossdesk-server/tree/v1.1.54) | WSS、设备签名验证、临时邀请和 ICE 配置 | 外部自托管服务，服务器书签只保存端点和别名 |
| [Coturn](https://github.com/coturn/coturn) 与 [Pion TURN](https://github.com/pion/turn) | 标准 TURN | 正式部署参考 Coturn，本地测试用隔离的 Pion TURN |
| [Tauri Dialog](https://docs.rs/tauri-plugin-dialog/latest/tauri_plugin_dialog/struct.FileDialogBuilder.html) 和 [tempfile](https://docs.rs/tempfile/latest/tempfile/struct.NamedTempFile.html) | 文件选择、临时写入和无覆盖保存 | 借鉴 [LocalSend 的传输流程](https://github.com/localsend/protocol)，通过现有认证会话发起请求与逐文件确认，不新增 HTTP 端口 |
| [Opus](https://opus-codec.org/docs/) 和 SDL3 | 单声道 48 kHz 编解码、播放 | [ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/capturesaudio)、[WASAPI 回环](https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording)、[PulseAudio](https://freedesktop.org/software/pulseaudio/doxygen/stream_8h.html) 输出监听 |
| [wake-on-lan](https://docs.rs/wake-on-lan/latest/wake_on_lan/struct.MagicPacket.html) | 构造和发送标准唤醒包 | 只从本机或获授权的同网段电脑向本地网络广播 |
| [SDL 3.4.20](https://github.com/libsdl-org/SDL/tree/release-3.4.20) | NV12 纹理、Metal 和 Direct3D 11、窗口输入 | 直播画面走独立原生窗口，Mac 单独衔接 AppKit 的事件处理 |
| [ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit) 和 [DXGI Desktop Duplication](https://github.com/microsoft/Windows-classic-samples/tree/main/Samples/DXGIDesktopDuplication) | 桌面采集 | 偶数尺寸、BT.601 视频范围的 NV12。macOS 优先保留 CVPixelBuffer，Windows 使用 MiniRTC 的 CPU 帧池 |
| [Enigo](https://github.com/enigo-rs/enigo) 与 [keycode](https://crates.io/crates/keycode) | 系统输入与键码 | Windows 和 Linux 以 Enigo 注入，macOS 直接使用 Core Graphics |
| [Snow](https://github.com/mcginty/snow) | Noise 加密握手与传输 | 局域网一次性邀请握手，以及已配对设备的目录信封 |
| [Axum](https://github.com/tokio-rs/axum) 与 [tokio-tungstenite](https://github.com/snapview/tokio-tungstenite) | 在线目录 WebSocket 与重连 | 只转发已配对设备的密封消息，不处理媒体 |
| [coturn](https://github.com/coturn/coturn) 和 [Caddy](https://github.com/caddyserver/caddy) | 带临时凭据的中继与 WSS 反代 | 部署在自托管服务器，见[版本固定与限制](../deploy/README.md) |
| [Tauri 托盘](https://v2.tauri.app/learn/system-tray/)、[登录启动](https://v2.tauri.app/plugin/autostart/)与[通知](https://v2.tauri.app/plugin/notification/) | 桌面集成 | 由 Rust 统一处理窗口、登录项和通知。托盘不可用时不隐藏主窗口 |
| [keepawake](https://github.com/segevfiner/keepawake-rs) | 空闲休眠请求 | 仅在用户主动开启且已开始共享时持有，系统锁屏策略优先 |
| [Tauri 2](https://v2.tauri.app/)、[React](https://react.dev/)、[Lucide](https://lucide.dev/) | 轻量管理界面 | 本地命令、偏好与低频状态 |
| [XDG ScreenCast](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html) 和 [PipeWire](https://docs.pipewire.org/) | Wayland 选屏及采集 | 只使用门户返回的受限连接和单一显示器 |
| [XDG RemoteDesktop](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html) | Wayland 控制 | 与选屏共用同一会话，仅申请本次键鼠授权，使用 Notify 系列方法 |
| [keyring](https://docs.rs/keyring/3.6.3/keyring/) 与 [ed25519-dalek](https://docs.rs/ed25519-dalek/2.2.0/ed25519_dalek/) | 可选设备身份及签名验证 | macOS Keychain、Windows 凭据管理器、Linux Secret Service。私钥不进入 WebView |
| [rusqlite](https://github.com/rusqlite/rusqlite)、[arboard](https://github.com/1Password/arboard) | SQLite 和剪贴板 | 不持久化邀请码、键鼠记录或剪贴板内容 |

## 重新构建原生库

MiniRTC 是 LGPL-3.0-only 项目。IrisDesk 将 MiniRTC 静态库与 C++ 适配层链接到独立的动态库。仓库固定上游提交，附带补丁和 Xmake 构建目标。按根目录的准备步骤执行 `python scripts/native.py` 可重新生成 `native/out` 下的动态库，替换源文件后可重新编译、链接、打包并按平台要求签名。脚本不会覆盖其他版本的 MiniRTC 检出。

二进制目前仅供开发验证。公开分发前还需按实际平台和编解码器核对上游 [第三方公告](https://github.com/kunkundi/minirtc/blob/6bda65efdcaf49f95e30c7b12147d963dcdfd1c6/THIRD_PARTY_NOTICES.md)、各依赖许可证、可重链接材料、签名和公证。本项目没有采用 RustDesk 源码或图形资源。
