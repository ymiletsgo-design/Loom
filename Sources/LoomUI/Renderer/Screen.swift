import CLoomBridge
import LoomBridge
import CLoomHost
import Foundation
@_spi(LoomDesktop) import LoomCompiler
import LoomCore
import LoomCoreAnimation
import Loom3D
import LoomAudio
import LoomSpelling
@_spi(LoomDesktop) import LoomUI

public final class Screen: LoomRuntimeDelegate, LoomFrameDriver {
    private typealias DisplayPage = (handle: UInt64, children: [(String, UInt64, UInt32, Bool)])
    var hostedPage: RustHostedPage?
    var focusPulses: [(target: ElementLink, start: Double)] = []
    private var rustLook: (page: UInt64, at: CGPoint, changes: Int, scroll: Int, held: UInt32??)?
    public private(set) var drawsRustPage = false
    public var focused: Element? { drawsRustPage ? hostedPage?.keyTarget ?? hostFocusTarget : hostFocusTarget }
    var isRustTyping: Bool { typing.typist === self }
    var hasMarkedInput: Bool { Self.composesInRust }
    static weak var placingRustPage: Screen?
    weak var rustDragWindow: LoomRenderWindow? {
        didSet { if let oldValue, oldValue !== rustDragWindow { oldValue.perform { oldValue.dragText("") } } }
    }
    var rustDropPage: RustHostedPage?
    static var rustResourceOwner: Screen? { (placingRustPage ?? RenderWindows.current.screen)?.resourceOwner(loom_host_page_image_child()) }
    func requestModel(_ name: String, _ ticket: UInt64) {
        func deliver(_ data: Data?) {
            guard let data, !data.isEmpty, data.count <= 128 << 20,
                  loom_ca_scene_asset(ticket, 0, 0, [UInt8](data), data.count) else { return }
            DispatchQueue.main.async { requestHostFrame(208) }
        }
        if let data = scenes?.models?.modelPayloadData(named: name) { return deliver(data) }
        guard trust == .app else { return }
        Loom3D.modelLoader?(name, deliver)
    }

    private func resourceOwner(_ handle: UInt64) -> Screen? {
        if handle == 0 || hostedPage?.handle == handle { return self }
        return nested.values.lazy.compactMap { $0.resourceOwner(handle) }.first ?? raised.values.first { $0.presented != nil && $0.screen.hostedPage?.handle == handle }?.screen
    }
    private(set) var fallbackReason: String?
    private var leafPage = false
    private var rustPageTime: (shown: Double, at: Double)?
    var rustPageNow: Double { rustPageTime.map { $0.shown + clock.uptime() - $0.at } ?? clock.now }

    private func decline(_ reason: String, reported: Bool = false) -> Bool {
        if !reported && fallbackReason != reason { loom_host_page_fallback(String(hostedPage?.handle ?? runtime.handle?.id ?? 0), reason) }
        (rustDragWindow, fallbackReason) = (nil, reason)
        return false
    }

    var emojiItems: [InlineEmoji.Item] = []

    private func visitPages(_ visit: (Screen) -> Void) {
        visit(self)
        for child in nested.values where child.drawsRustPage { child.visitPages(visit) }
    }

    private func place(_ page: DisplayPage, _ size: CGSize, scale: Double, time: Double, on canvas: Canvas) -> Bool {
        let previous = Screen.placingRustPage
        Screen.placingRustPage = self
        defer { Screen.placingRustPage = previous }
        loom_host_page_begin_at(time, hostedPage != nil && painter.holdsContent, hostedPage != nil && painter.scrollPlanes.contains(.view),
                                UInt32(raisedScrolls.count), scenes != nil, scenes != nil && !GlassHost.capturing && !clock.usesRecordedTime)
        for (name, (dust, blink)) in wordLayers {
            if let (ink, time) = blink, !isReadSecretly {
                loom_host_page_blink(name, ink, time.lowerBound - clock.mediaOffset, time.upperBound - time.lowerBound)
            }
            guard let layer = dust, let ink = layer.contentsTint.flatMap(Ink.init) else { continue }
            let now = layer.time()
            for word in layer.words {
                let r = word.rect
                _ = loom_host_page_dust(name, layer.bounds.width, layer.bounds.height, ink.packed, now, r.minX, r.minY, r.width, r.height, word.births, UInt64(word.seed), word.from, word.until, layer.isFrozen)
            }
        }
        guard page.children.allSatisfy({ loom_host_page_child($0, $1, $2, $3) }) else { return decline("invalid hosted page") }
        for (name, layer) in raised.sorted(by: { $0.key > $1.key }) where layer.presented != nil && layer.screen.permitsPresentation {
            guard let part = layer.presented, let source = layer.screen.hostedPage, let handle = source.handle, let root = source.handles([part.element]).first else { continue }
            let frame = part.element.layoutFrameInRoot
            loom_host_page_presented_scene(name, handle, UInt64(truncatingIfNeeded: root.id), part.origin.x, part.origin.y, frame.minX, frame.minY, part.isForeground)
        }
        visitPages { child in
            guard let handle = child === self ? page.handle : child.hostedPage?.handle else { return }
            child.hostingView?.media(on: handle) { id, slot in
                if PictureSlot.generation(slot) != nil { loom_host_page_child_ready(child === self ? 0 : handle, id) }
            }
        }
        let tip = parent == nil ? tooltip : nil
        if parent == nil { closeStaleMenu() }
        let placement = loom_host_page_place(page.handle, Float(size.width), Float(size.height), Float(scale), Float(canvas.t.tx), Float(canvas.t.ty),
                                    Float(canvas.t.zoom ?? canvas.t.a), min(1, max(0, canvas.alpha)), false, paintsBackground ? background.packed : 0,
                                    tip?.text ?? "", Double(tip?.at.x ?? 0), Double(tip?.at.y ?? 0),
                                    tip?.palette.ink(.token("tooltipText"), "text").packed ?? 0,
                                    tip?.palette.ink(.token("tooltip"), "background").packed ?? 0,
                                    tip?.palette.ink(.token("tooltipBorder"), "separator").packed ?? 0)
        (pageGuarded, mediaPlayed) = (placement.guarded, placement.played)
        if parent == nil, !placement.menu { painter.menu = nil }
        return placement.success || decline("display or native resource unavailable", reported: true)
    }

    private var raisedScrolls: ArraySlice<Int> { hostedPage?.raisedScrolls.prefix(28) ?? [] }

    private func drawRustPage(_ size: CGSize, scale: Double, time: Double, canvas: Canvas) -> Bool {
        defer { if parent == nil { RenderWindows.current.shield(!drawsRustPage || showsGuarded) } }
        (drawsRustPage, leafPage, rustPageTime) = (false, false, nil)
        guard permitsRustDisplay else { return decline("protected surface") }
        guard canvas.t.isEven else { return decline("canvas transform") }
        guard let page = prepareRustPage(size, scale, time) else { return false }
        (painter.time, rustPageTime) = (time, (time, clock.uptime()))
        _ = dressByState()
        visitPages { $0.images.beginFrame() }
        defer { visitPages { $0.images.endFrame(); $0.hostingView?.didDrawEmoji() } }
        guard place(page, size, scale: scale, time: time, on: canvas) else { return false }
        endOldSecrets()
        (fallbackReason, drawsRustPage, awaitsFrame) = (nil, true, false)
        if frameRoot === self, flights != nil || painter.menu != nil {
            flights?.placeStills(on: canvas, in: self)
        }
        if let wake = painter.wake { RenderWindows.current.wake(after: wake) }
        leafPage = page.children.isEmpty
        LoomFrames.pump()
        for child in nested.values where child.scenes != nil && child.hostedPage?.readMotion() == true && child.hostedPage?.isMoving == true { redraw(47) }
        if let scenes, let hostedPage {
            _ = hostedPage.readMotion()
            scenes.finish(moving: hostedPage.isMoving)
        }
        let synced = runtime.hasPagers && hostedPage?.syncPagers() == true
        if synced { hostingView?.advanceScrolling() }
        if hostedPage?.isMoving == true || hostedPage?.needsHostTexts == true || synced { redraw(48) }
        finishRustPointer(time)
        drawnDue = clock.next
        visitPages { page in if let due = [page.clock.next, page === self ? flights?.next : nil].compactMap({ $0 }).min() { RenderWindows.current.wake(after: max(0, due - page.clock.advanced), reason: 102) } }
        return true
    }

    private func endOldSecrets() { visitPages { if $0.holdsOldSecrets, !$0.runtime.hasPendingChanges { $0.holdsOldSecrets = false } } }

    private func bindPrivateText(_ time: Double) {
        guard !type.secrets.isEmpty, let page = runtime.handle?.id else { return }
        (type.privatePage, painter.time) = (page, time)
        if loom_text_private_end_frame(page, time, parent == nil, hostedPage?.hasLeavingViews == true) { redraw(49) }
    }

    private func prepareRustPage(_ size: CGSize, _ scale: Double, _ time: Double) -> DisplayPage? {
        painter.resetWake()
        if document.uses(.physics, .game), !setPhysicsBudget() { return nil }
        if let reason = updateHostedPage(size, scale: scale, time: time) { _ = decline(reason); return nil }
        guard let handle = hostedPage?.handle else { _ = decline("hosted page lost"); return nil }
        rustPageTime = (time, clock.uptime())
        if let next = takeFocusReveal() { hostedPage?.revealFocus(next) }
        guard hostedPage?.framesCurrent == true || runtime.adoptFrames(runtime) else { _ = decline("host frames unavailable"); return nil }
        if let held = bar.held, !fieldIsVisible(held) { bar.letGo() }
        if painter.flights?.update(self) == true || runtime.hasPendingChanges {
            if let reason = updateHostedPage(size, scale: scale, time: time) { _ = decline(reason); return nil }
            guard hostedPage?.framesCurrent == true || runtime.adoptFrames(runtime) else { _ = decline("host frames unavailable"); return nil }
        }
        hostedPage?.framesCurrent = true
        bindPrivateText(time)
        if let page = hostedPage { checkSpelling(page) }
        if document.uses(.physics) { painter.bodies = hostedPage }
        var children: [(String, UInt64, UInt32, Bool)] = []
        if embedded != nil || !inLayers.isEmpty || !nested.isEmpty {
            (nestedBefore, nested) = (nested, [:])
            for item in runtime.projectedMedia {
                let name = Painter.source(item), layer = inLayers[name]
                guard nested[name] == nil, layer != nil || embedded != nil,
                      layer != nil && document.hasScrollPaths || reach(item).isVisible,
                      let child = layer ?? embedded?(name), !child.isDrawn(with: frameRoot ?? self) else { continue }
                prepare(child, for: item)
                child.beginFrame(seat(child, in: item), scale: scale, time: time, rootScreen: frameRoot ?? self, number: frameNumber)
                defer { child.drawing = false }
                (child.drawsRustPage, child.leafPage, child.rustPageTime) = (false, false, nil)
                guard child.permitsRustDisplay, let result = child.prepareRustPage(child.size, scale, time) else { continue }
                (nested[name], child.drawsRustPage) = (child, true)
                child.answerRustWishes()
                child.leafPage = result.children.isEmpty
                children.append(contentsOf: result.children)
                children.append(("\u{1f}\(handle):\(name)", result.handle, child.paintsBackground ? child.background.packed : 0, false))
                for (slot, owner) in lifted where parent == nil && owner === child { children.append(("\u{1e}\(result.handle):1:\(slot)", 0, 0, false)) }
                for (slot, layer) in raised where layer.screen === child && layer.presented == nil && parent == nil {
                    guard let part = child.pagePart(layer.plane) else { continue }
                    children.append(("\u{1e}\(result.handle):\(part):\(slot)", 0, 0, false))
                }
            }
        }
        for (name, layer) in raised where layer.presented?.isForeground == false && layer.screen.beganNumber != frameNumber {
            let child = layer.screen
            child.beganNumber = frameNumber
            if !child.isDrawn(with: frameRoot ?? self) {
                if !child.permitsPresentation { child.bindPrivateText(time); continue }
                supplyPresentedWall(child)
                guard child.updateHostedPage(child.size, scale: scale, time: time) == nil else { continue }
                if child.presentsMedia, let id = child.hostedPage?.handle { children.append(("\u{1f}\(handle):\(name)", id, 0, true)) }
            }
            if let wake = child.hostedPage?.nextWake { child.painter.asksFrame(wake) }
        }
        if parent == nil && pinsLag { painter.again(0) }
        if let wake = hostedPage?.nextWake { RenderWindows.current.wake(after: wake, reason: 103) }
        if let wake = painter.wake { RenderWindows.current.wake(after: wake) }
        return (handle, children)
    }

    private func seat(_ child: Screen, in item: Element) -> CGSize {
        let place = window(item), inner = Painter.inner(CGRect(origin: .zero, size: item.frame.size), item.style.padding)
        switch child.inputOrigin {
        case .pinned where child.hostElement === item &&
            pressedChild === child: break
        default: child.inputOrigin = .layout(place.apply(.zero))
        }
        (child.parent, child.hostElement) = (self, item)
        child.placement = Affine.translation(inner.minX, inner.minY).then(place).then(placement)
        return inner.size
    }

    private func finishRustPointer(_ time: Double) {
        hostedPage?.finishRowLift()
        for child in nested.values where child.drawsRustPage { child.finishRustPointer(time) }
        yieldToRow()
        pendingRowPress?()
        pendingRowPress = nil
        let moving = hostedPage?.isMoving == true
        if let pointer, nested.isEmpty { followCursor(pointer, scrolling: true) }
        finishPointer(at: time, places: (runtime.changeCount, hostedPage?.scrollGeneration ?? 0, nil, moving), drawsAgainSoon: moving)
    }

