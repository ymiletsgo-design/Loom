import CLoomBridge
import Foundation
import LoomCore
import LoomCoreAnimation
import LoomGeometry

final class LoomActionlessDelegate: NSObject, CALayerDelegate {
    static let shared = LoomActionlessDelegate()

    func action(for layer: CALayer, forKey event: String) -> CAAction? {
        NSNull()
    }
}

extension CALayer {
    func retireFromSuperlayer() {
        LoomFrameCommit.retire(self)
        removeFromSuperlayer()
    }

    func prepareLoomContent() {
        anchorPoint = .zero
        actions = ["bounds": NSNull(), "position": NSNull(), "sublayers": NSNull()]
    }

    var shownContents: AnyObject? { contents as AnyObject? }
}

extension CALayer: LoomPausableLayer {
    var holdsAnimations: Bool { speed == 0 }
    var animationNames: [String] { animationKeys() ?? [] }

    func repeatsForever(_ name: String) -> Bool {
        guard let animation = animation(forKey: name) else { return false }
        return LoomInactivePausePolicy.repeatsForever(repeatCount: animation.repeatCount, repeatDuration: animation.repeatDuration)
    }

    func forEachPausableChild(_ body: (LoomPausableLayer) -> Void) {
        sublayers?.forEach(body)
        if let mask { body(mask) }
    }
}

final class LoomLayer: LoomActionlessCALayer {
    private final var ownerLink: ElementLink?
    final var owner: Element? {
        get { ownerLink?.element }
        set { ownerLink = newValue?.link }
    }
    final var surface: LoomSurface?
    var pressTransform: CATransform3D?
    var shader: LoomShaderState?
}

extension LoomPageLayers {
    static let burstKey = "loom.burst"

    func trackEmitter(_ emitter: CAEmitterLayer) {
        if particleEmitters == nil { particleEmitters = .weakObjects() }
        particleEmitters?.add(emitter)
        if dustFrozen { SpoilerDust.freeze(emitter, true) }
    }

    func applyEmitter(_ layer: LoomLayer, _ reader: inout LoomRustReader) -> Bool {
        guard reader.byte() == NodeKind.particles.rawValue, let action = reader.byte() else { return false }
        if action == 0 {
            layer.surface?.emitter?.retireFromSuperlayer()
            layer.surface?.emitter = nil
            return true
        }
        guard let area = reader.rect(), let shape = reader.text(), let mode = reader.text(),
              let render = reader.text(), let burst = reader.double() else { return false }
        let surface = layer.surfaceIfNeeded()
        let emitter = surface.emitter ?? CAEmitterLayer()
        if surface.emitter == nil {
            emitter.delegate = LoomActionlessDelegate.shared
            layer.addSublayer(emitter)
            surface.emitter = emitter
            trackEmitter(emitter)
        }
        emitter.frame = layer.bounds
        emitter.emitterPosition = area.origin
        emitter.emitterSize = area.size
        emitter.emitterShape = CAEmitterLayerEmitterShape(rawValue: shape)
        emitter.emitterMode = CAEmitterLayerEmitterMode(rawValue: mode)
        emitter.renderMode = CAEmitterLayerRenderMode(rawValue: render)
        if action & 2 != 0 {
            guard let hidden = reader.byte(), let spill = reader.double(), let keys = reader.items(minimum: 40, { r in (0..<5).compactMap { _ in r.double() } }) else { return false }
            let keyed = LoomParticleColors.apply(keys, to: emitter)
            guard let cells = reader.items(minimum: 208, { r -> CAEmitterCell? in
                guard let image = r.text(), let numbers = r.items(minimum: 8, { $0.double() }), numbers.count == 25 else { return nil }
                return CAEmitterCell.particle(image, numbers, isKeyed: keyed, theme: theme, contentsScale: scale)
            }) else { return false }
            surface.spill = spill
            emitter.isHidden = hidden != 0
            emitter.emitterCells = cells
            if emitter.speed != 0 { emitter.beginTime = CACurrentMediaTime() }
        }
        if action & 4 != 0 {
            emitter.removeAnimation(forKey: Self.burstKey)
            emitter.birthRate = action & 8 != 0 ? 1 : 0
            if burst > 0, effectBudget == nil || emitterGate.take((hostView as? any LoomPageView)?.runtime.userActions ?? 0) {
                emitter.add(CABasicAnimation("birthRate", from: 1, to: 1, seconds: burst), forKey: Self.burstKey)
            }
        }
        return true
    }
}

extension CAEmitterCell {
    static func particle(_ image: String, _ numbers: [Double], isKeyed: Bool, theme: LoomTheme, contentsScale: CGFloat) -> CAEmitterCell {
        let c = CAEmitterCell(), n = numbers, color = isKeyed ? [1, 1, 1, 1] : Array(n[15..<19])
        (c.birthRate, c.lifetime, c.lifetimeRange) = (Float(n[0]), Float(n[1]), Float(n[2]))
        (c.velocity, c.velocityRange, c.emissionLongitude, c.emissionRange) = (n[3], n[4], n[5], n[6])
        (c.spin, c.spinRange, c.scale, c.scaleRange, c.scaleSpeed) = (n[7], n[8], n[9], n[10], n[11])
        (c.xAcceleration, c.yAcceleration) = (n[12], n[13])
        c.color = CGColor(colorSpace: LoomRasterSpace.sRGB, components: color.map { CGFloat($0) })
        (c.redRange, c.greenRange, c.blueRange, c.alphaRange) = (Float(n[19]), Float(n[19]), Float(n[19]), Float(n[20]))
        if !isKeyed { (c.redSpeed, c.greenSpeed, c.blueSpeed, c.alphaSpeed) = (Float(n[21]), Float(n[22]), Float(n[23]), Float(n[24])) }
        let size = CGFloat(n[14]), name = image
        let bitmap = name.isEmpty ? Self.dot(size: size, scale: contentsScale) : (theme.images?(name) ?? ImageLayer.render(name, size: CGSize(width: size, height: size), color: LoomTheme.rgb(0xFFFFFF), scale: contentsScale, weight: nil))
        (c.contents, c.contentsScale) = (bitmap, contentsScale)
        return c
    }

