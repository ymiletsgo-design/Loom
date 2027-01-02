import CLoomBridge
import Foundation
import LoomCore
import LoomCoreAnimationCA
import LoomGeometry

final class LoomShaderTexture {
    var cells: [LoomGlyphCell] = []
    var glyphs: [String: Int] = [:]
    let texture: MTLTexture
    let sampler: MTLSamplerState
    private let reservation: LoomTextureReservation
    weak var source: CGImage?

    init(texture: MTLTexture, sampler: MTLSamplerState, reservation: LoomTextureReservation) {
        (self.texture, self.sampler, self.reservation) = (texture, sampler, reservation)
    }
}

final class LoomShaderTextures {
    private final class Slot {
        let spec: LoomShaderTextureSpec
        var texture: LoomShaderTexture?
        var signature: Int?
        var preparing = false
        var requested: Int?
        var revision = 0
        var atlas: (key: Int, layout: LoomGlyphAtlasLayout)?
        var atlasFor: (theme: Int, scale: CGFloat)?
        init(_ spec: LoomShaderTextureSpec) { self.spec = spec }
    }

    let specs: [LoomShaderTextureSpec]
    private let slots: [Slot]
    weak var state: LoomShaderState?
    private static let worker = DispatchQueue(label: "loom.shader.textures", qos: .userInitiated)
    private(set) static var atlasResolutions = 0
    private final class SharedTexture {
        weak var texture: LoomShaderTexture?
        init(_ texture: LoomShaderTexture) { self.texture = texture }
    }
    private static var sharedTextures: [Int: SharedTexture] = [:]
    private static var recentMipmapped: [LoomShaderTexture] = []
    private static var sharedLayouts: [Int: LoomGlyphAtlasLayout] = [:]
    private var scheduled = false
    private var cancelFrames: (() -> Void)?

    private(set) lazy var capturesElements = specs.contains { spec in
        if case .element = spec.source { return true }
        return false
    }
    private(set) static var composedCaptures = 0

    init(_ specs: [LoomShaderTextureSpec], state: LoomShaderState, replacing previous: LoomShaderTextures? = nil) {
        self.specs = specs
        let kept = previous?.slots ?? []
        slots = specs.enumerated().map { index, spec in
            kept.indices.contains(index) && kept[index].spec == spec && kept[index].texture != nil && !kept[index].preparing ? kept[index] : Slot(spec)
        }
        self.state = state
    }

    deinit {
        cancelFrames?()
    }

    var bindings: [LoomShaderTexture?] { slots.map(\.texture) }

    func binding(_ index: Int) -> LoomShaderTexture? { slots.indices.contains(index) ? slots[index].texture : nil }