    @discardableResult
    func hostedPointer(_ events: [[Value]], at p: CGPoint, modifiers: UInt32, keepsFocus: Bool = false) -> Bool {
        if rustHoldsRow || rustDragWindow != nil || events.first?.first == .int(6) && isRustTyping, runtime.hasPendingChanges { hostedPage?.follow() }
        if let kind = events.first?.first?.asInt, kind == 0 || kind == 1 { releasedRow = kind == 1 && isLiftingRow }
        let tab = rustHoldsTab, modifiers = modifiers | UInt32(Self.pointerModifiers(modifiers).rawValue)
        let moves = events.first?.first == .int(6) && !Self.pressesRustField
        if moves || [.int(0), .int(1), .int(7)].contains(events.first?.first) || tab || events.first?.first == .int(2) && document.uses(.onTextAction) || events.first?.first != .int(0) && isLiftingRow || events.first?.first == .int(12), var event = events.first, events.count == 1 {
            let kind = event.first?.asInt ?? -1
            if [0, 1, 7].contains(kind) { cancelLongPress() }
            if kind == 0 { longPress = {} }
            if kind == 0 {
                let missed = missedLayers(p)
                if keepsFocus || !missed.isEmpty { event += [.bool(false), .bool(false), .bool(keepsFocus)] + (missed.isEmpty ? [] : [.list(missed)]) }
            }
            hostedPage?.ready(for: kind)
            if kind == 0, let heard = hostActivation, let e = hostedPage?.target([.string("tap"), .double(p.x), .double(p.y)]) { heard(e) }
            guard let flags = pagePointer(event, p, modifiers) else { return false }
            if kind == 0 { swipePress = flags & 4 != 0 }
            if kind == 0, hostedPage?.keyTarget != nil { hostedPage?.followKeys() }
            return hostedPage?.readMotion() == true && tab
        }
        guard drawsRustPage else { return false }
        var routed = events
        if events.first?.first == .int(0) {
            let missed = missedLayers(p)
            if keepsFocus || !missed.isEmpty { routed[0].append(.list([.bool(keepsFocus), .list(missed), .bool(false)])) }
        }
        guard let data = hostedPage?.send(routed, at: p, modifiers: modifiers, activation: hostActivation), data.count >= 9 else { return false }
        if events.first?.first == .int(0) { swipePress = data[4] & 4 != 0 }
        let end = 9 + 5 * (0..<4).reduce(0) { $0 | Int(data[5 + $1]) << (8 * $1) }
        guard end < data.count else {
            if swipePress { redraw() }
            return false
        }
        if end > 9 { awaitsFrame = true }
        redraw(50)
        guard data[end] == 3 else { return data[end] == 2 && receiveRust(data, at: end + 1) }
        var offer = LoomRustReader(data, start: end + 1)
        offerDrag(offer.text())
        return false
    }

    private func offerDrag(_ text: String?) {
        guard let text, !text.isEmpty else { rustDragWindow = nil; return publishRustField() }
        rustDragWindow = RenderWindows.current
        RenderWindows.current.dragText(text)
    }

    func followCursor(_ p: CGPoint, scrolling: Bool = false, pressing: Bool = false) {
        guard !swipePress, !isUnderMenu, hearsPointer, let page = hostedPage, let id = page.handle else { return }
        if scrolling { pointer = p }
        if heldCursor != nil, runtime.hasPendingChanges { wakeHostedPage() }
        if !pressing, let rustLook, rustLook == (id, p, runtime.changeCount, page.scrollGeneration, heldCursor), shownCursor != nil, !page.isMoving || page.scrolling { return }
        guard let look = PageLook(self, at: p) else { return }
        let flags = look.flags
        let resolved: UInt32?? = heldCursor ?? .some(flags & 2 == 0 ? pointerCursor?(p).map(CursorName.kind) ?? look.cursor : look.cursor)
        if pressing { heldCursor = resolved; return }
        if runtime.hoverHandlers && (flags & 4 != 0 || !page.scrolls.isEmpty), !painter.bar.isFrozen, parent?.pressedChild == nil, heldCursor == nil {
            if scrolling, flags & 1 != 0 { hostedPointer([[.int(2), .double(p.x), .double(p.y), .null, .bool(true)]], at: p, modifiers: scrollModifiers) }
            (painter.hoverColored, painter.hoverContent) = (look.color, look.content)
            aimTooltip(at: p, look)
        }
        rustLook = (id, p, runtime.changeCount, page.scrollGeneration, heldCursor)
        shownCursor = resolved
        RenderWindows.current.show(cursor: pointerCursorKind)
    }

    private func hostedMove(_ p: CGPoint, held: Bool, modifiers: UInt32) -> Bool {
        if held {
            guard pressedChild == nil else { return false }
            let x = Value.double(p.x), y = Value.double(p.y)
            let due = rustHoldsRow && clock.now >= (hostedPage?.deadline ?? .infinity)
            hostedPointer([[.int(6), x, y, .double(Double(pressSlop))]], at: p, modifiers: modifiers)
            if due, heldElement?.reorderableRow?.loop.style.hold == true { yieldToRow() }
            return rustHoldsTab
        }
        guard drawsRustPage, hostedPage != nil, !rustHoldsRow, !hearsSwiftPointer, hostTooltip(p) == nil, !tooltips.isAimed else { return false }
        if bar.shown != nil { _ = showBar(barHits(at: p)) }
        hostedHover(p, content: false, modifiers: modifiers)
        pointer = p
        return true
    }

    private var hearsSwiftPointer: Bool {
        !nested.isEmpty || hoveredChild != nil || scenes != nil || document.uses(.physics, .tooltip, .selectable) || [.chartPreview, .chartLegend, .segments].contains { document.has($0) }
    }

    var needsSwiftLayout: Bool { scenes != nil || runtime.hasBusy || runtime.hasGeometryBindings || document.uses(.onChangeOf, .onAppear, .onDisappear) }

    func wakeHostedPage() {
        guard drawsRustPage, let hostedPage else { return }
        if needsSwiftLayout, !hostedPage.holdsLists { return hostedPage.followSwipes() }
        if runtime.hasPendingChanges { hostingView?.hostIsBehind = true }
        if !runtime.lazyForEaches.isEmpty { keepElements() }
        hostedPage.wake { _ = layout(in: shownSize) }
    }

    public func wakeForReading() { wakeHostedPage() }

    var rustHoldsTab: Bool { hostedPage?.hasTab == true }
    var rustHoldsRow: Bool { drawsRustPage && hostedPage?.hasRow == true }
    var isLiftingRow: Bool { drawsRustPage && hostedPage?.hasLiftedRow == true }
    func pathOpacity(_ e: Element) -> Double? { drawsRustPage ? hostedPage?.shownOpacity(of: e) ?? 0 : nil }
    func indicator(_ e: Element) -> Double { drawsRustPage ? hostedPage?.shownOpacity(of: e, indicator: true) ?? 0 : painter.indicator(e) }

    func cancelRustScroll() {
        let pages = holdsPagerChain
        if drawsRustPage || pages { _ = inputRustPage(at: .zero, events: [[.int(27)]]) }
        if pages { requestHostFrame(174) }
    }

    private func dropRustSwipe() {
        guard drawsRustPage, let hostedPage, hostedPage.settle() else { return }
        _ = inputRustPage(at: .zero, events: [[.int(14)]])
        hostedPage.followSwipes()
        RenderWindows.current.redraw(51)
    }
    func pagePointer(_ event: [Value], _ p: CGPoint, _ modifiers: UInt32) -> UInt8? {
        let time = rustHoldsTab && !rustHoldsRow ? tabEventTime : clock.now
        guard let answer = runtime.pointer(event, window: p, flags: UInt(modifiers), time: time, threshold: dragThreshold) else { return nil }
        redraw(209)
        painter.dragged = answer.dragged.flatMap { runtime.projectedElement(instance: $0) }
        if let link = answer.link { open(link: link) }
        if let drag = answer.drag { offerDrag(drag) }
        if event.first == .int(0), answer.hold >= 0, longPress != nil {
            let ask = { [weak self] in
                guard let self else { return }
                let held = self.gestures.pressedPoint
                self.hostedPointer([[.int(12), .double(held.x), .double(held.y), .bool(true)]], at: held, modifiers: 0)
            }
            longPress = clock.schedule(answer.hold) { [weak self] in
                if self?.rustHoldsRow == true { self?.pendingRowPress = ask } else { ask() }
            }
        }
        return answer.flags
    }

    public let origin: AnyObject?
    let models: LoomModelAssetSource?
    let ownSounds: LoomAudioAssetSource?
    private(set) var openedSession: LoomLayoutSession?
    public var session: LoomLayoutSession { openedSession ?? open() }
    let scrollActions = ScrollActions()
    lazy var overlayEffects = OverlayEffects(screen: self)
    public let document: Document
    private var state: [String: Value]
    private let libraries: LoomLibraries
    private let opensRightToLeft: Bool
    public var rightToLeft: Bool { openedSession?.engine.rightToLeft ?? opensRightToLeft }
    public let trust: LoomTrust
    var maximumElements = LoomRuntimeLimits.elements
    var pageRules: String?
    public let clock: Clock
    var bell: (rang: Bool, fire: () -> Void)?, isRinging = false
    public let environment: Environment
    public let type: Typesetter
    public let images: Images
    public let painter: Painter
    var theme: Palette { didSet { themeIdentity = theme.identity } }
    public private(set) lazy var themeIdentity = theme.identity
    public var keepsTheme = false
    private var tokenState: Value?
    private lazy var openingMeta = document.openingMeta(state: state, environment: environment)
    private let shade: String?
    public internal(set) var background = Ink.clear
    var updates: [String: Value]
    private var previousLayers: Value?
    public private(set) var size: CGSize
    var pointer: CGPoint?, drawnPointer: PointerLook?, drawnDue: Double?
    private var cursorChecks = CursorChecks()
    var shownCursor: UInt32??
    private var heldCursor: UInt32??
    var awaitsFrame = false
    var carried = LoomDropContents(kinds: DropKinds.files)
    private var buttonPressCancelled = false
    public var menuPoint = CGPoint.zero
    public static var isWindowActive: () -> Bool = { RenderWindows.current.isActive }
    public static var speller: LoomSpellingChecker?
    var wasActive = false
    package var gestures = LoomGestureState()
    private var passed = false
    private var hoveredRows = 0
    var drawnPlaces: (Int, Int, Int?, Bool) = (0, 0, 0, false)
    var stirred = false
    private var selectingText = false, selectionGrew = false
    private var traced = ""
    private var longPress: (() -> Void)?
    private var pendingRowPress: (() -> Void)?
    private var releasedRow = false
    let tooltips: Tooltips
    var hostTooltip: (CGPoint) -> AnyObject? = { _ in nil }
    var scrollModifiers: UInt32 = 0
    var passesThroughNonInteractive = false
    var isReached: ((CGPoint) -> Bool)?
    var routesKeys = true, routesShortcutKeys = true
    var isAccessibilityHidden = false
    var viewSpeech: (() -> (role: LoomAccessibilityRole?, label: String?))?
    var isShielded = false, pageGuarded = false, mediaPlayed = false
    var isSecret = false { didSet { if isSecret != oldValue { askAgain() } } }
    public var dragThreshold = LoomPressTravel.dragThreshold
    var accessHost: () -> (isOutside: Bool, screen: Screen?) = { (false, nil) }
    var isWithheld: (_ readsSensitive: Bool) -> Bool = { _ in false }
    var accessHitTest: () -> ((CGPoint) -> Bool)? = { nil }
    var isOutsideAccess: Bool { isAccessibilityHidden || accessHost().isOutside }
    public var inputCaptureHint: String?
    public var textFieldInset: CGFloat { get { type.textFieldInset } set { type.textFieldInset = newValue } }
    var captureHintStart: Double?
    weak var host: AnyObject?
    public var loomCallOrigin: AnyObject { host ?? self }
    var hostedTexts: [String: HostedText] = [:]
    static let hostedTextLimit = 512
    var hostFocus: ((Element?) -> Void)?
    var hostActivation: ((Element) -> Void)?
    var maySelect: (() -> Bool)?
    weak var textHost: ScreenTextHost?
    var offersSelected = true
    public var pointerCursor: ((CGPoint) -> String?)?
    var selectionRules = LoomSurfaceTextRules()
    var hostMeasure: ((Element, CGFloat) -> CGSize?)?
    var publishedSize: CGSize?
    var holdingScreen: (() -> Screen?)?
    lazy var scrollPathPage: () -> Screen? = { [weak self] in self }
    public var scrollingByTouch = false
    var movesUnderPointer = false { didSet { if movesUnderPointer, !drawing { asksForFrame() } } }
    var asksForFrame: () -> Void = { requestHostFrame(210) }
    var holdsPagerChain: Bool { hostedPage?.holdsPagerChain == true }
    private var swipePress = false
    private var pendingFieldText: [String: String] = [:]
    var holdsOldSecrets = false
    private var shown = false
    private(set) var drawing = false
    private(set) weak var frameRoot: Screen?
    public private(set) var frameNumber: UInt64 = 0
    public private(set) var scale = 1.0
    let themeListeners = LoomThemeListeners()
    struct Described: Hashable { let id: UInt64, part: UInt32 }
    var described: [Described: Access.Node] = [:]
    var slotRows: [String: [Described: Access.Node]] = [:]
    var hostedOwners = HostedOwners()
    let loadMore = LoomLoadMoreTracker()
    private var unrevealed: Element?
    private(set) weak var hostFocusTarget: Element? { didSet { if let hostFocusTarget { hostFocus?(hostFocusTarget) } } }
    private weak var spoken: Element?
    public func speak(_ element: Element?) { spoken = element }
    var wantedFocus: (id: String, selectAll: Bool)?
    var wantedShakes: [(id: String, whole: Bool, silent: Bool)] = []
    var leavesRust = false
    public var nested: [String: Screen] = [:]
    private var nestedBefore: [String: Screen] = [:]
    public private(set) var flights: Flights?
    public weak var parent: Screen?
    private(set) weak var hostElement: Element?
    private enum InputOrigin { case layout(CGPoint), pinned(UInt64, CGPoint, revision: Int) }
    private var inputOrigin = InputOrigin.layout(.zero)
    var lastInputPath: [Screen]?
    var hoveredChild: Screen?
    var hoveredHolders: [Screen] = []
    var childPointer = CGPoint.zero
    weak var pressedChild: Screen? {
        didSet {
            guard oldValue !== pressedChild, !runtime.lazyForEaches.isEmpty, let page = runtime.handle else { return }
            var paths: [ObjectIdentifier: [Value]] = [:]
            _ = page.observe([.string("keepPressedHost"), pressedChild?.hostElement.flatMap { self.runtime.pagePath(to: $0, &paths) }.map(Value.list) ?? .null])
        }
    }
    weak var draggedChild: Screen?
    public private(set) var placement = Affine()
    var slid = CGPoint.zero
    public var keyScreen: (() -> Screen?)?
    public var hasKeyboard = { true }
    public var paintsBackground = true
    var startsSourcesOnOpen = true
    private let children = ChildScreens()
    private weak var sizedBy: Screen?
    private var isOpen = false
    var holdsViews = false
    var raised: [String: RaisedLayer] = [:], lifted: [String: Screen] = [:], inLayers: [String: Screen] = [:]
    var beganNumber: UInt64?
    public var embedded: ((String) -> Screen?)? {
        didSet {
            type.measureChild = embedded == nil ? nil : { [weak self] in self?.measureChild($0, offered: $1) }
            guard isOpen else { return }
            invalidateLayout()
            requestHostFrame(211)
        }
    }
    public var emitted: ((String, [Value]) -> Bool)?
    var needsFlush: (() -> Void)?
    var handsOverFocus: ((Screen, Bool) -> Bool)?
    var typed: ((String, String, Int) -> Void)?
    var pressed: ((String, String, Range<Int>) -> Bool)?
    var submitted: ((String, String) -> Void)?
    private(set) lazy var scenes = document.uses(.scene3d) ? Scenes(self) : nil
    var wordLayers: [String: (dust: LoomDustLayer?, blink: (UInt32, Range<Double>)?)] = [:]
    private var holdsSecretInput: Bool { !secretInputs.isEmpty || painter.texts.holdsSecret || rustFieldElement?.style.secretField.isEmpty == false }
    private var permitsRustDisplay: Bool { !painter.leavesOutProtected && (!GlassHost.capturing || permitsCapture) }
    var standsLed: Bool { top.isLed && permitsRustDisplay && sequence(first: self, next: \.parent).allSatisfy { view in view.parent.map { held in held.nested.contains { $0.value === view && (held.inLayers[$0.key] ?? held.embedded?($0.key)) === view } } != false } }
    private var permitsPresentation: Bool { !painter.leavesOutProtected && permitsCapture }
    var permitsCapture: Bool { !isSecret && !isShielded && !isHeldFromCapture() && !holdsSecretInput && type.secrets.isEmpty && !holdsOldSecrets }
    private var secretInputs: [String: DesktopSecretInput] = [:] { didSet { if secretInputs.isEmpty != oldValue.isEmpty { askAgain() } } }
    private var refreshingInputs = false
    var arranged: ((CGSize, Double, Double) -> Void)?
    public var offered: (([UInt8]) -> (flags: UInt8, cursor: String?, pages: [UInt8]))?
    public var located: (([UInt8]) -> [UInt8]?)?
    private(set) var isLed = false, toldPage: UInt64?, pageLeftInput = false
    public var keyTurn: UInt8 = 0
    private var isAnswering = false
    public var title: String
    public let initialSize: CGSize

