# 在 Ubuntu 上自托管 IrisDesk

适用于全新 Ubuntu 26.04 amd64 主机。部署使用原生 systemd，公网入口是一条私密 WSS 地址。每次连接仍需设备认证和本机授权。IP 变化的客户端无需预先登记来源地址。服务器需要稳定公网 IPv4，可以通过一对一 NAT 指向一张本地网卡。

## 服务和信任边界

| 组件 | 接入方式 | 作用 |
| --- | --- | --- |
| Caddy 2.11.9 | 公网 TCP 443 | 校验访问路径，只代理两条 WebSocket 路由 |
| [CrossDesk Server v1.1.54](https://github.com/kunkundi/crossdesk-server/releases/tag/v1.1.54) | 独立网络命名空间里的 9099 | 原版信令服务，签发有时限的 TURN 凭证 |
| [iris-presence](../server/README.md) | 另一个独立网络命名空间里的 9099 | 验证 Ed25519 挑战，转发互认设备的密封消息 |
| [coturn 4.19.2](https://github.com/coturn/coturn/tree/4.19.2) | TCP、UDP 3478 及 UDP 50000–50199 | STUN、经授权的 UDP 中继，客户端可以经 TCP 或 UDP 建立分配 |
| Certbot 5.12.1 | 验证和续期时临时监听 TCP 80 | 申请 Let's Encrypt shortlived IP 证书，每 6 小时检查续期 |

Caddy 独立用户通过权限为 0600 的 Unix 套接字连接 [systemd-socket-proxyd](https://www.freedesktop.org/software/systemd/man/latest/systemd-socket-proxyd.html)。两个后端位于各自的私有网络中。网关对 CrossDesk 的内部 TLS 证书执行[专用 CA 验证](https://caddyserver.com/docs/caddyfile/directives/reverse_proxy#the-http-transport)，不修改操作系统信任库。目录只信任独立代理传来的客户端地址。

[CrossDesk 的原生部署约定](https://github.com/kunkundi/crossdesk-server/blob/v1.1.54/docs/NATIVE_EN.md)使用固定目录。管理账户保持禁用，外层拒绝管理页面、统计接口和任何非预期路径。仅持有入口地址的客户端可发起设备注册。官方服务支持临时控制端登录，**入口地址就是接入凭据**。只通过私密渠道发给自己的设备，避免提交到代码仓库、发在聊天中或放入命令行参数。访问日志、Caddy 管理 API 和配置自动保存已关闭。CrossDesk 仍有自己的设备数据库和内部日志，当前配置的离线记录保留期为 1 天，日志保留期为 3 天。

[当前上游 ICE 实现](https://github.com/kunkundi/crossdesk-server/blob/v1.1.54/src/ice_server_config_issuer.cpp)不接受 `turns:` 地址。信令和在线目录使用 WSS，远程媒体走 MiniRTC 的加密通道。coturn 使用 TURN REST 共享密钥，签发时限为 1 小时。客户端只获得临时凭据。禁止匿名分配、TCP 对端转发、环回、多播和私网目标。STUN Binding 匿名可用。详见 [TURN 配置](turnserver.conf.in)。

同一 NAT 后的两个分配互发数据时，coturn 会把公网中继地址映射回本机内网地址。上游的 `external-ip=公网/本地` 会自动把本地地址整体加入允许列表。[本地端口限制补丁](coturn-local-ports.patch)在申请权限及实际发送 UDP 数据前都检查该进程的分配表，仅允许转发到正在分配的本机中继端口。不要直接用未打补丁的二进制替换此服务。不要让其他服务共用中继端口范围。

## 安装

先核对 TCP 80、443、3478 和 UDP 3478、50000–50199 的占用情况及云侧入站规则。NAT 要保留端口号。无需放行 9099、管理端口或其他应用端口。安装脚本不改 SSH、防火墙、云安全组或现有网络配置。公网地址必须可从互联网完成 HTTP-01 验证。

在干净的 Ubuntu 构建环境准备 Bash、Python 3.14、curl、OpenSSL、GCC、make、patch、binutils、libssl-dev，以及用于构建目录服务的 Rust 工具链。目标主机需具备 systemd、Python 3.14、OpenSSL、binutils 和 CrossDesk 的动态运行库，包括 libsqlite3-0 与 libstdc++6。目标主机已有 CrossDesk 安装时先检查数据目录冲突，安装脚本会拒绝覆盖。

在仓库根目录以普通用户生成制品。也可用另一台 Linux amd64 构建机生成整个目录后再传输。Rust 参数需指向为 Linux amd64 构建的可执行文件。

```sh
cargo test --locked --manifest-path server/Cargo.toml
cargo build --locked --release --manifest-path server/Cargo.toml
./deploy/artifacts.sh server/target/release/iris-presence ./iris-artifacts
```

[制品脚本](artifacts.sh)校验固定上游版本的摘要。它下载并解开 Ubuntu 的 libevent 和 pkgconf 开发文件，仅在临时目录编译 coturn，不会安装或升级系统服务。Python 依赖由[哈希清单](acme-requirements.txt)固定。若构建机已缓存上游制品，可设置 `IRIS_RELEASE_CACHE` 指向包含 `crossdesk_server`、`caddy.tar.gz`、`coturn.tar.gz`、pip 和依赖 wheel 的绝对目录。Ubuntu 的 apt 软件包下载仍需可用。

在目标主机设置两个变量。以下地址仅用于展示命令，须换成实际值。

```sh
PUBLIC_IP=203.0.113.10
LOCAL_IP=10.0.0.5
```

阅读 [Let's Encrypt 用户协议](https://letsencrypt.org/repository/)和 [IP 证书说明](https://letsencrypt.org/2026/03/11/shorter-certs-certbot)。同意协议后执行下列命令。Certbot 先做测试签发，成功后申请生产证书。短时证书依赖自动续期，须长期保留 TCP 80 的入站规则。

```sh
sudo ./deploy/issue.sh "$PUBLIC_IP" "$LOCAL_IP" ./iris-artifacts --accept-lets-encrypt-tos
sudo ./deploy/install.sh "$PUBLIC_IP" "$LOCAL_IP" ./iris-artifacts
```

私密入口保存在服务器 `/etc/irisdesk/endpoint`，由 root 持有，权限为 0600。授权管理员可以在私密终端执行 `sudo cat /etc/irisdesk/endpoint`，将完整地址保存到客户端。地址格式为 `wss://公网IPv4/iris-<64位随机小写十六进制>`。在线目录在同一路径后追加 `/iris/presence`。代理会将它们分别重写到 `/` 和 `/iris/presence`。

### 可选的第二个 STUN 与双栈入口

已运行的 IPv4 实例可以[并行增加 IPv6 信令和 TURN](parallel6.md)，沿用原有信令和设备目录。以下双栈安装命令适用于全新部署。

默认使用单一 IPv4 服务。下列两个选项可独立使用。脚本不会修改网卡、路由或安全组。

- `--stun2 IPV4[:PORT]` 仅用于安装。填写另一台受信、已授权的公网 STUN 服务，默认端口为 UDP 3478。客户端会向它发送 Binding 请求，服务方能看到客户端的出口地址和端口。它不参与 TURN。MiniRTC 的 IPv4 映射分析需要同一套接字从不同公网 IPv4 获得样本，同一 IP 的另一端口或 IPv6 地址无法满足此条件。多样本也无法保证打洞成功。
- `--ipv6 GLOBAL_IPV6` 须同时用于签发和安装。主机需安装 iproute2，所有接口合计只能有一个静态全球单播 IPv6 地址，并有可用的默认路由和双栈入站规则。Certbot 双栈验证和续期期间临时在所有接口监听 TCP 80，为两个 IP 申请同一张证书。Caddy 和 coturn 只绑定指定的 IPv4 和 IPv6。保持访问控制，勿在未经授权的网卡上启用。

全新主机同时启用两个选项时，可用下列命令替换前面的签发和安装步骤。预先将 `GLOBAL_IPV6` 与 `SECOND_STUN` 设为自己的地址。

```sh
sudo ./deploy/issue.sh "$PUBLIC_IP" "$LOCAL_IP" ./iris-artifacts --accept-lets-encrypt-tos --ipv6 "$GLOBAL_IPV6"
sudo ./deploy/install.sh "$PUBLIC_IP" "$LOCAL_IP" ./iris-artifacts --ipv6 "$GLOBAL_IPV6" --stun2 "$SECOND_STUN"
```

IPv4 私密入口保留原格式。双栈安装另存 `/etc/irisdesk/endpoint-v6`，使用带方括号的 IPv6 和同一条私密路径。已配对设备可以沿用原入口，信令经 IPv4 时也能协商 IPv6 媒体。切换入口会改变客户端保存的服务器标识。安装器仅为双栈网关和中继追加 [IPv6 套接字权限](ipv6.conf)。私有中继按[双栈配置](turnserver-ipv6.conf.in)为未指定地址族的分配沿用客户端连接的地址族，此行为与 RFC 默认分配 IPv4 有差异。两端若完全没有共同可用的地址族，此设置不提供跨族转换。

本机端口保护只覆盖配置的中继地址。部署预检会拒绝额外的全球单播地址、临时地址和动态租约。它不会持续监控网卡。增添网卡、地址或启用自动地址分配前先停止中继，重新执行 `python3 -I deploy/configure.py preflight "$PUBLIC_IP" "$LOCAL_IP" --ipv6 "$GLOBAL_IPV6"`，仅在通过后恢复服务。

coturn 为每个分配预留带宽。本机回环实测，四端各并行申请两种地址族和两种传输，原每分配 3,000,000 B/s 的设置仅接受 12 个分配。双栈部署调整为 2,250,000 B/s（18 Mbps），16 个均成功，第 17 个返回 486。总额仍为 36,000,000 B/s，单用户和全局数量配额仍为 8 和 32。该测试验证分配容量，实际吞吐还取决于线路及已有分配。

已有 IPv4 部署仅增加第二个 STUN 时，在本机生成一行无密钥的 [CrossDesk 环境变量](https://github.com/kunkundi/crossdesk-server/blob/v1.1.54/src/admin/runtime_settings.cpp)。先备份 `/etc/irisdesk/crossdesk.env` 并确认数据库没有覆盖 `ice_servers`，在维护窗口仅添加或替换对应一行，保留权限和凭据，重启 `iris-signal`。此操作会中断信令。回滚时恢复原文件并再次重启信令。原有定制 ICE 列表需手动合并。

```sh
python3 -I deploy/configure.py print-ice "$PUBLIC_IP" "$LOCAL_IP" --stun2 "$SECOND_STUN"
```

## 验收和维护

仓库内可执行 `python3 -B deploy/test_configure.py`，离线检查配置、安全限制及 IPv4 兼容性。部署后在服务器运行以下检查。

```sh
sudo /opt/irisdesk/acme/bin/python -BI /opt/irisdesk/bin/check.py
sudo /opt/irisdesk/acme/bin/python -BI /opt/irisdesk/bin/check-turn.py
systemctl is-active iris-edge iris-presence iris-signal iris-turn iris-renew.timer
systemctl list-timers iris-renew.timer
sudo /opt/irisdesk/acme/bin/certbot renew --dry-run --no-random-sleep-on-renew \
  --cert-name irisdesk --config-dir /etc/irisdesk/acme \
  --work-dir /var/lib/irisdesk/acme --logs-dir /var/log/irisdesk/acme
```

第一个脚本连接本机网卡，同时校验公网 IP 证书、拒绝未授权路径，执行一次临时信令登录、两个临时设备的互认和消息转发，并检查 STUN 与匿名 TURN 拒绝。第二个脚本签发两组仅 60 秒的测试凭据，检查 UDP 和 TCP 分配、双向数据包及本机未分配端口拒绝。检查脚本不会打印 URL、签名或临时口令。

双栈部署逐一检查两种地址族。这些测试不经过云侧入站规则，也不会联系第二个 STUN。还需从外网的两个受信客户端验证连接、首帧确认、关闭重连及强制 TURN。若服务器内检查正常而外部失败，优先核对公网映射、云安全组和客户端网络出口。不要关闭 TLS 验证。

[续期定时器](systemd/iris-renew.timer)只在实际换证成功时通过部署钩子重启网关，现有连接会断开。通过 `sudo openssl x509 -noout -enddate -in /etc/irisdesk/acme/live/irisdesk/cert.pem` 检查到期时间。若到期前两天仍未更新，立即检查 `iris-renew.service` 和 HTTP-01 可达性。ACME 日志仅供管理员本机查阅。私有 CA 签发的内部证书有效期约十年，应在到期前同步更新信令证书和网关信任文件。

## 更新和回滚

升级前停止这组服务，保留机密配置、密钥和数据的带权限备份。以下命令只停止 IrisDesk 服务和按需套接字，保留所有文件。

```sh
sudo systemctl disable --now iris-renew.timer iris-edge.service
sudo systemctl disable --now iris-socket@signal.socket iris-socket@presence.socket
sudo systemctl stop iris-socket@signal.service iris-socket@presence.service
sudo systemctl disable --now iris-presence.service iris-signal.service iris-turn.service
```

备份 `/etc/irisdesk`、`/var/lib/irisdesk`、`/var/lib/crossdesk`、`/opt/irisdesk`、`/var/log/crossdesk` 及 `/etc/systemd/system/iris-*`，仅放在受保护的位置。首次安装若要撤回，到这里即可保持服务离线。升级时只替换已核验的目标二进制和对应单元，避免重新生成生产密钥。失败时恢复原版本、数据库与权限，检查公网证书尚未过期，再执行以下命令。

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now iris-signal.service iris-presence.service iris-turn.service
sudo systemctl enable --now iris-socket@signal.socket iris-socket@presence.socket
sudo systemctl enable --now iris-edge.service iris-renew.timer
```

重新运行两项验收。若接入地址泄露，先停网关，使用系统随机数在服务器生成新的 32 字节十六进制路径，同时替换 `/etc/irisdesk/endpoint`、`/etc/irisdesk/endpoint-v6`（如有）与 `/etc/irisdesk/Caddyfile` 中的旧值，保持 0600 权限，再重启网关并逐台更新设备。若 TURN 共享密钥也泄露，需要同步轮换 `crossdesk.env` 和 `turnserver.conf` 中的共享值，重启信令与 TURN 服务。
