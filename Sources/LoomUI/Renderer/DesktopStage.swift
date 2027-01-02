import CLoomHost
import Foundation
import LoomApp; import LoomCompiler
import LoomCore
import LoomGeometry
import LoomNavigation
@_spi(LoomDesktop) import LoomUI

extension Palette {
    public init(_ theme: LoomTheme) {
        self.init(isDark: theme.isDark)
        adopt(theme.colors.compactMapValues(Ink.init), fonts: theme.fontSizes)
        write(in: theme.fontFamily?.id ?? "", nativeFonts: theme.nativeFonts.mapValues(FontSpec.init)) { source, size, weight in
            guard let family = source == .host ? .current : theme.fontFamily, family != .system else { return nil }
            return FontSpec(family.font(size, weight: weight))
        }
        if let tint = LoomGlassSetup.baseTint { baseGlassTint = { tint(theme, $0).flatMap(Ink.init) } }
        lazy var current = theme.currentWallpaper
        wallpaper = { current }
    }
}

extension Ink {
    var text: String { "#" + String(UInt64(packed) + 0x1_0000_0000, radix: 16).dropFirst() }
}

extension LoomPixelImage {
    var packedPixels: [UInt8] { LoomBitmap.packedRows(self) ?? [] }
}

extension Images {
    func wear(_ theme: LoomTheme) {
        isWatched = LoomImageNames.isWatched
        func scale() -> CGFloat { theme.resolvedImageScale(fallback: System.backingScale) }
        wear(icons: theme.icons, pictures: theme.images.map { images in
            { name in images(name).flatMap { Self.picture($0, scale()) } }
        }, named: { name in
            guard let image = LoomImageNames.named(name) else { return nil }
            return image.vector.map(NamedPicture.vector) ?? image.cgImage(scale: scale()).flatMap { bitmap in
                Self.picture(bitmap, CGFloat(bitmap.width) / max(1, image.size.width)).map { .bitmap($0) }
            }
        })
    }

    private static func picture(_ image: LoomPixelImage, _ scale: CGFloat) -> ThemePicture? {
        LoomBitmap.packedRows(image).map { ($0, image.width, Double(scale)) }
    }
}

private extension Face {
    func font(italic: Bool) -> LoomFont {
        let isMonospaced = family == Palette.monospaced, weight = LoomFontWeight(number: self.weight)
        #if canImport(CoreText)
        let font = (isMonospaced || family == Palette.system ? nil : LoomFont.named(family, size: CGFloat(size)))
            ?? LoomTheme.light.font(FontSpec(size: CGFloat(size), weight: weight.name, monospaced: isMonospaced ? true : nil, digits: tabular ? true : nil))
        return italic ? font.italicized() : font
        #else
        var face = LoomFontFace(name: isMonospaced || family == Palette.system ? LoomFontFace.systemName : family, weight: weight)
        (face.isItalic, face.isMonospaced, face.hasFixedDigits, face.design) = (italic, isMonospaced, tabular, isMonospaced ? "monospaced" : "")
        return LoomFont(face: face, size: CGFloat(size))
        #endif
    }
}

extension LoomView: ScreenTextHost {
    func opensTextMenu(_ element: Element, at local: CGPoint, _ pointed: PointedText, anywhere: Bool) -> Bool? { (surface as? Screen).flatMap { openTextMenu($0.text(element, pointed, word: $0.word(in: element, at: local)), anywhere: anywhere) } }
}

extension Screen {
    public func snapshot(scale: CGFloat, pixels: CGRect) -> LoomPixelImage? {
        guard Int32(exactly: pixels.minX) != nil, Int32(exactly: pixels.minY) != nil,
              UInt32(exactly: pixels.width) != nil, UInt32(exactly: pixels.height) != nil, !pixels.isEmpty else { return nil }
        return snapshot(scale: scale, cut: pixels)
    }
}

extension Screen: LoomViewSurface {
    convenience init(_ request: LoomViewSurfaceRequest) throws {
        try self.init(document: request.document, title: request.document.title, size: .zero, state: request.state, rightToLeft: LoomNavigationStage.rightToLeft,
                      palette: Palette(request.context.theme), libraries: request.context.libraries, trust: request.trust, fallback: request.environment)
        maximumElements = request.context.maximumElements
        pageRules = request.context.pageRules
        painter.nativeControls = request.context.nativeControls
        (startsSourcesOnOpen, paintsBackground, keepsTheme) = (false, false, true)
        images.wear(request.context.theme)
        images.asksHost = { [weak self] name in self?.hostingView?.images?.handles(name) == true }
        images.sameContent = { [weak self] one, other in self?.hostingView?.images.flatMap { $0.handles(one) && $0.handles(other) ? $0.contentIdentity(one) == $0.contentIdentity(other) : nil } }
        painter.presentedElements = { [weak self] in self?.hostingView?.presentedElements ?? [] }
        painter.hostsContent = { [weak self] element in self?.hostingView?.hostsContent(of: element) == true }
        hostTooltip = { [weak self] point in self?.hostingView?.hostTooltips(at: point) }
        images.hostSize = { [weak self] name in
            guard let view = self?.hostingView else { return nil }
            let scale = max(1, view.theme.imageScale ?? view.window?.backingScaleFactor ?? System.backingScale)
            return view.images?.imageSize(name, scale: scale)
        }
        images.isDrawn = { [weak self] in self?.drawingWindows.isEmpty == false }
        images.asking = { [weak self, id = ObjectIdentifier(images)] name, isAsking in
            Self.askers[name, default: [:]][id] = isAsking ? { self } : nil
            if Self.askers[name]?.isEmpty == true { Self.askers[name] = nil }
        }
    }

    public var measuresText: Bool { RenderWindows.drawsFrames }
    public var secretTexts: [String: String] { type.secrets }

    public func focusInput(_ element: Element, selectAll: Bool) -> Bool {
        guard !element.style.disabled else { return false }
        if isLed { return openInput(element, selectAll: selectAll) }
        if drawsRustPage { return hostedPage?.handles([element]).first.map { findRustField(.int($0.id), selectAll ? 1 : 0) } == true }
        return focus(element, selectAll: selectAll)
    }
    public func leaveInput(_ element: Element) {
        if !isLed {
            if rustFieldElement === element { unfocus() }
        } else if !pageLeftInput, hostedPage?.target([.string("keyboardFocus")]).map({ $0 === element }) != false {
            hostedPage?.focus(nil)
            askAgain()
        }
    }

    public var showsInputCaptureHint: Bool { LoomPointerLockBridge.shownHint(id: 0, screenHint: inputCaptureHint, fallback: nil, start: captureHintStart, time: clock.now) != nil }

    public func hideInputCaptureHint() {
        guard captureHintStart != nil else { return }
        captureHintStart = nil
        requestHostFrame(151)
    }

    public func takesGameKey(_ name: String, down: Bool, isRepeat: Bool) -> Bool {
        requestHostFrame(152)
        return down ? operate(name) || playKey(name, modifiers: isRepeat ? 32 : 0) != nil : releaseKey(name)
    }

    public func showInputCaptureHint() {
        captureHintStart = clock.now
        requestHostFrame(153)
    }

    public func wear(_ theme: LoomTheme) {
        images.wear(theme)
        wear(Palette(theme))
        hostingView.flatMap(DesktopStage.holding)?.stirs?()
        RenderWindows.current.redraw(57)
    }

    var hostingView: LoomView? { host as? LoomView }

    var shownSize: CGSize { hostingView?.bounds.size ?? size }

    private(set) static var askers: [String: [ObjectIdentifier: () -> Screen?]] = [:]

    private static func screens(asking names: Set<String>) -> [Screen] {
        names.reduce(into: [:]) { $0.merge(askers[$1] ?? [:]) { screen, _ in screen } }.values.compactMap { $0() }
    }

    fileprivate static func refresh(_ names: Set<String>) {
        for screen in screens(asking: names) where screen.images.invalidate(names) {
            screen.drawingWindows.forEach { host in host.perform { LoomHostMotion.requestFrame(in: host.stage?.window, reason: 58) } }
        }
    }

    fileprivate static func letGo(_ names: Set<String>) { screens(asking: names).forEach { $0.images.forget(names) } }

    private var paintingWindow: LoomRenderWindow? { RenderWindows.all.first { isIn($0) } }

    private var drawingWindows: [LoomRenderWindow] {
        guard let view = hostingView, view.isShown, !view.isHiddenOrHasHiddenAncestor else { return [] }
        return paintingWindow.map { [$0] } ?? (view.window == nil ? RenderWindows.all : [])
    }

    public var measuresMedia: ((Element, CGFloat) -> CGSize?)? {
        get { hostMeasure }
        set { (hostMeasure, type.measureChild) = (newValue, newValue.map { measure in { measure($0, $1.width) } }) }
    }

    public var measuresControls: LoomNativeControlMeasure? { get { type.measureNative } set { type.measureNative = newValue } }

    public var nativeControls: Set<NodeKind> { get { painter.nativeControls } set { painter.nativeControls = newValue } }

    public func conceal(_ element: Element, _ hidden: Bool) { painter.conceal(element, hidden) }
    public func dragFiles(_ paths: [String], picture: (image: LoomPixelImage, frame: CGRect)?) -> Bool {
        let window = paintingWindow ?? RenderWindows.current
        return window.perform { window.dragFiles(paths, from: self) { picture.flatMap { shown in FlightPicture(shown.image).map { ($0, shown.frame) } } } }
    }

    public func press(_ element: Element, _ pressed: Bool) {
        if hostedPage?.hold(element, pressed: pressed) == true { requestHostFrame(154) }
    }

    public func snapshot(scale: CGFloat) -> LoomPixelImage? { snapshot(scale: scale, cut: nil) }

    private func snapshot(scale: CGFloat, cut: CGRect?) -> LoomPixelImage? {
        guard measuresText, let root = runtime.root else { return nil }
        if paintingWindow == nil { images.beginFrame() }
        defer { images.endFrame() }
        return picture(of: root, in: CGRect(origin: .zero, size: hostingView?.frame.size ?? size), over: nil, scale: scale, cut: cut).image
    }

    public func nextPicture(scale: CGFloat) -> LoomPixelImage? {
        wakeForPicture()
        guard measuresText, runtime.root.map(canCapture) == true, let window = RenderWindows.current.screen, window !== self else { return snapshot(scale: scale) }
        parent = window
        let size = hostingView?.frame.size ?? size
        return PictureSheet.image(size, scale: scale, with: painter) {
            frame(size, scale: Double(scale), time: window.clock.advanced, on: $0, visible: .everywhere, rootScreen: window, number: window.frameNumber)
        }
    }

    public func picture(of element: Element, scale: CGFloat) -> LoomPixelImage? { picture(of: element, in: element.frame, over: nil, scale: scale).image }

    public func tokenRect(_ element: Element, token id: Int64) -> CGRect? {
        element.kind == .tokenField ? hostedPage?.tokenRect(element, token: id) : nil
    }

    public func picture(of element: Element, in frame: CGRect, scale: CGFloat) -> LoomPixelImage? { leavingOutProtected { picture(of: element, in: frame, over: nil, scale: scale).image } }

    private func picture(of element: Element, in frame: CGRect, over background: Ink?, scale: CGFloat, cut: CGRect? = nil) -> PictureSheet.Result {
        let viewport = hostingView?.frame.size ?? size
        let previous = Screen.placingRustPage
        Screen.placingRustPage = self
        defer { Screen.placingRustPage = previous }
        let redacted = painter.leavesOutProtected && element === runtime.root
        guard redacted ? cut == nil && hosting.map({ $0.parent.protects(around: $0.element) }) != true
            && documents.allSatisfy({ $0.captureAllowed($0.runtime.root, subtree: true) != nil }) : canCapture(element),
              !runtime.hasPendingChanges, let handle = hostedPage?.handle ?? runtime.handle?.id else { return .failed }
        let bounds = CGRect(origin: .zero, size: frame.size)
        var shown = true
        let image = PictureSheet().draw(frame.size, scale: scale) { canvas in
            if let cut { loom_panel_crop(Int32(cut.minX), Int32(cut.minY), UInt32(cut.width), UInt32(cut.height)) }
            background.map { canvas.fill(bounds, $0) }
            guard !element.style.hidden else { return }
            var id: UInt64 = 0
            if element !== runtime.root {
                guard let page = runtime.handle, let row = runtime.handles([element], observe: page.observe).first, row.id != 0 else { shown = false; return }
                id = UInt64(truncatingIfNeeded: row.id)
            }
            shown = loom_host_page_element_picture(handle, id, Float(viewport.width), Float(viewport.height), Float(scale), -Float(frame.minX), -Float(frame.minY), false)
        }
        return shown ? image : .failed
    }

    public func completed(_ libraries: LoomLibraries) -> LoomLibraries { installed(in: clock.install(in: libraries, for: document)) }

    public static var passedToPage = false

    public func magnify(_ event: LoomInputEvent, at point: CGPoint) -> Bool { pinches(event) { gestureMagnify(at: point, phase: event.eventPhase, magnification: event.magnification) } }

    public func rotate(_ event: LoomInputEvent, at point: CGPoint) -> Bool { pinches(event) { gestureRotate(at: point, phase: event.eventPhase, degrees: CGFloat(event.rotation)) } }

    private func pinches(_ event: LoomInputEvent, _ body: () -> Bool) -> Bool {
        if let hostingView { (event as? LoomTrackedEvent)?.reached(hostingView) }
        wakeHostedPage()
        return body()
    }

    public func deliver(_ event: LoomInputEvent, at point: CGPoint) -> Bool {
        if event.eventKind == .primaryDown, LoomPlatformView.input.currentEvent !== event, let host = hostingView, let hit = host.window?.root.hitTest(event.locationInWindow) {
            let chain = sequence(first: hit, next: \.superview)
            if chain.contains(where: { $0 === host }), let page = chain.prefix(while: { $0 !== host }).lazy.compactMap({ ($0 as? LoomView)?.runtime.handle?.id }).first {
                LoomPointerLockBridge.passPress(page)
            }
        }
        switch event.eventKind {
        case .moved, .entered, .exited, .primaryDown, .primaryDragged, .primaryUp: Screen.passedToPage = true
        case .scroll:
            Screen.passedToPage = true
            return scrollsContent(at: point, wheel: true)
        default: return false
        }
        return true
    }

    public var holdsSwipedRow: Bool { painter.swipes.open != nil }
    public var isReordering: Bool { rustHoldsRow }
    public var holdsPointer: Bool { pointerLock(release: false) }
    public func releasePointerLock() { if pointerLock(release: true) { redraw(61) } }

    private func pointerLock(release: Bool) -> Bool {
        guard let page = runtime.handle?.id else { return false }
        var answer = LoomPointerLockBridge.call([.string("holds"), .int(Int(truncatingIfNeeded: page)), .bool(release)])
        return answer?.byte() == 1
    }
    public var allowsSwipe: ((CGFloat) -> Bool)? {
        get { painter.swipes.allows }
        set { painter.swipes.allows = newValue }
    }

    public func closeSwipedRow() {
        guard painter.swipes.tracks || !painter.swipes.isEmpty else { return }
        closeSwipe()
        requestHostFrame(155)
    }

    public var swipedRow: LoomSurfaceSwipe? { painter.swipes.open.map { LoomSurfaceSwipe($0.id, element: runtime.projectedElement(instance: UInt64(truncatingIfNeeded: $0.instance)), isOpen: $0.isOpen, isTracked: painter.swipes.tracksRow) } }
    public var onSwipedRowChange: ((String?) -> Void)? {
        get { painter.swipes.onChange }
        set { painter.swipes.onChange = newValue }
    }

    public var makeSwipeIcon: LoomRevealIconFactory? {
        get { painter.swipes.makeIcon }
        set { painter.swipes.makeIcon = newValue }
    }

    public func scrollOffsets(of element: Element) -> (shown: CGPoint, goal: CGFloat?)? {
        guard drawsRustPage, let hostedPage, let offsets = hostedPage.scrollOffsets(of: element) else { return nil }
        // After waking the host may have already placed a jump for the next frame.
        return hostedPage.holdsLists || offsets.shown == element.scrollOffset ? offsets : nil
    }

    public func skipNextAppearances() {
        hostedPage?.skipNextEntrances()
    }
    public func shownOpacity(of element: Element) -> Double {
        hostedPage?.shownOpacity(of: element) ?? Look.opacity(element)
    }
    public func textLink(at point: CGPoint) -> (element: Element, target: String)? { link(at: point).map { ($0.0, $0.1) } }

    public func shownShaderFrames(of element: Element) -> Int {
        drawsRustPage ? hostedPage?.shownShaderFrames(of: element) ?? 0 : 0
    }
    public func elementInspector(in bounds: CGRect, isInteractive: @escaping (Element) -> Bool) -> LoomElementInspector? { elementInspector(bounds: bounds, isInteractive: isInteractive) }

    public func pinRows(of source: LoomViewSurface?) { pinRows(to: source as? Screen) }

    public var textRules: LoomSurfaceTextRules {
        get { selectionRules }
        set {
            selectionRules = newValue
            (maySelect, offersSelected) = (newValue.permits, newValue.copies == nil)
            painter.selectionInk = newValue.color.map { color in { color($0).flatMap(Ink.init) } }
        }
    }

    public var fieldSelection: Range<Int>? {
        get { activeEditor.map { Int(min($0.anchor, $0.caret))..<Int(max($0.anchor, $0.caret)) } }
        set {
            guard let newValue, let field = activeEditor, newValue.lowerBound >= 0, newValue.upperBound <= field.text.utf16.count else { return }
            edit(3, session: field.session, range: newValue, text: "", selected: nil)
        }
    }

    public var textSelection: LoomSurfaceSelection? {
        get {
            guard let selection = painter.selection, let element = selection.element else { return nil }
            return LoomSurfaceSelection(element, selection.text.units(selection.range))
        }
        set {
            painter.selection = newValue.flatMap { wanted in
                text(of: wanted.element)?.bytes(wanted.range).flatMap { hostedPage?.select(wanted.element, at: .zero, TextSelection.set, $0)?.text }
            }
            if newValue == nil { _ = hostedPage?.observe([.string("markText")]) }
            requestHostFrame(158)
        }
    }

    public func text(of element: Element) -> String? { element.kind == .text ? hostedPage?.text(element)?.text : nil }
    public func text(at point: CGPoint) -> LoomSurfaceText? {
        hit(point) { $0.kind == .text }.map { text($0.element, hostedPage?.text($0.element, at: $0.local)) }
    }

    func word(in element: Element, at local: CGPoint) -> NSRange? {
        hostedPage?.select(element, at: local, TextSelection.look).map { $0.text.text.units($0.text.range) }
    }

