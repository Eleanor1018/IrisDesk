import Foundation

// All locations are in the video surface's coordinate system, before the
// scroll view's zoom. Only the cursor is stored in desktop coordinates.
struct PointerInput {
    let epoch: UInt32
    private(set) var trackpad = false
    private(set) var enabled = false
    private(set) var cursor = CGPoint(x: 0.5, y: 0.5)

    private enum Phase: Equatable { case idle, pending, moving, dragging, scrolling, absolute(UInt8) }
    private var phase = Phase.idle
    private var lastTap: (point: CGPoint, time: TimeInterval)?
    private var secondTap = false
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
        case .dragging: up = [.button(cursor, 1, false)]
        case .absolute(let button): up = [.button(cursor, button, false)]
        default: up = []
        }
        phase = .idle
        residual = .zero
        lastTap = nil
        secondTap = false
        return up
    }

    func visibleCursor(in video: CGRect, viewport: CGRect) -> CGPoint? {
        let visible = video.intersection(viewport)
        guard let low = VideoGeometry.point(visible.origin, in: video, clamp: false),
              let high = VideoGeometry.point(CGPoint(x: visible.maxX, y: visible.maxY), in: video, clamp: true),
              visible.width > 1, visible.height > 1 else { return nil }
        return CGPoint(x: min(high.x, max(low.x, cursor.x)), y: min(high.y, max(low.y, cursor.y)))
    }

    mutating func begin(at point: CGPoint, time: TimeInterval, video: CGRect,
                        viewport: CGRect, zoom: CGFloat) -> Bool {
        guard enabled, phase == .idle else { return false }
        let tap = lastTap
        lastTap = nil
        guard zoom.isFinite, zoom >= 1,
              let start = VideoGeometry.point(point, in: video, clamp: false),
              VideoGeometry.point(point, in: viewport, clamp: false) != nil,
              let bounded = visibleCursor(in: video, viewport: viewport) else { return false }
        self.video = video
        visible = viewport
        slop = 8 / zoom
        previous = point
        cursor = trackpad ? bounded : start
        if trackpad, let tap {
            secondTap = (0...0.32).contains(time - tap.time)
                && hypot(point.x - tap.point.x, point.y - tap.point.y) * zoom <= 44
        } else {
            secondTap = false
        }
        phase = .pending
        return true
    }

    private mutating func press() -> [Control] {
        phase = .dragging
        return [.move(cursor), .button(cursor, 1, true)]
    }

    mutating func hold() -> [Control] {
        guard phase == .pending else { return [] }
        if secondTap { return press() }
        phase = .idle
        return [.move(cursor), .button(cursor, 2, true), .button(cursor, 2, false)]
    }

    mutating func move(to point: CGPoint) -> [Control] {
        guard phase == .pending || phase == .moving || phase == .dragging else { return [] }
        guard let absolute = VideoGeometry.point(point, in: video, clamp: true) else { return cancel() }
        let dx = point.x - previous.x
        let dy = point.y - previous.y
        var result: [Control] = []
        if phase == .pending {
            guard hypot(dx, dy) >= slop else { return [] }
            if trackpad && !secondTap { phase = .moving }
            else { result = press() }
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
        case .pending:
            phase = .idle
            guard hypot(point.x - previous.x, point.y - previous.y) < slop,
                  let tap = VideoGeometry.point(point, in: video, clamp: false),
                  VideoGeometry.point(point, in: visible, clamp: false) != nil else { return [] }
            if trackpad { lastTap = (point, time) }
            else { cursor = tap }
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
        lastTap = nil
        cursor = target
        return [.move(cursor)]
    }

    mutating func contact(at point: CGPoint, video: CGRect, button: UInt8) -> [Control] {
        guard enabled, (1...3).contains(button),
              let target = VideoGeometry.point(point, in: video, clamp: false) else { return [] }
        var result = cancel()
        phase = .absolute(button)
        cursor = target
        result += [.move(target), .button(target, button, true)]
        return result
    }

    mutating func contactMoved(to point: CGPoint, video: CGRect) -> [Control] {
        guard enabled, hasPhysicalContact else { return [] }
        guard let target = VideoGeometry.point(point, in: video, clamp: true) else { return cancel() }
        guard target != cursor else { return [] }
        cursor = target
        return [.move(target)]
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
