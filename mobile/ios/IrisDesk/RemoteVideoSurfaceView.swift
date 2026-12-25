import SwiftUI
import UIKit

@MainActor
final class SurfaceScrollView: UIScrollView {
    let surface: VideoSurface
    var onViewportResize: (() -> Void)?
    var onDetach: (() -> Void)?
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
        let hadPrevious = lastBoundsSize != .zero
        lastBoundsSize = size
        if zoomScale != 1.0 { zoomScale = 1.0 }
        contentOffset = .zero
        surface.transform = .identity
        surface.frame = CGRect(origin: .zero, size: size)
        contentSize = size
        panGestureRecognizer.isEnabled = false
        if hadPrevious { onViewportResize?() }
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

extension VideoSurface {
    func updateResolution() {
        guard let scroll = superview as? SurfaceScrollView, !scroll.isZooming else { return }
        let scale = metalLayer.contentsScale
        let canvas = CGSize(width: (bounds.width * scale).rounded(), height: (bounds.height * scale).rounded())
        guard canvas.width > 0, canvas.height > 0 else { return }
        let size = VideoGeometry.drawableSize(canvas: canvas, video: videoSize, zoom: scroll.zoomScale)
        if metalLayer.drawableSize != size { metalLayer.drawableSize = size }
    }
}

struct RemoteVideoSurfaceView: UIViewRepresentable {
    let session: SessionController
    let canControl: Bool
    let zoomResetToken: Int
    let inputResetToken: Int
    let onZoomScaleChange: (CGFloat) -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(session: session, canControl: canControl, onZoomScaleChange: onZoomScaleChange)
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
        coordinator.session = session
        coordinator.onZoomScaleChange = onZoomScaleChange
        coordinator.updateCanControl(canControl)
        if zoomResetToken != coordinator.lastZoomResetToken {
            coordinator.lastZoomResetToken = zoomResetToken
            uiView.resetZoom(animated: true)
            coordinator.reportZoomScale(1.0)
        }
        if inputResetToken != coordinator.lastInputResetToken {
            coordinator.lastInputResetToken = inputResetToken
            coordinator.cancelActiveInput(notifySession: false)
        }
    }

    static func dismantleUIView(_ uiView: SurfaceScrollView, coordinator: Coordinator) {
        coordinator.tearDown()
    }

    @MainActor
    final class Coordinator: NSObject, UIGestureRecognizerDelegate, UIScrollViewDelegate {
        var session: SessionController
        var canControl: Bool
        var onZoomScaleChange: (CGFloat) -> Void
        var lastZoomResetToken = 0
        var lastInputResetToken = 0

        private weak var scrollView: SurfaceScrollView?
        private weak var surface: VideoSurface?
        private var tapGesture: UITapGestureRecognizer?
        private var longPressGesture: UILongPressGestureRecognizer?
        private var dragGesture: UIPanGestureRecognizer?
        private var scrollGesture: UIPanGestureRecognizer?
        private var isDragging = false
        private var lastDragPoint = CGPoint(x: 0.5, y: 0.5)
        private var scrollAccumX: CGFloat = 0
        private var scrollAccumY: CGFloat = 0
        private var lastReportedZoom: CGFloat = 1.0

        init(session: SessionController, canControl: Bool, onZoomScaleChange: @escaping (CGFloat) -> Void) {
            self.session = session
            self.canControl = canControl
            self.onZoomScaleChange = onZoomScaleChange
        }

