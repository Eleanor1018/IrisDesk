# IrisDesk

个人远程桌面应用，同一款客户端可以控制另一台电脑，也可以共享自己的屏幕。第一次用邀请配对，之后可以从首页连接在线电脑。共享端默认每次确认，也可以单独允许某台已验证的设备直接观看或控制。[手机主控](docs/mobile.md)属于测试版本。

## 两台电脑如何连接

1. 首页首次默认选中「公网」，以后记住你手动选择的网络模式。两端都用同一个[自托管服务](deploy/README.md)。预配置用户可直接使用。普通安装首次使用时，在「设置 → 公网服务」保存完整 WSS 地址，包括私有路径。两端都不需要固定公网 IP。只在同一内网使用时，可以手动选择「局域网」。
2. 在被控电脑首页右侧的「共享本机」点击「生成共享码」，通过可信渠道私下发给控制端。首页显示共享码剩余时间。局域网共享码有效期为 5 分钟，公网有效期由服务端指定。共享码一经使用就会从首页撤下。
3. 在控制端粘贴共享码并连接。如需同步纯文本剪贴板，在「设置」打开本次请求，对端仍须批准。
4. 核对连接方和两端的六位核对码。若不一致，请拒绝。默认只观看，键鼠控制和剪贴板分别授权。确认后才采集屏幕，控制端显示首帧后才能操作。
5. 在原生会话窗口按 F8 切换中文输入与键码直通，F11 切换全屏，F12 断开。也可以在本机管理窗口停止共享。

| 平台 | 采集和操作要求 |
| --- | --- |
| macOS 14+ | 为应用允许屏幕录制。需要控制时，再授予辅助功能权限。权限变化后可能需要重新打开应用。 |
| Windows | 使用已登录的普通交互桌面。安全桌面或 UAC 切换会结束共享。 |
| Linux X11 | 需要本地 systemd-logind 和 24/32 位 TrueColor。捕获整个 X11 根窗口，多屏时可能包括所有显示器。显示指针还需要 XFixes 和 libxcb-xfixes。 |
| Linux Wayland | 通过[系统门户和 PipeWire](docs/wayland.md)共享一台显示器。可仅观看或逐次授权键鼠。剪贴板关闭。 |

跨系统复制快捷键使用左 Command 与左 Ctrl 互换。右 Ctrl 保留，用于终端等场景。仅同步授权后新复制的文本，单次上限 4 KiB。剪贴板暂时无法写入时跳过该次同步，画面和操作继续。锁屏前请主动结束共享，尤其是在不向 logind 报告锁定状态的 Linux 桌面上。

个人公网配置 `connection.wss` 位于当前用户的应用数据目录，内容为单行 WSS 基础地址。它可能含有接入凭据，请勿上传、记录或分发。macOS 和 Linux 需要仅本人可读写的文件权限。更换默认服务时，绑定的在线目录和设备地址会一起更新，保留设备名和身份，免确认权限会重置。单独配置的目录和已停用的目录保持原样。每个应用数据目录同时只能运行一个实例。

## 一次配对，之后从首页连接

1. 各端首次配置公网服务时，如果尚未设置过在线目录，IrisDesk 会尝试开启本机身份和在线目录。设备私钥各自生成，保存在系统凭据库。此前已明确停用的目录不会自动重新开启。
2. 在两端使用同一个已启用的在线目录，第一次共享时核对六位码并审批。身份验证通过且画面显示后，双方才会自动记住彼此。可以在「设备」里改名或移除。匿名会话不自动记住。
3. 两端都打开应用时，双方已互相记住的设备可以看到彼此在线。点击首页「最近连接」中的在线设备，无需重新输入共享码。默认仍需对方批准。
4. 如果 Linux 的系统凭据库不可用，请检查桌面会话的 Secret Service 是否已解锁。没有本机身份时仍可用一次性共享码连接。Wayland 需要额外在系统窗口里选择屏幕。
5. 需要免确认时，在**被控电脑**的「设备」页找到主控设备，将「访问本机」设为「允许观看」或「允许控制」，再次核对设备后确认。该权限只在这个方向生效。通过设备列表建立的连接关闭剪贴板。需要纯文本剪贴板时，改用手动邀请并由双方授权。

