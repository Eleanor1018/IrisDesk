# 在 Wayland 桌面上共享显示器

Wayland 共享端一次共享一台显示器。可以只让对方观看，也可以在本次连接中允许键盘和鼠标。两种模式都关闭剪贴板。Linux 主控和 X11 采集不依赖此路径。

## 使用方法

1. 在本地已解锁的 Wayland 图形会话启动 IrisDesk，创建邀请，再核对两端显示的校验码。
2. 在被控电脑上选择是否允许键鼠。即使已记住设备的控制权限，也要在这次连接中确认。仅观看的已配对设备不会申请键鼠。
3. 在系统对话框选择一台显示器。如果允许控制，还需同时同意键盘、鼠标。授权缺失时本次连接终止，可以重新选择仅观看。对方确认显示首帧后才能操作。
4. 可在 IrisDesk 或系统共享指示器里停止。下次连接须再次确认并选屏。

仅观看使用 [XDG ScreenCast](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html)。控制使用 [RemoteDesktop](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html) 创建和启动同一个会话，由 ScreenCast 选择显示器并打开 PipeWire 连接。程序不保存恢复令牌。若门户支持嵌入指针，会请求将其绘入画面。

### 键鼠与文字

- 使用门户的 Notify 方法。控制需要后端提供显示器来源类型和逻辑尺寸，并接受键盘和指针事件。仅支持 ScreenCast 的桌面仍可观看。
- 点击和拖动按所选显示器的逻辑尺寸换算。滚动先定位到该显示器上最近的指针位置。键盘跟随桌面当前焦点，可能影响其他显示器上的窗口。分享前请检查焦点。
- 键码模式将 USB HID 映射为 Linux evdev 键码。文字模式使用 Unicode keysym，能否输入取决于桌面和当前键盘布局。如果中文无法直接上屏，可在被控端打开输入法，用键码模式输入拼音。
- 失焦时丢弃待处理输入并释放已按下的键鼠。消息超时、队列满或系统拒绝注入时停止共享。撤销系统权限后由桌面回收虚拟设备。恢复连接会重新申请系统权限。

## 运行条件

推荐 Ubuntu 24.04 桌面环境。需要可用的用户会话总线、systemd-logind、PipeWire、xdg-desktop-portal，以及桌面环境匹配的门户后端，例如 GNOME 的 `xdg-desktop-portal-gnome` 或 KDE 的 `xdg-desktop-portal-kde`。安装包不代替用户选择桌面后端。

在既有 Linux 构建环境中，补装开发头即可编译 PipeWire 适配层。

```sh
sudo apt-get install libpipewire-0.3-dev libspa-0.2-dev
```

## 授权和生命周期

- 系统选屏最多等待 110 秒。应用关闭待处理的 [Request](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Request.html) 和 [Session](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Session.html)，工作线程退出后再释放回调上下文。整个连接仍受应用层超时限制。
- 仅连接系统返回的受限 PipeWire 文件描述符。若门户提供 `pipewire-serial`，通过 `PW_KEY_TARGET_OBJECT` 锁定该流。旧门户仅提供节点编号时，编号限本次连接使用。禁用自动切换信号源，拒绝通过 XWayland 降级采集。
- 登录会话必须是本机、处于活动状态且未报告锁定。系统选屏期间、呈现新帧前和内容静止时轮询 [logind](https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html)。锁屏检测依赖桌面及时更新 `LockedHint`。若锁屏工具不报告状态且门户未暂停流，请先在 IrisDesk 中停止共享。
- [PipeWire](https://docs.pipewire.org/group__pw__stream.html) 提供的可映射 `MemFd` 或 `MemPtr` 单平面图像转换为 NV12。支持 BGRx、BGRA、RGBx、RGBA，奇数宽高向下取偶。最大单边 16,384 像素，最多 4,000 万像素。仅提供 DMA-BUF、额外裁剪、旋转变换或画面尺寸变化时停止共享。
- 若无法校验登录会话、授权被撤销、门户退出或 PipeWire 连接丢失，本次共享结束。请从应用重新发起邀请。

## 桌面验收

| 操作 | 预期结果 |
| --- | --- |
| 在 Wayland 登录，安装 XWayland 后发起共享 | 仅观看不申请控制，允许键鼠时需额外同意系统控制请求 |
| 在选屏窗口取消，或等待时在 IrisDesk 停止 | 选屏窗口关闭，对端收不到桌面帧 |
| 双屏环境选择副屏并移动光标 | 对端只看到所选显示器，颜色、缩放正确 |
| 选择后停在静态文字页面，再锁屏或切换用户 | 即使没有新画面也会检查登录会话并停止 |
| 从桌面共享指示器撤销授权，或移除所选屏幕 | 停止发送，不切换到其他显示器 |
| 只有键盘或指针权限，或选了两个流 | 控制连接终止，对端收不到画面 |
| 在 150% 缩放的副屏上按住修饰键并拖选，切到别的本地窗口 | 坐标不含屏幕偏移，失焦后无粘键 |
| 在 X11 登录后重复现有控制测试 | 继续采集与输入坐标一致的 X11 root |

## 无桌面的门户检查

[桌面构建工作流](../.github/workflows/desktop.yml) 编译事件队列测试及 [D-Bus 测试客户端](../tests/portal/client.cc)。[测试驱动](../tests/portal/verify.py) 创建私有总线，模拟 logind 与门户，校验授权顺序、参数类型、坐标、输入释放、锁屏与撤销。它不连接真实桌面，也不验证后端对中文的支持。桌面验收仍需要实际的 GNOME 或 KDE 会话。

## 无桌面的像素检查

安装 `libspa-0.2-dev` 与 `libyuv-dev` 后，可在仓库根目录运行合成红蓝条带测试。它不启动共享服务或读取真实屏幕。

```sh
mkdir -p target
c++ -std=c++17 -fsanitize=address,undefined -fno-omit-frame-pointer \
  $(pkg-config --cflags libspa-0.2) native/test_linux_pixels.cc -lyuv \
  -o target/test-linux-pixels
target/test-linux-pixels
```
