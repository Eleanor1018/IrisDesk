# 运行边界

```mermaid
flowchart TD
  UI[React · Material 3] <-->|Tauri commands / status| S[单一会话所有者]
  S -->|采集许可| C[ScreenCaptureKit / DXGI / X11]
  C -->|NV12 最新帧| M[MiniRTC · H.264 · DTLS-SRTP]
  S <-->|ICE / 信令| M
  M -->|解码帧| V[SDL3 · Metal / D3D11]
  V -->|本地输入| S
  S <-->|有序控制 / 最新位置| M
  S -->|确认授权后| I[Enigo]
  S --> D[SQLite · 设备偏好]
```

局域网采用一次性邀请码和加密信令。外网采用自托管 CrossDesk Server 的 WSS 和临时 TURN 凭据。音视频及数据都必须协商 SRTP。控制端和被控端复用同一程序，连接成功不代表允许采集或输入。结束后销毁当前代次的回调上下文与授权。每次新会话都要确认。

## 验收顺序

1. P0 验证跨语言资源归还、窗口销毁与重新打开。
2. P1 在 Mac 和 Windows 之间交换主控角色，记录双向首帧。
3. P2 验证快捷键、中文输入、失焦及断开时释放按键。
4. P3 记录真实编码器、解码器、分辨率、帧率和高 DPI 下文字表现。
5. P4 用不同网络分别验证 P2P 和强制 TURN，每个方向各做 20 次。断线后旧输入失效。
6. P5 走完新装、邀请、拒绝、允许、撤销、设备管理和退出流程。
7. P6 加入 Linux，重复每个操作系统组合的双向测试。
