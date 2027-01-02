import CryptoKit
import Foundation
import Security

struct SavedComputer: Identifiable, Equatable {
    let id: String
    let name: String
    let online: Bool
}

struct PairingError: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

// Only this type is persisted. Invites, approval codes, session state and
// presence are deliberately absent. The seed belongs to a single endpoint.
struct PairingProfile: Codable {
    let server: String
    let seed: Data
    private(set) var names: [String: String] = [:]

    static func prepare(server: String, existing: Self?) throws -> Self {
        if let existing {
            guard existing.server == server else {
                throw PairingError("请先移除已配对的电脑，再更换服务器。")
            }
            return existing
        }
        var bytes = Data(count: 32)
        let status = bytes.withUnsafeMutableBytes {
            SecRandomCopyBytes(kSecRandomDefault, $0.count, $0.baseAddress!)
        }
        guard status == errSecSuccess else { throw PairingError("无法创建设备身份。") }
        return Self(server: server, seed: bytes)
    }

    static func validName(_ name: String) -> Bool {
        validStoredName(name) && !DeskEntry.containsCredential(name)
    }

    // Never label an existing keychain profile as damaged just because the
    // current form rejects more kinds of accidental pastes.
    private static func validStoredName(_ name: String) -> Bool {
        !name.isEmpty && name.utf8.count <= 64 &&
        name == name.trimmingCharacters(in: .whitespacesAndNewlines) &&
        !name.localizedCaseInsensitiveContains("IRIS1-") && !name.contains("WAN1-") && !name.contains("iris-lan-v1.") &&
        name.rangeOfCharacter(from: .controlCharacters) == nil
    }

    private static func validKey(_ id: String) -> Bool {
        id.utf8.count == 64 && id.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }

    func adding(verified id: String, name alias: String, defaultName: String? = nil) throws -> Self {
        let name = alias.isEmpty && defaultName != nil ? names[id] ?? defaultName ?? "" : alias
        guard Self.validKey(id) else { throw PairingError("对方未提供可验证的设备身份，未保存配对。") }
        guard Self.validStoredName(name), alias.isEmpty || Self.validName(alias) else { throw PairingError("请设置有效的电脑名称。") }
        guard names.count < 128 || names[id] != nil else { throw PairingError("最多可保存 128 台电脑。") }
        var next = self
        next.names[id] = name
        return next
    }

    func removing(_ id: String) -> Self? {
        var next = self
        next.names.removeValue(forKey: id)
        return next.names.isEmpty ? nil : next
    }

    var valid: Bool {
        seed.count == 32 && !server.isEmpty && (1...128).contains(names.count) &&
        names.allSatisfy { Self.validKey($0.key) && Self.validStoredName($0.value) }
    }

    func computers(online: Set<String>) -> [SavedComputer] {
        names.map { SavedComputer(id: $0.key, name: $0.value, online: online.contains($0.key)) }
            .sorted { $0.name == $1.name ? $0.id < $1.id : $0.name < $1.name }
    }
}

// A reset prompt is tied to the exact unreadable item, never to an error
// returned by Security. Keep only a fingerprint while awaiting confirmation.
struct DamagedPairing: LocalizedError, Equatable {
    private let fingerprint: SHA256.Digest
    fileprivate init(_ data: Data) { fingerprint = SHA256.hash(data: data) }
    var errorDescription: String? { "本机配对信息损坏，无法读取已保存的电脑。" }

    func reset(read: () throws -> PairingProfile?, remove: () throws -> Void) throws -> PairingProfile? {
        do {
            return try read()
        } catch let current as DamagedPairing where current == self {
            try remove()
            return nil
        }
    }
}

// Serialized away from the display loop. A foreground reload cannot overtake
// an earlier confirmed update, even when the app backgrounds during the write.
enum PairingStore {
    case load
    case save(PairingProfile?)
    case reset(DamagedPairing)

    private static let queue = DispatchQueue(label: "app.irisdesk.pairing")
    private static let item: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "com.irisdesk.mobile.pairing.v1",
        kSecAttrAccount as String: "owner",
        kSecAttrSynchronizable as String: false,
    ]

    func run(_ done: @escaping @MainActor (Result<PairingProfile?, Error>) -> Void) {
        Self.queue.async {
            let result = Result { try self.perform() }
            DispatchQueue.main.async { done(result) }
        }
    }

    static func decode(status: OSStatus, data: Data?) throws -> PairingProfile? {
        if status == errSecItemNotFound { return nil }
        if status == errSecMissingEntitlement {
            throw PairingError("当前应用无法使用钥匙串，请检查应用签名。")
        }
        guard status == errSecSuccess, let data else {
            throw PairingError("无法读取配对信息，请解锁后重新打开应用。")
        }
        guard let profile = try? JSONDecoder().decode(PairingProfile.self, from: data),
              profile.valid else { throw DamagedPairing(data) }
#if os(iOS)
        guard ComputerDirectory.endpoint(profile.server) == profile.server else {
            throw DamagedPairing(data)
        }
#endif
        return profile
    }

    private static func read() throws -> PairingProfile? {
        var request = item
        request[kSecReturnData as String] = true
        var result: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &result)
        return try decode(status: status, data: result as? Data)
    }

    private static func remove() throws {
        let status = SecItemDelete(item as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw PairingError("无法移除配对信息。")
        }
    }

    private func perform() throws -> PairingProfile? {
        switch self {
        case .load:
            return try Self.read()
        case .reset(let damaged):
            return try damaged.reset(read: Self.read, remove: Self.remove)
        case .save(nil):
            try Self.remove()
            return nil
        case .save(let profile?):
            guard profile.valid else { throw PairingError("无法保存配对信息。") }
            let values: [String: Any] = [
                kSecValueData as String: try JSONEncoder().encode(profile),
                kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
            ]
            var status = SecItemUpdate(Self.item as CFDictionary, values as CFDictionary)
            if status == errSecItemNotFound {
                status = SecItemAdd(Self.item.merging(values) { _, value in value } as CFDictionary, nil)
            }
            guard status == errSecSuccess else { throw PairingError("无法保存配对信息。") }
            return profile
        }
    }
}

