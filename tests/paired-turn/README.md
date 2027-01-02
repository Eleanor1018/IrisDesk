# 首次共享与已配对设备的 TURN 断线恢复验收

本机运行两个临时客户端、IrisDesk 在线目录、CrossDesk 信令和 Pion TURN/TCP。默认测试从已配对状态开始，两个身份预先互存到独立的内存数据库。会话建立并完成首帧确认后，夹具关闭本次测试已经建立的中继 TCP 连接，保留监听端口与信令，等待双方自行恢复。全程使用真实 MiniRTC，不改动心跳、超时或重连状态。

`--require-tiles` 只用于健康回环的文字测试。它要求主控端在没有新解码帧的轮次实际呈现精修画面。只达到原分辨率或高对比度不能通过。

可加 `--ipv6-wss` 让两端通过 `[::1]` 建立信令及目录连接，证书同时包含两种回环地址。例如 `python3 tests/paired-turn/verify.py --ipv6-wss --slow-turn --handover drop` 可检查断线后能否重新登录和出画。测试中继仍使用 IPv4，公网 IPv6 媒体需要另行验收。

## 准备

已在 Apple Silicon macOS 上实测。Linux 需另行实机验证。使用匹配源码的 IrisDesk 仓库、Rust、Python 3.10+ 和 OpenSSL 3。首次构建原生库及测试服务还需要项目构建工具、Xmake 和 Go 1.24+，详见仓库的 `scripts/wss/README.md`。

若尚未构建，在 IrisDesk 仓库根目录执行以下准备命令。此步骤可能下载依赖。

```sh
python3 scripts/native.py
python3 scripts/wss/build.py --turn
cargo fetch --locked
cargo fetch --locked --manifest-path server/Cargo.toml
```

## 运行

在 IrisDesk 仓库根目录执行。也可以用 `--repo` 指向其他检出目录。

```sh
python3 tests/paired-turn/verify.py
```

## 自动选路回环

使用 Python 3.11+ 和 websockets 15+，按上文准备本机服务。两端都采用自动模式，每次启动独立的测试身份和临时 TLS 信令。

```sh
python3 -B tests/paired-turn/parallel.py --target-dir ./target/parallel
python3 -B tests/paired-turn/parallel.py --target-dir ./target/parallel --dual-stack
python3 -B tests/paired-turn/parallel.py --target-dir ./target/parallel --fallback
```

- 默认测试在交付首次 Offer 前等待发起端的 STUN Binding 和 TURN/UDP Allocate。测试端点不回复，两端仍要通过直连解码首帧。
- `--dual-stack` 额外监听 IPv6 回环，要求收到 Answer 前 IPv4、IPv6 两个中继都已收到分配请求。需要本机支持 `::1`，不能替代公网 IPv6 直连测试。
- `--fallback` 将测试信令中的主机候选指向一个静默的回环 UDP 端口。必须实际收到直连探测，双方仍须在第一次呼叫中自动选到 TURN/TCP，并收到真实解码帧。

## 零配置短码验收

从空的服务配置和 SQLite 地址簿启动两个合成桌面，调用桌面应用的 `desk::reconfigure` 和 `configure_desk`。登录前尝试拨号须提示稍后重试。两端分别取得自己的设备号和专属连接地址。主控端启动时暂停临时协助，必须能主动连接且不发布验证码，随后开启临时协助验证反向连接。测试依次检查错误码拒绝、首次批准控制、停止后旧码失效、反向短码仅观看，以及从设备列表再次拨号。三次会话都必须核对双方确认码、重新审批、解码画面并干净停止。只有获准控制的轮次可以接收合成键鼠和中文输入。首次展示之前，地址簿必须为空。

### 本机回环

按上文准备本地服务和原生库。使用装有网关依赖 `websockets`、`cryptography` 的 Python 3.11+ 环境。可参考 [部署用版本](../../deploy/acme-requirements.txt)。

```sh
python3 -B tests/paired-turn/desk.py --loopback --target-dir ./target/desk-loop
```

