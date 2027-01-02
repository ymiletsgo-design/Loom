import CLoomBridge
import CLoomMacDisplay
import Foundation
import LoomApp
import LoomBridge
import LoomCore
import LoomCoreAnimation
import LoomCoreAnimationCA

final class LoomPageLayers: LoomEffectHost {
    weak var hostView: LoomHost?
    var theme: LoomTheme { didSet { themeGeneration &+= 1 } }
    private(set) var themeGeneration = 0
    let root: CALayer
    var scale: CGFloat = 2, interfaceScale: CGFloat = 1
    var space = LoomRasterSpace.of(nil)
    var renderMargins: (create: CGFloat, keep: CGFloat) = (200, 520) { didSet { renderMargins.keep = max(renderMargins.create, renderMargins.keep) } }
    let gradientSpaces = LoomGradientSpaces<CAGradientLayer>()
    var windowInactive = false
    var rescaling = false
    var trust: LoomTrust = .untrusted
    var effectBudget: LoomEffectBudget?
    var emitterGate = LoomUserActionGate(runsPerAction: LoomEffectBudget.plugin.emitters)
    var shaderLibrary: Int?, portableShaders: Set<String> = []
    var raisedHost: (() -> CALayer?)?
    private(set) lazy var pausedLayers = NSHashTable<CALayer>.weakObjects()
    var nativeKinds: Set<NodeKind> = [.searchField, .tokenField]

    var glassPool: [LoomGlassKey: [LoomGlass]] = [:]
    var hostedGlassPool: [UInt32: LoomHostedGlassSlot] = [:]
    var glassFactory: LoomGlassFactory?, glassGroupFactory: LoomGlassGroupFactory?
    var glassTierPool: [UInt32: LoomGlassTier] = [:]
    var liveGlassGroups: [ObjectIdentifier: LoomHostedGlassGroupSlot] = [:]
    var materialPool: [LoomMaterialKey: [LoomMaterial]] = [:]
    private(set) lazy var followingMaterials = NSHashTable<LoomMaterial>.weakObjects()

    lazy var emojiLayers = NSHashTable<LoomInlineEmoji>.weakObjects()
    private(set) lazy var inlineMediaLayers = NSHashTable<LoomInlineEmoji>.weakObjects()
    var hasPlayableMedia: Bool { inlineMediaLayers.count > 0 }
    var onInlineMedia: (() -> Void)?

    func updateInlinePlayback(visible: CGRect?) {
        for media in inlineMediaLayers.allObjects {
            guard let layer = media.parent, media.hasMedia else { inlineMediaLayers.remove(media); continue }
            media.updatePlayback(visible: visible) { layer.convert($0, to: root) }
        }
    }

    var particleEmitters: NSHashTable<CAEmitterLayer>?
    var dustFrozen = false {
        didSet {
            guard dustFrozen != oldValue else { return }
            for emitter in particleEmitters?.allObjects ?? [] { SpoilerDust.freeze(emitter, dustFrozen) }
        }
    }

    init(theme: LoomTheme, root: CALayer) {
        self.theme = theme
        self.root = root
        LoomCaches.watchMemoryPressure()
    }

    deinit {
        for emoji in emojiLayers.allObjects { emoji.removeAll() }
        LoomLayerTransaction.still { Self.dismantle(root) }
    }

    static func dismantle(_ layer: CALayer) {
        guard let sublayers = layer.sublayers else { return }
        for s in sublayers { dismantle(s) }
        layer.sublayers = nil
    }

    weak var images: LoomImageSource?
    private static let shownImageLimit = 4096
    private var shownImages = Set<String>()

    func hasShown(imageNamed name: String) -> Bool { shownImages.contains(name) }

    func noteShown(imageNamed name: String) {
        if shownImages.count >= Self.shownImageLimit { shownImages.removeAll(keepingCapacity: true) }
        shownImages.insert(name)
    }
}