        func bind(scrollView: SurfaceScrollView, surface: VideoSurface) {
            self.scrollView = scrollView
            self.surface = surface
            scrollView.delegate = self
            scrollView.onViewportResize = { [weak self] in
                self?.cancelActiveInput(notifySession: true)
                self?.reportZoomScale(1.0)
            }
            scrollView.onDetach = { [weak self] in
                self?.cancelActiveInput(notifySession: true)
            }

            let tap = UITapGestureRecognizer(target: self, action: #selector(handleTap(_:)))
            tap.numberOfTapsRequired = 1
            tap.numberOfTouchesRequired = 1
            tap.delegate = self

            let longPress = UILongPressGestureRecognizer(target: self, action: #selector(handleLongPress(_:)))
            longPress.numberOfTouchesRequired = 1
            longPress.minimumPressDuration = 0.45
            longPress.allowableMovement = 12
            longPress.delegate = self

            let drag = UIPanGestureRecognizer(target: self, action: #selector(handleDrag(_:)))
            drag.minimumNumberOfTouches = 1
            drag.maximumNumberOfTouches = 1
            drag.delegate = self

            let scroll = UIPanGestureRecognizer(target: self, action: #selector(handleScroll(_:)))
            scroll.minimumNumberOfTouches = 2
            scroll.maximumNumberOfTouches = 2
            scroll.delegate = self

            tapGesture = tap
            longPressGesture = longPress
            dragGesture = drag
            scrollGesture = scroll

            scrollView.addGestureRecognizer(tap)
            scrollView.addGestureRecognizer(longPress)
            scrollView.addGestureRecognizer(drag)
            scrollView.addGestureRecognizer(scroll)
        }

        func updateCanControl(_ value: Bool) {
            guard canControl != value else { return }
            canControl = value
            cancelActiveInput(notifySession: false)
        }

        func cancelActiveInput(notifySession: Bool) {
            if isDragging {
                isDragging = false
                session.button(lastDragPoint, button: 1, down: false)
            }
            scrollAccumX = 0
            scrollAccumY = 0
            for gesture in [tapGesture, longPressGesture, dragGesture, scrollGesture].compactMap({ $0 }) {
                // A pending long press or tap is still .possible. It must
                // not carry across rotation, a system prompt or a new grant.
                gesture.isEnabled = false
                gesture.isEnabled = true
            }
            if notifySession { session.suspendInput() }
        }

        func tearDown() {
            cancelActiveInput(notifySession: true)
            scrollView?.onViewportResize = nil
            scrollView?.onDetach = nil
            scrollView?.delegate = nil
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

        private func normalizedPoint(at location: CGPoint, clamp: Bool) -> CGPoint? {
            guard let surface else { return nil }
            return VideoGeometry.point(location, in: surface.contentRect, clamp: clamp)
        }

        private func panOrigin(for pan: UIPanGestureRecognizer) -> CGPoint? {
            guard let surface else { return nil }
            let current = pan.location(in: surface)
            let delta = pan.translation(in: surface)
            return CGPoint(x: current.x - delta.x, y: current.y - delta.y)
        }

        @objc private func handleTap(_ recognizer: UITapGestureRecognizer) {
            guard recognizer.state == .ended, canControl, let surface,
                  let pt = normalizedPoint(at: recognizer.location(in: surface), clamp: false) else { return }
            session.move(pt)
            session.button(pt, button: 1, down: true)
            session.button(pt, button: 1, down: false)
        }

        @objc private func handleLongPress(_ recognizer: UILongPressGestureRecognizer) {
            guard recognizer.state == .began, canControl, let surface,
                  let pt = normalizedPoint(at: recognizer.location(in: surface), clamp: false) else { return }
            session.move(pt)
            session.button(pt, button: 2, down: true)
            session.button(pt, button: 2, down: false)
        }

        @objc private func handleDrag(_ recognizer: UIPanGestureRecognizer) {
            guard let surface else { return }
            switch recognizer.state {
            case .began:
                guard canControl, let origin = panOrigin(for: recognizer),
                      let startPt = normalizedPoint(at: origin, clamp: false) else { return }
                isDragging = true
                lastDragPoint = startPt
                session.move(startPt)
                session.button(startPt, button: 1, down: true)
                if let pt = normalizedPoint(at: recognizer.location(in: surface), clamp: true), pt != startPt {
                    lastDragPoint = pt
                    session.move(pt)
                }
            case .changed:
                guard isDragging else { return }
                guard canControl else {
                    cancelActiveInput(notifySession: false)
                    return
                }
                if let pt = normalizedPoint(at: recognizer.location(in: surface), clamp: true) {
                    lastDragPoint = pt
                    session.move(pt)
                }
            case .ended:
                guard isDragging else { return }
                isDragging = false
                let endPt = normalizedPoint(at: recognizer.location(in: surface), clamp: true) ?? lastDragPoint
                lastDragPoint = endPt
                session.button(endPt, button: 1, down: false)
            case .cancelled, .failed:
                guard isDragging else { return }
                isDragging = false
                session.button(lastDragPoint, button: 1, down: false)
            default:
                break
            }
        }

        @objc private func handleScroll(_ recognizer: UIPanGestureRecognizer) {
            switch recognizer.state {
            case .began:
                scrollAccumX = 0
                scrollAccumY = 0
                if canControl, let origin = panOrigin(for: recognizer),
                   let point = normalizedPoint(at: origin, clamp: false) {
                    session.move(point)
                }
                emitScroll(from: recognizer)
            case .changed:
                emitScroll(from: recognizer)
            case .ended, .cancelled, .failed:
                scrollAccumX = 0
                scrollAccumY = 0
            default:
                break
            }
        }

        private func emitScroll(from recognizer: UIPanGestureRecognizer) {
            guard canControl, let scrollView, scrollView.zoomScale <= 1.01, !scrollView.isZooming else {
                scrollAccumX = 0
                scrollAccumY = 0
                return
            }
            let delta = recognizer.translation(in: scrollView)
            recognizer.setTranslation(.zero, in: scrollView)
            guard delta.x.isFinite, delta.y.isFinite else { return }
            scrollAccumX -= delta.x
            scrollAccumY -= delta.y
            let step: CGFloat = 14
            let sx = Int32(min(max((scrollAccumX / step).rounded(.towardZero), -120), 120))
            let sy = Int32(min(max((scrollAccumY / step).rounded(.towardZero), -120), 120))
            if sx != 0 || sy != 0 {
                scrollAccumX -= CGFloat(sx) * step
                scrollAccumY -= CGFloat(sy) * step
                if sy != 0 && sx == 0 && abs(scrollAccumX) < step * 0.5 { scrollAccumX = 0 }
                if sx != 0 && sy == 0 && abs(scrollAccumY) < step * 0.5 { scrollAccumY = 0 }
                session.scroll(x: sx, y: sy)
            }
        }

        func viewForZooming(in scrollView: UIScrollView) -> UIView? { surface }

        func scrollViewWillBeginZooming(_ scrollView: UIScrollView, with view: UIView?) {
            cancelActiveInput(notifySession: false)
        }

        func scrollViewDidZoom(_ scrollView: UIScrollView) {
            scrollView.panGestureRecognizer.isEnabled = scrollView.zoomScale > 1.01
            reportZoomScale(scrollView.zoomScale)
        }

        func scrollViewDidEndZooming(_ scrollView: UIScrollView, with view: UIView?, atScale scale: CGFloat) {
            scrollView.panGestureRecognizer.isEnabled = scale > 1.01
            surface?.updateResolution()
            reportZoomScale(scale)
        }

        func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard canControl, let surface else { return false }
            if let pan = gestureRecognizer as? UIPanGestureRecognizer, pan === scrollGesture {
                guard let scrollView, scrollView.zoomScale <= 1.01, !scrollView.isZooming,
                      let origin = panOrigin(for: pan) else { return false }
                return normalizedPoint(at: origin, clamp: false) != nil
            }
            if let pan = gestureRecognizer as? UIPanGestureRecognizer, pan === dragGesture {
                guard let origin = panOrigin(for: pan) else { return false }
                return normalizedPoint(at: origin, clamp: false) != nil
            }
            return normalizedPoint(at: gestureRecognizer.location(in: surface), clamp: false) != nil
        }

        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer,
            shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
        ) -> Bool {
            false
        }
    }
}
