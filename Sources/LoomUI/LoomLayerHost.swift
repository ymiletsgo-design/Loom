import CLoomMacDisplay
import Foundation
import LoomCore
import LoomCoreAnimation
import LoomCoreAnimationCA

extension LoomLayerHost: LoomHitWalkHost {
    static func localPose(_ e: Element) -> LoomTransform3D? { LoomPluginLayerPose.local(e, e.style, pose: true).map(LoomTransform3D.init) }
    func hit(_ e: Element, _ p: CGPoint, _ match: (Element) -> Bool) -> (Element, CGPoint)? { runtime.pageHit(p, match).map { ($0.element, $0.local) } }
}

public final class LoomLayerHost: LoomRuntimeDelegate {
    public let layer: LoomLayerHostRootLayer
    public let runtime: LoomRustSession
    public let textSystem: TextSystem
    public let layoutEngine: LoomHostLayout
    public var onEmit: ((String, [Value]) -> Void)?
    public var onUpdate: (() -> Void)?
    public var intrinsicSize: CGSize { cycle.intrinsicSize }
    public private(set) var renderPasses = 0

    let renderer: LoomPageLayers
    private static var preparesText = true
    let content = LoomPlaneLayer.make()
    private lazy var page = LoomRustLayerPage(self)
    weak var foregroundSlot: LoomLayerHostSlot?, contentSlot: LoomLayerHostSlot?
    private var appliedTheme: LoomTheme
    public var theme: LoomTheme { didSet { applyTheme() } }
    private var tokens: LoomDocumentTokenState
    private var cycle = LoomHostedDocumentCycle()
    private var committed: Bool { cycle.isCommitted }

    public init(document: Document, theme: LoomTheme = .light, environment: LoomEnvironment? = nil, initialState: [String: Value] = [:],
                size: CGSize = .zero, libraries: LoomLibraries = .standard, images: LoomImageSource? = nil,
                trust: LoomTrust = .untrusted, scale: CGFloat? = nil, startsSources: Bool = true, rendersInitially: Bool = true,
                hostTextRegistry: LoomHostText? = nil) {
        layer = LoomLayerHostRootLayer()
        self.theme = theme
        tokens = LoomDocumentTokenState(document: document, initialState: initialState)
        let theme = theme.applyingDocumentTokens(document.meta, state: tokens.value)
        appliedTheme = theme
        if Self.preparesText, document.has(.text) {
            Self.preparesText = false
            let emphasized = document.hasStyledText
            DispatchQueue.global(qos: .userInitiated).async { TextSystem.prepareGlyphDrawing(emphasized: emphasized) }
        }
        let renderer = LoomPageLayers(theme: theme, root: content), textSystem = TextSystem(theme: theme, hostTextRegistry: hostTextRegistry)
        self.renderer = renderer
        self.textSystem = textSystem
        layoutEngine = LoomHostLayout(measurer: textSystem)
        (textSystem.hostTextTrust, textSystem.images) = (trust, images)
        (renderer.trust, renderer.images) = (trust, images)
        layoutEngine.fractionalFrames = document.usesFractionalFrames
        runtime = LoomRustSession(document: document, environment: environment, initialState: LoomAccessibilityDisplay.seeded(initialState, for: document), lazy: false, libraries: libraries, trust: trust,
                              imageSizes: { [weak textSystem] name in textSystem?.naturalImageSize(name) },
                              text: textSystem)
        LoomAccessibilityDisplay.adopt(runtime)
        if let environment = environment as? ContextEnvironment { (environment.theme, environment.textSystem) = (theme, textSystem) }
        layer.host = self
        layer.anchorPoint = .zero
        layer.bounds = CGRect(origin: .zero, size: size)
        content.prepareLoomContent()
        setScale(scale ?? LoomMainScreen.scale ?? 2)
        layer.addSublayer(content)
        renderer.onInlineMedia = { [weak self] in self?.syncPlayback() }
        runtime.delegate = self
        renderer.loadShaders(of: document) { [weak self] in self?.rebuild() }
        if startsSources { runtime.activateSources() }
        if rendersInitially { update(force: true) }
    }