extension LoomPageLayers: LoomPausedLayerStore {
    func holdsPaused(_ layer: LoomPausableLayer) -> Bool { (layer as? CALayer).map(pausedLayers.contains) ?? false }

    func notePaused(_ layer: LoomPausableLayer) {
        guard let layer = layer as? CALayer else { return }
        pausedLayers.add(layer)
    }
}

extension ImageLayer {
    static func checkboxPaint(_ style: borrowing Style, _ font: FontSpec, _ foreground: ColorRef?, _ size: CGSize, _ theme: LoomTheme, _ scale: CGFloat) -> Any {
        let base = checkboxImage(style.image, style, font, foreground, size: size, theme: theme, scale: scale)
        let mark = checkboxImage(style.leafImage.checkmark, style, font, foreground, size: size, theme: theme, scale: base.1)
        return LoomMacPaintPair(base.0, base.1, mark.0, mark.1)
    }
}

final class PaintedText {
    let box: TextBox, key: TextRasterizer.Key
    private let palette: Int
    let streamed: StreamedText?
    var bands: [CALayer]

    static func canFit(_ box: TextBox) -> Bool {
        box.wrapped && box.lines.count > 1 && !box.truncated && box.key.align == .start &&
            box.key.spans.isNull && box.key.markdown.isEmpty && !box.themed && box.emojis.isEmpty
    }

    func matches(_ next: PaintedText) -> Bool {
        if next.box.key.host == nil && next.box === box { return key == next.key && palette == next.palette }
        var previous = key
        previous.box = next.key.box
        guard previous == next.key else { return false }
        let text = next.box
        if text.key.host != nil { return text.hasSameHostInk(as: box) }
        return text.width != box.width && palette == next.palette && Self.canFit(text) &&
            text.key == box.key && text.key.hasSameUnits(as: box.key) &&
            box.shows(text.lines, at: text.origins, size: text.size, truncated: text.truncated)
    }

    init(_ box: TextBox, _ key: TextRasterizer.Key, palette: Int, after old: PaintedText?) {
        let old = old.flatMap { box.continues($0.box) ? $0 : nil }
        (self.box, self.key, self.palette) = (box, key, palette)
        streamed = old.map { $0.streamed ?? StreamedText() }
        bands = old?.bands ?? []
        if let old { TextRasterizer.shared.discard(old.key) }
    }
}

final class ArrivingPicture {
    let request = LoomImageRequestSlot<CGImage?>()
    let key: (name: String, options: LoomImageOptions?)
    weak var source: LoomImageSource?, shown: CGImage?
    init(name: String, options: LoomImageOptions) { key = (name, options) }
    deinit { request.cancel() }
}

extension LoomPageLayers {
    static func pressPane(_ layer: CALayer, _ frame: CGRect, _ press: CGAffineTransform, _ motion: Int, _ park: UInt32) {
        guard let pane = layer as? LoomLayer else { return }
        if park == 1 << 31 {
            pane.surface?.page?.removeDisplacement(pane)
            if let map = pane.sublayers?.first(where: { $0.name == LoomBackdropDisplacement.mapName }) {
                map.name = nil
                map.zPosition = 0
            }
            return
        }
        if park & (1 << 30) != 0 {
            if let surface = pane.surface, let group = surface.glassGroup {
                surface.page?.recycleGlassGroup(group, park: park)
                surface.glassGroup = nil
            }
            return
        }
        if park != 0 {
            if let surface = pane.surface, let member = surface.hostedGlass {
                surface.page?.recycleHostedGlass(member, park: park)
                surface.hostedGlass = nil
            }
            return
        }
        if let member = pane.surface?.hostedGlass, let tier = member.group {
            let alpha = CGFloat(pane.opacity)
            if member.glass.view.alphaValue != alpha { member.glass.view.alphaValue = alpha }
            if member.placed != frame || member.refreshPlacement {
                let resize = member.placed != frame && tier.owner?.blends == true ? pane.animation(forKey: "loom.resize.bounds") as? CABasicAnimation : nil
                let transition = resize.map { LoomGlassTransition(duration: $0.duration, timingFunction: $0.timingFunction ?? CAMediaTimingFunction(name: .easeOut)) }
                member.placed = frame
                member.refreshPlacement = false
                member.placedLayers = tier.group.place(member.glass, frame: frame, transition: transition)
            }
        }
        guard press.a != 0 else { return }
        let transform = CATransform3DMakeAffineTransform(press), spring: LoomSpring? = [nil, .pressScale, .liftOn, .liftOff][motion]
        guard let member = pane.surface?.hostedGlass, member.group != nil else { return LoomGlassTouch.apply(pane, press.isIdentity ? nil : transform, spring: spring) }
        member.press(transform, spring: spring)
    }