    static func dot(size: CGFloat, scale: CGFloat) -> CGImage? {
        let side = size * scale
        guard side.isFinite, let pixels = LoomRuntimeLimits.bitmap(width: max(1, side), height: max(1, side), scale: 1, rounding: .down)?.width else { return nil }
        var picture = LoomPictureDrawing(size: CGSize(width: pixels, height: pixels), space: LoomRasterSpace.sRGB)
        picture.fillEllipse(picture.bounds, LoomTheme.rgb(0xFFFFFF))
        return picture.image()
    }
}

enum LoomParticleColors {
    static let behaviorsKey = "emitterBehaviors"
    static let channels = ["color.red", "color.green", "color.blue", "color.alpha"]

    static func apply(_ keys: [[Double]], to emitter: CAEmitterLayer) -> Bool {
        guard !keys.isEmpty else {
            if emitter.value(forKey: behaviorsKey) != nil { emitter.setValue(nil, forKey: behaviorsKey) }
            return false
        }
        let locations = keys.map { $0[0] }
        var behaviors: [NSObject] = []
        for (index, channel) in channels.enumerated() {
            guard let b = SpoilerDust.behavior("valueOverLife") else { emitter.setValue(nil, forKey: behaviorsKey); return false }
            b.setValue(channel, forKey: "keyPath")
            b.setValue(keys.map { $0[index + 1] }, forKey: "values")
            b.setValue(locations, forKey: "locations")
            behaviors.append(b)
        }
        emitter.setValue(behaviors, forKey: behaviorsKey)
        return true
    }
}

final class StreamedText {
    struct Band {
        let top: Int
        let image: CGImage
    }

    private struct Canvas {
        let plan: TextRasterizer.Key
        let width: Int
        let height: Int
        let left: CGFloat
        let origin: CGPoint
        let outset: CGSize

        init?(_ box: TextBox, _ plan: TextRasterizer.Key, bands: Bool, pixels: (Int, Int)? = nil) {
            self.plan = plan
            outset = box.outset
            if let pixels {
                (width, height) = pixels
                left = outset.width
                origin = TextLayer.origin(box, bounds: CGRect(origin: .zero, size: plan.size), inset: plan.inset, align: plan.align)
                return
            }
            let placed = TextLayer.placement(LOOM_TEXT_CANVAS, box, size: plan.size, inset: plan.inset, align: plan.align, scale: plan.scale, mode: plan.mode)
            guard placed.frame.width > 0, bands || !placed.reuses else { return nil }
            width = Int(placed.frame.width)
            height = Int(placed.frame.height)
            left = placed.frame.x
            origin = CGPoint(x: placed.x, y: placed.y)
        }

        func textY(_ row: Int) -> CGFloat {
            CGFloat(row) / plan.scale - outset.height - origin.y
        }

        func drawText(_ box: TextBox, in ctx: CGContext, bottom: Int, lines: ClosedRange<CGFloat>?, spoiler: TextBox.SpoilerMode = .hidden) {
            ctx.translateBy(x: 0, y: CGFloat(bottom))
            ctx.scaleBy(x: plan.scale, y: -plan.scale)
            ctx.translateBy(x: left, y: outset.height)
            ctx.translateBy(x: origin.x, y: origin.y)
            box.draw(in: ctx, color: plan.color, height: box.size.height, backingScale: plan.scale, spoiler: spoiler, isolated: true, within: lines)
        }
    }

    static let bandHeight = 512
    private let lock = NSLock()
    private weak var image: CGImage?
    private var bands: [Band] = []
    private var pixels = (width: 0, height: 0)
    private var key: TextRasterizer.Key?
    private weak var box: TextBox?

    static func fillsBands(_ box: TextBox, _ plan: TextRasterizer.Key) -> Bool {
        plan.size.height * plan.scale > CGFloat(4 * bandHeight) && box.drawsInBands
    }

    func draw(_ next: TextBox, _ plan: TextRasterizer.Key) -> CGImage? {
        guard let canvas = Canvas(next, plan, bands: false) else { return nil }
        lock.lock()
        defer { lock.unlock() }
        let kept = image == nil ? nil : keptRows(next, canvas)
        let source = image
        let drawn = LoomBitmap.draw(width: canvas.width, height: canvas.height, space: plan.space) { ctx in
            if let kept, let source {
                Self.copy(source, rows: kept.rows, in: ctx, width: canvas.width, height: canvas.height)
            }
            canvas.drawText(next, in: ctx, bottom: canvas.height, lines: kept.map { $0.top ... .infinity })
        }
        remember(next, canvas)
        (bands, image) = ([], drawn)
        return drawn
    }

    func drawBands(_ next: TextBox, _ plan: TextRasterizer.Key, pixels: (Int, Int)? = nil, spoiler: TextBox.SpoilerMode = .hidden) -> [Band]? {
        guard let canvas = Canvas(next, plan, bands: true, pixels: pixels) else { return nil }
        lock.lock()
        defer { lock.unlock() }
        let kept = bands.isEmpty ? nil : keptRows(next, canvas)
        let keptRows = kept?.rows ?? 0
        var drawn: [Band] = []
        let bandHeight = pixels == nil ? Self.bandHeight : LoomRuntimeLimits.bitmapSide / 2
        for (index, top) in stride(from: 0, to: canvas.height, by: bandHeight).enumerated() {
            let height = min(bandHeight, canvas.height - top)
            let old = index < bands.count ? bands[index] : nil
            if let old, old.image.width == canvas.width, old.image.height == height, top + height <= keptRows {
                drawn.append(old)
                continue
            }
            let rows = max(0, min(keptRows - top, height))
            let first = max(kept?.top ?? -.infinity, canvas.textY(top) - 1)
            let image = LoomBitmap.draw(width: canvas.width, height: height, space: plan.space) { ctx in
                if rows > 0, let old {
                    Self.copy(old.image, rows: rows, in: ctx, width: canvas.width, height: height)
                }
                canvas.drawText(next, in: ctx, bottom: height + top, lines: first ... max(first, canvas.textY(top + height) + 1), spoiler: spoiler)
            }
            guard let image else {
                forgetDrawing()
                return nil
            }
            drawn.append(Band(top: top, image: image))
        }
        remember(next, canvas)
        (bands, image) = (drawn, nil)
        return drawn
    }

