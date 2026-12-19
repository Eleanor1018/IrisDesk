# IrisDesk 设备在线目录

这个独立的 [Axum WebSocket](https://docs.rs/axum/latest/axum/extract/ws/index.html) 服务让已经互认的设备查找彼此、交换客户端加密的短消息。连接关闭就移除订阅，进程重启后所有设备都要重新登录。请只运行一个实例，避免将同一组设备分散到不同进程。

## 本机验证

在仓库根目录执行以下命令。默认只监听本机回环，临时端口可用 `IRIS_BIND=127.0.0.1:0` 选择。启动时只输出实际监听地址。

```sh
cargo test --locked --manifest-path server/Cargo.toml
cargo clippy --locked --manifest-path server/Cargo.toml --all-targets -- -D warnings
cargo run --locked --manifest-path server/Cargo.toml
```

测试端点为 `ws://127.0.0.1:8787/iris/presence`。部署时必须通过 [Caddy 的 WSS 入口](../deploy/README.md)，不要公开后端端口。仅当网络确保只有代理能连接且代理覆盖 `X-Iris-Client-IP` 时，才启用 `IRIS_TRUST_PROXY=1`。

## 线协议 v1

消息是 UTF-8 JSON 文本。每个设备用 32 字节 Ed25519 公钥作为 ID，编码为 64 位小写十六进制。服务器先发挑战。客户端对 ASCII 字节串 `IrisDesk/presence/v1/` 后紧接收到的 64 个 nonce 字符做 Ed25519 签名，不追加换行、不把 nonce 解码为二进制。签名为 128 位小写十六进制。服务端用 [verify_strict](https://docs.rs/ed25519-dalek/latest/ed25519_dalek/struct.VerifyingKey.html#method.verify_strict) 校验。

下表用占位符代替随机值、ID 和签名。

| 方向 | 消息 | 含义 |
| --- | --- | --- |
| 服务端 → A | `{"type":"challenge","nonce":"…"}` | 每个连接的新挑战 |
| A → 服务端 | `{"type":"login","id":"A","signature":"…","peers":["B"]}` | 5 秒内完成认证 |
| 服务端 → A | `{"type":"ready","online":[]}` | 当前双方互认且在线的设备 |
| A → 服务端 | `{"type":"watch","peers":["B","C"]}` | 全量替换关注列表 |
| 服务端 → A | `{"type":"online","online":["B"]}` | 可见集合变化时发送完整快照 |
| A → 服务端 | `{"type":"send","to":"B","body":"…"}` | 不带填充的 base64url 密封消息 |
| 服务端 → B | `{"type":"message","from":"A","body":"…"}` | 发送者取自当前认证连接 |
| 服务端 → A | `{"type":"unavailable","id":"B"}` | 离线、未互认或队列已满 |
| A → 服务端 | `{"type":"ping"}` | 建议每 10 秒发送一次 |
| 服务端 → A | `{"type":"pong"}` | 应用层心跳响应 |

每次登录或更新最多 128 个公钥，忽略自身，去除重复项。单帧和总消息各不超过 16 KiB，body 编码后为 1–4096 个 ASCII 字符。每个收件箱最多 16 条待发送消息。每个连接每 10 秒最多 40 个入站消息，其中 watch 最多 5 个。每分钟全局最多 300 次升级尝试、每个来源最多 30 次，并发上限 256。连续 30 秒未收到有效应用消息、写入超过 3 秒、消息格式错误或超出限制会关闭连接。

新认证连接接替同一 ID 的旧连接。任何一方移除对方后，后续发送都不可达。消息无离线存储、无送达确认，客户端应处理丢失、重复和密钥变更。目录只验证外层身份和编码，客户端必须自行加密、认证密封消息并拒绝过期或重复授权。禁止发送明文邀请码、私钥、永久密码。服务在内存中可见来源 IP、公钥、关注关系和密文，不写消息日志。信令服务器另有数据库和日志策略。