本机会启动真实的 TLS 网关、Unix 套接字转发、在线目录、CrossDesk 和 TURN/TCP。网关使用内存数据库，最后检查两个设备都已完成相互配对。临时 CA 只供本次构建的测试客户端使用。此模式强制两端走本机中继，忽略外部部署地址和持久测试身份。

用以下两条命令验证从设备号首次配对、列表重拨到换网恢复的完整路径。仅 `--loopback` 支持注入故障。

```sh
python3 -B tests/paired-turn/desk.py --loopback --handover drop --target-dir ./target/desk-loop
python3 -B tests/paired-turn/desk.py --loopback --handover stall --target-dir ./target/desk-loop
```

互记成功后，测试关闭两个客户端，再用原测试密钥和本地资料重新打开，核对设备号和在线列表。重拨获准控制并收到输入后，夹具同时中断设备号网关、信令、目录和中继，四秒后放行新连接。`drop` 立即断开旧连接，`stall` 让旧连接持续丢弃数据。双方必须释放原来的采集和输入，在同一呼叫中重新核对并审批，无需重新输入验证码。恢复时只批准观看，必须重新显示首帧、保持原设备号和配对记录，且不得接受上一轮的控制权限。停止后两台设备应能继续发布验证码。最后在共享端授予测试设备免确认控制再移除它，检查权限和在线状态消失、列表重拨失败。测试只影响回环代理，不改系统网络。

### 指定部署

只在有权测试的独立部署上使用 `--live`。它会注册两台测试设备并发起三次会话，消耗注册和中继配额。先将环境变量 `IRISDESK_DESK_ORIGIN` 设为公开的 `wss://主机:端口`，不含路径、令牌或查询参数。该地址在构建时写入测试程序，连接使用系统证书验证。

```sh
export IRIS_DESK_TEST_DIR="$(mktemp -d)"
python3 -B tests/paired-turn/desk.py --build-only --target-dir ./target/desk-live
python3 -B tests/paired-turn/desk.py --live --no-build --target-dir ./target/desk-live
```

`--build-only` 只离线编译。省略 `--no-build` 可在运行前重建。默认由双方自动选路，添加 `--mode relay` 可强制双方走中继。更换地址、路由模式或源码后需要重建。回环与指定部署应使用不同的构建目录。

重复运行时沿用同一个 `IRIS_DESK_TEST_DIR`。这个当前用户独占的目录（权限 `0700`）只保留 `iris-desk-test-seeds.bin` 中的两份随机测试密钥种子。种子通过标准输入传入，每次仍从空地址簿开始。未指定该变量时，每次运行都会生成新身份。结束后可删除专用种子文件和空目录，服务端的测试注册需另行管理。脚本只转述预定义的测试阶段及链路类型，不输出应用日志、地址、设备号、验证码和邀请。

## 点击到解码画面的延迟

```sh
python3 -B tests/paired-turn/verify.py --interaction-latency
python3 -B tests/paired-turn/verify.py --interaction-latency --slow-turn
```

两端使用流畅模式并强制 TURN/TCP。测试源以 60 Hz 节奏生成 960 × 540 的移动画面。首帧和控制权限确认后，主控向窗口事件队列发送合成点击，被控输入替身收到按下事件后，在后续采集帧绘制互补亮度条码。条码包含点击序号、采集帧序号和校验字节。主控在 `View::tick` 收到匹配的真实解码像素才算完成。每次只保留一个未完成的点击，4 秒内未匹配即失败。此场景单独运行，不触发断线。

同一进程的单调时钟记录各阶段。预热 4 次，再测 40 次。`LATENCY` 分别输出各列的 p50 和 p95，单位为毫秒。

| 字段 | 计时区间 |
| --- | --- |
| `input` | 主控点击入队到被控输入替身应用 |
| `capture` | 应用到首次采集含该点击的画面 |
| `skipped` | 首次采集到主控最先识别出的那一帧的采集时刻 |
| `video` | 该帧采集完成到主控识别，包含编码、中继、解码和窗口取帧 |
| `total` | 主控点击入队到匹配画面到达，按每次操作直接计时 |

