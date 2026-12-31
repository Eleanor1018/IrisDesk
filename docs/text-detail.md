# 高 DPI 文字精修

沿用「文字」画质。双方都选择文字、已显示首帧且解码恢复到源像素尺寸后，共享端等待原有两秒 H.264 补帧结束，再尝试一次局部无损精修。适合停下阅读代码、表格和文档。无需增加设置项。

传输的原图是采集器输出的 NV12。局部无损指选中的亮度和色度样本能逐字节恢复，仍受原始 4:2:0 色度采样和窗口缩放影响。当前只在原尺寸工作，避免把源坐标直接套到缩小的预览帧。输入坐标、首帧确认、解码分辨率报告和视频帧率统计不因补块而变化。

## 何时允许发送

- 每轮新建的 [Wire](../crates/protocol/src/lib.rs) 在 Request 和 Grant 中协商 `text_tiles`。该字段缺省为假，只有双方桌面工具及独立可靠 `file_stream` 都可用才生效。手机、旧端、任一端使用流畅模式时无新消息。邀请校验、设备签名和授权流程沿用原协议。
- [原生回调](../native/text_path.hpp)只增加一个本机标志位。双方都检查 SRTP、有效 RTT 在 0 至 150 毫秒内、入站视频和数据丢包率分别低于 2%。统计满两秒失效。没有该标志的旧原生库跳过精修。实际选路决定预算。
- [会话](../app/src/session.rs)先发输入、心跳和文件内容。切屏、系统对话框、文件传输、可靠队列有积压或路径不满足要求时放弃本轮。共享端在读取静止样本和提交补块前都重新检查采集授权。新采集取消旧任务，切屏清空变化历史，断线销毁本轮状态。Linux 连续采集时只把逐字节相同的 NV12 帧视为重复，避免 X11 的轮询重置静止计时。
- [刷新策略](../app/src/refresh.rs)仍保留初始确认、缩放恢复和 36 秒绝对截止。仅在两秒原尺寸窗口结束时移交缓存。每次最多一个任务，最长 1.5 秒，受原截止约束。原生帧通过 `TryInto<Frame>` 延迟到这一步才读取 NV12。转换失败时结束本次精修。

## 如何选择和显示局部像素

[分块器](../crates/link/src/detail/tiles.rs)以物理像素分成 64 × 64 网格，右下边界按实际尺寸裁切。每次轮询处理至多 64 块。用 crc32fast 对完整 Y 和 UV 取变化提示，比较上一次完整静止扫描。首个静止样本按全部变化处理。只保留有明显笔画边缘且背景较平坦的候选，最多选 16 块。CRC 只作本地变化筛选，传输认证由 Wire 完成。

每条记录是大端 16 位网格序号与按行紧排的 Y、UV 字节。miniz_oxide 将本批记录压成单个 zlib 流，超出预算就减半保留排名最高的块，单块仍超限则跳过。筛选可能漏掉浅色字或非常密集的内容。多处变化竞争预算，同一画面的全部文字不保证都被选中。

| 源像素数 | 直连压缩上限 | 中继压缩上限 |
| --- | ---: | ---: |
| 至多 1920 × 1080 | 6 KiB | 2 KiB |
| 超过 1920 × 1080 | 12 KiB | 4 KiB |

每次静止最多一个数据包。最大压缩载荷经 Base64 后为 16 KiB，另计 JSON、序号、认证及传输开销。独立 KCP 流的拥塞控制和重传仍生效。若 MiniRTC 返回 WouldBlock，当次丢弃并回收未用序号。上表限制应用载荷，不能当作线路总流量。

[收发状态机](../crates/link/src/detail/mod.rs)使用三条认证消息，均带本轮屏幕标识和随机样本号。

