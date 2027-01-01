import Foundation

/// Public desk credentials and legacy one-shot invitations have different
/// transports. Never reinterpret an incomplete device number as a LAN invite.
enum DeskEntry: Equatable {
    case device(id: String, pin: String)
    case legacy(String)

    private static let separators = CharacterSet.whitespacesAndNewlines
        .union(CharacterSet(charactersIn: "-－—"))

    private static func compact(_ raw: String) -> String {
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
        #"(?<![A-Za-z0-9_])(?:[Ii][Rr][Ii][Ss]1[\s－—-]+([0-9]{3}[\s－—-]?[0-9]{3}[\s－—-]?[0-9]{3})[\s－—-]+([2-9A-HJ-NP-Za-hj-np-z]{5}[\s－—-]?[2-9A-HJ-NP-Za-hj-np-z]{5})(?![A-Za-z0-9_])|(?:WAN1-|iris-lan-v1\.)[A-Za-z0-9+/=._-]{8,})"#)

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

    static func isRoute(_ endpoint: String, for base: String) -> Bool {
        let prefix = base + "/d/"
        guard endpoint.hasPrefix(prefix) else { return false }
        let token = endpoint.dropFirst(prefix.count).utf8
        return token.count == 64 && token.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
}