慢中继给两个下行方向各加入 290 毫秒延迟，检查 `input` 和 `video` 的中位数各至少达到 280 毫秒。各列独立排序，分位数不能直接相加。计时从事件进入主控队列开始，未覆盖真实窗口轮询（空闲时等待上限为 6 毫秒）和主线程调度。结果覆盖本机回环，不采集真实输入，不包含系统注入、真实应用绘制、屏幕采集及显示器刷新。

## 手机主控回环

```sh
python3 tests/paired-turn/verify.py --mobile
```

测试程序直接调用 Swift 和 JNI 共用的移动端接口。空目录通过一次性共享码建立仅观看会话，核对六位码和首帧后双方记录公钥。随后由测试主机明确允许该身份控制，手机从在线列表拨号，不再提供共享码。两端均强制中继。夹具切断本次测试中的信令、目录和 TURN，恢复后要求手机重新显示首帧，检查旧画面确认和旧文字事件均被拒绝，新输入只到达一次。屏幕、触控、密钥保存均使用测试替身，网络和媒体使用真实本机回环。

### 手机设备 ID 与验证码

使用上文短码验收的 Python 依赖。这条命令只能在本机运行，不接入公网服务。

```sh
python3 -B tests/paired-turn/desk.py --loopback --mobile --target-dir ./target/desk-loop
```

合成桌面生成九位设备 ID 和十位验证码。手机通过移动端 C 接口输入完整 `IRIS1-` 连接信息。先检查匿名请求和错误码被拒绝，再核对双方六位码，批准仅观看。收到首帧确认前不能读取手机的专属连接地址，确认后也不能发送输入。电脑结束会话后，手机应显示对方已结束，旧验证码不能重用。

已配对手机在独立进程中呼叫，异常退出后用原身份重拨。电脑再次批准控制后，测试检查移动、点击、滚轮、按键、中文和长文本的顺序与释放，再撤销控制并验证手机回到仅观看。所有会话均要求经过 TURN，结束时网关必须记录双向配对。实际 iPhone 和 iPad 的触控、渲染与系统授权需另外验证。

macOS 可以另外验证慢审批。请先用当前源码重建测试中继，旧版中继会在三分钟时退出。

```sh
python3 scripts/wss/build.py --turn
python3 -B tests/paired-turn/desk.py --loopback --mobile --slow-approval --target-dir ./target/desk-loop
```

首次连接等待 105 秒再批准观看，模拟系统录屏授权再延迟 78 秒。等待时不允许确认首帧或发送输入。随后正常出画并验证配对落库。只有该选项会延长回环中继的凭据、分配和进程寿命，应用使用正常计时。

## 首次共享

```sh
python3 tests/paired-turn/verify.py --first-share
python3 tests/paired-turn/verify.py --first-share --slow-turn
```

两台临时设备各自启用身份与在线目录，从空数据库开始。回环代理要求信令和在线目录都使用同一随机私有路径。共享端选择服务别名，主控端只输入一次性邀请码，后端负责选择默认服务。双方核对后首次允许控制，夹具在解码后暂停展示，检查此时双方都没有联系人。首帧展示并确认后，两端应互相显示为在线，权限均为每次询问。断开后从设备列表再次拨号，必须重新确认。第二次只允许观看，验证没有新增键鼠输入，数据库也没有私有路径或邀请码。

再从设备列表申请剪贴板，先拒绝同步并继续观看，再重新申请、单独授权并双向传输 16 KiB 测试文本。夹具切断本次 TURN 连接，检查重连时旧授权失效，恢复画面后同步仍关闭。免确认设备收到请求也不会开启剪贴板。

切换显示器时，夹具分别暂停新屏幕采集和主控端首帧确认。两段等待期间，共享端申请打开系统对话框都应立即返回“正在切换屏幕，请稍后重试”。确认新画面后再申请应成功，后续双向文件传输也应完成。

