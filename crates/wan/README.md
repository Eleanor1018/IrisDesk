# IrisDesk 外网信令

兼容性基线为 [CrossDesk Server v1.1.54](https://github.com/kunkundi/crossdesk-server/tree/v1.1.54) 和 [MiniRTC 6bda65e](https://github.com/kunkundi/minirtc/tree/6bda65efdcaf49f95e30c7b12147d963dcdfd1c6)。本模块只处理服务器地址、设备登录和一次性邀请。应用仍须校验会话、等待被控端批准，并限制具体控制权限。

## 部署

需要首页在线和一键连接时，请使用 [IrisDesk 部署说明](../../deploy/README.md)，同时部署目录、信令和中继。下文的端口用于上游独立信令服务。

按上游 [Compose 指南](https://github.com/kunkundi/crossdesk-server/blob/v1.1.54/docs/DEPLOYMENT.md) 在自己的服务器上配置公开地址、Coturn 绑定地址、两份独立的 TURN 密钥和匹配主机名的证书。客户端只填写相同的 WSS 地址。MiniRTC 验证 TLS 证书并从信令获取临时 ICE 配置。不要把管理员密码或 TURN 密钥交给客户端。

| 用途 | 上游 Compose 默认端口 |
| --- | --- |
| WSS 信令 | TCP 9099，例如 `wss://desk.example.org:9099` |
| STUN、TURN | UDP 和 TCP 3478 |
| 中继端口 | UDP 50000–60000 |

反向代理可把信令映射到标准的 443。路径可以保留，用户名、密码、查询和片段不接受。仅连接受自己信任的服务器。

## 身份与授权

- 被控端为本次会话创建内存中的 Ed25519 密钥，在 [协议规定的挑战](https://github.com/kunkundi/crossdesk-server/blob/v1.1.54/src/device_login.cpp) 上签名。重新连接同一信令服务时继续验证原设备，拒绝切换 ID 或降级到密码登录。
- 被控端在登录成功后单独请求 [一次性邀请](https://github.com/kunkundi/crossdesk-server/blob/v1.1.54/src/signal_negotiation.cpp)。邀请最多十分钟，服务器在接纳首个主控时将它消耗。设备的固定登录密码不进入邀请。不要打印原始信令、邀请或首次登录的网络统计标识。
- 主控端使用临时的 `cli` 身份，只接受类型明确的临时邀请。主控身份在服务器断开清理后，需要重新申请邀请并再次授权。
- 本模块的信令登录密钥只在内存使用。长期设备身份由桌面系统凭据库保存，与信令登录分开。新建被控会话会在服务器上产生独立设备记录，记录生命周期由服务器管理。

## 验证

`cargo test -p iris-wan` 可独立运行。以下可选检查从仓库根目录执行，在临时目录内编译上游 C++ 协商模块，用内存 SQLite 依次验证签名注册、签发、单次准入和拒绝第二个设备重放。测试进程使用标准输入输出，无网络监听。证书、真实 WSS 和 TURN 仍需联网验收。

```sh
set -eu
scratch=$(mktemp -d)
git clone --branch v1.1.54 --depth 1 https://github.com/kunkundi/crossdesk-server.git "$scratch/server"
test "$(git -C "$scratch/server" rev-parse HEAD)" = e758ebb5062f26a29d323b9aaa89da534b893d0a
cp crates/wan/tests/crossdesk.cpp "$scratch/server/tests/iris.cpp"
cat >>"$scratch/server/xmake.lua" <<'LUA'

target("iris_contract")
    set_kind("binary")
    add_deps("negotiation")
    add_files("tests/iris.cpp")
    add_includedirs("src", "src/device_db_manager", "src/log")
    set_targetdir("out")
LUA
(cd "$scratch/server" && xmake f -m release -y && xmake build -y iris_contract)
manifest="$PWD/Cargo.toml"
(cd "$scratch" && cargo run --manifest-path "$manifest" -p iris-wan --example crossdesk -- "$scratch/server/out/iris_contract")
```