    public var runtime: LoomRustSession { session.runtime }

    public init(_ parts: Parts) {
        let images = parts.images, document = parts.document
        (self.document, title, state, updates, libraries) = (document, parts.title, parts.state, parts.updates, parts.libraries)
        (size, initialSize, opensRightToLeft, trust) = (parts.size, parts.size, parts.rightToLeft, parts.trust)
        origin = parts.origin
        (models, ownSounds) = (parts.models, parts.sounds)
        (theme, self.images, environment, clock) = (parts.theme, images, parts.environment, parts.clock)
        shade = parts.background ?? document.meta["background"]?.asString
        (tooltips, type) = (Tooltips(clock), Typesetter(palette: theme, images: images))
        painter = Painter(type: type, images: images, document: document)
        environment.type = type
        environment.symbols = { images.drawsSymbol($0) }
        (painter.nativeControls, painter.isFixture) = (parts.nativeControls, parts.isFixture)
        dress(nil)
        images.isLed = { [weak self] in self?.isLed == true }
    }

    public convenience init(document: Document, title: String, size: CGSize, state: [String: Value], rightToLeft: Bool = false, palette: Palette? = nil, images: Images? = nil, libraries: LoomLibraries = .standard, trust: LoomTrust = .app, fallback: LoomEnvironment? = nil) throws {
        let clock = Clock(), environment = Environment()
        environment.fallback = fallback
        var parts = Parts(document: document, title: title, size: size, theme: palette ?? Palette(isDark: false), images: images ?? Images(),
                          environment: environment, libraries: clock.install(in: libraries, for: document), clock: clock)
        (parts.trust, parts.state, parts.rightToLeft) = (trust, state, rightToLeft)
        self.init(parts)
    }

    public func change(_ animation: Double, _ body: (LoomRustSession) -> Void) {
        if animation > 0 { runtime.animateNextFlush(animation) }
        body(runtime)
    }

    func wear(_ palette: Palette) {
        let keepsLayout = !isOpen || palette.hasFonts(of: theme)
        theme = palette
        dress(tokenState)
        if !keepsLayout { runtime.invalidateAllLayout() }
    }

    private func follow(scale: Double) {
        guard scale != self.scale else { return }
        self.scale = scale
        themeListeners.notify()
    }

    private func invalidateLayout() {
        runtime.invalidateAllLayout()
        let parent = sizedBy
        sizedBy = nil
        parent?.invalidateLayout()
    }

    private func prepare(_ child: Screen, for e: Element) {
        if !child.keepsTheme, LoomChildDocumentPolicy.shouldApplyTheme(previous: child.themeIdentity, next: themeIdentity) { child.wear(theme) }
        children.write(e, to: child)
    }

    private func measureChild(_ e: Element, offered: CGSize) -> CGSize? {
        guard !ChildScreens.takesOffer(e, offered), let child = embedded?(Painter.source(e)) else { return nil }
        prepare(child, for: e)
        child.sizedBy = self
        child.follow(scale: scale)
        child.session.engine.scale = CGFloat(scale)
        child.session.engine.interfaceScale = session.engine.interfaceScale
        let result = child.session.size(maxWidth: offered.width)
        child.syncInputs()
        return result
    }

    private func dressByState() -> Bool {
        let tokens = document.meta["tokensState"]?.asString.flatMap { runtime.value(of: $0) }
        guard tokens != tokenState else { return false }
        dress(tokens)
        return true
    }

    private func dress(_ state: Value?) {
        tokenState = state
        var palette = theme
        palette.apply(tokens: [document.meta["tokens"], state])
        type.palette = palette
        background = shade == "clear" ? palette.ink(.token("background"), "background") : palette.ink(shade.flatMap { ColorRef(string: $0) }, "background")
        themeListeners.notify()
    }

    func installed(in libraries: LoomLibraries) -> LoomLibraries {
        var installed = libraries
        if OverlayEffects.uses(document) { installed = overlayEffects.install(in: installed, for: document) }
        if let scenes { installed = scenes.install(in: installed) }
        return installed
    }

    private func open() -> LoomLayoutSession {
        let clock = clock, installed = installed(in: libraries)
        let state = rightToLeft ? state.merging(["env.rtl": .bool(true)]) { $1 } : state
        let made = LoomLayoutSession(document: document, state: SystemDisplay.settings.seeded(state, for: document), measurer: type, environment: environment,
                                     libraries: installed, trust: trust, maximumElements: maximumElements, visibleRowsOnly: true,
                                     windowClock: ({ clock.now }, { clock.media }, { clock.elapsed }), imageSizes: environment.imageSize, pageRules: pageRules)
        (made.engine.rightToLeft, made.hostRules.buildsRowsAheadLater) = (rightToLeft, true)
        made.engine.holdsHiddenPages = made.runtime.hasPagers && !made.runtime.hasGeometryBindings
        if let publishedSize { _ = made.runtime.handle?.observe([.string("keepViewSize"), .double(publishedSize.width), .double(publishedSize.height)]) }
        made.runtime.actionTimerClock = { [weak self] in self?.isLed == true ? {} : self?.timer($0, $1, $2) }
        made.runtime.submitsSecret = { [weak self] in self?.submitSecret($0, $1) }
        made.runtime.answersWindow = { [weak self] in self?.answerWindow($0) }
        made.runtime.delegate = self
        SystemDisplay.adopt(made.runtime, given: state)
        if document.meta["requires"] == nil, !document.handlers.contains(where: { $0.name == Document.openingMetaHandler }) {
            self.state = [:]
        }
        painter.follow(made)
        openedSession = made
        if startsSourcesOnOpen { made.runtime.activateSources() }
        isOpen = true
        return made
    }

    public func loomRuntime(_ runtime: LoomRustSession, emitted name: String, args: [Value]) {
        if let emitted, emitted(name, args) { return }
        Log.note("event \(name)(\(args.map(\.text).joined(separator: ", ")))")
    }

    public func loomRuntimeNeedsFlush(_ runtime: LoomRustSession) {
        if isRinging, !runtime.awaitsFlush { return }
        if let needsFlush { needsFlush() } else if updates.isEmpty { redraw(52) }
    }

    public func loomFrames(maxFps: Double, _ tick: @escaping (Double) -> Void) -> () -> Void {
        redraw(53)
        let id = clock.frames.add(maxFps: maxFps, initialTimestamp: drawing ? clock.advanced : nil, tick: tick)
        return { [weak clock] in clock?.frames.remove(id) }
    }

    public func loomRuntimeWillScheduleActions(_ runtime: LoomRustSession) { LeftTimers.follow(self) }

    public func frame(_ size: CGSize, scale: Double, time: Double, on canvas: Canvas = .empty) {
        placement = Affine()
        frame(size, scale: scale, time: time, on: canvas, visible: .everywhere, rootScreen: self, number: frameNumber &+ 1)
    }

    private var presentsMedia = false
    private lazy var hasFireTimer = document.has(.fireTimer)
    private func supplyTimerWall(_ roots: [Value] = []) {
        runtime.dirty = true
        _ = runtime.handle?.observe([.string("timerWall"), .double(painter.wall())] + roots)
    }
    private func supplyPresentedWall(_ child: Screen) {
        let roots = raised.values.compactMap { $0.screen === child ? $0.presented?.element : nil }
        child.presentsMedia = child.document.has(.media)
        if child.hasFireTimer || child.presentsMedia { child.supplyTimerWall([.list(child.hostedPage?.handles(roots).map { .int($0.id) } ?? [])]) }
    }
    private func beginFrame(_ size: CGSize, scale: Double, time: Double, rootScreen: Screen, number: UInt64) {
        let resumingFrames = frameRoot !== rootScreen || number &- frameNumber > 1
        (frameRoot, frameNumber) = (rootScreen, number)
        arranged?(size, scale, time)
        (self.size, shown) = (size, true)
        follow(scale: scale)
        drawing = true
        if resumingFrames { runtime.pauseFrames(for: time - clock.advanced) }
        clock.advance(to: time, resumingFrames: resumingFrames, with: rootScreen.clock, holdsTimers: clockHoldsTimers)
        if bell != nil, !keepsTimers { advanceTimers(to: clock.elapsed) }
        if hasFireTimer || presentsMedia { supplyTimerWall(); presentsMedia = false }
        if rootScreen === self { flights?.step(at: time, in: self) }
        followFlights(of: rootScreen)
        if holdsOldSecrets || type.needsSweep { type.sweep() }
        if holdsSecretInput || !pendingFieldText.isEmpty || holdsOldSecrets {
            takeUpdates(in: size)
            relayout()
        }
        if !type.secrets.isEmpty && !permitsRustDisplay {
            if hostedPage == nil { _ = updateHostedPage(size, scale: scale, time: time) }
            bindPrivateText(time)
        }
    }

    func frame(_ size: CGSize, scale: Double, time: Double, on canvas: Canvas, visible: Area, rootScreen: Screen, number: UInt64) {
        beginFrame(size, scale: scale, time: time, rootScreen: rootScreen, number: number)
        defer { drawing = false }
        if parent == nil { GlassClock.frame(time) }
        painter.reducesMotion = reducesMotion
        guard drawRustPage(size, scale: scale, time: time, canvas: canvas) else { return }
        finishRustPage(at: time)
    }

    var pinsLag: Bool { painter.rowPins?.lags == true || nested.values.contains(where: \.pinsLag) }

    var shownDocuments: [String: Screen] { nested.merging(nestedBefore) { now, _ in now } }
    var hosting: (parent: Screen, element: Element)? { parent.flatMap { parent in hostElement.map { (parent, $0) } } }

    public var showsMenu: Bool { painter.menu != nil || openMenu != nil }

    func isIn(_ window: LoomRenderWindow) -> Bool {
        shown && (window.screen === self || parent.map { parent in parent.isIn(window) && parent.shownDocuments.values.contains { $0 === self } } == true)
    }

