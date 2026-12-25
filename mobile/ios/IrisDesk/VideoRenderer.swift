import Metal
import UIKit

// The core lends packed NV12 only during the synchronous callback. Upload
// directly to two reusable Metal planes without passing image data to SwiftUI.
private final class Planes {
    let device: MTLDevice
    var luma: MTLTexture?
    var chroma: MTLTexture?
    var busy = false

    init(_ device: MTLDevice) { self.device = device }

    func upload(_ bytes: UnsafePointer<UInt8>, width: Int, height: Int) {
        func texture(_ format: MTLPixelFormat, _ w: Int, _ h: Int) -> MTLTexture? {
            let descriptor = MTLTextureDescriptor.texture2DDescriptor(
                pixelFormat: format, width: w, height: h, mipmapped: false)
            descriptor.storageMode = .shared
            descriptor.usage = .shaderRead
            return device.makeTexture(descriptor: descriptor)
        }
        if luma?.width != width || luma?.height != height {
            luma = texture(.r8Unorm, width, height)
            chroma = texture(.rg8Unorm, width / 2, height / 2)
        }
        luma?.replace(region: MTLRegionMake2D(0, 0, width, height), mipmapLevel: 0,
                      withBytes: bytes, bytesPerRow: width)
        chroma?.replace(region: MTLRegionMake2D(0, 0, width / 2, height / 2), mipmapLevel: 0,
                        withBytes: bytes + width * height, bytesPerRow: width)
    }
}

@MainActor
final class VideoRenderer {
    enum Failure: Error { case unavailable, invalidFrame }

    private let queue: MTLCommandQueue
    private let pipeline: MTLRenderPipelineState
    private let slots: [Planes]
    private var current: Int?
    private var drawnSize = CGSize.zero
#if targetEnvironment(simulator)
    private var pendingDisplay: (@MainActor () -> Void)?
    private var displayTicks = 0
#endif

    init() throws {
        guard let device = MTLCreateSystemDefaultDevice(),
              let queue = device.makeCommandQueue() else { throw Failure.unavailable }
        let shaders = try device.makeLibrary(source: Self.shaders, options: nil)
        let descriptor = MTLRenderPipelineDescriptor()
        descriptor.vertexFunction = shaders.makeFunction(name: "frameVertex")
        descriptor.fragmentFunction = shaders.makeFunction(name: "frameColor")
        descriptor.colorAttachments[0].pixelFormat = .bgra8Unorm
        self.pipeline = try device.makeRenderPipelineState(descriptor: descriptor)
        self.queue = queue
        slots = [Planes(device), Planes(device)]
    }

    func attach(_ surface: VideoSurface) {
#if targetEnvironment(simulator)
        pendingDisplay = nil
#endif
        surface.metalLayer.device = queue.device
        surface.metalLayer.pixelFormat = .bgra8Unorm
        drawnSize = .zero
    }

    func draw(_ peer: OpaquePointer, epoch: UInt32, on surface: VideoSurface,
              awaitingFirst: Bool, presented: @escaping @MainActor () -> Void) throws {
        let layer = surface.metalLayer
        guard surface.window?.isHidden == false, !surface.bounds.isEmpty else { return }
#if targetEnvironment(simulator)
        // Simulator omits MTLDrawable.addPresentedHandler. Wait until the
        // submitted frame has crossed two visible refreshes after GPU completion.
        if let notify = pendingDisplay {
            displayTicks -= 1
            if displayTicks == 0 {
                pendingDisplay = nil
                notify()
            }
            return
        }
#endif
        guard let slot = slots.firstIndex(where: { !$0.busy }) else { return }

        let received = iris_mobile_frame_at(peer, epoch, { context, pixels, width, height in
            guard let context, let pixels else { return }
            let planes = Unmanaged<Planes>.fromOpaque(context).takeUnretainedValue()
            planes.upload(pixels, width: Int(width), height: Int(height))
        }, Unmanaged.passUnretained(slots[slot]).toOpaque())
        if received < 0 { throw Failure.invalidFrame }
        if received == 1 {
            current = slot
            drawnSize = .zero
        }
        guard let active = current, !slots[active].busy,
              drawnSize != layer.drawableSize || awaitingFirst else { return }
        let frame = slots[active]
        guard let y = frame.luma, let uv = frame.chroma else { throw Failure.invalidFrame }
        let videoSize = CGSize(width: y.width, height: y.height)
        if surface.videoSize != videoSize {
            surface.videoSize = videoSize
            surface.updateResolution()
        }
        let size = layer.drawableSize
        let rect = surface.contentRect
        guard !rect.isEmpty, let drawable = layer.nextDrawable() else { return }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].clearColor = MTLClearColorMake(0, 0, 0, 1)
        pass.colorAttachments[0].storeAction = .store
        guard let command = queue.makeCommandBuffer(),
              let encoder = command.makeRenderCommandEncoder(descriptor: pass)
        else { throw Failure.unavailable }

        let sx = Double(drawable.texture.width) / surface.bounds.width
        let sy = Double(drawable.texture.height) / surface.bounds.height
        encoder.setViewport(MTLViewport(originX: rect.minX * sx, originY: rect.minY * sy,
                                        width: rect.width * sx, height: rect.height * sy,
                                        znear: 0, zfar: 1))
        encoder.setRenderPipelineState(pipeline)
        encoder.setFragmentTexture(y, index: 0)
        encoder.setFragmentTexture(uv, index: 1)
        encoder.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        encoder.endEncoding()

        frame.busy = true
        drawnSize = size
        command.addCompletedHandler { [weak self] result in
            let failed = result.status != .completed
            Task { @MainActor in
                self?.slots[active].busy = false
                if failed { self?.drawnSize = .zero }
#if targetEnvironment(simulator)
                if !failed, awaitingFirst, self?.pendingDisplay == nil {
                    self?.pendingDisplay = presented
                    self?.displayTicks = 2
                }
#endif
            }
        }
#if !targetEnvironment(simulator)
        if awaitingFirst {
            drawable.addPresentedHandler { image in
                guard image.presentedTime > 0 else { return }
                Task { @MainActor in presented() }
            }
        }
#endif
        command.present(drawable)
        command.commit()
    }

    // BT.601 video range, matching the desktop capture contract.
    private static let shaders = """
    #include <metal_stdlib>
    using namespace metal;
    struct Vertex { float4 position [[position]]; float2 uv; };
    vertex Vertex frameVertex(uint index [[vertex_id]]) {
        float2 uv = float2((index << 1) & 2u, index & 2u);
        return { float4(uv * float2(2, -2) + float2(-1, 1), 0, 1), uv };
    }
    fragment float4 frameColor(Vertex input [[stage_in]],
                               texture2d<float> y [[texture(0)]],
                               texture2d<float> uv [[texture(1)]]) {
        constexpr sampler linearFilter(coord::normalized, address::clamp_to_edge, filter::linear);
        float luma = (y.sample(linearFilter, input.uv).r * 255.0 - 16.0) / 219.0;
        float2 c = (uv.sample(linearFilter, input.uv).rg * 255.0 - 128.0) / 224.0;
        float3 color = float3(1.402 * c.y, -0.344136 * c.x - 0.714136 * c.y, 1.772 * c.x);
        return float4(saturate(luma + color), 1.0);
    }
    """
}