    func leaf(_ text: TextSystem, _ kind: LoomMacResource, _ s: borrowing Style, _ font: FontSpec, _ foreground: ColorRef?, _ size: CGSize, _ textFlags: UInt32, always: Bool = false) -> Any? {
        let scale = text.scale, theme = text.theme
        if kind == .text {
            guard always || s.isDirectText else { return nil }
            let color = theme.color(foreground, default: "text"), revealed = textFlags & 1 != 0, space = space
            func paint(_ image: CGImage?, _ gravity: CALayerContentsGravity) -> Any { LoomMacPaintImage(image, scale, gravity, false, ImageLayer.fullCenter, true) }
            let box = text.box(s, font: font, foreground: foreground, maxWidth: size.width)
            let keepsText = s.keepsShownText, morphs = s.morphsText, slides = morphs && textFlags & 32 != 0, align = s.pageTextFlow.align, curve = s.motionCurve
            func attached(_ paint: Any) -> Any {
                let ink: Any
                if textFlags & 16 != 0 {
                    let bounds = CGRect(origin: .zero, size: size)
                    let origin = TextLayer.origin(box, bounds: bounds, inset: Insets(), align: align)
                    ink = LoomMacRevealText(paint, LoomRevealMask()) { counts in
                        box.revealPaths(counts.map(\.intValue), origin: origin, bounds: bounds)
                    }
                } else { ink = paint }
                guard keepsText || !box.emojis.isEmpty || !box.spoilers.isEmpty && !revealed else { return ink }
                return LoomMacTextMedia(ink, box.size, box.key.smooth && box.key.host == nil) { [weak self] layer, kept, origin in
                    var media = kept as? LoomInlineEmoji ?? (keepsText ? LoomMorphingText() : LoomInlineEmoji())
                    if keepsText != (media is LoomMorphingText) { let paint = media.paint; media.removeAll(); media = keepsText ? LoomMorphingText() : LoomInlineEmoji(); media.paint = paint }
                    media.keep(LoomMacKeptPaint(layer))
                    let plain = media.isEmpty
                    if !plain || !box.emojis.isEmpty || !keepsText { media.host(box, in: layer, at: origin, renderer: self, tint: color, revealed: revealed) }
                    if let self, !revealed && !box.spoilers.isEmpty { TextLayer.placeDust(&media.covers, in: layer, box: box, at: origin, color: color, renderer: self) }
                    else { media.covers.forEach { $0.removeFromSuperlayer() }; media.covers = [] }
                    (media as? LoomMorphingText)?.show(TextMorph.Side(box: box, color: color, bounds: CGRect(origin: .zero, size: size), inset: Insets(), align: align), in: layer, scale: scale, space: space, curve: curve, morphs: morphs, prefix: Int(textFlags >> 6) - 1, slides: slides, plain: plain && textFlags & 16 == 0)
                    return media
                }
            }
            guard size.width > 0, size.height > 0, !(s.pushesContent && box.string.length == 0) else { return keepsText ? attached(paint(nil, .center)) : paint(nil, .center) }
            if let pixels = TextRasterizer.bitmapSize(size, scale: scale, outset: box.outset, tall: true) {
                guard textFlags & 4 != 0, !box.key.secret, !box.rastersOnMain,
                      box.key.host != nil || box.piece == nil && box.images.isEmpty && box.spoilers.isEmpty && box.emojis.isEmpty else { return paint(nil, .center) }
                let key = TextRasterizer.key(box, color, size, scale, Insets(), align, space)
                return attached(LoomMacPaintGrown(scale, .center, false) { [palette = theme.identity] layer, _ in
                    let ink = PaintedText(box, key, palette: palette, after: nil)
                    layer.contents = nil
                    LoomImagePipeline.background { [weak ink, weak layer] in
                        guard ink != nil, let bands = StreamedText().drawBands(box, key, pixels: pixels, spoiler: revealed ? .shown : .hidden) else { return }
                        LoomImagePipeline.onMain {
                            guard let layer, let ink, LoomMacKeptPaint(layer) as? PaintedText === ink else { return }
                            let at = CGPoint(x: -box.outset.width, y: -box.outset.height)
                            StreamedText.show(bands, on: layer, layers: &ink.bands, at: at, scale: scale)
                        }
                    }
                    return ink
                })
            }
            let liveSpoiler = !revealed && !box.spoilers.isEmpty && box.hostDecoration?.drawsLiveWithConcealedSpoilers == true
            if !box.spoilers.isEmpty && !liveSpoiler {
                let concealed = !revealed && box.spoilers.contains(NSRange(location: 0, length: box.string.length))
                return attached(paint(concealed ? nil : TextRasterizer.draw(box, color: color, size: size, scale: scale, inset: Insets(), align: align, space: space, spoiler: revealed ? .shown : .hidden), .center))
            }
            let plan = TextRasterizer.plan(box, color: color, size: size, scale: scale, inset: Insets(), align: align, space: space, fitWrapped: PaintedText.canFit(box))
            let gravity = plan.gravity, cached = TextRasterizer.shared.hit(plan, box: box)
            let host = box.key.host != nil, small = plan.size.width * plan.size.height <= 2048
            let grows = box.emojis.isEmpty && StreamedText.fillsBands(box, plan), keeps = host || !grows && !small && plan.mode != 0
            let nativeInk = liveSpoiler || TextLayer.drawsLive(box, color: color, space: space)
            if textFlags & 2 == 0, nativeInk || (!host && !grows && textFlags & 8 == 0 && TextLayer.storable(box)) {
                return attached(LoomMacPaintGrown(scale, gravity, false) { layer, kept in
                    let old = (kept as? (LiveTextLayer, TextBox))?.0
                    let spec = LiveTextLayer.spec(box, bounds: CGRect(origin: .zero, size: size), inset: Insets(), align: align, color: color, scale: scale, space: space)
                    if !nativeInk, let first = box.pageInk, first !== old, first.superlayer != nil, first.key == spec.key {
                        if let hit = TextRasterizer.shared.hit(plan, box: box) { layer.contents = hit }
                        else { TextRasterizer.shared.draw(plan, box: box, async: false) { if case let .image(image) = $0 { layer.contents = image } } }
                        return box
                    }
                    let ink = old ?? LiveTextLayer()
                    if !nativeInk { box.pageInk = ink }
                    layer.contents = nil
                    if ink.superlayer !== layer { layer.insertSublayer(ink, at: 0) }
                    ink.contentsScale = scale; ink.align = align
                    _ = ink.install(box, spec)
                    return (ink, box)
                })
            }
            if keeps || grows {
                return attached(LoomMacPaintGrown(scale, gravity, false) { [palette = theme.identity] layer, kept in
                    let old = kept as? PaintedText
                    let grown = PaintedText(box, plan, palette: palette, after: keeps ? nil : old)
                    if keeps, old?.matches(grown) == true, layer.contents != nil { return grown }
                    if let cached { grown.bands = []; layer.contents = cached; return grown }
                    let origin = grown.streamed == nil ? nil : StreamedText.origin(box, plan, in: size)
                    TextRasterizer.shared.draw(plan, box: box, async: false, streamed: origin == nil ? nil : grown.streamed, banded: origin != nil, store: host && small || !TextLayer.storable(box), direct: keeps) { drawing in
                        if case let .bands(bands) = drawing, let origin { StreamedText.show(bands, on: layer, layers: &grown.bands, at: origin, scale: scale); return }
                        grown.bands = []
                        if case let .image(image) = drawing { layer.contents = image } else { layer.contents = nil }
                    }
                    return grown
                })
            }
            if let cached { return attached(paint(cached, gravity)) }
            let store = small || !TextLayer.storable(box)
            let image = TextRasterizer.raster(plan, box: box, direct: true)
            if store, let image { TextRasterizer.shared.store(plan, image, box: box) }
            return attached(paint(image, gravity))
        }
        guard kind == .picture, s.isPlainLeaf else { return nil }
        let img = s.leafImage
        if !img.checkmark.isEmpty { return ImageLayer.checkboxPaint(s, font, foreground, size, theme, scale) }
        if s.image.hasPrefix(LoomFlights.ghostPrefix) { return LoomMacPaintImage(LoomFlights.ghost(named: s.image), scale, .resize, false, ImageLayer.fullCenter, false) }
        let mode = img.mode, clips = ImageLayer.clips(mode) || s.clip
        if let source = text.images, source.handles(s.image) {
            guard size.width > 0, size.height > 0, !source.appliesTransforms(s.image) else { return nil }
            return picture(s.image, s, size, source, nil, textFlags)
        }
        let symbolFallback = LoomSymbolStyle.fallback(img.symbol, name: s.image), name = symbolFallback ?? s.image
        guard theme.symbolsOnly || LoomImageNames.watched.isEmpty || LoomImageNames.watched[name] == nil else { return nil }
        let r = name.isEmpty ? nil : ImageLayer.resolvePlain(s, font: font, foreground: foreground, name: name, symbolFallback: symbolFallback, size: size, scale: scale, theme: theme)
        return LoomMacPaintImage(r?.image, scale, ImageLayer.gravity(mode), clips, r?.center ?? ImageLayer.fullCenter, false)
    }

