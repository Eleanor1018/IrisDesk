import SwiftUI
import UIKit
import UIKit.UIGestureRecognizerSubclass

@MainActor
final class SurfaceScrollView: UIScrollView {
    let surface: VideoSurface
    var onViewportResize: (() -> Void)?
    var onDetach: (() -> Void)?
    let hardware = HardwareKeyboard()
    override var canBecomeFirstResponder: Bool { true }

    override func resignFirstResponder() -> Bool {
        hardware.cancel()
        return super.resignFirstResponder()
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let local = hardware.handle(presses, phase: .began)
        if !local.isEmpty { super.pressesBegan(local, with: event) }
    }

    override func pressesChanged(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let local = hardware.handle(presses, phase: .changed)
        if !local.isEmpty { super.pressesChanged(local, with: event) }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let local = hardware.handle(presses, phase: .ended)
        if !local.isEmpty { super.pressesEnded(local, with: event) }
    }

    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let local = hardware.handle(presses, phase: .cancelled)
        if !local.isEmpty { super.pressesCancelled(local, with: event) }
    }

    private var lastBoundsSize: CGSize = .zero

    init(surface: VideoSurface) {
        self.surface = surface
        super.init(frame: .zero)
        backgroundColor = .black
        minimumZoomScale = 1.0
        maximumZoomScale = 4.0
        bounces = false
        bouncesZoom = false
        panGestureRecognizer.isEnabled = false
        showsHorizontalScrollIndicator = false
        showsVerticalScrollIndicator = false
        contentInsetAdjustmentBehavior = .never
        let fingers = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
        panGestureRecognizer.allowedTouchTypes = fingers
        panGestureRecognizer.allowedScrollTypesMask = []
        pinchGestureRecognizer?.allowedTouchTypes = fingers
        panGestureRecognizer.minimumNumberOfTouches = 2
        panGestureRecognizer.maximumNumberOfTouches = 2
        accessibilityLabel = "远程桌面画面"
        addSubview(surface)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let size = bounds.size
        guard size.width > 0, size.height > 0, size != lastBoundsSize else { return }
        let oldSize = lastBoundsSize
        lastBoundsSize = size
        let center = CGPoint(x: (contentOffset.x + oldSize.width / 2) / zoomScale,
                             y: (contentOffset.y + oldSize.height / 2) / zoomScale)
        if oldSize.width == size.width, zoomScale > 1.01,
           let anchor = VideoGeometry.point(center, in: surface.contentRect, clamp: true) {
            // The zoomed view has a transform, so set bounds and center, never frame.
            let scaled = CGSize(width: size.width * zoomScale, height: size.height * zoomScale)
            surface.bounds.size = size
            surface.center = CGPoint(x: scaled.width / 2, y: scaled.height / 2)
            contentSize = scaled
            contentOffset = VideoGeometry.offset(centering: anchor, in: surface.contentRect,
                                                 viewport: size, zoom: zoomScale)
            surface.updateResolution()
        } else {
            if zoomScale != 1.0 { zoomScale = 1.0 }
            contentOffset = .zero
            surface.transform = .identity
            surface.frame = CGRect(origin: .zero, size: size)
            contentSize = size
            panGestureRecognizer.isEnabled = false
        }
        if oldSize != .zero { onViewportResize?() }
    }

    func resetZoom(animated: Bool) {
        guard zoomScale != 1.0 else {
            if contentOffset != .zero { setContentOffset(.zero, animated: animated) }
            panGestureRecognizer.isEnabled = false
            return
        }
        setZoomScale(1.0, animated: animated)
        if !animated {
            contentOffset = .zero
            surface.updateResolution()
            panGestureRecognizer.isEnabled = false
        }
    }

    override func willMove(toWindow newWindow: UIWindow?) {
        super.willMove(toWindow: newWindow)
        if newWindow == nil { onDetach?() }
    }
}

