import CoreGraphics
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

// The layer and touch recognizers share one aspect-fitted desktop rectangle.
enum VideoGeometry {
    static func changedAspect(from a: CGSize, to b: CGSize) -> Bool {
        guard a.width > 0, a.height > 0 else { return false }
        guard b.width > 0, b.height > 0 else { return true }
        let first = a.width * b.height
        let second = b.width * a.height
        return abs(first - second) > max(first, second) * 0.01
    }

    static func point(_ location: CGPoint, in rect: CGRect, clamp: Bool) -> CGPoint? {
        guard rect.width > 1, rect.height > 1, rect.width.isFinite, rect.height.isFinite,
              rect.minX.isFinite, rect.minY.isFinite, location.x.isFinite, location.y.isFinite else { return nil }
        let u = (location.x - rect.minX) / rect.width
        let v = (location.y - rect.minY) / rect.height
        if !clamp && (!(0...1).contains(u) || !(0...1).contains(v)) { return nil }
        return CGPoint(x: min(max(u, 0), 1), y: min(max(v, 0), 1))
    }

    // Preserve the desktop point under the viewport center as the keyboard
    // changes its height, constrained to the new scrollable extent.
    static func offset(centering anchor: CGPoint, in video: CGRect, viewport: CGSize,
                       zoom: CGFloat) -> CGPoint {
        let x = (video.minX + video.width * anchor.x) * zoom - viewport.width / 2
        let y = (video.minY + video.height * anchor.y) * zoom - viewport.height / 2
        return CGPoint(x: min(max(x, 0), viewport.width * (zoom - 1)),
                       y: min(max(y, 0), viewport.height * (zoom - 1)))
    }

    // Redraw at source detail when zoom settles. Bound drawable memory even
    // for a tall phone displaying a wide desktop with large letterbox areas.
    static func drawableSize(canvas: CGSize, video: CGSize, zoom: CGFloat) -> CGSize {
        guard canvas.width > 0, canvas.height > 0, zoom > 1 else { return canvas }
        let sourceScale = max(video.width / canvas.width, video.height / canvas.height)
        let pixelBudget = sqrt(8_294_400 / (canvas.width * canvas.height))
        let factor = max(1, min(zoom, sourceScale, pixelBudget))
        return CGSize(width: (canvas.width * factor).rounded(), height: (canvas.height * factor).rounded())
    }
}