    static func origin(_ box: TextBox, _ plan: TextRasterizer.Key, in size: CGSize) -> CGPoint? {
        var request = LoomTextPlacement()
        request.kind = UInt8(LOOM_TEXT_STREAM)
        request.frame.width = plan.size.width
        request.frame.height = plan.size.height
        request.width = size.width
        request.height = size.height
        request.scale = plan.scale
        request.mode = plan.mode
        request.outset_x = box.outset.width
        request.outset_y = box.outset.height
        let frame = loom_text_image_place(request).frame
        return frame.width > 0 ? CGPoint(x: frame.x, y: frame.y) : nil
    }

    static func show(_ drawn: [Band], on host: CALayer, layers: inout [CALayer], at origin: CGPoint, scale: CGFloat) {
        LoomLayerTransaction.begin(animated: false)
        if host.contents != nil { host.contents = nil }
        while layers.count > drawn.count { layers.removeLast().removeFromSuperlayer() }
        for (index, band) in drawn.enumerated() {
            let layer: CALayer
            if index < layers.count {
                layer = layers[index]
            } else {
                layer = CALayer()
                layer.anchorPoint = .zero
                layer.edgeAntialiasingMask = []
                layers.append(layer)
            }
            if layer.superlayer !== host { host.insertSublayer(layer, at: 0) }
            let frame = CGRect(x: origin.x, y: origin.y + CGFloat(band.top) / scale, width: CGFloat(band.image.width) / scale, height: CGFloat(band.image.height) / scale)
            if layer.contentsScale != scale { layer.contentsScale = scale }
            if layer.frame != frame { layer.frame = frame }
            if layer.contents as AnyObject? !== band.image { layer.contents = band.image }
        }
        LoomLayerTransaction.commit()
    }

    static func join(_ images: [CGImage], space: CGColorSpace) -> CGImage? {
        guard let width = images.first?.width else { return nil }
        let height = images.reduce(0) { $0 + $1.height }
        return LoomBitmap.draw(width: width, height: height, space: space) { ctx in
            ctx.setBlendMode(.copy)
            ctx.interpolationQuality = .none
            var bottom = height
            for image in images {
                bottom -= image.height
                ctx.draw(image, in: CGRect(x: 0, y: bottom, width: width, height: image.height))
            }
        }
    }

    private func forgetDrawing() {
        (bands, image, key, box) = ([], nil, nil, nil)
    }

    private func remember(_ next: TextBox, _ canvas: Canvas) {
        (key, box, pixels) = (canvas.plan, next, (canvas.width, canvas.height))
    }

    private static func copy(_ image: CGImage, rows: Int, in ctx: CGContext, width: Int, height: Int) {
        let copyWidth = min(image.width, width)
        ctx.saveGState()
        ctx.clip(to: CGRect(x: 0, y: height - rows, width: copyWidth, height: rows))
        ctx.setBlendMode(.copy)
        ctx.interpolationQuality = .none
        ctx.draw(image, in: CGRect(x: 0, y: height - image.height, width: image.width, height: image.height))
        ctx.restoreGState()
        ctx.clip(to: CGRect(x: 0, y: 0, width: width, height: height - rows))
    }

    private func keptRows(_ next: TextBox, _ canvas: Canvas) -> (top: CGFloat, rows: Int)? {
        let new = canvas.plan
        guard let old = key, let box, box.outset == canvas.outset,
              pixels.width == canvas.width || (pixels.width < canvas.width && new.mode == 0 && old.align == .start && new.align == .start && !box.key.naturalAlignment && !next.key.naturalAlignment),
              old.ink == box.inkVersion, old.mode == new.mode,
              (pixels.width == canvas.width && pixels.height == canvas.height) || !box.backgrounds.contains(where: { $0.shape == .pill || $0.shape == .block }) && !next.backgrounds.contains(where: { $0.shape == .pill || $0.shape == .block }),
              old.scale == new.scale, old.color == new.color, old.space == new.space, old.inset == new.inset,
              canvas.origin == TextLayer.origin(box, bounds: CGRect(origin: .zero, size: old.size), inset: old.inset, align: old.align),
              let top = next.unchangedHeight(since: box) else { return nil }
        let rows = Int(((top + canvas.origin.y + canvas.outset.height) * new.scale).rounded(.up))
        return rows > 0 && rows <= min(canvas.height, pixels.height) ? (top, rows) : nil
    }
}

final class TextRasterizer {
    static let shared = TextRasterizer()
    struct Key: Hashable {
        var box: UInt64
        let ink: Int
        let color: CGColor
        let size: CGSize
        let scale: CGFloat
        let inset: Insets
        let align: Align
        let space: CGColorSpace
        let mode: UInt8

        func hash(into h: inout Hasher) {
            h.combine(box)
            h.combine(size.width)
            h.combine(size.height)
            h.combine(mode)
        }

        static func == (l: Key, r: Key) -> Bool {
            l.box == r.box && l.ink == r.ink && l.size == r.size && l.scale == r.scale && l.inset == r.inset && l.align == r.align && l.mode == r.mode
                && (l.color === r.color || l.color == r.color) && (l.space === r.space || l.space == r.space)
        }

        var gravity: CALayerContentsGravity {
            mode == 1 ? .left : (mode == 2 ? .right : .center)
        }
    }