    public convenience init(document: Document, context: LoomUIContext, initialState: [String: Value] = [:], size: CGSize = .zero,
                            images: LoomImageSource? = nil, trust: LoomTrust = .untrusted, scale: CGFloat? = nil,
                            startsSources: Bool = true, rendersInitially: Bool = true, hostTextRegistry: LoomHostText? = nil) {
        self.init(document: document, theme: context.theme, environment: ContextEnvironment(context), initialState: initialState, size: size,
                  libraries: context.libraries, images: images, trust: trust, scale: scale, startsSources: startsSources,
                  rendersInitially: rendersInitially, hostTextRegistry: hostTextRegistry)
    }

    deinit {
        let teardown = { [runtime, content] in
            runtime.delegate = nil
            runtime.stopSources()
            runtime.cancelScheduledActions()
            content.removeFromSuperlayer()
        }
        if Thread.isMainThread { teardown() } else { DispatchQueue.main.async(execute: teardown) }
    }

    public var size: CGSize {
        get { layer.bounds.size }
        set { if layer.bounds.size != newValue { setBounds(newValue); refresh() } }
    }

    private func setBounds(_ size: CGSize) { LoomLayerTransaction.still { layer.bounds = CGRect(origin: .zero, size: size) } }
    public var sizesToFit = false { didSet { if sizesToFit != oldValue { refresh() } } }
    private func setScale(_ scale: CGFloat) {
        (renderer.scale, layoutEngine.scale, textSystem.scale) = (scale, scale, scale)
        (layer.contentsScale, content.contentsScale) = (scale, scale)
    }
    public var scale: CGFloat {
        get { renderer.scale }
        set {
            guard newValue > 0, newValue != scale else { return }
            setScale(newValue)
            refreshImageSizes()
            if committed { update(force: true) }
        }
    }

    public var backgroundToken: String? { didSet { applyBackground() } }
    private func applyBackground() { content.backgroundColor = backgroundToken.flatMap { appliedTheme.colorOrNil(.token($0)) } }
    public var images: LoomImageSource? {
        get { textSystem.images }
        set {
            guard newValue !== images else { return }
            renderer.images = newValue
            textSystem.images = newValue
            refreshImageSizes()
            rebuild()
        }
    }

    public var playsMedia = false { didSet { if playsMedia != oldValue { syncPlayback() } } }
    public var hasPendingUpdate: Bool { cycle.isScheduled || runtime.hasPendingChanges }
    public func updateNow() { update(force: !committed) }
    public func fittingSize(for proposal: CGSize = CGSize(width: CGFloat.infinity, height: .infinity)) -> CGSize {
        if !Thread.isMainThread { return LoomHostedDocumentCycle.fitted(layoutEngine.proposedSize(runtime, proposal)) }
        if runtime.hasPendingChanges { updateNow() }
        return measure(proposal)
    }

    private var hosted: LoomHostedDocument<LoomLayerHost> { LoomHostedDocument(runtime: runtime, host: self) }
    public func element(id: String) -> Element? { hosted.element(id: id) }
    public func frame(of element: Element) -> CGRect { element.layoutFrameInRoot }
    public func element(at point: CGPoint, where match: (Element) -> Bool = { _ in true }) -> Element? { hosted.hit(point, where: match)?.element }
    public func takesClick(at point: CGPoint) -> Bool { hosted.takesClick(at: point) }

    @discardableResult
    public func click(at point: CGPoint) -> Bool { hosted.click(at: point) }
    public func loomRuntime(_ runtime: LoomRustSession, emitted name: String, args: [Value]) { onEmit?(name, args) }
    public func loomRuntimeWillScheduleActions(_ runtime: LoomRustSession) {}

    public func loomRuntimeNeedsFlush(_ runtime: LoomRustSession) { if cycle.schedule() { updateLater() } }
    private func updateLater(force: Bool = false) {
        DispatchQueue.main.async { [weak self] in
            guard let self, self.cycle.isScheduled else { return }
            self.update(force: force)
        }
    }

    func rootLayerDidLayout() { if cycle.needsUpdate(for: layer.bounds.size, sizesToFit: sizesToFit) { update(force: false) } }
    private func refresh() { if committed { update(force: false) } }
    private func refreshImageSizes() { if runtime.readsImageSizes { runtime.refreshEnvironment() } }
    func rebuild() {
        guard committed else { return }
        page.reset()
        runtime.invalidateAllLayout()
        update(force: true)
    }