    package var isInWindow: Bool { isIn(RenderWindows.current) || RenderWindows.all.contains { isIn($0) } }

    func isDrawn(with window: Screen) -> Bool { frameRoot === window && frameNumber == window.frameNumber }

    func openFlights() -> Flights {
        if let flights { return flights }
        let opened = Flights()
        take(opened)
        return opened
    }

    private func followFlights(of root: Screen) { painter.flights = root.flights.flatMap { $0.isIdle ? nil : $0 } }

    public func take(_ flights: Flights) { self.flights = flights }

    var isHeldFromCapture: () -> Bool = { false }
    var showsGuarded: Bool {
        !permitsCapture || pageGuarded || nested.values.contains(where: \.showsGuarded) || movesGuarded
    }
    var movesGuarded: Bool {
        painter.flights?.airborne(in: self).contains(where: { protects(around: $0, subtree: true) }) == true
            || raised.values.contains { layer in layer.presented.map { !$0.isForeground && layer.screen.protects(around: $0.element, subtree: true, upTo: self) } == true }
    }

    func updateLayers(_ next: Value, replacing previous: Value?) {
        guard next != previous else { return }
        if updates["views"] == nil { previousLayers = previous }
        updates["views"] = next
    }

    func layerPatches(_ next: Value) -> [LoomListOp]? {
        guard let before = previousLayers?.asList, let after = next.asList, before.count == after.count, LoomListOps.enabled else { return nil }
        var changes: [LoomListOp] = []
        for i in after.indices {
            guard case let .record(a) = before[i], case let .record(b) = after[i] else { return nil }
            if a.sameStorage(as: b) { continue }
            guard let key = a["id"], b["id"] == key else { return nil }
            if let op = LoomListMerge.diffUpdateOp(key: key, old: before[i], new: after[i], at: i) { changes.append(op) }
        }
        return changes
    }

    func takeUpdates(in size: CGSize? = nil) {
        for (name, value) in updates {
            if name == "views", let ops = layerPatches(value), ops.isEmpty || runtime.applyListOps(name, ops) { continue }
            runtime.set(name, value)
        }
        (updates, previousLayers) = ([:], nil)
        if let size, publishedSize != size { publishedSize = size; runtime.publishViewSize(size) }
    }

    public func measure(width: CGFloat, limit: CGFloat, inset: CGFloat, scale: Double, time: Double) -> (height: CGFloat, list: Element?) {
        session.engine.holdsHiddenPages = false
        let (_, list) = fitList(in: CGSize(width: width, height: limit), inset: inset, scale: scale, time: time)
        return (session.engine.measurePage(runtime, CGSize(width: width, height: .infinity)).height, list)
    }

    public func preparePage(scale: CGFloat) -> Bool {
        guard let view = hostingView else { return false }
        let window = RenderWindows.all.first { $0.stage?.window === view.window } ?? RenderWindows.current
        if !shown, let screen = window.screen { clock.advance(to: screen.clock.now, resumingFrames: true, joining: true) }
        return updateHostedPage(view.bounds.size, scale: scale, time: clock.now) == nil
    }

    private(set) weak var fittedList: Element?

    public func fitList(in room: CGSize, inset: CGFloat, scale: Double, time: Double) -> (root: Element, list: Element?) {
        if !shown {
            clock.advance(to: time, resumingFrames: true, joining: true)
            if bell != nil, !keepsTimers { advanceTimers(to: clock.elapsed) }
        }
        takeUpdates()
        keepElements()
        session.engine.scale = CGFloat(scale)
        session.engine.interfaceScale = RenderWindows.current.interfaceScale
        let viewport = CGSize(width: room.width, height: shown ? size.height : room.height)
        wakeHostedPage()
        let root = layout(in: viewport)
        let (list, changed) = session.insetTopLists(by: inset) { window($0).apply(.zero).y < 1 }
        fittedList = list
        return (changed && list != nil ? layout(in: viewport) : root, list)
    }

    private func keepElements() {
        session.keptElements = [hostRow, pressedChild?.hostElement, focused, painter.selection?.element, gestures.magnifyTarget, gestures.rotateTarget, painter.dragged, painter.bar.held].compactMap { $0 }
            + painter.swipes.elements
    }

    private func hosts(_ child: Screen) -> Bool {
        child.hostElement.map { fieldIsVisible($0) && embedded?(Painter.source($0)) === child } == true
    }

    public func isBusy(_ e: Element) -> Bool { runtime.hasBusy && e.isInBusySubtree || hosting.map { $0.parent.isBusy($0.element) } == true }

    func wakeForHit() {
        guard !drawing else { return }
        if drawsRustPage, hostedPage?.holdsLists == true || runtime.hasDeferredRust || runtime.root.frame.isEmpty { wakeHostedPage() }
        finishOpening()
    }

    public func hit(_ p: CGPoint, _ match: (Element) -> Bool) -> (element: Element, local: CGPoint)? {
        wakeForHit()
        guard let found = uncoveredHit(p, { e, _ in match(e) }), !isBusy(found.element) else { return nil }
        return found
    }

    private func uncoveredHit(_ p: CGPoint, _ match: (Element, CGPoint) -> Bool) -> (element: Element, local: CGPoint)? {
        hitTargets(p, query: "hitUncovered", match)
    }

    private func pressTarget(_ p: CGPoint, _ match: (Element) -> Bool) -> (element: Element, local: CGPoint)? {
        guard let found = uncoveredHit(p, { match($0) && ($0.kind != .codeField || Self.codeCell(of: $0, at: $1) != nil) }), !isBusy(found.element) else { return nil }
        return found
    }

    private func hostTargets(_ p: CGPoint) -> (bar: UInt64, planes: UInt64, children: LoomRustReader)? {
        if !drawing && !drawsRustPage { finishOpening() }
        let query: [Value] = [.string("hostTargets"), .double(p.x), .double(p.y), .null, .list(missedLayers(p))]
        guard var hits = runtime.request(query, observing: true),
              let bar = hits.integer(8), let planes = hits.integer(4) else { return nil }
        return (bar, planes, hits)
    }

    func barHits(at p: CGPoint) -> Element? {
        guard painter.bar.canShow, let id = hostTargets(p)?.bar, id != .max, hosting.map({ $0.parent.isBusy($0.element) }) != true else { return nil }
        return runtime.projectedElement(instance: id)
    }

    private func hitTargets(_ p: CGPoint, query: String = "hitTargets", _ match: (Element, CGPoint) -> Bool) -> (element: Element, local: CGPoint)? {
        if !drawing { finishOpening() }
        guard var hits = runtime.request([.string(query), .double(p.x), .double(p.y)], observing: true) else { return nil }
        while let id = hits.integer(8), let node = hits.count(), let x = hits.double(), let y = hits.double() {
            guard let element = runtime.projectedElement(instance: id), element.node == Int32(truncatingIfNeeded: node) else { continue }
            let local = CGPoint(x: x, y: y)
            if element.kind == .media, !hostInHitShape(element, local) { continue }
            if painter.rowPins?.awaitingPlacement == true, Self.chain(element).contains(where: { $0.style.hasRowPin }) { continue }
            if match(element, local) { return (element, local) }
        }
        return nil
    }

    public static func interactive(_ e: Element) -> Bool {
        if Field.takes(e) { return Field.opens(e) }
        return e.kind == .colorPicker || e.kind == .timePicker || e.isInteractive
    }

    public static let repeatedText: UInt32 = 9

    static func pointerModifiers(_ mask: UInt32) -> LoomModifierFlags {
        ([(1, .shift), (8, .command), (4, .option), (2, .control)] as [(UInt32, LoomModifierFlags)]).reduce([]) { mask & $1.0 != 0 ? $0.union($1.1) : $0 }
    }

    static func modifiers(_ mask: UInt32) -> Value { pointerModifiers(mask).names }

    static func flags(_ mask: UInt32) -> LoomModifierFlags {
        pointerModifiers(mask & (mask & 24 == 16 ? 5 : 7) | (mask & 16) >> 1)
    }

    static func mask(_ flags: LoomModifierFlags) -> UInt32 {
        let command: UInt32 = LoomSystem.current == .mac || flags.contains(.control) ? 24 : 18
        return ([(.shift, 1), (.control, 2), (.option, 4), (.command, command)] as [(LoomModifierFlags, UInt32)]).reduce(0) { flags.contains($1.0) ? $0 | $1.1 : $0 }
    }


    private static func enabledText(_ e: Element) -> Bool { e.kind == .text && !e.style.disabled }

    private static func outranksText(_ e: Element) -> Bool {
        [.colorPicker, .timePicker, .codeField, .keyEntry, .tokenField, .searchField].contains(e.kind) || e.kind == .textField && !e.style.disabled
    }

    private func takesText(_ e: Element) -> Bool {
        Self.enabledText(e) || !e.style.id.isEmpty && e.style.id == document.meta["textInteractionOccluder"]?.asString
    }

    func link(at p: CGPoint) -> (Element, String)? {
        pointed(at: p).flatMap { found in found.text.link.map { (found.element, $0.target) } }
    }

    private func pointed(at p: CGPoint) -> (element: Element, text: PointedText)? {
        guard let (e, local) = hit(p, takesText), e.kind == .text, let text = hostedPage?.text(e, at: local) else { return nil }
        return (e, text)
    }

    func open(link: String) { RenderWindows.current.open(link: link) }

    private func finishPointer(at time: Double, places: (Int, Int, Int?, Bool), drawsAgainSoon: Bool) {
        if places != drawnPlaces || places.3 {
            if places.3 || drawnPlaces.2 != nil || (places.0, places.1) != (drawnPlaces.0, drawnPlaces.1) { frameRoot?.stirred = true }
        }
        if places.1 != drawnPlaces.1 && document.hasScrollPaths { movesUnderPointer = true }
        drawnPlaces = places
        (drawnPointer, drawnDue, awaitsFrame) = (pointerLook, clock.next, false)
        if let slot = pressedChild?.hostElement, isBusy(slot) { settlePress(endsScrub: false) }
        if let child = pressedChild, !nested.values.contains(where: { $0 === child }) {
            if hosts(child) { child.cancelReorder(); child.releaseBar() }
            else { settlePress(endsScrub: false) }
        }
        for child in nestedBefore.values where !nested.values.contains(where: { $0 === child }) { child.cancelScroll(); child.releaseKeys() }
        nestedBefore = [:]
        let rowsChanged = hoveredRows != session.rowGeneration, gone = screensToExit.filter { !isNested($0) }
        hoveredRows = session.rowGeneration
        if !gone.isEmpty {
            forget(gone)
            gone.forEach { $0.exit() }
            hoverAfterScroll(childPointer)
        } else if let pointer, rowsChanged { hoverAfterScroll(pointer) }
        let looksAgain = movesUnderPointer && pressedChild == nil
        if looksAgain { movesUnderPointer = false }
        let followersMoved = painter.scrollPaths?.moved == true || nested.values.contains { $0.painter.rowPins?.moved == true || $0.painter.scrollPaths?.moved == true }
        if looksAgain || followersMoved, let p = hoveredChild == nil ? pointer : childPointer { hoverAfterScroll(p) }
        if let p = hoveredChild == nil ? pointer ?? tooltips.pointer : childPointer {
            if cursorChecks.isDue(at: p, time: time, drawsAgainSoon: drawsAgainSoon) {
                if stirred, pressedChild == nil, restsUnderPointer, !top.showsMenu, !isUnderMenu { lookAgain(at: p) }
            }
        }
        if parent == nil, pointer != nil || hoveredChild != nil { RenderWindows.current.show(cursor: pointerCursorKind) }
    }

    private var pointerLook: PointerLook { PointerLook(painter, at: pointer, tooltip: tooltips.current()) }

    var pointerChangesPicture: Bool {
        pointerLook != drawnPointer || (clock.next ?? .infinity) < (drawnDue ?? .infinity)
    }

    private func hostedHover(_ p: CGPoint, content: Bool, modifiers: UInt32) {
        guard hearsPointer else { return }
        hostedPointer([[.int(2), .double(p.x), .double(p.y), .null, .bool(content)]], at: p, modifiers: modifiers)
        followCursor(p)
    }

    func hover(_ point: CGPoint?, leavingAt: CGPoint? = nil, cause: LoomHoverHandler.Cause? = .content, redraws: Bool = true, relights: Bool = true) {
        // Text held by the pointer lights up nothing that comes under it.
        let relights = relights && rustDragWindow == nil
        if drawsRustPage, let cause, !painter.bar.isFrozen {
            if let p = point, cause == .move || runtime.hoverHandlers || document.uses(.onScrub, .onTextAction) {
                hostedHover(p, content: cause == .content, modifiers: scrollModifiers)
            } else if point == nil {
                let exit: [Value] = leavingAt.map { [.double($0.x), .double($0.y)] } ?? []
                hostedPointer([[.int(2)], [.int(2), .null] + exit], at: .zero, modifiers: 0)
            }
        }
        if let point, !hearsPointer {
            aimTooltip(at: point, PageLook(self, at: point), isActive: RenderWindows.isActive)
            if pointerChangesPicture { requestHostFrame(176) }
            return
        }
        if point == nil { shownCursor = nil }
        var acted = redraws
        pointer = point
        let p = showBar(point.flatMap { barHits(at: $0) }) ? nil : point, look = p.flatMap { PageLook(self, at: $0) }
        aimTooltip(at: p, look)
        if relights { (painter.hoverColored, painter.hoverContent) = (look?.color, look?.content) }
        if cause != nil {
            if scenes?.hover(p) == true { acted = true }
        }
        if !awaitsFrame { awaitsFrame = acted || pointerChangesPicture }
        if awaitsFrame { RenderWindows.current.redraw(55) }
    }