    private let cache = LoomImageCache<Key>(byteLimit: 32 << 20, countLimit: 4000)
    var cacheBytes: Int { cache.bytes }
    private(set) var rendered = 0

    static func key(_ box: TextBox, _ color: CGColor, _ size: CGSize, _ scale: CGFloat, _ inset: Insets, _ align: Align, _ space: CGColorSpace, mode: UInt8 = 0) -> Key {
        Key(box: box.serial, ink: box.inkVersion, color: color, size: size, scale: scale, inset: inset, align: align, space: space, mode: mode)
    }

    static func plan(_ box: TextBox, color: CGColor, size: CGSize, scale: CGFloat, inset: Insets, align: Align, space: CGColorSpace, fitWrapped: Bool = false) -> Key {
        let placed = TextLayer.placement(LOOM_TEXT_COMPACT, box, size: size, inset: inset, align: align, scale: scale, wrapped: fitWrapped)
        var inset = inset
        if placed.mode == 1 { inset.trailing = 0 }
        if placed.mode == 2 { inset.leading = 0 }
        let size = CGSize(width: placed.frame.width, height: size.height)
        return key(box, color, size, scale, inset, align, space, mode: placed.mode)
    }

    func store(_ key: Key, _ image: CGImage, box: TextBox) {
        guard !box.key.secret else { return }
        box.rasterized = true
        if let host = box.key.host as? RegisteredHostTextIdentity {
            if image.bytesPerRow * image.height <= 256 * 1024 {
                host.raster = (key, image)
            }
            return
        }
        cache.set(key, image, owner: box.rasterOwner)
    }

    func purge() { cache.removeAll() }

    func discard(_ key: Key) { cache.remove { $0 == key } }

    static func draw(_ box: TextBox, color: CGColor, size: CGSize, scale: CGFloat, inset: Insets, align: Align, space: CGColorSpace, selection: (range: NSRange, color: CGColor)? = nil, spoiler: TextBox.SpoilerMode = .hidden, crop: Bool = false, mode: UInt8 = 0, direct: Bool = false) -> CGImage? {
        if crop, mode == 0, size == PickerEmojiRaster.size {
            let frame = TextLayer.placement(LOOM_TEXT_FULL, box, size: size, inset: inset, align: align, scale: scale).frame
            guard frame.width > 0 else { return nil }
            if let image = PickerEmojiRaster.raster(box, color: color, scale: scale, inset: inset, width: Int(frame.width), height: Int(frame.height), space: space) {
                return image
            }
        }
        let placed = TextLayer.placement(crop ? LOOM_TEXT_CROP : LOOM_TEXT_FULL, box, size: size, inset: inset, align: align, scale: scale, mode: mode, direct: direct)
        let pw = Int(placed.frame.width), ph = Int(placed.frame.height)
        guard pw > 0 else { return nil }
        return LoomBitmap.draw(width: pw - 2 * placed.crop_x, height: ph - 2 * placed.crop_y, space: space, shareStride: true) { ctx in
            ctx.translateBy(x: CGFloat(-placed.crop_x), y: CGFloat(ph - placed.crop_y))
            ctx.scaleBy(x: scale, y: -scale)
            ctx.translateBy(x: placed.frame.x, y: placed.frame.y)
            ctx.translateBy(x: placed.x, y: placed.y)
            box.draw(in: ctx, color: color, height: box.size.height, backingScale: scale, selection: selection, spoiler: spoiler, isolated: true)
        }
    }

    static func bitmapSize(_ size: CGSize, scale: CGFloat, outset: CGSize, tall: Bool = false) -> (width: Int, height: Int)? {
        var request = LoomTextPlacement()
        request.kind = UInt8(tall ? LOOM_TEXT_TALL : LOOM_TEXT_FULL)
        request.frame.width = size.width
        request.frame.height = size.height
        request.scale = scale
        request.outset_x = outset.width
        request.outset_y = outset.height
        let frame = loom_text_image_place(request).frame
        return frame.width > 0 ? (Int(frame.width), Int(frame.height)) : nil
    }

    static func raster(_ box: TextBox, color: CGColor, size: CGSize, scale: CGFloat, inset: Insets, align: Align, space: CGColorSpace, direct: Bool = false) -> CGImage? {
        draw(box, color: color, size: size, scale: scale, inset: inset, align: align, space: space, crop: true, direct: direct)
    }

    static func raster(_ plan: Key, box: TextBox, streamed: StreamedText? = nil, direct: Bool = false) -> CGImage? {
        let scale = plan.scale
        if let streamed, let image = streamed.draw(box, plan) { return image }
        return draw(box, color: plan.color, size: plan.size, scale: scale, inset: plan.inset, align: plan.align, space: plan.space, crop: true, mode: plan.mode, direct: direct)
    }

    enum Drawing {
        case image(CGImage)
        case bands([StreamedText.Band])
    }

    func hit(_ key: Key, box: TextBox) -> CGImage? {
        if let host = box.key.host as? RegisteredHostTextIdentity {
            guard let raster = host.raster, raster.key == key else { return nil }
            return raster.image
        }
        guard box.rasterized, let hit = cache.get(key, owner: box.rasterOwner) else { return nil }
        return hit
    }

    func draw(_ plan: Key, box: TextBox, async: Bool, streamed: StreamedText? = nil, banded: Bool = false, store: Bool = true, direct: Bool = false, completion: @escaping (Drawing?) -> Void) {
        rendered += 1
        let drawing = (banded ? streamed?.drawBands(box, plan) : nil).map(Drawing.bands)
            ?? TextRasterizer.raster(plan, box: box, streamed: streamed, direct: direct).map(Drawing.image)
        if store {
            switch drawing {
            case .image(let image): self.store(plan, image, box: box)
            case .bands(let bands): cache.reserve(plan, bytes: bands.reduce(0) { $0 + $1.image.bytesPerRow * $1.image.height }, owner: box.rasterOwner)
            case nil: break
            }
        }
        completion(drawing)
    }
}