#if os(iOS)
@MainActor
final class ComputerDirectory {
    private struct Presence: Decodable {
        let connected: Bool
        let online: Set<String>
    }
    private let handle: OpaquePointer
    private var buffer = [CChar](repeating: 0, count: 16_384)

    nonisolated static func endpoint(_ raw: String) -> String? {
        var output = [CChar](repeating: 0, count: 256)
        guard !raw.utf8.contains(0), !raw.contains("WAN1-"), !raw.contains("iris-lan-v1."),
              iris_mobile_endpoint(raw, &output, output.count) > 0 else { return nil }
        return String(cString: output)
    }

    init?(_ profile: PairingProfile) {
        guard profile.valid else { return nil }
        let peers = profile.names.keys.joined(separator: ",")
        guard let handle = profile.seed.withUnsafeBytes({
            iris_mobile_directory($0.bindMemory(to: UInt8.self).baseAddress, profile.server, peers)
        }) else { return nil }
        self.handle = handle
    }

    deinit { iris_mobile_sign_out(handle) }

    func online() -> Set<String>? {
        let n = iris_mobile_snapshot(handle, &buffer, buffer.count)
        guard n > 0, n < buffer.count else { return nil }
        let presence = buffer.withUnsafeBytes {
            try? JSONDecoder().decode(Presence.self, from: Data($0.prefix(Int(n))))
        }
        guard let presence, presence.connected else { return nil }
        return presence.online
    }

    func dial(_ id: String) -> OpaquePointer? {
        guard online()?.contains(id) == true else { return nil }
        return iris_mobile_dial(handle, id, 1, 0)
    }
}
#endif

extension PairingProfile {
    // After the same key has authenticated and video is presented, the
    // service may rotate our route. Never transfer that key across origins.
    func bound(to route: String, origin: String) throws -> Self {
        guard DeskOrigin.isRoute(route, for: origin), DeskOrigin.base(server) == origin else {
            throw PairingError("服务器返回的设备身份不匹配，未保存配对。")
        }
        var next = Self(server: route, seed: seed)
        next.names = names
        return next
    }
}

#if os(iOS)
extension PairingStore {
    // Desk enrollment precedes approval. Reuse the local key after either
    // a cancelled attempt or the last contact being forgotten. A separate
    // keychain item per public origin never stores another device's PIN.
    static func prepareDesk(origin: String, existing: PairingProfile?,
                            done: @escaping @MainActor (Result<PairingProfile, Error>) -> Void) {
        queue.async {
            let result = Result { try deskIdentity(origin: origin, existing: existing) }
            DispatchQueue.main.async { done(result) }
        }
    }

    private static func deskIdentity(origin: String, existing: PairingProfile?) throws -> PairingProfile {
        if let existing {
            guard DeskOrigin.base(existing.server) == origin else {
                throw PairingError("已保存的电脑属于其他服务器，请先移除配对再切换。")
            }
            return existing
        }
        var key = item
        key[kSecAttrService as String] = "com.irisdesk.mobile.desk.v1"
        key[kSecAttrAccount as String] = origin
        var bytes: CFTypeRef?
        let read = key.merging([kSecReturnData as String: true]) { _, value in value }
        let status = SecItemCopyMatching(read as CFDictionary, &bytes)
        if status == errSecSuccess, let seed = bytes as? Data, seed.count == 32 {
            return PairingProfile(server: origin, seed: seed)
        }
        guard status == errSecItemNotFound else {
            throw PairingError("无法读取本机身份，请检查应用签名和钥匙串。")
        }
        let identity = try PairingProfile.prepare(server: origin, existing: nil)
        key[kSecValueData as String] = identity.seed
        key[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        guard SecItemAdd(key as CFDictionary, nil) == errSecSuccess else {
            throw PairingError("无法保存本机身份，请检查应用签名和钥匙串。")
        }
        return identity
    }
}
#endif
