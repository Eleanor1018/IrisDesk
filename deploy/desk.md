# 在现有双栈部署上增加设备号入口

适用于已运行[并行 IPv6 入口](parallel6.md)的 Ubuntu 26.04 amd64 主机。客户端通过 `wss://公网IPv4:8443/desk-v1` 登录。网关仅监听指定本机 IPv4 的 TCP 8443。目录经 `/run/irisdesk/presence.sock`，信令经 `/run/iris-ice6/signal.sock`，由原有桥接服务为符合条件的入会授权补充 IPv6 TURN 候选。设备仍需要能访问 IPv4 登录入口。

安装器不会改动防火墙、原有 443 入口、TURN 配置、证书、签发任务、原服务单元或凭据。新服务独立使用 `/opt/irisdesk/desk`、`/etc/iris-desk` 和 `/var/lib/iris-desk`。为兼容两个权限为 0600 的 Unix 套接字，进程沿用 `iris-edge` 账户。它和原网关共享 Unix 身份，请把该账户下的进程视为同一信任边界。

## 准备和安装

运行中的 systemd 须为 257 或更新版本，以支持 [PrivatePIDs](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html#PrivatePIDs=)。该设置还依赖内核的 PID 命名空间支持。安装器会检查运行中的管理器版本。单元另有限制地址族、端口绑定及凭据目录访问的规则。

在受信的 root 专用暂存目录放入同版本的 `deploy` 目录，以及[制品包](artifacts.sh)的 `wheels` 目录。只需 pip、websockets、cryptography、cffi 和 pycparser 共五个 wheel。使用 Python 3.14 对应的 Linux x86_64 版本。安装器按固定 SHA-256 校验每个文件，离线建立独立虚拟环境。它不会调用 Certbot 的 Python 或在线下载依赖。

设 `PUBLIC_IP` 为证书中的公网 IPv4，`LOCAL_IP` 为主机网卡上的 IPv4，`WHEELS` 为上述 wheel 目录。先预检再安装。预检会短暂绑定空闲的 8443，验证证书链、公网 IP、私钥、上游进程、套接字访问权限，并在临时目录试装依赖。

```bash
sudo /usr/bin/python3 -BI deploy/install-desk.py check "$PUBLIC_IP" "$LOCAL_IP" "$WHEELS"
sudo /usr/bin/python3 -BI deploy/install-desk.py install "$PUBLIC_IP" "$LOCAL_IP" "$WHEELS"
```

`install` 只用于首次安装。遇到同名目录、服务或端口占用会退出。启动前失败会撤回新建文件。尝试启动后如果验收失败，安装器会停用新网关和独立定时器，保留代码、单元、主密钥与设备数据库，便于排查和恢复。故障排查先看三个新单元的状态。网关默认关闭标准输出和错误日志，避免记录凭据和设备路径。

## 验收与开放范围

```bash
sudo /usr/bin/python3 -BI /opt/irisdesk/desk/install-desk.py verify
sudo systemctl list-timers iris-desk-cert.timer
sudo systemctl status iris-desk.service iris-desk-cert.timer
```

验收通过本机地址访问 8443，以公网 IP 验证 TLS，比较实际提供的叶证书，确认根路径和未知的信令、目录路径均返回 404，再验证登录挑战。无需回流 NAT，不会注册测试设备。安装和验收还会比对原有进程号和激活时间。

在有授权的情况下，仅为需要的 IPv4 来源开放 TCP 8443。保持 IPv6、UDP 和其他端口的规则不变。默认允许持有新密钥对的客户端注册设备，设备上限为 32。如要限制使用者，优先在受限来源范围内完成所需设备的注册，随后关闭新注册。公网可达性和真实媒体连接需要从外网实际登录，并分别验证直连及强制 TURN。

## 设备互认和容量

- 首次注册和旧版未互认的设备都没有长期信令权限。设备须用本机密钥签名登录目录。短码匹配并发起呼叫后，双方有 90 秒可以建立临时信令连接，已建立的连接可等待至呼叫发起后的第 360 秒。
- 双方须在发起呼叫后 360 秒内，在各自同一登录会话中完成互认，并提供非空的应答，才会保留长期信令权限。支持回执的网关在双方确认并完成写入后，向请求回执的主控端返回同一次呼叫的确认。拒绝或断线会取消本次待确认的授权。一个人也可以控制两台设备完成互认，仍需管理注册和防火墙来源。
- 信令连接上限为每设备 2 条、每来源 6 条、全局 12 条。目录连接上限为每设备 2 条、每来源 16 条、全局 32 条。注册上限为每来源每小时 4 台、全局每小时 16 台。

## 证书和设备管理

原 `iris-renew.timer` 负责 IPv4 证书签发。新服务启动时由 systemd 的 `LoadCredential` 读取 `/etc/irisdesk/acme/live/irisdesk` 下的证书链与私钥。独立的 `iris-desk-cert.timer` 每 15 分钟检查一次。通过链、地址、私钥和有效期检查后，仅在服务的叶证书与当前证书不一致时执行 `try-restart iris-desk.service`，并再次验证实际提供的证书。此时新网关上的 WebSocket 会断开，客户端需要重新连接。已停用的服务保持停用。可手动执行一次相同检查。

```bash
sudo systemctl start iris-desk-cert.service
```

`/etc/iris-desk/master.hex` 是本机生成的独立主密钥，`/var/lib/iris-desk/devices.db` 保存设备身份和编号。请将两者配套加密备份，备份数据库时使用 SQLite 在线备份或停用新网关后复制。不要把主密钥、数据库或设备专属路径写入命令行、聊天记录和版本库。

用 `sudoedit /etc/iris-desk/bind.env` 将 `IRIS_DESK_NO_REGISTER=0` 改为 `IRIS_DESK_NO_REGISTER=1`，在维护窗口执行 `sudo systemctl restart iris-desk.service` 可停止新注册。已有设备仍可登录。

管理员请始终以 **iris-edge 身份** 执行设备管理命令，让 SQLite 的临时文件保持正确归属。将 `NUMBER` 设为九位设备号，执行下列命令可单独撤销该设备的访问权，保留公钥和编号并释放一个名额。用 `--unban` 在有空额时恢复登录，或用 `--rotate` 单独作废旧路径。操作无需重启服务，解禁后旧路径仍然无效。

```bash
sudo -u iris-edge /opt/irisdesk/desk/venv/bin/python -BI /opt/irisdesk/desk/desk_gateway.py --ban "$NUMBER"
```

## 升级网关代码

仅用于依赖、服务单元及桥接接口均兼容的更新。把审核过的同版本 `deploy/install-desk.py` 和 `deploy/desk_gateway.py` 放入由 root 控制的暂存目录，两个文件均须为 root 所有的普通文件，组和其他用户不可写。先用 SQLite 在线备份保存设备库，安排维护窗口并让客户端断开，防止检查与重启之间出现新连接。

```bash
sudo /usr/bin/python3 -BI deploy/install-desk.py upgrade
```

升级会检查源文件语法，用已安装的虚拟环境、桥接模块和 `iris-edge` 身份试运行网关的 `--help`，再逐个原子替换这两个文件。安装器保留原单元、独立虚拟环境、桥接代码、配置、主密钥和设备记录。若旧库没有 `paired` 字段，新版网关会在启动时新增这一列，已有设备默认尚未完成互认。

安装器在开始升级和准备重启时检查 IPv4 TCP 8443。检测到已建立或握手中的连接会退出，避免自动中断正在使用的设备。只有网关代码变化时才重启这一服务。若验收失败，安装器恢复旧代码，在确认没有连接后重启并复核旧版本。若此时已有新连接，则仅还原磁盘文件，待会话结束后再由管理员重启和验收。代码回滚保留新增的数据库字段。证书续签、显式停用和手动重启仍可能中断连接。

若网关与检查定时器已通过 `rollback` 停用，只有明确执行 `upgrade --resume` 才会在升级时恢复运行和开机自启。该模式验收失败会恢复旧代码并再次停用。升级及恢复都会检查主密钥、配置和数据库是否存在，防止丢失原设备记录后创建空库。

## 回滚和恢复

回滚会中断此入口的会话。它只停用新增网关与证书检查任务，保留本机安装文件、主密钥和注册记录。单独撤回本次添加的 TCP 8443 防火墙规则。

```bash
sudo /usr/bin/python3 -BI /opt/irisdesk/desk/install-desk.py rollback
```

处理故障后，使用 `resume` 恢复已停用的版本。它先启动并验收，再恢复开机自启。通过后单独恢复所需的防火墙规则。不要重新生成主密钥或重复执行首次安装。

```bash
sudo /usr/bin/python3 -BI /opt/irisdesk/desk/install-desk.py resume
```

## 0.3.17 可选双栈网关和 TURN/TLS

默认安装仍由原有 IPv4 的 8443 服务接入。以下方案用于有独立地址或空闲 443 的自托管网关。已有 Caddy、IPv6 入口或其他程序占用相同地址和端口时，保留原监听。安装器的自动核验、升级和续期检查仍面向默认 8443 服务。自定义监听器需要单独管理证书、健康检查和维护窗口。

### 共用设备注册表

一个网关进程同时接收两个地址上的 WSS，请用同一份证书覆盖所有入口使用的名称或 IP。不要启动两个共用数据库的进程，在线会话与待审批消息保存在单个进程中。为 `desk_gateway.py` 提供原来的证书、私钥、设备主密钥、SQLite 路径和受保护的 Unix 上游套接字，再增加以下参数。

| 参数 | 作用 |
| --- | --- |
| `--bind` | 本机实际监听的 IPv4 地址，也支持单独监听 IPv6 |
| `--bind6` | 同时监听的 IPv6 地址，只能配合 IPv4 的 `--bind` |
| `--port` | 两个入口使用同一端口 |
| `--turn-tls-public` | 可选，逗号分隔的公网 IP 字面量，每个地址族最多一个。仅限端口 443 和明确的本地监听 IP，省略时不转发 TURN |

也可设置 `IRIS_DESK_BIND6`、`IRIS_DESK_TURN_TLS_PUBLIC`。现有 systemd 单元把 IPv4 地址和 8443 写在命令行中，并禁用 IPv6 和低端口绑定。独立实例需仅允许实际使用的地址族和端口，使用低端口时仅授予绑定低端口所需权限，保留进程隔离与凭据访问限制。不要将设备数据库、主密钥和私有路径作为公开配置。

同时有 A 与 AAAA 记录时，设备号和目录客户端保留系统首选地址族，交错尝试备选地址。首个有效挑战胜出后才发送一次签名登录。TLS 使用原域名校验。IPv6 的来源限速按 /64 统计，目录上游仍接收真实来源地址。DNS 接入可使用双栈 WSS 和普通中继。当前桌面的同端口 TURN/TLS 限定为 WSS 的数字 IP，域名入口不会把临时凭据转发给解析出的任意地址。

### 启用前检查

- 在隔离环境确认同一 IP 的 TURN/TCP 3478 可用，使用服务端签发的短期凭据、原有配额、对端 ACL 和受限 UDP 中继端口。为每个启用的地址族部署相应的 coturn。网关只会向本机对应监听 IP 的 3478 发起连接，客户端无法选择上游。
- 给独立监听 IP 配置有效的 IP SAN 证书。启用 443 后，HTTP/1.1 和无 ALPN 的连接仍走 WSS。只有协商 `stun.turn` 并以 TURN Allocate 开始的连接才进入中继。网关不代替 coturn 验证分配权限。coturn 看到的 TCP 来源是网关本机，按公网来源限速需要在网关入口执行。
- 桌面登录声明支持协商后，网关仅在原有短期 ICE 授权已包含匹配的 TURN/TCP 3478 时添加同 IP 的 TLS 候选。原有直连与中继候选继续保留。中继真实传输协议以会话诊断为准。关闭该选项后新登录不再获得 TLS 候选。
- 禁止把测试 CA 加入系统信任库。执行 `python3 -B -m unittest deploy.test_desk_gateway deploy.test_desk_tls deploy.test_install_desk`。安装[隔离中继测试](../tests/turn-tls/README.md)的依赖以及设备网关使用的 cryptography 后，运行 `python3 -B tests/turn-tls/verify_gateway.py`。该流程使用随机回环端口、临时证书和两份短期授权。
