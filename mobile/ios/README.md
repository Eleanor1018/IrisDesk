# IrisDesk · iPhone / iPad 主控

0.4.1 是一份同时支持 iPhone 和 iPad 的原生主控应用，适用于 arm64、iOS / iPadOS 16 及以上。使用 SwiftUI、UIKit、VideoToolbox 和 Metal。仅控制获准的电脑，手机不共享屏幕或同步剪贴板。

## 连接

1. 在电脑端允许共享。输入 9 位设备 ID 和 10 位验证码，或粘贴含 `IRIS1-` 的整段连接信息。也可用 `WAN1-` 或 `iris-lan-v1.` 共享码。局域网需要允许本地网络访问。
2. 公网使用与电脑相同的 WSS 服务。没有预设服务时在设置中填写。设备 ID 模式使用基础地址，服务签发给本机的专属路径由客户端管理。首次配对时核对两端六位码，在电脑上选择仅观看或允许控制。Mac 上请先授予录屏及辅助功能权限，见[项目说明](../../README.md)。
3. 设备 ID 模式在首帧成功显示并核验对方身份后记住电脑。传统公网共享码填写名称才配对，局域网只连接一次。应用按服务将本机身份保存在钥匙串中，删除电脑不会撤销对方授予的权限。前台等待批准和观看时保持唤醒。切入后台会断开，并清除验证码、共享码和含凭据的服务地址。设备 ID、普通备注和有效的基础服务地址保留在表单中。
4. 之后在已保存的电脑中点按在线设备。电脑可继续要求逐次批准。前台已配对会话支持中断恢复。配合新版桌面端，手机能区分等待对方批准与等待系统录屏授权，并在对方收回控制权时切回仅观看。旧版桌面仍执行本机权限检查，可能无法同步这些状态。

iPhone 和 iPad 窄分屏使用系统导航与表单，宽屏 iPad 通过 SwiftUI NavigationSplitView 并排显示电脑列表和连接表单。使用辅助功能字号时连接方式切换为系统菜单。

## 操作

| 输入 | 操作 |
| --- | --- |
| 直接触控 | 轻点单击，长按右键，滑动拖动。画面外的黑边不接收点击。 |
| 触控板模式 | 单指移动指针，轻点单击，长按右键，轻点后再按住滑动可拖动。为识别拖动，首次轻点后最多等 320 毫秒再松开鼠标。 |
| 两指手势 | 原始比例时双指滑动滚轮，捏合缩放，放大后双指移动本地视口。 |
| Apple Pencil 和外接鼠标 | 按画面位置定位、按下和拖动。支持设备提供的悬停事件，鼠标支持副键、中键及滚轮。 |
| 键盘 | 轻点画面取得焦点后接收外接键盘，系统保留的组合键由本机处理。软键盘栏发送已确认文本与快捷键，中文组词不提前发送。 |

每次提交文本最多 16 KiB，拆分后不超过 1024 个协议操作。为兼容 Mac，单个字素最多占 20 个 UTF-16 单元。超限或上一段仍在发送时，本次提交被拒绝，文字留在输入框内供修改或重试。

参考 [Sill](https://github.com/Saffsanity/sill) 的 iPad 控制 Mac 场景和 [Moonlight iOS](https://github.com/moonlight-stream/moonlight-ios/blob/master/Limelight/Input/AbsoluteTouchHandler.m) 的触控定位。iPad 使用 [UIKit 指针事件](https://developer.apple.com/documentation/uikit/integrating-pointer-interactions-into-your-ipad-app)，Mac 复用[桌面输入后端](../../crates/input/src/macos.rs)的 [CGEvent](https://developer.apple.com/documentation/coregraphics/cgevent)。[AppKit 手势识别器](https://developer.apple.com/documentation/appkit/adopting-gesture-recognizers-in-your-app)面向应用内的手势处理。本版不向其他应用注入多点触控，也不传递笔压或倾角。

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

可选的 Xcode 构建参数 `IRIS_DESK_AUTHORITY=example.org:8443` 仅填写公开主机和端口，不带协议、路径或凭据。构建后该值可从 Info.plist 读取。默认不包含个人服务器地址。

应用位于 `.native/ios/DerivedData/Build/Products/Release-iphoneos/IrisDesk.app`。安装到个人设备需自行配置开发团队和签名。源代码未绑定团队、证书或账号。完全未签名的构建不能验证钥匙串，测试配对时请使用具有有效应用身份的签名构建。

Apple Silicon 模拟器使用独立的 Rust 目标和 MiniRTC 依赖。完成上面的工具环境准备后执行以下命令。

```sh
rustup target add aarch64-apple-ios-sim
cargo build --locked --release --target aarch64-apple-ios-sim -p iris-mobile
python3 mobile/ios/prepare.py --simulator
xcodebuild -project mobile/ios/IrisDesk.xcodeproj -scheme IrisDesk \
  -configuration Release -destination 'generic/platform=iOS Simulator' \
  -derivedDataPath "$PWD/.native/ios/DerivedData" CODE_SIGN_IDENTITY=- build
```

## 验证与边界

```sh
mobile/ios/Tests/run.sh
# 另需安装 tests/paired-turn/README.md 所列的回环测试依赖
python3 -B tests/paired-turn/desk.py --loopback --mobile --target-dir ./target/desk-loop
```

上面的本机测试检查坐标边界、按键配对、中文与表情分段、回车和制表键的协议编码，不注入系统事件。按[移动端计划](../../docs/mobile.md)另测真机四角、长按、捏合、旋转、候选词、后台中断、双网切换和各桌面平台的授权。

[共享核心](../core/include/iris_mobile.h)按显示节奏提供最新的连续 NV12 帧，Metal 复用两组纹理。真机通过 [drawable 的呈现时间](https://developer.apple.com/documentation/metal/mtldrawable/presentedtime)确认首帧已显示。模拟器 SDK 缺少该回调，以 GPU 完成后窗口保持可见的两次刷新作为近似判断。核心收到首帧确认并确认授权后，客户端才允许发送操作。

当前路径包含 CPU 拷贝，尚未接入 CVPixelBuffer 直接导入。MiniRTC 固定配置在 iOS 上依赖 VideoToolbox 解码 H.264。当前构建仅用于开发验证，发布前需复核[第三方声明、隐私清单与静态库重链接材料](../../docs/dependencies.md)。

## 0.4.1 验证记录

- Xcode 27.3 的真机和模拟器 Release 构建均为 arm64，最低版本 16.0。iOS 27.0 的 iPhone 17 和 iPad Pro 11 英寸模拟器已检查原生首页、深色模式、增强对比度和辅助功能大字号。
- 在独立测试副本中，局域网测试主机分享 640 × 384 合成棋盘。两台模拟器均确认首帧和解码尺寸，64 个采样点均符合预期。主机收到了合成的点击、Shift 加右方向键和中文文本。真实桌面未接收输入。
- 另用[设备码回环](../../tests/paired-turn/README.md)验证仅观看权限、旧码失效、重复呼叫和 TURN 中继。支持回执的网关在双方确认并完成写入后返回本次呼叫的回执。旧版网关只支持用原连接的 WebSocket Ping/Pong 检查链路存活，超过原有 180 秒时限须重新配对。移动端先发送定位再发送滚轮，两条通道在网络中仍可能乱序。
- 真机触控、Apple Pencil、外接设备、VoiceOver、钥匙串签名权限、不同桌面的输入手感和真实跨网表现仍需联调。