extension LoomInlineEmoji {
    func host(_ box: TextBox, in layer: CALayer, at origin: CGPoint, renderer: LoomPageLayers?, tint: CGColor, revealed: Bool) {
        if parent == nil { renderer?.emojiLayers.add(self) }
        let ink = box.hostInlineMediaTint ?? tint
        if update(box.emojiRects(), at: origin, in: layer, revealed: revealed, tint: ink, images: renderer?.images, themed: renderer?.theme.images,
                  host: renderer?.hostView, own: { LoomFramesLayer.inline($0, after: $1, size: $2, scale: layer.contentsScale, tint: ink) }) {
            renderer?.inlineMediaLayers.add(self)
            renderer?.onInlineMedia?()
        }
    }
}

enum TextLayer {
    static let outset = LoomTextOutset.standard
    static var reducesMotion: () -> Bool = { LoomMotionPreferences.reduceMotion }

    static func drawsLive(_ box: TextBox, color: CGColor, space: CGColorSpace) -> Bool {
        guard space !== LoomRasterSpace.sRGB || !box.emojis.isEmpty, box.spoilers.isEmpty, box.images.isEmpty, box.backgrounds.isEmpty, box.quotes.isEmpty, LoomRasterSpace.isChromatic(color), let ink = box.singleInk else { return false }
        if let ink, !box.emojis.isEmpty ? !TextLayer.sameInk(ink, color) : true { return false }
        return true
    }

    static var drawsIntoStores = true

    static func storable(_ box: TextBox) -> Bool {
        drawsIntoStores && box.spoilers.isEmpty && box.images.isEmpty && box.backgrounds.isEmpty && box.quotes.isEmpty && box.emojis.isEmpty && box.singleInk != nil
    }

    static func sameInk(_ a: CGColor, _ b: CGColor) -> Bool {
        let space = LoomRasterSpace.sRGB
        guard let x = a.converted(to: space, intent: .defaultIntent, options: nil)?.components, let y = b.converted(to: space, intent: .defaultIntent, options: nil)?.components, x.count == y.count else { return false }
        return zip(x, y).allSatisfy { abs($0 - $1) < 0.5 / 255 }
    }

    static func placement(_ kind: Int32, _ box: TextBox, size: CGSize, inset: Insets, align: Align, scale: CGFloat, mode: UInt8 = 0,
                          direct: Bool = false, wrapped: Bool = false, origin: CGPoint = .zero) -> LoomTextImage {
        var request = LoomTextPlacement()
        request.kind = UInt8(kind)
        request.frame = LoomPaintBounds(x: origin.x, y: origin.y, width: size.width, height: size.height)
        request.width = box.size.width
        request.height = box.size.height
        request.leading = inset.leading
        request.trailing = inset.trailing
        request.top = inset.top
        request.bottom = inset.bottom
        request.align = align.rawValue
        request.hosted = box.key.host != nil
        request.fractional = box.key.smooth
        if kind == LOOM_TEXT_ORIGIN { return loom_text_image_place(request) }
        let edge = kind == LOOM_TEXT_COMPACT ? outset : box.outset
        request.outset_x = edge.width
        request.outset_y = edge.height
        request.scale = scale
        request.mode = mode
        request.direct = direct
        request.wrapped = wrapped
        request.piece = box.piece != nil
        let plan = kind == LOOM_TEXT_LIVE ? nil : loom_text_image_place(request)
        if let plan, !plan.needs_ink { return plan }
        if let rect = kind == LOOM_TEXT_COMPACT ? box.planInk() : box.ink() {
            request.measured = true
            request.smooth = box.smoothFonts(at: scale)
            request.ink = LoomPaintBounds(x: rect.minX, y: rect.minY, width: rect.width, height: rect.height)
        } else if let plan { return plan }
        return loom_text_image_place(request)
    }

    static func liveFrame(_ box: TextBox, bounds: CGRect, inset: Insets, align: Align) -> (frame: CGRect, at: CGPoint) {
        let placed = placement(LOOM_TEXT_LIVE, box, size: bounds.size, inset: inset, align: align, scale: 1, origin: bounds.origin)
        let r = placed.frame
        return (CGRect(x: r.x, y: r.y, width: r.width, height: r.height), CGPoint(x: placed.x, y: placed.y))
    }

    static func origin(_ box: TextBox, bounds: CGRect, inset: Insets, align: Align) -> CGPoint {
        let placed = placement(LOOM_TEXT_ORIGIN, box, size: bounds.size, inset: inset, align: align, scale: 1)
        return CGPoint(x: placed.x, y: placed.y)
    }

    static func drawText(_ box: TextBox, in ctx: CGContext, bounds: CGRect, color: CGColor, inset: Insets, align: Align, backingScale: CGFloat = 1, selection: (range: NSRange, color: CGColor)? = nil, spoiler: TextBox.SpoilerMode = .hidden, within lines: ClosedRange<CGFloat>? = nil) {
        let o = origin(box, bounds: bounds, inset: inset, align: align)
        ctx.translateBy(x: bounds.minX + o.x, y: bounds.minY + o.y)
        box.draw(in: ctx, color: color, height: box.size.height, backingScale: backingScale, selection: selection, spoiler: spoiler, isolated: true, within: lines)
    }

    static func placeDust(_ dust: inout [CAEmitterLayer], in parent: CALayer, box: TextBox, at origin: CGPoint, color: CGColor, renderer: LoomPageLayers) {
        let rects = box.spoilerRects()
        while dust.count > rects.count { dust.removeLast().retireFromSuperlayer() }
        while dust.count < rects.count {
            let layer = SpoilerDust.make()
            renderer.trackEmitter(layer)
            parent.addSublayer(layer)
            dust.append(layer)
        }
        for (layer, area) in zip(dust, rects) {
            let rect = area.offsetBy(dx: origin.x, dy: origin.y)
            SpoilerDust.update(layer, rect: rect, color: box.hostSpoilerColor ?? color)
        }
    }
}