    func refresh() {
        #if DEBUG || LOOM_TEST_CLOCK
        if state?.usesManualClock == true { prepare(); return }
        #endif
        guard !scheduled else { return }
        if slots.contains(where: { $0.texture == nil && !$0.preparing && Self.fillsInPlace($0.spec) }) { prepare(); return }
        scheduled = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.scheduled = false
            self.prepare()
        }
    }

    private static func fillsInPlace(_ spec: LoomShaderTextureSpec) -> Bool {
        switch spec.source {
        case .glyphs: return true
        case .asset: return spec.mipmapped
        case let .values(numbers, _, _): return numbers.count <= 1_024
        default: return false
        }
    }

    private func textureLayer(_ id: String, in view: any LoomPageView, for state: LoomShaderState) -> CALayer? {
        let consumer = state.owner?.owner
        let direct = (view as? LoomMacPageView)?.session.handle
        let request = LoomRustPacket(.list([.string("textureSource"), .string(id), .string(consumer?.style.id ?? "")]))
        guard let layer = view.attachmentLayer(id: id), direct?.nativeState(request.bytes) == 0 else { return nil }
        if let target = state.owner,
           layer === target || layer.isDescendant(of: target) || target.isDescendant(of: layer) { return nil }
        return layer
    }

    private func prepare() {
        guard let state, state.inputs === self, let renderer = state.textureContext,
              let device = LoomShaders.shared.device else { return }
        let host = renderer.hostView, scale = renderer.scale, generation = renderer.themeGeneration, theme = renderer.theme
        var moving = false, filled = false
        for slot in slots {
            var signature = Hasher()
            let width: Int, height: Int
            var image: CGImage?
            var source: CALayer?
            var layout: LoomGlyphAtlasLayout?
            var composed: (layer: CALayer, active: Bool)?
            switch slot.spec.source {
            case let .glyphs(spec):
                if slot.atlas == nil || slot.atlasFor?.theme != generation || slot.atlasFor?.scale != scale {
                    let font = theme.font(spec.font)
                    var key = Hasher()
                    key.combine(spec.glyphs)
                    key.combine(spec.outline)
                    key.combine(font.fontName)
                    key.combine(font.pointSize)
                    key.combine(spec.font.featureSet)
                    key.combine(scale)
                    let atlasKey = key.finalize()
                    if slot.atlas?.key != atlasKey {
                        if let shared = Self.sharedLayouts[atlasKey] {
                            slot.atlas = (atlasKey, shared)
                        } else {
                            guard let made = spec.outline ? LoomGlyphAtlasLayout(outlines: spec.glyphs, font: font, scale: scale) : LoomGlyphAtlasLayout(glyphs: spec.glyphs, font: font, scale: scale) else { clear(slot); continue }
                            if Self.sharedLayouts.count >= 32 { Self.sharedLayouts.removeAll() }
                            Self.sharedLayouts[atlasKey] = made
                            slot.atlas = (atlasKey, made)
                        }
                    }
                    slot.atlasFor = (generation, scale)
                    LoomShaderTextures.atlasResolutions += 1
                }
                guard let atlasKey = slot.atlas?.key, let made = slot.atlas?.layout else { clear(slot); continue }
                (layout, width, height) = (made, made.pixelWidth, made.pixelHeight)
                signature.combine(atlasKey)
            case let .noise(_, w, h), let .values(_, w, h):
                guard !slot.preparing, slot.signature == nil else { continue }
                (width, height) = (w, h)
            case let .asset(name):
                guard let asset = theme.images?(name) else { clear(slot); continue }
                (image, width, height) = (asset, asset.width, asset.height)
                signature.combine(ObjectIdentifier(asset))
            case let .element(id):
                guard let host = host as? any LoomPageView, let layer = textureLayer(id, in: host, for: state),
                      let pixels = LoomElementTexture.pixels(layer.bounds.size, scale: scale) else { clear(slot); continue }
                (width, height) = pixels
                var active = false
                Self.hash(layer, into: &signature, active: &active)
                moving = moving || active
                if active { signature.combine(CACurrentMediaTime()) }
                source = active ? (layer.presentation() ?? layer) : layer
                composed = slot.spec.mipmapped || LoomLayerCopy.filtersAlpha(layer) ? (layer, active) : nil
            }
            signature.combine(width)
            signature.combine(height)
            let key = signature.finalize()
            guard LoomShaderTextureSpec.valid(width, height) else { clear(slot); continue }
            slot.requested = key
            guard !slot.preparing, slot.signature != key || slot.spec.mipmapped && image != nil && slot.texture?.source !== image else { continue }
            let sharing = layout != nil || (slot.spec.mipmapped && source == nil) ? Self.sharedKey(key, slot.spec) : nil
            if let sharing, let shared = Self.sharedTextures[sharing]?.texture, shared.source === image {
                if slot.spec.mipmapped { Self.keepRecent(shared) }
                slot.revision += 1
                (slot.signature, slot.texture) = (key, shared)
                filled = true
                continue
            }
            guard let reservation = LoomTextureReservation(width: width, height: height, mipmapped: slot.spec.mipmapped) else { clear(slot); continue }
            var copy: LoomLayerCopy?
            if let composed {
                guard let made = LoomLayerCopy(composed.layer, presentation: composed.active) else { clear(slot); continue }
                copy = made
                Self.composedCaptures += 1
            } else if let source {
                guard let ctx = LoomShaderState.context(width, height) else { clear(slot); continue }
                let canvas = LoomCaptureCanvas(width: width, height: height, scale: scale)
                ctx.concatenate(canvas.transform(for: source.bounds))
                source.render(in: ctx)
                guard let capture = ctx.makeImage() else { clear(slot); continue }
                image = capture
            }
            slot.preparing = true
            slot.revision += 1
            let revision = slot.revision
            let frozen = image
            let spec = slot.spec
            let glyphLayout = layout
            let build: () -> LoomShaderTexture? = {
                guard let copy else { return Self.make(spec, image: frozen, layout: glyphLayout, width: width, height: height, device: device, reservation: reservation) }
                defer { LoomElementCapture.releaseRenderer(on: Self.worker) }
                guard let queue = LoomShaders.shared.queue, let sampler = Self.sampler(spec, device: device),
                      let texture = LoomElementCapture.texture(copy, width: width, height: height, scale: scale, mipmapped: spec.mipmapped, device: device, queue: queue) else { return nil }
                return LoomShaderTexture(texture: texture, sampler: sampler, reservation: reservation)
            }
            let adopt: (Slot, LoomShaderTexture?) -> Void = { slot, result in
                (slot.preparing, slot.signature, slot.texture) = (false, key, result)
                if let sharing, let result { Self.share(result, key: sharing) }
            }
            let finish: (LoomShaderTexture?) -> Void = { [weak self, weak slot] result in
                guard let self, let slot, self.state?.inputs === self else { return }
                guard slot.revision == revision else {
                    slot.preparing = false
                    self.refresh()
                    return
                }
                adopt(slot, result)
                self.state?.inputsChanged()
                if slot.requested != key { self.refresh() }
            }
            #if DEBUG || LOOM_TEST_CLOCK
            if state.usesManualClock {
                var texture: LoomShaderTexture?
                if copy == nil { texture = build() } else { Self.onWorker { texture = build() } }
                finish(texture)
                continue
            }
            #endif
            if Self.fillsInPlace(spec), slot.texture == nil {
                adopt(slot, build())
                filled = true
                continue
            }
            Self.worker.async {
                let result = autoreleasepool(invoking: build)
                DispatchQueue.main.async { finish(result) }
            }
        }
        if filled { state.inputsChanged() }
        if moving, cancelFrames == nil {
            if host is LoomMacPageView {
                cancelFrames = LoomScreenFrames.shared.loomFrames(maxFps: 60) { [weak self] _ in self?.refresh() }
            }
        } else if !moving, let cancelFrames {
            self.cancelFrames = nil
            cancelFrames()
        }
    }

    private static func sharedKey(_ signature: Int, _ spec: LoomShaderTextureSpec) -> Int {
        var h = Hasher()
        h.combine(signature); h.combine(spec.wrap); h.combine(spec.filter)
        h.combine(spec.mipmapped)
        return h.finalize()
    }

    private static func share(_ texture: LoomShaderTexture, key: Int) {
        if sharedTextures.count >= 32 { sharedTextures = sharedTextures.filter { $0.value.texture != nil } }
        sharedTextures[key] = SharedTexture(texture)
        if texture.texture.mipmapLevelCount > 1 { keepRecent(texture) }
    }

    private static func keepRecent(_ texture: LoomShaderTexture) {
        recentMipmapped.removeAll { $0 === texture }
        recentMipmapped.append(texture)
        if recentMipmapped.count > 4 { recentMipmapped.removeFirst(recentMipmapped.count - 4) }
    }

    private func clear(_ slot: Slot) {
        slot.revision += 1
        (slot.signature, slot.requested) = (nil, nil)
        if slot.texture != nil {
            slot.texture = nil
            state?.inputsChanged()
        }
    }

    static func hash(_ layer: CALayer, into h: inout Hasher, active: inout Bool, tracksMotion: Bool = true) {
        h.combine(ObjectIdentifier(layer)); h.combine(layer.shownContents.map(ObjectIdentifier.init))
        h.combine(layer.backgroundColor); h.combine(layer.borderColor); h.combine(layer.borderWidth)
        h.combine(layer.cornerRadius); h.combine(layer.opacity); h.combine(layer.isHidden)
        (layer.filters as? [NSObject])?.forEach { h.combine(ObjectIdentifier($0)) }
        let bounds = layer.bounds
        h.combine(bounds.origin.x); h.combine(bounds.origin.y); h.combine(bounds.width); h.combine(bounds.height)
        if let loom = layer as? LoomLayer {
            h.combine(loom.owner?.styleStamp)
            if loom.shadowOpacity > 0 { h.combine(loom.shadowColor) }
        }
        if let live = layer as? LiveTextLayer { h.combine(live.version) }
        if let path = layer as? CAShapeLayer { h.combine(path.path.map(ObjectIdentifier.init)); h.combine(path.fillColor) }
        if let gradient = layer as? CAGradientLayer { h.combine(gradient.colors?.count) }
        if tracksMotion, layer.animationKeys()?.isEmpty == false { active = true }
        if let mask = layer.mask { hash(mask, into: &h, active: &active, tracksMotion: tracksMotion) }
        let children = layer.sublayers ?? []
        h.combine(children.count)
        for child in children {
            h.combine(child.position.x); h.combine(child.position.y)
            if !CATransform3DIsIdentity(child.transform) { h.combine(transform: child.transform) }
            hash(child, into: &h, active: &active, tracksMotion: tracksMotion)
        }
    }

    static func onWorker(_ build: @escaping () -> Void) {
        let task = DispatchWorkItem { autoreleasepool(invoking: build) }
        worker.async(execute: task)
        task.wait()
    }

    private static func sampler(_ spec: LoomShaderTextureSpec, device: MTLDevice) -> MTLSamplerState? {
        let descriptor = MTLSamplerDescriptor()
        switch spec.wrap {
        case .clamp: descriptor.sAddressMode = .clampToEdge
        case .repeat: descriptor.sAddressMode = .repeat
        case .mirror: descriptor.sAddressMode = .mirrorRepeat
        case .zero: descriptor.sAddressMode = .clampToZero
        }
        descriptor.tAddressMode = descriptor.sAddressMode
        descriptor.minFilter = spec.filter == .nearest ? .nearest : .linear
        descriptor.magFilter = descriptor.minFilter
        if spec.mipmapped { descriptor.mipFilter = .linear }
        return device.makeSamplerState(descriptor: descriptor)
    }

    private static func make(_ spec: LoomShaderTextureSpec, image rawImage: CGImage?, layout: LoomGlyphAtlasLayout?, width: Int, height: Int, device: MTLDevice, reservation: LoomTextureReservation) -> LoomShaderTexture? {
        guard let sampler = sampler(spec, device: device) else { return nil }
        let region = MTLRegionMake2D(0, 0, width, height)
        let texture: MTLTexture
        switch spec.source {
        case let .noise(seed, _, _):
            guard let made = LoomShaders.shared.makeTexture(width: width, height: height, format: .r8Unorm, mipmapped: spec.mipmapped) else { return nil }
            texture = made
            let bytes = LoomShaderTextureSpec.noise(seed: seed, count: width * height)
            texture.replace(region: region, mipmapLevel: 0, withBytes: bytes, bytesPerRow: width)
        case let .values(numbers, _, _):
            guard let made = LoomShaders.shared.makeTexture(width: width, height: height, format: .r32Float, mipmapped: spec.mipmapped) else { return nil }
            texture = made
            texture.replace(region: region, mipmapLevel: 0, withBytes: numbers, bytesPerRow: width * MemoryLayout<Float>.stride)
        case .asset, .element, .glyphs:
            guard let image = layout?.render() ?? rawImage, let ctx = LoomShaderState.context(width, height) else { return nil }
            ctx.setBlendMode(.copy)
            ctx.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            guard let bytes = ctx.data,
                  let made = LoomShaders.shared.makeTexture(width: width, height: height, format: .bgra8Unorm, mipmapped: spec.mipmapped) else { return nil }
            texture = made
            withExtendedLifetime(ctx) {
                texture.replace(region: region, mipmapLevel: 0, withBytes: bytes, bytesPerRow: ctx.bytesPerRow)
            }
        }
        if spec.mipmapped, texture.mipmapLevelCount > 1 {
            guard let queue = LoomShaders.shared.queue, let buffer = queue.makeCommandBuffer(), let blit = buffer.makeBlitCommandEncoder() else { return nil }
            blit.generateMipmaps(for: texture)
            blit.endEncoding()
            buffer.commit()
            buffer.waitUntilCompleted()
        }
        let result = LoomShaderTexture(texture: texture, sampler: sampler, reservation: reservation)
        if spec.mipmapped { result.source = rawImage }
        if let layout {
            result.cells = layout.placements
            result.glyphs = layout.glyphs
        }
        return result
    }
}

