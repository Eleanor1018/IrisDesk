import Combine
import UIKit

enum SessionPhase: Equatable { case idle, connecting, presenting, streaming }

private struct Status: Decodable {
    enum Phase: String, Decodable { case connecting, waiting, granted, streaming, ended, error }
    let phase: Phase
    let checkCode: String
    let message: String
    let control: Bool
    let epoch: UInt32
    let peerId: String

    static func read(_ handle: OpaquePointer) throws -> Status {
        var buffer = [CChar](repeating: 0, count: 2048)
        let count = iris_mobile_status(handle, &buffer, buffer.count)
        guard count > 0, count < buffer.count else { throw CocoaError(.fileReadCorruptFile) }
        return try buffer.withUnsafeBytes {
            try JSONDecoder().decode(Status.self, from: Data($0.prefix(Int(count))))
        }
    }
}

// All borrow operations are confined to the main actor. The only blocking
// call joins the worker after it has been detached from the display clock.
private final class Peer {
    let handle: OpaquePointer

    init(_ handle: OpaquePointer) { self.handle = handle }

    deinit {
        iris_mobile_stop(handle)
        let address = UInt(bitPattern: handle)
        DispatchQueue.global(qos: .utility).async {
            iris_mobile_close(OpaquePointer(bitPattern: address))
        }
    }
}

@MainActor
private final class DisplayClock: NSObject {
    weak var owner: SessionController?

    @objc func tick(_ link: CADisplayLink) {
        guard let owner else {
            link.invalidate()
            return
        }
        owner.refresh(at: link.timestamp)
    }
}

@MainActor
final class SessionController: ObservableObject {
    @Published private(set) var phase: SessionPhase = .idle
    @Published private(set) var checkCode = ""
    @Published private(set) var errorMessage = ""
    @Published private(set) var canControl = false
    @Published private(set) var epoch: UInt32 = 1

    private var peer: Peer?
    private var renderer: VideoRenderer?
    private weak var surface: VideoSurface?
    private var link: CADisplayLink?
    private var nextPoll: CFTimeInterval = 0
    private var acknowledged = false

    func start(invite: String, server: String) {
        guard phase == .idle else { return }
        let code = invite.trimmingCharacters(in: .whitespacesAndNewlines)
        let url = server.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !code.isEmpty, !code.utf8.contains(0), !url.utf8.contains(0),
              let handle = iris_mobile_open(url, code, "", 1, 0) else {
            errorMessage = "请检查邀请码和信令服务器地址。"
            return
        }
        errorMessage = ""
        peer = Peer(handle)
        phase = .connecting
        nextPoll = 0

        let clock = DisplayClock()
        clock.owner = self
        let displayLink = CADisplayLink(target: clock, selector: #selector(DisplayClock.tick))
        displayLink.preferredFramesPerSecond = 60
        displayLink.add(to: .main, forMode: .common)
        link = displayLink
    }

    func attach(_ view: VideoSurface) {
        surface = view
        renderer?.attach(view)
    }

    func stop() {
        link?.invalidate()
        link = nil
        peer = nil
        surface = nil
        resetMedia()
        epoch = 1
        phase = .idle
    }

    private func resetMedia() {
        renderer = nil
        canControl = false
        acknowledged = false
        checkCode = ""
        nextPoll = 0
    }

    private func fail(_ reason: String) {
        stop()
        errorMessage = reason.isEmpty ? "连接已中断，请重新邀请。" : reason
    }

    private func update(_ status: Status) throws {
        if status.epoch != epoch {
            resetMedia()
            epoch = status.epoch
            phase = .connecting
        }
        if checkCode != status.checkCode { checkCode = status.checkCode }
        switch status.phase {
        case .connecting, .waiting:
            break
        case .granted:
            if renderer == nil {
                renderer = try VideoRenderer()
                if let surface { renderer?.attach(surface) }
                phase = .presenting
            }
        case .streaming:
            guard acknowledged else { return fail("首帧未确认，已停止连接。") }
            if phase != .streaming { phase = .streaming }
            if canControl != status.control { canControl = status.control }
        case .error:
            fail(status.message)
        case .ended:
            stop()
        }
    }

    fileprivate func refresh(at time: CFTimeInterval) {
        guard let peer else { return }
        if time >= nextPoll {
            nextPoll = time + 0.12
            do {
                try update(Status.read(peer.handle))
            } catch {
                return fail("无法读取会话状态或初始化 Metal。")
            }
        }
        guard let renderer, let surface, UIApplication.shared.applicationState == .active else { return }
        do {
            try renderer.draw(peer.handle, epoch: epoch, on: surface, awaitingFirst: !acknowledged) {
                [weak self, weak peer, weak surface, epoch] in
                guard let self, let peer, let surface, self.peer === peer, self.surface === surface,
                      self.epoch == epoch, surface.window != nil,
                      UIApplication.shared.applicationState == .active,
                      self.phase == .presenting, !self.acknowledged else { return }
                self.nextPoll = 0
                if iris_mobile_presented_at(peer.handle, epoch) == 0 { self.acknowledged = true }
            }
        } catch {
            fail("无法显示远程画面。")
        }
    }

    private func send(_ action: Control) {
        guard phase == .streaming, canControl, let peer else { return }
        if UIApplication.shared.applicationState != .active {
            // A scene interruption must still be able to release modifiers.
            guard case .release = action else { return }
        }
        guard let json = try? action.encode() else { return fail("无法编码远程操作。") }
        switch iris_mobile_input_at(peer.handle, epoch, json) {
        case 0: break
        case -2:
            // The transport advanced between polls. Drop the rest of this
            // gesture or chord and wait for a fresh grant and displayed frame.
            resetMedia()
            phase = .connecting
        default:
            if case .move = action { return }
            fail("远程输入中断，已停止连接。")
        }
    }

    func suspendInput() { send(.release) }
    func move(_ point: CGPoint) { send(.move(point)) }
    func button(_ point: CGPoint, button: UInt8, down: Bool) { send(.button(point, button, down)) }
    func scroll(x: Int32, y: Int32) { send(.scroll(x, y)) }
    func sendText(_ text: String) { Control.committedText(text).forEach(send) }
    func shortcut(_ code: UInt16, command: Bool = false) {
        Control.shortcut(code, command: command).forEach(send)
    }
}