**怎样停止或撤销**　停止会结束当前会话。要取消今后的免确认访问，请把权限调回「每次确认」或移除设备。停用或更换目录会清除免确认设置。更换电脑身份后要重新配对。应用退出后无法被连接。Wayland 每次都要系统选屏。即使设备设为「允许控制」，仍需本次在 IrisDesk 确认，再向系统授权键鼠。

从设备列表连接时，任一端选择「流畅」都会限制传输画质。两端各自决定是否启用硬件加速。远程窗口按本机可用屏幕大小打开，重连时尝试恢复窗口位置、大小、全屏和中文输入模式。Wayland 下窗口位置由桌面环境决定。

设备列表连接在媒体中断后会释放按键，尝试交换新邀请并重新验证双方身份。「每次确认」的设备需要再次批准。两端在恢复期间都应保持应用运行。手动邀请、休眠中止、主动退出、密钥不匹配和权限撤销均不会自动恢复控制。

目录不可用时，仍可用普通邀请。选择已记住的设备后会核对完整公钥。局域网共享请在首页切换到「局域网」。主控端根据共享码自动选择公网或局域网。原版 CrossDesk Server 支持手动外网邀请，在线列表另需 IrisDesk 目录服务。

设备名、公钥、服务器地址和已选择的访问权限写入本地 SQLite。服务器地址可能含有私有路径，请像保管其他连接配置一样保护它及其备份。目录不托管通讯录。分享日志或截图前遮住服务器路径和共享码。

## 编译

需要 Rust stable、Node.js 24、npm、Python 3、Git、CMake、Ninja 和 Xmake 3.1.3。首次构建会下载并编译固定版本的 MiniRTC 及其依赖。Node 与 Rust 依赖由锁文件记录。

- macOS 需要完整 Xcode。若系统选择的是 Command Line Tools，可仅为当前终端设置 `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`。
- Windows 需要 Visual Studio 2022 C++ 构建工具、Windows SDK 和 WebView2。在 PowerShell 用 `.venv\Scripts\Activate.ps1` 激活 Python 环境。
- Ubuntu 24.04 依赖清单见[桌面构建工作流](.github/workflows/desktop.yml)。

```sh
python3 -m venv .venv
. .venv/bin/activate
python -m pip install setuptools wheel meson
npm ci
npm ci --prefix web
python scripts/native.py
npm run web
cargo run --locked -p irisdesk --features custom-protocol
```

打包使用 `npm run tauri -- build --bundles app`。macOS 运行 `scripts/dmg.sh` 可生成带本地临时签名的磁盘镜像。Windows 将打包目标换成 `nsis`，Linux 使用 `deb`。产物保存在 `target/release/bundle/`。本地调试版没有开发者证书或公证。跨机测试前须确认构建来源。

## 项目结构

| 路径 | 职责 |
| --- | --- |
| [app/src](app/src) | Tauri 命令、单会话状态机、授权、重连和窗口调度 |
| [crates/link](crates/link) | 桌面和手机共享的 MiniRTC 传输与帧缓冲 |
| [crates/directory](crates/directory) | 目录登录、在线状态与加密呼叫 |
| [server](server) · [deploy](deploy) | Axum 在线目录、自托管部署和验收 |
| [mobile/core](mobile/core) · [iOS](mobile/ios) · [Android](mobile/android) | Rust 移动会话、SwiftUI 和 Kotlin Compose |
| [crates/protocol](crates/protocol) | 跨平台消息、设备签名、会话认证和收发队列 |
| [crates/lan](crates/lan) | 一次性邀请、Noise 握手、加密信令 |
| [crates/wan](crates/wan) | 自托管 WSS 登录、设备身份与一次性邀请 |
| [crates/input](crates/input) | HID 映射、文本输入、鼠标定位与异常释放 |
| [native](native) | MiniRTC 适配层、平台采集和 SDL3 原生渲染 |
| [web](web) | React 和 TypeScript 管理界面，视频帧不经过 WebView |

[架构和验收顺序](docs/architecture.md) · [验证手册](docs/verification.md) · [本机 WSS 与 TURN 测试](scripts/wss/README.md) · [iOS 与 Android 路线](docs/mobile.md) · [依赖及分发说明](docs/dependencies.md)