1. 共享端选好块后在控制通道发 Ready。主控端仅对最近四秒内保留的解码帧回一次 Pull。
2. 共享端在检查新采集后处理 Pull。样本仍有效时通过文件通道发 Tiles。双方各自的等待上限为 750 毫秒。
3. 新解码使旧 Pull 失效。同一轮轮询里新视频优先。接收端先核对样本、分辨率、数据长度、解压上限 98,336 字节、索引和重复块，逐块检查与解码缓冲的 NV12 平均绝对差不超过 16。全部通过且原生呈现已释放该缓冲时才原位更新。下一个视频帧自然替换结果。

该握手绑定各端本地的静止样本，没有跨通道的 RTP 帧号等价保证。最后一帧视频丢失时，差异检查会跳过明显不一致的画面。非常相似的帧仍可能通过。持续滚动、光标闪烁或后台动画不断产生新采集时，精修可能一直不触发。

## 离线验证

使用已准备的 MiniRTC 和桌面动态库。以下检查不建立连接，也不采集桌面。最后两条编解码测试需要本机 FFmpeg，HEVC 项还需要带硬件 HEVC 的 Mac。

```sh
cargo test --offline --locked -j 1 -p iris-protocol --lib
cargo test --offline --locked -j 1 -p iris-link --lib detail:: -- --test-threads=1
cargo test --offline --locked -j 1 -p irisdesk --bin irisdesk refresh::tests
c++ -std=c++17 -I.native/minirtc/src/api native/test_text_path.cc -o .native/test_text_path
.native/test_text_path
cargo test --offline --locked -j 1 -p iris-link --lib h264_text_probe -- --ignored --nocapture
cargo test --offline --locked -j 1 -p iris-link --lib hevc_feasibility_probe -- --ignored --nocapture
```

[合成样本](../crates/link/src/detail/tests/codec.rs)为 2940 × 1912 的桌面，512 × 64 的区域内含 128 个带单像素笔画的方格字形。将真实编解码后的 NV12 交给生产精修逻辑，经内存中的两端 Wire 交换，采用中继字节上限。以下为一台 Mac 上 FFmpeg 9.0.2 的一次测量。均值只取该文字区域的亮度样本。

| 编解码探针 | 原始解码平均绝对误差 | 精修后 | 补块压缩载荷 |
| --- | ---: | ---: | ---: |
| H.264，libx264，QP 34 | 3.8033 | 0 | 2,081 B |
| HEVC Main，VideoToolbox，8 Mbps | 2.8060 | 0 | 2,081 B |

两种探针的编码器和码率控制不同，无法用这些数字推断编码效率或实际线路表现。另有局部改字测试逐字节核对右下角裁切块和未变化区域。真实设备的网络恢复、窗口呈现和跨平台字体验收仍按[验证手册](verification.md)进行。

## H.265 结论

本机 VideoToolbox 可以完成该尺寸的 HEVC Main 单帧编码和解码。桌面端本次保留 `MiniRtcVideoCodecH264Only`。依据是仓库锁定的 [MiniRTC 6bda65e](https://github.com/kunkundi/minirtc/tree/6bda65efdcaf49f95e30c7b12147d963dcdfd1c6) 源码和上面的合成样本。

- `src/pc/minirtc_connection.cpp` 按本机收发方向探测 HEVC 能力。IrisDesk 当前注册发送视频流及解码回调，因此两端都要通过编码与解码探测。普通 H264 枚举和 H264Only 的协商集合不同。简单换成 H265 偏好还会保留 AV1 候选。
- `src/media/video/encode/video_encoder_factory.cpp` 和 `decode/video_decoder_factory.cpp` 有 macOS VideoToolbox、Windows Media Foundation 和可选 CUDA 路径。项目构建关闭 CUDA，当前 Linux 桌面缺少所需 HEVC 后端。关闭硬件时缺少与 OpenH264 对应的通用 HEVC 软件编码回退。
- 编码格式的选择发生在 Request 和 Grant 之前。后续若试用 HEVC，应在媒体协商前按实际方向检查能力，保留仅 H.264 的重建路径。需验证不支持的对端、运行中编码失败、丢包恢复、直连及中继首帧和分发条件。换编码器本身也无法补回 NV12 采集已丢失的色度细节。