    func text(_ element: Element, _ pointed: PointedText?, word: NSRange? = nil) -> LoomSurfaceText {
        let link = pointed?.link
        return LoomSurfaceText(element, word: word ?? NSRange(location: 0, length: 0), link: link.map { ($0.target, view($0.frame, of: element)) },
                               linkRange: link?.range.flatMap { pointed?.text.units($0) }, linkHeader: link?.header, isConcealed: pointed?.touchesSpoiler == true)
    }

    public func textStyles(of element: Element) -> [LoomSurfaceTextStyle] {
        guard element.kind == .text else { return [] }
        if let hosted = hostingView?.hostText(element.style.spans) { return hosted.layout.textStyles }
        guard let (text, faces, links) = hostedPage?.textStyles(element) else { return [] }
        return faces.map { LoomSurfaceTextStyle(text.units($0.range), font: $0.face.font(italic: $0.flags & 1 != 0), underline: $0.flags & 2 != 0, strikethrough: $0.flags & 4 != 0) }
            + links.map { LoomSurfaceTextStyle(text.units($0.range), link: $0.target) }
    }

    public func textAction(at point: CGPoint) -> (id: String, payload: Value, frame: CGRect, cursor: String)? {
        textActionHit(at: point).flatMap { hit in hit.element.map { (hit.id, hit.payload, view(hit.frame, of: $0), LoomCursorName(named: hit.cursor) == nil ? "pointingHand" : hit.cursor) } }
    }

    public func picture(in area: CGRect, scale: CGFloat) -> LoomPixelImage? {
        guard measuresText, let root = runtime.root else { return nil }
        return leavingOutProtected { picture(of: root, in: area, over: hostingView.flatMap { Ink($0.shownColor) }, scale: scale).image }
    }

    public func resetPointerTransforms() {
        guard let session = runtime.pageSession, var reply = session.handle?.observe([.string("pointerTransform"), .string("reset")]), let flags = reply.byte() else { return }
        session.dirty = true
        if flags & 2 != 0 { awaitsFrame = true; requestHostFrame(159) }
    }
    public func isLifted(_ element: Element) -> Bool { hostedPage.map { page in (page.airborne + page.held).contains { runtime.projectedElement(instance: $0) === element } } == true }

    private func view(_ rect: CGRect, of element: Element) -> CGRect {
        let pose = window(element), corner = pose.apply(CGPoint(x: rect.minX, y: rect.minY)), far = pose.apply(CGPoint(x: rect.maxX, y: rect.maxY))
        return CGRect(x: min(corner.x, far.x), y: min(corner.y, far.y), width: abs(far.x - corner.x), height: abs(far.y - corner.y))
    }

    public func textMeasurer(_ theme: LoomTheme) -> TextMeasurer? {
        let images = Images()
        images.wear(theme)
        return Typesetter(palette: type.palette, images: images)
    }

    private func hostedText(_ spans: Value) -> HostedText? {
        guard let found = hostingView?.hostText(spans) else { return nil }
        if let known = hostedTexts[found.id], known.generation == found.generation { return known }
        if hostedTexts.count >= Self.hostedTextLimit { hostedTexts = [:] }
        let made = HostedText(found.layout, generation: found.generation, palette: type.palette)
        hostedTexts[found.id] = made
        return made
    }

    public func report(to view: LoomRuntimeDelegate) {
        host = view
        textHost = view as? LoomView
        if OverlayEffects.uses(document) {
            overlayEffects.host = { name, arguments, call in
                guard (call.origin as? LoomView)?.overlayEffects != nil, let run = LoomStandardLibrary.pluginActions[name] else { return false }
                run(arguments, call)
                return true
            }
        }
        hostFocus = { [weak self] in self?.hostingView?.fieldFocused($0) }
        hostActivation = { [weak self] in self?.hostingView?.elementActivated($0) }
        type.hostedText = { [weak self] in self?.hostedText($0) }
        isHeldFromCapture = { [weak self] in self?.hostingView.map { view in sequence(first: view as LoomHostView) { $0.superview }.contains(where: \.preventsCapture) } == true }
        isWithheld = { [weak self] in self?.hostingView?.isWithheldFromAccessibility(readsSensitive: $0) == true }
        accessHost = { [weak self] in
            guard let view = self?.hostingView, let detached = sequence(first: view as LoomHostView, next: \.superview).first(where: { ($0 as? LoomView)?.hostAccessibilityParent != nil }) else { return (false, nil) }
            let host = detached.accessibilityParent()
            return (host == nil, detached === view ? (host as? LoomView)?.surface as? Screen : nil)
        }
        accessHitTest = { [weak self] in
            guard let view = self?.hostingView, let window = view.window else { return nil }
            let hosts = sequence(first: view as LoomHostView, next: \.superview).filter { ($0 as? LoomView)?.hostAccessibilityHitTest != nil }
            return hosts.isEmpty ? nil : { point in hosts.allSatisfy { $0.accessibilityHitTest(window.convertPoint(toScreen: point)) != nil } }
        }
        holdingScreen = { [weak self] in
            guard let self, let view = self.hostingView else { return nil }
            return sequence(first: view as LoomHostView, next: \.superview).dropFirst().lazy.compactMap { ($0 as? LoomView)?.surface as? Screen }.first { $0.parent === self.parent }
        }
        scrollPathPage = { [weak self] in self?.hostingView?.scrollPathPage?.surface as? Screen }
        images.host = { [weak self] name, size in self.flatMap { screen in !screen.images.hostHandles(name) ? nil : screen.hostingView.flatMap { DesktopStage.holding($0)?.picture(name, size, mode: screen.images.hostMode, of: $0, as: Images.request) } } }
        images.hostUsesDeclaredNames = true
        images.hostLoads = { [weak self] name, size, mode in self?.images.hostHandles(name) == true ? self?.hostingView.flatMap { DesktopStage.holding($0)?.loads(name, size, mode: mode, of: $0, as: Images.request) } : nil }
        painter.mountEmoji = { [weak self] items, element, origin, ink in
            guard let view = self?.hostingView else { return [] }
            return DesktopStage.pictures(of: view.mountEmoji(items, of: element, at: origin, tint: ink.map { LoomColor.loomSRGB(red: $0.r, green: $0.g, blue: $0.b, alpha: $0.a) }))
        }
        emitted = { [weak self, weak view] name, arguments in
            guard let self, let view else { return false }
            view.loomRuntime(self.runtime, emitted: name, args: arguments)
            return true
        }
        needsFlush = { [weak self, weak view] in
            if let self { view?.loomRuntimeNeedsFlush(self.runtime) }
        }
        clock.worked = { [weak self] in
            if let self, self.runtime.hasPendingChanges { self.hostingView?.hostIsBehind = true }
        }
    }
}

private extension LoomDustLayer {
    var patches: [Dust.Patch] {
        words.map { Dust.Patch(rect: $0.rect, bounds: CGRect(origin: .zero, size: bounds.size), births: $0.births, seed: $0.seed, from: $0.from, until: $0.until) }
    }
}

private final class FlightDeck: LoomPageFlightHost {
    private let screen: Screen
    private weak var window: LoomHostWindow?

    init?(_ screen: Screen?, in window: LoomHostWindow) {
        self.window = window
        guard let screen else { return nil }
        self.screen = screen
    }

    func launch(_ launch: LoomFlightLaunch, known: [LoomFlightWeakElement], concealsElement: Element?) -> Bool {
        let views = window.map(LoomView.flightViews) ?? []
        let source = concealsElement.flatMap { source in views.lazy.compactMap { $0.surface as? Screen }.first { $0.isShown(source) } }
        return screen.top.openFlights().launch(launch, picture: launch.snapshot.flatMap { FlightPicture($0) }, conceals: concealsElement, from: source ?? screen, past: views.compactMap(\.runtime.pageSession))
    }

    func cancelPending(_ id: String, animated: Bool) { screen.top.flights?.cancelPending(id, at: animated ? screen.clock.now : nil) }
    func cancel(_ id: String, animated: Bool) { screen.cancelFlight(id, animated: animated) }
    func isPending(_ id: String) -> Bool { screen.isFlightPending(id) }
    func isLanding(_ id: String) -> Bool { screen.isFlightLanding(id) }
}

private struct PinchedView {
    weak var view: LoomHostView?
}

public final class DesktopStage: LoomWindowSystem {
    private struct Offered {
        weak var view: LoomView?
    }

    private final class Input: LoomTrackedEvent {
        var eventKind: LoomEventKind
        weak var eventWindow: LoomHostWindow?
        var eventPhase: LoomEventPhase = []
        var eventMomentum: LoomEventPhase = []
        var eventModifiers: LoomModifierFlags = []
        var rawScrollDelta: (x: Double, y: Double, count: Int) = (0, 0, 0)
        var timestamp = LoomHostMotion.now()
        let locationInWindow: CGPoint
        let eventNumber = 0
        var clickCount = 0
        var deltaX: CGFloat { scrollingDeltaX / (hasPreciseScrollingDeltas ? 10 : 1) }
        var deltaY: CGFloat { scrollingDeltaY / (hasPreciseScrollingDeltas ? 10 : 1) }
        var scrollingDeltaX: CGFloat = 0, scrollingDeltaY: CGFloat = 0
        var hasPreciseScrollingDeltas = true
        var isDirectionInvertedFromDevice: Bool { hasPreciseScrollingDeltas }
        var magnification: CGFloat = 0
        var rotation: Float = 0
        var keyCode: UInt16 = 0
        var isARepeat = false
        var characters: String?
        var charactersIgnoringModifiers: String? { characters }
        var onReach: ((LoomHostView) -> Void)?

        func reached(_ view: LoomHostView) { onReach?(view) }

        init(_ kind: LoomEventKind, in window: LoomViewWindow?, at point: CGPoint) {
            (eventKind, eventWindow, locationInWindow) = (kind, window, point)
        }
    }

    private static let chrome = Result { try LoomCompiler.compile(source) }
    private static let source = """
    meta background = "clear"
    state views = []
    component Shown(view, x, y) {
        ZStack(alignment: .topLeading) {
            if view.shadow != nil { Rect().cornerRadius(view.shadow.corner).shadow(color: "#000000", radius: view.shadow.radius, opacity: view.shadow.opacity, x: 0, y: view.shadow.drop).frame(width: view.width - view.shadow.inset * 2, height: view.height - view.shadow.inset * 2).margin(leading: view.left + view.shadow.inset, top: view.top + view.shadow.inset).accessibility(role: "none") }
            if view.material != nil { Rect().backdrop(material: "menu", appearance: view.material).frame(width: view.width, height: view.height).margin(leading: view.left, top: view.top).accessibility(role: "none") }
            if view.fill != "" { Rect().fill(view.fill).frame(width: view.width, height: view.height).margin(leading: view.left, top: view.top).accessibility(role: "none") } else if view.ground != nil { Rect().fill(view.ground).frame(width: view.groundWidth, height: view.groundHeight).margin(leading: view.groundLeft, top: view.groundTop).accessibility(role: "none") }
            if view.leaving != "" { Image(view.leaving).contentMode("stretch").tint(view.tint).frame(width: view.pictureWidth, height: view.pictureHeight).margin(leading: view.left + view.pictureX, top: view.top + view.pictureY).accessibility(role: "none") }
            if view.picture != "" { Image(view.picture).contentMode("stretch").tint(view.tint).opacity(view.arrival).frame(width: view.pictureWidth, height: view.pictureHeight).margin(leading: view.left + view.pictureX, top: view.top + view.pictureY).accessibility(role: "none") }
            if view.text != "" { Text(view.text).fontSize(view.fontSize).underline().color(view.ink).lineLimit(1).frame(height: view.textHeight).background(view.paper).margin(leading: view.textX, top: view.textY) }
            if view.hosts { Media(view.id).frame(width: view.ownWidth, height: view.ownHeight).scale(x: view.scaleX, y: view.scaleY).anchor(.topLeading).margin(leading: view.left, top: view.top) }
            if view.raises { Media(view.id).frame(width: view.ownWidth, height: view.ownHeight).scale(x: view.scaleX, y: view.scaleY).anchor(.topLeading).margin(leading: view.left, top: view.top).hitThrough().accessibility(role: "none") }
        }.frame(width: view.clipWidth, height: view.clipHeight).cornerRadius(topLeading: view.radiusTL, topTrailing: view.radiusTR, bottomLeading: view.radiusBL, bottomTrailing: view.radiusBR).clip().scaleX(view.mirrorX).scaleY(view.mirrorY).rotation(view.turn).opacity(view.opacity).margin(leading: x, top: y)
    }
    component Rounded(clip, x, y) {
        ZStack(alignment: .topLeading) { content }.frame(width: clip.width, height: clip.height).cornerRadius(topLeading: clip.radiusTL, topTrailing: clip.radiusTR, bottomLeading: clip.radiusBL, bottomTrailing: clip.radiusBR, curve: clip.curve).clip().margin(leading: clip.x - x, top: clip.y - y)
    }
    component Cut(view) {
        if count(view.clips) == 0 {
            Shown(view: view, x: view.x, y: view.y)
        } else if count(view.clips) == 1 {
            Rounded(clip: view.clips[0], x: 0, y: 0) { Shown(view: view, x: view.x - view.clips[0].x, y: view.y - view.clips[0].y) }
        } else {
            Rounded(clip: view.clips[1], x: 0, y: 0) {
                Rounded(clip: view.clips[0], x: view.clips[1].x, y: view.clips[1].y) { Shown(view: view, x: view.x - view.clips[0].x, y: view.y - view.clips[0].y) }
            }
        }
    }
    ZStack(alignment: .topLeading) {
        \(list("views", masks: deepestMask))
    }.fillWidth().fillHeight()
    """
    private static let deepestMask = 3

    private static func list(_ views: String, masks depth: Int) -> String {
        let view = "view\(depth)", fade = LoomSlotFade.strengths.map { "\"\(Ink(0, 0, 0, $0).text)\"" }.joined(separator: ", ")
        let mixed = "ZStack(alignment: .topLeading) { Cut(\(view)) }.fillWidth().fillHeight().blend(\(view).blend).opacity(\(view).mix)"
        guard depth > 0 else { return "for \(view) in \(views) key \(view).id { if \(view).blend != nil { \(mixed) } else { Cut(\(view)) } }" }
        func still(_ track: String) -> String { "\(track): [\(view).\(track), \(view).\(track)]" }
        return """
        for \(view) in \(views) key \(view).id {
            if \(view).members != nil || \(view).blend != nil {
                if \(view).members != nil {
                    ZStack {
                        ZStack { ZStack(alignment: .topLeading) {
                            \(list(view + ".members", masks: depth - 1))
                        }.fillWidth().fillHeight().mask {
                            Rect().fillWidth().fillHeight().gradient(colors: [\(fade)], angle: 90, stops: \(view).fade)
                        }.mask(\(view).fade == nil ? nil : "content") }.fillWidth().fillHeight().mask(path: \(view).maskPath)
                    }.fillWidth().fillHeight().keyframes(\(LoomKeyframes.maskTracks.sorted().map(still).joined(separator: ", ")), maskInvert: \(view).maskInvert, maskCurve: \(view).maskCurve).scrub(by: 0).rotation(\(view).turn).offset(x: \(view).shiftX, y: \(view).shiftY)
                } else {
                    \(mixed)
                }
            } else {
                Cut(\(view))
            }
        }
        """
    }

    private final class Picture {
        let id = loom_image_create()
        let scale: Double
        weak var shown: LoomPixelImage?
        private weak var owner: SimpleLayer?
        private(set) var leaving: Picture?
        private var start: Double?

        init(scale: Double = 1) { self.scale = scale }

        func show(_ image: LoomPixelImage, following layer: SimpleLayer? = nil, moves: Bool = false) {
            owner = nil
            if shown !== image, PicturePixels.show(image, as: id) { shown = image }
            guard let layer, layer.picture === shown, let rect = layer.pictureFrame else { return }
            owner = layer
            let place = layer.frame
            var previous = rect.offsetBy(dx: place.minX, dy: place.minY)
            layer.updatePicture = { [weak self] layer in
                guard let self, self.owner === layer, let painted = layer.paintedPicture, painted.tint == nil, layer.mask == nil else {
                    layer.updatePicture = nil
                    return false
                }
                let frame = painted.frame.offsetBy(dx: layer.frame.minX, dy: layer.frame.minY), by = CGRect(x: frame.minX - previous.minX, y: frame.minY - previous.minY, width: frame.width - previous.width, height: frame.height - previous.height)
                guard by == .zero && layer.frame == place || moves && layer.affineTransform.isIdentity && !layer.masksToBounds && layer.sublayers?.isEmpty != false && layer.cornerRadius == 0 && layer.borderWidth == 0 && layer.backgroundColor == nil,
                      PicturePixels.show(painted.image, as: self.id, change: by) else {
                    layer.updatePicture = nil
                    return false
                }
                (self.shown, previous) = (painted.image, frame)
                return true
            }
        }

        func next(_ image: LoomPixelImage, _ fade: LoomContentsFade?) -> Picture {
            if fade == nil || fade?.start != start { leaving = nil }
            guard let fade, fade.start != start else { return self }
            let picture = shown === image ? self : Picture()
            if picture !== self { picture.leaving = self }
            picture.start = fade.start
            return picture
        }

        deinit { loom_image_close(id) }
    }

    fileprivate static func pictures(of emoji: LoomMountedEmoji) -> [InlineEmoji.Picture?] {
        emoji.layers.enumerated().map { index, slot in
            let layer = slot.layer
            guard slot.isKnown else { layer.inlineTexture = nil; return nil }
            let (image, frame) = layer.inlinePicture
            guard let image else { layer.inlineTexture = nil; return InlineEmoji.Picture(id: 0, frame: frame) }
            let picture = layer.inlineTexture?.picture as? Picture ?? Picture()
            layer.inlineTexture = (picture, { layer in
                let (image, rect) = layer.inlinePicture
                guard let image, rect == frame else { return false }
                picture.show(image)
                return picture.shown === image && loom_host_page_inline_reply(UInt32(index), picture.id, rect.minX, rect.minY, rect.width, rect.height)
            })
            picture.show(image)
            return InlineEmoji.Picture(id: picture.id, frame: frame)
        }
    }

    static var picturePatience = 5.0

    private final class Origin {
        private struct Name: Hashable { let source: ObjectIdentifier, text: String, isContent: Bool }
        private struct Known { weak var origin: Origin? }
        private static var known: [Name: Known] = [:], count: UInt64 = 0

        let id: UInt64
        private weak var source: LoomImageSource?
        private var names: [Name] = []

        private init(_ source: LoomImageSource) {
            Self.count += 1
            (self.source, id) = (source, Self.count)
        }