在同一通话中追加并移除一台未共享的合成显示器，检查两次列表更新都使旧切屏确认失效。随后把正在共享的副屏从 640 × 480 调整到 960 × 640，依次模拟暂时找不到原屏、枚举列表尚未更新、首帧前再次变更尺寸。每次重新打开前都检查旧采集已释放。主机须丢弃旧布局的输入，再绑定同一输出。对端通过真实 MiniRTC 解码并展示新比例后才恢复操作。夹具不更改系统显示器设置。实机验收时还需拔掉当前共享屏，确认共享停止且主屏内容始终未出现在对端。

夹具还会模拟免确认时采集启动超过 2 秒、剪贴板写入失败以及手动和设备列表呼叫被拒绝。检查慢启动和写入失败时仍能传输画面、双方均可主动结束会话并看到正确提示、拒绝后不启动采集。系统采集、输入和剪贴板由测试替身提供。

在剪贴板写入失败但串流仍正常的手动会话中，夹具会将下一次读取阻塞至少 3 秒。共享方在读取期间撤销剪贴板权限。双方必须在读取返回前完成撤权，主控端在读取期间和返回后都必须继续解码新帧，迟到的测试文本不得写入对端剪贴板。

双向传输各使用 786539 字节的文件。传输进行中，主控发送一次按下、抬起和释放全部按键。夹具要求被控端按序收到这些事件，文件随后继续传输，最后逐字节校验。可加 `--slow-turn` 检查移动画面与文件共用高延迟中继时的响应。每个下行方向额外延迟 290 毫秒，未限定链路带宽。此场景可复用 `--target-dir`，不叠加额外断网选项。

## 静态文字清晰度

```sh
python3 tests/paired-turn/verify.py --static-text
python3 tests/paired-turn/verify.py --static-text 2560x1600
python3 tests/paired-turn/verify.py --static-text 2940x1912
python3 tests/paired-turn/verify.py --static-text 2940x1912 --require-tiles
python3 tests/paired-turn/verify.py --static-text --software-host
```

需要观察偶发失败时，用同一份测试程序串行跑 20 次。

```sh
python3 -B tests/paired-turn/verify.py --static-text 2940x1912 --require-tiles --runs 20 --target-dir ./target/paired-turn
```

`--runs` 默认为 1。多轮只编译一次，每轮重新创建临时目录、证书、设备身份、客户端进程、信令、目录和中继。客户端只在当前进程通过 `SSL_CERT_FILE` 加载本轮测试 CA，不修改系统信任库。会话断言失败或超时后继续下一轮，最终 `SUMMARY` 列出失败的轮次，任何一轮失败都会使脚本非零退出。构建、服务启动等夹具故障会直接终止测试。

可加 `--text-delay-ms 45` 为每个 TURN 下行方向独立增加 45 毫秒排队时间。它只延迟测试代理传递的数据，不修改系统网络，不限速，也不模拟丢包。原有分辨率、对比度、补块和断线恢复断言保持不变。

按 `RUN` 分隔各轮，查看 `DETAIL` 记录的尺寸变化和首次达到原尺寸时的对比度。等待失败的诊断包含双方状态和尺寸、首帧确认次数 `presented`，以及仅在 `--require-tiles` 模式下记录的精修呈现标志 `repaired`。错误只报告预定义类别，不打印原始会话消息。

两端强制走本机 TURN/TCP。共享端仅采集一次合成笔画图，默认 1920 × 1080，后续使用生产补帧策略。切断中继后还须释放旧输入、重新授权、恢复出画并接收新输入。