struct RemoteVideoSurfaceView: UIViewRepresentable {
    let session: SessionController
    let canControl: Bool
    let trackpad: Bool
    let acceptsHardwareKeys: Bool
    let zoomResetToken: Int
    let inputResetToken: Int
    let onZoomScaleChange: (CGFloat) -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(session: session, onZoomScaleChange: onZoomScaleChange)
    }

    func makeUIView(context: Context) -> SurfaceScrollView {
        let surface = VideoSurface(frame: .zero)
        let scrollView = SurfaceScrollView(surface: surface)
        context.coordinator.bind(scrollView: scrollView, surface: surface)
        session.attach(surface)
        return scrollView
    }

    func updateUIView(_ uiView: SurfaceScrollView, context: Context) {
        let coordinator = context.coordinator
        coordinator.onZoomScaleChange = onZoomScaleChange
        coordinator.configure(trackpad: trackpad, canControl: canControl, keys: acceptsHardwareKeys)
        if zoomResetToken != coordinator.lastZoomResetToken {
            coordinator.cancelActiveInput()
            coordinator.lastZoomResetToken = zoomResetToken
            uiView.resetZoom(animated: true)
            coordinator.reportZoomScale(1.0)
        }
        if inputResetToken != coordinator.lastInputResetToken {
            coordinator.lastInputResetToken = inputResetToken
            coordinator.cancelActiveInput()
        }
    }

    static func dismantleUIView(_ uiView: SurfaceScrollView, coordinator: Coordinator) {
        coordinator.tearDown()
    }

    @MainActor
    final class Coordinator: NSObject, UIGestureRecognizerDelegate, UIScrollViewDelegate {
        private let session: SessionController
        private var pointer: PointerInput
        private let cursor = TrackpadCursorView(frame: .zero)
        var onZoomScaleChange: (CGFloat) -> Void
        var lastZoomResetToken = 0
        var lastInputResetToken = 0

        private weak var scrollView: SurfaceScrollView?
        private weak var surface: VideoSurface?
        private let single = SingleContact()
        private let physical = SingleContact()
        private let hover = UIHoverGestureRecognizer()
        private let scrolling = UIPanGestureRecognizer()
        private var keyboardEnabled = false
        private let wheel = WheelGesture()
        private var tapTimer: Task<Void, Never>?
        private var lastReportedZoom: CGFloat = 1.0

        init(session: SessionController, onZoomScaleChange: @escaping (CGFloat) -> Void) {
            self.session = session
            self.onZoomScaleChange = onZoomScaleChange
            pointer = PointerInput(epoch: session.epoch)
        }

        func bind(scrollView: SurfaceScrollView, surface: VideoSurface) {
            self.scrollView = scrollView
            self.surface = surface
            scrollView.delegate = self
            scrollView.hardware.isActive = { [weak self] in
                guard let self else { return false }
                return self.interactive && self.keyboardEnabled && self.scrollView?.isFirstResponder == true
            }
            scrollView.hardware.send = { [weak self] actions in
                guard let self else { return }
                self.dispatch(self.pointer.finishTap() + actions)
            }
            scrollView.onViewportResize = { [weak self] in
                self?.cancelActiveInput()
                if let self { self.reportZoomScale(self.scrollView?.zoomScale ?? 1) }
            }
            scrollView.onDetach = { [weak self] in
                self?.cancelActiveInput(suspending: true)
            }

            surface.onVideoResize = { [weak self] in
                self?.cancelActiveInput()
            }
            cursor.isHidden = true
            // A sibling of the zoomed layer stays at screen scale and can
            // flip its arrow at the visible edges of a panned viewport.
            scrollView.addSubview(cursor)
            single.onMultipleContacts = { [weak self] in
                guard let self, !self.pointer.hasPhysicalContact else { return }
                self.tapTimer?.cancel()
                self.dispatch(self.pointer.cancel())
            }
            single.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
            wheel.allowedTouchTypes = single.allowedTouchTypes
            physical.allowedTouchTypes = [UITouch.TouchType.pencil, .indirectPointer].map { NSNumber(value: $0.rawValue) }
            physical.addTarget(self, action: #selector(handlePhysical))
            physical.delegate = self
            hover.allowedTouchTypes = physical.allowedTouchTypes
            hover.addTarget(self, action: #selector(handleHover))
            // Only wheel or trackpad motion, never finger panning or pinch.
            scrolling.allowedTouchTypes = []
            scrolling.allowedScrollTypesMask = .all
            scrolling.addTarget(self, action: #selector(handleHardwareScroll))
            scrollView.addGestureRecognizer(physical)
            scrollView.addGestureRecognizer(hover)
            scrollView.addGestureRecognizer(scrolling)
            single.addTarget(self, action: #selector(handleContact))
            single.delegate = self
            wheel.addTarget(self, action: #selector(handleScroll))
            wheel.delegate = self
            scrollView.addGestureRecognizer(single)
            scrollView.addGestureRecognizer(wheel)
            NotificationCenter.default.addObserver(self, selector: #selector(lostFocus(_:)),
                                                   name: UIWindow.didResignKeyNotification, object: nil)
        }

        @objc private func lostFocus(_ note: Notification) {
            if let window = note.object as? UIWindow, window === surface?.window {
                cancelActiveInput(suspending: true)
            }
        }

        private var interactive: Bool {
            pointer.enabled && session.canControl && session.epoch == pointer.epoch &&
                surface?.window?.isKeyWindow == true &&
                UIApplication.shared.applicationState == .active
        }

        func configure(trackpad: Bool, canControl: Bool, keys: Bool) {
            keyboardEnabled = keys && canControl
            if !keyboardEnabled, let scrollView, scrollView.isFirstResponder {
                _ = scrollView.resignFirstResponder()
            }
            if trackpad != pointer.trackpad || canControl != pointer.enabled {
                cancelActiveInput(suspending: pointer.enabled && !canControl)
                dispatch(pointer.configure(trackpad: trackpad, canControl: canControl, epoch: session.epoch))
            }
            updateCursor()
        }

        private func dispatch(_ events: [Control]) {
            guard let surface else { return }
            session.sendPointer(events, from: surface, epoch: pointer.epoch)
            updateCursor()
        }

        // Layout changes invalidate gestures, not committed text. Always
        // release individual held keys/buttons. Reserve the queue-clearing
        // Release barrier for loss of focus, control or the surface.
        func cancelActiveInput(suspending: Bool = false) {
            scrollView?.hardware.cancel()
            tapTimer?.cancel()
            tapTimer = nil
            var events = pointer.cancel()
            if suspending { events.append(.release) }
            dispatch(events)
            // Also invalidate gestures that have not yet crossed a threshold.
            for gesture in [single, wheel, physical, scrolling, hover] as [UIGestureRecognizer] {
                gesture.isEnabled = false
                gesture.isEnabled = true
            }
        }

        func tearDown() {
            NotificationCenter.default.removeObserver(self)
            cancelActiveInput(suspending: true)
            surface?.onVideoResize = nil
            scrollView?.onViewportResize = nil
            scrollView?.onDetach = nil
            scrollView?.hardware.send = nil
            scrollView?.hardware.isActive = nil
            scrollView?.delegate = nil
        }

        private func updateCursor() {
            guard pointer.trackpad, pointer.enabled, let surface, let scrollView,
                  let point = pointer.visibleCursor(in: surface.contentRect,
                                                    viewport: scrollView.convert(scrollView.bounds, to: surface))
            else {
                cursor.isHidden = true
                return
            }
            let rect = surface.contentRect
            let local = CGPoint(x: rect.minX + point.x * rect.width, y: rect.minY + point.y * rect.height)
            cursor.update(at: surface.convert(local, to: scrollView), zoom: 1)
            cursor.isHidden = false
        }

        func reportZoomScale(_ scale: CGFloat) {
            let normalized = scale <= 1.01 ? 1.0 : scale
            guard abs(normalized - lastReportedZoom) > 0.02 || (normalized == 1.0 && lastReportedZoom != 1.0) else { return }
            lastReportedZoom = normalized
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.onZoomScaleChange(self.lastReportedZoom)
            }
        }

        private func focusVideo() {
            guard keyboardEnabled, interactive, let scrollView, !scrollView.isFirstResponder else { return }
            scrollView.becomeFirstResponder()
        }

        @objc private func handleHover() {
            guard interactive, let surface, let scrollView, !scrollView.isZooming,
                  hover.state == .began || hover.state == .changed else { return }
            dispatch(pointer.hover(at: hover.location(in: surface), video: surface.contentRect))
        }

        @objc private func handlePhysical() {
            guard let surface, let scrollView else { return }
            let video = surface.contentRect
            let location = scrollView.convert(physical.point, to: surface)
            guard interactive, !scrollView.isZooming else {
                if pointer.hasPhysicalContact { dispatch(pointer.cancel()) }
                return
            }
            switch physical.state {
            case .began:
                focusVideo()
                tapTimer?.cancel()
                dispatch(pointer.contact(at: location, video: video, button: physical.button,
                                         pencilTime: physical.isPencil ? physical.time : nil,
                                         zoom: scrollView.zoomScale))
            case .changed, .ended:
                dispatch(pointer.contactMoved(to: location, video: video))
                if physical.state == .ended { dispatch(pointer.contactEnded(time: physical.time)) }
            case .cancelled, .failed:
                if pointer.hasPhysicalContact { dispatch(pointer.cancel()) }
            default: break
            }
        }

        @objc private func handleHardwareScroll() {
            guard interactive, let surface, let scrollView, !scrollView.isZooming,
                  !pointer.hasPhysicalContact else { return }
            switch scrolling.state {
            case .began, .changed, .ended:
                if scrolling.state == .began {
                    tapTimer?.cancel()
                    dispatch(pointer.beginScroll(at: scrolling.location(in: surface),
                                                 video: surface.contentRect, physical: true))
                }
                dispatch(pointer.scroll(by: scrolling.translation(in: scrollView)))
                scrolling.setTranslation(.zero, in: scrollView)
                if scrolling.state == .ended { dispatch(pointer.cancel()) }
            case .failed, .cancelled: dispatch(pointer.cancel())
            default: break
            }
        }

        @objc private func handleContact() {
            guard !pointer.hasPhysicalContact else { return }
            guard let surface, let scrollView else { return }
            let point = scrollView.convert(single.point, to: surface)
            guard interactive, !scrollView.isZooming else {
                tapTimer?.cancel()
                dispatch(pointer.cancel())
                return
            }
            switch single.state {
            case .began:
                let start = pointer.begin(at: point, time: single.time, video: surface.contentRect,
                                          viewport: scrollView.convert(scrollView.bounds, to: surface),
                                          zoom: scrollView.zoomScale)
                if !start.actions.isEmpty { dispatch(start.actions) }
                guard start.accepted else { return }
                tapTimer?.cancel()
                focusVideo()
                tapTimer = Task { @MainActor [weak self] in
                    do { try await Task.sleep(nanoseconds: 450_000_000) } catch { return }
                    guard !Task.isCancelled, let self, self.interactive else { return }
                    self.dispatch(self.pointer.hold())
                }
            case .changed:
                dispatch(pointer.move(to: point))
            case .ended:
                tapTimer?.cancel()
                dispatch(pointer.end(at: point, time: single.time))
                if pointer.awaitingRelease {
                    tapTimer = Task { @MainActor [weak self] in
                        do { try await Task.sleep(for: .seconds(PointerInput.tapWindow)) } catch { return }
                        guard !Task.isCancelled, let self else { return }
                        self.dispatch(self.pointer.finishTap())
                    }
                }
            case .cancelled, .failed:
                tapTimer?.cancel()
                dispatch(pointer.cancel())
            default:
                break
            }
        }

        @objc private func handleScroll() {
            guard !pointer.hasPhysicalContact else { return }
            guard let surface, let scrollView else { return }
            guard interactive, scrollView.zoomScale <= 1.01, !scrollView.isZooming else {
                dispatch(pointer.cancel())
                return
            }
            switch wheel.state {
            case .began, .changed:
                if wheel.state == .began {
                    tapTimer?.cancel()
                    let point = scrollView.convert(wheel.origin, to: surface)
                    dispatch(pointer.beginScroll(at: point, video: surface.contentRect))
                }
                dispatch(pointer.scroll(by: wheel.delta))
            case .ended, .cancelled, .failed:
                dispatch(pointer.cancel())
            default:
                break
            }
        }

        func viewForZooming(in scrollView: UIScrollView) -> UIView? { surface }

        func scrollViewWillBeginZooming(_ scrollView: UIScrollView, with view: UIView?) {
            cancelActiveInput()
        }

        func scrollViewDidScroll(_ scrollView: UIScrollView) {
            updateCursor()
        }

        func scrollViewDidZoom(_ scrollView: UIScrollView) {
            updateCursor()
            scrollView.panGestureRecognizer.isEnabled = scrollView.zoomScale > 1.01
            reportZoomScale(scrollView.zoomScale)
        }

        func scrollViewDidEndZooming(_ scrollView: UIScrollView, with view: UIView?, atScale scale: CGFloat) {
            scrollView.panGestureRecognizer.isEnabled = scale > 1.01
            surface?.updateResolution()
            reportZoomScale(scale)
        }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            guard interactive, let surface, let scrollView, !scrollView.isZooming else { return false }
            if gestureRecognizer === physical {
                return VideoGeometry.point(touch.location(in: surface), in: surface.contentRect, clamp: false) != nil
            }
            guard !pointer.hasPhysicalContact else { return false }
            if gestureRecognizer === wheel {
                return scrollView.zoomScale <= 1.01 &&
                    VideoGeometry.point(touch.location(in: surface), in: surface.contentRect, clamp: false) != nil
            }
            return true
        }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer,
                               shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
            // The first finger must not prevent a later pinch or two-finger pan.
            gestureRecognizer === single || other === single ||
                gestureRecognizer === hover || other === hover
        }
    }
}

// Report the original contact immediately, before any pan threshold. UIKit's
// scroll view still owns pinch and zoomed panning. A second finger retires
// the single contact, so lifting one finger can never turn into a click.
@MainActor
private final class SingleContact: UIGestureRecognizer {
    var onMultipleContacts: (() -> Void)?
    private(set) var point = CGPoint.zero
    private(set) var time: TimeInterval = 0
    private(set) var button: UInt8 = 1
    private(set) var isPencil = false

    private func sample(_ touch: UITouch, state: UIGestureRecognizer.State) {
        point = touch.location(in: view)
        time = touch.timestamp
        self.state = state
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        guard state == .possible, touches.count == 1, let touch = touches.first else {
            if state == .possible { onMultipleContacts?() }
            state = state == .possible ? .failed : .cancelled
            return
        }
        button = 1
        isPencil = touch.type == .pencil
        if touch.type == .indirectPointer {
            if event.buttonMask.contains(.secondary) { button = 2 }
            else if event.buttonMask.contains(UIEvent.ButtonMask(rawValue: 4)) { button = 3 }
        }
        sample(touch, state: .began)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        if let touch = touches.first { sample(touch, state: .changed) }
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
        if let touch = touches.first { sample(touch, state: .ended) }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
        state = .cancelled
    }
}

// Do not let a centroid pan claim an asymmetric pinch. The recognizer stays
// possible until both fingers establish the intent or UIKit takes the pinch.
@MainActor
private final class WheelGesture: UIGestureRecognizer {
    private var contacts: [UITouch] = []
    private var first = CGPoint.zero
    private var second = CGPoint.zero
    private var previous = CGPoint.zero
    private(set) var origin = CGPoint.zero
    private(set) var delta = CGPoint.zero

    override func reset() {
        super.reset()
        contacts.removeAll()
        delta = .zero
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        contacts.append(contentsOf: touches)
        if contacts.count > 2 {
            state = state == .possible ? .failed : .cancelled
            return
        }
        guard contacts.count == 2 else { return }
        first = contacts[0].location(in: view)
        second = contacts[1].location(in: view)
        origin = midpoint(first, second)
        previous = origin
    }

    private func midpoint(_ a: CGPoint, _ b: CGPoint) -> CGPoint {
        CGPoint(x: (a.x + b.x) / 2, y: (a.y + b.y) / 2)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        guard contacts.count == 2 else { return }
        let a = contacts[0].location(in: view), b = contacts[1].location(in: view)
        if state == .possible {
            switch TwoFingerIntent.classify(from: first, second, to: a, b) {
            case .waiting: return
            case .local: state = .failed; return
            case .wheel: break
            }
        }
        let next = midpoint(a, b)
        delta = CGPoint(x: next.x - previous.x, y: next.y - previous.y)
        previous = next
        state = state == .possible ? .began : .changed
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
        state = state == .possible ? .failed : .ended
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
        state = state == .possible ? .failed : .cancelled
    }
}
