// Match the desktop's keyboard page (USB HID 0x07). Left Command / Control
// translation belongs to the receiving desktop. Never derive keys from text.
struct HardwareKeys {
    private var down: [UInt16] = []
    private var inferred: Set<UInt16> = []
    private(set) var repeating: UInt16?

    static func isModifier(_ code: UInt16) -> Bool { (224...231).contains(code) }

    private static func supported(_ code: UInt16) -> Bool {
        switch code {
        case 4...101, 103...115, 135...152, 224...231: return true
        default: return false // power, consumer keys and reserved usages
        }
    }

    // The low two bits identify Control, Shift, Option, Command on either side.
    private static func sideIndependent(_ code: UInt16) -> UInt16 { code & ~4 }

    private func reserved(_ code: UInt16, modifiers: Set<UInt16>) -> Bool {
        let physical = down.filter { Self.isModifier($0) && !inferred.contains($0) }
        let flags = modifiers.union(physical.map(Self.sideIndependent))
        // Input source, Home, app switcher, Spotlight and screenshot shortcuts.
        if code == 44 && flags.contains(224) { return true }
        guard flags.contains(227) else { return false }
        return [11, 43, 44].contains(code) || (flags.contains(225) && (32...34).contains(code))
    }

    func contains(_ code: UInt16) -> Bool { down.contains(code) }

    // nil means UIKit keeps the event. An empty result consumes a duplicate.
    mutating func begin(_ code: UInt16, modifiers: Set<UInt16> = []) -> [Control]? {
        guard Self.supported(code) else { return nil }
        if down.contains(code) {
            inferred.remove(code)
            return []
        }
        var actions: [Control] = []
        if Self.isModifier(code) {
            if Self.sideIndependent(code) != 225 { repeating = nil }
        } else {
            guard !reserved(code, modifiers: modifiers) else { return nil }
            for key in inferred.subtracting(modifiers).sorted() {
                down.removeAll { $0 == key }
                inferred.remove(key)
                actions.append(.key(key, false))
            }
            // A modifier may already have been held when the video gained
            // focus. Supply it once, without doubling a physical right key.
            for key in modifiers.sorted() where (224...227).contains(key) {
                if down.contains(where: { Self.isModifier($0) && Self.sideIndependent($0) == key }) { continue }
                inferred.insert(key)
                down.append(key)
                actions.append(.key(key, true))
            }
            // Arm only on the original down. Releasing Command before C
            // must never start typing C over a remote selection.
            let shortcut = down.contains { Self.isModifier($0) && Self.sideIndependent($0) != 225 }
            repeating = !shortcut && Self.canRepeat(code) ? code : nil
        }
        down.append(code)
        actions.append(.key(code, true))
        return actions
    }

    mutating func end(_ code: UInt16) -> [Control]? {
        var key = code
        if Self.isModifier(code), !down.contains(code), inferred.contains(Self.sideIndependent(code)) {
            key = Self.sideIndependent(code)
        }
        guard let index = down.firstIndex(of: key) else { return nil }
        down.remove(at: index)
        if repeating == key { repeating = nil }
        inferred.remove(key)
        var actions: [Control] = [.key(key, false)]
        if !inferred.isEmpty && down.allSatisfy(Self.isModifier) {
            for modifier in down.reversed() where inferred.contains(modifier) {
                actions.append(.key(modifier, false))
            }
            down.removeAll(where: inferred.contains)
            inferred.removeAll()
        }
        return actions
    }

    // Excludes toggles, function keys, Enter and Escape.
    private static func canRepeat(_ key: UInt16) -> Bool {
        switch key {
        case 4...39, 42, 44...56, 74...82, 89...99: return true
        default: return false
        }
    }

    mutating func cancel() -> [Control] {
        let actions = down.reversed().map { Control.key($0, false) }
        self = Self()
        return actions
    }
}

#if canImport(UIKit)
import UIKit

@MainActor
final class HardwareKeyboard {
    var isActive: (() -> Bool)?
    var send: (([Control]) -> Void)?

    private var keys = HardwareKeys()
    private var repeating: Task<Void, Never>?

    // Called only by the video responder. UITextField remains the sole owner
    // of composition. Do not register global commands or override system keys.
    func handle(_ presses: Set<UIPress>, phase: UIPress.Phase) -> Set<UIPress> {
        guard isActive?() == true, let send else {
            cancel()
            return presses
        }
        var remaining = presses
        var events: [Control] = []
        let previous = keys.repeating
        // UIPressesEvent contains an unordered set. Establish modifiers before
        // the ordinary keys, and release them in the opposite order.
        let batch = presses.compactMap { press -> (UIPress, UIKey, UInt16)? in
            guard let key = press.key, let code = UInt16(exactly: key.keyCode.rawValue) else { return nil }
            return (press, key, code)
        }.sorted { a, b in
            let left = HardwareKeys.isModifier(a.2), right = HardwareKeys.isModifier(b.2)
            if left != right { return phase == .began ? left : right }
            return a.0.timestamp < b.0.timestamp
        }
        for (press, key, code) in batch {
            let changes: [Control]?
            switch phase {
            case .began:
                let flags = key.modifierFlags
                var modifiers: Set<UInt16> = []
                if flags.contains(.control) { modifiers.insert(224) }
                if flags.contains(.shift) { modifiers.insert(225) }
                if flags.contains(.alternate) { modifiers.insert(226) }
                if flags.contains(.command) { modifiers.insert(227) }
                changes = keys.begin(code, modifiers: modifiers)
            case .ended, .cancelled:
                changes = keys.end(code)
            case .changed, .stationary:
                changes = keys.contains(code) ? [] : nil
            @unknown default:
                continue
            }
            if let changes {
                remaining.remove(press)
                events += changes
            }
        }
        if previous != keys.repeating { updateRepeat() }
        if !events.isEmpty { send(events) }
        return remaining
    }

    func cancel() {
        repeating?.cancel()
        repeating = nil
        let events = keys.cancel()
        if !events.isEmpty { send?(events) }
    }

    private func updateRepeat() {
        repeating?.cancel()
        guard let code = keys.repeating else { return }
        repeating = Task { @MainActor [weak self] in
            var delay: UInt64 = 450_000_000
            while !Task.isCancelled {
                do { try await Task.sleep(nanoseconds: delay) } catch { return }
                guard let self, !Task.isCancelled, self.keys.repeating == code else { return }
                guard self.isActive?() == true else { self.cancel(); return }
                self.send?([.key(code, true)])
                delay = 55_000_000
            }
        }
    }
}
#endif
