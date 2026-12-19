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
