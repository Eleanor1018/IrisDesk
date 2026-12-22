# 在同一 TLS 端口验证 WSS 和 TURN

这个实验用回环随机高端口模拟公网 TCP 443。Go 入口、[CrossDesk 和 Pion](../../scripts/wss/README.md) 都只监听 `127.0.0.1`。测试不更改系统信任库、公网服务或客户端设置。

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

入口专用于测试，限制每条连接最长 25 秒，首条消息只接受 HTTP GET 或 TURN Allocate。脚本显式指定共用端口。[当前 CrossDesk](https://github.com/kunkundi/crossdesk-server/blob/v1.1.54/src/ice_server_config_issuer.cpp#L47) 不下发 `turns:`。本实验没有覆盖 MiniRTC 端点选择、Caddy 路径校验、线上 coturn 或公网防火墙，也没有启用产品的 443 中继。

## 原生客户端和信令实验

[CrossDesk 补丁和验证步骤](patches/CROSSDESK.md)为声明了能力的连接提供 443 候选。配套的客户端补丁针对项目锁定的 MiniRTC 源码，需要先应用 IrisDesk 常规补丁。以下命令只在独立的临时副本中执行。将 `lab` 设为本仓库 `tests/turn-tls/patches` 的绝对路径，将 `json_include` 设为包含 `nlohmann/json.hpp` 的目录。

```sh
git apply --check "$lab/turn-libnice.patch" "$lab/turn-minirtc.patch"
git apply "$lab/turn-libnice.patch" "$lab/turn-minirtc.patch"
c++ -std=c++17 -UNDEBUG -Isrc/api -Isrc/ice -I"$json_include" "$lab/policy.cpp" \
  $(pkg-config --cflags --libs gio-2.0) -o check-policy
./check-policy
```

应用这两个补丁后需要重新编译 libnice 和 MiniRTC。新入口 `MiniRtcCreatePeerWithTurnTls443` 限用桌面内建 WSS、显式数字 IP 和 443 端口，要求开启 SRTP。临时凭据必须匹配本轮 ICE 配置和到期时间，候选必须与 WSS 同 IP。只有校验系统根证书、IP SAN 和 `stun.turn` 协商结果后才允许发送 TURN 数据。新入口同时声明 `turn_tls` 和 `turn_tls_alpn`。旧代理即使支持普通 TURN/TLS 也不会收到需要 ALPN 的候选。手工信令、Web 数据通道和代理配置不启用这条路径。

默认桌面和部署脚本均未应用本目录的补丁。

## macOS 原生媒体联测

准备好常规桌面构建环境、`.native/minirtc` 和上文的 Pion 夹具。在仓库根目录运行以下命令。脚本按固定提交获取 CrossDesk Server。已有包含该提交的 Git 副本时可以通过 `--server-mirror` 指定本地目录。

```sh
python3 tests/turn-tls/verify_native.py
```

测试只在临时目录编译已打补丁的服务器和动态库。用 `127.0.0.1:24443` 模拟 443，WSS 和 TURN/TLS 均须校验证书。测试进程为本次运行创建临时 CA，不向系统安装证书。回环 TCP 3478 只绑定、不监听，确保无法走明文中继。运行时这两个端口须空闲。

1. 两个原生端点均强制中继，先用 640 × 384 色块，再用 1920 × 1080 高细节测试图。检查真实登录、协商、加密、首帧解码和尺寸回执。高细节测试允许首帧降分辨率。
2. 仅替换客户端验证中继证书时信任的 CA。此时两端仍须登录 WSS，但不能向 TURN 上游发送 Allocate，也不能出画。
3. 核对 Pion 的实际转发量和关闭前的分配计数。测试结束后删除临时证书、源码副本和测试二进制。公网证书、部署入口、实际 NAT 和长期稳定性仍需单独验收。