        deinit { for name in names where Self.known[name]?.origin == nil { Self.known[name] = nil } }

        static func of(_ name: String, _ content: String, in source: LoomImageSource) -> Origin {
            let names = [(content, true), (name, false)].map { Name(source: ObjectIdentifier(source), text: $0, isContent: $1) }
            let origin = names.lazy.compactMap { known[$0]?.origin }.first { $0.source === source } ?? Origin(source)
            for name in names where known[name]?.origin !== origin {
                known[name] = Known(origin: origin)
                origin.names.append(name)
            }
            return origin
        }
    }

    private final class Loaded {
        weak var source: LoomImageSource?
        private static var clock: Double { LoomHostMotion.now() - RenderWindows.ahead + Shot.passed }
        private let asked = Loaded.clock, scale: Double
        private(set) var picture: Picture?, animated = false
        private var previous: Picture?, told: UInt32?
        private lazy var slot = Picture(scale: scale)
        var waiting: UInt32? { answered == nil ? slot.id : nil }
        var request: LoomImageRequest?
        var isRequesting = true, turn = 0
        private(set) var answered: Int?
        var isOwed: Bool { answered == nil && request != nil && Loaded.clock - asked < DesktopStage.picturePatience }
        var isShown: Bool { loom_host_page_shows_picture(picture?.id ?? waiting ?? 0) }
        var isLate: Bool { isOwed || answered == turn && picture != nil }
        private let origin: Origin
        var identity: UInt64 { origin.id }

        init(_ source: LoomImageSource, _ name: String, _ content: String, scale: CGFloat) {
            (self.source, origin) = (source, Origin.of(name, content, in: source))
            self.scale = Double(max(1, scale))
        }

        deinit { request?.cancel() }

        func show(_ image: LoomPixelImage?, animated: Bool) {
            if let image, image === picture?.shown { return }
            if answered != nil, image == nil, picture == nil { return }
            var replaced = false
            defer {
                if !isRequesting {
                    if picture == nil || picture?.id != told { loom_host_page_registered_image_changed() }
                    if !replaced { RenderWindows.current.redraw(59) }
                }
            }
            answered = turn
            guard let image else {
                (picture, previous) = (nil, nil)
                return
            }
            self.animated = animated && Shot.start == nil
            var next = picture ?? slot
            if self.animated, picture != nil { (previous, next) = (picture, Picture(scale: scale)) }
            if !isRequesting && !self.animated { replaced = PicturePixels.show(image, as: next.id, change: .zero); next.shown = image }
            else { next.show(image) }
            picture = next
        }

        func wait() -> UInt32 {
            told = slot.id
            return slot.id
        }

        func take() -> Picture? {
            if told == picture?.id { previous = nil }
            told = picture?.id
            return picture
        }
    }

    private struct Rounding {
        var rect = CGRect.zero
        var radius: CGFloat = 0
        var corners = CACornerMask.all

        func shared(with other: CGRect) -> CACornerMask {
            let left = abs(other.minX - rect.minX) < 0.01, top = abs(other.minY - rect.minY) < 0.01
            let right = abs(other.maxX - rect.maxX) < 0.01, bottom = abs(other.maxY - rect.maxY) < 0.01
            var places: CACornerMask = []
            if left, top { places.insert(.layerMinXMinYCorner) }
            if right, top { places.insert(.layerMaxXMinYCorner) }
            if left, bottom { places.insert(.layerMinXMaxYCorner) }
            if right, bottom { places.insert(.layerMaxXMaxYCorner) }
            return corners.intersection(places)
        }
    }

    private struct Cut {
        let rect: CGRect
        let corners: LoomCornerGeometry

        init(_ shape: Rounding) {
            let radii = shape.corners.radii(shape.radius)
            self.init(rect: shape.rect, corners: LoomCornerGeometry(topLeading: radii.topLeft, topTrailing: radii.topRight, bottomLeading: radii.bottomLeft, bottomTrailing: radii.bottomRight))
        }

        init(rect: CGRect, corners: LoomCornerGeometry, scale: CGFloat = 1) {
            self.rect = rect
            self.corners = scale == 1 ? corners : LoomCornerGeometry(topLeading: corners.topLeading * scale, topTrailing: corners.topTrailing * scale, bottomLeading: corners.bottomLeading * scale, bottomTrailing: corners.bottomTrailing * scale)
        }

        var outline: LoomRoundedClip { LoomRoundedClip(rect, corners: corners.fitted(to: rect.size)) }

        static func corners(of cuts: [Cut], at shown: CGRect) -> LoomCornerGeometry? {
            var most: [CGFloat] = [0, 0, 0, 0]
            for cut in cuts {
                let places = Rounding(rect: cut.rect).shared(with: shown), corners = cut.corners
                let radii = [(CACornerMask.layerMinXMinYCorner, corners.topLeading), (.layerMaxXMinYCorner, corners.topTrailing), (.layerMinXMaxYCorner, corners.bottomLeading), (.layerMaxXMaxYCorner, corners.bottomTrailing)]
                for (index, (place, radius)) in radii.enumerated() where places.contains(place) { most[index] = max(most[index], radius) }
            }
            return most.allSatisfy { $0 == 0 } ? nil : LoomCornerGeometry(topLeading: most[0], topTrailing: most[1], bottomLeading: most[2], bottomTrailing: most[3])
        }
    }

    private struct Placed {
        var id: String
        let fill: LoomColor
        let document: LoomView?
        var picture: (image: LoomPixelImage, frame: CGRect, tint: LoomColor?)?
        var fade: LoomContentsFade?
        var pane: PlacedPane?
        var host: LoomHostView?
        var frame: CGRect
        var ground: CGRect?
        var scale = CGSize(width: 1, height: 1)
        var clip: CGRect
        var radius: CGFloat
        var corners = CACornerMask.all
        var own: LoomCornerGeometry?
        let opacity: Double
        var turn = 0.0
        var raises: RaisedPlane?
        var lifts = false
        var presented: RaisedLayer.Presented?
        var mirror = CGPoint(x: 1, y: 1)
        var mask: LoomShownMask?
        var members: [Placed] = []
        var isCut = false
        var cuts: [LoomShownMask] = []
        var shift = CGPoint.zero
        var blend: String?
        var clips: [LoomRoundedClip] = []
        var dust: LoomDustLayer?
        var shadow: LoomMenuShadowLayer?
        var layer: SimpleLayer?

        var drawsContent: Bool {
            if picture != nil || fill.alpha > 0 || dust != nil || shadow != nil || host is LoomMenuMaterial { return true }
            if let document, document.paintsDocument, document.surface is Screen { return true }
            if let pane { return (pane as? PaintedPane).map { $0.picture != nil } ?? true }
            return members.contains(where: \.drawsContent)
        }

        var shape: LoomCornerGeometry { own ?? Cut(Rounding(radius: radius, corners: corners)).corners }

        var shownClip: CGRect { LoomViewTurn(CGFloat(turn))?.undo(clip, around: CGPoint(x: clip.midX, y: clip.midY)) ?? clip }
        var masks: Int { mask == nil ? 0 : 1 + (members.lazy.map(\.masks).max() ?? 0) }
        var ownSize: CGSize {
            guard scale.width > 0, scale.height > 0 else { return .zero }
            if presented == nil, let view = document ?? pane { return view.bounds.size }
            return CGSize(width: frame.width / scale.width, height: frame.height / scale.height)
        }
        var whole: CGRect { CGRect(origin: frame.origin, size: CGSize(width: ownSize.width * scale.width, height: ownSize.height * scale.height)) }
        func appendInPlace(to parts: inout [Placed], cuts: [LoomShownMask] = []) -> Bool {
            if let mask { return isCut && members.allSatisfy { $0.appendInPlace(to: &parts, cuts: cuts + [mask]) } }
            guard pane == nil, raises == nil, !lifts else { return false }
            guard drawsContent else { return true }
            var part = self
            part.cuts = cuts
            parts.append(part)
            return true
        }

        var all: [Placed] { mask == nil ? [self] : members.flatMap(\.all) }

        func fills(_ size: CGSize) -> Bool { frame == CGRect(origin: .zero, size: size) && scale == CGSize(width: 1, height: 1) && opacity == 1 }

        var inset: CGPoint { inset(of: frame) }

        func inset(of rect: CGRect) -> CGPoint {
            CGPoint(x: mirror.x < 0 ? clip.maxX - rect.maxX : rect.minX - clip.minX, y: mirror.y < 0 ? clip.maxY - rect.maxY : rect.minY - clip.minY)
        }

        mutating func settle(in container: CGRect, mirror side: CGPoint, radius rounded: CGFloat, corners rounding: CACornerMask) {
            if let mask {
                let far = CGPoint(x: side.x < 0 ? container.minX + container.maxX : 0, y: side.y < 0 ? container.minY + container.maxY : 0)
                let moved = turned(far)
                shift = CGPoint(x: (moved.x + shift.x) * side.x + far.x, y: (moved.y + shift.y) * side.y + far.y)
                if side.x * side.y < 0 { turn = -turn }
                self.mask?.frame = DesktopStage.mirrored(mask.frame, in: container, side)
                self.mask?.path = mask.path?.mapped { CGPoint(x: $0.x * side.x + far.x, y: $0.y * side.y + far.y) }
                if side.y < 0 { self.mask?.fade = mask.fade?.reversed().map { 1 - $0 } }
                for index in members.indices { members[index].settle(in: container, mirror: side, radius: rounded, corners: rounding) }
                return
            }
            (frame, clip) = (DesktopStage.mirrored(frame, in: container, side), DesktopStage.mirrored(clip, in: container, side))
            ground = ground.map { DesktopStage.mirrored($0, in: container, side) }
            let shared = Rounding(rect: container, radius: rounded, corners: rounding).shared(with: clip)
            if own == nil, radius == 0 || (rounded >= radius && shared == rounding) { (radius, corners) = (shared.isEmpty ? 0 : rounded, shared) }
            mirror = CGPoint(x: mirror.x * side.x, y: mirror.y * side.y)
            clips = clips.map { DesktopStage.mirrored($0, in: container, side) }
        }

        mutating func takeWholePixels(_ scale: CGFloat) {
            let shown = picture.map { SimpleLayer.wholePixels($0.frame.offsetBy(dx: frame.minX, dy: frame.minY), scale) }
            (frame, clip) = (SimpleLayer.wholePixels(frame, scale), SimpleLayer.wholePixels(clip, scale))
            if let shown { picture?.frame = shown.offsetBy(dx: -frame.minX, dy: -frame.minY) }
        }

        mutating func cut(by round: LoomRoundedClip) {
            guard mask == nil else {
                guard turn == 0, shift == .zero else { return }
                for index in members.indices { members[index].cut(by: round) }
                return
            }
            let own = shape.fitted(to: clip.size)
            var rest = round
            if turn == 0, !round.isContinuous {
                let places = Rounding(rect: round.rect).shared(with: clip)
                func left(_ corner: CACornerMask, _ own: CGFloat, _ radius: CGFloat) -> CGFloat { places.contains(corner) && own >= radius - 0.01 ? 0 : radius }
                rest.corners = LoomCornerGeometry(topLeading: left(.layerMinXMinYCorner, own.topLeading, round.corners.topLeading), topTrailing: left(.layerMaxXMinYCorner, own.topTrailing, round.corners.topTrailing),
                                                  bottomLeading: left(.layerMinXMaxYCorner, own.bottomLeading, round.corners.bottomLeading), bottomTrailing: left(.layerMaxXMaxYCorner, own.bottomTrailing, round.corners.bottomTrailing))
            } else if clip == round.rect, own == round.corners {
                return
            }
            if rest.cuts(shownClip) { clips.append(rest) }
        }

        func turned(_ point: CGPoint) -> CGPoint { LoomViewTurn(CGFloat(turn))?.apply(point, around: .zero) ?? point }

        func pruned(to depth: Int) -> [Placed] {
            guard masks > depth, let mask else { return [self] }
            var kept = self
            kept.members = members.flatMap { $0.pruned(to: max(0, depth - 1)) }
            if depth > 0 { return [kept] }
            guard !mask.isInverted, turn == 0 else { return [] }
            return kept.members.compactMap { member in
                var cut = member
                cut.clip = member.clip.intersection(mask.frame)
                if cut.clip != member.clip { (cut.radius, cut.own) = (0, nil) }
                return cut.clip.isNull || member.turn != 0 ? nil : cut
            }
        }

        mutating func rotate(by turn: LoomViewTurn, around center: CGPoint) {
            if mask != nil {
                shift = turn.apply(shift, around: center)
                self.turn += turn.degrees
                return
            }
            let middle = CGPoint(x: clip.midX, y: clip.midY), moved = turn.apply(middle, around: center)
            (frame, clip) = (frame.offsetBy(dx: moved.x - middle.x, dy: moved.y - middle.y), clip.offsetBy(dx: moved.x - middle.x, dy: moved.y - middle.y))
            ground = ground?.offsetBy(dx: moved.x - middle.x, dy: moved.y - middle.y)
            self.turn += mirror.x * mirror.y < 0 ? -turn.degrees : turn.degrees
            clips = clips.compactMap { $0.turned(by: turn, around: center) }
        }
    }

    public let window: LoomViewWindow
    public let screen: Screen
    private var hosted: [String: Screen] = [:]
    private var pictures: [String: Picture] = [:]
    private var loaded: [UInt64: Loaded] = [:]
    private var turn = 0
    private var painted: [String: UInt32] = [:]
    private weak var hoveredPane: PaintedPane?
    private weak var pressedPane: PaintedPane?
    private weak var pointed: LoomHostView?
    private var order: [LoomView] = []
    private var pageClock: UInt64 = 0
    private var tracks: [LoomPageTrack] = []
    private var picturePass = NSObject()
    private var inPlace: [ObjectIdentifier: [(element: Element, view: ObjectIdentifier, parts: [Placed])]] = [:]
    private struct LayerFields: Equatable {
        let frame, clip, picture: CGRect, ground: CGRect?
        let scale, own: CGSize
        let mirror: CGPoint
        let corners: LoomCornerGeometry
        let radius: CGFloat
        let fill: Ink, tint: Ink?
        let opacity, turn, arrival: Double
        let hosts, raises, leaving, pictured: Bool
        let blend: String?
        let clips: [LoomRoundedClip]
        let material: Bool?, shadow: LoomMenuShadow?, shadowCorner: CGFloat?
    }

    private var records: [String: (LayerFields, Value)] = [:]
    private var slots: [String: Value] = [:]
    private var shown: Value?
    private var scrolling = false
    private var gesture: LoomEventPhase = []
    private var step: Input?
    private var isStepTaken = false, startsSideways = false
    private var offered: [Offered] = []
    private var pinched: [LoomEventKind: (point: CGPoint, path: [PinchedView])] = [:]
    private var isActive = false, wasOccluded = false
    private var cancelRest: () -> Void = {}
    private var panes: [PlacedPane] = []
    private var menuPresses: Set<UInt32> = [], dismissedMenu: Set<UInt32> = []
    private var untouchedSelection: String?
    private var pointerBesideMenu: CGPoint?
    private weak var typedView: LoomHostView?
    private weak var editedView: LoomView?
    private weak var dropEditor: LoomTypesetEditor?
    private weak var followedTarget: LoomFocusTarget?
    private var session: UInt32 = 0
    private var isOffered = false
    private var inputMethodComposes = false, typedSecretly = false, moves = 0
    var onFieldSync: ((LoomDocumentTextInput) -> Void)?

    public init(_ window: LoomViewWindow, title: String) throws {
        self.window = window
        window.title = title
        screen = try Screen(document: Self.chrome.get(), title: title, size: window.root.frame.size, state: [:])
        screen.painter.isStage = true
        screen.session.engine.presentsPlacement = true
        screen.embedded = { [weak self] in self?.hosted[$0] }
        screen.keyScreen = { [weak self] in self?.keyScreen }
        screen.images.host = { [weak self] name, _ in (self?.pictures[name]?.id ?? self?.painted[name]).map { HostPicture(id: $0) } }
        window.system = self
        Self.stages.insert(self)
        _ = (Self.followsPresence, Self.followsMemory)
    }

    deinit { panes.forEach { $0.unplace() } }

    public static func install(presenter: LoomWindowPresenter? = nil) {
        LoomView.makeSurface = { request in
            do {
                return try Screen(request)
            } catch {
                Log.warn("\(error)")
                return nil
            }
        }
        LoomImageNames.refresh = { Screen.refresh($0) }
        LoomImageNames.letGo = { Screen.letGo($0) }
        LoomTypesetEditor.copiesText = { Screen.copy($0) }
        LoomTypesetEditor.dragsText = { RenderWindows.current.dragText($0) }
        #if os(Linux) || os(Windows)
        if LoomFont.source == nil { LoomFont.source = DesktopFonts() }
        #endif
        if LoomPictureBackends.current == nil { LoomPictureBackends.current = PicturePixels() }
        shapeAgain()
        loom_host_on_fonts {
            DesktopStage.shapeAgain()
            RenderWindows.redraw(reason: 117)
        }
        LoomHostMotion.now = { Shot.uptime + RenderWindows.ahead }
        LoomHostMotion.onNeedsFrame = { RenderWindows.redraw(reason: LoomHostMotion.frameReason) }
        LoomHostMotion.onNeedsWindowFrame = { RenderWindows.redraw($0, reason: $1) }
        if let presenter { LoomPresentedWindow.presenter = presenter }
        LoomDustLayer.drawsSpecks = { layer, time, draw in for patch in layer.patches { patch.specks(at: time, draw) } }
        LoomFlights.host = { FlightDeck(holding($0)?.screen, in: $0) }
        LoomRedrawMarks.show = { loom_show_damage($0) }
        LoomModalMorph.beep = { Screen.beep() }
        LoomModalMorph.arrowCursor = { RenderWindows.current.show(cursor: UInt32(LOOM_CURSOR_ARROW)) }
    }

    static func shapeAgain() {
        LoomTextShapers.current = LabelShaper(Palette(isDark: false))
    }

    private static var stages = LoomWeakSet<DesktopStage>()
    private static let followsPresence: Void = loom_host_presence { DesktopStage.followPresence(active: $0, visible: $1) }
    private static let followsMemory: Void = loom_host_low_memory { LoomCaches.purge() }
    static func followPresence() {
        followPresence(active: RenderWindows.isActive, visible: stages.live.isEmpty || stages.live.contains { $0.window.isOccluded != true })
    }
    static func followPresence(active: Bool, visible: Bool) {
        LoomPortableInput.shared.isActive = active
        LoomScreenFrames.shared.isForeground = visible
        let changed = stages.live.reduce(false) { $1.followOcclusion() || $0 }
        if visible, changed { LoomWindowFrames.currentChanged() }
        RenderWindows.current.stage?.follow(active: Screen.isWindowActive())
    }

