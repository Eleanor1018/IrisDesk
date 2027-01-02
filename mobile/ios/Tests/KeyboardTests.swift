// No UIKit or physical input required. Compare actual protocol payloads.
@main
enum KeyboardTests {
    static func main() throws {
        var keys = HardwareKeys()
        func expect(_ events: [Control]?, _ wanted: [Control], line: UInt = #line) throws {
            let actual = try events?.map { try $0.encode() }
            let expected = try wanted.map { try $0.encode() }
            precondition(actual == expected, "Unexpected HID sequence at line \(line)")
        }

        // Direct HID: Command-C reaches a Mac unchanged. A Windows host owns
        // any translation. Neither a repeated modifier nor shortcut may latch.
        try expect(keys.begin(227), [.key(227, true)])
        try expect(keys.begin(227), [])
        try expect(keys.begin(6, modifiers: [227]), [.key(6, true)])
        precondition(keys.repeating == nil)
        try expect(keys.end(6), [.key(6, false)])
        try expect(keys.end(227), [.key(227, false)])
        precondition(keys.end(227) == nil)

        // Releasing Command first cannot turn a shortcut into auto-typing.
        try expect(keys.begin(227), [.key(227, true)])
        try expect(keys.begin(4), [.key(4, true)])
        try expect(keys.end(227), [.key(227, false)])
        precondition(keys.repeating == nil)
        try expect(keys.end(4), [.key(4, false)])

        // The first key after gaining focus can carry a modifier flag alone.
        try expect(keys.begin(25, modifiers: [227]), [.key(227, true), .key(25, true)])
        try expect(keys.end(25), [.key(25, false), .key(227, false)])
        try expect(keys.begin(6, modifiers: [225, 227]), [.key(225, true), .key(227, true), .key(6, true)])
        try expect(keys.end(231), [.key(227, false)])
        try expect(keys.end(6), [.key(6, false), .key(225, false)])
        precondition(keys.end(225) == nil)

        try expect(keys.begin(6, modifiers: [227]), [.key(227, true), .key(6, true)])
        try expect(keys.begin(7), [.key(227, false), .key(7, true)])
        try expect(keys.cancel(), [.key(7, false), .key(6, false)])

        // Keep the real side of a modifier. Repeats share one pending key-up.
        try expect(keys.begin(229), [.key(229, true)])
        try expect(keys.begin(80, modifiers: [225]), [.key(80, true)])
        precondition(keys.repeating == 80)
        try expect(keys.begin(80), [])
        try expect(keys.cancel(), [.key(80, false), .key(229, false)])
        precondition(keys.repeating == nil && keys.end(80) == nil)
        try expect(keys.cancel(), [])

        for key: UInt16 in [42, 76, 79, 80, 81, 82] {
            try expect(keys.begin(key), [.key(key, true)])
            precondition(keys.repeating == key)
            try expect(keys.begin(224), [.key(224, true)])
            precondition(keys.repeating == nil)
            try expect(keys.cancel(), [.key(224, false), .key(key, false)])
        }
        for key: UInt16 in [40, 41, 57, 71, 83, 224, 231] {
            try expect(keys.begin(key), [.key(key, true)])
            precondition(keys.repeating == nil)
            try expect(keys.end(key), [.key(key, false)])
        }

        // UIKit keeps switches, screenshots, unsupported usages and power.
        for key: UInt16 in [11, 43, 44] {
            precondition(keys.begin(key, modifiers: [227]) == nil)
        }
        precondition(keys.begin(44, modifiers: [224]) == nil)
        precondition(keys.begin(32, modifiers: [225, 227]) == nil)
        for key: UInt16 in [0, 1, 3, 102, 127, 233, 65535] {
            precondition(keys.begin(key) == nil)
        }
        try expect(keys.cancel(), [])
        print("Physical keyboard HID, modifiers, repeat and cancellation passed")
    }
}
