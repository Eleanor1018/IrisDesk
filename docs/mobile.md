# 移动端实现与验收

P7 让 iPhone、iPad 和 Android 设备连接现有桌面，先观看，再按授权操作。P8 让电脑观看用户主动分享的手机画面。P7 已有可构建的主控端，仍需真机验收。P8 尚未实现。Neon 负责原生界面与交互，沿用 IrisDesk 的视觉语言。CrossDesk 仅用于核对媒体接口。

## P7　手机主控桌面

当前工程包括 [SwiftUI 与 Metal](../mobile/ios/README.md)、[Kotlin 与 Compose Material 3](../mobile/android/README.md) 和 [Rust C ABI](../mobile/core/include/iris_mobile.h)。0.4.0 测试版支持前台查看已保存电脑的在线状态、点按呼叫和媒体断线恢复。首次在「设置」填写电脑使用的 WSS 服务地址，在「共享码连接」粘贴公网共享码，填写「记住为」并核对两端六位码。手机看到首帧且身份已核验后才会保存。局域网共享码和未填写名称的连接仅供本次使用。

iPhone 和 iPad 的 0.4.1 构建另支持设备 ID 和验证码配对。首次连接时使用同一公网入口，设备身份保存在钥匙串，收到获准的桌面首帧后才保存对方并启用已授权输入。操作与验收见 [Apple 主控说明](../mobile/ios/README.md)。

手机仅保存一个服务的配对资料。iOS 保存到仅限本设备、解锁时可用的钥匙串项。Android 使用系统 Keystore 中的密钥加密应用私有文件，排除备份。两端均不保存共享码。设备列表互相可见需要电脑已启用设备身份和在线目录，且双方已互存公钥。只有电脑端可以为手机授予免确认权限。删除手机上的记录不会撤销电脑保存的信任，丢失手机时请直接从电脑端撤销。

### 1. 复用现有会话

- [iris-session](../crates/session) 共享配对呼叫、心跳、恢复策略和授权校验，复用 [iris-link](../crates/link/src/transport.rs) 的媒体传输接口。Swift 经 C ABI、Kotlin 经 JNI 接入。[移动端会话](../mobile/core/src/session.rs) 负责前后台中断和首帧反馈，原生系统负责存储与显示。
- 用户主动粘贴完整邀请，仅在内存中使用，不写日志。局域网把 `iris-lan-v1.` 原样交给 `iris_lan::connect`，在私有 IPv4 上完成 Noise 握手并从连接派生会话密钥。外网通过 `Wire::split` 分离 `WAN1-` 邀请和密钥后缀，两端使用同一台自托管 WSS 信令服务器。优先直连，失败回退 TURN，强制中继仅用于诊断。沿用[固定版本和安全补丁](../scripts/native.py)，验证 WSS 证书及主机名，要求 DTLS-SRTP。
- 双端核对 `Request` 的六位码。P7 首版设 `clipboard=false`。桌面默认只允许观看，现场批准后返回 `Grant`，手机实际显示 H.264 首帧后发送 `Presented(screen)`。仅在获得 `control` 且首帧已显示时发送当前屏幕的 `Input(screen, action)`。共享端在 `Grant` 中声明 `report_size` 时，首帧确认后报告解码尺寸，后续只发送变化值。视频流沿用 `desktop`，可靠 `control` 传按键、点击和会话消息，`cursor` 只传最新移动。

- 用户选择已保存的电脑时，签名缺失、服务地址或身份不符必须停止。已保存设备从目录呼叫时无需再填共享码，连接权限由电脑的本地策略决定。仅在前台保持在线，手机不会接受来自电脑的反向控制请求。

### 2. 后续硬件缓冲优化目标