extension LoomShaderState {
    var usesManualClock: Bool {
        #if DEBUG || LOOM_TEST_CLOCK
        return manualClock != nil
        #else
        return false
        #endif
    }
}

final class LoomPassTexturePool: NSObject, LoomTargetPool {
    static let shared = LoomPassTexturePool()
    static let byteLimit = 64 << 20
    static let idleLimit = 16 << 20
    private let lock = NSLock()
    private let model: LoomTexturePoolModel<MTLTexture>

    init(byteLimit: Int = LoomPassTexturePool.byteLimit) {
        model = LoomTexturePoolModel(byteLimit: byteLimit, idleLimit: LoomPassTexturePool.idleLimit)
    }

    var bytes: Int { locked { $0.bytes } }
    var created: Int { locked { $0.created } }
    var idleCount: Int { locked { $0.idleCount } }

    func target(width: Int, height: Int, device: MTLDevice) -> MTLTexture? {
        locked {
            $0.acquire(width: width, height: height) {
                let d = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: width, height: height, mipmapped: false)
                d.usage = [.renderTarget, .shaderRead]
                d.storageMode = .private
                return device.makeTexture(descriptor: d)
            }
        }
    }

    func give(_ textures: [MTLTexture]) {
        guard !textures.isEmpty else { return }
        locked { $0.release(textures.lazy.map { ($0, $0.width, $0.height) }) }
    }

    func drain() {
        locked { $0.drain() }
    }

    private func locked<T>(_ body: (LoomTexturePoolModel<MTLTexture>) -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body(model)
    }
}

private extension Hasher {
    mutating func combine(transform t: CATransform3D) {
        combine(t.m11); combine(t.m12); combine(t.m13); combine(t.m14)
        combine(t.m21); combine(t.m22); combine(t.m23); combine(t.m24)
        combine(t.m31); combine(t.m32); combine(t.m33); combine(t.m34)
        combine(t.m41); combine(t.m42); combine(t.m43); combine(t.m44)
    }
}