final class LiveTextLayer: CALayer {
    struct Key: Equatable {
        var box: UInt64
        let ink: Int, color: CGColor, size: CGSize, scale: CGFloat, offset: CGPoint, space: CGColorSpace

        static func == (l: Key, r: Key) -> Bool {
            l.box == r.box && l.ink == r.ink && l.size == r.size && l.scale == r.scale && l.offset == r.offset
                && (l.color === r.color || l.color == r.color) && (l.space === r.space || l.space == r.space)
        }
    }

    var key: Key?
    var align: Align = .start
    var version = 0
    weak var box: TextBox?
    var color: CGColor = LoomTheme.rgb(0)
    var offset: CGPoint = .zero

    override init() {
        super.init()
        anchorPoint = .zero
    }

    override init(layer: Any) {
        super.init(layer: layer)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func action(forKey event: String) -> CAAction? { NSNull() }

    struct Raster {
        let box: TextBox
        let color: CGColor
        let offset: CGPoint
        let scale: CGFloat
        let width, height: Int
        let space: CGColorSpace

        func draw() -> CGImage? {
            LoomBitmap.draw(width: width, height: height, space: space, shareStride: true) { ctx in
                ctx.concatenate(CGAffineTransform(a: scale, b: 0, c: 0, d: -scale, tx: offset.x * scale, ty: CGFloat(height) - offset.y * scale))
                box.draw(in: ctx, color: color, height: box.size.height, backingScale: scale, isolated: true)
            }
        }
    }

    static func spec(_ box: TextBox, bounds: CGRect, inset: Insets, align: Align, color: CGColor, scale: CGFloat, space: CGColorSpace) -> (frame: CGRect, key: Key) {
        let (frame, at) = TextLayer.liveFrame(box, bounds: bounds, inset: inset, align: align)
        let offset = CGPoint(x: at.x - frame.minX, y: at.y - frame.minY)
        return (frame, Key(box: box.serial, ink: box.inkVersion, color: color, size: frame.size, scale: scale, offset: offset, space: space))
    }

    func install(_ text: TextBox, _ spec: (frame: CGRect, key: Key)) -> Bool {
        if frame != spec.frame { frame = spec.frame }
        guard key != spec.key || box !== text else { return false }
        key = spec.key; box = text; color = spec.key.color; offset = spec.key.offset
        version &+= 1
        prepareContents(space: spec.key.space)
        return true
    }

    func prepareContents(space: CGColorSpace) {
        let scale = contentsScale
        if let box, box.emojis.isEmpty, !box.rastersOnMain,
           let size = LoomRuntimeLimits.bitmap(width: bounds.width, height: bounds.height, scale: scale),
           CGFloat(size.width) == bounds.width * scale, CGFloat(size.height) == bounds.height * scale {
            let raster = Raster(box: box, color: color, offset: offset, scale: scale, width: size.width, height: size.height, space: space)
            if box.key.host == nil, let image = raster.draw() { contents = image; return }
        }
        setNeedsDisplay()
        displayIfNeeded()
    }

    override func draw(in ctx: CGContext) {
        guard let box = box else { return }
        if !contentsAreFlipped() {
            ctx.concatenate(CGAffineTransform(a: 1, b: 0, c: 0, d: -1, tx: 0, ty: bounds.height))
        }
        ctx.translateBy(x: offset.x, y: offset.y)
        box.draw(in: ctx, color: color, height: box.size.height, backingScale: contentsScale, isolated: true)
    }
}

enum ImageLayer {
    static let placeholderName = "loom.imagePlaceholder"
    static let fullCenter = CGRect(x: 0, y: 0, width: 1, height: 1)

    struct RenderKey: Hashable {
        let name: String
        let width, height: CGFloat
        let color: UInt64
        let scale: CGFloat
        let weight: String?
        var imageScale: CGFloat = 0
        var symbolsOnly = false
        var mode: String?
        var tint: UInt64?
        var symbolSize: CGFloat = 0
        var symbolRaster = false, symbolFallback = false, hidesMissingSymbol = false
        var gray = false, original = false, greyTint = false
        var icons = 0
    }

    static let cache = LoomImageCache<RenderKey>(byteLimit: 16 << 20, countLimit: 512)
    static let placeholders = LoomImageCache<RenderKey>(byteLimit: 1 << 20, countLimit: 128)

    static func colorKey(_ c: CGColor) -> UInt64 {
        var v: UInt64 = 0
        for comp in c.components ?? [] { v = v &* 1_000_003 &+ UInt64(max(0, min(1, comp)) * 65535) }
        return v
    }

    static func gravity(_ mode: String) -> CALayerContentsGravity {
        if mode.hasPrefix("slice") || mode.hasPrefix("nine") || mode.hasPrefix("viewport") { return .resize }
        return ordinaryGravity(mode)
    }

    static func ordinaryGravity(_ mode: String) -> CALayerContentsGravity {
        switch mode {
        case "center": return .center
        case "fill", "aspectFill": return .resizeAspectFill
        case "stretch", "resize": return .resize
        default: return .resizeAspect
        }
    }

    static func clips(_ mode: String) -> Bool { LoomImageTransform.clips(mode) }

    static func renderKey(_ name: String, size: CGSize, color: UInt64, scale: CGFloat, style s: borrowing Style, font: FontSpec, theme: LoomTheme? = nil, symbolFallback: Bool = false, raster: Bool = false) -> RenderKey {
        let img = s.leafImage, symbol = LoomSymbolStyle.of(img.symbol, name: name), weight = isSymbolName(name) ? (symbol?.weight ?? font.weight) : nil
        return RenderKey(name: name, width: size.width, height: size.height, color: color, scale: scale, weight: weight == "regular" ? nil : weight,
                         imageScale: theme?.resolvedImageScale(fallback: scale) ?? 0, symbolsOnly: theme?.symbolsOnly ?? false, symbolSize: symbol?.size ?? 0,
                         symbolRaster: raster, symbolFallback: symbolFallback, hidesMissingSymbol: symbol.map { $0.fallback == nil } ?? false,
                         gray: theme != nil && img.linearGray, original: theme != nil && img.originalColors, greyTint: theme != nil && img.greyTint, icons: theme?.icons?.identity ?? 0)
    }