    @discardableResult
    private func followOcclusion() -> Bool {
        let isOccluded = window.isOccluded == true
        guard isOccluded != wasOccluded else { return false }
        wasOccluded = isOccluded
        if !isOccluded { followTree() }
        NotificationCenter.default.post(name: LoomViewWindow.didChangeOcclusionStateNotification, object: window)
        return true
    }

    private static var embedded = LoomWeakSet<DesktopStage>()
    fileprivate static func holding(_ view: LoomView) -> DesktopStage? { holding(view.window) }
    private static func holding(_ window: LoomHostWindow?) -> DesktopStage? { embedded.live.first { $0.window === window } ?? RenderWindows.all.lazy.compactMap { $0.stage }.first { $0.window === window } ?? RenderWindows.current.stage }

    public var isTyping: Bool { editing != nil }
    public var isWriting: Bool { editing?.input.string.isEmpty == false || screen.isWriting }
    public var takesTyping: Bool { isTyping && RenderWindows.current.screen?.showsMenu != true }

    public var hasPasteContent = { false }
    public func takesPaste(plain: Bool = false) -> Bool {
        if menuHearsText { return true }
        if let target = pasteTarget, hasPasteContent() { window.makeFirstResponder(target) }
        return takesTyping && editing?.input.performCommand(plain ? "pasteAsPlainText:" : "paste:") == true
    }

    public func openFocusedMenu() -> Bool {
        guard takesTyping, !screen.isUnderMenu, let (view, input) = editing, let opens = view.onHostSecondaryPointer else { return false }
        let selection = input.selection, last = selection.length > 0 ? NSRange(location: NSMaxRange(selection) - 1, length: 1) : selection
        guard let rect = input.rect(for: last)?.rect else { return false }
        let ends = [rect.minX, rect.maxX].map { CGPoint(x: $0, y: rect.midY) }, shown = view.visibleRect
        let point = ends.first { NSLocationInRange(input.index(at: $0), selection) } ?? ends[0]
        let below = CGPoint(x: min(max(point.x, shown.minX), shown.maxX), y: min(max(rect.maxY, shown.minY), shown.maxY))
        let event = Input(.secondaryDown, in: window, at: view.convert(below, to: nil))
        return LoomPortableInput.shared.handling(event) { opens(event, point) }
    }

    public func focusesPressed(_ p: CGPoint) -> Bool {
        guard !screen.showsMenu, let view = window.root.hitTest(p)?.responderChain.lazy.compactMap({ $0 as? LoomView }).first, let held = view.surface as? Screen, held !== screen, view.deepestElement(at: view.convert(p, from: nil), where: Field.takes) == nil else { return false }
        if held.preparePress(at: view.convert(p, from: nil), button: 0) { return true }
        view.takePointerFocus()
        return false
    }

    private typealias Editor = (view: LoomView, input: LoomDocumentTextInput)

    private func editor(_ view: LoomView?) -> Editor? { view.flatMap { view in view.documentTextInput.map { (view, $0) } } }
    private var editing: Editor? { RenderWindows.current.screen?.editing == true ? nil : editor(window.focusedTextInput) }

    private func followText() {
        if followedTarget !== window.focusTarget {
            followedTarget = window.focusTarget
            window.keepField(for: window.router.front?.owner)
            for view in order where followedTarget.map({ $0 !== window && (($0 as? LoomViewInput)?.view ?? $0 as? LoomHostView)?.isDescendant(of: view) != true }) == true {
                if let screen = view.surface as? Screen, screen.holdsKeyboard, view.window === window, view.isReachable { screen.releaseKeyboard() }
            }
        }
        let view = window.focusedTextInput
        guard editedView !== view else { return }
        editedView = view
        if view != nil { order.compactMap { $0.surface as? Screen }.forEach { $0.unfocus() } }
    }

    private func edited(_ asked: UInt32) -> Editor? {
        guard asked != 0, asked == session, let editing, editing.view === typedView else { return nil }
        return editing
    }

    private func edit(_ input: LoomDocumentTextInput, _ sent: UInt32, range: Range<Int>?, text: String, selected: Range<Int>?) -> Bool {
        let kind = sent == Screen.repeatedText ? 0 : sent, none = NSRange(location: NSNotFound, length: 0), place = range.map { NSRange($0) } ?? none
        let isComposing = input.markedRange.location != NSNotFound
        defer {
            inputMethodComposes = input.markedRange.location != NSNotFound
            RenderWindows.current.redraw(60)
        }
        if text.isEmpty, range == nil, [0, 1].contains(kind) {
            if isComposing { input.mark("", selecting: none, replacing: none) }
            return true
        }
        switch kind {
        case 0: input.insert(text, replacing: place)
        case 1: input.mark(text, selecting: selected.map { NSRange($0) } ?? none, replacing: place)
        case 2: input.unmark()
        case 4: input.paste(text)
        default: range.map { input.select(NSRange($0)) }
        }
        return true
    }

    private func publish(_ input: LoomDocumentTextInput, of view: LoomView) {
        let caret = view.convert(input.rect(for: input.selection)?.rect ?? .zero, to: nil), selection = input.selection, marked = input.markedRange
        typedSecretly = view.isInSecureTextField || (input as? LoomTextEditor)?.isSecret == true
        let isComposing = !typedSecretly && marked.location != NSNotFound
        RenderWindows.current.publish(RenderedField(session: session, text: typedSecretly ? "" : input.string, isSecret: typedSecretly,
                                                    anchor: typedSecretly ? 0 : UInt32(selection.location), caret: typedSecretly ? 0 : UInt32(NSMaxRange(selection)),
                                                    marked: isComposing ? UInt32(marked.location)..<UInt32(NSMaxRange(marked)) : nil, frame: caret, opensKeyboard: view.opensKeyboard))
        view.opensKeyboard? = false
        if !typedSecretly { onFieldSync?(input) }
    }

    public func index(_ asked: UInt32, _ point: CGPoint) -> Int? {
        edited(asked).map { $0.input.index(at: $0.view.convert(point, from: nil)) }
    }

    private var keyScreen: Screen? {
        if let screen = order.lazy.compactMap({ $0.surface as? Screen }).last(where: \.showsMenu) { return screen }
        if let view = window.focusTarget as? LoomView ?? (window.focusTarget as? LoomViewInput)?.view, view.window === window, view.isReachable || window.focusTarget is LoomViewInput { return view.surface as? Screen }
        return order.last { $0.acceptsFocus && !$0.passesThroughUnpainted && $0.superview?.isHidden == false }?.surface as? Screen
    }

    static func content(of size: CGSize, under bar: CGFloat) -> CGRect {
        CGRect(x: 0, y: bar, width: size.width, height: max(size.height - bar, 0))
    }

    static var frameInset: (String, UInt32) -> Float = { title, color in
        #if os(Android)
        loom_android_chrome(color)
        #endif
        return loom_host_frame_inset(title, color)
    }

    private var bar: CGFloat {
        guard RenderWindows.current.stage === self, (window as? LoomPresentedWindow)?.canBecomeKey != false else { return 0 }
        return CGFloat(Self.frameInset(window.title, Ink(window.root.backgroundColor)?.packed ?? 0))
    }

    public func follow(_ size: CGSize) {
        let content = Self.content(of: size, under: bar)
        guard window.root.frame != content else { return }
        if arranged {
            window.inLiveResize = true
            resizeEnd?.cancel()
            if !isHeld { afterPause { $0.endResize($0.lateEnd) } }
        }
        window.insetShift = arranged && !LoomStandardLibrary.reduceMotion ? screen.painter.below - window.coveredHeight : 0
        defer { window.insetShift = 0 }
        window.root.frame = content
        guard let window = window as? LoomPresentedWindow else { return }
        arranged ? window.resizedBySystem() : window.settle()
    }

    public func hold(_ isHeld: Bool, pulled: Bool) {
        self.isHeld = isHeld
        resizeEnd?.cancel()
        guard !isHeld else { return }
        lateEnd = pulled ? .pulled : window.inLiveResize ? .carried : .given
        afterPause { $0.window.inLiveResize ? $0.endResize($0.lateEnd) : ($0.lateEnd = .given) }
    }

