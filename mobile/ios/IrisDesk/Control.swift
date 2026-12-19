import Foundation

// Keep the C boundary identical to iris_protocol::Action. No hardware key
// events are synthesized from text while an input method is composing.
enum Control {
    case move(CGPoint)
    case button(CGPoint, UInt8, Bool)
    case scroll(Int32, Int32)
    case key(UInt16, Bool)
    case text(String)
    case release

    private static func coordinate(_ value: CGFloat) -> Int {
        Int((min(1, max(0, value)) * 65535).rounded())
    }

    func encode() throws -> String {
        let message: Any
        switch self {
        case let .move(point):
            message = ["Move": [Self.coordinate(point.x), Self.coordinate(point.y)]]
        case let .button(point, button, down):
            message = ["Button": [Self.coordinate(point.x), Self.coordinate(point.y),
                                  Int(button), down] as [Any]]
        case let .scroll(x, y):
            message = ["Wheel": [x, y]]
        case let .key(code, down):
            message = ["Key": [Int(code), down] as [Any]]
        case .text(let text):
            message = ["Text": text]
        case .release:
            message = "Release"
        }
        let data = try JSONSerialization.data(withJSONObject: message, options: .fragmentsAllowed)
        return String(decoding: data, as: UTF8.self)
    }

    static func shortcut(_ code: UInt16, command: Bool) -> [Control] {
        let stroke: [Control] = [.key(code, true), .key(code, false)]
        return command ? [.key(227, true)] + stroke + [.key(227, false)] : stroke
    }

    static func committedText(_ value: String) -> [Control] {
        var actions: [Control] = []
        var text = ""
        func flush() {
            guard !text.isEmpty else { return }
            actions.append(.text(text))
            text = ""
        }
        // The receiver accepts at most 255 UTF-8 bytes and rejects controls.
        // Unicode scalars keep the bound valid even for long composed sequences.
        for scalar in value.replacingOccurrences(of: "\r\n", with: "\n").unicodeScalars {
            switch scalar {
            case "\r", "\n", "\t":
                flush()
                actions += shortcut(scalar == "\t" ? 43 : 40, command: false)
            case _ where scalar.properties.generalCategory == .control:
                continue
            default:
                if text.utf8.count + scalar.utf8.count > 255 { flush() }
                text.unicodeScalars.append(scalar)
            }
        }
        flush()
        return actions
    }
}
