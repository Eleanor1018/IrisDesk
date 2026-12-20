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