按 [MiniRTC 构建指南](https://github.com/kunkundi/minirtc/blob/6bda65efdcaf49f95e30c7b12147d963dcdfd1c6/docs/INTEGRATION.md#L38-L60) 分目录构建。现有 [RTC 桥](../native/rtc.cpp) 只读取 CPU 数据。移动端需开启 `native_video_output`，先检查[原生帧类型和所有权](https://github.com/kunkundi/minirtc/blob/6bda65efdcaf49f95e30c7b12147d963dcdfd1c6/src/api/minirtc_types.h#L311-L384)。跨线程前复制描述符并 `retain`，只保留最新帧，替换、渲染完成或退出时配对 `release`。保留 CPU NV12 显示路径。

| 首版真机目标 | 接入与验证 |
| --- | --- |
| iOS / iPadOS 16+，arm64 | SwiftUI + VideoToolbox，取 [CVPixelBuffer](https://github.com/kunkundi/crossdesk/blob/258648c94a8dc2c01010748bfad093c9590da299/apps/ios/CrossDeskMobile/Bridge/CrossDeskRTCBridge.mm#L1953-L1977) 的 Y、UV 两平面，经 [CVMetalTextureCache](https://developer.apple.com/documentation/corevideo/cvmetaltexturecache) 交给 Metal。上游[实际显示层](https://github.com/kunkundi/crossdesk/blob/258648c94a8dc2c01010748bfad093c9590da299/apps/ios/CrossDeskMobile/Rendering/NativeMetalVideoView.swift#L8-L15)使用 AVSampleBufferDisplayLayer，需单独排查 Metal 真机黑屏。单独验证 App 链接和解码失败提示，当前 [iOS 构建](https://github.com/kunkundi/minirtc/blob/6bda65efdcaf49f95e30c7b12147d963dcdfd1c6/xmake.lua#L370-L382) 缺少 H.264 软件回退。 |
| Android API 26+，arm64-v8a | Kotlin + Compose Material 3 + Surface。在 `JNI_OnLoad` 中调用 [MiniRtcSetAndroidJavaVm](https://github.com/kunkundi/minirtc/blob/6bda65efdcaf49f95e30c7b12147d963dcdfd1c6/src/api/minirtc.h#L70-L73)，创建 peer 前从系统 TrustManager 导出根证书到应用私有 PEM 并设置 `SSL_CERT_FILE`。MediaCodec [输出缓冲](https://github.com/kunkundi/crossdesk/blob/258648c94a8dc2c01010748bfad093c9590da299/apps/android/native/video_picture.h#L44-L61)向 ANativeWindow 仅提交一次，不能复制为 NV12。Surface 重建时丢弃旧帧，硬解失败验证 OpenH264 回退。 |

仅在需要局域网连接时引导授权。iOS 配置 [NSLocalNetworkUsageDescription](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)。Android 声明 `INTERNET`，运行 Android 17+ 且目标 API ≥ 37 时申请 [ACCESS_LOCAL_NETWORK](https://developer.android.com/privacy-and-security/local-network-permission)。

### 3. 验证输入和中断

- 从可见视频区域反算坐标，扣除黑边、键盘遮挡、平移、缩放和旋转，映射到 0…65535。轻点左键、长按右键、拖动配对按下与释放、双指滑动滚轮、捏合仅本地缩放。只看模式禁发输入。
- 软件键盘只发已提交文本，跳过 [iOS 标记文本](https://developer.apple.com/documentation/uikit/uitextinput/markedtextrange)和 [Android 组词过程](https://developer.android.com/reference/android/view/inputmethod/InputConnection)。按字符边界拆成每段最多 255 字节的 UTF-8 文本，回车等单独发 HID 键码。快捷键与文本互斥，iOS 取 `mac=true`，Android 取 `false`，沿用左 Command / Ctrl 互换，右 Ctrl 保留。
- 失焦、旋转或触控取消时清除组合输入，有控制权时发送 `Release`。主控进入后台时尽力发送 `Bye` 并销毁会话。已配对呼叫在网络中断时按同一呼叫的恢复预算重试，一次性连接需重新邀请。桌面超时释放所有按键。旧回调和未提交文本不得跨轮次重放。
- [桌面权限](../README.md)保持不变。macOS 14+ 观看需要屏幕录制，操作另需辅助功能。Windows 限普通已登录桌面，遇 UAC 安全桌面停止。Linux X11 可能共享整个多屏根窗口。[Wayland 共享端](wayland.md)需逐次选屏，分别验收观看和系统授权后的键鼠控制。

## P8　经现场同意分享手机画面

手机生成新邀请，核对请求并现场确认，再让用户通过系统选择分享范围。两处都同意才发 `Grant { control: false, clipboard: false, screen }` 和画面。手机端拒绝输入和剪贴板消息，不注入触控，不采集声音。始终提供停止入口。

- iOS / iPadOS 首版分享拟限 27+，旧版仅保留 P7。按 [Apple 采集示例](https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-on-ios)由 `SCContentSharingPicker` 选择当前应用或全屏，使用返回的过滤器创建 `SCStream`。全屏跨应用分享配置 `screen-capture` 后台模式，验证切换应用时的系统提示和停止行为。
- Android 每次重新取得 [MediaProjection](https://developer.android.com/media/grow/media-projection) 同意，启动 `mediaProjection` 前台服务，再获取投影并注册 `onStop`。目标 API 34+ 声明 `FOREGROUND_SERVICE` 和 `FOREGROUND_SERVICE_MEDIA_PROJECTION`。每个令牌只创建一次虚拟显示，旋转时调整尺寸并替换 Surface。
- 首版将采集帧按裁剪区和行跨度转换成偶数尺寸 NV12，再交给 MiniRTC 编码。尊重受保护内容。系统撤销、锁屏、断线或主动停止时立即停止发送、释放采集和编码资源，恢复需重新授权。

## 验收门槛

[回环测试](../tests/paired-turn/README.md) 的 `--mobile` 场景将移动端 C 接口与合成桌面连接，覆盖只看、配对、授权拨号、中继中断和旧回调拒绝。同时运行两端的原生凭据存储测试。模拟器和回环结果不能证明真机硬解、触控反馈或蜂窝切换表现。

P7 先测两类手机分别连接 Mac、Windows，再测 Linux X11。沿用[桌面验收清单](verification.md)，覆盖局域网、外网直连和强制 TURN，记录实际路径、首帧耗时、编解码器与失败原因。逐项验证拒绝授权、仅观看、中文候选只提交一次、四角定位、按住修饰键切后台、旋转和 Wi-Fi 切蜂窝。

P8 反向验证两类手机向桌面分享。取消任一确认都不发送画面，伪造输入无效，系统停止后无残留采集或后台服务。发布前复核[静态链接与分发要求](dependencies.md)。