    static func image(for e: Element, size frame: CGSize, theme: LoomTheme, scale: CGFloat) -> CGImage? {
        e.withStyle { s in
            let fallback = LoomSymbolStyle.fallback(s.leafImage.symbol, name: s.image)
            return resolvePlain(s, font: e.effectiveFont, foreground: e.effectiveForeground, name: fallback ?? s.image,
                                symbolFallback: fallback, size: frame, scale: scale, theme: theme, flattened: true).image
        }
    }

    static func directlyTinted(_ name: String, key k: RenderKey, tint: CGColor, size: CGSize, scale: CGFloat, theme: LoomTheme) -> CGImage? {
        guard k.symbolSize > 0, !k.symbolFallback, LoomSymbolStyle.isAvailable(name), !LoomImageNames.isWatched(name), theme.icons?.contains(name) != true, theme.images?(name) == nil else { return nil }
        return resolve(name, size: size, color: tint, scale: scale, weight: k.weight, symbolSize: k.symbolSize, symbolRaster: k.symbolRaster, symbolsOnly: theme.symbolsOnly, hidesMissingSymbol: k.hidesMissingSymbol, icons: theme.icons).image
    }

    static func ownTint(_ e: Element, theme: LoomTheme) -> CGColor? { e.withStyle { ownTint($0, theme: theme) } }
    static func ownTint(_ s: borrowing Style, theme: LoomTheme) -> CGColor? { s.tint.flatMap(theme.colorOrNil) }

    static func resolvePlain(_ s: borrowing Style, font: FontSpec, foreground: ColorRef?, name: String, symbolFallback: String?,
                             size: CGSize, scale: CGFloat, theme: LoomTheme, flattened: Bool = false) -> (image: CGImage?, center: CGRect) {
        let mode = s.leafImage.mode
        let color = theme.color(foreground, default: "accent")
        let tint = ownTint(s, theme: theme)
        let raster = symbolFallback == nil ? LoomSymbolStyle.rasterSize(s, font: font, mode: mode, scale: scale) : nil
        let target = raster ?? (!flattened && size == .zero ? CGSize(width: 20, height: 20) : size)
        var base = renderKey(name, size: target, color: colorKey(color), scale: scale, style: s, font: font, theme: theme, symbolFallback: symbolFallback != nil, raster: raster != nil)
        if !flattened, mode.hasPrefix("slice") || mode.hasPrefix("nine") { base.mode = mode }
        var key = base
        key.tint = tint.map(colorKey)
        let image: CGImage?
        if let cached = cache.get(key) {
            image = cached
        } else if let tint, let direct = directlyTinted(name, key: key, tint: tint, size: target, scale: scale, theme: theme) {
            image = direct
            cache.set(key, direct)
        } else {
            let plain: CGImage?
            var found = true
            if tint != nil, let cached = cache.get(base) {
                plain = cached
            } else {
                let source: CGImage?
                if let themed = theme.images?(name) {
                    source = symbolFallback == nil ? themed : tinted(themed, color) ?? themed
                } else if !theme.symbolsOnly && LoomImageNames.isWatched(name) {
                    source = nil
                } else if !flattened, let placeholder = placeholders.get(base) {
                    source = placeholder
                    found = false
                } else {
                    (source, found) = resolve(name, size: target, color: color, scale: scale, weight: base.weight,
                                              symbolSize: base.symbolSize, symbolRaster: base.symbolRaster, symbolsOnly: theme.symbolsOnly,
                                              hidesMissingSymbol: base.hidesMissingSymbol, original: base.original, icons: theme.icons)
                }
                let shaded = base.gray ? source.map(LoomLinearGray.image) : source
                if !flattened, let shaded, let insets = LoomImageTransform.nine(mode) {
                    plain = nine(shaded, insets: insets, size: target, scale: scale) ?? shaded
                } else {
                    plain = shaded
                }
                if found { cache.set(base, plain) }
                else if !flattened { placeholders.set(base, source) }
            }
            if let tint, let plain {
                image = tinted(plain, tint, grey: base.greyTint) ?? (flattened ? nil : plain)
                if found, let image { cache.set(key, image) }
            } else {
                image = plain
                if !flattened, tint != nil, found { cache.set(key, nil) }
            }
        }
        guard !flattened, let image, let insets = LoomImageTransform.slice(mode) else { return (image, fullCenter) }
        let imageSize = CGSize(width: CGFloat(image.width) / base.imageScale, height: CGFloat(image.height) / base.imageScale)
        return (image, LoomImageTransform.contentsCenter(insets, imageSize: imageSize))
    }

    private static func inRGB(_ image: CGImage) -> CGImage? {
        guard let space = image.colorSpace, space.model != .rgb else { return image }
        guard let ctx = LoomRasterSpace.context(width: image.width, height: image.height) else { return nil }
        ctx.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        return ctx.makeImage()
    }

    static func tinted(_ original: CGImage, _ color: CGColor, grey: Bool = false, space: CGColorSpace? = nil) -> CGImage? {
        guard let image = grey ? inRGB(original) : original else { return nil }
        guard let ctx = LoomRasterSpace.context(width: image.width, height: image.height, space: space ?? image.colorSpace ?? LoomRasterSpace.sRGB) else { return nil }
        let r = CGRect(x: 0, y: 0, width: image.width, height: image.height)
        ctx.clip(to: r, mask: image)
        ctx.setFillColor(color)
        ctx.fill(r)
        return ctx.makeImage()
    }

