# IrisDesk · iPhone / iPad 主控

面向 arm64、iOS / iPadOS 16 及以上，使用 SwiftUI、VideoToolbox 和 Metal。P7 提供一次性邀请连接、现场授权、画面与触控操作。0.4.0 测试版可将已核验的电脑保存在本机钥匙串。手机暂不同步剪贴板，也不分享本机屏幕。

## 连接

1. 在电脑上生成邀请。局域网连接时允许本地网络访问并留空服务器。首次公网配对在「设置」填写电脑使用的同一 WSS 信令地址，优先直连，失败时尝试 TURN 中继。
2. 在手机「共享码连接」粘贴完整共享码。公网配对填入电脑名称，留空仅连接一次，核对两端的六位码。由电脑端确认本次只看或允许控制。桌面系统权限见[项目说明](../../README.md)。
3. 轻点左键，长按右键，单指拖动。原始比例下双指滑动滚轮，放大后双指平移。通过键盘栏发送已确认的文本或快捷键。桌面跨平台映射使用左 Command 与左 Ctrl 互换。
4. 点断开或切入后台结束会话。已配对的电脑可从首页直接呼叫，前台媒体中断会尝试恢复。一次性连接中断后需新共享码。

## 从仓库根目录构建

需要完整 Xcode 及可用 iPhoneOS SDK、Rust stable、Python 3、Xmake 3.1.3、CMake、Ninja 和 pkg-config。项目使用 Xcode 16 及以上的同步文件夹格式。首次构建需要下载依赖。以下命令生成无签名的真机构建，不会安装到设备。

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
python3 -m venv .venv
. .venv/bin/activate
python3 -m pip install setuptools wheel
rustup target add aarch64-apple-ios
cargo build --locked --release --target aarch64-apple-ios -p iris-mobile
python3 mobile/ios/prepare.py
xcodebuild -project mobile/ios/IrisDesk.xcodeproj -scheme IrisDesk \
  -configuration Release -destination 'generic/platform=iOS' \
  -derivedDataPath "$PWD/.native/ios/DerivedData" CODE_SIGNING_ALLOWED=NO build
```

应用位于 `.native/ios/DerivedData/Build/Products/Release-iphoneos/IrisDesk.app`。安装到个人设备需自行配置开发团队和签名。源代码未绑定团队、证书或账号。完全未签名的构建不能验证钥匙串，测试配对时请使用具有有效应用身份的签名构建。

Apple Silicon 模拟器使用独立的 Rust 目标和 MiniRTC 依赖。完成上面的工具环境准备后执行以下命令。

```sh
rustup target add aarch64-apple-ios-sim
cargo build --locked --release --target aarch64-apple-ios-sim -p iris-mobile
python3 mobile/ios/prepare.py --simulator
xcodebuild -project mobile/ios/IrisDesk.xcodeproj -scheme IrisDesk \
  -configuration Release -destination 'generic/platform=iOS Simulator' \
  -derivedDataPath "$PWD/.native/ios/DerivedData" CODE_SIGNING_ALLOWED=NO build
```

## 验证与边界

```sh
mkdir -p .native/ios
xcrun --sdk macosx swiftc -D IRIS_PAIRING_TESTS mobile/ios/IrisDesk/{Control,Pairing}.swift mobile/ios/Tests/main.swift \
  -o .native/ios/test-controls
.native/ios/test-controls
```

上面的本机测试检查坐标边界、按键配对、中文与表情分段、回车和制表键的协议编码，不注入系统事件。按[移动端计划](../../docs/mobile.md)另测真机四角、长按、捏合、旋转、候选词、后台中断、双网切换和各桌面平台的授权。

[共享核心](../core/include/iris_mobile.h)按显示节奏提供最新的连续 NV12 帧，Metal 复用两组纹理。真机通过 [drawable 的呈现时间](https://developer.apple.com/documentation/metal/mtldrawable/presentedtime)确认首帧已显示。模拟器 SDK 缺少该回调，以 GPU 完成后窗口保持可见的两次刷新作为近似判断。核心收到首帧确认并确认授权后，客户端才允许发送操作。

当前路径包含 CPU 拷贝，尚未接入 CVPixelBuffer 直接导入。MiniRTC 固定配置在 iOS 上依赖 VideoToolbox 解码 H.264。当前构建仅用于开发验证，发布前需复核[第三方声明、隐私清单与静态库重链接材料](../../docs/dependencies.md)。

## 本轮验证记录

- Xcode 27.3 无签名 Release 构建通过，真机和模拟器产物均为 arm64，最低系统版本 16.0。原生应用在 iOS 27.0 的 iPhone 17 模拟器上成功启动。
- 测试副本从本机管道接收邀请，调用同一会话入口。局域网测试主机只分享 640 × 384 的合成棋盘格，关闭控制与剪贴板。模拟器显示棋盘格，主机收到 `Presented` 和 `Decoded(640,384)`。主机断开后界面返回连接页。已配对的电脑另可从在线列表发起呼叫。
- 真机及 iPad 显示、不同桌面的输入手感、权限提示和跨网表现仍需联调。
