import Foundation

// All locations are in the video surface's coordinate system, before the
// scroll view's zoom. Only the cursor is stored in desktop coordinates.
struct PointerInput {
    let epoch: UInt32
    private(set) var trackpad = false
    private(set) var enabled = false
    private(set) var cursor = CGPoint(x: 0.5, y: 0.5)

    // In trackpad mode the first tap presses immediately. Keep it down
    // briefly so a second contact can continue the same press as a drag.
    static let tapWindow: TimeInterval = 0.32
    private enum Phase: Equatable {
        case idle, pending, tapHeld, retouch, moving, dragging, scrolling, absolute(UInt8)
    }
    private enum Tool { case finger, pencil }
    private var phase = Phase.idle
    private var lastTap: (point: CGPoint, time: TimeInterval, tool: Tool)?
    private var pencilTap: (point: CGPoint, snapped: Bool)?
    private var previous = CGPoint.zero
    private var video = CGRect.zero
    private var visible = CGRect.zero
    private var slop: CGFloat = 0
    private var residual = CGPoint.zero

    init(epoch: UInt32) { self.epoch = epoch }

    mutating func configure(trackpad: Bool, canControl: Bool, epoch: UInt32) -> [Control] {
        let enabled = canControl && epoch == self.epoch
        guard self.trackpad != trackpad || self.enabled != enabled else { return [] }
        let up = cancel()
        self.trackpad = trackpad
        self.enabled = enabled
        return enabled && epoch == self.epoch ? up : []
    }

    // A second contact, a local transform or an interruption invalidates
    // even a completed tap. It must not arm a drag in the next gesture.
    mutating func cancel() -> [Control] {
        let up: [Control]
        switch phase {
        case .tapHeld, .retouch, .dragging: up = [.button(cursor, 1, false)]
        case .absolute(let button): up = [.button(cursor, button, false)]
        default: up = []
        }
        phase = .idle
        residual = .zero
        lastTap = nil
        pencilTap = nil
        return up
    }

    func visibleCursor(in video: CGRect, viewport: CGRect) -> CGPoint? {
        let visible = video.intersection(viewport)
        guard let low = VideoGeometry.point(visible.origin, in: video, clamp: false),
              let high = VideoGeometry.point(CGPoint(x: visible.maxX, y: visible.maxY), in: video, clamp: true),
              visible.width > 1, visible.height > 1 else { return nil }
        return CGPoint(x: min(high.x, max(low.x, cursor.x)), y: min(high.y, max(low.y, cursor.y)))
    }

    private func nearbyTap(at point: CGPoint, time: TimeInterval, tool: Tool, radius: CGFloat) -> CGPoint? {
        guard let tap = lastTap, tap.tool == tool, (0...Self.tapWindow).contains(time - tap.time),
              hypot(point.x - tap.point.x, point.y - tap.point.y) <= radius else { return nil }
        return tap.point
    }

    var awaitingRelease: Bool { phase == .tapHeld }

    mutating func finishTap() -> [Control] {
        awaitingRelease ? cancel() : []
    }

    mutating func begin(at point: CGPoint, time: TimeInterval, video: CGRect,
                        viewport: CGRect, zoom: CGFloat) -> (accepted: Bool, actions: [Control]) {
        guard enabled, phase == .idle || awaitingRelease else { return (false, []) }
        guard zoom.isFinite, zoom >= 1,
              let start = VideoGeometry.point(point, in: video, clamp: false),
              VideoGeometry.point(point, in: viewport, clamp: false) != nil,
              let bounded = visibleCursor(in: video, viewport: viewport) else { return (false, cancel()) }
        let resume = awaitingRelease && nearbyTap(at: point, time: time, tool: .finger, radius: 44 / zoom) != nil
        let up = resume ? [] : finishTap()
        self.video = video
        visible = viewport
        slop = 8 / zoom
        previous = point
        cursor = trackpad ? bounded : start
        phase = resume ? .retouch : .pending
        return (true, up)
    }

    mutating func hold() -> [Control] {
        if phase == .retouch {
            phase = .dragging
            return []
        }
        guard phase == .pending else { return [] }
        phase = .idle
        lastTap = nil
        return [.move(cursor), .button(cursor, 2, true), .button(cursor, 2, false)]
    }

    mutating func move(to point: CGPoint) -> [Control] {
        guard phase == .pending || phase == .retouch || phase == .moving || phase == .dragging else { return [] }
        guard let absolute = VideoGeometry.point(point, in: video, clamp: true) else { return cancel() }
        let dx = point.x - previous.x
        let dy = point.y - previous.y
        var result: [Control] = []
        if phase == .pending || phase == .retouch {
            guard hypot(dx, dy) >= slop else { return [] }
            if !trackpad { result = [.move(cursor), .button(cursor, 1, true)] }
            phase = trackpad && phase == .pending ? .moving : .dragging
        }
        previous = point
        let old = cursor
        // Integrate each delta, including a reversal immediately after
        // hitting an edge. Never accumulate overshoot or round each sample.
        cursor = trackpad ? CGPoint(x: cursor.x + dx / video.width,
                                    y: cursor.y + dy / video.height) : absolute
        cursor = visibleCursor(in: video, viewport: visible) ?? old
        if old != cursor { result.append(.move(cursor)) }
        return result
    }

