import UIKit
import QuartzCore

@MainActor final class VideoSurface: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }
    var metalLayer: CAMetalLayer { layer as! CAMetalLayer }
    var onVideoResize: (() -> Void)?
    var videoSize: CGSize = .zero {
        didSet {
            // A codec resize can round each axis by a pixel. Preserve
            // ongoing drags while the same desktop is sharpening.
            if VideoGeometry.changedAspect(from: oldValue, to: videoSize) { onVideoResize?() }
        }
    }

    var contentRect: CGRect {
        let size = bounds.size
        guard size.width > 0, size.height > 0, videoSize.width > 0, videoSize.height > 0 else { return .zero }
        let scale = min(size.width / videoSize.width, size.height / videoSize.height)
        let width = videoSize.width * scale
        let height = videoSize.height * scale
        return CGRect(x: bounds.origin.x + (size.width - width) * 0.5, y: bounds.origin.y + (size.height - height) * 0.5, width: width, height: height)
    }

    override init(frame: CGRect) {
        super.init(frame: frame)
        configure()
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
        configure()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let rawScale = window?.screen.scale ?? traitCollection.displayScale
        let scale: CGFloat = rawScale > 0 ? rawScale : 1
        if metalLayer.contentsScale != scale { metalLayer.contentsScale = scale }
        updateResolution()
    }

    // UIKit lays the layer out after its scroll view during keyboard and
    // viewport changes. Both layouts must agree on the final pixel budget.
    func updateResolution() {
        let scroll = superview as? UIScrollView
        guard scroll?.isZooming != true else { return }
        let scale = metalLayer.contentsScale
        let canvas = CGSize(width: (bounds.width * scale).rounded(), height: (bounds.height * scale).rounded())
        guard canvas.width > 0, canvas.height > 0 else { return }
        let drawableSize = VideoGeometry.drawableSize(canvas: canvas, video: videoSize, zoom: scroll?.zoomScale ?? 1)
        if metalLayer.drawableSize != drawableSize { metalLayer.drawableSize = drawableSize }
    }

    private func configure() {
        isMultipleTouchEnabled = true
        backgroundColor = .black
    }
}