    private func applyTheme() {
        tokens.read(from: runtime)
        let next = theme.applyingDocumentTokens(runtime.document.meta, state: tokens.value)
        let old = appliedTheme
        if let environment = runtime.environment as? ContextEnvironment {
            environment.theme = next
            if !next.sameFonts(old) { runtime.refreshEnvironment() }
        }
        appliedTheme = next
        defer { refreshImageSizes() }
        applyBackground()
        textSystem.theme = next; textSystem.reset(); renderer.theme = next
        if committed { page.reset(); update(force: true) }
    }

    private func syncPlayback() {
        if committed { page.films.values.forEach { $0.setPlayable(playsMedia) } }
        guard renderer.hasPlayableMedia else { return }
        renderer.updateInlinePlayback(visible: playsMedia ? content.bounds : nil)
    }

    func update(force requestedForce: Bool) {
        guard Thread.isMainThread else { _ = cycle.schedule(); return updateLater(force: requestedForce) }
        guard !cycle.isUpdating else { return }
        if tokens.isStale(in: runtime) { applyTheme() }
        let force = cycle.begin(force: requestedForce)
        defer { cycle.end() }
        let result = runtime.flush()
        let measured = force || result.needsLayout ? measure() : intrinsicSize
        let size = sizesToFit ? measured : layer.bounds.size
        if size != layer.bounds.size { setBounds(size) }
        let pass = cycle.pass(force: force, needsLayout: result.needsLayout, removes: !result.removed.isEmpty, size: size, contentFrame: content.frame,
                              animation: result.animation)
        guard page.present(size, layout: pass.laysOut) else { return }
        if pass.renders || !result.changed.isEmpty { renderPasses += 1 }
        foregroundSlot?.align()
        if renderer.hasPlayableMedia { syncPlayback() }
        cycle.commit(measured: measured)
        if cycle.isScheduled { updateLater() }
        contentSlot?.onScrollPathsChange?()
        onUpdate?()
    }
}

extension LoomMacDisplay {
    func bindPageLayers(passthrough: Bool = false) -> () -> Void {
        bindCaptureMasks()
        detachInline = { ($0 as? LoomInlineEmoji)?.removeAll() }
        return bindShaders(passthrough: passthrough)
    }
}

private func cleanupTimer(_ deadline: Double, _ fire: @escaping () -> Void) -> Timer {
    let timer = Timer(fire: Date(timeIntervalSince1970: deadline), interval: 0, repeats: false) { _ in fire() }
    RunLoop.main.add(timer, forMode: .common); return timer
}

final class LoomRustLayerPage {
    private unowned let host: LoomLayerHost
    private var cleanup: Timer? { didSet { oldValue?.invalidate() } }
    private var frames: LoomFrameLink?, deadline = Double.infinity
    private let root = LoomPlaneLayer.make(), display: LoomMacDisplay, finishShaders: () -> Void
    private var resources = 0, session: LoomRustSession?, parts: [UInt64: LoomLayer] = [:]
    fileprivate private(set) var films: [UInt64: LoomFramesLayer] = [:]
    private var bytes = [UInt8](repeating: 0, count: 4096)

    init(_ host: LoomLayerHost) {
        self.host = host
        display = LoomMacDisplay(root: root, enabled: true)
        finishShaders = display.bindPageLayers()
        display.resourceContent = { [weak self] in self?.resource($0, $1, $2, $3, $4, $5) }
        host.content.addSublayer(display.lowerRoot); host.content.addSublayer(root)
    }

    func reset() { session = nil; frames = nil; cleanup = nil; resources += 1 }

