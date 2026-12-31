# 在同一 TLS 端口验证 WSS 和 TURN

这个实验用回环端口模拟公网 TCP 443。[CrossDesk 和 Pion](../../scripts/wss/README.md) 只监听 `127.0.0.1`。Go 入口默认监听 `127.0.0.1`，IPv6 联测时使用 `::1`。测试不更改系统信任库、公网服务或客户端设置。

## 运行

在 macOS 或 Linux 的仓库根目录运行。需要 Go 1.24 以上、OpenSSL 3 和 Python 3.14。首次准备依赖时需要联网，测试本身可离线运行。已有 `.native/fixtures/loopback-server` 和 `loopback-turn` 时可以跳过第一步。

```sh
python3 scripts/wss/build.py --turn
tmp=$(mktemp -d)
python3 -m venv "$tmp/venv"
grep -E '^(aioice|dnspython|ifaddr|websockets)==' deploy/acme-requirements.txt > "$tmp/requirements.txt"
"$tmp/venv/bin/python" -m pip install --require-hashes -r "$tmp/requirements.txt"
"$tmp/venv/bin/python" tests/turn-tls/verify.py
```

## 验证内容

1. 测试客户端使用临时 CA 校验入口的 IP 证书。WSS 与 TURN 都必须拒绝不受信任的证书和错误的 IP。入口拒绝混合或未知 ALPN，以及与协商协议不符的首条请求。
2. 无 ALPN 和 `http/1.1` 各进行一次真实 WSS 登录。入口到 CrossDesk 也使用验证过的 TLS。测试采用兼容登录格式，直接从两份登录响应读取临时 TURN 凭据。
3. 两个 aioice 客户端向同一端口发起 TLS 握手，确认选中 [RFC 7443](https://www.rfc-editor.org/rfc/rfc7443.html) 定义的 `stun.turn`。入口终止 TLS 后转给回环上的 Pion TURN/TCP。两个独立分配必须能相互收发随机数据，并核对对端的中继地址。
4. 检查入口只建立两条 WSS 和两条 TURN 上游连接。证书、临时数据库和入口二进制随测试目录一同清理。

## 范围

Go 入口专用于测试，限制每条连接最长 25 秒，首条消息只接受 HTTP GET 或 TURN Allocate。`verify.py` 显式指定共用端口。[当前 CrossDesk](https://github.com/kunkundi/crossdesk-server/blob/v1.1.54/src/ice_server_config_issuer.cpp#L47) 不下发 `turns:`。原生测试在独立副本使用 [CrossDesk 夹具补丁](patches/CROSSDESK.md)下发候选。正式部署由 [IrisDesk 网关](../../deploy/desk.md)扩展授权，不需要修改 CrossDesk。

## 桌面客户端策略

[桌面构建脚本](../../scripts/native.py)自动应用 [MiniRTC 和 libnice 补丁](../../native/turn-tls.patch)。内建 WSS 使用显式数字 IPv4 或方括号 IPv6、端口 443 或 8443，开启 SRTP 并允许 TCP 中继时，登录声明 `turn_tls` 和 `turn_tls_alpn`。手工信令、Web 数据通道和代理连接不使用此路径。

客户端只接受与 WSS 同 IP 的 443/TCP TLS 候选。签发的临时凭据和期限必须匹配同次 ICE 配置里的 3478/TCP 授权。[系统信任库预检](../../native/turn-tls-anchors.patch)通过后才声明能力。各 socket 共用根证书库，独立检查证书链、IP SAN 和 `stun.turn` 协商结果，再发送 TURN 数据。原有 UDP 和 TCP 候选保留优先级。可以在完成常规桌面构建后运行下列策略测试，`json_include` 指向包含 `nlohmann/json.hpp` 的目录。

```sh
tmp=$(mktemp -d)
c++ -std=c++17 -UNDEBUG -I.native/minirtc/src/api -I.native/minirtc/src/ice \
  -I"$json_include" tests/turn-tls/patches/policy.cpp \
  $(pkg-config --cflags --libs gio-2.0) -o "$tmp/check-policy"
"$tmp/check-policy"
```

## macOS 原生媒体联测

准备好常规桌面构建环境、`.native/minirtc` 和上文的 Pion 夹具。在仓库根目录运行以下命令。脚本按固定提交获取 CrossDesk Server。已有包含该提交的 Git 副本时可以通过 `--server-mirror` 指定本地目录。

```sh
python3 tests/turn-tls/verify_native.py
python3 tests/turn-tls/verify_native.py --ipv6
```

测试只在临时目录编译服务器和动态库。用 `127.0.0.1:24443` 和 `:28443` 模拟 443 和 8443，WSS 和 TURN/TLS 均须校验证书。临时 CA 仅供测试副本使用，不向系统安装证书。回环 TCP 3478 仅在回退用例中监听。运行时这三个端口须空闲。

第二条命令用 `[::1]` 替代前端入口，覆盖 IPv6 WSS、TURN/TLS 与 TURN/TCP 回退。因 libnice 默认排除回环地址，该模式只在测试副本中额外提供 `::1` 主机候选。后端仍使用 IPv4 回环，测试无法验证公网 IPv6 可达性。

1. 两个原生端点均强制中继，先通过 443 信令传输 640 × 384 色块，再通过 8443 信令传输 1920 × 1080 高细节测试图。中继均须使用 443。检查真实登录、协商、加密、首帧解码和尺寸回执。高细节测试允许首帧降分辨率。
2. 分别令中继证书不受信任、缺少对应 IP 或不协商 ALPN。两端仍须登录 WSS，但不能向该入口发送 Allocate，也不能出画。另测缺少本机中继信任库，此时客户端不能尝试 TLS 握手。
3. 保持中继证书不受信任，只恢复原有 3478/TCP 入口。两端须通过原有授权正常出画。分别核对两端上报的 TLS 或 TCP 路径。
4. 核对 Pion 的实际转发量和关闭前的分配计数。测试结束后删除临时证书、源码副本和测试二进制。公网证书、部署入口、实际 NAT 和长期稳定性仍需单独验收。