    public func child(_ p: CGPoint) -> Screen? {
        guard !nested.isEmpty, hosting.map({ $0.parent.isBusy($0.element) }) != true,
              let targets = hostTargets(p), !painter.bar.canShow || targets.bar == .max else { return nil }
        var hits = targets.children
        while let id = hits.integer(8), let flags = hits.byte() {
            let element = runtime.projectedElement(instance: id)
            if flags & 8 != 0 {
                guard let x = hits.double(), let y = hits.double() else { return nil }
                if let e = element, let child = nested[Painter.source(e)], child.hostElement === e {
                    let inner = Painter.inner(CGRect(origin: .zero, size: e.frame.size), e.style.padding)
                    let hit = child.placement.apply(CGPoint(x: x - inner.minX, y: y - inner.minY))
                    if let at = placement.inverse?.apply(hit) {
                        child.inputOrigin = .pinned(id, CGPoint(x: at.x - p.x, y: at.y - p.y), revision: painter.rowPins?.motionRevision ?? 0)
                    }
                }
            }
            guard flags & 16 == 0, let e = element else { continue }
            let takes = screen(in: e, takes: p)
            if !takes, flags & 2 == 0 { continue }
            let source = Painter.source(e)
            guard flags & 4 == 0, let child = nested[source] ?? raised[source]?.screen ?? lifted[source],
                  takes || !(child.passesThroughNonInteractive || child.ignoresPointer) || nested[source] !== child else { return nil }
            return child
        }
        return nil
    }

    private func pagePart(_ plane: RaisedPlane?) -> UInt32? {
        guard let plane else { return 1 }
        if plane == .view { return document.uses(.aboveNatives) ? 2 : nil }
        return raisedScrolls.firstIndex { $0 == plane.host }.map { UInt32($0 + 3) }
    }

    private func takesPointer(_ p: CGPoint, part: UInt32) -> Bool {
        hosting.map { $0.parent.isBusy($0.element) } != true && (hostTargets(p)?.planes ?? 0) & (1 << part) != 0
    }

    private func screen(in e: Element, takes p: CGPoint) -> Bool {
        guard e.kind == .media else { return false }
        let source = Painter.source(e), layer = raised[source]
        guard let child = layer?.screen ?? lifted[source] ?? nested[source] else { return false }
        if let presented = layer?.presented { return presented.isForeground && presented.takes(p) }
        let local = child.local(p), takes: Bool
        if case let .scroll(scroll)? = layer?.plane { takes = child.hostTakesRaised(local, over: scroll) }
        else if layer != nil || lifted[source] != nil { takes = child.pagePart(layer?.plane).map { child.takesPointer(local, part: $0) } == true }
        else { takes = !child.ignoresPointer && (!child.passesThroughNonInteractive || child.takesPointer(local, part: 0) || child.child(local) != nil) }
        return takes && child.isReached?(local) != false
    }

    public func local(_ p: CGPoint) -> CGPoint {
        var point = p
        if let parent, let hostElement {
            switch inputOrigin {
            case let .pinned(_, delta, _):
                point = CGPoint(x: p.x + delta.x, y: p.y + delta.y)
            case let .layout(at):
                let origin = parent.window(hostElement).apply(.zero)
                point = CGPoint(x: p.x + (at.x - origin.x), y: p.y + (at.y - origin.y))
            }
        }
        return beforePress(placement.inverse?.apply(parent?.placement.apply(point) ?? point) ?? p)
    }

    private func primaryChild(at p: CGPoint) -> Screen? {
        guard let child = child(p) else { return nil }
        return painter.swipes.open != nil && hostedPage?.liesOnOpenRow(p) == true ? nil : child
    }

    func preparePress(at p: CGPoint, button: UInt32) -> Bool {
        let target = button == 0 ? primaryChild(at: p) : child(p)
        if button == 0 { pressedChild = target }
        if button == 0, barHits(at: p) != nil || hostKeepsFocus(at: p) { return true }
        let childKeepsFocus = target.map { $0.preparePress(at: $0.local(p), button: button) } ?? false
        if target == nil, !hostTakesFocus, (hit(p) { Field.takes($0) }?.element ?? inputNear(p)) == nil { return true }
        guard button == 0, runtime.declinesFocus, let (e, _) = hit(p, { e in
            e.style.declinesFocus || e.isPointerControl(isInteractive: Self.interactive)
                || self.screen(in: e, takes: p)
        }) else { return childKeepsFocus }
        return e.style.declinesFocus || (e.kind == .media && childKeepsFocus && nested[Painter.source(e)] === target)
    }

    private func blur(keepingFocus: Bool = false, keepingSelection: Bool = false) {
        if !keepingSelection { painter.selection = nil }
        closeOwnMenu()
        if !keepingFocus { focus(nil) }
        for child in nested.values { child.blur(keepingFocus: keepingFocus) }
    }

    func closeSwipes(except child: Screen? = nil) -> Bool {
        nested.values.filter { $0 !== child }.reduce(closeSwipe()) { $1.closeSwipes() || $0 }
    }

    @discardableResult
    func closeSwipe() -> Bool {
        if painter.swipes.tracks { dropRustSwipe() }
        return painter.swipes.close()
    }

    public func strip(at p: CGPoint) -> Element? {
        hit(p) { $0.kind == .hscroll && !$0.isPager && $0.contentSize.width > $0.frame.width + 1 || scrollsTitles($0) }?.element
    }

    private var restsUnderPointer: Bool {
        heldCursor == nil && !rustHoldsRow && !painter.bar.isPressed
    }

    var highlighted: Element? { painter.hoverColored }

    private func yieldToRow() {
        if !buttonPressCancelled, isLiftingRow { clearRowPress() }
    }

    func clearRowPress() {
        cancelLongPress()
        buttonPressCancelled = true
    }

    @discardableResult
    func cancelTextDrag() -> Bool {
        var cancelled = false
        for child in nested.values where child.cancelTextDrag() { cancelled = true }
        if rustDragWindow != nil {
            if isRustTyping { rustKey("escape", modifiers: 0, window: nil) }
            rustDragWindow = nil
            return true
        }
        return cancelled
    }

    func cancelTabSelection() -> Bool {
        guard rustHoldsTab else { return false }
        hostedPointer([[.int(7)]], at: .zero, modifiers: 0)
        requestHostFrame(222)
        return true
    }

    @discardableResult
    func cancelReorder() -> Bool {
        var cancelled = false
        for child in nested.values where child.cancelReorder() { cancelled = true }
        if cancelTabSelection() { cancelled = true }
        guard rustHoldsRow, !releasedRow else { return cancelled }
        if !isLiftingRow { _ = hostedMove(gestures.pressedPoint, held: true, modifiers: 0) }
        let lifted = isLiftingRow
        hostedPointer([[.int(7)]], at: .zero, modifiers: 0)
        guard lifted, !rustHoldsRow else { return cancelled }
        if !buttonPressCancelled { clearRowPress() }
        requestHostFrame(223)
        return true
    }

    package var heldElement: Element? { painter.dragged }

    public func releaseCursor() { heldCursor = nil }

    public func settlePress(endsScrub: Bool = true) {
        settlePress(at: nil, endsScrub: endsScrub)
    }

    func settlePress(at point: CGPoint?, endsScrub: Bool = true) {
        if let point {
            gestures.pressedPoint = point
            hostedPointer([[.int(1), .double(point.x), .double(point.y), .null, .bool(true), .bool(true)]], at: point, modifiers: 0)
        } else { hostedPointer([[.int(7), .bool(endsScrub)]], at: .zero, modifiers: 0) }
        releaseCursor()
        cancelLongPress()
        cancelTextDrag()
        bodyPointer(.cancel, .zero)
        if swipePress { swipePress = false; wakeHostedPage() }
        buttonPressCancelled = true
        releaseBar()
        (selectingText, selectionGrew) = (false, false)
        cancelReorder()
        cancelPressedChild(endsScrub: endsScrub)
    }

    private func cancelPressedChild(endsScrub: Bool = true) {
        let child = pressedChild
        pressedChild = nil
        child?.settlePress(endsScrub: endsScrub)
    }

    func cancelLongPress() {
        longPress?()
        longPress = nil
        pendingRowPress = nil
    }

    public var reducesMotion: Bool { runtime.value(of: "env.reduceMotion")?.isTruthy == true || LoomStandardLibrary.reduceMotion }

    private func offerSelection() {
        defer { selectionGrew = false }
        guard let offer = Self.offerSelection else { return }
        if selectingText || selectionGrew {
            if offersSelected, let selected = ownSelectedText { offer(selected) }
        }
    }

    private func select(_ p: CGPoint, clicks: Int, extending: Bool) -> Bool {
        if let selected = painter.selection, !selected.isEmpty, let text = selected.element, let pressed = hit(p, Self.interactive)?.element,
           textHost?.keepsTextSelection(in: text, pressing: pressed) == true || hostedPage?.selection(pressed, [.int(TextSelection.keep)]) != nil { return false }
        let found = hit(p) { takesText($0) || Self.interactive($0) }.flatMap { $0.element.style.selectable && Self.enabledText($0.element) ? $0 : nil }
        let pressed = pressTarget(p, Self.outranksText) == nil ? found : nil
        if extending, maySelect?() != false, let selection = painter.selection, let e = selection.element, let local = inside(p, of: e) {
            let isOnText = pressed?.element === e
            if isOnText || !selection.isEmpty {
                if let grown = hostedPage?.select(e, at: local, TextSelection.grow, selection.range, on: p)?.text { painter.selection = grown }
                if isOnText { selectionGrew = true }
                return isOnText
            }
        }
        painter.selection = nil
        guard maySelect?() != false, let (e, local) = pressed else { return false }
        painter.selection = hostedPage?.select(e, at: local, max(1, clicks), clicks > 1 ? type.hosted(e)?.text(at: local, in: e).link?.range : nil)?.text
        guard painter.selection != nil else { return false }
        selectingText = true
        return clicks > 1
    }

    public var selectedText: String? {
        if maySelect?() != false, let ownSelectedText { return ownSelectedText }
        return nested.values.lazy.compactMap(\.selectedText).first
    }

    var ownSelectedText: String? { painter.selection?.isEmpty == false ? hostedPage?.selectedText : nil }

    var copyingScreen: Screen? {
        if textHost?.holdsHostedTextSelection == true || maySelect?() != false && painter.selection?.isEmpty == false { return self }
        return nested.values.lazy.compactMap(\.copyingScreen).first
    }

    func copy(_ text: String, ofSelection: Bool) {
        if textHost?.takesCopy(text, ofSelection: ofSelection) != true, !text.isEmpty { _ = Self.copyVisible(text) }
    }

    private func inputNear(_ p: CGPoint) -> Element? {
        guard let e = hit(p, { _ in true })?.element, e !== runtime.root else { return nil }
        return LoomInputLookup.near(e) { Field.takes($0) && !$0.style.disabled && !isBusy($0) ? $0 : nil }
    }

    func currentValue(_ style: ElementStyle) -> Double {
        guard let slot = style.binding, runtime.document.state.indices.contains(Int(slot)) else { return style.value }
        return runtime.slotValue(Int(slot)).asDouble ?? 0
    }

    public func pick(_ e: Element, _ index: Int) {
        hostActivation?(e)
        if Double(index) != currentValue(e.style) { change(e, .int(index)) }
        if let action = e.style.onTap { runtime.perform(action: action, on: e, arguments: [.int(index)], directInput: true) }
    }

    public func change(_ e: Element, _ value: Value) {
        if let slot = e.style.binding { runtime.set(slot: Int(slot), value) }
        if let action = e.style.onChange { runtime.perform(action: action, on: e, arguments: [value], directInput: true) }
        requestHostFrame(233)
    }

    func local(_ p: CGPoint, in e: Element) -> CGPoint? {
        guard painter.isTilted(e) else { return layer(e).inverse?.apply(p) }
        let shift = CGPoint(x: e.frame.minX - e.layerFrame.minX, y: e.frame.minY - e.layerFrame.minY)
        return inside(p, of: e).map { CGPoint(x: $0.x + shift.x, y: $0.y + shift.y) }
    }

    func inside(_ p: CGPoint, of e: Element) -> CGPoint? { hostedPage != nil && (painter.swipes.holds(e) || painter.isTilted(e)) ? rustPoint(p, in: e) : window(e).inverse?.apply(p) }

    public func opensTextMenuOfHost(at p: CGPoint) -> Bool {
        if let child = child(p) { return child.opensTextMenuOfHost(at: child.local(p)) }
        guard menu(p, ofHostOnly: true) else { return false }
        parent?.underPointer.filter { $0 !== self }.forEach { $0.painter.selection = nil }
        return true
    }

    func menu(_ p: CGPoint, ofHostOnly: Bool = false) -> Bool {
        if let hit = textActionHit(at: p) {
            if let e = hit.element, painter.selection?.isEmpty == false, let local = inside(p, of: e), hostedPage?.isSelected(e, at: local) == true,
               let pointed = hostedPage?.text(e, at: local), textHost?.opensTextMenu(e, at: local, pointed, anywhere: textMenuKind(e, pointed) == .anywhere) == true {
                hideTooltips()
                return true
            }
            if ofHostOnly { return false }
            hit.perform("menu", in: runtime)
            return true
        }
        let occluder = document.meta["textInteractionOccluder"]?.asString ?? ""
        var covered = false, pointed: PointedText?, hostOnly = ofHostOnly
        wakeForHit()
        let found = uncoveredHit(p) { e, local in
            covered = covered || !e.style.id.isEmpty && e.style.id == occluder
            return e.opensMenu || Field.takes(e) && e.kind != .keyEntry && !e.style.disabled || !covered && offersCopy(e, at: local, &pointed)
        }
        guard var (e, local) = found, !isBusy(e) else { return !ofHostOnly && startsRightDrag(at: p) }
        if e.kind == .text, !e.opensMenu {
            let answered = pointed.flatMap { openCopyMenu(e, $0, local, p, ofHostOnly: ofHostOnly) }
            if answered == true { return true }
            if hostOnly, answered == nil { return false }
            guard let owner = e.menuOwner else { return startsRightDrag(at: p) || hostOnly }
            (e, local, hostOnly) = (owner, inside(p, of: owner) ?? .zero, false)
        }
        if hostOnly { return false }
        guard let action = e.style.onMenu else { editMenu(e, p); return true }
        guard !yields(e, at: p) else { return false }
        if !startsRightDrag(at: p) { showMenu(e, action, local, p) }
        return true
    }

