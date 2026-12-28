# 已有 IPv4 服务增加 IPv6 入口

适用于已经按[部署说明](README.md)安装的单机 IPv4 服务，原网关、信令、目录和 IPv4 TURN 保持运行。新安装可以直接使用原安装器的 `--ipv6`。并行方式保留现有 IPv4 地址、私密路径、证书、WSS 连接和设备目录。

## 连接方式

- IPv6 WSS 入口使用单独的 Caddy 进程和 IPv6 证书，私密地址保存在服务器的 `/etc/irisdesk/endpoint-v6`。请勿把入口写进命令参数、工单或代码仓库。
- 两个入口通过同一组本机 Unix 套接字接入同一个目录和 CrossDesk 服务。IPv4 客户端继续收到原有 IPv4 ICE 配置。**通过 IPv6 WSS 登录的客户端才会得到新增的 IPv6 TURN 候选**，同时保留 IPv4 候选。能在同一目录中看到设备不意味着两端一定有共同可用的媒体地址族。
- 现有客户端把完整的服务地址作为配对边界。请保留已配对设备的原地址，更换地址可能清除免确认授权。用独立测试配置体验新入口。此部署没有改客户端自动发现和入口切换策略。
- `iris-ice6` 只处理本机 Unix 套接字。它用现有内部 CA 验证 CrossDesk，仅扩展两种服务端入会消息里与本机 IPv4 地址完全匹配、尚未到期的标准授权。凭证保留在原组内，无需在桥接进程保存 TURN 共享密钥。自定义、多服务器、只有 STUN 或已经支持双栈的配置原样转发。目录不经过桥接。待原信令服务在维护窗口原生下发双栈列表后，先用 `--ice --ice-source v4` 核验，再安排撤掉兼容层。
- `iris-turn6` 使用同一密钥和独立的随机 nonce 密钥，只允许 IPv6 分配。最多 8 个分配，单用户最多 4 个，单分配上限 1,500,000 B/s，总预留上限 12,000,000 B/s。IPv4 的配额保持原样。两个实例共享云主机带宽，部署前核对套餐容量。
- 由 [Certbot](https://letsencrypt.org/2026/03/11/shorter-certs-certbot) 把 IPv6 单独签发为 `irisdesk-v6`。IPv6 的续期任务与 IPv4 错峰，每 6 小时检查一次，检测到证书不一致才要求新 Caddy [重新读取配置](https://caddyserver.com/docs/command-line#signals)，随后用 TLS 验证实际提供的证书。已建立的 WebSocket 在重载时保留最长 24 小时。

## 预检、签发与安装

并行安装器要求原信令使用默认的 IPv4 ICE 列表。如果已有第二个 STUN 或自定义 `CROSSDESK_ICE_SERVERS`，预检会退出，保留原列表。已有安装须包含打过本机端口保护补丁的 coturn、Certbot 及其测试和正式账户。主机需有唯一静态全球单播 IPv6、默认路由和一致的服务器时钟。预检会绑定空闲端口后立即释放。请用受信的 root 专用部署目录，传入同一版本的整个 deploy 目录及制品包里的 websockets 纯 Python wheel。脚本会核对 wheel 摘要并打包，不需要开放 ACME 环境的权限。

```bash
sudo ./deploy/install-parallel6.sh check "$PUBLIC_IP" "$LOCAL_IP" "$GLOBAL_IPV6" "$WHEEL"
```

经授权后，在[云防火墙](https://cloud.tencent.com/document/product/1207/44577)只为 IPv6 保留 ICMPv6、TCP 443，新增 TCP 80、TCP/UDP 3478 和 UDP 50000–50199。TCP 80 只在 HTTP-01 验证期间监听，续期仍需要这条规则。请勿修改已有 IPv4 规则。签发会将 IPv6 地址写入公开证书日志。

```bash
sudo ./deploy/install-parallel6.sh issue "$PUBLIC_IP" "$LOCAL_IP" "$GLOBAL_IPV6" "$WHEEL"
sudo ./deploy/install-parallel6.sh install "$PUBLIC_IP" "$LOCAL_IP" "$GLOBAL_IPV6" "$WHEEL"
```

`issue` 先在测试环境验证，再正式签发。已有同名证书时不重复签发。`install` 只用于首次增加并行入口，遇到同名服务或配置会退出。安装先验收新 TURN，再检查双入口 WSS、跨族目录消息、临时入会授权和原服务进程。若检查失败，安装器会尝试停止新服务并撤销它创建的文件，保留已签发的证书。检查失败原因及可能残留的 `/run/iris-tls6` 后再重试。脚本不会修改云规则。

## 验收与停用

```bash
sudo /opt/irisdesk/acme/bin/python -BI /opt/irisdesk/parallel6/check-parallel6.py
sudo /opt/irisdesk/acme/bin/python -BI /opt/irisdesk/parallel6/check-parallel6.py --ice --ice-source v6
sudo /opt/irisdesk/acme/bin/python -BI /opt/irisdesk/parallel6/check-parallel6.py --ice --ice-source mixed
sudo systemctl list-timers iris-renew6.timer
```

`--ice` 默认检查新增 IPv6 入口，使用一次性临时主机和访客，测试记录按原离线策略回收。使用 `--ice-source v6` 时，检查脚本还会用本次入会的两组临时凭证完成 UDP 与 TCP 分配、双向传包并释放资源。主机自测无法覆盖云端入站规则。还需在真实外部 IPv6 网络分别验证 WSS 登录、强制 TURN UDP 和 TCP 下的首帧及键鼠操作。

若需撤回，先移走使用新入口的会话。以下命令会中断 IPv6 会话。旧 IPv4 服务和已有证书保留。

```bash
sudo systemctl disable --now iris-renew6.timer iris-edge6.service iris-turn6.service
sudo systemctl stop iris-renew6.service iris-ice6.service
sudo /opt/irisdesk/acme/bin/python -BI /opt/irisdesk/bin/check.py
```

随后按变更记录单独撤回本次新增的 IPv6 云防火墙规则。如果停用期间证书已过期，重新启用前须先恢复 HTTP-01 可达性并成功续期。