    static func nine(_ image: CGImage, insets: NSEdgeInsets, size: CGSize, scale: CGFloat) -> CGImage? {
        guard let (pw, ph) = LoomRuntimeLimits.bitmap(width: size.width, height: size.height, scale: scale, rounding: .towardZero), let bitmap = LoomBitmap(width: pw, height: ph, space: LoomRasterSpace.sRGB) else { return nil }
        let ctx = bitmap.context
        ctx.scaleBy(x: scale, y: scale)
        ctx.interpolationQuality = .high
        LoomImageTransform.drawSlice(image, in: ctx, bounds: CGRect(origin: .zero, size: size), insets: insets, scale: scale)
        return bitmap.makeImage()
    }

    static func isSymbolName(_ name: String) -> Bool {
        !name.isEmpty && name.utf8.allSatisfy { ($0 >= 97 && $0 <= 122) || ($0 >= 48 && $0 <= 57) || $0 == 46 }
    }

    static func checkboxImage(_ name: String, _ style: borrowing Style, _ font: FontSpec, _ foreground: ColorRef?, size: CGSize, theme: LoomTheme, scale: CGFloat) -> (CGImage?, CGFloat) {
        guard !name.isEmpty else { return (nil, scale) }
        if let image = theme.images?(name) { return (image, theme.resolvedImageScale(fallback: scale)) }
        let color = theme.color(foreground, default: "accent"), size = size == .zero ? CGSize(width: 20, height: 20) : size
        let key = renderKey(name, size: size, color: colorKey(color), scale: scale, style: style, font: font)
        if let cached = cache.get(key) { return (cached, scale) }
        let image = render(name, size: size, color: color, scale: scale, weight: key.weight, symbolSize: key.symbolSize, hidesMissingSymbol: key.hidesMissingSymbol)
        cache.set(key, image)
        return (image, scale)
    }

    static func render(_ name: String, size: CGSize, color: CGColor, scale: CGFloat, weight: String?, symbolSize: CGFloat = 0, symbolsOnly: Bool = false, hidesMissingSymbol: Bool = false) -> CGImage? {
        resolve(name, size: size, color: color, scale: scale, weight: weight, symbolSize: symbolSize, symbolsOnly: symbolsOnly, hidesMissingSymbol: hidesMissingSymbol).image
    }

    static func resolve(_ name: String, size: CGSize, color: CGColor, scale: CGFloat, weight: String?, symbolSize: CGFloat = 0, symbolRaster: Bool = false, symbolsOnly: Bool = false, hidesMissingSymbol: Bool = false, original: Bool = false, icons: LoomIconSet? = nil) -> (image: CGImage?, found: Bool) {
        guard let (pw, ph) = LoomRuntimeLimits.bitmap(width: size.width, height: size.height, scale: scale, rounding: .towardZero),
              !symbolsOnly || pw * ph <= 512 * 512 else { return (nil, true) }
        let scheme = name.utf8.contains(58)
        var image: LoomImage? = symbolsOnly || scheme ? nil : icons?.image(named: name)
        if image == nil, #available(macOS 11.0, *), !scheme, isSymbolName(name) {
            image = LoomImage(symbol: name, size: symbolSize > 0 ? symbolSize : min(size.width, size.height) * 0.8, weight: LoomTheme.weight(weight ?? "regular"))
        }
        if symbolsOnly && image == nil { return (nil, true) }
        let symbol = image != nil
        if image == nil, !scheme, LoomRuntimeLimits.isPlainImageName(name) { image = LoomImageNames.named(name) }
        if image == nil, hidesMissingSymbol { return (nil, false) }
        guard let bitmap = LoomBitmap(width: pw, height: ph, space: LoomRasterSpace.sRGB) else { return (nil, true) }
        let ctx = bitmap.context
        let pixels = symbolRaster && image != nil
        if !pixels { ctx.scaleBy(x: scale, y: scale) }
        let canvas = pixels ? CGRect(x: 0, y: 0, width: pw, height: ph) : CGRect(origin: .zero, size: size)
        if let img = image {
            let r = pixels ? canvas : LoomSymbolStyle.drawRect(natural: img.size, in: size, shrinkOnly: symbolSize > 0)
            img.draw(in: r, of: ctx)
            if !original || symbol {
                ctx.setBlendMode(.sourceIn)
                ctx.setFillColor(color)
                ctx.fill(canvas)
            }
        } else {
            ctx.setFillColor(color)
            ctx.fillEllipse(in: CGRect(origin: .zero, size: size).insetBy(dx: size.width * 0.2, dy: size.height * 0.2))
        }
        return (bitmap.makeImage(), image != nil)
    }
}

final class LetterLayer: LoomActionlessCALayer {}

final class LoomBakedGlassLayer: LoomActionlessCALayer {}

open class SimpleLayer: CALayer {
    public var didExitHierarchy: (() -> Void)?
    public var isInHierarchy: Bool = false {
        didSet {
            if !isInHierarchy { didExitHierarchy?() }
        }
    }

    override open func action(forKey event: String) -> CAAction? {
        if event == kCAOnOrderIn {
            isInHierarchy = true
        } else if event == kCAOnOrderOut {
            isInHierarchy = false
        }
        return NSNull()
    }

    override public init() {
        super.init()
        contentsScale = System.backingScale
    }

    public init(frame frameRect: NSRect) {
        super.init()
        contentsScale = System.backingScale
        frame = frameRect
    }

    override public init(layer: Any) {
        super.init(layer: layer)
    }

    required public convenience init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }
}

public final class LoomLayerHostRootLayer: CALayer {
    weak var host: LoomLayerHost?
    fileprivate var foreground: CALayer?

    public override func layoutSublayers() {
        super.layoutSublayers()
        host?.rootLayerDidLayout()
    }
}

extension LoomLayerHost {
    public var foreground: CALayer {
        if let plane = layer.foreground { return plane }
        let plane = LoomPlaneLayer.make()
        plane.anchorPoint = .zero
        layer.foreground = plane
        renderer.raisedHost = { [weak plane] in plane }
        rebuild()
        return plane
    }
}