    private func afterPause(_ action: @escaping (DesktopStage) -> Void) {
        let end = DispatchWorkItem { [weak self] in self.map(action) }
        resizeEnd = end
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.resizePause, execute: end)
    }

    private func endResize(_ end: LoomPresentedWindow.ResizeEnd) {
        window.inLiveResize = false
        lateEnd = .given
        (window as? LoomPresentedWindow)?.resizeEnded(end)
    }

    public func lead(_ framed: @escaping (() -> Void) -> Void = { $0() }) -> UInt64? {
        screen.arranged = { [weak self] size, scale, time in
            framed {
                self?.arrange(in: size, scale: scale, time: time)
                self?.tellTyping()
            }
        }
        stirs = { [weak self] in
            guard self?.screen.stirHostedPage() == true, let window = self?.window else { return }
            RenderWindows.redraw(window, reason: 61)
        }
        return screen.leadPage()
    }

    public func tellTyping() {
        followText()
        let wasTold = session != 0
        if !publishText(on: screen), wasTold { RenderWindows.current.publish(RenderedField(session: 0)) }
    }

    public func stopTyping() { if isTyping || typing != nil { window.makeFirstResponder(nil) } }

    func followTree() {
        guard stirs != nil else { return }
        if !toldGuards, guards(window.root) { stirIfMoved() }
        guard !followsTree else { return }
        followsTree = true
        DispatchQueue.main.async { [weak self] in
            self?.followsTree = false
            self?.stirIfMoved()
        }
        loom_host_signal()
    }

    func stirIfMoved() {
        guard let stirs else { return }
        let starts = !isMoving && window.isOccluded != true && LoomHostMotion.isRunning(in: window)
        if starts { isMoving = true }
        if follow(tree: ViewTree(window.root).look) || starts { stirs() }
    }

    private func follow(tree: [Int]) -> Bool {
        let guards = guards(window.root), isMoved = tree != toldTree || guards != toldGuards
        (toldTree, toldGuards) = (tree, guards)
        return isMoved
    }

    private func guards(_ view: LoomHostView) -> Bool {
        isExcluded || screen.movesGuarded || view.preventsCapture || ((view as? LoomView)?.surface as? Screen)?.showsGuarded == true || view.subviews.contains(where: guards)
    }

    public func arrange(in size: CGSize, scale: Double, time: Double) {
        defer { arranged = true }
        window.backingScaleFactor = CGFloat(scale)
        (host, window.frameScreen) = (RenderWindows.current, RenderWindows.current.frameScreen)
        if !arranged { opened() }
        for (kind, pinch) in pinched where pinch.path.contains(where: { $0.view?.window !== window }) {
            _ = sendsPinch(kind, at: pinch.point, by: 0, .cancelled)
        }
        followPresses()
        followOcclusion()
        if window.isOccluded != true { LoomScreenFrames.shared.isForeground = true }
        SimpleLayer.screenScale = CGFloat(scale)
        follow(size)
        let input = LoomPortableInput.shared
        (input.isActive, input.reducesMotion, input.reducesTransparency) = (RenderWindows.isActive, LoomStandardLibrary.reduceMotion, GlassSetting.reducesTransparency)
        LoomHostMotion.advance(to: LoomHostMotion.now())
        for view in order {
            if let screen = view.surface as? Screen, screen.hostedPage?.listsMoved == true, view.followsScroll || screen.holdingScreen?() != nil { screen.wakeForReading() }
            view.advanceScrolling()
        }
        followText()
        LoomView.updateWaiting()
        for view in order where view.followsScroll && (view.surface as? Screen)?.hostedPage?.advanceSlots(at: time) == true { view.mountMedia(collecting: true) }
        LoomView.updateWaiting()
        for view in order where view.runtime.hasPagers && !view.subviews.isEmpty {
            guard let page = view.surface as? Screen, !page.drawsRustPage else { continue }
            view.advanceScrolling()
        }
        follow(active: Screen.isWindowActive())
        if let p = pointerBesideMenu, !LoomMenuPresenter.isShown {
            pointerBesideMenu = nil
            screen.hoverAfterScroll(p)
        }
        var placed: [Placed] = []
        screen.isShielded = isExcluded
        (inPlace, picturePass) = ([:], NSObject())
        screen.painter.below = window.coveredHeight
        let viewport = CGRect(origin: .zero, size: size)
        pageClock = input.reducesMotion || !screen.drawsRustPage ? 0 : LoomHostMotion.pageClock
        tracks.removeAll(keepingCapacity: true)
        collect(window.root, at: .zero, clip: viewport, opacity: 1, into: &placed)
        let carries = pageClock != 0 && !tracks.isEmpty && !placed.indices.contains(where: { index in
            guard let pane = placed[index].pane, (pane as? PaintedPane)?.picture == nil else { return false }
            return tracks.contains { $0.end > index && ($0.first <= index || placed[$0.first..<$0.end].contains { $0.host?.coversPanes == true }) }
        }) && tracks.allSatisfy { track in
            var request = track
            (request.views, request.tracks) = (placed.count, tracks.count)
            return loom_host_redraw_window(RenderWindows.current.id, request, 0)
        }
        if !tracks.isEmpty && !carries {
            (pageClock, placed, inPlace, tracks) = (0, [], [:], [])
            collect(window.root, at: .zero, clip: viewport, opacity: 1, into: &placed)
        }
        let all = placed.contains { $0.mask != nil } ? placed.flatMap(\.all) : placed
        screen.holdsViews = all.contains { $0.id != Self.id(window.root) }
        place(all, scale: CGFloat(scale))
        let before = hosted
        (hosted, order) = ([:], [])
        (screen.raised, screen.lifted, screen.wordLayers) = ([:], [:], [:])
        var raising: [ObjectIdentifier: Set<RaisedPlane>] = [:]
        for item in all where item.presented == nil { if let plane = item.raises, let view = item.document { raising[ObjectIdentifier(view), default: []].insert(plane) } }
        let lifting = Set(all.compactMap { item in item.lifts ? item.document.map(ObjectIdentifier.init) : nil })
        var drawn: [String: Picture] = [:]
        var nextRecords: [String: (LayerFields, Value)] = [:], nextSlots: [String: Value] = [:]
        painted = [:]
        func paint(_ item: Placed) -> CGRect? {
            guard let shown = item.picture else { return nil }
            let id = item.id, picture = pictures[id]?.next(shown.image, item.fade) ?? Picture()
            let follows = item.fade == nil && item.blend == nil && item.document == nil && item.turn == 0
            picture.show(shown.image, following: follows ? item.layer : nil, moves: item.cuts.isEmpty && item.clips.isEmpty && item.scale == CGSize(width: 1, height: 1))
            drawn[id] = picture
            if let leaving = picture.leaving { drawn[Self.leaving(id)] = leaving }
            return shown.frame
        }
        let reachable = LoomHostView.reachableRoots(in: window.root)
        func show(_ view: LoomView, as id: String) -> Screen? {
            view.updateIfPending()
            guard view.paintsDocument, let surface = view.surface as? Screen else { return nil }
            if surface.isReached == nil { surface.isReached = { [weak view] point in view?.isReached(at: point) != false } }
            (surface.routesKeys, surface.routesShortcutKeys, surface.passesThroughNonInteractive) = (view.routesKeys, view.routesShortcutKeys, view.passesThroughNonInteractive)
            surface.isAccessibilityHidden = view.hidesElementsFromAccessibility || reachable.map { roots in !roots.contains { view.isDescendant(of: $0) } } == true
            if surface.viewSpeech == nil { surface.viewSpeech = { [weak view] in (view?.accessibilityRole(), view?.accessibilityLabel()) } }
            (surface.isSecret, surface.slid) = (view.isInSecureTextField, Self.slid(view))
            hosted[id] = surface
            let planes = raising[ObjectIdentifier(view)]
            surface.painter.holdRaised(planes != nil, over: planes ?? [])
            surface.painter.holdsContent = lifting.contains(ObjectIdentifier(view))
            surface.inLayers = [:]
            let layers = inPlace[ObjectIdentifier(view)] ?? []
            for (element, _, parts) in layers {
                let name = Painter.source(element), key = id + ".layer." + name
                if let part = parts.first, let child = part.document, parts.count == 1, part.fills(element.frame.size) { surface.inLayers[name] = show(child, as: part.id); continue }
                guard let slot = before[key] ?? (try? Screen(document: screen.runtime.document, title: "", size: element.frame.size, state: [:])) else { continue }
                if before[key] == nil { (slot.embedded, slot.images.host, slot.paintsBackground, slot.passesThroughNonInteractive, slot.holdsViews) = (screen.embedded, screen.images.host, false, true, true) }
                let views = Value.list(parts.map(record))
                slot.updateLayers(views, replacing: before[key] == nil ? nil : slots[key])
                nextSlots[key] = views
                (surface.inLayers[name], hosted[key]) = (slot, slot)
            }
            order.append(view)
            surface.handsOverFocus = { [weak self] screen, back in self?.handOverFocus(from: screen, back: back) == true }
            return surface
        }
        func record(_ item: Placed) -> Value {
            func number(_ value: CGFloat) -> Value { .double(Double(value)) }
            let id = item.id
            if let mask = item.mask {
                let middle = CGPoint(x: size.width / 2, y: size.height / 2), moved = item.turned(middle)
                let fade = mask.fade.map { $0.map { Value.double((Double(mask.frame.minY) + $0 * Double(mask.frame.height)) / Double(size.height)) } }
                return .record(["id": .string(id), "members": .list(item.members.map(record)), "turn": .double(item.turn), "shiftX": number(item.shift.x + moved.x - middle.x), "shiftY": number(item.shift.y + moved.y - middle.y), "maskInvert": .bool(mask.isInverted), "maskCurve": .string(mask.isContinuous ? "continuous" : "circular"), "maskRadius": number(mask.radius), "maskWidth": number(mask.frame.width),
                                "maskHeight": number(mask.frame.height), "maskX": number(mask.frame.midX - size.width / 2), "maskY": number(mask.frame.midY - size.height / 2), "fade": fade.map(Value.list) ?? .null, "maskPath": mask.path.map { .string($0.data) } ?? .null])
            }
            var hosts = false, raises = false, pictureFrame = paint(item) ?? .zero
            if let picture = (item.pane as? PaintedPane)?.picture { (painted[id], pictureFrame) = (picture, CGRect(origin: .zero, size: item.whole.size)) }
            let blink = item.host?.blink
            if item.dust != nil || blink != nil {
                screen.wordLayers[id] = (item.dust, blink.flatMap { time in Ink(item.fill).map { ($0.packed, time) } })
                raises = true
            } else if item.raises != nil || item.lifts {
                if let view = item.document, view.paintsDocument, let surface = view.surface as? Screen {
                    if let plane = item.raises { screen.raised[id] = RaisedLayer(screen: surface, plane: plane, presented: item.presented) } else { screen.lifted[id] = surface }
                    raises = true
                }
            } else if let view = item.document {
                hosts = show(view, as: id) != nil
            }
            let ink = blink == nil ? Ink(item.fill) ?? .clear : .clear
            let rounded = item.shape
            let own = item.ownSize, tint = item.picture?.tint.flatMap(Ink.init)
            let leaving = drawn[Self.leaving(id)] != nil, pictured = drawn[id] != nil || painted[id] != nil
            let arrival = leaving ? item.fade?.progress ?? 1 : 1
            let snapshot = LayerFields(frame: item.frame, clip: item.clip, picture: pictureFrame, ground: item.ground, scale: item.scale, own: own,
                                       mirror: item.mirror, corners: rounded, radius: item.radius, fill: ink, tint: tint, opacity: item.opacity, turn: item.turn,
                                       arrival: arrival, hosts: hosts, raises: raises, leaving: leaving, pictured: pictured, blend: item.blend, clips: item.clips, material: (item.host as? LoomMenuMaterial)?.dark, shadow: item.shadow?.look, shadowCorner: item.shadow?.corner)
            if item.pane == nil, let saved = records[id], saved.0 == snapshot {
                nextRecords[id] = saved
                return saved.1
            }
            var fields: [String: Value] = [
                "id": .string(id), "hosts": .bool(hosts), "raises": .bool(raises), "fill": .string(ink.a > 0 ? ink.text : ""), "opacity": .double(item.opacity), "turn": .double(item.turn), "radius": number(item.radius),
                "radiusTL": number(rounded.topLeading), "radiusTR": number(rounded.topTrailing), "radiusBL": number(rounded.bottomLeading), "radiusBR": number(rounded.bottomTrailing),
                "x": number(item.clip.minX), "y": number(item.clip.minY), "clipWidth": number(item.clip.width), "clipHeight": number(item.clip.height),
                "leaving": .string(leaving ? Self.leaving(id) : ""), "arrival": .double(arrival),
                "picture": .string(pictured ? id : ""), "tint": tint.map { .string($0.text) } ?? .null,
                "pictureX": number(pictureFrame.minX), "pictureY": number(pictureFrame.minY), "pictureWidth": number(pictureFrame.width), "pictureHeight": number(pictureFrame.height),
                "left": number(item.inset.x), "top": number(item.inset.y), "mirrorX": number(item.mirror.x), "mirrorY": number(item.mirror.y), "width": number(item.frame.width), "height": number(item.frame.height),
                "scaleX": number(item.scale.width), "scaleY": number(item.scale.height), "ownWidth": number(own.width), "ownHeight": number(own.height),
                "clips": .list(item.clips.map { clip in
                    .record(["x": number(clip.rect.minX), "y": number(clip.rect.minY), "width": number(clip.rect.width), "height": number(clip.rect.height),
                             "radiusTL": number(clip.corners.topLeading), "radiusTR": number(clip.corners.topTrailing), "radiusBL": number(clip.corners.bottomLeading), "radiusBR": number(clip.corners.bottomTrailing),
                             "curve": .string(clip.isContinuous ? "continuous" : "circular")])
                }),
            ]
            if let ground = item.ground, ink.a > 0 {
                let inset = item.inset(of: ground)
                fields.merge(["fill": .string(""), "ground": .string(ink.text), "groundLeft": number(inset.x), "groundTop": number(inset.y), "groundWidth": number(ground.width), "groundHeight": number(ground.height)]) { $1 }
            }
            if let material = snapshot.material { fields["material"] = .string(material ? "dark" : "light") }
            if let shadow = item.shadow {
                let scale = min(item.scale.width, item.scale.height)
                fields["shadow"] = .record(["corner": number(shadow.corner * scale), "radius": number(shadow.look.radius * scale), "opacity": .double(Double(shadow.look.opacity)), "drop": number(shadow.look.drop * scale), "inset": number(LoomMenuShadowLayer.inset * scale)])
            }
            if let blend = item.blend { fields.merge(["blend": .string(blend), "mix": .double(item.opacity), "opacity": .double(1)]) { $1 } }
            let value = Value.record(fields.merging(writing(over: item)) { field, _ in field })
            if item.pane == nil { nextRecords[id] = (snapshot, value) }
            return value
        }
        let next = Value.list(placed.map(record))
        if let page = (placed.lazy.compactMap(\.document).first ?? Self.page(in: window.root))?.surface as? Screen, page.background.a == 1 {
            if screen.themeIdentity != page.themeIdentity {
                screen.wear(page.theme)
                if screen.isLed { _ = screen.updateHostedPage(screen.size, scale: screen.scale, time: screen.clock.now) }
            }
            screen.background = page.background
        }
        (pictures, turn, records, slots) = (drawn, turn + 1, nextRecords, nextSlots)
        for (id, child) in before where hosted[id] !== child {
            screen.nested[id] = nil
            child.images.letGoUnlessDrawn()
        }
        screen.updateLayers(next, replacing: shown)
        shown = next
        resumeHandOver()
        if stirs != nil {
            _ = follow(tree: ViewTree(window.root).look)
            if LoomHostMotion.isRunning(in: window) { followTree() }
        }
        isMoving = window.isOccluded != true && LoomHostMotion.isRunning(in: window)
        if !carries, isMoving {
            stirs?()
            RenderWindows.current.redraw(61)
        }
    }

    private func place(_ all: [Placed], scale: CGFloat) {
        let before = panes
        panes = []
        func pixels(_ rect: CGRect) -> CGRect { Self.scaled(rect, CGSize(width: scale, height: scale)) }
        for index in all.indices {
            guard let pane = all[index].pane else { continue }
            panes.append(pane)
            if let native = pane as? NativePane {
                var covers = all[(index + 1)...].compactMap { $0.host?.coversPanes == true ? pixels($0.clip) : nil }
                if let menu = screen.painter.menu { covers.append(pixels(menu.frame)) }
                native.coverage = (covers, pane.isReachable)
            }
            pane.place(pixels(all[index].whole), clip: pixels(all[index].clip), in: RenderWindows.current.id)
        }
        for pane in before where !panes.contains(where: { $0 === pane }) { pane.unplace() }
    }

    func follow(active: Bool) {
        defer { isActive = active }
        if active, let presenter = LoomPresentedWindow.presenter, !isActive || !presenter.hasKeyWindow { presenter.becameKey(window) }
        if !active, isActive { screen.top.markedKeys.removeAll() }
        if active, !isActive, let pane = window.focusTarget as? PlacedPane, pane.isReachable { pane.takeFocus(step: 0) }
    }

    private var pendingHandOver: (own: Screen, back: Bool, turns: Int)?

    func handOverFocus(from screen: Screen, back: Bool) -> Bool {
        guard !screen.top.showsMenu, !order.contains(where: { ($0.surface as? Screen)?.showsMenu == true }) else { return false }
        let own = sequence(first: screen, next: \.parent).first { holder in order.contains { $0.surface === holder } } ?? screen
        guard walkOrder(keeping: own).count > 1 else { return false }
        guard screen.isRustTyping else { return moveFocus(from: own, back: back) }
        own.releaseKeyboard()
        pendingHandOver = (own, back, 0)
        RenderWindows.current.redraw(62)
        return true
    }

    private func resumeHandOver() {
        guard var waiting = pendingHandOver else { return }
        waiting.turns += 1
        guard waiting.turns >= 3 else { pendingHandOver = waiting; return RenderWindows.current.redraw(62) }
        pendingHandOver = nil
        if !order.contains(where: { ($0.surface as? Screen)?.holdsKeyboard == true }) { _ = moveFocus(from: waiting.own, back: waiting.back) }
    }

    private func moveFocus(from own: Screen, back: Bool) -> Bool {
        let panes = walkOrder(keeping: own)
        guard panes.count > 1, let at = panes.firstIndex(where: { $0.surface === own }) else { return false }
        let target = panes[(at + (back ? -1 : 1) + panes.count) % panes.count]
        guard let next = target.surface as? Screen else { return false }
        own.releaseKeyboard()
        return next.takeKeyboard(back: back)
    }

    private func walkOrder(keeping own: Screen?) -> [LoomView] {
        return Self.readingOrder(order.compactMap { view -> (view: LoomView, frame: CGRect, top: CGFloat)? in
            guard view.isReachable, !view.isHidden, view.superview?.isHidden == false, let pane = view.surface as? Screen, let frame = shownFrame(of: view) else { return nil }
            let first = pane.tabStop()
            guard pane === own || first != nil else { return nil }
            return (view, frame, first.map { view.convert(LoomFocusTraversal.absoluteFrame($0), to: nil).minY } ?? frame.minY)
        })
    }

    private func shownFrame(of view: LoomView) -> CGRect? {
        let line = sequence(first: view as LoomHostView, next: \.superview)
        let origin = line.reduce(CGPoint.zero) { CGPoint(x: $0.x + $1.shownFrame.minX, y: $0.y + $1.shownFrame.minY) }
        let frame = CGRect(origin: origin, size: view.shownFrame.size).intersection(CGRect(origin: .zero, size: window.root.bounds.size))
        return line.allSatisfy { $0.shownOpacity > 0 } && !frame.isEmpty ? frame : nil
    }

    static func readingOrder(_ panes: [(view: LoomView, frame: CGRect, top: CGFloat)]) -> [LoomView] {
        var columns: [(range: ClosedRange<CGFloat>, panes: [(view: LoomView, frame: CGRect, top: CGFloat)])] = []
        for pane in panes.sorted(by: { $0.frame.minX < $1.frame.minX }) {
            let own = pane.frame.minX ... pane.frame.maxX
            if let index = columns.firstIndex(where: { column in
                let shared = min(column.range.upperBound, own.upperBound) - max(column.range.lowerBound, own.lowerBound)
                return shared > min(column.range.upperBound - column.range.lowerBound, own.upperBound - own.lowerBound) / 2
            }) {
                columns[index].panes.append(pane)
                columns[index].range = min(columns[index].range.lowerBound, own.lowerBound) ... max(columns[index].range.upperBound, own.upperBound)
            } else {
                columns.append((own, [pane]))
            }
        }
        return columns.sorted { $0.range.lowerBound < $1.range.lowerBound }.flatMap { column in
            column.panes.sorted { ($0.top, $0.frame.minX) < ($1.top, $1.frame.minX) }.map(\.view)
        }
    }

    private func entersPane(back: Bool) -> Bool {
        guard keyScreen?.focused == nil, let pane = panes.first(where: { $0 === window.focusTarget && $0.isReachable }) ?? panes.first(where: \.isReachable) else { return false }
        pane.takeFocus(step: back ? -1 : 1)
        return true
    }

    private static func scaled(_ rect: CGRect, _ scale: CGSize) -> CGRect { rect.isNull ? rect : CGRect(x: rect.minX * scale.width, y: rect.minY * scale.height, width: rect.width * scale.width, height: rect.height * scale.height) }

    private func motion(_ layer: UInt64, _ property: UInt8, on id: ObjectIdentifier, frame: CGRect, clip: CGRect, range: Range<Int>) -> LoomPageTrack {
        var track = LoomPageTrack()
        (track.clock, track.layer, track.view, track.time, track.property) = (pageClock, layer, UInt64(UInt(bitPattern: id)), LoomHostMotion.latest, property)
        (track.left, track.top, track.width, track.height, track.first, track.end) = (clip.minX, clip.minY, clip.width, clip.height, range.lowerBound, range.upperBound)
        (track.shapeX, track.shapeY, track.shapeWidth, track.shapeHeight) = (frame.minX, frame.minY, frame.width, frame.height)
        return track
    }

    private func collect(_ view: LoomHostView, at origin: CGPoint, scale outer: CGSize = CGSize(width: 1, height: 1), clip: CGRect, rounding: Rounding = Rounding(), opacity: Double, into placed: inout [Placed]) {
        let eligible = pageClock != 0 && outer == CGSize(width: 1, height: 1) && !view.isHidden
        let id = ObjectIdentifier(view), drag = eligible && view.superview is LoomNavigationStage && screen.scrollingByTouch && !LoomHostMotion.isRunning ? (view.superview as? LoomNavigationStage)?.drag : nil
        let finger = drag?.active == id || drag?.previous == id
        let curves = eligible ? (view.backing as? SimpleLayer)?.windowFrames ?? [] : []
        let offer = eligible && view.hasMotion && (!curves.isEmpty || view.pose?() == nil)
            && (!view.isGrowing || view.masksToBounds && view.shownCornerRadius == 0 && !(view is LoomView))
        let (slide, fade, growth, change) = offer ? view.windowTracks : (nil, nil, nil, .zero)
        var shown = offer || !curves.isEmpty ? view.frame : view.shownFrame
        shown.size.width += max(change.width, 0)
        shown.size.height += max(change.height, 0)
        let offset = slide == nil ? .zero : view.slid ?? .zero
        if offset.x != 0 { shown.origin.x = min(max(shown.minX, clip.minX - origin.x), max(clip.minX, clip.maxX - shown.width) - origin.x) }
        if offset.y != 0 { shown.origin.y = min(max(shown.minY, clip.minY - origin.y), max(clip.minY, clip.maxY - shown.height) - origin.y) }
        if finger || (slide != nil && view.pageTrack != nil) { shown.origin.x = 0 }
        let frame = Self.scaled(shown, outer).offsetBy(dx: origin.x, dy: origin.y), first = placed.count
        defer {
            func add(_ layer: UInt64, _ property: UInt8, _ target: Double = 0, _ base: Double = 0) {
                var track = motion(layer, property, on: id, frame: frame, clip: clip, range: first..<placed.count)
                (track.target, track.base, track.gripLeft) = (target, base, frame.minX)
                if property == 0 { track.speed = view.sectionSpeed ?? 0 }
                if finger, let drag {
                    (track.active, track.full, track.rtl, track.inverted) = (drag.active == id, drag.full, LoomNavigationStage.rightToLeft, LoomSwipeInput.isInverted)
                    (track.extent, track.distance, track.speed, track.depth, track.active_x, track.previous_x) = (drag.width, drag.distance, window.router.swipeSpeed, drag.depth, drag.rest, drag.start)
                    let rest = track.active ? drag.rest : drag.previousRest
                    track.target = LoomNavigationStage.pageX(rest, width: view.frame.width, in: drag.width)
                }
                tracks.append(track)
            }
            if finger { add(0, 0) }
            for (layer, property) in curves.sorted(by: { $0.1 > $1.1 }) { add(layer, property) }
            if let growth, change.height != 0 { add(growth, 3, view.frame.height, frame.minY) }
            if let growth, change.width != 0 { add(growth, 4, view.frame.width, frame.minX) }
            if let slide, offset.x != 0 { add(slide, 0, view.frame.minX, shown.minX) }
            if let slide, offset.y != 0 { add(slide, 1, origin.y + view.frame.minY, frame.minY) }
            if let fade { add(fade, 2) }
        }
        let opacity = opacity * (fade != nil || curves.contains(where: { $0.1 == 2 }) || drag?.active == id ? 1 : view.isAppearing ? max(view.shownOpacity, 0.0019) : view.shownOpacity)
        let grown = curves.isEmpty ? view.shownScale : CGSize(width: 1, height: 1), scale = CGSize(width: outer.width * grown.width, height: outer.height * grown.height)
        guard !view.isHidden, opacity > 0 else { return }
        let content = view.shownContent.map { Self.scaled($0, scale).offsetBy(dx: frame.minX, dy: frame.minY) }, whole = content ?? frame, ground = content == nil ? nil : frame
        defer { if !curves.contains(where: { $0.1 >= 9 }), let mask = view.shownMask { Self.cover(from: first, of: &placed, with: mask, on: view, at: frame.origin, scale: scale) } }
        let document = view as? LoomView
        if document == nil { view.layoutIfNeeded() }
        let cornerRadius = curves.contains(where: { $0.1 == 6 }) ? 0 : view.shownCornerRadius, clips = view.masksToBounds
        let shape = cornerRadius > 0 ? Rounding(rect: frame, radius: cornerRadius * min(scale.width, scale.height), corners: view.maskedCorners) : rounding
        let rounding = clips ? shape : rounding
        defer { if clips, cornerRadius > 0 { Self.round(&placed[first...], by: Cut(shape)) } }
        let own = frame.intersection(clip), inPlace = document.map { putInPlace($0) } ?? []
        let lifted = document.map { Self.lifted(in: $0, besides: inPlace) } ?? []
        let standing = inPlace.union(lifted.flatMap(\.views).map(ObjectIdentifier.init)), isInFront = document?.raisesInForeground == true
        let subviews = standing.isEmpty ? view.paintedSubviews : view.paintedSubviews.filter { !standing.contains(ObjectIdentifier($0)) }
        let parts = view.paintedParts, inner = clips ? own : clip
        if !inner.isNull { for layer in parts.under { collect(layer, at: frame.origin, scale: scale, clip: inner, opacity: opacity, into: &placed) } }
        var raisedDocument: Placed?, liftedDocument: Placed?, raisedLevel: CGFloat = 1, scrollDocuments: [ObjectIdentifier: [Placed]] = [:]
        defer { raisedDocument.map { raise($0, isInFront ? [] : lifted, clip: inner, rounding: rounding, into: &placed) } }
        if !own.isNull, own.width > 0, own.height > 0 {
            if view.preventsCapture { screen.isShielded = true }
            let shown = document != nil && cornerRadius == 0 ? inner : own
            let corners = shape.shared(with: shown), radius = corners.isEmpty ? 0 : shape.radius, picture = view.paintedPicture.map { (image: $0.image, frame: Self.scaled($0.frame, scale).offsetBy(dx: frame.minX - whole.minX, dy: frame.minY - whole.minY), tint: $0.tint) }
            if let raised = document, raised.contentLayer.zPosition > 0 {
                placed.append(Placed(id: Self.id(raised.contentLayer), fill: view.shownColor, document: nil, picture: picture, fade: view.contentsFade, frame: whole, ground: ground, scale: scale, clip: shown, radius: radius, corners: corners, opacity: opacity))
                raisedDocument = Placed(id: Self.id(view), fill: .clear, document: raised, frame: whole, scale: scale, clip: shown, radius: radius, corners: corners, opacity: opacity)
            } else {
                placed.append(Placed(id: Self.id(view), fill: view.shownColor, document: document, picture: picture, fade: view.contentsFade, pane: view as? PlacedPane, host: view, frame: whole, ground: ground, scale: scale, clip: shown, radius: radius, corners: corners, opacity: opacity))
                if let document, !isInFront, !lifted.isEmpty || subviews.contains(where: { !$0.isHidden }) {
                    raisedDocument = Placed(id: Self.id(view) + ".raised", fill: .clear, document: document, frame: whole, scale: scale, clip: shown, radius: radius, corners: corners, opacity: opacity, raises: .view)
                    for raise in document.scrollRaises {
                        guard let last = subviews.last(where: { raise.views.contains(ObjectIdentifier($0)) && !Self.isSunk($0) }) else { continue }
                        let scroll = raise.scroll
                        scrollDocuments[ObjectIdentifier(last), default: []].append(Placed(id: Self.id(view) + ".over\(UInt(bitPattern: scroll))", fill: .clear, document: document, frame: whole, scale: scale, clip: shown, radius: radius, corners: corners, opacity: opacity, raises: .scroll(scroll)))
                    }
                    if subviews.contains(where: { !$0.isHidden && Self.isSunk($0) }) {
                        liftedDocument = Placed(id: Self.id(view) + ".lifted", fill: .clear, document: document, frame: whole, scale: scale, clip: shown, radius: radius, corners: corners, opacity: opacity, lifts: true)
                    }
                }
            }
        }
        if !clips, cornerRadius > 0 {
            let outline = Cut(shape).outline
            for index in first ..< placed.count { placed[index].cut(by: outline) }
            raisedDocument?.cut(by: outline)
            liftedDocument?.cut(by: outline)
            for (view, parts) in scrollDocuments { for index in parts.indices { scrollDocuments[view]?[index].cut(by: outline) } }
        }
        let inside = placed.count
        guard !inner.isNull else { return }
        defer { if content != nil, let cut = view.shownCut { Self.cover(from: inside, of: &placed, with: cut, on: view, isCut: true, at: frame.origin, scale: scale) } }
        var owner = document
        if let host = view as? LoomPresentationHost, let (document, element) = host.presented, scale.width > 0, scale.height > 0, inner.width > 0, inner.height > 0 {
            let origin = CGPoint(x: (whole.minX - inner.minX) / scale.width, y: (whole.minY - inner.minY) / scale.height)
            let corners = shape.shared(with: inner), radius = corners.isEmpty ? 0 : shape.radius
            func layer(_ isForeground: Bool) -> Placed {
                let presented = RaisedLayer.Presented(element: element, origin: origin, isForeground: isForeground, takes: { [weak host] in host?.takesForeground(at: $0) == true })
                return Placed(id: Self.id(view) + (isForeground ? ".foreground" : ".presented"), fill: .clear, document: document, frame: inner, scale: scale, clip: inner, radius: radius, corners: corners, opacity: opacity, raises: .view, presented: presented)
            }
            owner = document
            (document.surface as? Screen)?.inLayers = [:]
            placed.append(layer(false))
            if document.runtime.document.uses(.aboveNatives) { raisedDocument = layer(true) }
        }
        if let document = raisedDocument?.document, raisedDocument?.presented == nil { raisedLevel = document.contentLayer.zPosition }
        if let container = view as? LoomNativeContainerView { return collect(contentOf: container, in: whole, scale: scale, clip: inner, rounding: rounding, opacity: opacity, into: &placed) }
        if let document, scale.width > 0, scale.height > 0 {
            let near = inner.offsetBy(dx: -whole.minX, dy: -whole.minY)
            let visible = CGRect(x: near.minX / scale.width, y: near.minY / scale.height, width: near.width / scale.width, height: near.height / scale.height)
            for layer in document.contextPaintLayers(visible: visible) { collect(layer, at: whole.origin, scale: scale, clip: inner, opacity: opacity, into: &placed) }
        }
        if let view = view as? LoomLayerView { collect(view.hosted, at: whole.origin, scale: CGSize(width: scale.width * view.contentScale.width, height: scale.height * view.contentScale.height), clip: inner, opacity: opacity, into: &placed) }
        for part in parts.over {
            if let lifted = liftedDocument, part.zPosition >= 0 {
                placed.append(lifted)
                liftedDocument = nil
            }
            guard case let .view(child) = part else {
                if case let .layer(layer) = part { collect(layer, at: frame.origin, scale: scale, clip: inner, opacity: opacity, into: &placed) }
                continue
            }
            guard !standing.contains(ObjectIdentifier(child)) else { continue }
            if let raised = raisedDocument, (child.layer?.zPosition ?? 0) > raisedLevel {
                raise(raised, lifted, clip: inner, rounding: rounding, into: &placed)
                raisedDocument = nil
            }
            collectTurned(child, of: owner, at: whole.origin, scale: scale, clip: inner, rounding: rounding, opacity: opacity, into: &placed)
            scrollDocuments[ObjectIdentifier(child)].map { placed.append(contentsOf: $0) }
        }
        liftedDocument.map { placed.append($0) }
    }

    private static func lifted(in document: LoomView, besides inPlace: Set<ObjectIdentifier>) -> [(part: Int, views: [LoomHostView])] {
        guard document.paintsDocument, document.surface is Screen, document.contentLayer.zPosition <= 0 || document.raisesInForeground else { return [] }
        return document.viewsInRaisedParts.reduce(into: []) { lifted, next in
            guard next.view.superview === document, !inPlace.contains(ObjectIdentifier(next.view)), !isSunk(next.view) else { return }
            if lifted.last?.part != next.part { lifted.append((next.part, [])) }
            lifted[lifted.count - 1].views.append(next.view)
        }
    }

    private func raise(_ raised: Placed, _ lifted: [(part: Int, views: [LoomHostView])], clip: CGRect, rounding: Rounding = Rounding(), into placed: inout [Placed]) {
        placed.append(raised)
        guard raised.raises == .view, raised.presented == nil else { return }
        for (part, views) in lifted {
            for view in views { collectTurned(view, at: raised.frame.origin, scale: raised.scale, clip: clip, rounding: rounding, opacity: raised.opacity, into: &placed) }
            var over = raised
            (over.id, over.raises) = (raised.id + ".over\(UInt(bitPattern: part))", .over(part))
            placed.append(over)
        }
    }

    private func putInPlace(_ document: LoomView) -> Set<ObjectIdentifier> {
        guard document.paintsDocument, document.surface is Screen else { return [] }
        if let known = inPlace[ObjectIdentifier(document)] { return Set(known.map(\.view)) }
        let outside = tracks.count
        var standing: [(element: Element, view: ObjectIdentifier, parts: [Placed])] = []
        for (element, view, visible) in document.hostedLayersInPlace where !view.isHidden && view.shownMask == nil && !Self.isSunk(view) {
            let placed: [Placed] = view.parts(in: visible) { collect(view.hosted, at: .zero, clip: visible, opacity: 1, into: &$0) }
            var parts: [Placed] = []
            guard element.kind == .media, !placed.isEmpty, !placed.contains(where: { $0.mask != nil || $0.dust != nil || $0.document?.masksToBounds == false || placed.count > 1 && !CGRect(origin: .zero, size: element.frame.size).insetBy(dx: -0.001, dy: -0.001).contains($0.clip) }) else { continue }
            guard placed.allSatisfy({ $0.appendInPlace(to: &parts) }) else { continue }
            standing.append((element, ObjectIdentifier(view), parts))
        }
        if tracks.count > outside { pageClock = 0 }
        inPlace[ObjectIdentifier(document)] = standing
        return Set(standing.map(\.view))
    }

    private static func slid(_ view: LoomHostView) -> CGPoint {
        sequence(first: view, next: \.superview).reduce(into: CGPoint.zero) { sum, view in
            guard let slid = view.slid ?? view.comingSlide else { return }
            sum = CGPoint(x: sum.x + slid.x, y: sum.y + slid.y)
        }
    }

    static func isSunk(_ view: LoomHostView) -> Bool {
        (view.layer?.zPosition ?? 0) < 0 || ((view as? LoomLayerView)?.hosted.zPosition ?? 0) < 0
    }

    private static func cover(from first: Int, of placed: inout [Placed], with mask: LoomShownMask, on owner: AnyObject, isCut: Bool = false, at origin: CGPoint, scale: CGSize) {
        guard placed.count > first else { return }
        var mask = mask
        mask.frame = scaled(mask.frame, scale).offsetBy(dx: origin.x, dy: origin.y)
        mask.path = mask.path?.mapped { CGPoint(x: $0.x * scale.width + origin.x, y: $0.y * scale.height + origin.y) }
        mask.radius *= min(scale.width, scale.height)
        let members = placed[first...].flatMap { $0.pruned(to: deepestMask - 1) }
        placed.removeSubrange(first...)
        placed.append(Placed(id: id(owner) + (isCut ? ".cut" : ".masked"), fill: .clear, document: nil, frame: mask.frame, clip: mask.frame, radius: 0, opacity: 1, mask: mask, members: members, isCut: isCut))
    }

    private static func mirrored(_ rect: CGRect, in container: CGRect, _ side: CGPoint) -> CGRect {
        CGRect(x: side.x < 0 ? container.minX + (container.maxX - rect.maxX) : rect.minX, y: side.y < 0 ? container.minY + (container.maxY - rect.maxY) : rect.minY, width: rect.width, height: rect.height)
    }

    private static func round(_ placed: inout ArraySlice<Placed>, by cut: Cut) {
        let outline = cut.outline
        for index in placed.indices { placed[index].cut(by: outline) }
    }

    private static func mirrored(_ clip: LoomRoundedClip, in container: CGRect, _ side: CGPoint) -> LoomRoundedClip {
        var corners = clip.corners
        if side.x < 0 { corners = LoomCornerGeometry(topLeading: corners.topTrailing, topTrailing: corners.topLeading, bottomLeading: corners.bottomTrailing, bottomTrailing: corners.bottomLeading) }
        if side.y < 0 { corners = LoomCornerGeometry(topLeading: corners.bottomLeading, topTrailing: corners.bottomTrailing, bottomLeading: corners.topLeading, bottomTrailing: corners.topTrailing) }
        return LoomRoundedClip(mirrored(clip.rect, in: container, side), corners: corners, isContinuous: clip.isContinuous)
    }

    private func collect(contentOf container: LoomNativeContainerView, in frame: CGRect, scale: CGSize, clip: CGRect, rounding: Rounding, opacity: Double, into placed: inout [Placed]) {
        let first = placed.count, side = container.mirror, clip = Self.mirrored(clip, in: frame, side)
        for child in container.paintedSubviews { collectTurned(child, at: frame.origin, scale: scale, clip: clip, opacity: opacity, into: &placed) }
        for index in first ..< placed.count { placed[index].settle(in: frame, mirror: side, radius: rounding.radius, corners: rounding.shared(with: frame)) }
    }

    private static func corners(_ shown: CACornerMask, before turn: LoomViewTurn) -> CACornerMask {
        let places: [(name: CACornerMask, x: CGFloat, y: CGFloat)] = [(.layerMinXMinYCorner, -1, -1), (.layerMaxXMinYCorner, 1, -1), (.layerMinXMaxYCorner, -1, 1), (.layerMaxXMaxYCorner, 1, 1)]
        return places.reduce(into: []) { own, corner in
            let place = turn.apply(CGPoint(x: corner.x, y: corner.y), around: .zero)
            if places.contains(where: { shown.contains($0.name) && $0.x * place.x > 0 && $0.y * place.y > 0 }) { own.insert(corner.name) }
        }
    }

    private func collectTurned(_ view: LoomHostView, of document: LoomView? = nil, at origin: CGPoint, scale: CGSize, clip: CGRect, rounding: Rounding = Rounding(), opacity: Double, into placed: inout [Placed]) {
        let first = placed.count, clips = view.shownClips
        defer {
            for clip in clips.rounded.map({ $0.placed(at: origin, scale: scale) }) {
                for index in first ..< placed.count { placed[index].cut(by: clip) }
            }
            if let element = document?.element(mounting: view), element.kind == .media, placed[first...].contains(where: \.drawsContent) {
                let slot = element.renderObject as? PictureSlot ?? PictureSlot()
                (slot.pass, slot.host, element.renderObject) = (picturePass, view, slot)
            }
        }
        let clip = clips.viewport.map { clip.intersection(Self.scaled($0, scale).offsetBy(dx: origin.x, dy: origin.y)) } ?? clip
        guard !clip.isNull else { return }
        guard let turn = view.centerTurn else { return collect(view, at: origin, scale: scale, clip: clip, rounding: rounding, opacity: opacity, into: &placed) }
        let frame = Self.scaled(view.shownFrame, scale).offsetBy(dx: origin.x, dy: origin.y), center = CGPoint(x: frame.midX, y: frame.midY)
        collect(view, at: origin, scale: scale, clip: turn.undo(clip, around: center), rounding: Rounding(rect: turn.undo(rounding.rect, around: center), radius: rounding.radius, corners: Self.corners(rounding.corners, before: turn)), opacity: opacity, into: &placed)
        for index in first ..< placed.count { placed[index].rotate(by: turn, around: center) }
    }

    private static let resizePause = 0.25
    private static let turningPause = 1.0
    private var arranged = false, followsTree = false, isMoving = false, toldTree: [Int]?, toldGuards = false
    var stirs: (() -> Void)?
    private weak var host: LoomRenderWindow?
    private var ignoresMouse = false
    private var turning: (full: Bool, until: Double)?

    private static func page(in view: LoomHostView) -> LoomView? { view as? LoomView ?? view.subviews.lazy.compactMap { page(in: $0) }.first }

    private func opened() {
        guard let window = window as? LoomPresentedWindow else { return }
        if window.isShownFullScreen { turn(fullScreen: true) } else if host?.isFullScreen == true { window.turned(fullScreen: true) }
        if let host, host.id != 0 { host.perform { host.retitle(window.title) } }
    }

    private func followPresses() {
        guard let window = window as? LoomPresentedWindow, window.ignoresMouseEvents != ignoresMouse else { return }
        ignoresMouse = window.ignoresMouseEvents
        loom_host_takes_mouse(!ignoresMouse)
    }

    public func turn(fullScreen: Bool) {
        guard let host else { return }
        turning = (fullScreen, LoomHostClock.now + Self.turningPause)
        host.setFullScreen(fullScreen)
    }

    public func moved(fullScreen full: Bool) {
        guard arranged else { return }
        if let turning, turning.full != full, LoomHostClock.now < turning.until { return }
        turning = nil
        (window as? LoomPresentedWindow)?.turned(fullScreen: full)
    }

    private var isExcluded: Bool { window.captureExclusion != nil }
    private var resizeEnd: DispatchWorkItem?
    private var isHeld = false
    private var lateEnd = LoomPresentedWindow.ResizeEnd.given

    public func awaitsPictures() -> Bool {
        let current = loaded.values.filter { $0.turn == turn || $0.isShown }
        guard current.contains(where: \.isLate) else { return false }
        while current.contains(where: \.isOwed) { _ = RunLoop.main.run(mode: .default, before: Date().addingTimeInterval(0.02)) }
        return true
    }

    func picture(_ name: String, _ size: CGSize, mode: String, of view: LoomView, as number: UInt64) -> HostPicture? {
        guard let entry = load(name, size, mode: mode, of: view, as: number), let shown = entry.take() else { return nil }
        var picture = HostPicture(id: shown.id, scale: shown.scale)
        (picture.animated, picture.source) = (entry.animated, entry.identity)
        return picture
    }

    func loads(_ name: String, _ size: CGSize, mode: String, of view: LoomView, as number: UInt64) -> HostPicture? {
        load(name, size, mode: mode, of: view, as: number).map { entry in
            var picture = HostPicture(id: entry.waiting == nil ? 0 : entry.wait())
            picture.source = entry.identity
            return picture
        }
    }

    static func release(_ number: UInt64) { stages.live.forEach { $0.loaded[number] = nil } }

    static func sign(_ image: inout LoomPageImage, as number: UInt64) {
        guard let entry = stages.live.lazy.compactMap({ $0.loaded[number] }).first else { return }
        (image.source, image.waiting) = (entry.identity, entry.picture == nil ? entry.wait() : 0)
        if entry.waiting == nil && entry.picture == nil { image.miss = UInt8(LoomPictureFailed.rawValue) }
    }

    private func load(_ name: String, _ size: CGSize, mode: String, of view: LoomView, as number: UInt64) -> Loaded? {
        guard let source = view.images else { return nil }
        if let known = loaded[number], known.source === source { known.turn = turn; return known }
        let scale = window.backingScaleFactor
        let options = source.appliesTransforms(name) ? LoomImageOptions(contentMode: mode) : LoomImageOptions()
        let entry = Loaded(source, name, source.contentIdentity(name), scale: scale)
        (entry.turn, loaded[number]) = (turn, entry)
        entry.request = source.loadImage(name, size: size, scale: scale, options: options) { [weak entry] image, animated in
            let show: () -> Void = { entry?.show(image, animated: animated) }
            if Thread.isMainThread { show() } else { DispatchQueue.main.async(execute: show) }
        }
        entry.isRequesting = false
        return entry
    }

    private static func leaving(_ id: String) -> String { id + ".leaving" }

    private static func id(_ object: AnyObject) -> String { "view\(UInt(bitPattern: ObjectIdentifier(object)))" }

    private func collect(_ layer: SimpleLayer, at origin: CGPoint, scale outer: CGSize = CGSize(width: 1, height: 1), clip: CGRect, cuts: [Cut] = [], opacity: Double, into placed: inout [Placed]) {
        let blend = layer.compositingFilter.flatMap { $0.hasPrefix("plus") || $0.hasSuffix("BlendMode") ? $0 : nil }
        let shadow = layer as? LoomMenuShadowLayer, mask = layer.shownTurn == 0 && blend == nil ? shadow?.hole ?? layer.shownMask : nil
        if mask == nil, layer.needsFlattening || blend != nil && (layer.sublayers?.isEmpty == false || layer.paintedBorder != nil) {
            guard !layer.isHidden, outer.width > 0, outer.height > 0 else { return }
            let visible = Self.scaled(clip.offsetBy(dx: -origin.x, dy: -origin.y), CGSize(width: 1 / outer.width, height: 1 / outer.height))
            guard let flat = layer.flattened(scale: SimpleLayer.screenScale, visible: visible) else { return }
            let frame = Self.scaled(flat.frame, outer).offsetBy(dx: origin.x, dy: origin.y), shown = frame.intersection(clip)
            guard !shown.isNull, shown.width > 0, shown.height > 0 else { return }
            let picture = (image: flat.image, frame: CGRect(origin: .zero, size: frame.size), tint: LoomColor?.none)
            placed.append(Placed(id: Self.id(layer), fill: .clear, document: nil, picture: picture, frame: frame, clip: shown, radius: 0, opacity: opacity, blend: blend))
            return
        }
        let motionTracks = pageClock != 0 && outer == CGSize(width: 1, height: 1) && (mask == nil || shadow != nil && layer.shownMask == nil) && blend == nil ? layer.windowRuns : []
        let frame = Self.scaled(motionTracks.isEmpty ? layer.shownFrame : layer.frame, outer).offsetBy(dx: origin.x, dy: origin.y)
        let opacity = opacity * (motionTracks.contains { $0.1 == 2 } ? 1 : layer.shownOpacity)
        guard !layer.isHidden, opacity > 1.0 / 510 else { return }
        let scale = motionTracks.isEmpty ? CGSize(width: outer.width * layer.shownScale.width, height: outer.height * layer.shownScale.height) : outer, dust = (layer as? LoomDustLayer).flatMap { $0.words.isEmpty ? nil : $0 }, picture = dust != nil ? nil : layer.paintedPicture.map { (image: $0.image, frame: Self.scaled($0.frame, scale), tint: $0.tint) }
        let first = placed.count
        defer {
            if let mask { Self.cover(from: first, of: &placed, with: mask, on: layer, at: frame.origin, scale: scale) }
            for (id, kind) in motionTracks.sorted(by: { $0.1 > $1.1 }) {
                tracks.append(motion(id, kind, on: ObjectIdentifier(layer), frame: frame, clip: clip, range: first..<placed.count))
            }
        }
        let cutsInside = layer.masksToBounds || layer.maskCorners != nil, own = frame.intersection(clip)
        let shapes = layer.cutCorners.map { cuts + [Cut(rect: frame, corners: $0, scale: min(scale.width, scale.height))] } ?? cuts
        let shown = cutsInside || picture.map { CGRect(origin: .zero, size: frame.size).insetBy(dx: -0.01, dy: -0.01).contains($0.frame) } != false ? own : clip
        if !shown.isNull, shown.width > 0, shown.height > 0, picture != nil || dust != nil || shadow != nil || (layer.paintedFill?.alpha ?? 0) > 0 {
            placed.append(Placed(id: Self.id(layer), fill: layer.paintedFill ?? .clear, document: nil, picture: picture, fade: layer.contentsFade, frame: frame, scale: shadow == nil ? CGSize(width: 1, height: 1) : scale, clip: shown, radius: 0, own: Cut.corners(of: shapes, at: shown), opacity: opacity,
                                 turn: layer.shownTurn, blend: blend, dust: dust, shadow: shadow, layer: picture?.image === layer.picture ? layer : nil))
            if layer.edgeAntialiasingMask.isEmpty, layer.shownTurn == 0 { placed[placed.count - 1].takeWholePixels(SimpleLayer.screenScale) }
        }
        if !cutsInside, shown == own, layer.shownTurn == 0, layer.cutCorners != nil, let cut = shapes.last { Self.round(&placed[first...], by: cut) }
        let inner = cutsInside ? own : clip, inside = placed.count
        guard !inner.isNull else { return }
        if let host = (layer as? LoomLayerHostRootLayer)?.host {
            let content = Self.scaled(layer.shownContent ?? .zero, scale)
            collect(host.view, at: CGPoint(x: frame.minX + content.minX, y: frame.minY + content.minY), scale: scale, clip: inner, opacity: opacity, into: &placed)
        }
        if let front = (layer as? LoomPlaneLayer)?.host?.view, front.runtime.document.uses(.aboveNatives) {
            let raised = Placed(id: Self.id(front) + ".raised", fill: .clear, document: front, frame: Self.scaled(front.bounds, scale).offsetBy(dx: frame.minX, dy: frame.minY), scale: scale, clip: inner, radius: 0, opacity: opacity, raises: .view)
            raise(raised, Self.lifted(in: front, besides: putInPlace(front)), clip: inner, into: &placed)
        }
        for child in layer.paintedSublayers { collect(child, at: frame.origin, scale: scale, clip: inner, cuts: cutsInside ? shapes : cuts, opacity: opacity, into: &placed) }
        if cutsInside, layer.shownTurn == 0, let cut = shapes.last, layer.cutCorners != nil { Self.round(&placed[first...], by: cut) }
        if let cut = layer.shownCut { Self.cover(from: inside, of: &placed, with: cut, on: layer, isCut: true, at: frame.origin, scale: scale) }
        if !own.isNull, own.width > 0, own.height > 0, let border = layer.paintedBorder {
            let ring = (image: border.image, frame: Self.scaled(border.frame, scale), tint: LoomColor?.none)
            if pageClock != 0, outer == CGSize(width: 1, height: 1), let (id, kind) = layer.windowFrames.first, kind == 6,
               let color = layer.borderColor.flatMap(Ink.init) {
                var track = motion(id, kind, on: ObjectIdentifier(layer), frame: frame, clip: clip, range: placed.count..<(placed.count + 1))
                (track.strokeWidth, track.stroke) = (layer.borderWidth, color.packed)
                tracks.append(track)
            }
            placed.append(Placed(id: Self.id(layer) + "-border", fill: .clear, document: nil, picture: ring, frame: frame, clip: own, radius: 0, opacity: opacity, turn: layer.shownTurn))
        }
    }

    public var embeddedScreens: [Screen] { order.compactMap { $0.surface as? Screen } }

    public func holder(of id: String) -> Screen? { embeddedScreens.last { $0.hasElement(id) } }

    public func view(of screen: Screen) -> LoomView? {
        sequence(first: screen, next: \.enclosing).lazy.compactMap { screen in self.order.last { $0.surface as? Screen === screen } }.first
    }

    public func pointerEvent(at p: CGPoint, like event: LoomInputEvent?) -> LoomInputEvent {
        let made = Input(.primaryDown, in: window, at: p)
        if let event { made.timestamp = event.timestamp }
        return made
    }

    public func isOccluded(_: LoomViewWindow) -> Bool? { host.flatMap { $0.isOccluded ? true : nil } }
    public func perform(in _: LoomViewWindow, _ work: () -> Void) { if let host { host.perform(work) } else { work() } }
    public func visibleScreenFrame(of _: LoomViewWindow) -> CGRect? { host?.visibleScreenFrame }
    public func isFullScreen(_: LoomViewWindow) -> Bool? { host?.isFullScreen }
    public func isOpen(_: LoomViewWindow) -> Bool { host != nil }
    public func hasSheetOrMenu(_: LoomViewWindow) -> Bool { screen.top.showsMenu }

    public func titleChanged(of window: LoomViewWindow) {
        screen.title = window.title
        if let host, host.screen === screen { host.perform { host.retitle(window.title) } }
    }

    public func setCaptureExclusion(_ rect: CGRect?, of _: LoomViewWindow) -> Bool {
        if screen.isShielded != isExcluded {
            if isExcluded {
                screen.isShielded = true
                if let host { host.whenOpen { host.shield(true) } }
                (host ?? RenderWindows.current).signal()
            }
            LoomHostMotion.requestFrame(in: window, reason: 63)
            stirIfMoved()
        }
        #if os(Windows)
        return true
        #else
        return !isExcluded
        #endif
    }

    public func changesModifiers(to modifiers: UInt32) {
        let event = Input(.modifiersChanged, in: window, at: window.mouseLocationOutsideOfEventStream)
        event.eventModifiers = Screen.flags(modifiers & ~16)
        _ = window.send(event)
    }

    public private(set) var askedDocument = false

    public func takesKey(_ name: String, modifiers: UInt32, physical: UInt32 = 0) -> Bool {
        askedDocument = false
        moves += modifiers & 14 == 0 ? 0 : 1
        guard !screen.showsMenu else { return false }
        if name == "tab", modifiers & 14 == 0, !isTyping, !screen.editing, entersPane(back: modifiers & 1 != 0) { return true }
        guard let event = offeredKey ?? key(.keyDown, name, modifiers: modifiers, physical: physical) else { return false }
        if !holdsText { window.applyResponder(for: event) }
        let target = window.focusTarget, before = selectedText(in: editor(window.focusedTextInput))
        defer { if window.focusTarget === target { offerSelection(in: editor(window.focusedTextInput), unless: before) } }
        let page = ((target as? LoomViewInput)?.view as? LoomView ?? target as? LoomView)?.surface as? Screen ?? screen
        let taken = page.documentTakes(name, typedInto: nil, modifiers: modifiers) { self.window.send(event) }
        askedDocument = taken == false
        return taken == true
    }

    public func passesKey(_ name: String, modifiers: UInt32) -> Bool {
        guard window.modalViews == nil, screen.keyTurn & 80 == 0, screen.keyboardChild != nil || name == "c" && screen.copyingScreen != nil else { return false }
        if !screen.editing, screen.takes(name, modifiers: modifiers) { return true }
        screen.key(name, modifiers: modifiers)
        return true
    }

    public var keyOwner: AnyObject? { LoomMenuPresenter.front ?? screen.openMenu?.panel ?? window.router.front?.owner }

    public var takesBackAsEscape: Bool { screen.showsMenu || LoomMenuPresenter.isShown || window.router.hasKey(53, atLeast: .modal) }

    public func goBack() -> Bool {
        let event = Input(.keyDown, in: window, at: window.mouseLocationOutsideOfEventStream)
        event.keyCode = LoomKeyNames.pointerBack
        return window.send(event)
    }

    private func key(_ kind: LoomEventKind, _ name: String, modifiers: UInt32, physical: UInt32) -> Input? {
        let typed = Unicode.Scalar(physical).flatMap { LoomKeyNames.code(of: String($0)) } ?? LoomKeyNames.otherLetter
        guard let code = LoomKeyNames.code(of: name == "+" ? "=" : name == "_" ? "-" : name) ?? (name.count == 1 && name.first?.isWhitespace == false ? typed : nil) else { return nil }
        let event = Input(kind, in: window, at: window.mouseLocationOutsideOfEventStream)
        event.keyCode = code
        if name.count == 1 { event.characters = modifiers & 1 != 0 ? name.uppercased() : name }
        event.isARepeat = modifiers & 32 != 0
        event.eventModifiers = Screen.flags(name == "tab" ? modifiers & ~16 : modifiers)
        return event
    }

    private var offersInput: Bool { window.focusTarget is LoomView && !isTyping && RenderWindows.current.screen === screen && !screen.showsMenu }

    public func offersKey(_ name: String, modifiers: UInt32, physical: UInt32 = 0) -> Bool {
        guard modifiers & 30 == 0, offersInput, let event = key(.keyDown, name, modifiers: modifiers, physical: physical) else { return false }
        offeredKey = event
        return LoomPortableInput.shared.offer(event)
    }

    public var isComposingText: Bool {
        editing?.input.markedRange.location ?? NSNotFound != NSNotFound || screen.isComposingText || typing?.text.composed.isEmpty == false
    }

    private var menuHearsText: Bool {
        LoomMenuPresenter.isShown && !screen.showsMenu && !isComposingText && RenderWindows.current.screen?.isComposingText != true
    }

    public func offersLetter(_ name: String, modifiers: UInt32, physical: UInt32 = 0) -> Bool {
        offersKey(name, modifiers: modifiers, physical: physical) || menuHearsText && takesKey(name, modifiers: modifiers, physical: physical)
    }

    public func menuTakesKey(_ name: String, modifiers: UInt32) -> Bool { menuHearsText && takesKey(name, modifiers: modifiers) }

    public func menuTakesText(_ kind: UInt32, _ text: String) -> Bool {
        guard menuHearsText else { return false }
        if kind == 1 || kind == 4 { return true }
        let isSpace = text == " "
        guard kind == 0 || kind == Screen.repeatedText, isSpace || !LoomMenuNavigation.typed(text).isEmpty else { return false }
        let event = Input(.keyDown, in: window, at: window.mouseLocationOutsideOfEventStream)
        (event.keyCode, event.characters, event.isARepeat) = (isSpace ? 49 : LoomKeyNames.otherLetter, text, kind != 0)
        return window.send(event)
    }

    public func forgetOfferedKey() { offeredKey = nil }

    public func offersKeyUp(_ name: String, physical: UInt32 = 0) -> Bool {
        guard let event = key(.keyUp, name, modifiers: 0, physical: physical) else { return false }
        event.eventModifiers = LoomPortableInput.shared.modifiers
        return LoomPortableInput.shared.offer(event) || window.send(event)
    }

    public func offersWheel(_ p: CGPoint, dx: Double, dy: Double, modifiers: UInt32 = 0) -> Bool {
        guard RenderWindows.current.screen === screen, !screen.showsMenu else { return false }
        let event = notch(p, dx: dx, dy: dy, modifiers: modifiers)
        if window.announce(event) { return true }
        let hit = window.root.hitTest(p)
        return window.offersWheel(event, from: hit) != nil || hit?.responderChain.contains { ($0 as? LoomView).map { turnsAwayReveal($0, event) } == true } == true
    }

    public func turnsPicture(at p: CGPoint, dx: Double, dy: Double, modifiers: UInt32) -> Bool {
        guard RenderWindows.current.screen === screen, !screen.showsMenu, let hit = window.root.hitTest(p),
              let picture = sequence(first: hit, next: \.superview).lazy.compactMap({ $0 as? LoomMagnifyView }).first else { return false }
        guard modifiers & 16 != 0 else { return picture.takesNotch(wheel([], p, dx: dx, dy: dy)) }
        let turn = notch(p, dx: dx, dy: dy, modifiers: modifiers)
        turn.scrollingDeltaY = min(1, max(-1, turn.scrollingDeltaY / Screen.wheelNotchLines))
        return picture.takesNotch(turn)
    }

    private func notch(_ p: CGPoint, dx: Double, dy: Double, modifiers: UInt32) -> Input {
        let event = wheel([], p, dx: dx / Screen.wheelLineHeight, dy: dy / Screen.wheelLineHeight)
        (event.eventModifiers, event.hasPreciseScrollingDeltas) = (Screen.flags(modifiers), false)
        return event
    }

    public var hearsGlide: Bool { offered.contains { $0.view?.keptWheel == true } }

    public func offersGlide(_ p: CGPoint, dx: Double, dy: Double, began: Bool) -> Bool {
        guard !screen.showsMenu, let keeper = window.root.hitTest(p)?.responderChain.lazy.compactMap({ $0 as? LoomView }).first(where: { $0.keptWheel == true }) else { return false }
        let event = wheel([], p, dx: dx, dy: dy), ends = dx == 0 && dy == 0
        event.eventMomentum = ends ? .ended : began ? .began : .changed
        return keeper.takesUnconsumedWheel(event) && !ends
    }

    public func offersPinch(_ kind: LoomEventKind, _ p: CGPoint, by amount: Double, _ phase: Screen.Pinch) -> Bool {
        if phase == .began { pinched[kind] = nil }
        if offersInput && LoomPortableInput.shared.offer(Self.pinch(kind, in: window, at: p, by: amount, phase) { _ in }) { return true }
        if phase == .began, let hit = window.root.hitTest(p), hit !== window.root { pinched[kind] = (p, [PinchedView(view: hit)]) }
        return sendsPinch(kind, at: p, by: amount, phase)
    }

    private func sendsPinch(_ kind: LoomEventKind, at p: CGPoint, by amount: Double, _ phase: Screen.Pinch) -> Bool {
        let path = pinched[kind]?.path.compactMap(\.view) ?? []
        pinched[kind] = phase.isLast ? nil : pinched[kind].map { (p, $0.path) }
        guard let first = path.first else { return false }
        var isPassed = false
        let event = Self.pinch(kind, in: window, at: p, by: amount, phase) { [weak self] in
            if $0 === self?.window.root { isPassed = true }
            if phase == .began { self?.pinched[kind]?.path.append(PinchedView(view: $0)) }
        }
        let connected = first.responderChain
        let send = { (view: LoomHostView) in kind == .rotate ? view.rotate(with: event) : view.magnify(with: event) }
        send(first)
        let isTaken = !isPassed
        if let left = path.first(where: { view in !connected.contains { $0 === view } }) { send(left) }
        return isTaken
    }

    private var isCovered: Bool { RenderWindows.current.screen !== screen || screen.painter.menu != nil }

    private func pane(at p: CGPoint) -> PaintedPane? {
        guard !panes.isEmpty, !isCovered else { return nil }
        return (window.root.hitTest(p) as? PaintedPane).flatMap { $0.isReachable ? $0 : nil }
    }

    private func paneTakesMouse(_ kind: UInt32, _ p: CGPoint, button: UInt32, clicks: UInt32, modifiers: UInt32) -> Bool {
        let hit = kind < 3 ? pressedPane ?? pane(at: p) : nil
        if let left = hoveredPane, left !== hit { left.mouse(3, at: left.convert(p, from: nil), button: 0, clicks: 0, modifiers: modifiers) }
        guard let hit else {
            hoveredPane = nil
            return false
        }
        pointerBesideMenu = nil
        if kind == 1, let focused = window.focusTarget as? PaintedPane, focused !== hit { window.makeFirstResponder(nil) }
        if kind == 1, Self.announcePress(button, at: p, in: window) { return true }
        hoveredPane = hit
        if kind == 1 {
            pressedPane = hit
            screen.blurAll()
            window.makeFirstResponder(hit)
        } else if kind == 2 {
            pressedPane = nil
        }
        if kind == 0, button == 0 { _ = window.send(Input(.moved, in: window, at: p)) }
        window.mouseLocationOutsideOfEventStream = p
        hit.mouse(kind, at: hit.convert(p, from: nil), button: button, clicks: clicks, modifiers: modifiers)
        RenderWindows.current.show(cursor: hit.cursor)
        return true
    }

    private func writing(over item: Placed) -> [String: Value] {
        let typed = (item.pane as? PaintedPane).flatMap { $0 === window.focusTarget && $0.text?.isSecret == false ? $0.text : nil }
        let caret = (typed?.caret ?? .zero).offsetBy(dx: item.inset.x, dy: item.inset.y)
        return [
            "text": .string(typed?.composed ?? ""), "fontSize": .double(typed?.fontSize ?? 13), "ink": .string(typed?.ink.text ?? ""), "paper": .string(typed?.paper.text ?? ""),
            "textX": .double(Double(caret.minX)), "textY": .double(Double(caret.minY)), "textHeight": .double(Double(caret.height)),
        ]
    }

    private var offeredKey: Input?

    private var typing: (pane: PaintedPane, text: PaneText)? {
        guard screen.painter.menu == nil, let pane = window.focusTarget as? PaintedPane, pane.window === window, let text = pane.text else { return nil }
        return (pane, text)
    }

    private var holdsText: Bool { isTyping || typing != nil || RenderWindows.current.screen?.editing == true }

    private var canRestoreText: Bool { !holdsText && !isCovered && !LoomMenuPresenter.isShown && (window.focusTarget as? LoomView)?.inputCaptureHint == nil }
    private var pasteTarget: LoomView? {
        guard canRestoreText, let view = window.router.responderTargets().first?() as? LoomView, view.window === window,
              !view.isHiddenOrHasHiddenAncestor, (view.documentTextInput as? LoomTextEditor)?.isEditable == true else { return nil }
        return view
    }

    private var offersText: Bool {
        guard canRestoreText else { return false }
        let target = window.router.front?.lastField?.target(in: window) { _ in true }
        if let field = (target as? LoomViewInput)?.element { return !Field.secret(field) }
        return ((target as? LoomView)?.documentTextInput as? LoomTextEditor)?.isEditable == true
    }

    public var keyPages: (covered: Bool, bytes: [UInt8]) {
        let view = (window.focusTarget as? LoomViewInput)?.view ?? window.focusTarget as? LoomHostView, modal = window.modalViews
        let told = { (page: LoomPlatformView) in ((page as? LoomView)?.surface as? Screen)?.toldPage }, focus = view.flatMap { sequence(first: $0 as LoomPlatformView, next: \.superview).lazy.compactMap(told).first } ?? 0
        return (modal != nil, ([focus] + (modal?.compactMap(told) ?? [])).flatMap { page in (0 ..< 8).map { UInt8(truncatingIfNeeded: page >> ($0 * 8)) } })
    }

    public var mayMoveText: Bool { !inputMethodComposes && typing?.text.isSecret != true && editing?.view.isInSecureTextField != true }

    public func isOffered(_ asked: UInt32) -> Bool { isOffered && asked == session }

    private func takeOffer() {
        Screen.offeredSession = session
        window.applyResponder(for: nil)
        Screen.offeredSession = nil
        (typedView, isOffered) = (editing?.view, false)
    }

    func publishText(on screen: Screen) -> Bool {
        let editing = editing, typing = typing
        guard screen === self.screen, let view: LoomHostView = editing?.view ?? typing?.pane else {
            typedView = nil
            guard screen === self.screen, offersText else {
                (session, isOffered) = (0, false)
                return false
            }
            if !isOffered { (session, isOffered) = (Screen.nextSession(), true) }
            RenderWindows.current.publish(RenderedField(session: session, isOffered: true))
            return true
        }
        (isOffered, typedSecretly, moves) = (false, typing?.text.isSecret == true || view.isInSecureTextField, 0)
        let endedComposition = inputMethodComposes && editing?.input.markedRange.location == NSNotFound
        if typedView !== view || session == 0 || endedComposition {
            typedView = view
            session = Screen.nextSession()
            inputMethodComposes = false
        }
        if let editing {
            publish(editing.input, of: editing.view)
            return true
        }
        guard let (pane, text) = typing else { return false }
        let caret = pane.convert(text.caret, to: nil), length = UInt32(text.isSecret ? 0 : text.composed.utf16.count)
        RenderWindows.current.publish(RenderedField(session: session, text: text.isSecret ? "" : text.composed, isSecret: text.isSecret, anchor: length, caret: length,
                                                    marked: length == 0 ? nil : 0..<length, frame: caret))
        return true
    }

    public func caret(_ asked: UInt32, _ range: Range<Int>? = nil) -> CGRect? {
        if let edited = edited(asked) { return edited.input.rect(for: range.map { NSRange($0) } ?? edited.input.selection).map { edited.view.convert($0.rect, to: nil) } }
        guard asked != 0, asked == session, let (pane, text) = typing else { return nil }
        return pane.convert(text.caret, to: nil)
    }

    public func fieldFrame(_ asked: UInt32) -> CGRect? {
        if let view = edited(asked)?.view { return view.convert(view.bounds, to: nil) }
        guard asked != 0, asked == session, let pane = typing?.pane else { return nil }
        return pane.convert(pane.bounds, to: nil)
    }

    public func takesText(_ kind: UInt32, session asked: UInt32, range: Range<Int>? = nil, text: String, selected: Range<Int>? = nil, physical: UInt32 = 0) -> Bool {
        if kind == 4, !text.isEmpty, let target = pasteTarget, window.makeFirstResponder(target), publishText(on: screen) {
            return takesText(kind, session: session, text: text)
        }
        let asked = kind == 4 && asked == 0 && !isOffered ? session : asked
        if isOffered(asked) {
            guard !text.isEmpty, [0, 1, Screen.repeatedText].contains(kind) else { return true }
            takeOffer()
        }
        if let edited = edited(asked) {
            defer { publish(edited.input, of: edited.view) }
            return edit(edited.input, kind, range: range, text: text, selected: selected)
        }
        let isLetter = (kind == 0 || kind == Screen.repeatedText) && range == nil && text.count == 1 && screen.painter.menu == nil
        let mayMove = isLetter && asked != 0 && asked == session && !typedSecretly && !inputMethodComposes && moves < 2
        if isLetter && asked == 0 || mayMove && editing?.view.isInSecureTextField == false {
            let name = text.lowercased()
            if !holdsText, takesKey(name, modifiers: (name == text ? 0 : 1) | (kind == 0 ? 0 : 32), physical: physical) { return true }
            if let editing { return edit(editing.input, kind, range: nil, text: text, selected: nil) }
            guard let typing else { return false }
            typing.pane.edit(.insert(text))
            return true
        }
        guard asked != 0, asked == session, let (pane, shown) = typing, pane === typedView || mayMove && !shown.isSecret else { return false }
        switch kind {
        case 1: pane.edit(.compose(text))
        case 2: if !shown.composed.isEmpty { pane.edit(.insert(shown.composed)) }
        case 4: pane.edit(.paste(text))
        case 0, 9: pane.edit(text.isEmpty ? .compose("") : .insert(text))
        default: break
        }
        return true
    }

    public func scrollsPane(at p: CGPoint, dx: Double, dy: Double, modifiers: UInt32) -> Bool {
        guard !scrolling, let pane = pane(at: p) else { return false }
        return pane.scroll(at: pane.convert(p, from: nil), dx: dx, dy: dy, modifiers: modifiers)
    }

    @discardableResult
    public static func announcePress(_ button: UInt32, at p: CGPoint, in window: LoomViewWindow) -> Bool {
        guard button < 2 else { return false }
        return window.announce(Input(button == 1 ? .secondaryDown : .primaryDown, in: window, at: p))
    }

    public func takesMouse(_ kind: UInt32, _ p: CGPoint, button: UInt32, clicks: UInt32 = 1, modifiers: UInt32 = 0) -> Bool {
        if kind == 1 && !tracks.isEmpty { LoomHostMotion.advance(to: LoomHostMotion.now()) }
        moves += kind == 1 ? 1 : 0
        if kind != 1, Screen.followsRightDrag(kind, p, button: button, modifiers: modifiers) { return true }
        if kind == 1 { LoomPresentedWindow.presenter?.becameKey(window) }
        if let pane = pressedPane, !pane.isReachable { pressedPane = nil }
        let showsMenu = screen.showsMenu
        switch kind {
        case 1 where showsMenu:
            menuPresses.insert(button)
            return false
        case 1: menuPresses.remove(button)
        case 2 where menuPresses.remove(button) != nil: return false
        default: break
        }
        if kind == 1 { dismissedMenu.remove(button) }
        let holdsMenu = kind == 0 && button > 0 && dismissedMenu.contains(button - 1) || kind == 2 && dismissedMenu.remove(button) != nil
        let isHeld = holdsMenu || window.isPressingText || LoomView.holdsOpeningPress && button == (kind == 0 ? 1 : 0)
        if kind == 1 || !isHeld, paneTakesMouse(kind, p, button: button, clicks: clicks, modifiers: modifiers) { return true }
        if kind == 1, let pane = window.focusTarget as? PlacedPane, pane.isReachable { window.makeFirstResponder(nil) }
        if kind == 1, button == 2, !LoomMenuPresenter.isShown, pastesSelection(at: p) { return true }
        let pressed = editor(window.pressedTextInput)
        if kind == 1 { untouchedSelection = selectedText() }
        let hadMenu = kind == 1 && LoomMenuWindow.accessibilityChildren(of: window.root) != nil
        defer {
            if kind == 1, selectedText() != untouchedSelection { untouchedSelection = nil }
            if kind == 2, button == 0 { offerSelection(in: pressed, unless: untouchedSelection) }
            if hadMenu, LoomMenuWindow.accessibilityChildren(of: window.root) == nil { dismissedMenu.insert(button) }
        }
        let isBesideMenu = LoomMenuPresenter.isShown, isOverPane = isBesideMenu && window.root.hitTest(p) is PlacedPane, event = input(kind, p, button: button, clicks: clicks, modifiers: modifiers), isTaken = window.send(event)
        if !isTaken, kind == 1 || kind == 2 { LoomPortableInput.shared.passedPress = event }
        if !isTaken, kind == 1, button == 0, let view = window.root.hitTest(p) as? LoomView { LoomPortableInput.shared.handling(event) { view.tapOnPress {} } }
        if isBesideMenu || !isTaken { pointerBesideMenu = isTaken && !isOverPane && kind < 3 ? p : nil }
        return isOverPane || isTaken && kind < 3 && !showsMenu
    }

    private func selectedText(in editor: Editor? = nil) -> String? {
        guard let editor else { return Screen.offerSelection == nil ? nil : window.selectedText }
        return editor.view.isInSecureTextField ? nil : editor.input.selectedText
    }

    private func offerSelection(in editor: Editor?, unless before: String?) {
        if let selected = selectedText(in: editor), !selected.isEmpty, selected != before { Screen.offerSelection?(selected) }
    }

    private func pastesSelection(at p: CGPoint) -> Bool {
        guard let paste = Screen.pasteSelection, let (view, input) = editor(window.textInput(at: p)), (input as? LoomTextEditor)?.isEditable != false else { return false }
        window.makeFirstResponder(view)
        guard window.focusTarget === view else { return false }
        input.unmark()
        input.select(NSRange(location: input.index(at: view.convert(p, from: nil)), length: 0))
        guard publishText(on: screen) else { return true }
        paste()
        requestHostFrame(161)
        return true
    }

    public func dropExternalText(_ phase: UInt8, _ told: String, at point: CGPoint) -> Bool {
        let contents = LoomDropContents(kinds: DropKinds.text), text = phase == 1 ? told : nil
        let p = phase < 2 && !screen.shieldsDrops(at: point, contents: contents) && screen.dropChild(at: point, contents: contents, raisedOnly: true) == nil ? point : nil
        guard let p, let (view, input) = editor(window.textInput(at: p)), let editor = input as? LoomTypesetEditor, editor.isEditable else {
            endDropEditor()
            return false
        }
        if dropEditor !== editor { endDropEditor() }
        let local = view.convert(p, from: nil)
        guard let text else {
            dropEditor = editor.hoverExternalText(at: local) ? editor : nil
            return dropEditor != nil
        }
        dropEditor = nil
        let dropped = editor.dropExternalText(text, at: local)
        if dropped { _ = publishText(on: screen) }
        return dropped
    }

    private func endDropEditor() {
        dropEditor?.endDrag()
        dropEditor = nil
    }

    public func handling(_ kind: UInt32, _ p: CGPoint, button: UInt32, clicks: UInt32, modifiers: UInt32, _ body: () -> Void) {
        guard kind == 1 || kind == 2 else { return body() }
        LoomPortableInput.shared.handling(input(kind, p, button: button, clicks: clicks, modifiers: modifiers), body)
    }

    private func input(_ kind: UInt32, _ p: CGPoint, button: UInt32, clicks: UInt32, modifiers: UInt32) -> Input {
        let event = Input(Self.event(kind, button: button), in: window, at: kind < 3 || !window.root.bounds.contains(p) ? p : CGPoint(x: -1, y: -1))
        (event.clickCount, event.eventModifiers) = (Int(clicks), Screen.flags(modifiers))
        return event
    }

    public func drawn(_ p: CGPoint, held: Bool) -> CGPoint {
        if !held {
            pointed = window.root.hitTest(p).map { hit in sequence(first: hit, next: \.superview).first { $0 is LoomView || $0 is LoomPresentationHost } ?? hit }
        }
        guard !isCovered, let pointed else { return p }
        return sequence(first: pointed, next: \.superview).filter { view in view.shownScale != CGSize(width: 1, height: 1) && !tracks.contains { $0.view == UInt64(UInt(bitPattern: ObjectIdentifier(view))) && [5, 7, 8].contains($0.property) } }.reduce(p) { p, view in
            let at = view.convert(p, from: nil), shown = view.shownFrame, scaled = CGPoint(x: shown.minX + at.x * view.shownScale.width, y: shown.minY + at.y * view.shownScale.height)
            return view.superview?.convert(view.centerTurn?.apply(scaled, around: CGPoint(x: shown.midX, y: shown.midY)) ?? scaled, to: nil) ?? p
        }
    }

    public func settlePress() {
        (pressedPane, menuPresses, dismissedMenu) = (nil, [], [])
        _ = Screen.followsRightDrag(4, .zero, button: 1, modifiers: 0)
        LoomView.cancelOpeningPress()
        if window.isPressingText, !window.cancelTextDrag() { _ = window.send(Input(.primaryUp, in: window, at: window.mouseLocationOutsideOfEventStream)) }
    }

    private static func event(_ kind: UInt32, button: UInt32) -> LoomEventKind {
        switch kind {
        case 0: return button == 0 ? .moved : button == 1 ? .primaryDragged : button == 2 ? .secondaryDragged : .otherDragged
        case 1: return button == 0 ? .primaryDown : button == 1 ? .secondaryDown : .otherDown
        case 2: return button == 0 ? .primaryUp : button == 1 ? .secondaryUp : .otherUp
        default: return .exited
        }
    }

    public func takesScroll(_ p: CGPoint, dx: Double, dy: Double, modifiers: UInt32 = 0) -> Bool {
        guard !screen.showsMenu else { return false }
        let began = !scrolling
        scrolling = true
        cancelRest()
        if Screen.endsScrollAtRest, !screen.scrollingByTouch { cancelRest = screen.clock.schedule(Screen.gestureTimeout) { [weak self] in _ = self?.endScroll(.ended) } }
        gesture = began ? .began : .changed
        if began { (offered, startsSideways) = ([], dy == 0 && dx != 0) }
        let step = wheel(gesture, p, dx: dx, dy: dy)
        step.eventModifiers = Screen.flags(modifiers)
        self.step = step
        if let view = window.root.hitTest(p)?.responderChain.lazy.compactMap({ $0 as? LoomView }).first(where: { $0.onClaimedRevealScroll != nil }), tracksReveal(view) {
            view.onClaimedRevealScroll?(step)
            isStepTaken = false
            return false
        }
        var reached: [LoomView] = []
        step.onReach = { [weak self] in
            self?.note($0)
            if let view = $0 as? LoomView { reached.append(view) }
        }
        isStepTaken = window.send(step) || reached.contains { turnsAwayReveal($0, step) }
        return isStepTaken
    }

    private func tracksReveal(_ view: LoomView) -> Bool {
        let page = (view.surface as? Screen)?.hostedPage
        _ = page?.readMotion()
        page?.followSwipes()
        return view.isTrackingReveal
    }

    private func turnsAwayReveal(_ view: LoomView, _ event: LoomInputEvent) -> Bool {
        let startsLate = view.requiresHorizontalRevealStart && event === step && !startsSideways
        guard startsLate || view.allowsRevealDirection != nil, abs(event.scrollingDeltaX) > abs(event.scrollingDeltaY), !tracksReveal(view),
              startsLate || view.allowsRevealDirection?(event.isDirectionInvertedFromDevice ? event.scrollingDeltaX : -event.scrollingDeltaX) == false else { return false }
        let passed = Screen.passedToPage
        view.nextResponder?.scrollWheel(with: event)
        Screen.passedToPage = passed
        return true
    }

    private func note(_ view: LoomHostView) {
        guard let view = view as? LoomView, !offered.contains(where: { $0.view === view }) else { return }
        view.keptWheel = nil
        offered.append(Offered(view: view))
    }

    public func endScroll(_ phase: LoomEventPhase, sample: LoomScrollState = .init()) -> Bool {
        guard scrolling else { return false }
        (scrolling, gesture) = (false, [])
        cancelRest()
        let swiping = window.router.isSwiping, event = wheel(phase, window.mouseLocationOutsideOfEventStream, dx: 0, dy: 0)
        if swiping, sample.tracked { window.router.resumeSwipe?(sample.distance, sample.velocity, event.timestamp - sample.age) }
        _ = offered.isEmpty || isStepTaken ? window.send(event) : window.announce(event)
        for item in offered { item.view?.endWheel(event) }
        (step, isStepTaken, offered) = (nil, false, [])
        return swiping
    }

    private func wheel(_ phase: LoomEventPhase, _ p: CGPoint, dx: Double, dy: Double) -> Input {
        let event = Input(.scroll, in: window, at: p)
        event.eventPhase = phase
        (event.scrollingDeltaX, event.scrollingDeltaY) = (CGFloat(dx), CGFloat(dy))
        return event
    }

    fileprivate static func pinch(_ kind: LoomEventKind, in window: LoomViewWindow?, at p: CGPoint, by amount: Double, _ phase: Screen.Pinch, reached: @escaping (LoomHostView) -> Void) -> LoomInputEvent {
        let event = Input(kind, in: window, at: p)
        event.onReach = reached
        event.eventPhase = switch phase {
        case .began: .began
        case .changed: .changed
        case .ended: .ended
        case .cancelled: .cancelled
        }
        if kind == .rotate { event.rotation = Float(amount) } else { event.magnification = CGFloat(amount) }
        return event
    }
}

