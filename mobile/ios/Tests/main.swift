import Foundation

// Run as a host executable. No peer, keychain, clipboard or input device.
func verify(_ action: Control, _ expected: String) throws {
    let encoded = try action.encode()
    precondition(encoded == expected, "unexpected control encoding")
}

try verify(.button(CGPoint(x: 0.5, y: 1), 2, true), #"{"Button":[32768,65535,2,true]}"#)
try verify(.move(CGPoint(x: -0.2, y: 1.1)), #"{"Move":[0,65535]}"#)
try verify(.scroll(2, -1), #"{"Wheel":[2,-1]}"#)
try verify(.release, #""Release""#)
let shortcut = Control.shortcut(6, command: true)
precondition(shortcut.count == 4)
try verify(shortcut[0], #"{"Key":[227,true]}"#)
try verify(shortcut[1], #"{"Key":[6,true]}"#)
try verify(shortcut[2], #"{"Key":[6,false]}"#)
try verify(shortcut[3], #"{"Key":[227,false]}"#)
let input = String(repeating: "雪🌈", count: 200)
let chunks = Control.committedText(input)
let restored = chunks.map { item -> String in
    guard case .text(let value) = item else { fatalError() }
    precondition(!value.isEmpty && value.utf8.count <= 255)
    return value
}.joined()
precondition(restored == input)
let mixed = Control.committedText("中文\r\n\t\u{1B}")
precondition(mixed.count == 5)
try verify(mixed[0], #"{"Text":"中文"}"#)
try verify(mixed[1], #"{"Key":[40,true]}"#)
try verify(mixed[4], #"{"Key":[43,false]}"#)
print("Control encoding checks passed")

let video = CGRect(x: 0, y: 300, width: 400, height: 200)
precondition(VideoGeometry.point(CGPoint(x: 100, y: 299), in: video, clamp: false) == nil)
precondition(VideoGeometry.point(CGPoint(x: 0, y: 300), in: video, clamp: false) == .zero)
precondition(VideoGeometry.point(CGPoint(x: 400, y: 500), in: video, clamp: false) == CGPoint(x: 1, y: 1))
precondition(VideoGeometry.point(CGPoint(x: 200, y: 700), in: video, clamp: true) == CGPoint(x: 0.5, y: 1))
precondition(VideoGeometry.point(CGPoint(x: CGFloat.nan, y: 300), in: video, clamp: true) == nil)
let canvas = CGSize(width: 1000, height: 2000)
let fullHD = CGSize(width: 1920, height: 1080)
precondition(VideoGeometry.drawableSize(canvas: canvas, video: fullHD, zoom: 1) == canvas)
precondition(VideoGeometry.drawableSize(canvas: canvas, video: fullHD, zoom: 4) == CGSize(width: 1920, height: 3840))
let bounded = VideoGeometry.drawableSize(canvas: canvas, video: CGSize(width: 7680, height: 4320), zoom: 4)
precondition(bounded.width * bounded.height < 8_300_000)
print("Video geometry checks passed")

#if IRIS_PAIRING_TESTS
import Security
// Pass -D IRIS_PAIRING_TESTS and include IrisDesk/Pairing.swift in the host
// compile. Profile checks are in memory and never open the user's keychain.
let server = "wss://example.invalid:443"
let draft = try PairingProfile.prepare(server: server, existing: nil)
precondition(!draft.valid && draft.seed.count == 32)
let id = String(repeating: "a", count: 64)
let first = try draft.adding(verified: id, name: "我的 Mac")
let reused = try PairingProfile.prepare(server: server, existing: first)
precondition(first.valid && first.seed == reused.seed)
precondition((try? PairingProfile.prepare(server: server + "/other", existing: first)) == nil)
for invalid in ["", String(id.dropLast()), id.uppercased(), id + ","] {
    precondition((try? first.adding(verified: invalid, name: "Mac")) == nil)
}
for invalid in ["", " ", "Mac\0", "WAN1-abc", "iris-lan-v1.abc", String(repeating: "雁", count: 22)] {
    precondition((try? first.adding(verified: id, name: invalid)) == nil)
}
let data = try JSONEncoder().encode(first)
let fields = try JSONSerialization.jsonObject(with: data) as! [String: Any]
precondition(Set(fields.keys) == ["server", "seed", "names"])
let restoredProfile = try JSONDecoder().decode(PairingProfile.self, from: data)
precondition(restoredProfile.seed == first.seed && restoredProfile.names == first.names)
precondition(restoredProfile.computers(online: [id]) == [SavedComputer(id: id, name: "我的 Mac", online: true)])
precondition(restoredProfile.computers(online: []).allSatisfy { !$0.online })
precondition(first.removing(id) == nil)
var many = first
for i in 1..<128 {
    many = try many.adding(verified: String(format: "%064x", i), name: "Mac")
}
precondition(many.valid && many.names.count == 128)
precondition((try? many.adding(verified: String(repeating: "b", count: 64), name: "Mac")) == nil)
let renamed = try many.adding(verified: id, name: "家里")
precondition(renamed.names.count == 128 && renamed.names[id] == "家里")
precondition(renamed.removing(id)?.names.count == 127)
let initialRoute = server + "/d/" + id
let rotatedRoute = server + "/d/" + String(repeating: "b", count: 64)
let enrolled = try first.bound(to: initialRoute, origin: server)
let rotated = try enrolled.bound(to: rotatedRoute, origin: server)
precondition(rotated.server == rotatedRoute && rotated.names == first.names && rotated.seed == first.seed)
precondition((try? enrolled.bound(to: server, origin: server)) == nil)
let other = "wss://other.invalid"
precondition((try? enrolled.bound(to: other + "/d/" + id, origin: server)) == nil)
precondition((try? enrolled.bound(to: other + "/d/" + id, origin: other)) == nil)
let kept = try rotated.adding(verified: id, name: "", defaultName: "电脑 1234")
precondition(kept.names == first.names)
let named = try kept.adding(verified: id, name: "书房", defaultName: "电脑 1234")
precondition(named.names[id] == "书房")
let fresh = try draft.adding(verified: id, name: "", defaultName: "电脑 1234")
precondition(fresh.names[id] == "电脑 1234")
print("Pairing profile checks passed")

func damage(_ bytes: Data) -> DamagedPairing {
    do {
        _ = try PairingStore.decode(status: errSecSuccess, data: bytes)
    } catch let error as DamagedPairing {
        return error
    } catch {}
    fatalError("A successfully read but invalid item should be recoverable")
}
let invalid = damage(Data("invalid".utf8))
let emptyProfile = damage(try JSONEncoder().encode(draft))
precondition(invalid != emptyProfile)
let absent = try PairingStore.decode(status: errSecItemNotFound, data: nil)
precondition(absent == nil)
var deletes = 0
func remove() { deletes += 1 }
for status in [errSecInteractionNotAllowed, errSecMissingEntitlement, errSecNotAvailable, errSecDecode, errSecSuccess] {
    do {
        _ = try invalid.reset(read: {
            try PairingStore.decode(status: status, data: status == errSecSuccess ? nil : Data())
        }, remove: remove)
        fatalError("Unexpected keychain success")
    } catch is PairingError {}
}
let replacement = try invalid.reset(read: { try PairingStore.decode(status: errSecSuccess, data: data) },
                                    remove: remove)
precondition(replacement?.names == first.names)
do {
    _ = try invalid.reset(read: { throw emptyProfile }, remove: remove)
    fatalError("Reset approval cannot cover a different item")
} catch let current as DamagedPairing { precondition(current == emptyProfile) }
precondition(deletes == 0)
let cleared = try invalid.reset(read: { throw damage(Data("invalid".utf8)) }, remove: remove)
precondition(cleared == nil && deletes == 1)
print("Pairing recovery checks passed")
#endif