    public func showMenu(_ e: Element, _ action: Int32, _ local: CGPoint, _ p: CGPoint) {
        menuPoint = p
        var arguments: [Value] = []
        if e.style.menuPoint {
            let at = e.kind == .segments ? self.local(p, in: e) : nil
            let segment = at.flatMap { LoomSegmentsGeometry.slot(at: $0.x, frames: segmentFrames(of: e)) }
            arguments = [.double(Double(local.x)), .double(Double(local.y)), .double(Double(p.x)), .double(Double(p.y)), .int(segment ?? -1)]
        }
        runtime.perform(action: action, on: e, arguments: arguments, directInput: true)
        requestHostFrame(235)
    }

    private func textMenuKind(_ e: Element, _ pointed: PointedText?) -> LoomTextMenuKind? { LoomTextMenuKind.of(e) { pointed?.hasLinks == true } }

    private func offersCopy(_ e: Element, at local: CGPoint, _ pointed: inout PointedText?) -> Bool {
        guard e.kind == .text, maySelect?() != false, e.style.secretText.isEmpty else { return false }
        pointed = hostedPage?.text(e, at: local)
        return textMenuKind(e, pointed) != nil
    }

    private func openCopyMenu(_ e: Element, _ pointed: PointedText, _ local: CGPoint, _ p: CGPoint, ofHostOnly: Bool) -> Bool? {
        guard pointed.isInside, !pointed.touchesSpoiler else { return nil }
        if ofHostOnly, let held = hostedPage?.selection(e) { painter.selection = held.text }
        let anywhere = textMenuKind(e, pointed) == .anywhere
        if let opened = textHost?.opensTextMenu(e, at: local, pointed, anywhere: anywhere) {
            if opened { hideTooltips() }
            return opened
        }
        if ofHostOnly { return nil }
        let link = pointed.link
        var range: Range<Int>?
        let held = painter.selection?.isEmpty == false && hostedPage?.selection(e) != nil ? ownSelectedText : nil
        if held == nil, let link {
            range = link.range
        } else if held == nil, anywhere {
            let word = hostedPage?.select(e, at: local, TextSelection.look)
            range = word.flatMap { $0.isCovered && !$0.text.selected.allSatisfy(\.isWhitespace) ? $0.text.range : nil }
        } else if held == nil {
            return false
        }
        hideTooltips()
        if e.style.selectable, let range, !range.isEmpty { painter.selection = hostedPage?.select(e, at: local, TextSelection.set, range)?.text }
        let p = placement.apply(p)
        showEditMenu(PageMenu(copied: link?.target ?? held ?? range.flatMap { LoomShownTextSelection.copy(in: pointed.text, utf8: $0) } ?? pointed.text), at: p, link: link != nil)
        requestHostFrame(236)
        return true
    }

    private func editMenu(_ e: Element, _ p: CGPoint, placing: Bool = true) {
        hideTooltips()
        painter.selection = nil
        focus(nil)
        guard readiesEdits(e, at: p, placing: placing) else { return }
        let at = placement.apply(p)
        if !spellingMenu(e, over: placing ? typedField.flatMap { index($0.session, at) } : nil, at: at) { showEditMenu(PageMenu(typed: menuField), at: at) }
        requestHostFrame(200)
    }

    private func prepareScroll(_ e: Element, fromAction: Bool) {
        if runtime.hasGeometryBindings { wakeForReading() }
        if !fromAction {
            scrollActions.cancel(e)
            hostingView?.preservePendingScroll(e)
            hostedPage?.isAwake = true
        }
        _ = e.takeRevealAnimation()
    }

    public func apply(_ offset: CGFloat, to e: Element, fromAction: Bool = false) {
        prepareScroll(e, fromAction: fromAction)
        if e.kind != .hscroll {
            e.settleScroll(at: offset)
            if !fromAction { painter.scrolled = (e, clock.now) }
        } else if e.isPager {
            if hostedPage == nil { _ = updateHostedPage(shownSize, scale: scale, time: clock.now) }
            if let page = hostedPage, let id = page.handles([e]).first?.id {
                page.turnPagers([.list([.int(id), .double(offset)])], within: Self.gestureTimeout)
            }
        } else {
            e.scrollOffset.x = offset
        }
    }

    var bar: ScrollBar { painter.bar }

    private func showBar(_ found: Element?) -> Bool {
        if painter.bar.isPressed { return true }
        if let old = painter.bar.show(found) { painter.scrolled = (old, clock.now) }
        return found != nil
    }

    private func releaseBar() {
        for child in nested.values { child.releaseBar() }
        if painter.bar.isPressed || drawsRustPage && painter.bar.isFrozen { painter.bar.release() }
    }

    public enum Pinch: UInt32 {
        case began, changed, ended, cancelled
        var isLast: Bool { self == .ended || self == .cancelled }
        var phase: LoomEventPhase { ([.began, .changed, .ended, .cancelled] as [LoomEventPhase])[Int(rawValue)] }
    }

    private func layout(in viewport: CGSize) -> Element {
        let root = session.layout(in: viewport)
        syncInputs()
        return root
    }

    private func syncInputs() {
        guard shown else { return }
        for (name, text) in pendingFieldText { setText(name, text) }
        guard !secretInputs.isEmpty else { return }
        let nested = refreshingInputs
        refreshingInputs = true
        defer { refreshingInputs = nested }
        var count: Int
        repeat {
            count = secretInputs.count
            for (name, input) in secretInputs where secretInputs[name] === input { input.refresh(canAttach: !nested) }
        } while secretInputs.count != count
    }

    public func relayout() { _ = layout(in: size) }

    func finishOpening() {
        guard session.awaitsRows else { return }
        session.buildAllRows()
        relayout()
    }

    static func chain(_ e: Element) -> UnfoldFirstSequence<Element> { sequence(first: e) { $0.parent } }

    public func window(_ e: Element) -> Affine { swipedPlace(e, at: e.frame) ?? place(painter.pose(e), of: e) }

    public func layer(_ e: Element) -> Affine { swipedPlace(e, at: e.layerFrame) ?? place(painter.layer(e), of: e) }

    private func place(_ own: Affine, of e: Element) -> Affine {
        var pose = own, child = e
        while let x = child.parent {
            if let dy = x.pinnedShift(of: child) { pose = pose.then(.translation(0, Double(dy))) }
            pose = pose.inside(x, painter.bodies)
            if !x.kind.isTransparent { pose = pose.then(painter.pose(x)) }
            child = x
        }
        return pose
    }

    func isShown(_ e: Element) -> Bool { e.isShown(in: runtime.root) }

    private func focus(_ e: Element?) {
        forgetWantedInput()
        if let e, painter.isHosted(e) {
            focus(nil)
            return hostFocuses(e)
        }
        if hostFocusTarget != nil {
            hostFocusTarget = nil
            requestHostFrame(239)
        }
        guard let e else { return }
        closeOwnMenu()
        openInput(e)
    }

    func layoutChanges() {
        if drawsRustPage, runtime.hasPendingChanges { wakeHostedPage() }
        guard runtime.hasPendingChanges else { return }
        keepElements()
        _ = layout(in: size)
    }

    func fieldIsVisible(_ e: Element?) -> Bool { e.map { LoomFocusTraversal.isVisible($0, in: runtime) } ?? false }

    func forEachVisibleField(_ body: (Element) -> Void) {
        guard var fields = runtime.request([.string("fieldOrder")], observing: true) else { return }
        while let instance = fields.integer(8) {
            if let e = runtime.projectedElement(instance: instance), e.kind != .timePicker, fieldIsVisible(e) { body(e) }
        }
    }

    func keep(_ e: Element, _ text: String, kind: String) {
        if let key = FieldTexts.key(e) { store(key, text) }
        if let slot = e.style.binding { runtime.set(slot: Int(slot), .string(text)) }
        guard let action = e.style.onChange else { return }
        let change: Value = e.style.secretField.isEmpty ? .record(["code": .string(text), "kind": .string(kind)]) : LoomSecretEdit.report(text, kind: .string(kind))
        runtime.perform(action: action, on: e, arguments: [change])
    }

    public func leadPage() -> UInt64? {
        if document.uses(.physics, .game) { _ = setPhysicsBudget() }
        let reason = updateHostedPage(size, scale: scale, time: clock.now)
        (isLed, drawsRustPage) = (reason == nil, reason == nil && permitsRustDisplay)
        if let reason { _ = decline(reason); return nil }
        _ = stirHostedPage()
        return hostedPage?.handle
    }

    public func askAgain() { if isLed, stirHostedPage() { redraw(61) } }

    public func pageTypes(_ told: [UInt8]) {
        var told = LoomRustReader(told, start: 1)
        guard let page = told.integer(8), let child = nested.values.first(where: { $0.toldPage == page }) else { return }
        let editor = told.integer(8).flatMap { field in told.integer(8).map { Value.list([page, field, $0].map { .int(Int(truncatingIfNeeded: $0)) }) } }
        let field = editor.flatMap(child.runtime.editingField)
        child.pageLeftInput = field == nil
        if field != nil { child.wantedFocus = nil } else if child.isRustTyping { child.typing.page = nil }
        child.hostFocus?(field)
        child.pageLeftInput = false
    }

    func stirHostedPage() -> Bool { runtime.request([.string("mediaChanged"), .list([]), .bool(true)]) != nil }

    private func follow(window told: [UInt8]) {
        let numbers = stride(from: 0, to: told.count, by: 8).map { at in Double(bitPattern: Self.whole(told[at ..< at + 8])) }
        let room = CGSize(width: numbers[0], height: numbers[1]), time = numbers[3]
        arranged?(room, numbers[2], time)
        enter(room, scale: numbers[2], time: time)
        letGoOfPictures()
        takeUpdates(in: room)
        layoutChanges()
        syncInputs()
        catchFlights()
    }

    private func enter(_ room: CGSize, scale: Double, time: Double) {
        let resumingFrames = !shown
        (size, shown) = (room, true)
        follow(scale: scale)
        if document.uses(.physics, .game) { _ = setPhysicsBudget() }
        clock.advance(to: time, resumingFrames: resumingFrames, with: top.clock, holdsTimers: clockHoldsTimers)
        if top === self { flights?.step(at: time, in: self) }
        followFlights(of: top)
        if hasFireTimer || presentsMedia { supplyTimerWall(); presentsMedia = false }
    }

    private func letGoOfPictures() {
        var seen: Set<ObjectIdentifier> = []
        visitPages { page in
            guard seen.insert(ObjectIdentifier(page.images)).inserted else { return }
            page.images.beginFrame()
            page.images.endFrame()
        }
    }

    private func catchFlights() {
        guard let flights = painter.flights else { return }
        if flights.update(self) { _ = updateHostedPage(size, scale: scale, time: clock.now) }
        layoutChanges()
    }

    private var awaitsAnswer: Bool {
        painter.flights != nil || nested.values.contains(where: \.awaitsAnswer) || raised.values.contains { $0.presented != nil && $0.screen.runtime.hasPendingChanges }
    }

    private static func whole(_ bytes: ArraySlice<UInt8>) -> UInt64 { bytes.reversed().reduce(0) { $0 << 8 | UInt64($1) } }

    private func answerReader(_ question: [UInt8]) {
        func whole(_ from: Int, _ count: Int = 8) -> UInt64 { Self.whole(question[from ..< from + count]) }
        if question.count > 34, question[0] == 1, question[1] <= 1, let slot = String(bytes: question[34...], encoding: .utf8) {
            let sides = [2, 10, 18, 26].map { Double(bitPattern: whole($0)) }, reads = loom_access_screen_reader()
            guard sides.allSatisfy(\.isFinite) else { return }
            var nodes = Self.placeHosts(slotNodes(slot, readsSensitive: reads, in: CGRect(x: sides[0], y: sides[1], width: sides[2], height: sides[3]), waits: question[1] == 1), readsSensitive: reads)
            Access.joinHosts(&nodes)
            slotRows[slot] = Dictionary((question[1] == 1 ? [] : nodes).map { (Described(id: $0.id | Access.hostRow, part: $0.part), $0) }, uniquingKeysWith: { first, _ in first })
            for node in nodes { node.send(marked: Access.hostRow) }
        } else if question.count >= 25, question[0] == 2, let text = String(bytes: question[25...], encoding: .utf8) {
            described = slotRows.values.reduce(into: [:]) { $0.merge($1) { $1 } }
            perform(whole(1), part: UInt32(whole(9, 4)), action: UInt32(whole(13, 4)), value: Double(bitPattern: whole(17)), text: text)
        }
    }