extension Screen {
    public static func fieldKey(_ name: String) -> String? {
        if name == "tab" { return name }
        return name == "space" ? nil : documented[name]
    }

    static func shortcutKeys(_ name: String, modifiers: UInt32) -> [String] {
        guard modifiers & 1 == 0 else { return [name] }
        if name == "f" { return ["search", name] }
        return "rt0123456789".contains(name) ? ["cmd" + name.uppercased(), name] : [name]
    }

    var keyboardChild: Screen? {
        guard focused == nil else { return nil }
        return keyScreen?() ?? nested.values.first(where: \.holdsKeyboard) ?? hoveredChild
    }

    public var keepsShortcuts: Bool { showsMenu || hasMarkedInput || nested.values.contains(where: \.keepsShortcuts) }

    static var offeredSession: UInt32?
    private static var sessions: UInt32 = 0

    static func nextSession() -> UInt32 {
        if let offered = offeredSession.take() { return offered }
        sessions = sessions == .max ? 1 : sessions + 1
        return sessions
    }

    func releaseKeyboard() {
        unfocus()
        for child in nestedScreens { child.releaseKeyboard() }
    }

    public func takeKeyboard(back: Bool) -> Bool {
        guard let stop = tabStop(back: back) else { return false }
        focusControl(stop)
        return true
    }
}
