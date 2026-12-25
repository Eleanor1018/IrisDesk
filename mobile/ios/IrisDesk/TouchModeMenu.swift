import SwiftUI
import UIKit

struct TouchModeMenu: View {
    let canControl: Bool
    @Binding var trackpad: Bool

    var body: some View {
        if canControl {
            Menu {
                Toggle(isOn: directTouchBinding) {
                    Text("直接触控")
                    Text("点按屏幕直接操作")
                    Image(systemName: "hand.tap")
                }
                Toggle(isOn: trackpadBinding) {
                    Text("触控板")
                    Text("单指移动，轻点单击，长按右键，轻点再按住滑动拖动，双指滚动")
                    Image(systemName: "rectangle.and.hand.point.up.left")
                }
            } label: {
                HStack(spacing: 5) {
                    Circle()
                        .fill(IrisPalette.accent)
                        .frame(width: 7, height: 7)
                    Text(trackpad ? "触控板" : "直接触控")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(Color.white)
                    Image(systemName: "chevron.up.chevron.down")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(Color.white.opacity(0.72))
                }
                .lineLimit(1)
                .fixedSize(horizontal: true, vertical: false)
                .padding(.horizontal, 10)
                .frame(minHeight: 34)
                .background(trackpad ? IrisPalette.accent.opacity(0.24) : Color.white.opacity(0.11))
                .overlay {
                    Capsule()
                        .strokeBorder(
                            trackpad ? IrisPalette.accent.opacity(0.55) : Color.white.opacity(0.14),
                            lineWidth: 0.75
                        )
                }
                .clipShape(Capsule())
            }
            .menuOrder(.fixed)
            .accessibilityLabel("操控模式")
            .accessibilityValue(trackpad ? "触控板" : "直接触控")
            .accessibilityHint("点按切换直接触控或触控板")
        } else {
            HStack(spacing: 6) {
                Circle()
                    .fill(Color.secondary)
                    .frame(width: 7, height: 7)
                Text("仅观看")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(Color.secondary)
            }
            .lineLimit(1)
            .fixedSize(horizontal: true, vertical: false)
            .padding(.horizontal, 10)
            .frame(minHeight: 30)
            .background(Color.white.opacity(0.08))
            .clipShape(Capsule())
            .accessibilityElement(children: .combine)
        }
    }

    private var directTouchBinding: Binding<Bool> {
        Binding(
            get: { !trackpad },
            set: { _ in trackpad = false }
        )
    }

    private var trackpadBinding: Binding<Bool> {
        Binding(
            get: { trackpad },
            set: { _ in trackpad = true }
        )
    }
}

@MainActor
final class TrackpadCursorView: UIView {
    private static let canvasHalfScreen: CGFloat = 26
    private static let flipMarginX: CGFloat = 16
    private static let flipMarginY: CGFloat = 23

    private let pivotLayer = CALayer()
    private let haloLayer = CAShapeLayer()
    private let borderLayer = CAShapeLayer()
    private let fillLayer = CAShapeLayer()

    private var lastPoint: CGPoint?
    private var lastZoom: CGFloat = 1

    override init(frame: CGRect) {
        super.init(frame: frame)
        configure()
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
        configure()
    }

    override func didMoveToSuperview() {
        super.didMoveToSuperview()
        if let lastPoint {
            update(at: lastPoint, zoom: lastZoom)
        }
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        let scale = window?.screen.scale ?? traitCollection.displayScale
        guard scale > 0 else { return }
        haloLayer.contentsScale = scale
        borderLayer.contentsScale = scale
        fillLayer.contentsScale = scale
    }

    func update(at point: CGPoint, zoom: CGFloat) {
        guard point.x.isFinite, point.y.isFinite else { return }
        let safeZoom = (zoom.isFinite && zoom > 0.01) ? zoom : 1
        lastPoint = point
        lastZoom = safeZoom

        let invZoom = 1 / safeZoom
        let halfParent = Self.canvasHalfScreen * invZoom
        let sizeParent = halfParent * 2

        let flipX: Bool
        let flipY: Bool
        if let parentBounds = superview?.bounds, !parentBounds.isEmpty {
            let marginX = Self.flipMarginX * invZoom
            let marginY = Self.flipMarginY * invZoom
            flipX = point.x > parentBounds.maxX - marginX && point.x >= parentBounds.midX
            flipY = point.y > parentBounds.maxY - marginY && point.y >= parentBounds.midY
        } else {
            flipX = false
            flipY = false
        }

        CATransaction.begin()
        CATransaction.setDisableActions(true)
        frame = CGRect(
            x: point.x - halfParent,
            y: point.y - halfParent,
            width: sizeParent,
            height: sizeParent
        )
        pivotLayer.position = CGPoint(x: halfParent, y: halfParent)
        pivotLayer.transform = CATransform3DMakeScale(
            flipX ? -invZoom : invZoom,
            flipY ? -invZoom : invZoom,
            1
        )
        haloLayer.position = CGPoint(x: 0, y: flipY ? -0.8 : 0.8)
        CATransaction.commit()
    }

    private func configure() {
        isUserInteractionEnabled = false
        isOpaque = false
        backgroundColor = .clear
        clipsToBounds = false
        isAccessibilityElement = false

        let path = Self.makePointerPath()
        let initialScale = traitCollection.displayScale > 0 ? traitCollection.displayScale : 2

        haloLayer.path = path
        haloLayer.fillColor = UIColor.black.withAlphaComponent(0.20).cgColor
        haloLayer.strokeColor = UIColor.black.withAlphaComponent(0.34).cgColor
        haloLayer.lineWidth = 4.6
        haloLayer.lineJoin = .round
        haloLayer.lineCap = .round
        haloLayer.contentsScale = initialScale

        borderLayer.path = path
        borderLayer.fillColor = UIColor.white.cgColor
        borderLayer.strokeColor = UIColor.white.cgColor
        borderLayer.lineWidth = 2.6
        borderLayer.lineJoin = .round
        borderLayer.lineCap = .round
        borderLayer.contentsScale = initialScale

        fillLayer.path = path
        fillLayer.fillColor = UIColor(red: 0.08, green: 0.07, blue: 0.09, alpha: 1).cgColor
        fillLayer.strokeColor = nil
        fillLayer.contentsScale = initialScale

        pivotLayer.bounds = .zero
        pivotLayer.anchorPoint = .zero
        pivotLayer.addSublayer(haloLayer)
        pivotLayer.addSublayer(borderLayer)
        pivotLayer.addSublayer(fillLayer)
        layer.addSublayer(pivotLayer)
    }

    private static func makePointerPath() -> CGPath {
        let path = CGMutablePath()
        path.move(to: CGPoint(x: 0, y: 0))
        path.addLine(to: CGPoint(x: 0, y: 17.5))
        path.addLine(to: CGPoint(x: 4.4, y: 13.4))
        path.addLine(to: CGPoint(x: 7.6, y: 20.2))
        path.addLine(to: CGPoint(x: 10.05, y: 19.05))
        path.addLine(to: CGPoint(x: 6.85, y: 12.25))
        path.addLine(to: CGPoint(x: 13.0, y: 12.25))
        path.closeSubpath()
        return path
    }
}
