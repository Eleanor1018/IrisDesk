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
    @Published private(set) var phase: SessionPhase = .idle {
        didSet {
            guard (oldValue == .idle) != (phase == .idle) else { return }
            // Keep the screen awake only for an active foreground attempt.
            // Manual lock/backgrounding still stops the session.
            UIApplication.shared.isIdleTimerDisabled = phase != .idle
        }
    }
    @Published private(set) var preparingScreen = false
    @Published private(set) var checkCode = ""
    @Published private(set) var errorMessage = ""
    @Published private(set) var storageWarning = ""
    @Published var trackpad = false
    @Published private(set) var canControl = false
    @Published private(set) var epoch: UInt32 = 1

    @Published private(set) var computers: [SavedComputer] = []
    @Published private(set) var directoryMessage = ""
    @Published private var damagedPairing: DamagedPairing?
    var canResetPairing: Bool { active && phase == .idle && damagedPairing != nil }
    private static let bundledOrigin: String? = {
        guard let host = Bundle.main.object(forInfoDictionaryKey: "IrisDeskServiceAuthority") as? String,
              !host.isEmpty, !host.contains("/"), let base = ComputerDirectory.endpoint("wss://" + host),
              DeskOrigin.base(base) == base else { return nil }
        return base
    }()
    var hasServer: Bool { profile != nil || Self.bundledOrigin != nil }

    func hasServer(forDeviceID device: Bool) -> Bool {
        if device { return profile.flatMap { DeskOrigin.base($0.server) } != nil || Self.bundledOrigin != nil }
        return DeskOrigin.legacyServer(profile?.server, bundled: Self.bundledOrigin) != nil
    }

    func retainedServer(_ address: String) -> String {
        // A custom path can contain private credentials. Keep only a bare
        // validated authority in memory, never persist a draft to defaults.
        let raw = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let endpoint = ComputerDirectory.endpoint(raw),
              DeskOrigin.base(endpoint) == endpoint else { return "" }
        return endpoint
    }
    private var enrollment: UUID?

    private var active = false
    private var storageReady = false
    private var generation = 0
    private var profile: PairingProfile?
    private var pairing: (profile: PairingProfile, name: String, origin: String?, defaultName: String?)?
    private var directory: ComputerDirectory?
    private var presence: Task<Void, Never>?
    private var lastOnline: Set<String>?

    private var peer: Peer?
    private var renderer: VideoRenderer?
    private weak var surface: VideoSurface?
    private var link: CADisplayLink?
    private var nextPoll: CFTimeInterval = 0
    @Published private var acknowledged = false
    var confirmingPairing: Bool { acknowledged && pairing?.origin != nil }

    func clearAttemptError() {
        if phase == .idle && !errorMessage.isEmpty { errorMessage = "" }
    }

    func foreground(_ value: Bool) {
        guard active != value else { return }
        active = value
        if active {
            store(.load)
        } else {
            stop()
            generation &+= 1
            storageReady = false
            damagedPairing = nil
            install(nil)
        }
    }

    // Only the destructive confirmation action calls this method.
    func resetPairing() {
        guard canResetPairing, let damagedPairing,
              UIApplication.shared.applicationState == .active else { return }
        errorMessage = ""
        store(.reset(damagedPairing))
    }

    private func store(_ operation: PairingStore) {
        generation &+= 1
        storageReady = false
        damagedPairing = nil
        operation.run { [weak self, generation] result in
            guard let self, self.active, self.generation == generation else { return }
            switch result {
            case .success(let next):
                self.storageReady = true
                self.storageWarning = ""
                self.install(next)
            case .failure(let error):
                // A failed read must never be treated as an empty keychain.
                if case .save = operation { self.storageReady = true }
                self.damagedPairing = error as? DamagedPairing
                self.storageWarning = error.localizedDescription
            }
        }
    }

    private func install(_ next: PairingProfile?) {
        presence?.cancel()
        presence = nil
        directory = nil
        profile = next
        lastOnline = nil
        computers = next?.computers(online: []) ?? []
        directoryMessage = ""
        guard let next else { return }
        directory = ComputerDirectory(next)
        guard directory != nil else {
            directoryMessage = "无法连接设备目录。"
            return
        }
        presence = Task { [weak self] in
            while !Task.isCancelled {
                guard self != nil else { return }
                self?.pollDirectory()
                try? await Task.sleep(nanoseconds: 1_000_000_000)
            }
        }
    }

    private func pollDirectory() {
        // The directory socket stays live during streaming, but the roster
        // is visible only on the home screen. Keep it out of the frame loop.
        guard phase == .idle, let profile, let directory else { return }
        let online = directory.online()
        if lastOnline != online {
            lastOnline = online
            computers = profile.computers(online: online ?? [])
        }
        let message = online == nil ? "正在连接设备目录…" : ""
        if directoryMessage != message { directoryMessage = message }
    }

    func forget(_ id: String) {
        guard active, phase == .idle, storageReady, let profile, profile.names[id] != nil else { return }
        errorMessage = ""
        store(.save(profile.removing(id)))
    }

    func dial(_ id: String) {
        guard active, phase == .idle, storageReady, profile?.names[id] != nil else { return }
        guard let handle = directory?.dial(id) else {
            pollDirectory()
            errorMessage = "电脑已离线或正在连接，请稍后重试。"
            return
        }
        begin(handle)
    }

    func start(invite: String, server: String, name: String = "") {
        guard active, phase == .idle else { return }
        let code = invite.trimmingCharacters(in: .whitespacesAndNewlines)
        let address = server.trimmingCharacters(in: .whitespacesAndNewlines)
        let alias = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if code.hasPrefix("IRIS1-") {
            guard case .device(let number, let pin) = DeskEntry.parse(code),
                  DeskEntry.code(id: number, pin: pin) == code else {
                errorMessage = "请检查设备 ID 和验证码。"
                return
            }
            startDesk(code: code, number: number, server: address, alias: alias)
            return
        }
        let wan = code.hasPrefix("WAN1-")
        guard !code.isEmpty, !code.utf8.contains(0) else {
            errorMessage = "请检查共享码。"
            return
        }
        var url = ""
        if wan {
            let requested = address.isEmpty ? profile?.server : ComputerDirectory.endpoint(address)
            guard let endpoint = DeskOrigin.legacyServer(requested, bundled: Self.bundledOrigin) else {
                errorMessage = "请在设置中填写共享码对应的信令服务器地址。"
                return
            }
            url = endpoint
        }
        let opened: OpaquePointer?
        if wan && !alias.isEmpty {
            guard storageReady else { errorMessage = "配对信息暂不可用，请稍后再试。"; return }
            guard PairingProfile.validName(alias) else { errorMessage = "请检查电脑名称。"; return }
            do {
                let identity = try PairingProfile.prepare(server: url, existing: profile)
                opened = identity.seed.withUnsafeBytes {
                    iris_mobile_pair($0.bindMemory(to: UInt8.self).baseAddress, url, code, 1, 0)
                }
                if opened != nil { pairing = (identity, alias, nil, nil) }
            } catch {
                errorMessage = error.localizedDescription
                return
            }
        } else {
            opened = iris_mobile_open(url, code, "", 1, 0)
        }
        guard let handle = opened else {
            errorMessage = "请检查共享码和服务器地址。"
            return
        }
        begin(handle)
    }

    private func startDesk(code: String, number: String, server: String, alias: String) {
        guard storageReady else {
            if storageWarning.isEmpty { errorMessage = "配对信息暂不可用，请稍后再试。" }
            return
        }
        let saved = profile.flatMap { DeskOrigin.base($0.server) }
        let requested = server.isEmpty ? saved ?? Self.bundledOrigin ?? "" : server
        guard !requested.dropFirst(6).dropLast(requested.hasSuffix("/") ? 1 : 0).contains("/"),
              let origin = ComputerDirectory.endpoint(requested), DeskOrigin.base(origin) == origin else {
            errorMessage = "请在设置中填写服务器的 WSS 基础地址。"
            return
        }
        guard alias.isEmpty || PairingProfile.validName(alias) else {
            errorMessage = "请检查电脑名称。"
            return
        }
        let attempt = UUID()
        enrollment = attempt
        errorMessage = ""
        phase = .connecting
        PairingStore.prepareDesk(origin: origin, existing: profile) { [weak self] result in
            guard let self, self.enrollment == attempt else { return }
            self.enrollment = nil
            guard self.active, UIApplication.shared.applicationState == .active else {
                self.stop()
                return
            }
            do {
                let identity = try result.get()
                let opened = identity.seed.withUnsafeBytes {
                    iris_mobile_pair($0.bindMemory(to: UInt8.self).baseAddress, identity.server, code, 1, 0)
                }
                guard let opened else { return self.fail("请检查设备 ID、验证码和服务器。") }
                self.pairing = (identity, alias, origin, "电脑 " + number.suffix(4))
                self.begin(opened)
            } catch {
                self.fail(error.localizedDescription)
            }
        }
    }

    private func begin(_ handle: OpaquePointer) {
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
        enrollment = nil
        link?.invalidate()
        link = nil
        peer = nil
        pairing = nil
        resetMedia()
        epoch = 1
        trackpad = false
        phase = .idle
        if active { pollDirectory() }
    }

    private func resetMedia() {
        // The new epoch creates a new SwiftUI surface. Even when a poll
        // skips directly to its grant, never draw on the previous layer.
        surface = nil
        renderer = nil
        canControl = false
        acknowledged = false
        preparingScreen = false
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
        // The worker clears the comparison code on PreparingScreen. The
        // renderer is created only on a subsequent verified grant.
        let preparing = status.phase == .waiting && status.checkCode.isEmpty
        if preparingScreen != preparing { preparingScreen = preparing }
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
            if let request = pairing {
                pairing = nil
                do {
                    var identity = request.profile
                    if let origin = request.origin {
                        var buffer = [CChar](repeating: 0, count: 256)
                        guard let peer, iris_mobile_desk_endpoint(peer.handle, &buffer, buffer.count) > 0 else {
                            throw PairingError("未取得本机设备凭据，未保存配对。")
                        }
                        identity = try identity.bound(to: String(cString: buffer), origin: origin)
                    }
                    let next = try identity.adding(verified: status.peerId, name: request.name,
                                                   defaultName: request.defaultName)
                    store(.save(next))
                } catch {
                    storageWarning = error.localizedDescription
                }
            }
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
            // The worker may have published a terminal reason or a
            // revocation between display polls. Preserve that transition.
            if let latest = try? Status.read(peer.handle),
               latest.phase != .streaming || latest.epoch != epoch || !latest.control {
                do { try update(latest) }
                catch { fail("无法读取会话状态或初始化 Metal。") }
                return
            }
            fail("远程输入中断，已停止连接。")
        }
    }

    func suspendInput() { send(.release) }

    // A retired recognizer must never pick up a new peer, even if the next
    // call also starts at epoch 1. This includes its final Release.
    func sendPointer(_ actions: [Control], from view: VideoSurface, epoch: UInt32) {
        guard self.epoch == epoch, surface === view else { return }
        actions.forEach(send)
    }

    // Keep the editable draft on a rejected commit. A full paste queue
    // must not tear down the video or leave half a key chord on the host.
    func sendText(_ text: String) -> String? {
        guard phase == .streaming, canControl, let peer,
              UIApplication.shared.applicationState == .active else { return "当前无法输入。" }
        var utf8 = text
        let result = utf8.withUTF8 { bytes in
            iris_mobile_text_at(peer.handle, epoch, bytes.baseAddress, bytes.count)
        }
        switch result {
        case 0: return nil
        case -3: return "正在发送上一段文字，请稍后重试。"
        case -4: return "文字过长，请分段发送。"
        case -5: return "文字包含不支持的字符，请修改后重试。"
        default: return "当前无法输入，请检查连接和控制权限。"
        }
    }
    func shortcut(_ code: UInt16, command: Bool = false) {
        Control.shortcut(code, command: command).forEach(send)
    }
}
