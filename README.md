# IrisDesk

个人远程桌面应用，同一款客户端可以控制另一台电脑，也可以共享自己的屏幕。每次连接都使用一次性邀请，并由共享端现场确认。当前版本用于开发联调。

## 两台电脑如何连接

1. 在两台电脑上打开 IrisDesk。局域网使用同一网络内的私有 IPv4。跨网络时，两端填写同一台[自托管信令服务器](crates/wan/README.md)的 WSS 地址。
2. 在被控电脑上生成一次性邀请，通过可信渠道私下发给控制端。局域网邀请在 5 分钟后失效。
3. 在控制端粘贴邀请并连接。如需同步纯文本剪贴板，在本次连接中主动申请。
4. 核对连接方和两端的六位核对码。若不一致，请拒绝。默认只观看，键鼠控制和剪贴板分别授权。确认后才采集屏幕，控制端显示首帧后才能操作。
5. 在原生会话窗口按 F8 切换中文输入与键码直通，F11 切换全屏，F12 断开。也可以在本机管理窗口停止共享。

| 平台 | 采集和操作要求 |
| --- | --- |
| macOS 14+ | 为应用允许屏幕录制。需要控制时，再授予辅助功能权限。权限变化后可能需要重新打开应用。 |
| Windows | 使用已登录的普通交互桌面。安全桌面或 UAC 切换会结束共享。 |
| Linux X11 | 需要本地 systemd-logind 和 24/32 位 TrueColor。捕获整个 X11 根窗口，多屏时可能包括所有显示器。 |
| Linux Wayland | 通过[系统选屏和 PipeWire](docs/wayland.md)共享一台显示器。作为共享端仅可观看，键鼠和剪贴板关闭。 |

跨系统复制快捷键使用左 Command 与左 Ctrl 互换。右 Ctrl 保留，用于终端等场景。仅同步授权后新复制的文本，单次上限 4 KiB。锁屏前请主动结束共享，尤其是在不向 logind 报告锁定状态的 Linux 桌面上。

## 再次连接同一台电脑

1. 在要被记住的电脑上打开「设置 → 使用本机设备身份」。默认关闭。启用后，应用在系统凭据库中生成或读取本机签名密钥。关闭后停止使用该密钥，原凭据保留。
2. 第一次连接时仍要通过可信渠道核对六位码。确认连接的是目标电脑后，在另一端的会话里选择「记住设备」并命名。双方想互相记住时，两台电脑都要开启设备身份。
3. 下次从「设备」选择这台电脑，粘贴新的邀请。服务器栏会填入保存时的地址，局域网留空。可以为这一次连接改用其他地址，应用仍会核验所选电脑的完整公钥。对方关闭身份、更换密钥或无法证明身份时，连接将停止。
4. 在「设备」中改名或移除记录。服务器书签单独管理。设备名、公钥和默认地址存在本地 SQLite，邀请、签名私钥和会话权限不会写入地址簿。每次连接仍须现场批准。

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
| [app/src](app/src) | Tauri 命令、单会话状态机、授权、网络传输和窗口调度 |
| [crates/protocol](crates/protocol) | 跨平台消息、设备签名、会话认证和收发队列 |
| [crates/lan](crates/lan) | 一次性邀请、Noise 握手、加密信令 |
| [crates/wan](crates/wan) | 自托管 WSS 登录、设备身份与一次性邀请 |
| [crates/input](crates/input) | HID 映射、文本输入、鼠标定位与异常释放 |
| [native](native) | MiniRTC 适配层、平台采集和 SDL3 原生渲染 |
| [web](web) | React 和 TypeScript 管理界面，视频帧不经过 WebView |

[架构和验收顺序](docs/architecture.md) · [验证手册](docs/verification.md) · [本机 WSS 与 TURN 测试](scripts/wss/README.md) · [iOS 与 Android 路线](docs/mobile.md) · [依赖及分发说明](docs/dependencies.md)