- Mac 硬件组必须从共享端统计中读到 `VideoToolbox (H.264 HW)`。这个标识仅在标准码率控制的 H.264 会话要求硬件加速并成功创建后设置。其他编码器回退仍可用于实际连接，但不能通过硬件组验收。
- `--software-host` 只关闭临时共享端数据库里的硬件加速。Mac 对照组应显示 OpenH264。素材、主控端与清晰度门槛不变。
- 记录解码尺寸和单像素笔画亮度差。原图亮度差为 165。达标需要恢复原尺寸、亮度差至少 120、一秒后仍有达标新帧，并观察满两秒。期间只要分辨率回退或笔画对比度不足，就重新计时。

该用例测量本机编码、中继与解码，不含真实桌面采集、显示缩放和公网带宽。请串行执行并记录首次达到清晰度目标的耗时。拥塞退让仍优先于分辨率。

## 滚动与停下后的文字清晰度

```sh
python3 tests/paired-turn/verify.py --scroll-text 2940x1912
```

可省略尺寸，默认 2940 × 1912，也可选 `2560x1600` 或 `1920x1080`。共享端按 30 帧每秒的节奏，在 4 秒内向上滚动 720 像素。主控端从解码画面左侧的深色标记测量位移，按原图尺寸换算。停止时只采集一次静态测试图，沿用静态用例的硬件编码、清晰度、断线恢复检查。

`SCROLL` 行报告可见位移 `displacement`、有效移动次数 `advances`、最长停顿 `max_gap` 和停止采集新画面到首次持续清晰的耗时 `stop_to_native`。在滚动的 4 秒内至少要观察到 540 像素位移和 20 次有效移动，最长停顿不得超过 1 秒。计时包括开始到首次看到标记以及最后一次移动到滚动结束。该检查用于发现明显卡顿，只覆盖本机健康 TURN 回环，无法衡量公网弱网表现。

## 故障恢复

以下附加用例在真实中继断开后，让测试副本中的一端在首次重连时报告一次网络故障。`host` 在发布邀请前失败，`viewer` 在加入前失败，`host-after-offer` 在邀请发出后立即失败，考验主控收到旧邀请与新轮次通知时的处理。双方必须在同一呼叫内协调下一轮 `Dial`，重新核验身份、授权、首帧和输入。

```sh
python3 tests/paired-turn/verify.py --fail-once host
python3 tests/paired-turn/verify.py --fail-once viewer
python3 tests/paired-turn/verify.py --fail-once host-after-offer
```

首次建连也有三个独立用例。`initial-host` 和 `initial-viewer` 在指定端开始 ICE 后模拟一次中断。`allocation` 在 TCP 层拒绝首轮所有 TURN 连接，直到客户端自行发起下一轮。该用例强制双方使用中继，不向 Rust 注入报错。三项都要求第一次出画前只启动一次采集，之后切断中继还要能再次恢复。

```sh
python3 tests/paired-turn/verify.py --fail-once initial-host --slow-turn
python3 tests/paired-turn/verify.py --fail-once initial-viewer --slow-turn
python3 tests/paired-turn/verify.py --fail-once allocation
```

## 自动化换网

两种模式都先确认有实际的 TURN、WSS 信令和在线目录连接，再将三类连接一起切断，模拟 4 秒无网络。`drop` 立即关闭旧套接字。`stall` 让旧连接继续接受写入但不再转发任何字节，模拟旧路由失效后 TCP 未及时报告断开的情况。恢复后只允许新连接通过。

```sh
python3 tests/paired-turn/verify.py --handover drop
python3 tests/paired-turn/verify.py --handover stall
```

可选的 `--replacement-source` 参数让测试代理在新连接上绑定另一个已存在的本机 IPv4 地址。测试会核对三类连接的实际源地址，目标始终为本机回环地址。不会切换网卡、加入 Wi-Fi 或修改路由。macOS 示例使用当前 Wi-Fi 接口的地址，若接口名称不同请相应替换。

```sh
python3 tests/paired-turn/verify.py --handover stall --replacement-source "$(ipconfig getifaddr en0)"
```

从触发中断到重新确认首帧的总时长包含断网、检测、释放旧资源、目录上线和重新协商。此测试覆盖服务端观察到的源地址变化，真实无线接入、DHCP、运营商 NAT 和跨设备时延仍需单独验收。