    private func answerWindow(_ question: [UInt8]) -> [UInt8]? {
        if question.first == 1 || question.first == 2 { answerReader(question) }
        if question == [3] { return Array((inputCaptureHint ?? "Press Esc to exit").utf8) }
        if question == [9] { hostingView?.userScrolled() }
        if question == [10] { letGoOfPictures() }
        if question == [11] {
            let said = RenderWindows.current.announcements.nodes(at: clock.now, on: self).nodes
            for node in said { node.send(marked: Access.hostRow) }
            return [UInt8(clamping: said.count)]
        }
        if question.first == 6 || question.first == 7 { return located?(question) }
        if question.first == 8, question.count > 17 {
            func number(_ at: Int) -> Double { Double(bitPattern: Self.whole(question[at ..< at + 8])) }
            let slot = String(decoding: question.dropFirst(17), as: UTF8.self)
            if let shape = hostingView?.mountedLayers.first(where: { Painter.source($0.element) == slot })?.hosted as? LoomHostedHitShape { return [shape.takesPointer(at: CGPoint(x: number(1), y: number(9))) ? 1 : 0] }
            guard let view = (inLayers[slot] ?? embedded?(slot))?.hostingView else { return nil }
            return [view.reachedHit(at: view.convert(CGPoint(x: number(1), y: number(9)), to: nil)) == nil ? 0 : 1]
        }
        if question.first == 5 { return offered.map { let answer = $0(Array(question.dropFirst())); return [answer.flags] + answer.pages + (answer.cursor.map { [UInt8(CursorName.kind($0)), 0, 0, 0] } ?? []) } }
        guard question.first == 4, question.count == 33, !isAnswering else { return nil }
        isAnswering = true
        defer { isAnswering = false }
        follow(window: Array(question.dropFirst()))
        drawsRustPage = isLed && permitsRustDisplay
        answerRustWishes()
        var pages: [(slot: String, page: UInt64, kind: UInt8)] = [], seated: [String: Screen] = [:], isShielded = painter.leavesOutProtected
        for item in runtime.projectedMedia {
            let slot = Painter.source(item)
            guard !pages.contains(where: { $0.slot == slot }), let child = inLayers[slot] ?? embedded?(slot) else { continue }
            child.isLed = true
            child.enter(seat(child, in: item), scale: scale, time: clock.advanced)
            seated[slot] = child
            child.drawsRustPage = false
            guard child.permitsRustDisplay else {
                isShielded = true
                child.takeUpdates(in: child.size)
                child.layoutChanges()
                child.syncInputs()
                continue
            }
            child.drawsRustPage = child.updateHostedPage(child.size, scale: scale, time: clock.now) == nil
            child.answerRustWishes()
            child.catchFlights()
            child.toldPage = child.hostedPage?.handle
            if let page = child.toldPage { pages.append((slot, page, (child.passesThroughNonInteractive ? 3 : 2) | (child.hostingView == nil ? 0 : 16))) }
        }
        for gone in nested.values where !seated.values.contains(where: { $0 === gone }) { (gone.drawsRustPage, gone.wantedFocus) = (false, nil) }
        (nestedBefore, nested, slotRows) = ([:], seated, slotRows.filter { seated[$0.key] != nil })
        endOldSecrets()
        if parent == nil, !loom_access_active() { _ = describe(at: clock.now) }
        func bytes(_ number: some FixedWidthInteger) -> [UInt8] { stride(from: 0, to: number.bitWidth, by: 8).map { UInt8(truncatingIfNeeded: number >> $0) } }
        func text(_ text: String) -> [UInt8] { bytes(UInt32(text.utf8.count)) + Array(text.utf8) }
        func numbers(_ numbers: Double...) -> [UInt8] { numbers.flatMap { bytes($0.bitPattern) } }
        var planes: [[UInt8]] = lifted.sorted { $0.key < $1.key }.compactMap { slot, owner in owner.hostedPage?.handle.map { text(slot) + [0] + bytes($0) } }
        for (slot, layer) in raised.sorted(by: { $0.key < $1.key }) {
            if let part = layer.presented {
                let source = layer.screen
                guard source.permitsPresentation else { continue }
                if source !== self, !seated.values.contains(where: { $0 === source }) { supplyPresentedWall(source) }
                _ = source.updateHostedPage(source.size, scale: scale, time: clock.now)
                guard let page = source.hostedPage, let handle = page.handle, let root = page.handles([part.element]).first else { continue }
                let placement = numbers(part.origin.x, part.origin.y) + [part.isForeground ? 1 : 0]
                planes.append(text(slot) + [3] + bytes(handle) + bytes(Int64(root.id)) + placement)
                if !part.isForeground, source.document.has(.media) { planes.append(text(slot) + [6] + bytes(handle)) }
            } else if let owner = layer.screen.hostedPage?.handle {
                planes.append(text(slot) + (layer.plane.host.map { [2] + bytes(owner) + bytes(Int64($0)) } ?? [1] + bytes(owner)))
            }
        }
        for (slot, (dust, blink)) in wordLayers.sorted(by: { $0.key < $1.key }) {
            if let (ink, time) = blink, !isReadSecretly { planes.append(text(slot) + [4] + bytes(ink) + numbers(time.lowerBound - clock.mediaOffset, time.upperBound - time.lowerBound)) }
            guard let layer = dust, let ink = layer.contentsTint.flatMap(Ink.init) else { continue }
            var entry = text(slot) + [5] + numbers(layer.bounds.width, layer.bounds.height) + bytes(ink.packed)
            entry += numbers(layer.time()) + [layer.isFrozen ? 1 : 0] + bytes(UInt32(layer.words.count))
            for word in layer.words {
                entry += numbers(word.rect.minX, word.rect.minY, word.rect.width, word.rect.height, word.births) + bytes(UInt64(word.seed)) + numbers(word.from, word.until)
            }
            planes.append(entry)
        }
        let flags: UInt8 = (holdsViews ? 1 : 0) | (secretInputs.isEmpty ? 0 : 16) | (isShielded || showsGuarded ? 2 : 0) | (LoomTypingHold.isWaiting ? 4 : LoomTypingHold.hasOpened ? 8 : 0)
        if awaitsAnswer { askAgain() }
        var answer = bytes(UInt32(pages.count))
        for page in pages {
            let above = seated[page.slot]?.hostingView?.responderChain.dropFirst()
            let holder = above?.lazy.compactMap { ($0 as? LoomView)?.surface as? Screen }.first { $0.drawsRustPage }
            answer += text(page.slot) + bytes(page.page) + [page.kind] + bytes(holder?.toldPage ?? 0)
        }
        return answer + [flags] + bytes(UInt32(planes.count)) + planes.joined()
    }

    func submitSecret(_ name: String, _ text: String) {
        secretInputs[name]?.field.onSubmit?(text)
        submitted?(name, text)
    }

    func submit(_ e: Element, _ text: String) {
        guard !e.style.disabled, !isBusy(e) else { return }
        let text = FieldTexts.value(text, for: e)
        guard e.kind != .codeField || text.count == Field.limit(e) else { return shakeEmptyCell(e) }
        if !e.style.secretField.isEmpty { submitSecret(e.style.secretField, text) }
        if let action = e.style.onTap { runtime.perform(action: action, on: e, arguments: e.style.secretField.isEmpty ? [.string(text)] : [], directInput: true) }
    }

    private func shakeEmptyCell(_ e: Element) {
        guard !e.style.disabled, let id = hostedPage?.handles([e]).first?.id else { return }
        findRustField(.int(id), 2)
    }

    func input(_ key: String, secretOnly: Bool = false) -> Element? {
        guard var field = runtime.request([.string("fieldOrder"), .string(key), .bool(secretOnly)], observing: true),
              let instance = field.integer(8) else { return nil }
        return runtime.projectedElement(instance: instance)
    }

    private func textKey(_ name: String) -> FieldTexts.Key? {
        if secretInputs[name] != nil { return .secret(name) }
        guard shown, let e = input(name) else { return nil }
        return e.style.secretField == name ? .secret(name) : .id(name)
    }

    func text(_ key: String) -> String { pendingFieldText[key] ?? textKey(key).map { painter.texts[$0] } ?? "" }

    func setText(_ key: String, _ text: String, caret: Int? = nil) {
        guard let target = textKey(key) else { pendingFieldText[key] = text; return }
        pendingFieldText[key] = nil
        setText(target, text, caret: caret)
    }

    private func store(_ key: FieldTexts.Key, _ text: String) {
        painter.texts[key] = text
        guard case let .secret(name) = key, let page = hostedPage else { return }
        page.writeSecret(text, to: name)
        if top.isLed { painter.texts[key] = "" }
    }

    func setText(_ key: FieldTexts.Key, _ text: String, caret: Int? = nil) {
        if case let .secret(name) = key, shown, let e = input(name, secretOnly: true) { store(key, FieldTexts.value(text, for: e)) }
        else if text.isEmpty { store(key, text) } else { painter.texts[key] = text }
        requestHostFrame(246)
    }

    func submit(_ key: String) { if let e = input(key) { submit(e, painter.texts.text(e)) } }

    @discardableResult
    func focus(on key: String, selectAll: Bool = false) -> Bool { input(key).map { !$0.style.disabled && focus($0, selectAll: selectAll) } == true }

    func blurAll() { top.leaveRust(); top.blur() }

    func focus(_ e: Element, selectAll: Bool) -> Bool {
        guard painter.isHosted(e) else {
            if !waitsForInput { focus(nil) }
            return openInput(e, selectAll: selectAll && e.kind != .timePicker)
        }
        blurAll()
        focus(e)
        return true
    }

    func clearQueries() -> Bool {
        let grown = type.grown
        guard !grown.isEmpty else { return false }
        type.grown = []
        var changed = false
        for (e, untouched, end) in grown where fieldIsVisible(e) {
            e.scrollOffset.y = end
            let newer = e.style.binding.map { runtime.slotValue(Int($0)).text != e.style.text } ?? false
            if untouched, !newer, !painter.texts.text(e).isEmpty {
                empty(e)
                changed = true
            }
        }
        return changed
    }

    private func empty(_ e: Element) {
        if !e.style.secretField.isEmpty { return keep(e, "", kind: "delete") }
        if let key = FieldTexts.key(e) {
            painter.texts[key] = ""
            typed?(key.name, "", 0)
            return
        }
        if let slot = e.style.binding { runtime.set(slot: Int(slot), .string("")) }
        if let action = e.style.onChange { runtime.perform(action: action, on: e, arguments: [.string("")], directInput: true) }
    }

    func publish() {
        if parent == nil, RenderWindows.current.stage?.publishText(on: self) == true { return }
        if parent != nil || nested.values.contains(where: \.editing) { return }
        RenderWindows.current.publish(RenderedField(session: 0))
    }

    func trace(_ field: RenderedField, undo: Int) {
        guard Log.verbose else { return }
        let caret = field.frame
        let line = "field \(field.session) \(field.isSecret ? "secure" : field.text.debugDescription) selection \(field.anchor)..\(field.caret) marked \(field.marked.map { "\($0.lowerBound)..\($0.upperBound)" } ?? "none") undo \(undo) caret \(caret.minX) \(caret.minY) \(caret.width) \(caret.height)"
        if line != traced { Log.warn(line) }
        traced = line
    }

    private func typeIntoGame(_ letter: String, isRepeat: Bool) -> Bool {
        guard !keepsShortcuts else { return false }
        if let child = keyboardChild, child.typeIntoGame(letter, isRepeat: isRepeat) { return true }
        return playKey(letter, modifiers: isRepeat ? 32 : 0) != nil
    }

    public func edit(_ sent: UInt32, session asked: UInt32, range: Range<Int>?, text: String, selected: Range<Int>?) {
        let isRepeat = sent == Self.repeatedText, kind = isRepeat ? 0 : sent
        if kind == 0, top.painter.menu != nil {
            top.tellEditMenu([.int(12), .string(text)])
            return requestHostFrame(247)
        }
        if let typist = Self.rustTypist { return typist.rustEdit(kind, session: asked, range: range, text: text, selected: selected) }
        if kind == 0, text.count == 1, typeIntoGame(text.lowercased(), isRepeat: isRepeat) { requestHostFrame(248) }
    }

    public func fieldFrame(_ session: UInt32) -> CGRect? { caret(session, nil) }

    public func paste(_ text: String) {
        top.closeEditMenus()
        Self.rustTypist?.rustEdit(4, session: 0, range: nil, text: text, selected: nil)
    }

    public func type(_ text: String) {
        hideTooltips()
        // Several digits that arrive as one piece are a paste into a code, as in a Swift field.
        if isRustTyping { return edit(text.count > 1 && rustFieldElement.map({ $0.kind == .codeField && !Field.secret($0) }) == true ? 4 : 0, session: 0, range: nil, text: text, selected: nil) }
        nested.values.first(where: \.editing)?.type(text)
    }

    static func codeCell(of e: Element, at local: CGPoint) -> Int? { LoomCodeCells(count: Field.limit(e), in: e.frame.size).index(at: local) }

    public static var beep: () -> Void = {}
    public static var copy: (String) -> Bool = { text in
        RenderWindows.current.copy(text)
        return true
    }

    #if os(Linux)
    static var offerSelection: ((String) -> Void)? = { RenderWindows.current.offerSelection($0) }
    static var pasteSelection: (() -> Void)? = { RenderWindows.current.pasteSelection() }
    #else
    static var offerSelection: ((String) -> Void)?
    static var pasteSelection: (() -> Void)?
    #endif

    static func copyVisible(_ text: String) -> Bool {
        Log.note("copied \(text.debugDescription)")
        return copy(text)
    }

    public static let editKeys = ["enter", "backspace", "delete", "left", "right", "up", "down", "home", "end", "tab", "escape", "pageup", "pagedown", "a", "c", "x", "z", "space"]
    public static let keys: [String] = [editKeys, "bdefghijklmnopqrstuwy0123456789".map(String.init), ["menu"], LoomKeyNames.signs, ["f11", "v"]].flatMap { $0 }
    static let documented = ["enter": "return", "backspace": "delete", "delete": "forwardDelete", "left": "left", "right": "right", "up": "up", "down": "down",
                                     "home": "home", "end": "end", "escape": "escape", "pageup": "pageUp", "pagedown": "pageDown", "space": "space"]