    func picture(_ name: String, _ style: borrowing Style, _ size: CGSize, _ source: LoomImageSource, _ instance: UInt32?, _ flags: UInt32) -> Any {
        let page = hostView as? LoomMacPageView
        let image = style.leafImage, tint = ImageLayer.ownTint(style, theme: theme), scale = scale
        let options = LoomImageOptions(contentMode: image.mode.isEmpty ? "fill" : image.mode)
        let gravity = source.appliesTransforms(name) ? CALayerContentsGravity.resize : ImageLayer.ordinaryGravity(image.mode)
        return LoomMacPaintGrown(scale, gravity, ImageLayer.clips(image.mode) || style.clip) { [weak page] layer, kept in
            let old = kept as? ArrivingPicture
            if flags & 4096 != 0, old?.source === source { return old }
            old?.request.cancel()
            let next = ArrivingPicture(name: name, options: options)
            next.source = source
            if flags & 2048 != 0, let old, old.source === source,
               old.key.name == name || source.contentIdentity(old.key.name) == source.contentIdentity(name) {
                next.shown = old.shown
            }
            if next.shown == nil { layer.removeAnimation(forKey: "contents") }
            layer.contents = next.shown
            let load = { [weak layer, weak next, weak page] in
                guard let next, let layer else { return }
                next.request.load({ update in
                    LoomImageLoad.withLoading(nil, showing: next.shown) {
                        source.loadImage(name, size: size, scale: scale, options: options, update: update)
                    }
                }) { [weak next, weak layer, weak page] original, animated in
                    guard let next, let layer, original !== next.shown else { return }
                    if original != nil { page?.renderer.noteShown(imageNamed: name) }
                    let shade = image.linearGray && tint == nil ? original.map(LoomLinearGray.image) : original
                    let result = tint.flatMap { tint in shade.flatMap { ImageLayer.tinted($0, tint, grey: image.greyTint) } } ?? shade
                    LoomLayerTransaction.still { layer.contents = result }
                    next.shown = result
                    if layer.superlayer != nil { LoomFrameCommit.shaderContentsChanged?() }
                    if animated, result != nil, page?.reducedMotion != true {
                        let fade = CABasicAnimation(keyPath: "contents")
                        fade.duration = LoomImageLoad.arrivalFade
                        layer.add(fade, forKey: "contents")
                    }
                }
            }
            if let page, let instance, !page.renderer.hasShown(imageNamed: name), page.fliesPast(instance),
               !source.hasReadyImage(name, size: size, scale: scale, options: options) {
                page.passedPictures.append(load)
            } else {
                load()
            }
            return next
        }
    }

