import Foundation

@main
enum DeskTests {
    static func main() {
        let expected = DeskEntry.device(id: "012345678", pin: "ABCD234567")
        precondition(DeskEntry.parse("连接信息：iris1-012 345 678－abcd2-34567，谢谢") == expected)
        precondition(DeskEntry.code(id: "012 345 678", pin: "abcd2-34567") == "IRIS1-012345678-ABCD234567")
        for invalid in ["01234567", "0123456789", "012a45678", "０１２３４５６７８"] {
            precondition(!DeskEntry.validID(invalid))
        }
        for invalid in ["ABCD23456", "ABCD2345678", "ABCD123456", "ABCO234567", "ABCI234567"] {
            precondition(!DeskEntry.validPIN(invalid))
            precondition(DeskEntry.parse("IRIS1-012345678-" + invalid) == nil)
        }
        let code = "IRIS1-012345678-ABCD234567"
        precondition(DeskEntry.parse(code + " " + code) == nil)
        precondition(DeskEntry.parse(code + "\0") == nil)
        precondition(DeskEntry.parse("x" + code) == nil)
        for old in ["iris-lan-v1.abcabc123", "WAN1-123456789-ABCDEFGH.abc123"] {
            precondition(DeskEntry.parse("连接：\(old)！") == .legacy(old))
            precondition(DeskEntry.parse(code + " " + old) == nil)
        }
        let root = "wss://example.invalid:8443"
        let route = root + "/d/" + String(repeating: "ab", count: 32)
        precondition(DeskOrigin.base(root) == root && DeskOrigin.base(route) == root)
        precondition(!DeskOrigin.isRoute(route, for: root + "1"))
        for invalid in [root + "/custom", route + "/other", route + "0", "ws://host", "wss://a@b"] {
            precondition(DeskOrigin.base(invalid) == nil)
        }
        var draft = ConnectionDraft()
        draft.paste("连接信息 IRIS1-012345678-ABCD234567 谢谢")
        precondition(draft.code == "IRIS1-012345678-ABCD234567" && draft.remote)
        draft.name = "书房"
        var retry = draft.retry
        precondition(retry == ConnectionDraft(id: "012345678", name: "书房"))
        precondition(retry.code == nil && retry.pin.isEmpty && retry.invite.isEmpty)
        retry.pin = "ABCD234568"
        precondition(retry.code == "IRIS1-012345678-ABCD234568")
        precondition(retry.retry == draft.retry)
        draft.id = "01234567X"
        precondition(draft.code == nil && draft.pin == "ABCD234567")
        draft.id = "012345678"
        precondition(draft.code != nil)
        draft.paste("未识别")
        precondition(draft.code == nil && draft.pin.isEmpty && draft.id.isEmpty)
        draft.paste("iris-lan-v1.abcdef0123456789")
        precondition(!draft.remote && !draft.deviceMode && draft.code != nil)
        draft.paste("WAN1-abcdef0123456789")
        precondition(draft.remote && !draft.deviceMode && draft.code != nil)
        precondition(draft.retry.code == nil && !draft.retry.deviceMode)
        precondition(draft.retry.invite.isEmpty && draft.retry.pin.isEmpty)
        print("Desk entry and endpoint boundaries passed")
    }
}