    var openMenu: PageMenu? { top.painter.menu.flatMap { $0.owner === self ? $0 : nil } }
    public var enclosing: Screen? { parent }
    public var viewport: CGSize { size }
    public var nestedScreens: [Screen] { Array(nested.values) }
    public var holdsKeyboard: Bool { isRustTyping || waitsForInput || focused != nil || nested.values.contains(where: \.holdsKeyboard) }

    public func unfocus() {
        if hostedPage?.keyTarget != nil { hostedPage?.focus(nil) }
        wantedFocus = nil
        leaveRust()
        focus(nil)
    }

    public var editing: Bool { isRustTyping || waitsForInput || keyTurn & 16 != 0 || nested.values.contains(where: \.editing) }

    public func show(_ values: [String: Value]) {
        updates.merge(values) { $1 }
        requestHostFrame(249)
    }

    @discardableResult
    public func send(_ name: String, _ arguments: [Value] = []) -> Bool { runtime.handle(name, arguments) }

    public func meta(_ key: String) -> Value? { openingMeta[key] ?? document.meta[key] }

    public func localized(_ key: String) -> String { environment.localized(key) }

    func ink(_ name: String) -> Ink { type.palette.ink(.token(name), "text") }

    public func passEvent() { passed = true }

    public var isWriting: Bool { (activeEditor?.text ?? rustFieldElement.map(painter.texts.text))?.isEmpty == false || keyTurn & 32 != 0 || nested.values.contains(where: \.isWriting) }
    public var isComposingText: Bool { hasMarkedInput || nested.values.contains(where: \.isComposingText) }

    private func handles(_ name: String) -> Bool { (routesKeys || name != "key") && document.handlers.contains { $0.name == name } }

    public func offers(_ name: String, _ arguments: [Value]) -> Bool { offers(name, arguments, directInput: false) == true }

    func offers(_ name: String, _ arguments: [Value], directInput: Bool) -> Bool? {
        let outer = passed
        defer { passed = outer }
        passed = false
        return runtime.handle(name, arguments, directInput: directInput) ? !passed : nil
    }

    private func documentID(_ e: Element, _ handler: String) -> String? {
        handles(handler) && ([.textField, .searchField].contains(e.kind) || handler == "fieldKey" && e.kind == .keyEntry) ? LoomFocusTraversal.fieldId(e) : nil
    }

    private func offersKey(_ name: String, fieldID: String?, send: Bool = false, modifiers: UInt32) -> Bool? {
        let repeated = modifiers & 32 != 0
        let field = fieldID.flatMap { offers("fieldKey", [.string(name), .string($0), .bool(send), Self.modifiers(modifiers)], directInput: !repeated) }
        guard field != true, handles("key") else { return field }
        return offers("key", [.string(name), Self.modifiers(modifiers), .bool(repeated)], directInput: !repeated) ?? field
    }

    func documentTakes(_ name: String, typedInto e: Element?, modifiers: UInt32, window: (() -> Bool)?) -> Bool? {
        if let window {
            let outer = passed
            defer { passed = outer }
            passed = false
            if window() { return true }
            if passed { return false }
        }
        guard let e, let key = Self.fieldKey(name), let id = documentID(e, "fieldKey") else { return nil }
        return offersKey(key, fieldID: id, send: name == "enter" && (modifiers & 5 == 0 || modifiers & 16 != 0), modifiers: modifiers)
    }

    public func takesShortcut(_ name: String, modifiers: UInt32) -> Bool {
        guard allowsKeys, routesShortcutKeys, modifiers & 30 == 18, LoomKeyNames.shortcut(0, characters: name, modifiers: .control) != nil, !keepsShortcuts else { return false }
        if editing ? ["a", "c", "x", "z"].contains(name) : name == "c" && copyingScreen != nil { return false }
        if let child = keyboardChild, child.takesShortcut(name, modifiers: modifiers) { return true }
        guard Self.shortcutKeys(name, modifiers: modifiers).contains(where: { key in
            let fieldID = rustFieldElement.flatMap { documentID($0, "fieldKey") }
            return offersKey(key, fieldID: fieldID, modifiers: modifiers) == true
        }) else { return false }
        hideTooltips()
        requestHostFrame(250)
        return true
    }

    public func wantFocus(_ id: String, selectAll: Bool) {
        leavesRust = false
        if !asksRust, !runtime.hasPendingChanges { wakeHostedPage() }
        if runtime.hasPendingChanges || asksRust || !focusField(id, selectAll: selectAll) { wantedFocus = (id, selectAll) }
        requestHostFrame(251)
    }

    public func endEditing() {
        wantedFocus = nil
        leavesRust = isRustTyping
        requestHostFrame(252)
    }

    func focusField(_ id: String, selectAll: Bool) -> Bool {
        guard hasKeyboard(), var target = runtime.request([.string("firstEditor"), .string(id)], observing: true),
              let instance = target.integer(8), let found = runtime.projectedElement(instance: instance) else { return false }
        unrevealed = found
        return focus(found, selectAll: selectAll)
    }

    var markedKeys: [String: UInt32] = [:]
    public func takes(_ name: String, modifiers: UInt32) -> Bool {
        guard allowsKeys else { return false }
        if showsMenu {
            key(name, modifiers: modifiers)
            return true
        }
        if name == "escape" ? endsOwnStep() : operate(name, modifiers: modifiers) { return true }
        if let child = keyboardChild, child.takes(name, modifiers: modifiers) { return true }
        guard let name = name == "tab" && document.functions.contains("ui.pass") ? name : Self.documented[name] else { return false }
        hideTooltips()
        requestHostFrame(253)
        passed = false
        if let taken = playKey(name, modifiers: modifiers) { return taken }
        return routesKeys && runtime.handle("key", [.string(name), Self.modifiers(modifiers), .bool(modifiers & 32 != 0)], directInput: modifiers & 32 == 0) && !passed
    }

    func keepsKey(_ name: String, modifiers: UInt32, session: UInt32, marked: Bool) -> Bool {
        if marked || modifiers & 32 == 0 { markedKeys[name] = marked ? session : nil }
        return markedKeys[name] == session
    }

    public func key(_ name: String, modifiers: UInt32, window: (() -> Bool)? = nil) {
        guard allowsKeys else { return }
        hideTooltips()
        if painter.menu == nil, openMenu != nil { return top.key(name, modifiers: modifiers) }
        let back = modifiers & 1 != 0
        requestHostFrame(254)
        if painter.menu != nil {
            if name == "enter", modifiers & 32 != 0 { return }
            let held = Self.flags(modifiers)
            let flags = [(held.contains(.shift), 1 << 17), (held.contains(.control), 1 << 18), (held.contains(.option), 1 << 19), (held.contains(.command), 1 << 20)].reduce(0) { $1.0 ? $0 | $1.1 : $0 }
            return tellEditMenu([.int(11), .string(name), .null, .int(flags)])
        }
        if !editing, let screen = copyingScreen {
            if name == "c" { return screen.copy(screen.ownSelectedText ?? "", ofSelection: true) }
            if modifiers & 31 == 1, name == "left" || name == "right",
               screen.hostedPage?.observe([.string("selectionKey"), .bool(name == "right")]) != nil { return }
        }
        if name == "escape", closeSwipes() { return }
        if let child = keyboardChild { return child.key(name, modifiers: modifiers, window: window) }
        if asksRust, hostHasFocus || isRustTyping || name == "tab" && hostingView?.isReachable == true { return rustKey(name, modifiers: modifiers, window: window) }
        if name == "tab" { return tab(back: back) }
        if !operate(name, modifiers: modifiers) { page(name, back: back, repeats: modifiers & 32 != 0) }
    }

    func handOverTab(back: Bool) -> Bool { sequence(first: self, next: \.parent).contains { $0.handsOverFocus?(self, back) == true } }

    private func tab(back: Bool) {
        session.realizeFieldRows()
        let current = focused
        if let current, current === tabStop(back: !back), handOverTab(back: back) { return }
        guard let next = tabStop(after: current, back: back) else { return }
        focusControl(next, selectAll: true)
    }

    private func takeFocusReveal() -> Element? {
        defer { unrevealed = nil }
        return unrevealed.flatMap { $0 === focused ? $0 : nil }
    }

    public func focusControl(_ next: Element, selectAll: Bool = false) {
        if drawsRustPage, !Field.takes(next), next.kind != .timePicker { hostedPage?.focus(next); hostFocus?(next); return redraw(255) }
        if Field.takes(next) || next.kind == .timePicker { _ = focus(next, selectAll: selectAll) }
        else {
            focus(nil)
            hostFocusTarget = next
            requestHostFrame(256)
        }
        unrevealed = next
    }

    private var menuScreen: Screen? { painter.menu?.isReady == true ? self : nested.values.lazy.compactMap(\.menuScreen).first }

    private func menuNodes(_ menu: PageMenu) -> [Access.Node] {
        menu.rows.enumerated().map { index, row in
            Access.Node(element: runtime.root, screen: self, part: UInt32(index), role: .menuItem, frame: placement.bounds(row.frame), label: row.title,
                        enabled: row.enabled, focused: row.selected, allowed: .press, panel: menu.panel) { [weak self] action, _, _ in
                guard action == .press else { return }
                for kind in [0, 1] { self?.tellEditMenu([.int(kind), .double(Double(row.frame.midX)), .double(Double(row.frame.midY))] + (kind == 0 ? [.int(1)] : [.null, .bool(false)])) }
            }
        }
    }

    private var openPanel: AnyObject? { top.menuScreen?.painter.menu?.panel }

    func accessNodes(readsSensitive: Bool = loom_access_screen_reader(), in area: CGRect? = nil, isEmbedded: Bool = false) -> [Access.Node] {
        if let screen = menuScreen, let menu = screen.painter.menu { return screen.menuNodes(menu) }
        let current = focused ?? spoken, shown = placement.bounds(CGRect(origin: .zero, size: size))
        let mark = isEmbedded ? hostMark(in: area?.intersection(shown) ?? shown) : nil
        if isAccessibilityHidden, let mark { return [mark] }
        var nodes = rustNodes(readsSensitive: readsSensitive, in: area?.intersection(shown) ?? shown)
        if let takesAccess = accessHitTest() {
            for index in nodes.indices where nodes[index].screen === self && !nodes[index].frame.isEmpty && !takesAccess(CGPoint(x: nodes[index].frame.midX, y: nodes[index].frame.midY)) { nodes[index].frame = .zero }
        }
        if let first = mark ?? hostNode(in: area?.intersection(shown) ?? shown) { nodes.insert(first, at: 0) }
        if !nested.isEmpty, !isEmbedded { nodes = Self.placeHosts(nodes, readsSensitive: readsSensitive) }
        if !nested.isEmpty { Access.joinHosts(&nodes) }
        if !nodes.contains(where: \.focused), let current {
            let held = sequence(first: current, next: \.parent).lazy.map { e in
                nodes.indices.filter { index in
                    let node = nodes[index]
                    guard node.link == nil, node.part < Access.actionPart else { return false }
                    return e === self.spoken ? node.role != .text && sequence(first: node.element, next: \.parent).contains { $0 === e } : node.element === e
                }
            }.first { !$0.isEmpty }
            if let index = held?.first(where: { nodes[$0].on == true }) ?? held?.first { nodes[index].focused = true }
        }
        return nodes
    }

    public func release(except screen: Screen) {
        if screen !== self {
            if hostedPage?.keyTarget != nil { hostedPage?.focus(nil) }
            if isRustTyping { leaveRust() }
            focus(nil)
            releaseKeys()
        }
        for child in nested.values { child.release(except: screen) }
    }

    public func perform(_ node: Access.Node, _ action: Access.Action, value: Double, text: String) {
        guard node.panel === openPanel else { return }
        if node.owner != nil { return performHosted(node, action, value: value, text: text) }
        guard node.panel != nil else { return }
        if node.enabled || action == .reveal { node.act?(action, value, text) }
        requestHostFrame(257)
    }

    func page(_ name: String, back: Bool, repeats: Bool) {
        guard let hostedPage else { return }
        let move = { [weak hostedPage] in _ = hostedPage?.send([[.int(4), .string(name), .bool(repeats)]], at: .zero, modifiers: back ? UInt32(LoomModifierFlags.shift.rawValue) : 0) }
        if !repeats, name != "up", name != "down" { (frameRoot ?? self).clock.schedule(0, move) }
        else { move(); _ = runtime.adoptFrames(runtime) }
    }
}

extension Screen: LoomGestureHost {
    package var tracksPointer: Bool { get { painter.followsPointer } set { if newValue { painter.followsPointer = true } } }
    package func hit(_ e: Element, _ p: CGPoint, _ match: (Element) -> Bool) -> (Element, CGPoint)? { hit(p, match) }
    package func isInteractive(_ e: Element) -> Bool { Self.interactive(e) }
    package func isMirrored(_ e: Element) -> Bool { window(e).isMirrored }
    package func pointInElement(_ p: CGPoint, of e: Element) -> CGPoint? { inside(p, of: e) }
}

extension Screen: LoomSecretFieldHost {
    public func updateNow() {
        layoutChanges()
        requestHostFrame(178)
    }

    public func secretField(_ name: String) -> LoomSecretField {
        guard !name.isEmpty else { return LoomSecretField() }
        if let input = secretInputs[name] { return input.field }
        let field = LoomSecretField()
        bindSecretField(name, field)
        return field
    }

    public func bindSecretField(_ name: String, _ field: LoomSecretField) {
        guard !name.isEmpty, secretInputs[name]?.field !== field else { return }
        if let previous = secretInputs.updateValue(DesktopSecretInput(screen: self, name: name, field: field), forKey: name) { previous.field.detach(previous) }
        if shown && !drawing { syncInputs() }
    }
}
