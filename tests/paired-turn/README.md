# 已配对设备的 TURN 断线恢复验收

本机运行两个临时客户端、IrisDesk 在线目录、CrossDesk 信令和 Pion TURN/TCP。两个身份预先互存到独立的内存数据库，测试从已配对状态开始。会话建立并完成首帧确认后，夹具关闭本次测试已经建立的中继 TCP 连接，保留监听端口与信令，等待双方自行恢复。全程使用真实 MiniRTC，不改动心跳、超时或重连状态。

## 准备

已在 Apple Silicon macOS 上实测。Linux 需另行实机验证。使用匹配源码的 IrisDesk 仓库、Rust、Python 3.10+ 和 OpenSSL 3。首次构建原生库及测试服务还需要项目构建工具、Xmake 和 Go 1.24+，详见仓库的 `scripts/wss/README.md`。

若尚未构建，在 IrisDesk 仓库根目录执行以下准备命令。此步骤可能下载依赖。

```sh
python3 scripts/native.py
python3 scripts/wss/build.py --turn
cargo fetch --locked
cargo fetch --locked --manifest-path server/Cargo.toml
```

## 运行

在 IrisDesk 仓库根目录执行。也可以用 `--repo` 指向其他检出目录。

```sh
python3 tests/paired-turn/verify.py
```

以下附加用例在真实中继断开后，让测试副本中的一端在首次重连时报告一次网络故障。`host` 在发布邀请前失败，`viewer` 在加入前失败，`host-after-offer` 在邀请发出后立即失败，考验主控收到旧邀请与新轮次通知时的处理。双方必须在同一呼叫内协调下一轮 `Dial`，重新核验身份、授权、首帧和输入。

```sh
python3 tests/paired-turn/verify.py --fail-once host
python3 tests/paired-turn/verify.py --fail-once viewer
python3 tests/paired-turn/verify.py --fail-once host-after-offer
```

验收使用 Cargo 离线构建，默认将源码副本、编译产物和证书放在临时目录。反复运行可用 `--target-dir ./target` 保留编译缓存。首次准备完成后，运行无需云服务、真实设备、辅助功能、真实键鼠输入、屏幕录制或系统信任库变更。

## 验收标准

1. 在线目录确认双方互见。主控用 `dial_peer` 拨号，强制 TURN。两端进入串流，主控解码出带移动色块的合成帧并确认显示。
2. 仅允许首帧确认后的 6 个操作，包含按键、中文、鼠标和释放事件。模拟输入只写入内存。剪贴板未授权，若尝试初始化则测试失败。
3. TCP 连接中断后，双方进入重连，旧采集和输入对象全部释放。双方沿 TURN 重新建立连接，再次确认画面与输入，身份一致且旧会话资源未复用。
4. 被控端将权限改为每次询问后，双方会话停止。Pion 报告实际转发数大于零，脚本以退出码 0 和 `PASS paired TURN interruption and recovery` 结束。

## 范围

`verify.py` 在临时目录生成独立 Rust 包，读取仓库中的 `app/src/main.rs` 启动逻辑、`calls.rs`、`session.rs`、`devices.rs` 和 `crates/directory`。它剥离 Tauri 命令标记与窗口入口，给密钥接口传入各自的模拟应用对象，并为目录客户端显式添加临时 CA，保留主机名验证。媒体、协议及服务器直接使用仓库实现。源码接口变化时需同步检查替换锚点。

该验证覆盖回环环境中已配对的会话和真实中继断开。原生窗口呈现、系统采集与注入、不同物理设备、弱网、NAT 及公网路由需要单独验收。
