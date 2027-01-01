#!/bin/bash
# Run the platform-independent input and pairing suites without booting a simulator.
set -euo pipefail
cd "$(dirname "$0")"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
check() {
    local name=$1
    shift
    xcrun --sdk macosx swiftc "$@" -o "$out/$name"
    "$out/$name"
}
check pairing -D IRIS_PAIRING_TESTS ../IrisDesk/{Control,Pairing,DeskEntry}.swift main.swift
check pointer ../IrisDesk/{Control,PointerInput}.swift PointerTests.swift
check keyboard ../IrisDesk/{Control,HardwareKeyboard}.swift KeyboardTests.swift
check desk ../IrisDesk/DeskEntry.swift DeskTests.swift