    func pageSurface(_ layer: LoomLayer, _ reader: inout LoomRustReader, group: LoomHostedGlassGroupSlot?, flags: UInt32, radius: CGFloat, strength: CGFloat, tint: CGColor?, scale: CGFloat) -> Bool {
        guard let corner = reader.double(), let corners = reader.byte(), let smooth = reader.byte(),
              let clip = reader.byte(), let kind = reader.byte() else { return false }
        layer.cornerRadius = corner
        layer.maskedCorners = CACornerMask(rawValue: UInt(corners))
        layer.loomContinuousCorners = smooth != 0
        layer.contentsScale = scale
        layer.masksToBounds = clip != 0
        var interactive = false
        var image: String?
        var path = ""
        var clipRadius: CGFloat = 0
        var layout: (Bool, CGFloat, CGFloat, CGFloat, CGFloat)?
        if kind == 0 {
            guard let options = reader.byte(), let outline = reader.text() else { return false }
            interactive = options & 1 != 0
            path = outline
            if options & 2 != 0 {
                guard let name = reader.text() else { return false }
                image = name
            }
            if flags & (1 << 15) != 0 {
                guard let clip = reader.double() else { return false }
                clipRadius = clip
            } else if flags & 256 == 0 {
                guard let changed = reader.byte(), let radius = reader.double(), let bleed = reader.double(),
                      let amount = reader.double(), let height = reader.double() else { return false }
                layout = (changed != 0, CGFloat(radius), CGFloat(bleed), CGFloat(amount), CGFloat(height))
            }
        }
        applyGlass(layer, interactive: interactive, image: image, path: path, clipRadius: clipRadius,
                   layout: layout, group: group, flags: flags, radius: radius, strength: strength, tint: tint)
        if kind != 1, let material = layer.surface?.material {
            recycleMaterial(material)
            layer.surface?.material = nil
        }
        if kind != 2, let blur = layer.surface?.variableBlur {
            blur.layer.removeFromSuperlayer()
            layer.surface?.variableBlur = nil
        }
        if kind != 3 { removeDisplacement(layer) }
        switch kind {
        case 1:
            guard let active = reader.byte(), let inactive = reader.byte(), let name = reader.text(),
                  let radius = reader.double(), let mask = reader.byte(), let image = reader.text() else { return false }
            applyMaterial(layer, name, variants: (active, inactive), flags: flags, tint: tint, radius: radius, corners: CACornerMask(rawValue: UInt(mask)), image: image)
        case 2:
            guard applyVariableBlur(layer, &reader) else { return false }
        case 3:
            guard let amount = reader.double(), let blur = reader.double(), let changes = reader.byte() else { return false }
            applyDisplacement(layer, amount: amount, blur: blur, changes: changes)
        default: break
        }
        return true
    }
}