附加 `--slow-turn` 可以让测试副本中的两端都强制中继，并给每条中继下行增加 290 毫秒的固定延迟。这样一次往返至少需要 580 毫秒，可在高延迟下验证首次出画和换网后的重新协商。该选项可单独使用，也可和以上两种中断模式组合。

用 `--handover drop --stop-offline host` 或 `--handover drop --stop-offline viewer` 检查离线期间主动结束的情况。两端的旧输入和采集都退出且双方目录都离线后，指定的一端停止。重新上线后双方都必须退出原呼叫，总共只能有一次采集和一次首帧确认。

## 验证串流连续性

`directory` 只中断在线目录 4 秒，要求双方先看到目录离线，再恢复互见。信令和中继照常传输。`jitter` 将三类连接的流量丢弃 1.2 秒，保留原套接字并恢复转发。代理会核对故障期间确有数据被丢弃。

```sh
python3 tests/paired-turn/verify.py --handover directory
python3 tests/paired-turn/verify.py --handover jitter
```

这两种测试不更换源地址，不叠加其他故障。连续观察至少 9 秒，须保持同一场串流、一次采集、一次首帧确认、原键鼠权限和输入记录。主控应再次收到画面。随后撤权，双方都应退出。成功时输出 `PASS paired TURN stream continuity`。

验收使用 Cargo 离线构建，默认将源码副本、编译产物和证书放在临时目录。反复运行可用 `--target-dir ./target` 保留编译缓存。首次准备完成后，运行无需云服务、真实设备、辅助功能、真实键鼠输入、屏幕录制或系统信任库变更。

## 验收标准

1. 在线目录确认双方互见。主控用 `dial_peer` 拨号，强制 TURN。两端进入串流，主控解码出带移动色块的合成帧并确认显示。
2. 仅允许首帧确认后的 6 个操作，包含按键、中文、鼠标和释放事件。模拟输入只写入内存。剪贴板未授权，若尝试初始化则测试失败。
3. 中继确实断开且没有主动停止时，双方进入重连，旧采集和输入对象全部释放。双方沿 TURN 重新建立连接，再次确认画面与输入，身份一致且旧会话资源未复用。
4. 被控端将权限改为每次询问后，双方会话停止。Pion 报告实际转发数大于零，脚本以退出码 0 和对应测试的 `PASS` 消息结束。

## 范围

`verify.py` 在临时目录生成独立 Rust 包，读取仓库中的 `app/src/main.rs` 启动逻辑、`calls.rs`、`session.rs`、`devices.rs`、`crates/session` 和 `crates/directory`。它剥离 Tauri 命令标记与窗口入口，给密钥接口传入各自的模拟应用对象，让应用和共享会话共用添加了临时 CA 的目录客户端，保留主机名验证。媒体、协议及服务器直接使用仓库实现。源码接口变化时需同步检查替换锚点。

该验证覆盖回环环境中已配对的会话和真实中继断开。原生窗口呈现、系统采集与注入、不同物理设备、弱网、NAT 及公网路由需要单独验收。

## 可选的公网首帧测量

使用自己的独立部署和临时配对身份。每次运行 1 至 5 场串行会话，会占用服务器的连接和中继配额。先按上文构建桌面原生库。请在提示符下输入完整的 WSS 地址，或通过标准输入传递。地址不会回显。此测试沿用系统证书校验，不接受测试 CA 环境变量。

```sh
python3 tests/paired-turn/benchmark.py --mode auto --runs 5
python3 tests/paired-turn/benchmark.py --mode relay --runs 5
```

主控从发起拨号计时，直到收到并呈现合成画面。脚本打印双方实际选定的路径和成功样本的中位数。自动模式允许直连或中继，强制中继要求两端均选中 TURN。任一场失败时退出码非零。两端都运行在本机，使用测试显示器与内存输入，测量不包含实际屏幕刷新，不能代替两条家庭宽带的跨网实测。
