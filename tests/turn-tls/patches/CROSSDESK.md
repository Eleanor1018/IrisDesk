# 同一公网 IP 上的可选 TURN/TLS 信令

候选补丁仅适用于 [CrossDesk Server v1.1.54](https://github.com/kunkundi/crossdesk-server/tree/e758ebb5062f26a29d323b9aaa89da534b893d0a)。该版本的标准 ICE URL 解析器拒绝 `turns:`。补丁为原有 TURN/TCP 3478 分组增加一个由部署方指定的 TLS 地址，原配置解析、临时授权签发和 3478 回退保留。

## 编译和自测

在干净的 CrossDesk 源码副本中执行。补丁包含协议测试。

```sh
test "$(git rev-parse HEAD)" = e758ebb5062f26a29d323b9aaa89da534b893d0a
git apply --check /path/to/crossdesk-turn-tls-all.patch
git apply /path/to/crossdesk-turn-tls-all.patch
xmake f -m release -y
xmake build -j2 crossdesk_server
for target in signal_negotiation_test turn_credentials_test cohosted_turn_test
do
    xmake build -j2 "$target" && xmake run "$target" || exit 1
done
```

在 macOS arm64 上使用 Xmake 3.1.3 编译了主程序并运行以上三个测试。新增测试使用内存数据库和 C++ 信令回调，覆盖新客户端与旧代理混用、缺省或类型错误的能力字段、连接状态清理、Web 端限制、凭据绑定、错误 URL 与缺失 3478。没有启动真实公网服务，也没有替换现有二进制。

## 客户端能力协商

信令服务按每条已认证 WebSocket 连接分别记录能力。每次登录成功时替换原有记录，断开时清除。共享端收到入会通知、主控端收到 Offer 时，各自只按自己的登录声明获得候选。

新客户端的同端口 TLS 实验分支在登录请求中同时携带以下字段。

```json
{"ice_config_version": 1, "turn_tls": true, "turn_tls_alpn": true}
```

`ice_config_version` 必须是整数 1，另外两项必须是布尔值 `true`。旧版代理也会声明 `turn_tls`，但不能协商 `stun.turn`。只有支持该分流方式的新实验分支才发送 `turn_tls_alpn`。任一字段缺失、值或类型错误，都不会增发 443 候选。原有 3478 候选及 Web 端限制保持不变。

## 入口前提与启用顺序

1. 必须先在独立验收环境部署同一数字 IP 的 443 分流。保留现有 WSS，TLS 用 [RFC 7443](https://www.rfc-editor.org/rfc/rfc7443.html) 的 `stun.turn` 协商。服务证书要包含该 IP 的 SAN。TLS 终止后只转发到这台主机现有、受限的 coturn。YAML/环境变量本身不会创建 TLS 入口。
2. 针对目标 Linux 架构从固定提交重新构建，记录制品摘要并保留旧版以供回滚。IrisDesk 默认 `deploy/artifacts.sh` 下载上游未修补的程序。测试夹具中的 `loopback.patch`、Go 实验入口和 macOS 测试二进制都不可用作生产制品。
3. 在已有 `EXTERNAL_IP`、同 IP 的 3478/TCP 和短期凭据签发配置中，为 `iris-signal.service` 使用的 `/etc/irisdesk/crossdesk.env` 增加以下独立变量。示例为文档地址，须换为实际的规范数字 IP。不要把它写入 `CROSSDESK_ICE_SERVERS`。不需要展示或更改已有密钥。

```ini
CROSSDESK_TURN_TLS_URL=turns:192.0.2.8:443?transport=tcp
```

4. 补丁检查地址与 `EXTERNAL_IP` 完全相同、TCP 443、同 IP 3478/TCP 及足够的 ICE 槽位。错误的显式配置会被拒绝。别名与原分组共用本次 ICE 身份和过期时间，不进入可由管理页面改写的 URL 列表。只有通过上述能力协商的连接才会获得额外的 TLS 候选。
5. 在维护窗口重启信令服务前先验证上述地址可用。分别以新旧客户端验收 WSS、原 3478、TLS 443 和证书错误处理，并验证代理转发的 IP 不会破坏目录限流。撤回时先移除可选环境变量并重启信令，再等待已建立的 TLS 会话结束，最后撤回分流入口。
