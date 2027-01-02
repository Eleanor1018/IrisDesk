import Foundation

/// Public desk credentials and legacy one-shot invitations have different
/// transports. Never reinterpret an incomplete device number as a LAN invite.
enum DeskEntry: Equatable {
    case device(id: String, pin: String)
    case legacy(String)

    private static let separators = CharacterSet.whitespacesAndNewlines
        .union(CharacterSet(charactersIn: "-－—"))

    fileprivate static func compact(_ raw: String) -> String {
        raw.components(separatedBy: separators).joined()
    }

    static func validID(_ id: String) -> Bool {
        let bytes = compact(id).utf8
        return bytes.count == 9 && bytes.allSatisfy { (48...57).contains($0) }
    }

    static func validPIN(_ pin: String) -> Bool {
        let bytes = compact(pin).utf8
        return bytes.count == 10 && bytes.allSatisfy {
            "23456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghjklmnpqrstuvwxyz".utf8.contains($0)
        }
    }

    static func code(id: String, pin: String) -> String? {
        guard validID(id), validPIN(pin) else { return nil }
        return "IRIS1-\(compact(id))-\(compact(pin).uppercased())"
    }

    private static let invitation = try! NSRegularExpression(pattern:
        #"(?<![A-Za-z0-9_])(?:[Ii][Rr][Ii][Ss]1[\s－—-]+([0-9]{3}[\s－—-]?[0-9]{3}[\s－—-]?[0-9]{3})[\s－—-]+([2-9A-HJ-NP-Za-hj-np-z]{5}[\s－—-]?[2-9A-HJ-NP-Za-hj-np-z]{5})(?![A-Za-z0-9_])|(?:WAN1-|iris-lan-v1\.)[A-Za-z0-9+/=._-]{7,}[A-Za-z0-9+/=_-])"#)

    // Remarks are displayed in the clear and may be saved. Reject even
    // multiple invites or an incomplete token, while allowing plain "iris1".
    static func containsCredential(_ value: String) -> Bool {
        value.utf8.count > 16_384 ||
        value.localizedCaseInsensitiveContains("IRIS1-") ||
        value.localizedCaseInsensitiveContains("iris-lan-v1.") ||
        value.localizedCaseInsensitiveContains("WAN1-") ||
        invitation.firstMatch(in: value, range: NSRange(value.startIndex..., in: value)) != nil
    }

    static func parse(_ raw: String) -> Self? {
        guard raw.utf8.count <= 16_384, !raw.utf8.contains(0) else { return nil }
        let matches = invitation.matches(in: raw, range: NSRange(raw.startIndex..., in: raw))
        guard matches.count == 1, let match = matches.first else { return nil }
        if let a = Range(match.range(at: 1), in: raw), let b = Range(match.range(at: 2), in: raw) {
            return .device(id: compact(String(raw[a])), pin: compact(String(raw[b])).uppercased())
        }
        guard let range = Range(match.range, in: raw) else { return nil }
        return .legacy(String(raw[range]))
    }
}

/// Inputs come from iris_mobile_endpoint, which canonicalizes WSS authorities.
enum DeskOrigin {
    static func base(_ endpoint: String) -> String? {
        guard endpoint.hasPrefix("wss://"), let authority = endpoint.dropFirst(6).split(
            separator: "/", omittingEmptySubsequences: false).first, !authority.isEmpty,
              !authority.contains(where: { "@?#%\\".contains($0) || $0.isWhitespace }) else { return nil }
        let root = "wss://" + authority
        return endpoint == root || isRoute(endpoint, for: root) ? root : nil
    }

    // The built-in gateway accepts device registration at the root, but
    // legacy WAN invitations require a saved route or explicit signal server.
    static func legacyServer(_ endpoint: String?, bundled: String?) -> String? {
        guard let endpoint, endpoint != bundled else { return nil }
        return endpoint
    }

    static func isRoute(_ endpoint: String, for base: String) -> Bool {
        let prefix = base + "/d/"
        guard endpoint.hasPrefix(prefix) else { return false }
        let token = endpoint.dropFirst(prefix.count).utf8
        return token.count == 64 && token.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
}

/// Transient only. Keep a typed PIN while correcting the ID, but never
/// submit an earlier target after an ambiguous or unsuccessful paste.
struct ConnectionDraft: Equatable {
    var deviceMode = true
    var id = ""
    var pin = ""
    var invite = ""
    var name = ""
    var error = ""

    var code: String? {
        guard error.isEmpty else { return nil }
        if deviceMode { return DeskEntry.code(id: id, pin: pin) }
        guard case .legacy(let code) = DeskEntry.parse(invite) else { return nil }
        return code
    }

    var remote: Bool { deviceMode || code?.hasPrefix("WAN1-") == true }

    // Only non-secret fields may outlive a connection attempt. A host can
    // consume a PIN before approval or before it has permission to capture.
    var retry: Self {
        var next = Self(deviceMode: deviceMode)
        if deviceMode && DeskEntry.validID(id) { next.id = id }
        if (remote || (!deviceMode && invite.isEmpty)) && !DeskEntry.containsCredential(name) {
            next.name = name
        }
        return next
    }

    // Keep only non-secret form fields while switching apps. Never restore
    // an unrecognized paste, PIN, or invitation from the background.
    var background: Self {
        var next = retry
        if deviceMode {
            let digits = DeskEntry.compact(id)
            if digits.utf8.count <= 9 && digits.utf8.allSatisfy({ (48...57).contains($0) }) {
                next.id = id
            }
        }
        return next
    }

    mutating func paste(_ text: String) {
        let previous = self
        error = ""
        id = ""
        pin = ""
        invite = ""
        name = ""
        switch DeskEntry.parse(text) {
        case let .device(number, password):
            deviceMode = true
            if previous.deviceMode && DeskEntry.compact(previous.id) == number {
                name = previous.name
            }
            id = number
            pin = password
        case let .legacy(token):
            deviceMode = false
            invite = token
        case nil:
            error = "请粘贴一组完整的连接信息。"
        }
    }
}