    mutating func end(at point: CGPoint, time: TimeInterval) -> [Control] {
        switch phase {
        case .pending, .retouch:
            guard hypot(point.x - previous.x, point.y - previous.y) < slop,
                  let tap = VideoGeometry.point(point, in: video, clamp: false),
                  VideoGeometry.point(point, in: visible, clamp: false) != nil else { return cancel() }
            if phase == .retouch {
                // Two taps without motion are a genuine double click.
                return cancel() + [.button(cursor, 1, true), .button(cursor, 1, false)]
            }
            if trackpad {
                lastTap = (point, time, .finger)
                phase = .tapHeld
                return [.move(cursor), .button(cursor, 1, true)]
            }
            // Keep nearby taps on the same desktop pixel. A few points
            // of finger drift otherwise expand past the host click radius.
            let target = nearbyTap(at: point, time: time, tool: .finger, radius: slop) ?? point
            cursor = VideoGeometry.point(target, in: video, clamp: false) ?? tap
            lastTap = (target, time, .finger)
            phase = .idle
            return [.move(cursor), .button(cursor, 1, true), .button(cursor, 1, false)]
        case .moving, .dragging:
            var result = move(to: point)
            result += cancel()
            return result
        default:
            return []
        }
    }

    // Pencil and hardware clicks have their own button state. Always point
    // directly into the stream, independently of the finger preference.
    var hasPhysicalContact: Bool {
        if case .absolute = phase { return true }
        return false
    }

    mutating func hover(at point: CGPoint, video: CGRect) -> [Control] {
        guard enabled, phase == .idle,
              let target = VideoGeometry.point(point, in: video, clamp: false), target != cursor else { return [] }
        if lastTap?.tool != .pencil { lastTap = nil }
        cursor = target
        return [.move(cursor)]
    }

    mutating func contact(at point: CGPoint, video: CGRect, button: UInt8,
                          pencilTime: TimeInterval? = nil, zoom: CGFloat = 1) -> [Control] {
        guard enabled, (1...3).contains(button), zoom.isFinite, zoom >= 1,
              let target = VideoGeometry.point(point, in: video, clamp: false) else { return finishTap() }
        let radius = 3 / zoom
        let anchor = pencilTime.flatMap { nearbyTap(at: point, time: $0, tool: .pencil, radius: radius) }
        var result = cancel()
        phase = .absolute(button)
        slop = radius
        if pencilTime != nil { pencilTap = (anchor ?? point, anchor != nil) }
        cursor = anchor.flatMap { VideoGeometry.point($0, in: video, clamp: false) } ?? target
        result += [.move(cursor), .button(cursor, button, true)]
        return result
    }

    mutating func contactMoved(to point: CGPoint, video: CGRect) -> [Control] {
        guard enabled, hasPhysicalContact else { return [] }
        guard let target = VideoGeometry.point(point, in: video, clamp: true) else { return cancel() }
        if let pen = pencilTap {
            if hypot(point.x - pen.point.x, point.y - pen.point.y) > slop { pencilTap = nil }
            else if pen.snapped { return [] }
        }
        guard target != cursor else { return [] }
        cursor = target
        return [.move(target)]
    }

    mutating func contactEnded(time: TimeInterval) -> [Control] {
        guard hasPhysicalContact else { return [] }
        let pen = pencilTap
        let up = cancel()
        if let pen { lastTap = (pen.point, time, .pencil) }
        return up
    }

    mutating func beginScroll(at point: CGPoint, video: CGRect, physical: Bool = false) -> [Control] {
        var result = cancel()
        guard enabled, let anchor = VideoGeometry.point(point, in: video, clamp: false) else { return result }
        if physical || !trackpad { cursor = anchor }
        phase = .scrolling
        result.append(.move(cursor))
        return result
    }

    mutating func scroll(by delta: CGPoint) -> [Control] {
        guard phase == .scrolling, delta.x.isFinite, delta.y.isFinite else { return [] }
        let step: CGFloat = 14
        residual.x -= delta.x
        residual.y -= delta.y
        let x = Int32(min(120, max(-120, residual.x / step)))
        let y = Int32(min(120, max(-120, residual.y / step)))
        guard x != 0 || y != 0 else { return [] }
        residual.x = residual.x.truncatingRemainder(dividingBy: step)
        residual.y = residual.y.truncatingRemainder(dividingBy: step)
        if x == 0 && abs(residual.x) < step / 2 { residual.x = 0 }
        if y == 0 && abs(residual.y) < step / 2 { residual.y = 0 }
        return [.scroll(x, y)]
    }
}

// A single moving finger may just be the first sample of a parallel swipe.
// Wait briefly for its partner, leaving asymmetric pinches to UIScrollView.
enum TwoFingerIntent {
    case waiting, local, wheel

    static func classify(from a: CGPoint, _ b: CGPoint, to c: CGPoint, _ d: CGPoint,
                         slop: CGFloat = 8) -> Self {
        let ax = c.x - a.x, ay = c.y - a.y
        let bx = d.x - b.x, by = d.y - b.y
        let first = hypot(ax, ay), second = hypot(bx, by)
        let span = abs(hypot(c.x - d.x, c.y - d.y) - hypot(a.x - b.x, a.y - b.y))
        let travel = hypot(ax + bx, ay + by) / 2
        guard span.isFinite, travel.isFinite else { return .local }
        if span < slop * 0.75 && travel < slop { return .waiting }
        let longest = max(first, second)
        if min(first, second) < longest * 0.5 && longest < 3 * slop { return .waiting }
        let parallel = ax * bx + ay * by > 0.5 * first * second
        return parallel && span < travel * 0.45 ? .wheel : .local
    }
}
