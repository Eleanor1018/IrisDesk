# 验证手册

## 自动检查

先按 README 构建原生库和管理界面。下面的用例使用合成画面或模拟输入设备。带 `--ignored` 的局域网用例需要可用的私有 IPv4 网卡，在本机创建两个临时 peer。

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo test -p iris-link direct::tests -- --ignored --test-threads=1 --nocapture
cargo test -p iris-link encrypted_lan_roundtrip -- --ignored --nocapture
cargo test -p iris-link dense_desktop_roundtrip -- --ignored --nocapture
cargo test --manifest-path server/Cargo.toml --locked
cargo build --manifest-path server/Cargo.toml --locked
IRIS_BROKER_BIN="$PWD/server/target/debug/iris-presence" cargo test --locked -p iris-directory -- --include-ignored
cargo run --locked -p irisdesk --features custom-protocol -- --window-smoke
```

窗口用例需要本地桌面环境。它会在 Tauri 的主事件循环内创建 100 次隐藏窗口，每次打开 MiniRTC 实例、调整窗口、显示 NV12、切换缩放、清理窗口及 peer。它检查句柄是否归还，无法证明长时间运行的内存稳定性。

[WSS 和 TURN 隔离测试](../scripts/wss/README.md) 使用自己签发的测试证书和临时进程。常规测试不会访问公网信令服务。不要把测试证书导入系统信任库。

[配对中继恢复测试](../tests/paired-turn/README.md) 在两个合成桌面之间强制使用 TURN，然后主动关闭全部中继 TCP 连接。它要求重新出画、旧输入释放、重新验证对端和权限撤销生效。测试不要求实际桌面的录屏或控制权限。

## 两台设备的验收清单

两边使用同一提交。只分享测试桌面，关闭敏感应用。每轮交换控制方向。记录构建、系统、显示缩放、网络、实际编码器和解码器、路径、首帧耗时、RTT、帧率及失败原因。不要记录原始邀请码、剪贴板或按键内容。

| 阶段 | 操作和预期 |
| --- | --- |
| P0 | 冷启动，连续调整大小和全屏，关掉管理窗口时会话及采集一并停止。 |
| P1 | Mac 控制 Windows，再反向连接。确认两端显示相同的六位核对码。拒绝一次，确认没有采集和显示。允许后应看到主屏更新。使用已经消费的邀请应失败。 |
| P2 | 仅观看时鼠标和键盘无效。授权后检查四角、拖动、滚轮、左 Ctrl/Command、右 Ctrl、中文候选上屏。按住修饰键失焦、断线或停止时应全部释放。两端均同意才会同步后续复制的纯文本。 |
| P3 | 在 Retina、Windows 125% 和 150% 缩放下对比文字模式、滚动、停下后恢复细节和 1:1 比例。关闭硬件优先再测软件路径。 |
| P4 | 两端分别接家庭网和手机热点。先自动选路，再强制 TURN。每方向、每路径各 20 次。确认实际路径、证书错误拒绝、临时断网、休眠和重新邀请。用已配对主控分别在两侧切换 Wi-Fi，核对按键释放、画面更新、权限、重连耗时与是否需要再次确认。重连中停止或撤销后不得回到共享。 |
| P5 | 在新用户环境安装、运行、删除已存地址、重启。启用身份并现场核对后记住设备。重启，切换 LAN / WSS，改名并重连。保持设备选中，关闭对方身份或替换密钥，应在建立画面之前停止。检查权限提示、退出及卸载。连接期间改变下次使用的服务器地址，检查当前会话仍显示原地址和实际授权。 |
| P6 | 在 Linux X11 上与 Mac 和 Windows 分别交换主控端。核对多屏根窗口、锁屏、缩放和中文输入。[Wayland 共享端](wayland.md)分别验证仅观看和允许操作，覆盖取消选屏、部分授权、缩放、多屏定位、锁屏和撤权。 |

## 当前边界

- 连接只面向已登录的交互桌面。支持逐设备免确认。尚未提供登录前访问、文件传输或系统音频。
- 六位核对码帮助区分当次请求。它随已认证的请求传递，在授权后清除，不能代替一次性邀请或证明长期设备身份。
- 信令短暂中断沿用 MiniRTC 重连。媒体连接彻底丢失会结束授权并释放输入。已配对呼叫可交换新邀请恢复，手动连接需要新的邀请。
- 画面使用自有 NV12 缓冲和最新帧队列，GPU 渲染仍有 CPU 拷贝。开启硬件优先并不保证每台机器都具备对应硬件，实际结果以诊断数据为准。
- 系统凭据库只在启用本机身份时使用。设备记录保存别名、公钥和默认服务器地址。记住设备默认每次确认。只有共享端明确设置并二次确认后才持久化免确认权限。
