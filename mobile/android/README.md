# IrisDesk for Android

Android 8.0（API 26）及以上的 arm64 主控端。桌面端发起一次性共享后，在手机粘贴完整邀请。局域网在 Android 17 及以上会申请[本地网络权限](https://developer.android.com/privacy-and-security/local-network-permission)。外网需要填写与桌面相同的自托管 `wss://` 信令地址。两边核对六位码，由桌面选择仅观看或允许控制。公网共享码连接时填写「记住为」可保存已核验的电脑和服务，之后点在线电脑即可呼叫。留空或使用局域网共享码时仅连接一次。配对信息由 Android Keystore 保护，保存在不参与系统备份的私有文件中，不保存共享码。

## 运行

在 macOS 或 Linux 安装 JDK 17 或更新版本、Android SDK Platform 37、Build Tools 36.0.0、NDK r28c（28.2.13676358）、Rust stable、Git、Xmake 3.1.1+、Python 3、CMake、Ninja、pkg-config。设置 `ANDROID_HOME` 与 `JAVA_HOME`，使用非默认 NDK 路径时设置 `ANDROID_NDK_HOME`。

从仓库根目录执行以下命令。首次编译会下载 Gradle、AndroidX 和 MiniRTC 的原生依赖。

```sh
cd mobile/android
rustup target add aarch64-linux-android
python3 -m venv .native/venv
. .native/venv/bin/activate
python3 -m pip install 'setuptools<81' wheel meson
./gradlew :app:testDebugUnitTest :app:assembleDebug
```

调试包为 `app/build/outputs/apk/debug/app-debug.apk`，使用 Android 的调试密钥。正式发布前须完成真机验证并复核[依赖的许可和重新链接要求](../../docs/dependencies.md)。工程不含发布密钥。

## 交互与会话

- 轻点左键、长按右键、拖动按住左键。双指平移滚动远端页面，捏合缩放本地画面。只读会话保留本地缩放。
- 允许控制后可展开键盘与快捷键。在手机选定中文候选字，点击发送或发送并回车。发送时跳过组词阶段，按 Unicode 字符边界分成至多 255 字节的 UTF-8 片段。
- 失焦、旋转或手势中断会释放远端按键。离开前台会结束会话。前台已配对呼叫在切换网络后会尝试恢复，重新校验授权和首帧。未启用剪贴板同步、后台常驻或手机屏幕采集。

## 构建与显示路径

Gradle 的 `buildIrisNative` 调用 [build_native.py](scripts/build_native.py)。脚本在仓库的 `.native/android/minirtc` 独立检出[固定版本](../../scripts/native.py)及公共安全补丁，再应用 Android 构建补丁。Xmake 编译 MiniRTC 和 [JNI](native/jni.cpp)，将桌面的 [RTC 桥](../../native/rtc.cpp)与共用的 [Rust 会话库](../core)链接进 `libiris_android.so`。可通过 `IRIS_ANDROID_CACHE` 选择原生依赖目录，通过 `IRIS_JOBS` 设置 MiniRTC 和 Rust 的并行编译数。

`JNI_OnLoad` 传入 JavaVM。每次连接从 Android 的系统信任管理器导出当前根证书到应用私有目录，供 MiniRTC 的 OpenSSL 验证 WSS。Kotlin 在一个串行工作线程上调用原生会话。光标移动只保留最新位置，队列拥堵时丢弃该采样。可靠的按键或按钮事件无法送入队列时则断开连接，避免遗失抬键。

当前通路使用 MiniRTC 的 H.264 解码及 CPU NV12 输出。libyuv 直接向 [ANativeWindow](https://developer.android.com/ndk/reference/group/a-native-window) 的 RGBA 缓冲区转换，收到 [TextureView 的纹理更新](https://developer.android.com/reference/android/view/TextureView.SurfaceTextureListener) 后才向桌面确认首帧。硬件解码开关表达偏好，实际可用性取决于设备。JNI 在回调内直接读取 Rust 的 NV12 缓冲，旋转后新 Surface 复用当前连接中最近一张画面的引用，不另复制整帧。会话关闭时释放缓存。MediaCodec 直出 Surface、硬解回退、外网直连及强制 TURN 仍需按[移动端计划](../../docs/mobile.md)逐机验证。

## 已验证的范围

在全新 Android 17（API 37、arm64）模拟器上安装调试包，核对本地网络授权、拒绝后的提示以及无效邀请拒绝。外网表单输入不完整的邀请或 HTTP 地址时，连接按钮保持禁用。两种模式均通过一次性 LAN 邀请连接同一台 Mac 上的临时测试端，共用正常的 MiniRTC 及 Rust 协议。测试端只生成 640 × 384 棋盘格，不读取桌面，也不执行系统输入。

1. 仅观看并开启硬件解码偏好。模拟器的 MediaCodec 记录了缓冲区错误，应用仍显示首帧。主机收到 `Presented` 和 `Decoded(640,384)`。重新安装全量调试包后，在观看模式轻点和拖动棋盘格，测试端没有收到输入。这项测试没有验证实体手机的硬件解码。
2. 关闭硬件解码，允许向测试端发送输入。测试端收到轻点、拖动与旋转后轻点的三组配对按键，点按画面外黑边没有增加事件。发送一次英文文本和 Ctrl+C，测试端收到一次文本及两对按键。按下 Home 后测试端收到会话结束消息。

另用测试端在首帧确认后停止发送视频，只保留连接和心跳。竖屏切横屏再切回后，棋盘格仍可见。测试端只收到一次首帧确认和一次解码尺寸报告。

客户端单元测试覆盖邀请和状态校验、中文与表情的 UTF-8 边界、回车换行、无效输入、指针范围及缩放边界。完整中文输入法、真实桌面注入与实体机持续串流仍待验证。