    func present(_ size: CGSize, layout: Bool) -> Bool {
        let runtime = host.runtime, text = host.textSystem, scale = text.scale
        func fail(_ detail: String) -> Bool { runtime.document.refused("draw.layer", "present", detail); reset(); return false }
        let flags = 16 | 1024 | (text.theme.isDark ? 1 : 0) | (host.layoutEngine.rightToLeft ? 2 : 0)
        let values: [Value] = [.double(size.width), .double(size.height), .double(Date().timeIntervalSince1970), .int(1), .double(scale), .int(flags), .null, .int(resources)]
        guard let current = runtime.pageSession, let page = current.handle else { return fail("open") }
        guard current.render(values, [], theme: session === current ? nil : (LoomRustSession.colors(text.theme, layer: true), .null)) else { return fail("advance") }
        session = current
        var targets: LoomRustReader?
        if layout {
            guard var frames = page.observe([.string("openingFrames"), .string("layers")]),
                  runtime.root.adoptPageFrames(&frames) else { return fail("openingFrames") }
            targets = frames
        }
        LoomLayerTransaction.begin(animated: false); defer { LoomLayerTransaction.commit() }
        let upper = host.renderer.raisedHost?() ?? host.content
        if display.upperRoot.superlayer !== upper { upper.addSublayer(display.upperRoot) }
        for plane in [host.content, display.lowerRoot, root, display.upperRoot] { plane.frame = CGRect(origin: .zero, size: size); plane.contentsScale = scale }
        if display.present(page: page.id, scale: scale, routes: nil, count: 0) == .fallback { return fail(display.fallbackReason ?? "display") }
        finishShaders()
        let motion = page.motion
        deadline = motion.map { $0.flags & 1 == 0 ? $0.deadline : 0 } ?? .infinity
        let draw = { [weak self] in
            guard let self, self.deadline <= Date().timeIntervalSince1970, !self.host.hasPendingUpdate else { return }
            _ = self.present(self.host.size, layout: false)
        }
        cleanup = (motion?.flags ?? 0) & 128 != 0 ? cleanupTimer(deadline, draw) : nil
        if !deadline.isFinite || cleanup != nil { frames = nil }
        else if frames == nil { frames = LoomScreenFrames.shared.link { _ in draw() } }
        for (id, part) in parts where part.superlayer == nil {
            part.endShading()
            parts[id] = nil
        }
        films = films.filter { $0.value.layer.superlayer != nil }
        while targets?.isAtEnd == false {
            guard let key = targets?.integer(8), let instance = targets?.integer(4) else { return fail("openingFrames") }
            guard let element = runtime.projectedElement(instance: key) else { continue }
            let layers = display.layers(page: page.id, node: .max - 2, ordinal: UInt32(instance))
            guard let plane = layers.first else { element.renderObject = nil; continue }
            element.renderObject = element.kind == .particles ? sequence(first: plane, next: { $0.sublayers?.first }).first { $0 is LoomLayer } ?? plane : plane
            guard element.style.animation > 0, layers.count == 1, let parent = plane.superlayer, CATransform3DIsIdentity(plane.transform) else { continue }
            let target = parent.convert(element.layoutFrameInRoot, from: root)
            guard target != plane.frame else { continue }
            let curve = element.style.animationCurve ?? LoomCurve(kind: .timing("default"), duration: min(element.style.animation, LoomLimits.of(runtime.trust).duration), delay: 0)
            LoomCurve.place(plane, in: target, curve: curve)
        }
        return true
    }

    private func resource(_ kind: LoomMacResource, _ id: UInt64, _ instance: UInt32, _ frame: CGRect, _ textFlags: UInt32, _ shader: LoomShaderList?) -> Any? {
        guard var reader = session?.handle?.elementReader(instance, into: &bytes) else { return nil }
        var style = Style()
        let renderer = host.renderer, key = id << 8 | UInt64(kind.rawValue), old = parts[key]
        if kind == .shader, let layer = renderer.pageShader(&reader, shader, size: frame.size, reusing: old) {
            parts[key] = layer; return layer
        }
        if kind == .control {
            let layer = old ?? LoomLayer()
            layer.bounds.size = frame.size
            guard renderer.applyEmitter(layer, &reader) else { return nil }
            parts[key] = layer
            return layer
        }
        if kind == .media, let slot = reader.mediaSlot(frame.size) {
            guard slot.image.hasPrefix("frames:") else { return CALayer() }
            let film = films[id] ?? LoomFramesLayer()
            film.update(slot, size: frame.size, scale: renderer.scale, space: renderer.space, theme: renderer.theme)
            film.setPlayable(host.playsMedia)
            film.tell({ [weak host] in host?.runtime }, as: id)
            films[id] = film
            return film.layer
        }
        if kind == .text || kind == .picture, let leaf = reader.readLeaf(into: &style),
           let paint = renderer.leaf(host.textSystem, kind, style, leaf.font, leaf.foreground, frame.size, textFlags) { return paint }
        host.runtime.document.refused("draw.layer.\(kind)", "resource", String(instance))
        return nil
    }
}
