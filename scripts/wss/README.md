# 本机 WSS 与 TURN 集成测试

用真实的 MiniRTC 客户端和 [CrossDesk Server v1.1.54](https://github.com/kunkundi/crossdesk-server/tree/v1.1.54) 验证服务器登录、一次性邀请、加密通道和合成画面。强制中继时还会核对实际传输路径和转发计数。测试不采集真实桌面，也不向操作系统注入输入。

## 准备

在仓库根目录执行。需要 macOS 或 Linux、Python 3.9+、OpenSSL 3+、Git、Xmake 和项目本身的构建依赖。强制中继测试还需 Go 1.24+。macOS 上请确认 `openssl version` 显示 OpenSSL。

先按项目说明构建原生库并准备前端资源。首次测试可先运行 `cargo test -p iris-link --no-run`，让依赖下载和 Rust 编译在临时服务启动前完成。

```sh
python3 scripts/wss/build.py --turn
python3 scripts/wss/run.py --check
```

只测试信令和直连时，可省略构建命令中的 `--turn`。构建脚本把上游源码检出到 `.native/fixtures/` 下的新临时目录，固定提交 `e758ebb5062f26a29d323b9aaa89da534b893d0a`，应用 [回环监听补丁](loopback.patch) 后编译上游的测试程序。完成后只保留测试可执行文件。补丁拒绝额外管理端口和固定监听端口。`--check` 仅验证临时证书，不开启服务。

## 运行

每条命令都独立生成证书和空数据库。测试运行期间，启动器向测试进程提供 `IRIS_WSS_URL` 和 `SSL_CERT_FILE`，不修改系统信任库。正常完成、测试失败和 Ctrl+C 都会触发清理。

```sh
# WSS 信令与 P2P
python3 scripts/wss/run.py -- cargo test -p iris-link wss_roundtrip -- --ignored --nocapture

# 证书链可信，但证书与 IP 不匹配。客户端应拒绝登录
python3 scripts/wss/run.py --wrong-host -- cargo test -p iris-link wss_wrong_hostname -- --ignored --nocapture

# 客户端只获得无关的测试 CA，同样应拒绝登录
python3 scripts/wss/run.py --untrusted -- cargo test -p iris-link wss_wrong_hostname -- --ignored --nocapture

# 强制 TURN，启动器自动设置 IRIS_FORCE_TURN=1
python3 scripts/wss/run.py --turn -- cargo test -p iris-link wss_roundtrip -- --ignored --nocapture

# 两端同时分配 UDP 与 TCP 中继，只有 TCP 对 TCP 的路径能通
python3 scripts/wss/run.py --single-pair -- cargo test -p iris-link wss_roundtrip -- --ignored --nocapture

# 额外验证密集的 1080p 桌面可以降分辨率发出首帧
python3 scripts/wss/run.py --turn -- cargo test -p iris-link dense_desktop_roundtrip -- --ignored --nocapture
```

## 分配回收

运行前重新构建带 TURN 的夹具。`--check-release` 在客户端退出后、Pion 服务关闭前，最多等待 1.5 秒，要求 Pion 活跃分配数 `active`、通过 UDP 和 TCP 申请的未释放分配数 `udp_active`、`tcp_active` 都归零。单独使用时，自动模式会同时公布 UDP 和 TCP 中继。即使最后选中直连，仍要求有过 UDP 分配。配合 `--turn` 只测 TCP，配合 `--single-pair` 可检验未选中的 UDP 分配也得到释放。

```sh
python3 scripts/wss/run.py --check-release -- cargo test -p iris-link wss_roundtrip -- --ignored --nocapture
python3 scripts/wss/run.py --single-pair --check-release -- cargo test -p iris-link wss_roundtrip -- --ignored --nocapture
python3 scripts/wss/run.py --delay-allocate-ms 3000 -- cargo test -p iris-link wss_roundtrip -- --ignored --nocapture
```

最后一项专测服务器已经分配端口、客户端尚未收到成功响应就结束会话的情况。`--delay-allocate-ms` 接受 1 到 5000 毫秒，自动启用回收检查。只延迟 UDP 上的 Allocate 成功响应，包括重传，认证质询和 Refresh 照常处理。`allocate_delayed` 统计延迟的响应条数，`released_before_reply` 统计首次响应发出前服务器已确认释放的分配数。后者必须大于零。若机器较慢导致会话关闭时首个响应早已发出，可调大延迟重试。

## 中继隔离

- WSS 和 TURN 测试服务只监听 `127.0.0.1` 的动态端口。CrossDesk 按正式授权流程签发有效期 120 秒的凭据，客户端通过信令取得。每次运行都更换随机共享密钥。
- [Pion TURN v5.1.4](https://github.com/pion/turn/tree/v5.1.4) 处理 TURN 协议和临时凭据认证。自定义分配器只允许本次运行中不同用户的两个活跃中继端口之间交换 UDP 包，拒绝其他本机服务、外部地址和 TCP 对端拨号。构建时会运行隔离规则单元测试。
- 退出时 `allocations` 表示分配次数，`forwarded` 表示成功转发的包数，`blocked` 表示被拒的发送次数。其中指向本轮已关闭端口的包另计为 `late`，仍然拒绝转发。零转发会使强制中继测试失败。
- `--single-pair` 也会打开回环 TURN/UDP 监听。它允许两种传输分配中继端口，在转发时静默丢弃任一端使用 TURN/UDP 的包。测试要求实际发生过丢包（`dropped` 大于零），并通过 TURN/TCP 完成画面回执。
- 本机结果只覆盖协议与应用集成。公网 NAT 穿透、实际 Coturn 部署、丢包和跨设备延迟需要在独立网络环境下验证。
