#if os(Linux) || os(Windows)
import CLoomBridge
import LoomBridge
#endif
import CLoomHost
import Foundation
@_spi(LoomDesktop) import LoomCompiler
import LoomCore
import LoomCoreAnimation
#if !LOOM_ANDROID_DEMO
import Loom2D
import Loom3D
import LoomUI
#endif
#if LOOM_PORTABLE
import LoomAudio
import LoomSpelling
@_spi(LoomDesktop) import LoomUI
#endif

public final class Screen: LoomRuntimeDelegate, LoomFrameDriver {
    #if os(Linux) || os(Windows)
    public typealias DisplayPage = (handle: UInt64, children: [(String, UInt64)])
    public static var rustPage: ((Screen, CGSize, Double, Double) throws -> DisplayPage)?
    var hostedPage: RustHostedPage?
    var hostedRefusal: (runtime: ObjectIdentifier, reason: String)?
    private var swiftPointerNeed: (runtime: ObjectIdentifier, needs: Bool)?
    public private(set) var drawsRustPage = false
    static weak var placingRustPage, rustTypingScreen: Screen?
    static var rustResourceOwner: Screen? {
        guard let root = placingRustPage ?? RenderWindows.current.screen else { return nil }
        let child = loom_host_page_image_child()
        return child == 0 ? root : root.nested.values.first { $0.hostedPage?.handle == child } ?? root
    }
    private(set) var fallbackReason: String?
    static var rustWheel = ProcessInfo.processInfo.environment["TG_RUST_WHEEL"] != "0"
    private var rustPagePlace: (handle: UInt64, size: CGSize, scale: Double)?
    private var rustWheelMoves = false, rustWheelPoint: CGPoint?, rustRollPoint: CGPoint?, rustTurnedAt = -Double.infinity
    private var rustPageTime: (shown: Double, at: Double)?
    var rustPageNow: Double { rustPageTime.map { $0.shown + clock.uptime() - $0.at } ?? clock.now }

    private func fallback(_ reason: String) -> Bool {
        if let hostedPage {
            if hostedPage.scrolls.isEmpty, !hostedPage.isSwiping { runtime.restoreDeferredFlush() } else { hostedPage.wake { relayout() } }
            hostedPage.endSwipes()
            for e in hostedPage.pulled { takeEdge(e, at: rustWheelPoint) }
            if let list = hostedPage.turnedList { painter.scrolled = list }
            self.hostedPage = nil
        }
        if fallbackReason != reason { loom_host_page_fallback(document.title, reason); fallbackReason = reason }
        return false
    }

    private func drawRustPage(_ size: CGSize, scale: Double, time: Double, canvas: Canvas) -> Bool {
        (drawsRustPage, rustPagePlace, rustPageTime) = (false, nil, nil)
        guard RustHostedPage.isOn else { return false }
        guard !isSecret, !isShielded, !isHeldFromCapture(), !painter.leavesOutProtected,
              secretInputs.isEmpty, type.secrets.isEmpty, !holdsOldSecrets else { return fallback("protected surface") }
        guard canvas.t.isEven, canvas.blend == nil, !canvas.isInlineImage else { return fallback("canvas transform or blend") }
        let page: DisplayPage
        if let prepare = Self.rustPage {
            do { page = try prepare(self, size, scale, time) }
            catch { return fallback("host could not prepare page") }
        } else {
            if let reason = updateHostedPage(size, scale: scale, time: time) { return fallback(reason) }
            guard let handle = hostedPage?.handle else { return fallback("hosted page lost") }
            rustPageTime = (time, clock.uptime())
            page = (handle, [])
        }
        if rustWheelMoves {
            rustWheelMoves = inputRustPage(page.handle, size, scale: scale, at: .zero, events: [[.int(10)]]).consumed
            if let rustRollPoint {
                drawsRustPage = true
                lookAfterRustScroll(rustRollPoint)
                drawsRustPage = false
                if hostedPage != nil, runtime.hasPendingChanges, let reason = updateHostedPage(size, scale: scale, time: time) { return fallback(reason) }
            }
            if rustWheelMoves { loom_host_redraw() }
        }
        Screen.placingRustPage = self
        loom_host_page_begin()
        guard page.children.allSatisfy({ loom_host_page_child($0, $1) }) else { return fallback("invalid hosted page") }
        guard canvas.clips.allSatisfy({ loom_host_page_clip($0.rect.minX, $0.rect.minY, $0.rect.maxX, $0.rect.maxY, $0.radii.tl, $0.radii.tr, $0.radii.br, $0.radii.bl, $0.radii.isSmooth) }) else { return fallback("too many rounded corners") }
        guard loom_host_page_place(page.handle, Float(size.width), Float(size.height), Float(scale), Float(canvas.t.tx), Float(canvas.t.ty),
                                    Float(canvas.t.zoom ?? canvas.t.a), min(1, max(0, canvas.alpha)), canvas.isFlat, paintsBackground ? background.packed : 0) else {
            if hostedPage != nil { hostedRefusal = (ObjectIdentifier(runtime), "display or native resource unavailable") }
            return fallback("display or native resource unavailable")
        }
        fallbackReason = nil
        drawsRustPage = true
        rustPagePlace = page.children.isEmpty ? (page.handle, size, scale) : nil
        if let scenes, let hostedPage {
            _ = hostedPage.readMotion()
            scenes.sync()
            scenes.finish(moving: hostedPage.isMoving)
        }
        if let hostedPage, hostedPage.isMoving { redraw() }
        drawnDue = clock.next
        if let drawnDue { RenderWindows.current.wake(after: max(0, drawnDue - time)) }
        return true
    }

    @discardableResult
    func hostedPointer(_ events: [[Value]], at p: CGPoint, modifiers: UInt32) -> Bool {
        guard drawsRustPage, !swipePress, let hostedPage else { return false }
        let answer = hostedPage.point(events, at: p, modifiers: modifiers)
        if answer.redraws { redraw() }
        if let cursor = answer.cursor, !hearsSwiftPointer {
            shownCursor = .some(cursor)
            RenderWindows.current.show(cursor: pointerCursorKind)
        }
        return answer.consumed
    }

    private func hostedMove(_ p: CGPoint, held: Bool, modifiers: UInt32) -> Bool {
        let x = Value.double(Double(p.x)), y = Value.double(Double(p.y))
        if held {
            hostedPointer(reorder?.drag.isActive == true ? [[.int(7)]] : [[.int(6), x, y, .double(Double(dragThreshold))]], at: p, modifiers: modifiers)
            return false
        }
        hostedPointer([[.int(2), x, y, .null, .bool(false)], [.int(20), x, y, .bool(LoomView.buttonPointer)]], at: p, modifiers: modifiers)
        guard drawsRustPage, hostedPage != nil, !hearsSwiftPointer else { return false }
        pointer = p
        return true
    }

    private func lookAfterRustScroll(_ p: CGPoint) {
        let x = Value.double(Double(p.x)), y = Value.double(Double(p.y))
        hostedPointer([[.int(2), x, y, .null, .bool(true)], [.int(20), x, y, .bool(LoomView.buttonPointer)]], at: p, modifiers: scrollModifiers)
        guard hearsSwiftPointer else { return pointer = p }
        wakeHostedPage()
        hoverAfterScroll(p)
    }

    private var hearsSwiftPointer: Bool {
        if let cached = swiftPointerNeed, cached.runtime == ObjectIdentifier(runtime) { return cached.needs }
        let needs = document.nodes.contains { node in
            [.chartPreview, .chartLegend, .slider, .segments].contains(node.kind) ||
                node.props.contains { [.onHover, .tooltip, .onTextAction, .selectable].contains($0.key) }
        }
        swiftPointerNeed = (ObjectIdentifier(runtime), needs)
        return needs
    }

    var needsSwiftLayout: Bool { runtime.hasBusy || runtime.hasGeometryBindings || document.uses(.onChangeOf, .onAppear, .onDisappear) }

    func runHandlers(in size: CGSize, at time: Double) {
        runtime.restoreDeferredFlush()
        session.engine.interfaceScale = RenderWindows.current.interfaceScale
        keepElements()
        _ = layout(in: size)
        if !scrollActions.isIdle, scrollActions.update(self, session: session, time: time) { redraw() }
        _ = settle()
        endStoppedInput(at: time)
        painter.tabs?.sync(self)
    }

    var usesRustWheel: Bool { Self.rustWheel && RustHostedPage.wheelRefusal(document) == nil }

    func wakeHostedPage(byWheel: Bool = false) {
        guard drawsRustPage, let hostedPage, !byWheel || rustPagePlace == nil || !usesRustWheel || runtime.scrollHandlers else { return }
        if needsSwiftLayout, !hostedPage.holdsLists { return hostedPage.takeSwipes() }
        hostedPage.wake { _ = layout(in: size) }
        endStoppedInput(at: clock.now)
        painter.tabs?.sync(self)
    }

    func glidesInRust(_ element: Element) -> Bool { glideOwner?.kind == .page && hostedPage?.turnedList?.element === element }

    public func wakeForReading() { if hostedPage?.holdsLists == true { wakeHostedPage() } }

    private var holdsRustSwipe: Bool { drawsRustPage && hostedPage?.holdsSwipes == false && (!painter.swipes.isEmpty || painter.swipes.tracks) }

    func turnRustPage(_ p: CGPoint, dx: Double, dy: Double, precise: Bool, phase: Int = 0, momentum: Int = 0) -> Bool? {
        guard drawsRustPage, usesRustWheel, let page = rustPagePlace, hostedPage?.settle() != false else { return nil }
        if momentum == 0, turnsSwiftPage(dx: dx, dy: dy) {
            wakeHostedPage()
            return nil
        }
        let before = hostedPage?.scrolls
        let answer = wheelRustPage(page.handle, page.size, scale: page.scale, at: p, dx: dx, dy: dy, precise: precise, phase: phase, momentum: momentum)
        let begins = phase == 0 && momentum == 0
        if begins { glideOwner = .page }
        (rustWheelMoves, rustWheelPoint, rustRollPoint) = (true, begins && precise ? p : nil, precise ? nil : p)
        if hostedPage?.usesSwipes == true {
            hostedPage?.followSwipes { wakeHostedPage() }
            if painter.swipes.tracksReveal { claimedWheel?(p, HostWheel(dx: dx, dy: dy, precise: precise)) }
        }
        if answer.moved { lookAfterRustScroll(p) }
        if precise, answer.consumed || answer.moved { rustTurnedAt = clock.now }
        if answer.consumed || answer.moved { loom_host_redraw() }
        guard !answer.consumed, momentum == 0, answer.moved, let before, let hostedPage else { return answer.consumed }
        return !before.elementsEqual(hostedPage.scrolls) { $0.instance == $1.instance && $0.offset == $1.offset }
    }

    private func turnsSwiftPage(dx: Double, dy: Double) -> Bool {
        guard hostedPage != nil, runtime.hasPagers, clock.now - rustTurnedAt > scrollRouter.gestureTimeout else { return false }
        return abs(dx) > abs(dy) || scrollRouter.isLocked(at: clock.now)
    }

    func stopRustWheel() {
        if rustWheelMoves, let page = rustPagePlace { _ = inputRustPage(page.handle, page.size, scale: page.scale, at: .zero, events: [[.int(9), .bool(false)]]) }
    }

    func endRustWheel(_ phase: Int) {
        if let p = rustWheelPoint { _ = turnRustPage(p, dx: 0, dy: 0, precise: true, phase: phase) }
        (rustWheelPoint, rustTurnedAt) = (nil, -.infinity)
    }

    private func dropRustSwipe() {
        guard drawsRustPage, let hostedPage, hostedPage.settle(), let page = rustPagePlace else { return }
        _ = inputRustPage(page.handle, page.size, scale: page.scale, at: .zero, events: [[.int(14)]])
        hostedPage.followSwipes { wakeHostedPage() }
        loom_host_redraw()
    }
    #else
    var drawsRustPage: Bool { false }
    func wakeHostedPage(byWheel: Bool = false) {}
    func glidesInRust(_ element: Element) -> Bool { false }
    public func wakeForReading() {}
    private var holdsRustSwipe: Bool { false }
    private func dropRustSwipe() {}
    @discardableResult
    func hostedPointer(_ events: [[Value]], at p: CGPoint, modifiers: UInt32) -> Bool { false }
    private func hostedMove(_ p: CGPoint, held: Bool, modifiers: UInt32) -> Bool { false }
    func stopRustWheel() {}
    func endRustWheel(_ phase: Int) {}
    #endif
    public let origin: AnyObject?
    #if !LOOM_ANDROID_DEMO
    let models: LoomModelAssetSource?
    let ownSounds: LoomAudioAssetSource?
    #endif
    let probe: Probe?
    private(set) var openedSession: LoomLayoutSession?
    public var session: LoomLayoutSession { openedSession ?? open() }
    let scrollActions = ScrollActions()
    let overlayEffects = OverlayEffects()
    private lazy var focusedFieldSlot = document.slot(named: "$focusedField")
    public let document: Document
    private var state: [String: Value]
    private let libraries: LoomLibraries
    private let opensRightToLeft: Bool
    public var rightToLeft: Bool { openedSession?.engine.rightToLeft ?? opensRightToLeft }
    public let trust: LoomTrust
    var maximumElements = LoomRuntimeLimits.elements
    public let clock: Clock
    private(set) lazy var timers = Clock(like: clock, runs: keepsTimers)
    var bell: (due: Double, source: DispatchSourceTimer)?, isRinging = false
    public let environment: Environment
    public let type: Typesetter
    public let images: Images
    public let painter: Painter
    private var laidOutGlass: (backend: GlassBackend, reduced: Bool)?
    var glassPull: LoomGlassPull?
    var segmenting: Element?
    weak var hoveredSegments: Element?
    var theme: Palette { didSet { themeIdentity = theme.identity } }
    public private(set) lazy var themeIdentity = theme.identity
    public var keepsTheme = false
    private var chosenTheme: (() throws -> Palette)?
    public private(set) var wearsOpenerTheme = false
    private var tokenState: Value?
    private lazy var openingMeta = document.openingMeta(state: state, environment: environment)
    private let shade: String?
    public private(set) var background = Ink.clear
    var updates: [String: Value]
    public private(set) var size: CGSize
    private var pointer: CGPoint?
    private let hoverHandler = LoomHoverHandler(keepsElement: true)
    private var cursorChecks = CursorChecks()
    var shownCursor: UInt32??
    private var heldCursor: UInt32??
    private var drawnPointer: PointerLook?
    private var drawnDue: Double?
    var awaitsFrame = false
    private weak var pressedSpoiler: Element?
    private var pressedLink: (Element, String)?
    private var pressedTextAction: LoomTextActionHit?
    var hoveredTextAction: LoomTextActionHit?
    let drops = LoomDropSession(LoomDropContents(kinds: DropKinds.files))
    private var pressStart = CGPoint.zero
    private(set) var pointerPress: LoomPointerPress?
    private var buttonPressCancelled = false
    private var pinches: [LoomEventKind: PinchRoute] = [:]
    var hostPinch: ((LoomEventKind, CGPoint, Double, Pinch) -> Void)?
    private(set) var pressedAt = CGPoint.zero
    public var menuPoint = CGPoint.zero
    public private(set) var menuButton: CGRect?
    public static var isWindowActive: () -> Bool = { RenderWindows.current.isActive }
    #if LOOM_PORTABLE
    public static var speller: LoomSpellingChecker?
    #endif
    var wasActive = false
    private var drag: Element?
    private var adjusted: TimeEntry?
    private var scrubState = LoomScrubState()
    private var knobGrab: CGPoint?
    package var gestures = LoomGestureState()
    private var pressedToken: (hit: TokenList.Hit, keepsFocus: Bool)?
    private var passed = false
    private var selecting = false { didSet { if !selecting { cancelDragScroll() } } }
    private var cancelDragScroll: () -> Void = {}
    private var pressedWord: Range<Int>?
    private var pressClicks = 1
    private var hoveredRows = 0
    var drawnPlaces: (Int, Int, Int?, Bool) = (0, 0, 0, false)
    var stirred = false
    private var composed: (text: String, session: UInt64)?
    private var selectingText = false
    private var selectionGrew = false
    private var clearing = false
    private var legendPress: ChartLegendPress?
    private var traced = ""
    private var longPress: (() -> Void)?
    let tooltips: Tooltips
    var hostTooltip: (CGPoint) -> AnyObject? = { _ in nil }
    public var scrollRouter = ScrollRouter()
    var glideOwner: GlideOwner?
    var wheelRoll: (element: Element, point: CGPoint, rest: Double, hidden: Double, speed: Double, time: Double)?
    var titleWheel = TitleWheel()
    var scrollModifiers: UInt32 = 0
    var passesThroughNonInteractive = false
    var isReached: ((CGPoint) -> Bool)?
    var routesKeys = true
    var routesShortcutKeys = true
    var isAccessibilityHidden = false
    var viewSpeech: (() -> (role: LoomAccessibilityRole?, label: String?))?
    var isSecret = false
    public var dragThreshold = LoomPressTravel.dragThreshold
    var accessHost: () -> (isOutside: Bool, screen: Screen?) = { (false, nil) }
    var isWithheld: (_ readsSensitive: Bool) -> Bool = { _ in false }
    var accessHitTest: () -> ((CGPoint) -> Bool)? = { nil }
    var isOutsideAccess: Bool { isAccessibilityHidden || accessHost().isOutside }
    public var inputCaptureHint: String?
    public var textFieldInset: CGFloat {
        get { type.textFieldInset }
        set { type.textFieldInset = newValue }
    }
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
    #if LOOM_PORTABLE
    var selectionRules = LoomSurfaceTextRules()
    var hostMeasure: LoomNativeControlMeasure?
    var pinchPaths: [LoomEventKind: [PinchedView]] = [:]
    var swipeIcons: LoomRevealIconFactory?
    var claimedSwipe: ((LoomInputEvent) -> Void)?
    #endif
    var publishedSize: CGSize?
    var cancelScrollEnd: () -> Void = {}
    var windowScroll: (() -> Void)?
    var liveScrollRests = false
    var glideStarted: (Element) -> Void = { _ in }
    var hostWheel: ((CGPoint, HostWheel) -> Bool)?
    var claimedWheel: ((CGPoint, HostWheel) -> Void)?
    var hostTakesWheel: ((CGPoint, HostWheel) -> Bool)?
    var refusesWheel: ((CGPoint, HostWheel) -> Bool)?
    var declinesWheel: ((CGPoint, HostWheel) -> Bool)?
    var holdingScreen: (() -> Screen?)?
    lazy var scrollPathPage: () -> Screen? = { [weak self] in self }
    var wheelPath = WheelPath()
    var movesUnderPointer = false { didSet { if movesUnderPointer, !drawing { asksForFrame() } } }
    var asksForFrame: () -> Void = { loom_host_redraw() }
    var userScrolled: () -> Void = {}
    var pageSwipes: [ObjectIdentifier: PageSwipe] = [:]
    var slides: [ObjectIdentifier: Slide] = [:]
    var elasticEdge: ElasticEdge?
    var landed = false
    static weak var touchedScroll: Element?
    public weak var documentLiveScroll: Element?
    var liveScrollIsGesture = false
    public var documentLiveScrollOffset: CGFloat = 0
    var cancelLiveEnd: () -> Void = {}
    private var swipePress = false
    private var pendingFieldText: [String: String] = [:]
    #if LOOM_PORTABLE
    private var carried: Carried?
    #endif
    var holdsOldSecrets = false
    private var shown = false
    private(set) var drawing = false
    private(set) weak var frameRoot: Screen?
    public private(set) var frameNumber: UInt64 = 0
    private(set) var scale = 1.0
    let themeListeners = LoomThemeListeners()
    struct Described: Hashable { let id: UInt64, part: UInt32 }
    var described: [Described: Access.Node] = [:]
    var hostedOwners = HostedOwners()
    var busySpeech = BusySpeech()
    private let loadMore = LoomLoadMoreTracker()
    private var unrevealed: Element?
    public private(set) weak var focused: Element? { didSet { if let focused { hostFocus?(focused) } } }
    private weak var spoken: Element?
    public func speak(_ element: Element?) { spoken = element }
    var wantedFocus: (id: String?, selectAll: Bool)?
    var wantedShakes: [(id: String, whole: Bool, silent: Bool)] = []
    private weak var leaving: Field?
    public var nested: [String: Screen] = [:]
    private var nestedBefore: [String: Screen] = [:]
    public private(set) var flights: Flights?
    public weak var parent: Screen?
    private(set) weak var hostElement: Element?
    private var layoutOriginAtPaint = CGPoint.zero
    var lastInputPath: [Screen]?
    var hoveredChild: Screen?
    var hoveredHolders: [Screen] = []
    var childPointer = CGPoint.zero
    weak var pressedChild: Screen?
    private weak var secondaryChild: Screen?
    weak var draggedChild: Screen?
    var dropInput: ((CGPoint?, String?) -> Bool)?
    var cancelFieldDropScroll: () -> Void = {}
    public private(set) var placement = Affine()
    var slid = CGPoint.zero
    public var keyScreen: (() -> Screen?)?
    public var hasKeyboard = { true }
    public var paintsBackground = true
    var startsSourcesOnOpen = true
    private let children = ChildScreens()
    private weak var sizedBy: Screen?
    private var isOpen = false
    var raised: [String: RaisedLayer] = [:]
    var lifted: [String: Screen] = [:]
    var inLayers: [String: Screen] = [:]
    var beganNumber: UInt64?
    private var awaitsPictures = false
    public var embedded: ((String) -> Screen?)? {
        didSet {
            type.measureChild = embedded == nil ? nil : { [weak self] in self?.measureChild($0, offered: $1) }
            guard isOpen else { return }
            invalidateLayout()
            loom_host_redraw()
        }
    }
    public var emitted: ((String, [Value]) -> Bool)?
    var needsFlush: (() -> Void)?
    var rowsChanged: (() -> Void)?
    var spoilersChanged: (() -> Void)?
    var onFieldSync: ((Field?, Bool) -> Void)?
    var handsOverFocus: ((Screen, Bool) -> Bool)?
    var typed: ((String, String, Int) -> Void)?
    var pressed: ((String, String, Range<Int>) -> Bool)?
    var submitted: ((String, String) -> Void)?
    public var returned: (() -> Void)?
    var opened: ((String) -> Void)?
    #if !LOOM_ANDROID_DEMO
    public private(set) lazy var physicsSimulation = makePhysics()
    private(set) lazy var gamePictures = physicsSimulation.map { GamePictures($0, images) }
    var physicsLetterSets: [ObjectIdentifier: WeakPhysicsLetters] = [:]
    private var syncedBodies: BodySyncStamp?
    private(set) lazy var scenes = SceneDriver3D.applies(to: document) ? Scenes(self) : nil
    #endif
    #if LOOM_PORTABLE
    private var secretInputs: [String: DesktopSecretInput] = [:]
    private var refreshingInputs = false
    private(set) lazy var sound = LoomAudioPlugin.applies(to: document) ? LoomAudioPlugin(view: self) : nil
    #endif
    var resized: ((CGSize) -> Void)?
    var arranged: ((CGSize, Double, Double) -> Void)?
    public var title: String
    public let initialSize: CGSize

    public var runtime: LoomRuntime { session.runtime }

    public init(_ parts: Parts) {
        let images = parts.images, document = parts.document
        (self.document, title, state, updates, libraries) = (document, parts.title, parts.state, parts.updates, parts.libraries)
        (size, initialSize, opensRightToLeft, trust) = (parts.size, parts.size, parts.rightToLeft, parts.trust)
        (origin, probe) = (parts.origin, parts.probe)
        #if !LOOM_ANDROID_DEMO
        (models, ownSounds) = (parts.models, parts.sounds)
        #endif
        (theme, chosenTheme, self.images, environment, clock) = (parts.theme, parts.chosenTheme, images, parts.environment, parts.clock)
        shade = parts.background ?? document.meta["background"]?.asString
        (tooltips, type) = (Tooltips(clock), Typesetter(palette: theme, images: images))
        if probe?.keepsSizeSlots == true { publishedSize = size }
        painter = Painter(type: type, images: images, clock: clock, document: document)
        environment.type = type
        environment.sizes = { images.size($0) }
        environment.symbols = { images.drawsSymbol($0) }
        (painter.nativeControls, painter.isFixture, type.hostsTextFields) = (parts.nativeControls, parts.isFixture, parts.nativeControls.contains(.textField))
        painter.framed = { [unowned self] in betweenFrames($0) }
        (painter.changingNodes, painter.swappingNodes) = (document.contentTransitionNodes, document.containerTransitionNodes)
        dress(nil)
    }

    public convenience init(document: Document, title: String, size: CGSize, state: [String: Value], rightToLeft: Bool = false, palette: Palette? = nil, images: Images? = nil, libraries: LoomLibraries = .standard, trust: LoomTrust = .app, fallback: LoomEnvironment? = nil) throws {
        let clock = Clock(), environment = try Environment(nil)
        environment.fallback = fallback
        var parts = Parts(document: document, title: title, size: size, theme: try palette ?? Palette(file: nil, name: "Day"), images: try images ?? Images(icons: nil, media: nil),
                          environment: environment, libraries: clock.install(in: libraries, for: document), clock: clock)
        (parts.trust, parts.state, parts.rightToLeft) = (trust, state, rightToLeft)
        self.init(parts)
    }

    public func change(_ animation: Double, _ body: (LoomRuntime) -> Void) {
        if animation > 0 { runtime.animateNextFlush(animation) }
        body(runtime)
    }

    public func count(_ slot: String) -> Int { runtime.value(of: slot)?.asList?.count ?? 0 }

    public func followSystemTheme() {
        guard let palette = try? chosenTheme?(), palette.isDark != theme.isDark else { return }
        wear(palette)
        loom_host_redraw()
    }

    public func takeTheme(of other: Screen) {
        (theme, chosenTheme, wearsOpenerTheme) = (other.theme, other.chosenTheme, true)
        dress(tokenState)
    }

    #if LOOM_PORTABLE
    public func keepOpenerTheme(of old: Screen) {
        takeTheme(of: old)
        if let edited = try? chosenTheme?() { wear(edited) }
    }

    public func resume(_ carried: Carried, except edited: Set<String>) {
        state.merge(carried.slots.filter { !edited.contains($0.key) }) { $1 }
        state["$focusedField"] = nil
        updates = updates.filter { edited.contains($0.key) }
        self.carried = carried
    }

    #endif

    public func repaint(dark: Bool) {
        guard let palette = try? Palette(file: nil, name: dark ? "Night" : "Day") else { return }
        wear(palette)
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

    private func dress(_ state: Value?) {
        tokenState = state
        var palette = theme
        palette.apply(tokens: [document.meta["tokens"], state])
        type.palette = palette
        background = shade == "clear" ? palette.ink(.token("background"), "background") : palette.ink(shade.flatMap { ColorRef(string: $0) }, "background")
        themeListeners.notify()
    }

    func installed(in libraries: LoomLibraries) -> LoomLibraries {
        var installed = overlayEffects.install(in: scrollActions.install(in: libraries, for: document), for: document)
        #if !LOOM_ANDROID_DEMO
        if let scenes { installed = scenes.install(in: installed) }
        #endif
        return installed
    }

    private func open() -> LoomLayoutSession {
        #if !LOOM_ANDROID_DEMO
        if LoomPhysicsSimulation.applies(to: document) { Loom2D.registerFunctions() }
        #endif
        let images = images, clock = clock, installed = installed(in: libraries)
        let state = rightToLeft ? state.merging(["env.rtl": .bool(true)]) { $1 } : state
        func makeSession() -> LoomLayoutSession {
            LoomLayoutSession(document: document, state: SystemDisplay.settings.seeded(state, for: document), measurer: type, environment: environment, libraries: probe?.libraries(installed) ?? installed, trust: trust, maximumElements: maximumElements, visibleRowsOnly: true,
                              imageSizes: { images.size($0) })
        }
        let made = probe?.diagnostics.map { $0.withRecording(makeSession) } ?? makeSession()
        made.engine.rightToLeft = rightToLeft
        made.hostRules.buildsRowsAheadLater = probe == nil
        made.engine.holdsHiddenPages = made.runtime.hasPagers && !made.runtime.hasGeometryBindings
        made.runtime.profiler = probe?.profiler
        made.runtime.actionTimerClock = { [weak self] in self?.timer($0, $1, $2) }
        probe?.prepare(made.runtime)
        made.runtime.delegate = self
        made.flushed = { [weak self, weak made, transitions = painter.transitions] in
            transitions.flushed($0, animation: $1)
            #if LOOM_PORTABLE
            if !$0.formerChildren.isEmpty { self?.keepLeavingVideos($0) }
            #endif
            if let self, let made, self.type.spoilers.cover(outside: made.runtime.root) { self.spoilersChanged?() }
        }
        made.willMoveRows = { [weak self] rows in for row in rows { self?.painter.rowMoves.pictures[ObjectIdentifier(row)] = self.flatMap { FlightPicture.taken(of: row, in: $0) } } }
        SystemDisplay.adopt(made.runtime, given: state)
        if document.meta["requires"] == nil, !document.handlers.contains(where: { $0.name == Document.openingMetaHandler }) {
            self.state = [:]
        }
        painter.swipes.perform = { [weak runtime = made.runtime] in runtime?.perform(action: $0, on: $1, arguments: $2) }
        painter.swipes.reducesMotion = { [weak self] in self?.reducesMotion ?? false }
        painter.swipes.busy = { [weak self] in self?.isBusy($0) ?? false }
        painter.follow(made)
        openedSession = made
        if startsSourcesOnOpen { made.runtime.activateSources() }
        isOpen = true
        return made
    }

    public func loomRuntime(_ runtime: LoomRuntime, emitted name: String, args: [Value]) {
        if let emitted, emitted(name, args) { return }
        Log.note("event \(name)(\(args.map(\.text).joined(separator: ", ")))")
    }

    public func loomRuntimeNeedsFlush(_ runtime: LoomRuntime) {
        if isRinging, !runtime.awaitsFlush { return }
        needsFlush?()
        if updates.isEmpty { redraw() }
    }

    public func loomFrames(maxFps: Double, _ tick: @escaping (Double) -> Void) -> () -> Void {
        redraw()
        let id = clock.frames.add(maxFps: maxFps, initialTimestamp: drawing ? clock.advanced : nil, tick: tick)
        return { [weak clock] in clock?.frames.remove(id) }
    }

    public func loomRuntimeWillScheduleActions(_ runtime: LoomRuntime) { LeftTimers.follow(self) }

    public func frame(_ size: CGSize, scale: Double, time: Double, on canvas: Canvas = .empty) {
        placement = Affine()
        frame(size, scale: scale, time: time, on: canvas, visible: .everywhere, rootScreen: self, number: frameNumber &+ 1)
    }

    func withChildCanvas(in rect: CGRect, _ radii: Radii, on canvas: Canvas, inLayer: Bool, _ draw: (Canvas) -> Void) {
        if inLayer { return draw(canvas) }
        func place(_ parent: Canvas) {
            draw(parent.moved(Double(rect.minX), Double(rect.minY)))
        }
        if painter.isStage { place(canvas) } else { canvas.clipping(rect, radii, place) }
    }

    func frame(_ size: CGSize, scale: Double, time: Double, on canvas: Canvas, visible: Area, rootScreen: Screen, number: UInt64) {
        let resumingFrames = frameRoot !== rootScreen || number &- frameNumber > 1
        frameRoot = rootScreen
        frameNumber = number
        arranged?(size, scale, time)
        if size != self.size || !shown { resized?(size) }
        if size != self.size {
            if let menu = painter.menu, menu.frame.maxX > size.width || menu.frame.maxY > size.height { painter.menu = nil }
        }
        var canvas = canvas
        canvas.scale = scale
        self.size = size
        shown = true
        drawing = true
        defer { drawing = false }
        follow(scale: scale)
        clock.advance(to: time, resumingFrames: resumingFrames, with: rootScreen.clock)
        if !keepsTimers { advanceTimers(to: time) }
        #if os(Linux) || os(Windows)
        if drawRustPage(size, scale: scale, time: time, canvas: canvas) { return finishRustPage(at: time) }
        #endif
        painter.embed = embedded == nil && inLayers.isEmpty ? nil : { [weak self, weak rootScreen] name, element, canvas, rect, radii, visible in
            guard let self else { return false }
            if let layer = self.raised[name] {
                if layer.presented != nil, let rootScreen { layer.screen.beginAhead(of: rootScreen, at: time) }
                self.paint(layer, in: rect, radii, on: canvas, betweenFrames: false)
                return true
            }
            if let child = self.lifted[name] {
                child.painter.paintLifted(on: canvas)
                return true
            }
            let layer = self.inLayers[name]
            guard let rootScreen, let child = layer ?? self.embedded?(name) else { return false }
            self.prepare(child, for: element)
            self.nested[name] = child
            child.parent = self
            child.hostElement = element
            child.layoutOriginAtPaint = self.window(element).apply(.zero)
            self.withChildCanvas(in: rect, radii, on: canvas, inLayer: layer != nil) { inner in
                child.placement = inner.place
                child.frame(rect.size, scale: scale, time: time, on: inner, visible: visible, rootScreen: rootScreen, number: number)
            }
            return true
        }
        type.spoilers.time = time
        type.sweep()
        session.engine.scale = CGFloat(scale)
        session.engine.interfaceScale = RenderWindows.current.interfaceScale
        painter.dustLimit = runtime.trust == .untrusted ? 300 : nil
        painter.trusted = runtime.trust == .app
        painter.animations.limits = LoomMotionLimits.of(runtime.trust)
        painter.replicaLimit = LoomReplicas.limit(runtime.trust)
        painter.silhouetteLimit = AlphaMorphologyPlan.limit(blur: 64, trust: runtime.trust)
        painter.scale = CGFloat(scale)
        takeUpdates(in: size)
        keepElements()
        let glass = (backend: GlassSetting.active, reduced: GlassSetting.reducesTransparency)
        if laidOutGlass.map({ $0 != glass }) ?? true {
            if laidOutGlass != nil { runtime.invalidateAllLayout() }
            laidOutGlass = glass
        }
        if parent == nil { GlassSetting.report() }
        stepSlides(at: time)
        stepEdge()
        if session.awaitsRows { session.buildMoreRows() }
        var root = layout(in: size)
        #if LOOM_PORTABLE
        if let carried {
            self.carried = nil
            finishOpening()
            restore(carried)
            root = layout(in: size)
        }
        #endif
        let scrolling = scrollActions.update(self, session: session, time: time)
        if followBar() { root = layout(in: size) }
        if let e = unrevealed {
            unrevealed = nil
            if e === painter.field?.element || e === painter.timeEntry?.element || e === focused {
                reveal(e, pages: false, margin: LoomFocusTraversal.revealMargin)
                root = layout(in: size)
            }
        }
        if documentLiveScroll != nil {
            if liveScrollRests { endLiveScroll() } else { followLiveScroll() }
            root = runtime.hasPendingChanges ? layout(in: size) : runtime.root
        }
        root = settle() ?? root
        if let field = leaving {
            leaving = nil
            if painter.field === field {
                focus(nil)
                root = layout(in: size)
            }
        }
        if let wanted = wantedFocus, hasKeyboard() {
            wantedFocus = nil
            if wanted.id == nil ? focusFirstField() : focusField(wanted.id, selectAll: wanted.selectAll) { root = layout(in: size) }
        }
        if !wantedShakes.isEmpty {
            let wanted = wantedShakes
            wantedShakes = []
            for item in wanted { shake(item.id, whole: item.whole, silent: item.silent) }
            root = layout(in: size)
        }
        if startSlides(at: time) { root = layout(in: size) }
        checkReorder()
        if let e = focused, !LoomFocusTraversal.isVisible(e, in: runtime, forTab: false) { focused = nil }
        endStoppedInput(at: time)
        if let selection = painter.selection {
            let e = selection.element
            if !fieldIsVisible(e) || e?.style.selectable != true || e.map({ type.selectable($0).text }) != selection.text { painter.selection = nil }
        }
        if let field = painter.field {
            if field.element.map(Field.opens) == false || !fieldIsVisible(field.element) {
                focus(nil)
            } else {
                let changed = field.sync()
                reveal(field, always: changed)
                if changed { onFieldSync?(field, false) }
            }
        }
        if let drag = painter.textDrag, !drag.isCurrent(with: painter.field) { cancelTextDrag() }
        let closed = painter.texts.syncSearches(in: runtime)
        for e in closed { reportFocus(e, focused: false, responder: false) }
        if !closed.isEmpty, runtime.hasPendingChanges { root = layout(in: size) }
        adjusted = nil
        if let entry = painter.timeEntry {
            if let e = entry.element, fieldIsVisible(e), !e.style.disabled { entry.sync(e) } else { focus(nil) }
        }
        let tokens = document.meta["tokensState"]?.asString.flatMap { runtime.value(of: $0) }
        if tokens != tokenState {
            dress(tokens)
            if !themeListeners.isEmpty { root = layout(in: size) }
        }
        if rootScreen === self { flights?.step(at: time) }
        painter.flights = rootScreen.flights.flatMap { $0.isIdle ? nil : $0 }
        if painter.flights?.update(self) == true {
            root = layout(in: size)
            root = settle() ?? root
        }
        painter.tabs?.sync(self)
        if let pins = painter.rowPins {
            pins.update(self)
            root = runtime.root
        }
        painter.scrollPaths?.follow(self)
        let swiping = painter.swipes.update(root: root)
        if parent == nil {
            GlassHost.size = size
            GlassHost.scale = scale
            GlassClock.frame(time)
        }
        painter.time = time
        if session.awaitsRows, [painter.bar.shown, painter.scrolled?.element].contains(where: { $0.map { painter.indicator($0) > 0 && session.awaitsRows(in: $0, size) } == true }) { finishOpening() }
        painter.mediaOffset = clock.mediaOffset
        painter.reducesMotion = reducesMotion
        painter.tilts.scale = scale
        painter.focusRing = focused == nil ? nil : { [weak self] in self?.focusRing }
        painter.ringed = focused
        overlayEffects.start(limit: OverlayEffectPlan.limit(for: runtime.trust), rightToLeft: self.rightToLeft, still: reducesMotion) { [unowned self] in elementFrame($0) }
        painter.overlays = overlayEffects.count == 0 ? nil : { [unowned self] canvas in overlayEffects.draw(at: time) { painter.overlay($0, canvas, $1, $2) } }
        (nestedBefore, nested) = (nested, [:])
        #if !LOOM_ANDROID_DEMO
        if let physics = physicsSimulation {
            let stamp = BodySyncStamp(changes: runtime.changeCount, moves: session.engine.moveCount, rows: session.rowGeneration, scale: scale,
                                      isFocused: isPhysicsFocused, actions: runtime.userActions)
            if stamp != syncedBodies {
                syncedBodies = stamp
                physics.sync()
            }
            physics.followScrolls()
            painter.bodies = physics
            painter.confetti = { [unowned self] e, canvas in paintConfetti(in: e, canvas) }
            painter.physicsLetters = { [unowned self] e, placed, canvas, visible in paintPhysicsLetters(e, placed, canvas, visible) }
            if let gamePictures { painter.game = { [unowned self] in gamePictures.paint($0, $1, $2, turn: painter.turn, visible: $3) } }
        }
        #endif
        painter.settleToggles()
        #if !LOOM_ANDROID_DEMO
        if let scenes {
            scenes.sync()
            if let panels = scenes.panels {
                panels.bodies = physicsSimulation
                painter.bodies = panels
            }
            painter.scene = { [unowned self] in scenes.paint($0, $1, $2, $3, turn: painter.turn, visible: $4) }
        }
        #endif
        awaitsFrame = false
        let wake = timed(.painter) { painter.paint(root, size: size, background: paintsBackground ? background : .clear, on: canvas, visible: visible) }
        lifted.values.forEach { $0.painter.finishLifted() }
        raised.values.forEach { $0.screen.painter.finishRaised() }
        for child in nested.values {
            child.painter.finishRaised()
            if child.awaitsPictures { child.finishPictures() }
        }
        forgetDrawnSecrets()
        let places: (Int, Int, Int?, Bool) = (runtime.changeCount, session.engine.moveCount, painter.scrollPlaces, painter.moves || scrolling)
        if places != drawnPlaces || places.3 {
            if places.3 || drawnPlaces.2 != nil || (places.0, places.1) != (drawnPlaces.0, drawnPlaces.1) { rootScreen.stirred = true }
            tooltips.follow(inside)
        }
        drawnPlaces = places
        drawnPointer = pointerLook
        if parent == nil { closeStaleMenu() }
        if parent == nil, let tip = tooltip { painter.paint(tooltip: tip.text, at: tip.at, in: size, tip.palette, on: canvas) }
        let hinting = PointerLock.paintHint(on: self, canvas, at: time)
        if let child = pressedChild, !nested.values.contains(where: { $0 === child }) {
            if hosts(child) {
                child.cancelReorder()
                child.releaseBar()
            } else {
                settlePress(endsScrub: false)
            }
        }
        for child in nestedBefore.values where !nested.values.contains(where: { $0 === child }) {
            child.cancelScroll()
            child.releaseKeys()
        }
        nestedBefore = [:]
        let rowsChanged = hoveredRows != session.rowGeneration || landed
        hoveredRows = session.rowGeneration
        landed = false
        let gone = screensToExit.filter { !isNested($0) }
        if !gone.isEmpty {
            forget(gone)
            gone.forEach { $0.exit() }
            hoverAfterScroll(childPointer)
        } else if let pointer {
            if rowsChanged || hoverHandler.element.map({ $0.style.disabled || !fieldIsVisible($0) }) == true { hoverAfterScroll(pointer) }
        }
        let looksAgain = movesUnderPointer && pressedChild == nil
        if looksAgain { movesUnderPointer = false }
        let followersMoved = painter.scrollPaths?.moved == true || nested.values.contains { $0.painter.rowPins?.moved == true || $0.painter.scrollPaths?.moved == true }
        if looksAgain || followersMoved, let p = hoveredChild == nil ? pointer : childPointer { hoverAfterScroll(p) }
        if pinches.values.contains(where: { route in route.child.map { child in !nested.values.contains { $0 === child } } == true }) { cancelPinch() }
        if let p = hoveredChild == nil ? tooltips.pointer ?? pointer : childPointer {
            let drawsAgainSoon = swiping || scrolling || !slides.isEmpty || [wake, painter.paced].contains { $0.map { $0 <= 1.0 / 30 } == true }
            if cursorChecks.isDue(at: p, time: time, drawsAgainSoon: drawsAgainSoon) {
                if pointer != nil { shownCursor = .some(cursor(at: p)) }
                if stirred, pressedChild == nil, restsUnderPointer, !top.showsMenu, !isUnderMenu { lookAgain(at: p) }
            }
        }
        if parent == nil, pointer != nil || hoveredChild != nil { RenderWindows.current.show(cursor: pointerCursorKind) }
        publish()
        var speaking: Double?
        if parent == nil {
            RenderWindows.current.shield(showsGuarded)
            speaking = describe(at: time)
        }
        #if LOOM_PORTABLE
        sound?.didRender()
        tiltsMoved()
        hostingView?.didDrawEmoji()
        #endif
        if painter.flights == nil || rootScreen === self { finishPictures() }
        for screen in painter.flights != nil && rootScreen === self ? documents : [self] { screen.sendTimerEvents() }
        sendMediaEvents()
        for layer in raised.values where layer.presented != nil {
            layer.screen.sendTimerEvents()
            layer.screen.sendMediaEvents()
        }
        for then in overlayEffects.takeFinished() { then() }
        loadMore.check(runtime) { _ = runtime.handle("loadMore", [.string($0)]) }
        if session.awaitsRows || parent == nil && pinsLag { painter.again(0) }
        #if LOOM_PORTABLE
        if hostingView?.slotsLag == true { loom_host_redraw() }
        #endif
        drawnDue = clock.next
        let due = [drawnDue, rootScreen === self ? flights?.next : nil].compactMap { $0 }.min().map { max(0, $0 - time) }
        if let next = [painter.wake, due, hinting, speaking, swiping || scrolling || !slides.isEmpty || elasticEdge?.isHeld == false ? 1.0 / 60 : nil].compactMap({ $0 }).min() { RenderWindows.current.wake(after: next) }
        if let paced = painter.paced { RenderWindows.current.pace(paced) }
    }

    var pinsLag: Bool { painter.rowPins?.lags == true || nested.values.contains(where: \.pinsLag) }

    var shownDocuments: [String: Screen] { nested.merging(nestedBefore) { now, _ in now } }
    func shownDocument(_ name: String) -> Screen? { nested[name] ?? nestedBefore[name] }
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

    public func take(_ flights: Flights) {
        self.flights = flights
        painter.flightsPaint = { [unowned self] canvas in
            guard frameRoot === self else { return }
            flights.paint(on: canvas, in: self)
            for screen in documents where screen.painter.flights != nil {
                screen.painter.animations.end()
                if screen !== self { screen.finishPictures() }
            }
        }
    }

    private func sendTimerEvents() {
        for (e, action, event) in painter.takeFireTimerEvents() {
            runtime.perform(action: action, on: e, arguments: [.string(event.rawValue)])
        }
    }

    private func finishPictures() {
        awaitsPictures = painter.awaitsParts
        guard !awaitsPictures else { return }
        #if !LOOM_ANDROID_DEMO
        let wasDrawing = drawing
        drawing = true
        defer { drawing = wasDrawing }
        scenes?.finish(turn: painter.turn)
        gamePictures?.finish(turn: painter.turn)
        #endif
    }

    var isShielded = false
    var isHeldFromCapture: () -> Bool = { false }
    var showsGuarded: Bool { isShielded || painter.showsGuarded || nested.values.contains(where: \.showsGuarded) }

    func takeUpdates(in size: CGSize? = nil) {
        for (name, value) in updates { runtime.set(name, value) }
        updates = [:]
        if let size, publishedSize != size { publishedSize = size; runtime.publishViewSize(size) }
    }

    public func measure(width: CGFloat, limit: CGFloat, inset: CGFloat, scale: Double, time: Double) -> (height: CGFloat, list: Element?) {
        session.engine.holdsHiddenPages = false
        let (root, list) = fitList(in: CGSize(width: width, height: limit), inset: inset, scale: scale, time: time)
        return (session.engine.size(root, CGSize(width: width, height: .infinity)).height, list)
    }

    public func fitList(in room: CGSize, inset: CGFloat, scale: Double, time: Double) -> (root: Element, list: Element?) {
        if !shown {
            clock.join(at: time)
            clock.advance(to: time, resumingFrames: true)
            if !keepsTimers { advanceTimers(to: time) }
        }
        takeUpdates()
        keepElements()
        session.engine.scale = CGFloat(scale)
        session.engine.interfaceScale = RenderWindows.current.interfaceScale
        let viewport = CGSize(width: room.width, height: shown ? size.height : room.height)
        let root = layout(in: viewport)
        let (list, changed) = session.insetTopLists(by: inset) { window($0).apply(.zero).y < 1 }
        return (changed && list != nil ? layout(in: viewport) : root, list)
    }

    public func openMenus(under button: CGRect, _ handler: () -> Void) {
        let corner = CGPoint(x: rightToLeft ? button.minX : button.maxX, y: button.maxY)
        (menuPoint, menuButton) = (placement.inverse?.apply(corner) ?? corner, button)
        defer { menuButton = nil }
        handler()
    }

    private func keepElements() {
        gestures.drag?.follow(in: runtime)
        gestures.press?.follow(in: runtime)
        session.keptElements = keptElements
    }

    private func hosts(_ child: Screen) -> Bool {
        guard let host = child.hostElement, fieldIsVisible(host) else { return false }
        return embedded?(Painter.source(host)) === child
    }

    private var keptElements: [Element] {
        [hostRow, pressedChild?.hostElement, segmenting, painter.field?.element, focused, painter.selection?.element, painter.timeEntry?.element, gestures.magnifyTarget, gestures.rotateTarget, painter.pressed, gestures.press?.element, drag, gestures.drag?.element, painter.reorder?.row, painter.bar.held, hoverHandler.element, scrubState.active?.element, scrubState.hover?.element].compactMap { $0 } + drops.elements + painter.swipes.elements + painter.stepThumbs.values.map(\.element) + scrollActions.keptTargets
    }

    public func isBusy(_ e: Element) -> Bool { runtime.hasBusy && e.isInBusySubtree || hosting.map { $0.parent.isBusy($0.element) } == true }

    public func hit(_ p: CGPoint, _ match: (Element) -> Bool) -> (element: Element, local: CGPoint)? {
        guard let found = uncoveredHit(p, { e, _ in match(e) }), !isBusy(found.element) else { return nil }
        return found
    }

    private func uncoveredHit(_ p: CGPoint, _ match: (Element, CGPoint) -> Bool) -> (element: Element, local: CGPoint)? {
        var cover = LoomNativeCover(in: runtime.document, isRaised: hostRaises)
        return hit(runtime.root, p) { !cover.hides($0) && match($0, $1) }
    }

    private func pressTarget(_ p: CGPoint, _ match: (Element) -> Bool) -> (element: Element, local: CGPoint)? {
        guard let found = uncoveredHit(p, { match($0) && ($0.kind != .codeField || Self.codeCell(of: $0, at: $1) != nil) }), !isBusy(found.element) else { return nil }
        return found
    }

    func barHits(at p: CGPoint) -> ScrollBar.Hits {
        var hits = ScrollBar.Hits()
        _ = hit(runtime.root, p) { hits.found($0, $1) }
        return hits
    }

    private func hitChildren(_ e: Element, _ p: CGPoint, _ match: (Element, CGPoint) -> Bool) -> (element: Element, local: CGPoint)? {
        if painter.showsPlainly(e) {
            for child in e.children.reversed() {
                let look = painter.look(child)
                if !look.skipped, let found = hit(child, look, p, match) { return found }
            }
            return nil
        }
        for pin in painter.pins(in: e).reversed() {
            let under = pin.content(p)
            for view in pin.views.reversed() {
                if let found = hit(view, under, match) { return found }
                if hit(view, under, { painter.paints($0, at: $1, in: view) }) != nil { return nil }
            }
        }
        for (child, look) in painter.shownChildren(e, backwards: true) {
            if let found = hit(child, look, p, match) { return found }
        }
        return nil
    }

    private func hit(_ e: Element, _ p: CGPoint, _ match: (Element, CGPoint) -> Bool) -> (element: Element, local: CGPoint)? {
        if !drawing { finishOpening() }
        let look = painter.look(e)
        return look.hidden ? nil : hit(e, look, p, match)
    }

    private func hit(_ e: Element, _ look: Look, _ p: CGPoint, _ match: (Element, CGPoint) -> Bool) -> (element: Element, local: CGPoint)? {
        let leaf = !e.hasChildren
        if look.holdsBody, painter.bodies?.hides(e) == true { return nil }
        if e.kind.isTransparent { return leaf || !painter.childrenReach(p, in: e, look) ? nil : hitChildren(e, p, match) }
        if look.oneSided, Turn(e).facesAway { return nil }
        let frame = e.frame, side = painter.cubes.rest(e), local: CGPoint
        if let side, !side.shows(side.pose(e.layerFrame)) { return nil }
        if side != nil || painter.swipes.swipe(e) != nil || painter.rowPins?.shift(of: e) != nil || look.moves(e) {
            guard let back = painter.inside(e, look, p) else { return nil }
            local = back
        } else {
            local = CGPoint(x: p.x.native - frame.origin.x.native, y: p.y.native - frame.origin.y.native)
        }
        let x = local.x.native, y = local.y.native
        let inside = x >= 0 && y >= 0 && x < frame.size.width.native && y < frame.size.height.native
        if !inside && (leaf || look.bounded) { return nil }
        if !leaf, e.kind != .scene3D {
            let content = e.kind.isScroll ? CGPoint(x: x + e.scrollOffset.x.native, y: y + e.scrollOffset.y.native) : local
            let within = painter.bodies?.camera(of: e)?.inverse?.apply(content) ?? content
            if painter.childrenReach(within, in: e, look), let found = hitChildren(e, within, match) { return found }
        }
        guard inside else { return nil }
        #if !LOOM_ANDROID_DEMO
        if !leaf, e.kind == .scene3D, let panels = scenes?.panels {
            for panel in panels.hits(in: e, at: local) {
                if let found = hit(panel, local, match) { return found }
                if hit(panel, local, { painter.paints($0, at: $1, in: panel) }) != nil { break }
            }
        }
        #endif
        guard hostInHitShape(e, local) else { return nil }
        return match(e, local) ? (e, local) : nil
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

    public static func draggable(_ e: Element) -> Bool { e.style.onDrag != nil && !e.style.disabled }

    private static func enabledText(_ e: Element) -> Bool { e.kind == .text && !e.style.disabled }

    #if LOOM_ANDROID_DEMO
    private static let textKeepsPress = false
    #else
    private static let textKeepsPress = true
    #endif

    private static func takesPressFirst(_ e: Element) -> Bool {
        [.colorPicker, .timePicker, .codeField, .keyEntry, .tokenField, .searchField].contains(e.kind)
    }

    private static func outranksText(_ e: Element) -> Bool { takesPressFirst(e) || e.kind == .textField && !e.style.disabled }

    private func takesText(_ e: Element) -> Bool {
        Self.enabledText(e) || !e.style.id.isEmpty && e.style.id == document.meta["textInteractionOccluder"]?.asString
    }

    private func link(_ e: Element, at local: CGPoint) -> String? {
        guard e.kind == .text else { return nil }
        return type.marks(e, at: local, slop: 1).lazy.filter { $0.shown > 0 }.compactMap(\.link).first
    }

    func link(at p: CGPoint) -> (Element, String)? {
        guard let (e, local) = hit(p, takesText), let target = link(e, at: local) else { return nil }
        return (e, target)
    }

    private func spoiler(at p: CGPoint) -> Element? {
        guard let (e, local) = hit(p, takesText), e.kind == .text,
              type.marks(e, at: local).contains(where: { $0.spoiler && $0.shown == 0 }) else { return nil }
        return e
    }

    private func uncover(_ e: Element) {
        type.spoilers.reveal(e)
        spoilersChanged?()
        if let hosted = type.hosted(e) { return hostedTexts = hostedTexts.mapValues { $0 === hosted ? hosted.uncovered(at: type.spoilers.time) : $0 } }
        var p: Element? = e
        while let x = p {
            if let action = x.style.onTextAction {
                return runtime.perform(action: action, on: x, arguments: [.string("reveal"), .string("spoiler"), .null, .double(0), .double(0),
                                                                          .double(Double(e.frame.width)), .double(Double(e.frame.height))])
            }
            p = x.parent
        }
    }

    private func open(_ e: Element, _ link: String) {
        if runtime.openLink(link, from: e, directInput: true) { return }
        if let opened { opened(link) } else { RenderWindows.current.open(link: link) }
    }

    private func cursor(at p: CGPoint) -> UInt32? {
        if painter.menu != nil { return 0 }
        if let heldCursor, painter.textDrag?.isActive != true { return heldCursor }
        if painter.bar.shown != nil { return 0 }
        if let drag = painter.textDrag, drag.isActive { return drag.cursor }
        var firstText: (Element, CGPoint)?
        var firstTextOrInteractive: (Element, CGPoint)?
        var shaped: (Element, CGPoint)?
        var name = ""
        let field = uncoveredHit(p) { e, local in
            if Field.takes(e), Field.opens(e), e.kind != .codeField { return true }
            if firstText == nil, takesText(e) { firstText = (e, local) }
            if firstTextOrInteractive == nil, takesText(e) || Self.interactive(e) { firstTextOrInteractive = (e, local) }
            if name.isEmpty, shaped == nil, LoomPointerShape.belongs(to: e, pointsAtButtons: LoomView.buttonPointer, isInteractive: Self.interactive) { shaped = (e, local) }
            if name.isEmpty, shaped == nil, e.kind == .chartPreview, !e.style.disabled {
                if isBusy(e) { shaped = (e, local) } else { name = ChartPreview.of(e).state.cursor(at: local, in: ChartPreview.area(e.frame.size)) ?? "" }
            }
            return false
        }
        if let (e, local) = field { return isBusy(e) || clears(e, at: local) || token(e, at: local) != nil ? 0 : 2 }
        let isConcealed = firstTextOrInteractive.map { e, local in
            !isBusy(e) && e.kind == .text && type.marks(e, at: local).contains { $0.spoiler && $0.shown == 0 }
        } == true
        if let pointerCursor, !isConcealed { return (LoomPointerShape.textAction(textActionHit(at: p)?.cursor) ?? pointerCursor(p)).map(CursorName.kind) }
        let text = firstText.flatMap { isBusy($0.0) ? nil : $0 }
        if let shape = LoomPointerShape.overText(isConcealed: isConcealed, action: textActionHit(at: p)?.cursor, isLink: text.map { link($0, at: $1) != nil } == true,
                                                 isSelectable: text.map { $0.style.selectable && type.selectable($0).covers($1) } == true) { return CursorName.kind(shape) }
        if let (e, local) = shaped, !isBusy(e) {
            name = LoomPointerShape.name(of: e, isOverStep: painter.track(e).stepRects.contains { $0.contains(local) }) ?? ""
        }
        return name.isEmpty ? nil : CursorName.kind(name)
    }

    private var pointerLook: PointerLook { PointerLook(painter, at: pointer, tooltip: tooltips.current(in: runtime.root)) }

    var pointerChangesPicture: Bool {
        guard pointerLook == drawnPointer, (clock.next ?? .infinity) >= (drawnDue ?? .infinity) else { return true }
        return pointer.map { shownCursor != .some(cursor(at: $0)) } == true
    }

    func hover(_ point: CGPoint?, leavingAt: CGPoint? = nil, cause: LoomHoverHandler.Cause? = .content, redraws: Bool = true, relights: Bool = true) {
        if point == nil { shownCursor = nil } else if !hearsPointer, painter.pressed == nil { return aimTooltip(at: point) }
        var acted = redraws
        pointer = point
        painter.tilts.pointer = point
        var barHits = ScrollBar.Hits()
        let seeksBar = painter.bar.canShow
        var tooltipHit: (element: Element, local: CGPoint)?
        var topHit: (element: Element, local: CGPoint)?
        var found = LoomHoverTargets(.init(in: runtime, color: relights && painter.hoverColors, content: relights && painter.stateContent, segments: painter.glass.enabled,
                                           chart: painter.hasCharts))
        let showsTooltip = self.showsTooltip
        if let point, !painter.bar.isPressed {
            _ = hit(runtime.root, point) { e, local in
                let hasBar = !seeksBar || barHits.found(e, local)
                if showsTooltip, tooltipHit == nil, !e.style.tooltip.isEmpty { tooltipHit = (e, local) }
                if topHit == nil, !e.kind.isTransparent { topHit = (e, local) }
                found.take(e, at: local, changesContent: painter.changesContent, hasGlass: { painter.glassControl($0) != nil })
                return hasBar && topHit != nil && (!showsTooltip || tooltipHit != nil) && found.isComplete
            }
        }
        let p = showBar(barHits) ? nil : point
        if p == nil { (tooltipHit, topHit, found) = (nil, nil, LoomHoverTargets()) }
        found.drop(where: isBusy)
        tooltips.aim(at: tooltipHit.flatMap { !isBusy($0.element) ? $0.element : nil } ?? (showsTooltip ? p.flatMap(hostTooltip) : nil), p)
        painter.hovered = topHit.flatMap { !isBusy($0.element) ? $0.element : nil }
        painter.hoveredChart = found.chart?.element
        if let chart = found.chart { painter.chartPointer = chart.local }
        if relights { (painter.hoverColored, painter.hoverContent) = (found.color?.element, found.content?.element) }
        if let cause {
            hoverTextAction(at: p)
            if hoverSegments(p, found.segments?.element) { acted = true }
            if hoverScrub(found.scrub, at: p) { acted = true }
            #if !LOOM_ANDROID_DEMO
            if scenes?.hover(p) == true { acted = true }
            #endif
            if hoverHandler.update(found.action, cause: cause, leavingAt: { old in
                guard let point = p ?? leavingAt, LoomLazyAnchor.isAttached(old, in: runtime) else { return nil }
                return inside(point, of: old)
            }, perform: { runtime.perform(action: $0, on: $1, arguments: $2) }, searchAgain: { if point != nil { hover(point) } }) { acted = true }
        }
        if !awaitsFrame { awaitsFrame = acted || pointerChangesPicture }
        if awaitsFrame { loom_host_redraw() }
    }

    public func child(_ p: CGPoint, stoppingAt blocks: (Element) -> Bool = { Screen.interactive($0) || Screen.draggable($0) }, under passed: [Screen] = []) -> Screen? {
        guard !nested.isEmpty, painter.bar.target(at: p, in: self) == nil else { return nil }
        return hit(p) { blocks($0) || self.screen(in: $0, takes: p, under: passed) }.flatMap { screen(of: $0.element) }
    }

    private func screen(of e: Element) -> Screen? { nested[Painter.source(e)] ?? raised[Painter.source(e)]?.screen ?? lifted[Painter.source(e)] }

    public func isBackground(at p: CGPoint) -> Bool {
        if let child = child(p) { return child.isBackground(at: child.local(p)) }
        return top.painter.menu == nil && painter.bar.target(at: p, in: self) == nil
            && hit(p) { Self.interactive($0) || Self.draggable($0) || $0.scrollsContent || Field.takes($0) } == nil
    }

    private func takesRaised(_ p: CGPoint, in plane: RaisedPlane) -> Bool {
        if case let .scroll(scroll) = plane { return hostTakesRaised(p, over: scroll) }
        return hit(p) { e in (Self.interactive(e) || Self.draggable(e)) && sequence(first: e, next: \.parent).contains { painter.plane(of: $0) == plane } } != nil
    }

    private func takesOverSunk(_ p: CGPoint) -> Bool {
        hit(p) { e in (Self.interactive(e) || Self.draggable(e)) && !sequence(first: e, next: \.parent).contains { $0.style.belowNatives } } != nil
    }

    private func screen(in e: Element, takes p: CGPoint, under passed: [Screen] = []) -> Bool {
        guard e.kind == .media else { return false }
        let source = Painter.source(e), layer = raised[source]
        guard let child = layer?.screen ?? lifted[source] ?? nested[source], !passed.contains(where: { $0 === child }) else { return false }
        if let presented = layer?.presented { return presented.isForeground && presented.takes(p) }
        let local = child.local(p), takes: Bool
        if let layer {
            takes = child.takesRaised(local, in: layer.plane)
        } else if lifted[source] != nil {
            takes = child.takesOverSunk(local)
        } else {
            takes = !child.ignoresPointer && (!child.passesThroughNonInteractive || child.hit(local, Self.interactive) != nil || child.child(local) != nil)
        }
        return takes && (child.isReached?(local) != false || passed.last.map(holders)?.contains { $0 === child } == true)
    }

    public func local(_ p: CGPoint) -> CGPoint {
        var point = p
        if let parent, let hostElement {
            let origin = parent.window(hostElement).apply(.zero)
            point.x += layoutOriginAtPaint.x - origin.x
            point.y += layoutOriginAtPaint.y - origin.y
        }
        return beforePress(placement.inverse?.apply(parent?.placement.apply(point) ?? point) ?? p)
    }

    private func preparePress(at p: CGPoint, button: UInt32) -> Bool {
        let target = child(p)
        if button == 0 { pressedChild = target } else { secondaryChild = target }
        if button == 0, painter.bar.target(at: p, in: self) != nil || hostKeepsFocus(at: p) { return true }
        let childKeepsFocus = target.map { child in
            child.preparePress(at: child.local(p), button: button)
        } ?? false
        if target == nil, !hostTakesFocus, (hit(p) { Field.takes($0) }?.element ?? inputNear(p)) == nil { return true }
        guard button == 0, runtime.declinesFocus, let (e, _) = hit(p, { e in
            e.style.declinesFocus || e.isPointerControl(isInteractive: Self.interactive)
                || self.screen(in: e, takes: p)
        }) else { return childKeepsFocus }
        return e.style.declinesFocus || (e.kind == .media && childKeepsFocus && nested[Painter.source(e)] === target)
    }

    private func blur(keepingFocus: Bool = false, keepingSelection: Bool = false) {
        if !keepingSelection { painter.selection = nil }
        openMenu = nil
        if !keepingFocus { focus(nil) }
        for child in nested.values { child.blur(keepingFocus: keepingFocus) }
    }

    func closeSwipes(except child: Screen? = nil) -> Bool {
        nested.values.filter { $0 !== child }.reduce(closeSwipe()) { $1.closeSwipes() || $0 }
    }

    @discardableResult
    func closeSwipe() -> Bool {
        let tracking = painter.swipes.tracks
        takeSwipedRow()
        let closed = painter.swipes.close()
        if tracking { dropRustSwipe() }
        return closed
    }

    func takeSwipedRow() { if holdsRustSwipe { wakeHostedPage() } }

    private func pressSwipe(_ p: CGPoint) -> Bool {
        guard let e = painter.swipes.open?.element, let local = swipePoint(e, p) else { return painter.swipes.press(p, inside: false) }
        let row = CGRect(origin: .zero, size: e.frame.size)
        return painter.swipes.press(local, inside: row.contains(local) || row.offsetBy(dx: painter.swipes.offset(e), dy: 0).contains(local))
    }

    public func strip(at p: CGPoint) -> Element? {
        hit(p) { $0.kind == .hscroll && !$0.isPager && $0.contentSize.width > $0.frame.width + 1 || painter.scrollsTitles($0) }?.element
    }

    private func swipePoint(_ e: Element, _ p: CGPoint) -> CGPoint? {
        inside(p, of: e)?.applying(.init(translationX: painter.swipes.offset(e), y: 0))
    }

    public static var reportsLift = true

    private func swipe(_ p: CGPoint, dx: Double, dy: Double, precise: Bool) -> Bool {
        let swipes = painter.swipes, now = clock.now
        if precise, swipes.tracks || scrollRouter.isClaimed(at: now) {
            scrollRouter.claim(at: now)
            swipes.move(by: CGFloat(dx))
            if swipes.tracksReveal { claimedWheel?(p, HostWheel(dx: dx, dy: dy, precise: precise)) }
            return true
        }
        if dy != 0, abs(dy) >= abs(dx) { swipes.close() }
        guard precise, Self.reportsLift, abs(dx) > abs(dy), painter.reorder?.drag.isActive != true, !scrollRouter.isLocked(at: now) else { return false }
        let held = swipes.open?.element.flatMap { e in swipePoint(e, p).map { CGRect(origin: .zero, size: e.frame.size).contains($0) && RowSwipes.claims(e, at: $0.x) } == true ? e : nil }
        let strip = strip(at: p)
        let row = !swipes.mayBeginRow(dx: dx, dy: dy) ? nil : held ?? hit(runtime.root, p) { e, local in
            RowSwipes.claims(e, at: local.x) && (strip == nil || e.swipeFields.map(LoomSwipeOptionLists.drags) == false)
        }?.element
        if let row, swipes.begin(row, by: CGFloat(dx)) {
            tooltips.dismiss()
        } else if let view = hit(p, LoomViewSwipe.takes)?.element {
            swipes.beginView(view, by: CGFloat(dx))
        } else {
            let edged = swipes.open?.element.flatMap { e in e.swipeFields?["edge"] == nil ? nil : e }
            guard strip == nil, let owner = row ?? edged, sequence(first: owner, next: \.parent).contains(where: \.isPager) else { return false }
        }
        cancelGlass()
        scrollRouter.claim(at: now)
        if swipes.tracksReveal { claimedWheel?(p, HostWheel(dx: dx, dy: dy, precise: precise)) }
        return true
    }

    @discardableResult
    func scrollAction(at p: CGPoint, dx: Double, dy: Double, precise: Bool) -> Element? {
        guard runtime.scrollHandlers else { return nil }
        return scrollView(scrollHandler(at: p), at: p, dx: dx, dy: dy, precise: precise)
    }

    public func lift(velocity: CGPoint = .zero) -> Bool {
        endScrollGesture(.ended)
        painter.swipes.endWheel()
        let edged = releaseEdge(velocity: velocity)
        guard painter.swipes.tracks else { return liftScroll() || edged }
        titleWheel = TitleWheel()
        takeSwipedRow()
        painter.swipes.lift()
        scrollRouter.reset()
        endRustWheel(8)
        return true
    }

    public func move(_ p: CGPoint, held: Bool, modifiers: UInt32 = 0) {
        if hostedMove(p, held: held, modifiers: modifiers) { return }
        wakeHostedPage()
        let rests = !held && restsUnderPointer
        #if !LOOM_ANDROID_DEMO
        scenes?.panels?.aim(at: p)
        #endif
        if gestures.scrollPoint != p {
            if wheelPath.taker != nil { wheelPath = WheelPath() }
            endWindowScroll(.ended)
            if gestures.scroll.isResolved { endScrollRoute(.ended) }
        }
        releaseEdge(movedTo: p)
        if !held {
            heldCursor = nil
            cancelReorder()
            cancelTextDrag()
            releaseBar()
        }
        painter.bar.isFrozen = held
        if painter.bar.isPressed {
            painter.bar.pointer = p
            _ = followBar()
            return
        }
        if let menu = painter.menu {
            pointer = p
            painter.menu?.selected = menu.command(at: p)
            return loom_host_redraw()
        }
        if let child = held ? pressedChild : child(p) {
            enterChild(child, at: p)
            child.move(child.local(p), held: held, modifiers: modifiers)
            return held ? () : hoverAround(p)
        }
        exitChildren(at: p)
        if held, swipePress {
            if let e = painter.swipes.open?.element, let local = swipePoint(e, p) { painter.swipes.aim(local) }
            return
        }
        #if !LOOM_ANDROID_DEMO
        if held { scenes?.drag(to: p) } else { scenes?.cancelPress() }
        #endif
        if held { gestures.pressedPoint = p }
        if held, let drag = painter.textDrag, drag.isActive || lift(drag, at: p) {
            aim(drag, at: p, modifiers: modifiers)
            hover(p, cause: .move, relights: false)
            return loom_host_redraw()
        }
        if held, painter.tabs?.drag(to: p, timestamp: tabEventTime) == true { return loom_host_redraw() }
        if dragBody(to: p, held: held) { return loom_host_redraw() }
        if held { legendPress?.move(to: p) }
        if !held { cancelGlass() }
        if held, dragGlass(p) { return loom_host_redraw() }
        if held, pointerPress?.isHeld != true, let e = painter.pressed, e.kind == .segments, let local = local(p, in: e) { painter.dragTitles(e, to: local) }
        if held, let e = drag {
            if e.kind == .chartPreview { slideChart(e, p) } else if e.kind == .slider, e.style.vertical { dragKnob(e, to: p) } else { slide(e, p) }
        }
        #if os(Linux) || os(Windows)
        if held { dragRustEntry(p, modifiers: modifiers) }
        #endif
        if held, selecting, let field = painter.field, let e = field.element {
            if KeyEntry.holds(e) {
                if let local = inside(p, of: e) { point("drag", e, at: local, modifiers: modifiers, wasFocused: true) }
            } else {
                select(in: field, e, to: p)
            }
        }
        if held, selectingText, var selection = painter.selection, let e = selection.element, let local = inside(p, of: e),
           selection.hasDragged || hypot(p.x - pressStart.x, p.y - pressStart.y) > 2 {
            selection.extend(to: type.selectable(e).offset(local, under: selection.unit != .character))
            painter.selection = selection
            if !selection.range.isEmpty {
                painter.pressed = nil
                pressedLink = nil
                pressedTextAction = nil
            }
        }
        if held {
            pointerPress?.move(to: p, threshold: pressSlop)
            _ = gestureMouseDragged(p, time: clock.now, modifiers: Self.pointerModifiers(modifiers))
            dragRow(to: p)
        }
        if let e = painter.presses.target ?? painter.ripples.target {
            let inside = held && pressedHit(e, at: p) != nil
            if held { painter.presses.track(inside: inside, at: clock.now) } else { painter.presses.end(at: clock.now) }
            if !inside { painter.ripples.end(at: clock.now) }
        }
        if !held {
            painter.pressed = nil
            pointerPress = nil
        } else if let e = painter.pressed {
            dragPress(e, to: p)
        }
        hover(p, cause: .move, redraws: !rests, relights: !held || painter.pressed != nil && drag == nil)
    }

    private var restsUnderPointer: Bool {
        painter.pressed == nil && painter.presses.target == nil && painter.ripples.target == nil && painter.reorder == nil && !painter.bar.isPressed
            && windowScroll == nil && !gestures.scroll.isResolved
    }

    var highlighted: Element? { painter.hoverColored }

    var reorder: Reorder? { painter.reorder }

    private func pressRow(at p: CGPoint) {
        guard let (loop, row) = RowDrag.row(isInteractive: Self.interactive, hit: { hit(p, $0)?.element }) else { return }
        guard let reorder = Reorder(loop, row, session: session, bodies: painter.bodies, scrollPaths: painter.scrollPaths, at: p) else { return }
        painter.reorder = reorder
        guard reorder.drag.hold else { return }
        reorder.cancelHold = clock.schedule(LoomPointerPress.holdDelay) { [weak self, weak reorder] in
            guard let self, let reorder, self.painter.reorder === reorder, !reorder.drag.isActive else { return }
            if reorder.drag.finishHold() { self.liftRow(reorder) } else { self.painter.reorder = nil }
        }
    }

    @discardableResult
    func liftRow(_ reorder: Reorder) -> Bool {
        guard reorder.lift(at: reorder.slot.origin) else {
            painter.reorder = nil
            return false
        }
        cancelLongPress()
        cancelGlass()
        gestures.drag = nil
        painter.pressed = nil
        endPress()
        pressEnd(at: nil)
        loom_host_redraw()
        return true
    }

    private func dragRow(to p: CGPoint) {
        guard let reorder = painter.reorder, gestures.drag?.active != true else { return }
        if !reorder.drag.isActive { guard reorder.startsLift(at: p), liftRow(reorder) else { return } }
        guard reorder.drag.phase == .dragging else { return }
        guard reorder.reconcile(in: self) else {
            painter.reorder = nil
            loom_host_redraw()
            return
        }
        autoscroll(reorder, p)
        reorder.follow(p, at: clock.now)
        reorder.moveHole(under: p, in: self, at: clock.now)
    }

    private func autoscroll(_ reorder: Reorder, _ p: CGPoint) {
        guard let e = reorder.scroll else { return }
        let past = reorder.drag.autoscroll(at: p, in: window(e).bounds(CGRect(origin: .zero, size: e.frame.size)))
        let next = e.clampedScrollOffset(e.scrollPosition + past)
        if abs(next - e.scrollPosition) > 1e-6 { apply(ScrollStep(to: next, of: e), to: e) }
    }

    private func dropRow() -> Bool {
        guard let reorder = painter.reorder else { return false }
        guard reorder.drag.phase == .dragging else {
            cancelReorder()
            return false
        }
        let duration = reorder.drop(at: clock.now)
        guard duration > 0 else {
            landRow()
            return true
        }
        clock.schedule(duration) { [weak self, weak reorder] in
            if let self, let reorder, self.painter.reorder === reorder { self.landRow() }
        }
        return true
    }

    private func landRow() {
        guard let reorder = painter.reorder else { return }
        if reorder.drag.hasMoved { reorder.reconcile(in: self) }
        painter.reorder = nil
        reorder.finish(emit: true)
        loom_host_redraw()
    }

    @discardableResult
    func cancelTextDrag() -> Bool {
        var cancelled = false
        for child in nested.values where child.cancelTextDrag() { cancelled = true }
        guard let drag = painter.textDrag else { return cancelled }
        painter.textDrag = nil
        drag.end()
        guard drag.isActive else { return cancelled }
        loom_host_redraw()
        return true
    }

    private func lift(_ drag: TextDrag, at p: CGPoint) -> Bool {
        guard drag.lift(at: p) else { return false }
        cancelLongPress()
        endPress()
        (painter.pressed, painter.leftPress, pressedLink, pointerPress) = (nil, nil, nil, nil)
        pressEnd(at: p)
        return true
    }

    func aimFieldDrop(at p: CGPoint, keeping old: Field?, scrolls: Bool, rescan: @escaping () -> Void) -> (target: (field: Field, spot: FieldSpot), cancelScroll: () -> Void)? {
        guard let (e, local) = fieldDrop(at: p) else { return nil }
        let focused = painter.field.flatMap { $0.element === e ? $0 : nil }
        let kept = old.flatMap { $0.element === e && $0.edit.text == painter.texts.text(e) ? $0 : nil }
        let field = focused ?? kept ?? Field(e, texts: painter.texts, session: 0, since: clock.now)
        let shown = focused == nil && e.kind == .searchField ? nil : field
        let layout = FieldLayout(e, type, field: shown, texts: painter.texts)
        let cancel = scrolls && shown != nil && scroll(field, e, layout, by: TextDrag.pull(local, in: layout.area)) ? clock.schedule(0.05, rescan) : {}
        return ((field, FieldLayout(e, type, field: shown, texts: painter.texts).spot(local)), cancel)
    }

    func dropText(_ raw: String, into target: (field: Field, spot: FieldSpot), moving: Range<Int>? = nil) -> Bool {
        let (field, spot) = target
        guard let e = field.element else { return false }
        if field === painter.field { settle(field) }
        let text = e.kind == .searchField ? LoomSingleLine.flattened(raw) : raw
        var edit = field.edit
        guard !refuses(text, in: field), edit.drop(text, at: spot.offset, moving: moving) else { return false }
        painter.selection = nil
        focus(e, notify: false)
        guard let focused = painter.field, focused.element === e else { return false }
        if focused !== field { (focused.shift, focused.scroll) = (field.shift, field.scroll) }
        edited(focused) { $0.drop(text, at: spot.offset, moving: moving) }
        onFieldSync?(focused, true)
        return true
    }

    private func aim(_ drag: TextDrag, at p: CGPoint, modifiers: UInt32, scrolls: Bool = true) {
        let old = drag.target?.field
        drag.leave(at: p, modifiers: Self.flags(modifiers))
        guard let found = aimFieldDrop(at: p, keeping: old, scrolls: scrolls, rescan: { [weak self, weak drag] in
            guard let self, let drag, self.painter.textDrag === drag else { return }
            self.aim(drag, at: p, modifiers: modifiers)
            loom_host_redraw()
        }) else { return }
        drag.cancelScroll = found.cancelScroll
        drag.aim(at: found.target.spot, in: found.target.field)
    }

    private func drop(_ drag: TextDrag, at p: CGPoint, modifiers: UInt32) {
        aim(drag, at: p, modifiers: modifiers, scrolls: false)
        cancelTextDrag()
        guard let target = drag.target, drag.isCurrent(with: painter.field) else { return }
        _ = dropText(drag.text, into: target, moving: drag.moved(in: target.field))
    }

    private func click(_ drag: TextDrag) {
        cancelTextDrag()
        guard drag.isCurrent(with: painter.field) else { return }
        let field = drag.source
        field.place(drag.pressed)
        field.since = clock.now
        if field.element?.kind == .tokenField { reveal(field) }
        publish()
        onFieldSync?(field, true)
    }

    private func holdsSelection(_ field: Field, _ e: Element, at local: CGPoint) -> Bool {
        guard e.kind != .codeField, !Field.secret(e), !field.edit.selection.isEmpty else { return false }
        let layout = FieldLayout(e, type, field: field, texts: painter.texts)
        return layout.area.contains(local) && layout.rects(field.edit.selection).contains { $0.contains(local) }
    }

    func cancelTabSelection() -> Bool {
        guard painter.tabs?.cancelSelection() == true else { return false }
        hostedPointer([[.int(7)]], at: .zero, modifiers: 0)
        loom_host_redraw()
        return true
    }

    @discardableResult
    func cancelReorder() -> Bool {
        var cancelled = false
        for child in nested.values where child.cancelReorder() { cancelled = true }
        if cancelTabSelection() { cancelled = true }
        guard let reorder = painter.reorder, !reorder.drag.isLanding else { return cancelled }
        painter.reorder = nil
        reorder.cancelHold?()
        guard reorder.drag.isActive else { return cancelled }
        reorder.revert(in: self)
        loom_host_redraw()
        return true
    }

    private func finishReorder() {
        guard painter.reorder?.drag.isLanding == true else { return _ = cancelReorder() }
        landRow()
        layOut()
    }

    func layOut() { relayout() }

    private func checkReorder() {
        guard let reorder = painter.reorder else { return }
        switch reorder.fate(isBusy: isBusy(reorder.row)) {
        case .goesOn: break
        case .reverts: cancelReorder()
        case .ends: painter.reorder = nil
        }
    }

    var heldElement: Element? { gestures.drag?.element ?? (pointerPress?.isHeld == true ? nil : painter.pressed) }

    public func releaseCursor() { heldCursor = nil }

    public func settlePress(endsScrub: Bool = true) {
        hostedPointer([[.int(7)]], at: .zero, modifiers: 0)
        releaseCursor()
        #if !LOOM_ANDROID_DEMO
        scenes?.cancelPress()
        #endif
        cancelLongPress()
        cancelTextDrag()
        cancelToggle()
        cancelGlass()
        #if LOOM_PORTABLE
        cancelExternalGlassPresses()
        #endif
        cancelBody()
        painter.pressed = nil
        painter.swipes.open?.pressed = nil
        buttonPressCancelled = true
        endPress()
        endGlide()
        releaseBar()
        pressEnd(at: nil)
        if let held = gestures.drag?.last { _ = gestureMouseUp(held, time: clock.now, modifiers: []) }
        (drag, pressedSpoiler) = (nil, nil)
        (selecting, selectingText, selectionGrew, clearing) = (false, false, false, false)
        cancelReorder()
        let scrubbing = scrubState.cancel()
        (painter.scrub, painter.leftPress) = (nil, nil)
        if endsScrub, let scrubbing { runtime.perform(action: scrubbing.action, on: scrubbing.element, arguments: [.string("end"), .null]) }
        let child = pressedChild
        pressedChild = nil
        child?.settlePress(endsScrub: endsScrub)
    }

    func endPress() {
        painter.presses.end(at: clock.now)
        painter.ripples.end(at: clock.now)
    }

    func cancelLongPress() {
        longPress?()
        longPress = nil
    }

    public func down(_ p: CGPoint, button: UInt32, clicks: Int, modifiers: UInt32, keepingFocus: Bool? = nil) {
        if drawsRustPage { painter.scrollPaths?.follow(self) }
        let swiped = button == 0 && holdsRustSwipe
        func pressHostedPage() -> Bool { hostedPointer([[.int(0), .double(Double(p.x)), .double(Double(p.y)), .int(clicks)]], at: p, modifiers: modifiers) }
        #if os(Linux) || os(Windows)
        if button == 0, !swiped, pressHostedPage(), pressRustToken() { return }
        if runtime.hasGeometryBindings, rustWheelPoint != nil, glideOwner?.kind == .page, let list = hostedPage?.turnedList { glideOwner = GlideOwner(list.element, .scroll) }
        if button == 0, pressRustField(p, clicks: clicks, modifiers: modifiers) { return }
        #else
        if button == 0, !swiped { pressHostedPage() }
        #endif
        wakeHostedPage()
        cancelTextDrag()
        if button == 0 { pressedLink = nil }
        dismissTooltips()
        if let input = DocumentWindowInput(button: button, modifiers: modifiers) { announce(input, at: p) }
        if let menu = painter.menu {
            pressStart = p
            if menu.frame.contains(p) { painter.menu?.pressedInside = true }
            else {
                painter.menu = nil
                buttonPressCancelled = true
            }
            return loom_host_redraw()
        }
        guard parent != nil || CGRect(origin: .zero, size: size).contains(p) else { return }
        if button != 0, painter.reorder?.drag.phase == .dragging || painter.bar.isPressed || painter.tabs?.isHeld == true { return }
        finishReorder()
        cancelGlass()
        if button == 0 {
            heldCursor = nil
            heldCursor = cursor(at: p)
        }
        pressedAt = p
        menuPoint = p
        _ = hit(runtime.root, p) { e, _ in
            if e.kind == .scroll { scrollActions.catchKeyed(e) }
            return false
        }
        if button == 0, pressBar(at: p, jumps: modifiers & 4 != 0) { return swiped ? pressHostedPage() : () }
        swipePress = button == 0 && pressSwipe(p)
        if swiped { dropRustSwipe() }
        if swipePress { return }
        if swiped {
            pressHostedPage()
            wakeHostedPage()
        }
        let keep = keepingFocus ?? preparePress(at: p, button: button)
        func resign(toText: Bool = false) {
            guard !keep else { return }
            focus(nil)
            if !toText { textHost?.takePointerFocus() }
        }
        func startPress(onText: Bool = false) {
            resign(toText: onText)
            pressBegin(at: p, replacing: false)
        }
        if button == 0 { _ = closeSwipes(except: pressedChild) }
        let target = button == 0 ? pressedChild : secondaryChild
        let around = button == 1 ? target.map(holders) ?? [] : []
        for other in nested.values where other !== target { other.blur(keepingFocus: keep, keepingSelection: around.contains { $0 === other }) }
        if let target {
            resign()
            painter.selection = nil
            enterChild(target, at: p)
            hoverAround(p)
            return target.down(target.local(p), button: button, clicks: clicks, modifiers: modifiers, keepingFocus: keep)
        }
        exitChildren(at: p)
        hover(p)
        if button == 1 { return pressSecondary(at: p) }
        if button == 2 { return pasteSelection(at: p) }
        guard button == 0 else { return }
        #if os(macOS)
        if modifiers & 2 != 0 { return pressSecondary(at: p) }
        #endif
        if startsLook(at: p, modifiers: modifiers) { return resign() }
        #if !LOOM_ANDROID_DEMO
        let takenByScene = modifiers & 2 == 0 && scenes?.press(at: p) == true
        #endif
        cancelLongPress()
        pointerPress = nil
        buttonPressCancelled = false
        clearing = false
        (selectingText, selectionGrew) = (false, false)
        (painter.pressed, painter.leftPress) = (nil, nil)
        legendPress = nil
        endPress()
        pressEnd(at: nil)
        gestures.pressedPoint = p
        pressStart = p
        if let held = gestures.drag?.last { _ = gestureMouseUp(held, time: clock.now, modifiers: Self.pointerModifiers(modifiers)) }
        #if !LOOM_ANDROID_DEMO
        if takenByScene {
            buttonPressCancelled = true
            pressedSpoiler = nil
            resign()
            return gestureMouseDown(p, time: clock.now)
        }
        #endif
        if reachesBody(at: p) {
            pressBegin(at: p)
            if pressBody(at: p) { return loom_host_redraw() }
        }
        let control = pressTarget(p, Self.takesPressFirst)
        if control == nil, painter.tabs?.press(at: p, timestamp: tabEventTime) == true {
            pressBegin(at: p, replacing: false)
            return loom_host_redraw()
        }
        if clicks > 1, document.meta["tableRowPointerActivation"]?.isTruthy == true, pressTarget(p, Self.outranksText) == nil { return pressBegin(at: p, replacing: false) }
        pressedSpoiler = control == nil ? spoiler(at: p) : nil
        if pressedSpoiler != nil {
            painter.selection = nil
            return startPress()
        }
        pressedLink = control == nil ? link(at: p) : nil
        pressedTextAction = control == nil ? textActionHit(at: p) : nil
        let selects = select(p, clicks: clicks, extending: modifiers & 1 != 0)
        if !keep { textHost?.pressed(onText: selectingText || selectionGrew, extending: modifiers & 1 != 0) }
        if selects { return startPress(onText: true) }
        if control == nil, !selectingText, link(at: p) == nil {
            gestureMouseDown(p, time: clock.now)
            pressRow(at: p)
        }
        guard let (e, local) = control ?? pressTarget(p, Self.interactive) else {
            if !keep, !selectingText, pressedLink == nil, let field = inputNear(p) {
                if painter.field?.element !== field, !isRustTyping { focus(field) }
                return pressBegin(at: p, replacing: false)
            }
            startPress(onText: selectingText)
            return
        }
        if Field.takes(e), !Field.opens(e) { return }
        if Self.textKeepsPress, selectingText, painter.selection?.element !== e { return startPress(onText: true) }
        if e.kind == .colorPicker {
            gestures.drag = nil
            guard !e.style.disabled, let at = self.local(p, in: e) else { return }
            drag = e
            return change(e, .string(ColorPicker.of(e).press(at, in: e.layerFrame.size)))
        }
        if e.kind == .segments, !e.style.disabled, let control = painter.glassControl(e), let at = self.local(p, in: e) {
            focus(nil)
            gestures.drag = nil
            painter.reorder?.cancelHold?()
            painter.reorder = nil
            segmenting = e
            control.press(at: at)
            return loom_host_redraw()
        }
        if e.kind == .timePicker {
            gestures.drag = nil
            guard !keep || painter.timeEntry?.element === e else { return }
            return pick(e, local)
        }
        painter.pressed = e
        let lifted = liftToggle(e, p)
        if lifted, e.kind != .toggle {
            painter.reorder?.cancelHold?()
            painter.reorder = nil
        }
        if lifted || Field.takes(e) || [.slider, .stepSlider, .segments, .toggle, .chartPreview].contains(e.kind) { gestures.drag = nil }
        clearing = clears(e, at: local)
        if clearing { return }
        if KeyEntry.holds(e) {
            let wasFocused = painter.field?.element === e
            guard !keep || wasFocused else { return }
            focus(e)
            selecting = true
            pressClicks = clicks
            return point("click", e, at: local, modifiers: modifiers, wasFocused: wasFocused)
        }
        if Field.takes(e) {
            pressedToken = token(e, at: local).map { ($0, keep && painter.field?.element !== e) }
            if pressedToken != nil { return }
            guard !keep || painter.field?.element === e else { return }
            focus(e, notify: false)
            if let field = painter.field, field.element === e {
                settle(field)
                if Self.textKeepsPress, clicks < 2, modifiers & 1 == 0, holdsSelection(field, e, at: local) {
                    painter.textDrag = TextDrag(field, spot(e, field, p), from: p)
                    return
                }
                pressClicks = clicks
                pressedWord = clicks > 1 ? field.unit(clicks, at: character(e, field, under: p)) : nil
                selecting = e.kind != .codeField
                if e.kind == .codeField {
                    pickCell(e, field, at: p)
                } else if let pressedWord {
                    field.edit.select(pressedWord)
                } else {
                    field.place(spot(e, field, p), extending: modifiers & 1 != 0)
                    field.since = clock.now
                }
                if e.kind == .tokenField { reveal(field) }
                publish()
                onFieldSync?(field, true)
            }
            return
        }
        startPress(onText: selectingText)
        if e.kind == .slider || e.kind == .stepSlider {
            if e.kind == .stepSlider, !painter.track(e).pressArea.contains(local) { return }
            if LoomSliderStep.isResetClick(clicks: clicks, style: e.style) {
                change(e, .double(LoomSliderStep.resetValue(for: e.style)))
                return
            }
            drag = e
            scrubState.clearActive()
            if let slider = VerticalSlider(e) {
                knobGrab = nil
                #if !LOOM_ANDROID_DEMO
                if slider.length > 0, slider.knob(at: LoomSliderLayout.fraction(of: e.style), scale: painter.scale).contains(local) { knobGrab = p }
                #endif
                return
            }
            if LoomSeekBar.takes(e) {
                startScrub(e)
                if !LoomSeekBar.isLive(e), let at = self.local(p, in: e) {
                    painter.scrub = (e, fraction(e, at: at))
                    runtime.reportScrub(.move, of: e)
                }
                return
            }
            if LoomSeekBar.hasKnob(e) { startScrub(e) }
            slide(e, p)
            return
        }
        if e.kind == .chartPreview {
            drag = e
            if let range = ChartPreview.of(e).state.beginDrag(at: local.x, in: ChartPreview.area(e.frame.size), clicks: clicks) { choose(range, in: e) }
            return
        }
        pointerPress = LoomPointerPress(on: e, from: p, checksWindowHit: checksWindowPointer(e))
        if e.kind == .chartLegend {
            if let press = pressLegend(e, local, at: p) {
                legendPress = press
                press.waitForSolo { clock.schedule($0, $1) }
            }
            return
        }
        if e.kind == .segments, !e.style.disabled, let at = self.local(p, in: e) { painter.holdTitles(e, at: at) }
        if LoomPointerPress.takesHold(e) {
            if !selectingText, pressedLink == nil {
                painter.presses.begin(e, at: clock.now, reducesMotion: reducesMotion, allowed: allowsPressScaling, on: pressedHost)
                painter.ripples.begin(e, at: self.local(p, in: e) ?? local, time: clock.now)
                if painter.pressed === e { pressGlass(e, p) }
            }
            if pressedLink == nil, let delay = LoomPointerPress.holdDelay(of: e) {
                longPress = clock.schedule(delay) { [weak self, weak e] in
                    guard let self, let e, self.painter.pressed === e, let press = self.pointerPress, press.allowsHold(at: self.gestures.pressedPoint),
                          !press.checksWindowHit || self.windowPointerHit(e, at: self.gestures.pressedPoint) != nil,
                          let action = self.pointerPress?.hold(e, isBusy: self.isBusy(e), isShown: self.fieldIsVisible(e)) else { return }
                    self.armDragAfterLongPress(e)
                    self.runtime.perform(action: action, on: e, directInput: true)
                }
            }
        }
        if e.style.tapOnPress, painter.pressed === e { tapOnPress { activate(e, local, p, modifiers) } }
    }

    public var reducesMotion: Bool { probe.map { !$0.moves } ?? (runtime.value(of: "env.reduceMotion")?.isTruthy == true || LoomStandardLibrary.reduceMotion) }

    public func up(_ p: CGPoint, button: UInt32, clicks: Int, modifiers: UInt32) {
        if drawsRustPage { painter.scrollPaths?.follow(self) }
        #if os(Linux) || os(Windows)
        if button == 0, releaseRustToken(p, modifiers: modifiers) { return }
        #endif
        if button == 0 {
            let picks = painter.tabs?.isHeld == true || drag?.kind == .stepSlider || painter.pressed?.kind == .segments
            hostedPointer(reorder?.drag.isActive == true ? [[.int(7)]] : [[.int(1), .double(Double(p.x)), .double(Double(p.y)), .null, .bool(!picks)]], at: p, modifiers: modifiers)
        }
        wakeHostedPage()
        #if os(Linux) || os(Windows)
        if button == 0, Self.pressesRustField { return }
        #endif
        let actionOnPress = pressedTextAction
        if button == 0 { (pressedTextAction, heldCursor) = (nil, nil) }
        let linkOnPress = pressedLink, ended = pointerPress, dragged = ended?.isDrag == true
        if button == 0, ended?.isHeld == true { painter.pressed = nil }
        if button == 0 { (pressedLink, pointerPress) = (nil, nil) }
        if painter.bar.isPressed {
            guard button == 0 else { return }
            releaseBar()
            return hover(p)
        }
        painter.bar.isFrozen = false
        let releasesAfterActivation = button == 0 && painter.presses.target.map { LoomPressFeedback.releasesAfterActivation($0, allowed: allowsPressScaling, scalesHost: pressedHost != nil) } == true
        defer { if releasesAfterActivation { endPress() } }
        if button == 0, painter.presses.target != nil || painter.ripples.target != nil {
            if !releasesAfterActivation { endPress() }
            loom_host_redraw()
        }
        if let menu = painter.menu {
            if menu.pressedInside || hypot(p.x - pressStart.x, p.y - pressStart.y) > 4, let command = menu.command(at: p) { choose(command) }
            return
        }
        if swipePress {
            swipePress = false
            if let e = painter.swipes.open?.element, let local = swipePoint(e, p) { painter.swipes.release(local) }
            return
        }
        if let child = button == 0 ? pressedChild : secondaryChild {
            if button == 0 { pressedChild = nil } else { secondaryChild = nil }
            child.up(child.local(p), button: button, clicks: clicks, modifiers: modifiers)
            if self.child(p) !== child { hoverAfterScroll(p) } else { hoverAround(p) }
            return
        }
        cancelLongPress()
        if button == 0 { pressEnd(at: p) }
        if button == 0, let drag = painter.textDrag {
            guard !drag.isActive else {
                drop(drag, at: p, modifiers: modifiers)
                (selecting, selectingText) = (false, false)
                return hover(p)
            }
            click(drag)
        }
        if button == 0, painter.tabs?.release(at: p) == true { return loom_host_redraw() }
        if button == 0, releaseBody(at: p) {
            hover(p)
            return loom_host_redraw()
        }
        let toggle = painter.toggleDrag?.element
        if button == 0, releaseGlass(p, modifiers: modifiers) { return loom_host_redraw() }
        guard button == 0 else { return loom_host_redraw() }
        #if !LOOM_ANDROID_DEMO
        scenes?.release(at: p)
        #endif
        if let e = drag, e.kind == .colorPicker {
            drag = nil
            if let hex = ColorPicker.of(e).release() { change(e, .string(hex)) }
            return loom_host_redraw()
        }
        if let e = drag, e.kind == .stepSlider { releaseStep(e) }
        let selectsText = Self.textKeepsPress && (selectingText || selectionGrew)
        offerSelection()
        selecting = false
        selectingText = false
        finishScrub(at: p)
        drag = nil
        loom_host_redraw()
        if let e = pressedSpoiler {
            pressedSpoiler = nil
            if spoiler(at: p) === e { uncover(e) }
            return
        }
        if let press = legendPress {
            legendPress = nil
            if buttonPressCancelled { press.cancel() } else { press.release(at: p) }
            painter.pressed = nil
        }
        let pressed = painter.pressed
        painter.pressed = nil
        if dropRow() { return }
        if gestureMouseUp(p, time: clock.now, modifiers: Self.pointerModifiers(modifiers)) || buttonPressCancelled { return }
        if clearing {
            clearing = false
            if let (e, local) = hit(p, Self.interactive), e === pressed, clears(e, at: local) { cancelSearch(e) }
            return
        }
        let tapsText = clicks == 1 && painter.selection?.range.isEmpty != false
        if let actionOnPress {
            if tapsText, let now = textActionHit(at: p), now.isSame(as: actionOnPress) { now.perform("tap", in: runtime, directInput: true) }
            return
        }
        if let (e, target) = linkOnPress {
            if tapsText, hypot(p.x - pressStart.x, p.y - pressStart.y) < 4, spoiler(at: p) == nil,
               let (now, current) = link(at: p), now === e, target.utf8.elementsEqual(current.utf8) { open(e, target) }
            return
        }
        if !dragged, !selectsText, pressed.map(LoomPointerPress.keepsDoubleClick) != true { doubleTapMouseUp(p, clicks: clicks) }
        if let e = pressed, e.kind == .tokenField {
            guard let (hit, keepsFocus) = pressedToken, let (_, local) = self.hit(p, { $0 === e }), let over = token(e, at: local), over.token.part == hit.token.part else { return }
            if hit.onClear, over.onClear { return remove(hit.token, from: e) }
            return keepsFocus ? () : choose(hit.token.part, of: e)
        }
        guard let e = pressed, !Field.takes(e), e.kind != .slider, e.kind != .stepSlider, e.kind != .chartPreview else { return }
        if e.kind == .segments {
            guard let picked = painter.releaseTitles(e, at: releasePoint(p, on: e)), ended?.activatesOnPress != true else { return }
            return pick(e, picked)
        }
        if dragged, e.kind != .toggle || e.style.disabled, e.kind != .chartLegend { return }
        guard ended?.activatesOnPress != true, LoomPointerPress.canActivate(e, isBusy: isBusy(e)),
              let local = ended?.checksWindowHit == true ? windowPointerHit(e, at: p) : pressedHit(e, at: p) else { return }
        activate(e, local, p, modifiers, flipping: toggle.flatMap { painter.below(e, $0) ? $0 : nil })
    }

    private func offerKeySelection(unless before: String?) {
        guard let field = painter.field, let e = field.element, !Field.secret(e), !KeyEntry.holds(e), field.edit.selected != before, !field.edit.selection.isEmpty else { return }
        Self.offerSelection?(field.edit.selected)
    }

    private func offerSelection() {
        defer { selectionGrew = false }
        guard let offer = Self.offerSelection else { return }
        if selectingText || selectionGrew {
            if offersSelected, let selection = painter.selection, !selection.range.isEmpty { offer(selection.selected) }
        } else if !clearing, painter.field?.element === painter.pressed {
            offerKeySelection(unless: nil)
        }
    }

    private func pasteSelection(at p: CGPoint) {
        guard let paste = Self.pasteSelection, let (e, local) = hit(p, Self.interactive), Field.takes(e), !e.style.disabled, !clears(e, at: local),
              !e.style.declinesFocus || painter.field?.element === e else { return }
        painter.selection = nil
        let wasFocused = painter.field?.element === e
        focus(e, notify: false)
        guard let field = painter.field, field.element === e else { return }
        if KeyEntry.holds(e) {
            pressClicks = 1
            point("click", e, at: local, modifiers: 0, wasFocused: wasFocused)
        } else {
            settle(field)
            if e.kind == .codeField { pickCell(e, field, at: p) } else { field.place(spot(e, field, p)) }
            field.since = clock.now
        }
        publish()
        onFieldSync?(field, true)
        paste()
    }

    private func scroll(_ field: Field, _ e: Element, _ layout: FieldLayout, by distance: CGPoint) -> Bool {
        let (scroll, shift) = (field.scroll, field.shift)
        func moved(_ offset: Double, by distance: CGFloat, limit: Double) -> Double { max(0, min(limit, offset + Double(min(max(distance, -24), 24)))) }
        if Field.multiline(e) {
            field.scroll = moved(scroll, by: distance.y, limit: layout.overflow)
        } else {
            field.shift = moved(shift, by: distance.x, limit: max(0, layout.textWidth + 2 - Double(layout.area.width)))
        }
        return (field.scroll, field.shift) != (scroll, shift)
    }

    private func select(in field: Field, _ e: Element, to p: CGPoint) {
        cancelDragScroll()
        guard let local = inside(p, of: e) else { return }
        let layout = FieldLayout(e, type, field: field, texts: painter.texts), area = layout.area, shift = field.shift
        let shown = CGPoint(x: min(max(local.x, area.minX), area.maxX), y: min(max(local.y, area.minY), area.maxY))
        let scrolls = scroll(field, e, layout, by: CGPoint(x: local.x - shown.x, y: local.y - shown.y))
        let reached = window(e).apply(CGPoint(x: field.shift == shift ? local.x : shown.x, y: shown.y))
        if let word = pressedWord {
            let unit = field.unit(pressClicks, at: character(e, field, under: reached))
            field.edit.select(min(word.lowerBound, unit.lowerBound)..<max(word.upperBound, unit.upperBound), reversed: unit.lowerBound < word.lowerBound)
        } else {
            field.place(spot(e, field, reached), extending: true)
        }
        guard scrolls else {
            if area.contains(local) { reveal(field) }
            return
        }
        cancelDragScroll = clock.schedule(0.05) { [weak self, weak field] in
            guard let self, let field, self.painter.field === field, let e = field.element else { return }
            self.select(in: field, e, to: p)
        }
    }

    private func select(_ p: CGPoint, clicks: Int, extending: Bool) -> Bool {
        if let selected = painter.selection, !selected.range.isEmpty, let text = selected.element, let pressed = hit(p, Self.interactive)?.element,
           textHost?.keepsTextSelection(in: text, pressing: pressed) == true { return false }
        let found = hit(p) { takesText($0) || Self.interactive($0) }.flatMap { $0.element.style.selectable && Self.enabledText($0.element) ? $0 : nil }
        let pressed = pressTarget(p, Self.outranksText) == nil ? found : nil
        if extending, maySelect?() != false, let selection = painter.selection, let e = selection.element, let local = inside(p, of: e) {
            let isOnText = pressed?.element === e, placed = type.selectable(e)
            if isOnText || !selection.range.isEmpty {
                if placed.extends(to: local) { painter.selection?.grow(to: placed.offset(local, under: false)) }
                if isOnText { (pressedLink, selectionGrew) = (nil, true) }
                return isOnText
            }
        }
        painter.selection = nil
        guard maySelect?() != false, let (e, local) = pressed else { return false }
        let placed = type.selectable(e)
        guard placed.covers(local) else { return false }
        let unit = LoomTextPress.unit(clicks: clicks, selectsWhole: e.style.selectWhole)
        let link = unit == .word ? type.marks(e, at: local, slop: 1).first { $0.link != nil } : nil
        painter.selection = link.map { TextSelection(e, placed.text, placed.span(of: $0), by: .word) }
            ?? TextSelection(e, placed.text, at: placed.offset(local, under: clicks > 1), by: unit)
        selectingText = true
        if clicks > 1 { pressedLink = nil }
        return clicks > 1
    }

    public var selectedText: String? {
        if maySelect?() != false, let selection = painter.selection, !selection.range.isEmpty { return selection.selected }
        return nested.values.lazy.compactMap(\.selectedText).first
    }

    private var copyingScreen: Screen? {
        if textHost?.holdsHostedTextSelection == true || maySelect?() != false && painter.selection?.range.isEmpty == false { return self }
        return nested.values.lazy.compactMap(\.copyingScreen).first
    }

    private func copy(_ text: String, ofSelection: Bool) {
        if textHost?.takesCopy(text, ofSelection: ofSelection) != true, !text.isEmpty { _ = Self.copyVisible(text) }
    }

    private func inputNear(_ p: CGPoint) -> Element? {
        guard let e = hit(p, { _ in true })?.element, e !== runtime.root else { return nil }
        return LoomInputLookup.near(e) { Field.takes($0) && !$0.style.disabled && !isBusy($0) ? $0 : nil }
    }

    private func reachesBody(at p: CGPoint) -> Bool {
        guard painter.bodies != nil else { return false }
        let top = hit(runtime.root, p) { e, local in e.style.physics != .null || Self.interactive(e) || painter.paints(e, at: local, in: runtime.root) }
        guard let top else { return false }
        for e in Self.chain(top.element) {
            if Field.takes(e) || e.kind == .colorPicker || e.kind == .timePicker { return false }
            if e.style.physics != .null { return true }
        }
        return false
    }

    func currentValue(_ style: ElementStyle) -> Double {
        guard let slot = style.binding, runtime.slots.indices.contains(Int(slot)) else { return style.value }
        return runtime.slots[Int(slot)].asDouble ?? 0
    }

    public func pick(_ e: Element, _ index: Int) {
        hostActivation?(e)
        let shown = LoomSegmentSelection.index(of: currentValue(e.style), count: LoomSegmentOption.read(e.style.steps).count, overlapping: e.style.overlapping)
        if index != shown { change(e, .int(index)) }
        if let action = e.style.onTap { runtime.perform(action: action, on: e, arguments: [.int(index)], directInput: true) }
    }

    public func activate(_ e: Element, _ local: CGPoint, _ p: CGPoint, _ modifiers: UInt32, turning side: Bool? = nil) {
        guard LoomPointerPress.canActivate(e, isBusy: isBusy(e)) else { return }
        menuPoint = p
        let s = e.style
        if e.kind == .segments {
            if let at = self.local(p, in: e), let index = painter.segment(of: e, at: at) { pick(e, index) }
            return
        }
        if e.kind == .chartLegend, !s.disabled {
            if let ids = legendTarget(e).hitChip(at: local).flatMap(legendTarget(e).toggle) { showSeries(ids, in: e) }
            return
        }
        if e.kind == .chart, !s.disabled, zoomChart(e, local) { return }
        if e.kind == .pieChart, !s.disabled {
            if let id = PieChart.of(e).click(at: local), let action = s.onChange { runtime.perform(action: action, on: e, arguments: [.string(id)], directInput: true) }
            return loom_host_redraw()
        }
        hostActivation?(e)
        guard runtime.writeToggle(e, to: side ?? (currentValue(s) == 0), directInput: true) else { return }
        guard let action = s.onTap else { return }
        let arguments: [Value] = s.tapPoint ? [.double(Double(local.x)), .double(Double(local.y)), .double(Double(p.x)), .double(Double(p.y)), Self.modifiers(modifiers)] : []
        runtime.perform(action: action, on: e, arguments: arguments, directInput: true)
    }

    private func legendTarget(_ e: Element) -> ChartLegendTarget {
        let legend = ChartLegend.of(e)
        return ChartLegendTarget(legend: legend, frames: legend.frames(type, width: e.frame.width))
    }

    private func pressLegend(_ e: Element, _ local: CGPoint, at p: CGPoint) -> ChartLegendPress? {
        ChartLegendPress(on: legendTarget(e), at: local, windowPoint: p, find: { [weak self, weak e] p in
            guard let self, let e, painter.pressed === e, fieldIsVisible(e), !e.style.disabled, !isBusy(e), let local = inside(p, of: e) else { return nil }
            return (legendTarget(e), local)
        }, choose: { [weak self, weak e] ids in
            if let self, let e { showSeries(ids, in: e) }
        })
    }

    private func showSeries(_ ids: [String], in e: Element) {
        ChartCard(around: e).choose(ids, in: e, runtime: runtime)
    }

    private func slideChart(_ e: Element, _ p: CGPoint) {
        guard !e.style.disabled, !isBusy(e), let local = inside(p, of: e),
              let range = ChartPreview.of(e).state.continueDrag(to: local.x, in: ChartPreview.area(e.frame.size)) else { return }
        choose(range, in: e, dragging: true)
    }

    private func choose(_ range: ClosedRange<Double>, in e: Element, dragging: Bool = false) {
        ChartCard(around: e).choose(range, in: e, on: ChartPreview.of(e), dragging: dragging, runtime: runtime)
        loom_host_redraw()
    }

    public func change(_ e: Element, _ value: Value) {
        if let slot = e.style.binding { runtime.set(slot: Int(slot), value) }
        if let action = e.style.onChange { runtime.perform(action: action, on: e, arguments: [value], directInput: true) }
        loom_host_redraw()
    }

    private func slide(_ e: Element, _ p: CGPoint) {
        guard !e.style.disabled, !isBusy(e), let local = local(p, in: e) else { return }
        if e.kind == .colorPicker {
            if let color = ColorPicker.of(e).drag(to: local, in: e.layerFrame.size) { change(e, .string(color)) }
            return
        }
        if e.kind == .stepSlider {
            slideStep(e, to: local)
            return loom_host_redraw()
        }
        let result = scrubState.drag(e, atX: local.x, width: e.frame.width, fraction: fraction(e, at: local))
        if let event = result.hover { runtime.report(event) }
        switch result.step {
        case .none: break
        case let .seekPreview(fraction, value):
            painter.scrub = (e, fraction)
            runtime.reportScrub(.move, value, of: e)
            loom_host_redraw()
        case let .seekLive(value), let .knob(value), let .step(value):
            change(e, .double(value))
        }
    }

    func local(_ p: CGPoint, in e: Element) -> CGPoint? {
        guard painter.isTilted(e) else { return layer(e).inverse?.apply(p) }
        let shift = CGPoint(x: e.frame.minX - e.layerFrame.minX, y: e.frame.minY - e.layerFrame.minY)
        return painter.inside(p, of: e).map { CGPoint(x: $0.x + shift.x, y: $0.y + shift.y) }
    }

    func inside(_ p: CGPoint, of e: Element) -> CGPoint? {
        painter.isTilted(e) ? painter.inside(p, of: e) : window(e).inverse?.apply(p)
    }

    private func fraction(_ e: Element, at local: CGPoint) -> Double {
        LoomSeekBar.trackFraction(e, at: local, in: e.frame.size, trackWidth: e.layerFrame.width)
    }

    private func scrubValue(_ e: Element, at local: CGPoint, trackFraction: Double) -> Double { LoomSeekBar.scrubValue(e, atX: local.x, width: e.frame.width, trackFraction: trackFraction) }

    private func startScrub(_ e: Element) {
        if let action = scrubState.start(e, rowKey: LoomLazyAnchor.rowKey(above: e, in: runtime)) {
            runtime.reportScrub(.start, of: e, to: action)
        }
    }

    private func finishScrub(at p: CGPoint) {
        painter.scrub = nil
        switch scrubState.finish(element: drag, isBusy: isBusy, isAttached: { LoomLazyAnchor.isAttached($0, in: runtime) }, sameRow: { LoomLazyAnchor.rowKey(above: $0, in: runtime) == $1 }) {
        case .none: return
        case let .endOnly(e, action):
            guard fieldIsVisible(e) else { return }
            runtime.reportScrub(.end, of: e, to: action)
        case .finish:
            guard let e = drag, let local = local(p, in: e) else { return }
            switch LoomSeekBar.releaseStep(for: e) {
            case .knob:
                slide(e, p)
                runtime.reportScrub(.end, of: e)
            case let .track(emitsTrailingMove):
                runtime.reportScrub(.end, of: e)
                change(e, .double(LoomSeekBar.value(for: e.style, fraction: fraction(e, at: local))))
                if emitsTrailingMove { runtime.reportScrub(.move, of: e) }
            case .vertical:
                guard let slider = VerticalSlider(e), knobGrab == nil, CGRect(origin: .zero, size: e.frame.size).contains(local) else { return }
                guard let next = slider.clickedValue(at: local.y, style: e.style) else {
                    return step(e, to: LoomSeekBar.value(for: e.style, fraction: fraction(e, at: local)))
                }
                change(e, .double(next))
            case .none: break
            }
        }
    }

    private func dragKnob(_ e: Element, to p: CGPoint) {
        guard let last = knobGrab, let from = local(last, in: e), let to = local(p, in: e) else { return }
        knobGrab = p
        nudge(e, by: from.y - to.y)
    }

    private func nudge(_ e: Element, by points: CGFloat) {
        guard accepts(e), let slider = VerticalSlider(e),
              let next = slider.nudgedValue(from: currentValue(e.style), by: points, style: e.style) else { return }
        change(e, .double(next))
    }

    private var holdsSeekBar: Bool { drag.map { LoomSeekBar.takes($0) || LoomSeekBar.hasKnob($0) } == true }

    private func scrubValue(_ e: Element, under p: CGPoint) -> Double? {
        local(p, in: e).map { scrubValue(e, at: $0, trackFraction: fraction(e, at: $0)) }
    }

    private func hoverScrub(_ found: LoomHoverTargets.Target?, at p: CGPoint?) -> Bool {
        guard runtime.scrubHandlers || scrubState.hasHover, !holdsSeekBar else { return false }
        let events = scrubState.moveHover(to: found?.element, value: found.flatMap { e, _ in p.flatMap { scrubValue(e, under: $0) } })
        events.forEach(runtime.report)
        return !events.isEmpty
    }

    func holdDelay(_ p: CGPoint) -> Double? {
        if painter.menu != nil { return nil }
        if let child = child(p) { return child.holdDelay(child.local(p)) }
        if !onLink(p), let e = hit(p, Self.interactive)?.element, let delay = LoomPointerPress.holdDelay(of: e) { return delay }
        guard let e = hit(p, { $0.opensMenu || Field.takes($0) && !KeyEntry.holds($0) && !$0.style.disabled })?.element, e.opensMenu, !yields(e, at: p) else { return nil }
        return 0.5
    }

    func hold(_ p: CGPoint) {
        if let child = child(p) { return child.hold(child.local(p)) }
        menuPoint = p
        guard !onLink(p), let e = hit(p, Self.interactive)?.element, let action = LoomPointerPress.holdAction(of: e) else { return _ = menu(p) }
        runtime.perform(action: action, on: e, directInput: true)
        loom_host_redraw()
    }

    private func onLink(_ p: CGPoint) -> Bool {
        guard let (e, local) = hit(p, Self.enabledText) else { return false }
        return type.marks(e, at: local, slop: 1).contains { $0.link != nil }
    }

    func menu(_ p: CGPoint) -> Bool {
        if let hit = textActionHit(at: p) {
            if let e = hit.element, let selection = painter.selection, selection.element === e, let local = inside(p, of: e),
               type.selectable(e).selectionRects(selection.range).contains(where: { $0.contains(local) }), textHost?.opensTextMenu(e, at: local, anywhere: textMenuKind(e) == .anywhere) == true {
                hideTooltips()
                return true
            }
            hit.perform("menu", in: runtime)
            return true
        }
        let occluder = document.meta["textInteractionOccluder"]?.asString ?? ""
        var covered = false
        let found = hit(p) { e in
            covered = covered || !e.style.id.isEmpty && e.style.id == occluder
            return e.opensMenu || Field.takes(e) && !KeyEntry.holds(e) && !e.style.disabled || !covered && offersCopy(e)
        }
        guard var (e, local) = found else { return false }
        if e.kind == .text, !e.opensMenu {
            if openCopyMenu(e, local, p) { return true }
            guard let owner = e.menuOwner else { return false }
            (e, local) = (owner, inside(p, of: owner) ?? .zero)
        }
        guard let action = e.style.onMenu else { editMenu(e, p); return true }
        guard !yields(e, at: p) else { return false }
        showMenu(e, action, local, p)
        return true
    }

    public func openFocusedMenu() {
        hideTooltips()
        guard painter.menu == nil, !isUnderMenu else { return }
        if let child = keyboardChild { return child.openFocusedMenu() }
        guard let e = painter.field?.element ?? painter.timeEntry?.element ?? focused, !isBusy(e) else { return }
        if let field = painter.field, !KeyEntry.holds(e), !e.style.disabled, !e.opensMenu {
            guard let caret = caret(field.session, field.edit.caret..<field.edit.caret), let p = placement.inverse?.apply(CGPoint(x: caret.minX, y: caret.maxY)) else { return }
            return editMenu(e, p, placing: false)
        }
        let p = layer(e).apply(CGPoint(x: e.layerFrame.width / 2, y: e.layerFrame.height / 2))
        guard let owner = e.menuOwner, let action = owner.style.onMenu, !isBusy(owner), !yields(owner, at: p),
              let local = inside(p, of: owner) else { return }
        #if LOOM_PORTABLE
        if let stage = RenderWindows.holding(top).stage {
            return stage.handling(1, placement.apply(p), button: 1, clicks: 1, modifiers: 0) { showMenu(owner, action, local, p) }
        }
        #endif
        showMenu(owner, action, local, p)
    }

    public func showMenu(_ e: Element, _ action: Int32, _ local: CGPoint, _ p: CGPoint) {
        menuPoint = p
        var arguments: [Value] = []
        if e.style.menuPoint {
            let at = e.kind == .segments ? self.local(p, in: e) : nil
            let segment = at.flatMap { LoomSegmentsGeometry.slot(at: $0.x, frames: painter.segmentFrames(of: e)) }
            arguments = [.double(Double(local.x)), .double(Double(local.y)), .double(Double(p.x)), .double(Double(p.y)), .int(segment ?? -1)]
        }
        runtime.perform(action: action, on: e, arguments: arguments, directInput: true)
        loom_host_redraw()
    }

    private func textMenuKind(_ e: Element) -> LoomTextMenuKind? { LoomTextMenuKind.of(e) { type.content(e).hasLinks } }

    private func offersCopy(_ e: Element) -> Bool { maySelect?() != false && e.style.secretText.isEmpty && textMenuKind(e) != nil }

    private func openCopyMenu(_ e: Element, _ local: CGPoint, _ p: CGPoint) -> Bool {
        let placed = type.selectable(e), marks = type.marks(e, at: local, slop: 1), area = placed.area
        guard local.x >= area.minX, local.x <= area.maxX, local.y >= area.minY, local.y <= area.maxY,
              !marks.contains(where: { $0.spoiler && $0.shown == 0 }) else { return false }
        let anywhere = textMenuKind(e) == .anywhere
        if let opened = textHost?.opensTextMenu(e, at: local, anywhere: anywhere) {
            if opened { hideTooltips() }
            return opened
        }
        let link = marks.first { $0.link != nil }
        var range: Range<Int>?
        if let selection = painter.selection, selection.element === e, !selection.range.isEmpty, selection.text == placed.text {
            range = selection.range
        } else if let link {
            range = placed.span(of: link)
        } else if anywhere {
            let word = TextSelection.span(placed.text, placed.offset(local, under: true), .word)
            range = placed.covers(local) && !TextSelection.part(placed.text, word).allSatisfy(\.isWhitespace) ? word : nil
        } else {
            return false
        }
        hideTooltips()
        if e.style.selectable, let range, !range.isEmpty { painter.selection = TextSelection(e, placed.text, range) }
        let p = placement.apply(p)
        top.pressStart = p
        openMenu = EditMenu(at: p, copying: link?.link ?? range.map { TextSelection.part(placed.text, $0) } ?? placed.text, link: link != nil, on: self)
        loom_host_redraw()
        return true
    }

    private func editMenu(_ e: Element, _ p: CGPoint, placing: Bool = true) {
        hideTooltips()
        painter.selection = nil
        focus(e, notify: false)
        guard let field = painter.field, field.element === e else { return }
        settle(field)
        if e.kind == .codeField {
            if placing { pickCell(e, field, at: p) }
        } else if placing, !field.edit.selection.contains(character(e, field, under: p)) {
            field.place(spot(e, field, p))
        }
        onFieldSync?(field, true)
        let edit = field.edit
        var enabled: Set<EditMenu.Command> = [.paste]
        if edit.revertible { enabled.insert(.undo) }
        if edit.canRedo { enabled.insert(.redo) }
        if !edit.selection.isEmpty { enabled.formUnion(Field.secret(e) ? [.delete] : [.cut, .copy, .delete]) }
        if edit.selection.count < edit.length { enabled.insert(.selectAll) }
        if e.kind == .codeField { enabled = [.paste] }
        let at = placement.apply(p)
        top.pressStart = at
        #if LOOM_PORTABLE
        let over = placing && e.kind != .codeField ? character(e, field, under: p) : edit.caret
        openMenu = spellingMenu(field, over: over, at: at, enabled: enabled) ?? EditMenu(at: at, enabled: enabled, on: self)
        #else
        openMenu = EditMenu(at: at, enabled: enabled, on: self)
        #endif
        publish()
        loom_host_redraw()
    }

    func choose(_ command: EditMenu.Command) {
        guard let menu = top.painter.menu, let owner = menu.owner else { return }
        guard owner === self else { return owner.choose(command) }
        openMenu = nil
        loom_host_redraw()
        if let copied = menu.copied { return copy(copied, ofSelection: painter.selection?.selected == copied) }
        #if LOOM_PORTABLE
        if let misspelling = menu.misspelling, choose(command, for: misspelling) { return }
        #endif
        switch command {
        case .undo: key("z", modifiers: 0)
        case .redo: key("z", modifiers: 1)
        case .cut: key("x", modifiers: 0)
        case .copy, .copyLink: key("c", modifiers: 0)
        case .paste: RenderWindows.current.paste()
        case .delete: key("delete", modifiers: 0)
        case .selectAll: key("a", modifiers: 0)
        case .guess, .noGuesses, .ignoreSpelling, .learnSpelling: break
        }
    }

    @discardableResult
    public func scroll(_ p: CGPoint, dx: Double, dy: Double, precise: Bool, isHeldBack: Bool = false, modifiers: UInt32 = 0) -> Bool {
        wakeHostedPage(byWheel: true)
        if !isHeldBack { announce(.wheel(dx: dx, dy: dy, precise: precise, momentum: false), at: p) }
        dismissTooltips()
        endGlide()
        if !precise { Self.touchedScroll = nil }
        scrollModifiers = modifiers
        if precise {
            painter.swipes.noteWheel(within: scrollRouter.gestureTimeout)
            wheelPath.follow(p, clock.now, within: scrollRouter.gestureTimeout)
            if let owner = wheelPath.owner, !owner.isScrollArea || !fieldIsVisible(owner) || isBusy(owner) {
                wheelPath.owner = nil
                scrollRouter.reset()
            }
        } else {
            wheelPath = WheelPath()
        }
        if top.painter.menu != nil { return true }
        #if os(Linux) || os(Windows)
        if !runtime.scrollHandlers, let moved = turnRustPage(p, dx: dx, dy: dy, precise: precise) { return moved }
        #endif
        if precise, pullEdge(p, dx: dx, dy: dy) { return false }
        if painter.swipes.tracks, swipe(p, dx: dx, dy: dy, precise: precise) { return true }
        var topHit: (element: Element, local: CGPoint)?
        var actionHit: (element: Element, local: CGPoint)?
        var container: Element?
        var input: Element?
        var inputIsCovered = false
        func collectTargets(_ e: Element, _: CGPoint) -> Bool {
            if container == nil, e.kind == .scroll || e.kind == .hscroll { container = e }
            if input == nil, Field.takes(e) { input = e }
            return container != nil && input != nil
        }
        let needsTop = runtime.hasSwallowsScroll || runtime.hasBlocksPaging
        _ = hit(runtime.root, p) { e, local in
            if needsTop, topHit == nil { topHit = (e, local) }
            if input == nil, Field.takes(e) { inputIsCovered = container != nil || actionHit.map { !isBusy($0.element) } == true }
            if actionHit == nil, e.style.onScroll != nil && !e.style.disabled { actionHit = (e, local) }
            let found = collectTargets(e, local)
            return (!needsTop || topHit != nil) && actionHit != nil && found
        }
        if let e = container, isBusy(e) { container = nil }
        let handler = actionHit.flatMap { isBusy($0.element) ? nil : $0 }
        let top = topHit.flatMap { isBusy($0.element) ? nil : $0.element }
        let swallower = top.flatMap { Self.chain($0).first { $0.style.swallowsScroll } }
        let tokens = input.flatMap { e -> Element? in
            guard e.kind == .tokenField, !inputIsCovered, !e.style.disabled, !isBusy(e), e.maxScrollOffset > 0, dy != 0, abs(dy) >= abs(dx) else { return nil }
            return swallower == nil || Self.chain(e).contains { $0 === swallower } ? e : nil
        }
        var above: Element?
        let under = child(p) { e in
            if above == nil, e.scrollsContent || e === handler?.element { above = e }
            return Self.interactive(e) || Self.draggable(e)
        }
        let taker = above.map { screen(of: $0) } ?? under, changes = [runtime.changeCount, under?.runtime.changeCount]
        let pointerChanged = hoveredChild !== under || (under == nil ? pointer != p : childPointer != p)
        latchWheel(over: under, at: p)
        if let child = under {
            enterChild(child, at: p)
            if pressedChild == nil { hoverAround(p) }
        }
        let isSettled = !pointerChanged && changes == [runtime.changeCount, under?.runtime.changeCount]
        let isPassed = wheelPath.owner == nil && passWheel(HostWheel(dx: dx, dy: dy, precise: precise), at: p) { passed in
            (passed.isEmpty && isSettled ? taker : child(p, stoppingAt: { Self.interactive($0) || Self.draggable($0) || $0.scrollsContent || $0 === handler?.element }, under: passed))
                .flatMap { child in swallower == nil || child.hostElement.map { painter.below(swallower, $0) } == true ? child : nil }
        }
        if isPassed { return true }
        if tokens == nil, swallower != nil {
            if pointerChanged { hoverAfterScroll(p) }
            return true
        }
        let receiver = tokens == nil ? handler.flatMap { yields($0.element, at: p, scrollOnly: true) ? nil : $0.element } : nil
        if let e = scrollView(receiver, at: p, dx: dx, dy: dy, precise: precise) {
            glideOwner = GlideOwner(e, .action)
            hoverAfterScroll(p)
            return true
        }
        if receiver != nil, container == nil, wheelPath.owner != nil { return false }
        #if os(Linux) || os(Windows)
        if runtime.scrollHandlers, let moved = turnRustPage(p, dx: dx, dy: dy, precise: precise) { return moved }
        #endif
        if let e = tokens {
            apply(ScrollStep(to: e.clampedScrollOffset(e.scrollOffset.y - CGFloat(dy)), of: e), to: e)
            glideOwner = GlideOwner(e, .scroll)
            hoverAfterScroll(p)
            return true
        }
        let row = painter.swipes.open?.element
        let offset = row.map(painter.swipes.offset)
        if swipe(p, dx: dx, dy: dy, precise: precise) { return true }
        #if !LOOM_ANDROID_DEMO
        if let e = hit(p, { $0.kind == .slider && $0.style.vertical && Self.interactive($0) })?.element {
            nudge(e, by: CGFloat(precise ? dy : dy / Self.wheelLineHeight))
            if pointerChanged { hoverAfterScroll(p) }
            return true
        }
        #endif
        if refusesWheel?(p, HostWheel(dx: dx, dy: dy, precise: precise)) == true { return true }
        if let row, offset != painter.swipes.offset(row) {
            container = nil
            input = nil
            _ = hit(runtime.root, p, collectTargets)
            if let e = container, isBusy(e) { container = nil }
        }
        var blocksPaging = topHit.map { Self.chain($0.element).contains { $0.style.blocksPaging } } ?? false
        var targets: [ScrollTarget] = []
        var elements: [String: Element] = [:]
        let turnsPages = !LoomWheelGuard.holdsPages(under: top)
        var continues = wheelPath.owner != nil
        var node = wheelPath.owner ?? container
        while let e = node {
            node = e.parent
            guard e.kind.isScroll else { continue }
            let key = ObjectIdentifier(e), swiping = pageSwipes[key] != nil
            if e.isPager, e.style.disabled || !turnsPages && !swiping { continue }
            let id = String(describing: key), owned = scrollRouter.isOwned(by: id, at: clock.now)
            if e.isPager, blocksPaging, !owned { continue }
            var target = ScrollTarget(id: id, axis: ScrollAxis(e), offset: Double(e.scrollPosition), maxOffset: Double(e.furthestScrollOffset))
            if e.kind == .hscroll, !e.isPager {
                target.mapsVerticalWheel = e.mapsVerticalWheel(dy: CGFloat(dy), precise: precise)
                target.mirrorsVerticalWheel = !precise && e.mirrorsPlainWheel
                if target.maxOffset > 0 { blocksPaging = true }
            }
            if swiping || owned { continues = true }
            targets.append(target)
            elements[id] = e
        }
        let titles = !continues && (abs(dx) > abs(dy) || precise) ? hit(p, painter.scrollsTitles)?.element : nil
        var dx = dx, dy = dy, turnsTitles = false
        if precise, Self.reportsLift, !isHeldBack, let titles {
            guard let move = titleWheel.move(titles, dx: dx, dy: dy, at: p, time: clock.now, timeout: scrollRouter.gestureTimeout) else {
                if pointerChanged { hoverAfterScroll(p) }
                return true
            }
            turnsTitles = move.axis == .horizontal
            (dx, dy) = turnsTitles ? (Double(move.distance), 0) : (0, Double(move.distance))
        }
        if let titles {
            let id = String(describing: ObjectIdentifier(titles)), limit = Double(painter.segmentsLayout(titles).limit), offset = Double(painter.strip(titles).offset)
            targets.removeAll { $0.axis == .horizontal }
            targets.insert(ScrollTarget(id: id, axis: .horizontal, offset: titles.rightToLeft ? limit - offset : offset, maxOffset: limit), at: 0)
            elements[id] = titles
        }
        var editor: (field: Field, id: String)?
        if wheelPath.owner == nil, let e = input, let field = painter.field, field.element === e, Field.multiline(e), !isBusy(e) {
            let limit = FieldLayout(e, type, field: field, texts: painter.texts).overflow
            if limit > 0 {
                let id = String(describing: ObjectIdentifier(e))
                editor = (field, id)
                targets.insert(ScrollTarget(id: id, axis: .vertical, offset: min(field.scroll, limit), maxOffset: limit), at: 0)
            }
        }
        let result = scrollRouter.route(chain: targets, dx: dx, dy: dy, precise: precise, time: clock.now)
        for step in result.steps {
            if let editor, step.targetID == editor.id {
                editor.field.scroll = step.newOffset
                continue
            }
            guard let e = elements[step.targetID] else { continue }
            if e === titles {
                let offset = CGFloat(step.newOffset)
                painter.scrollTitles(e, to: e.rightToLeft ? painter.segmentsLayout(e).limit - offset : offset)
                continue
            }
            if precise, step.axis == .vertical, e.kind == .scroll { Self.touchedScroll = e }
            if precise { scrollLive(step, on: e, precise: true) } else { turn(step, on: e, at: p) }
        }
        if precise, let axis = scrollRouter.lockedAxis, wheelPath.owner == nil,
           let target = targets.first(where: { $0.axis == axis && $0.maxOffset > 0 }), let e = elements[target.id], e.isScrollArea {
            wheelPath.owner = e
        }
        let moved = result.steps.last?.targetID ?? scrollRouter.ownerID
        glideOwner = GlideOwner(of: moved, in: elements, field: editor?.id == moved ? editor?.field : nil)
        if precise, parent == nil, result.lockedAxis == .vertical || abs(dx) > abs(dy), abs(result.unconsumed) > ElasticEdge.smallestPull { stretchEdge(p, by: -result.unconsumed, along: result.lockedAxis) }
        if !result.steps.isEmpty || (parent == nil && pointerChanged) { hoverAfterScroll(p) }
        return turnsTitles || !result.steps.isEmpty || wheelPath.owner != nil && result.unconsumed == 0
    }

    public func apply(_ step: ScrollStep, to e: Element, fromAction: Bool = false) {
        if runtime.hasGeometryBindings { wakeForReading() }
        if !fromAction {
            scrollActions.cancel(e)
            #if LOOM_PORTABLE
            hostingView?.preservePendingScroll(e)
            #endif
        }
        slides[ObjectIdentifier(e)] = nil
        _ = e.takeRevealAnimation()
        if step.axis == .vertical {
            e.settleScroll(at: CGFloat(step.newOffset))
            if !fromAction { painter.scrolled = (e, clock.now) }
        } else if e.isPager {
            swipe(e, to: CGFloat(step.newOffset))
        } else {
            e.scrollOffset.x = CGFloat(step.newOffset)
        }
    }

    var bar: ScrollBar { painter.bar }

    func indicator(_ e: Element) -> Double { painter.indicator(e) }

    private func showBar(_ hits: ScrollBar.Hits) -> Bool {
        if painter.bar.isPressed { return true }
        let found = painter.bar.target(hits, in: self)?.element
        if let old = painter.bar.show(found) { painter.scrolled = (old, clock.now) }
        return found != nil
    }

    private func pressBar(at p: CGPoint, jumps: Bool) -> Bool {
        guard let (e, offset) = painter.bar.press(at: p, jumps: jumps, in: self) else { return false }
        scrollActions.cancel(e)
        _ = closeSwipes()
        cancelLongPress()
        (pressedChild, painter.pressed, drag, swipePress, selecting, selectingText) = (nil, nil, nil, false, false, false)
        exitChildren(at: p)
        _ = painter.bar.show(e)
        hover(p)
        if offset != e.scrollOffset.y { moveBar(e, to: offset) }
        return true
    }

    private func moveBar(_ e: Element, to offset: CGFloat) {
        apply(ScrollStep(to: offset, of: e), to: e)
        loom_host_redraw()
    }

    private func followBar() -> Bool {
        guard let e = painter.bar.held else { return false }
        guard fieldIsVisible(e), !isBusy(e), ScrollBar.Track(e) != nil, let at = inside(painter.bar.pointer, of: e) else {
            painter.bar.letGo()
            return false
        }
        guard let offset = painter.bar.offset(at: at.y) else { return false }
        moveBar(e, to: offset)
        return true
    }

    private func releaseBar() {
        for child in nested.values { child.releaseBar() }
        if painter.bar.isPressed { painter.bar.release() }
    }

    public enum Pinch: UInt32 {
        case began, changed, ended, cancelled
        var isLast: Bool { self == .ended || self == .cancelled }
        var phase: LoomEventPhase { ([.began, .changed, .ended, .cancelled] as [LoomEventPhase])[Int(rawValue)] }
    }

    private struct PinchRoute {
        var child: Screen?
        var reachesHost = false
        var point = CGPoint.zero
    }

    public func cancelPinch() {
        for kind in [LoomEventKind.magnify, .rotate] {
            guard let route = pinches[kind] else { continue }
            if let child = route.child {
                pinches[kind]?.child = nil
                child.cancelPinch()
            } else if gestures.pinchTarget(for: kind) != nil || route.reachesHost {
                self.route(kind, route.point, by: 0, .cancelled)
            }
        }
    }

    public func pinch(_ p: CGPoint, by magnification: Double, _ phase: Pinch) { route(.magnify, p, by: magnification, phase) }

    public func twist(_ p: CGPoint, by degrees: Double, _ phase: Pinch) { route(.rotate, p, by: degrees, phase) }

    private func route(_ kind: LoomEventKind, _ p: CGPoint, by amount: Double, _ phase: Pinch) {
        var route = pinches[kind] ?? PinchRoute()
        if phase == .began {
            route.child = pointerPinchTarget(kind) == nil ? child(p) : pressedChild
            route.reachesHost = route.child == nil && hostPinch != nil
        }
        let child = route.child, reachesHost = route.reachesHost
        if phase.isLast { (route.child, route.reachesHost) = (nil, false) }
        if child == nil { route.point = p }
        pinches[kind] = route
        if let child { return child.route(kind, child.local(p), by: amount, phase) }
        if let hostPinch {
            if reachesHost { hostPinch(kind, p, amount, phase) }
        } else {
            _ = kind == .rotate ? rotate(p, by: amount, phase) : magnify(p, by: amount, phase)
        }
    }

    @discardableResult
    func magnify(_ p: CGPoint, by magnification: Double, _ phase: Pinch) -> Bool { gestureMagnify(at: p, phase: phase.phase, magnification: magnification) }

    @discardableResult
    func rotate(_ p: CGPoint, by degrees: Double, _ phase: Pinch) -> Bool { gestureRotate(at: p, phase: phase.phase, degrees: degrees) }

    private func pointerPinchTarget(_ kind: LoomEventKind) -> Element? {
        if let pressedChild {
            guard nested.values.contains(where: { $0 === pressedChild }) else { return nil }
            return pressedChild.pointerPinchTarget(kind)
        }
        return activePointerTarget { LoomPinchRule.action(kind, on: $0) != nil }
    }

    private func settle() -> Element? {
        var root: Element?
        for _ in 0..<4 {
            #if !LOOM_ANDROID_DEMO
            scenes?.pendingLayout = true
            #endif
            let appeared = session.runAppearanceHandlers(), cleared = clearQueries(), measured = runtime.publishGeometry(feedback: .heldUntilSettled)
            guard appeared || cleared || measured else { break }
            root = layout(in: size)
        }
        return root
    }

    private func endStoppedInput(at time: Double) {
        if let e = drag, !fieldIsVisible(e) || (e.style.disabled || isBusy(e)) && (e.kind == .colorPicker || e.kind == .stepSlider || LoomSeekBar.hasKnob(e)) {
            if e.kind == .colorPicker { ColorPicker.of(e).cancel() }
            (drag, painter.scrub) = (nil, nil)
        }
        followSegmenting()
        followSteps(dragged: drag, at: time)
        if let pressed = painter.pressed, pressed.kind == .button || clearing, pressed.style.disabled || isBusy(pressed) {
            cancelLongPress()
            painter.pressed = nil
            buttonPressCancelled = true
        }
        if let e = painter.presses.target ?? painter.ripples.target, e.style.disabled || isBusy(e) { endPress() }
    }

    private func layout(in viewport: CGSize) -> Element {
        let rows = session.rowGeneration, root = session.layout(in: viewport)
        if rows != session.rowGeneration { rowsChanged?() }
        syncInputs()
        return root
    }

    private func syncInputs() {
        if let field = painter.field, !field.ownsInput || !fieldIsVisible(field.element) { focus(nil) }
        guard shown else { return }
        for (name, text) in pendingFieldText {
            guard let key = textKey(name) else { continue }
            pendingFieldText[name] = nil
            setText(key, text)
        }
        #if LOOM_PORTABLE
        guard !secretInputs.isEmpty else { return }
        let nested = refreshingInputs
        refreshingInputs = true
        defer { refreshingInputs = nested }
        var count: Int
        repeat {
            count = secretInputs.count
            for (name, input) in secretInputs where secretInputs[name] === input { input.refresh(canAttach: !nested) }
        } while secretInputs.count != count
        #endif
    }

    public func relayout() { _ = layout(in: size) }

    func finishOpening() {
        guard session.awaitsRows else { return }
        session.buildAllRows()
        relayout()
    }

    private static func chain(_ e: Element) -> UnfoldFirstSequence<Element> { sequence(first: e) { $0.parent } }

    public func window(_ e: Element) -> Affine { place(painter.pose(e), of: e) }

    public func layer(_ e: Element) -> Affine { place(painter.layer(e), of: e) }

    func stableWindow(_ e: Element) -> Affine {
        let center = CGPoint(x: e.frame.width / 2, y: e.frame.height / 2)
        return place(painter.pose(e, stableAnchor: center), of: e, stableAnchor: center)
    }

    func stableLayer(_ e: Element) -> Affine {
        let center = CGPoint(x: e.layerFrame.width / 2, y: e.layerFrame.height / 2)
        return place(painter.layer(e, stableAnchor: center), of: e, stableAnchor: center)
    }

    func surroundings(of e: Element) -> Affine { place(Affine(), of: e) }

    private func place(_ own: Affine, of e: Element, stableAnchor: CGPoint? = nil) -> Affine {
        var pose = own, child = e
        while let x = child.parent {
            pose = pose.pinned(child, in: x).inside(x, painter.bodies)
            if !x.kind.isTransparent {
                let anchor = stableAnchor.map { pose.apply($0) }
                pose = pose.then(painter.pose(x, stableAnchor: anchor))
            }
            child = x
        }
        return pose
    }

    private func pick(_ e: Element, _ local: CGPoint) {
        if !e.style.disabled, let index = TimeLayout(e, type).field(at: local) { focus(e, field: index) }
    }

    private func takeKeys() {
        top.releaseKeys()
        #if os(Linux) || os(Windows)
        takeRustKeys()
        #endif
    }

    private func focus(_ e: Element, field index: Int) {
        if painter.timeEntry?.element !== e { takeKeys() }
        if let entry = painter.timeEntry, entry.element === e { return entry.select(index) }
        focus(nil)
        painter.timeEntry = TimeEntry(e, index: index, session: Self.nextSession())
        nameFocusedField(e)
        publish()
    }

    private func nameFocusedField(_ e: Element?) {
        hostFocus?(e)
        guard let slot = focusedFieldSlot else { return }
        runtime.set(slot: slot, .string(e.flatMap(LoomFocusTraversal.fieldId) ?? ""))
    }

    func isShown(_ e: Element) -> Bool { e.isShown(in: runtime.root) }

    private func reportFocus(_ e: Element, focused: Bool, responder: Bool) {
        guard let action = e.style.onFocus else { return }
        runtime.perform(action: action, on: e, arguments: [.bool(focused), .bool(responder), .bool(true)])
    }

    private func focus(_ e: Element?, notify: Bool = true) {
        if let e, painter.isHosted(e) {
            focus(nil)
            return hostFocuses(e)
        }
        if focused != nil {
            focused = nil
            loom_host_redraw()
        }
        if painter.timeEntry != nil {
            painter.timeEntry = nil
            nameFocusedField(nil)
            publish()
            loom_host_redraw()
        }
        if let e, painter.field?.element !== e { takeKeys() }
        guard e == nil ? painter.field != nil : painter.field?.element !== e else { return }
        composed = nil
        openMenu = nil
        if let old = painter.field {
            painter.field = nil
            if old.editor.endSession().committed { save(old) }
            takeBoundText(old)
            painter.texts.keepSearch(old, in: runtime)
            #if LOOM_PORTABLE
            painter.leave(old)
            #endif
            nameFocusedField(nil)
            if let element = old.element, KeyEntry.holds(element) { report(element, KeyEntry.focus(false), directInput: false) }
            if let element = old.element { reportFocus(element, focused: painter.texts.search(element) != nil, responder: false) }
            if painter.field != nil || painter.timeEntry != nil { return }
        }
        painter.field = e.map { Field($0, texts: painter.texts, session: Self.nextSession(), since: clock.now) }
        if let e, let field = painter.field, e.kind == .codeField {
            takeBoundText(field)
            change(e, field) { $0.focused = $0.restingFocus }
        }
        if let e {
            painter.texts.forgetSearch(e)
            nameFocusedField(e)
        }
        if let e, KeyEntry.holds(e) { report(e, KeyEntry.focus(true), directInput: false) }
        if let e { reportFocus(e, focused: true, responder: true) }
        publish()
        if notify { onFieldSync?(painter.field, true) }
        loom_host_redraw()
    }

    private func report(_ e: Element, _ record: Value, directInput: Bool = true) {
        if let action = e.style.onChange { runtime.perform(action: action, on: e, arguments: [record], directInput: directInput) }
    }

    func layoutChanges() {
        guard runtime.hasPendingChanges else { return }
        keepElements()
        _ = layout(in: size)
    }

    private func settleEntry(_ e: Element) -> Bool {
        layoutChanges()
        return fieldIsVisible(e)
    }

    private func accepts(_ e: Element) -> Bool { settleEntry(e) && !e.style.disabled && !isBusy(e) }

    private func enter(_ e: Element, _ record: Value) {
        if accepts(e) { report(e, record) }
        loom_host_redraw()
    }

    private func point(_ kind: String, _ e: Element, at local: CGPoint, modifiers: UInt32, wasFocused: Bool) {
        enter(e, KeyEntry.pointer(kind, at: local, clicks: pressClicks, modifiers: modifiers, wasFocused: wasFocused))
    }

    private func entryKey(_ name: String, _ e: Element, modifiers: UInt32) {
        switch name {
        case "escape": focus(nil)
        case "enter": if accepts(e) { submit(e, e.style.text) }
        case "c", "x":
            guard name == "c" ? settleEntry(e) : accepts(e) else { return }
            let selected = KeyEntry(e).selected
            guard !selected.isEmpty, Self.copy(selected) else { return }
            if name == "x" { enter(e, KeyEntry.command("cut")) }
        default: if let command = KeyEntry.command(name, modifiers: modifiers) { enter(e, command) }
        }
    }

    private func imeEntry(_ session: UInt64) -> Element? {
        guard let field = painter.field, field.editor.sessionID == session else { return nil }
        return field.element.flatMap { KeyEntry.holds($0) ? $0 : nil }
    }

    private func imeEnter(_ e: Element, _ records: [Value]) -> Bool {
        composed = nil
        for record in records { enter(e, record) }
        onFieldSync?(painter.field, false)
        return true
    }

    private static let imeKeys: [UInt32: String] = [101: "backspace", 102: "delete", 103: "left", 104: "right", 105: "home", 106: "end", 107: "tab", 108: "tab"]

    private func imeAct(_ action: UInt32, _ e: Element) -> Bool {
        switch action {
        case 2, 3, 4, 6, 100:
            entryKey("enter", e, modifiers: 0)
            if action == 6 { focus(nil) }
        case 5, 107: tab(back: false, fieldsOnly: true)
        case 7, 108: tab(back: true, fieldsOnly: true)
        case 109: focus(nil)
        default:
            guard let key = Self.imeKeys[action] else { return false }
            entryKey(key, e, modifiers: 0)
        }
        onFieldSync?(painter.field, false)
        return true
    }

    func fieldIsVisible(_ e: Element?) -> Bool {
        guard let e else { return false }
        return LoomFocusTraversal.isVisible(e, in: runtime, forTab: false)
    }

    private func forEachVisibleField(pickers: Bool = false, _ body: (Element) -> Void) {
        func visit(_ e: Element) {
            if Field.takes(e) || pickers && e.kind == .timePicker, fieldIsVisible(e) { body(e) }
        }
        visit(runtime.root)
        runtime.root.forEachDescendant(visit)
    }

    private static let tabKinds = Field.kinds.union([.timePicker])

    var hasMultipleFields: Bool {
        if tabStops(keeping: nil, fieldsOnly: true).count > 1 { return true }
        session.realizeAllRows(containing: Self.tabKinds)
        return tabStops(keeping: nil, fieldsOnly: true).count > 1
    }

    private func spot(_ e: Element, _ field: Field, _ p: CGPoint) -> FieldSpot {
        inside(p, of: e).map { FieldLayout(e, type, field: field, texts: painter.texts).spot($0) } ?? FieldSpot(offset: 0, line: 0)
    }

    private func character(_ e: Element, _ field: Field, under p: CGPoint) -> Int {
        inside(p, of: e).map { FieldLayout(e, type, field: field, texts: painter.texts).character(under: $0) } ?? 0
    }

    func clears(_ e: Element, at local: CGPoint) -> Bool {
        let field = painter.field.flatMap { $0.element === e ? $0 : nil }
        return e.kind == .searchField && FieldLayout(e, type, field: field, texts: painter.texts).search?.cancels(at: local, scale: painter.scale) == true
    }

    private func cancelSearch(_ e: Element) {
        guard let field = painter.field, field.element === e else {
            let field = Field(e, texts: painter.texts, session: 0, since: clock.now)
            if field.edit.text.isEmpty, painter.texts.search(e) != nil {
                painter.texts.forgetSearch(e)
                return reportFocus(e, focused: false, responder: false)
            }
            field.edit = LoomTextEdit()
            save(field)
            if painter.texts.search(e) != nil { painter.texts.keepSearch(field, in: runtime) }
            return
        }
        if field.edit.text.isEmpty { focus(nil) } else { clear(field) }
    }

    private func clear(_ field: Field) { edited(field) { $0.replace(0..<$0.length, with: "") } }

    private func escape(_ field: Field) {
        if field.element?.kind == .searchField { clear(field) }
        focus(nil)
    }

    private func refuses(_ text: String, in field: Field) -> Bool {
        let edit = field.edit, selection = NSRange(location: edit.selection.lowerBound, length: edit.selection.count)
        return field.element?.kind == .searchField && !LoomSearchFieldReplacement(text, range: selection, fieldIsEmpty: edit.text.isEmpty).isAccepted
    }

    func replace(_ range: Range<Int>, with text: String, in field: Field) { edited(field) { $0.replace(range, with: text) } }

    private func edited(_ field: Field, pasting: Bool = false, _ change: (inout LoomTextEdit) -> Void) {
        var edit = field.edit
        change(&edit)
        guard !pasting || edit != field.edit else { return loom_host_redraw() }
        field.token = nil
        field.edit = edit
        save(field)
        refresh(field)
    }

    private func refresh(_ field: Field, notify: Bool = true) {
        field.since = clock.now
        reveal(field)
        publish()
        loom_host_redraw()
        if notify, painter.field === field, field.editor.batchDepth == 0 { onFieldSync?(field, false) }
    }

    private func save(_ field: Field) {
        let before = field.synced
        guard field.ownsInput, let e = field.element, let text = field.unsaved() else { return }
        if e.kind == .codeField || !e.style.secretField.isEmpty {
            keep(e, text, kind: text.count < before.count || field.edit.isDeleting ? "delete" : "type")
            if e.kind == .codeField, text.count >= max(before.count, Field.limit(e)) { submit(e, text) }
            return
        }
        if let key = FieldTexts.key(e) {
            painter.texts[key] = text
            typed?(key.name, text, field.edit.caret)
            return
        }
        if let slot = e.style.binding {
            runtime.set(slot: Int(slot), .string(text))
            (e.textLayout as? TokenList)?.typed = text
        }
        if let action = e.style.onChange {
            runtime.perform(action: action, on: e, arguments: [.string(text)], directInput: true)
            takeBoundText(field)
        }
    }

    private func takeBoundText(_ field: Field) {
        guard let e = field.element, FieldTexts.key(e) == nil, let slot = e.style.binding, field.edit.marked == nil, field.editor.batchDepth == 0 else { return }
        _ = field.sync(text: runtime.slots[Int(slot)].text)
    }

    func keep(_ e: Element, _ text: String, kind: String) {
        if let key = FieldTexts.key(e) { painter.texts[key] = text }
        if let slot = e.style.binding { runtime.set(slot: Int(slot), .string(text)) }
        if let action = e.style.onChange {
            let change: Value = e.style.secretField.isEmpty ? .record(["code": .string(text), "kind": .string(kind)]) : LoomSecretEdit.report(text, kind: .string(kind))
            runtime.perform(action: action, on: e, arguments: [change])
        }
    }

    func submit(_ e: Element, _ text: String) {
        guard !e.style.disabled, !isBusy(e) else { return }
        let text = FieldTexts.value(text, for: e)
        guard e.kind != .codeField || text.count == Field.limit(e) else { return shakeEmptyCell(e) }
        if !e.style.secretField.isEmpty {
            #if LOOM_PORTABLE
            secretInputs[e.style.secretField]?.field.onSubmit?(text)
            #endif
            submitted?(e.style.secretField, text)
        }
        if let action = e.style.onTap { runtime.perform(action: action, on: e, arguments: e.style.secretField.isEmpty ? [.string(text)] : [], directInput: true) }
    }

    func shakeEmptyCell(_ e: Element) {
        guard !e.style.disabled, let cell = painter.digits(e).entry.firstEmpty, focus(e, selectAll: false), let field = painter.field, field.element === e else { return }
        change(e, field) { $0.focused = cell }
        refresh(field)
        painter.shakes.begin(e, cell: cell, at: clock.now)
    }

    private func refuse(_ e: Element) {
        painter.shakes.begin(e, cell: painter.digits(e).entry.focused, at: clock.now)
        Self.beep()
        loom_host_redraw()
    }

    private func removes(_ e: Element, before edit: LoomTextEdit) -> Bool {
        guard e.kind == .textField, edit.selection == 0..<0, case let .remove(action) = LoomFieldStep(.deleteBackward, in: e, empty: edit.length == 0) else { return false }
        runtime.perform(action: action, on: e, arguments: [.null])
        return true
    }

    func input(_ key: String, secretOnly: Bool = false) -> Element? {
        var secret: Element?, ordinary: Element?
        forEachVisibleField {
            if secret == nil, $0.style.secretField == key { secret = $0 }
            if ordinary == nil, $0.style.id == key { ordinary = $0 }
        }
        return secret ?? (secretOnly ? nil : ordinary)
    }

    func holds(_ key: String) -> Bool { input(key) != nil }

    private func textKey(_ name: String) -> FieldTexts.Key? {
        #if LOOM_PORTABLE
        if secretInputs[name] != nil { return .secret(name) }
        #endif
        guard shown, let e = input(name) else { return nil }
        return e.style.secretField == name ? .secret(name) : .id(name)
    }

    func text(_ key: String) -> String {
        pendingFieldText[key] ?? textKey(key).map { painter.texts[$0] } ?? ""
    }

    func setText(_ key: String, _ text: String, caret: Int? = nil) {
        guard let target = textKey(key) else {
            pendingFieldText[key] = text
            return
        }
        pendingFieldText[key] = nil
        setText(target, text, caret: caret)
    }

    func setText(_ key: FieldTexts.Key, _ text: String, caret: Int? = nil) {
        if case let .secret(name) = key, shown, let e = input(name, secretOnly: true) {
            painter.texts[key] = FieldTexts.value(text, for: e)
        } else {
            painter.texts[key] = text
        }
        loom_host_redraw()
        guard let field = painter.field, let e = field.element, FieldTexts.key(e) == key else { return }
        _ = field.sync()
        if let caret { field.edit.place(min(max(0, caret), field.edit.length)) }
        refresh(field, notify: false)
    }

    func submit(_ key: String) {
        if let e = input(key) { submit(e, painter.texts.text(e)) }
    }

    @discardableResult
    func focus(on key: String, selectAll: Bool = false) -> Bool {
        guard let e = input(key), !e.style.disabled else { return false }
        return focus(e, selectAll: selectAll)
    }

    func blurAll() {
        var top = self
        while let next = top.parent { top = next }
        top.blur()
    }

    func focus(_ e: Element, selectAll: Bool) -> Bool {
        if e.kind == .timePicker ? painter.timeEntry?.element !== e : painter.field?.element !== e {
            blurAll()
            if e.kind == .timePicker { focus(e, field: 0) } else { focus(e) }
        }
        if selectAll, let field = painter.field, field.element === e, !Field.takesKeys(e) { selectAllText(in: field) }
        return true
    }

    func draw(_ art: @escaping (String, Canvas, CGRect) -> Bool) { painter.art = { art($0, $1.unturned, $2) } }

    private func settle(_ field: Field) {
        if field.edit.marked != nil { edited(field) { $0.unmark() } }
    }

    private func selectAllText(in field: Field) {
        _ = field.sync()
        settle(field)
        edited(field) { $0.select(0..<$0.length) }
    }

    private static func accepted(_ text: String, to field: Field) -> String {
        field.element?.kind == .codeField ? LoomCodeEntry.digits(in: text).map(String.init).joined() : text
    }

    private func token(_ e: Element, at local: CGPoint) -> TokenList.Hit? {
        e.kind == .tokenField && !e.style.disabled ? type.tokens(e).hit(local, in: e) : nil
    }

    private func token(_ node: Access.Node) -> UInt32? {
        node.element.kind == .tokenField ? type.tokens(node.element).tokens.first { $0.part == node.part && $0.title == node.label }?.part : nil
    }

    private func choose(_ token: UInt32, of e: Element) {
        focus(e)
        guard let field = painter.field, field.element === e else { return }
        settle(field)
        select(token, in: field)
    }

    func select(_ token: UInt32?, in field: Field) {
        field.edit.place(token == nil ? field.edit.length : 0)
        field.token = token
        refresh(field)
    }

    private func clearQueries() -> Bool {
        let grown = type.grown
        guard !grown.isEmpty else { return false }
        type.grown = []
        var changed = false
        for (e, untouched, end) in grown where fieldIsVisible(e) {
            e.scrollOffset.y = end
            let active = painter.field.flatMap { $0.element === e ? $0 : nil }
            let field = active ?? Field(e, texts: painter.texts, session: 0, since: clock.now)
            _ = active?.sync()
            let newer = e.style.binding.map { runtime.slots[Int($0)].text != e.style.text } ?? false
            if untouched, !newer, !field.edit.text.isEmpty {
                _ = field.editor.reset(text: "")
                save(field)
                changed = true
            }
            guard let active else { continue }
            active.token = nil
            refresh(active)
        }
        return changed
    }

    private func finishImeEdit(_ field: Field, _ result: LoomFieldEditResult) -> Bool {
        guard !result.rejected else { return false }
        if let e = field.element, e.kind == .codeField, e.style.disabled || isBusy(e), let entry = painter.look(e).digits?.entry {
            _ = field.editor.reset(text: entry.code)
            field.edit.place(entry.caret)
        } else if result.committed {
            save(field)
        }
        refresh(field)
        return true
    }

    func imeBatch(begin: Bool, session: UInt64) -> Bool {
        guard let field = painter.field, field.element != nil, field.editor.sessionID == session else { return false }
        if begin {
            return field.editor.beginBatchEdit(session: session)
        }
        return finishImeEdit(field, field.editor.endBatchEdit(session: session))
    }

    func imeSetComposingText(_ text: String, cursor: Int, session: UInt64) -> Bool {
        if imeEntry(session) != nil {
            composed = (text, session)
            onFieldSync?(painter.field, false)
            return true
        }
        guard let field = painter.field, field.element != nil, field.editor.sessionID == session else { return false }
        return finishImeEdit(field, field.editor.setComposingText(Self.accepted(text, to: field), newCursorPosition: cursor, session: session))
    }

    func imeCommitText(_ text: String, cursor: Int, session: UInt64) -> Bool {
        if let e = imeEntry(session) { return imeEnter(e, text.isEmpty ? [] : [KeyEntry.text("insert", text)]) }
        guard let field = painter.field, let e = field.element, field.editor.sessionID == session else { return false }
        if takesCodeKeys(e, field), !text.isEmpty {
            typeCode(text, into: field, element: e)
            return true
        }
        return finishImeEdit(field, field.editor.commitText(Self.accepted(text, to: field), newCursorPosition: cursor, session: session))
    }

    func imeSetComposingRegion(start: Int, end: Int, session: UInt64) -> Bool {
        guard imeEntry(session) == nil else { return false }
        guard let field = painter.field, field.element != nil, field.editor.sessionID == session else { return false }
        return finishImeEdit(field, field.editor.setComposingRegion(utf16Start: start, utf16End: end, session: session))
    }

    func imeFinishComposingText(session: UInt64) -> Bool {
        if let e = imeEntry(session) {
            let text = composed?.session == session ? composed?.text ?? "" : ""
            return imeEnter(e, text.isEmpty ? [] : [KeyEntry.text("insert", text)])
        }
        guard let field = painter.field, field.element != nil, field.editor.sessionID == session else { return false }
        return finishImeEdit(field, field.editor.finishComposingText(session: session))
    }

    func imeSetSelection(start: Int, end: Int, session: UInt64) -> Bool {
        guard let field = painter.field, field.element != nil, field.editor.sessionID == session else { return false }
        return finishImeEdit(field, field.editor.setSelection(utf16Start: start, utf16End: end, session: session))
    }

    func imeReplaceText(start: Int, end: Int, text: String, cursor: Int, session: UInt64) -> Bool {
        if let e = imeEntry(session) { return imeEnter(e, text.isEmpty ? [] : [KeyEntry.text("insert", text)]) }
        guard let field = painter.field, field.element != nil, field.editor.sessionID == session else { return false }
        return finishImeEdit(field, field.editor.replaceText(utf16Start: start, utf16End: end, text: Self.accepted(text, to: field), newCursorPosition: cursor, session: session))
    }

    func imeDeleteSurrounding(before: Int, after: Int, codePoints: Bool, session: UInt64) -> Bool {
        if let e = imeEntry(session) { return imeEnter(e, (before > 0 ? [KeyEntry.command("deleteBackward")] : []) + (after > 0 ? [KeyEntry.command("deleteForward")] : [])) }
        guard let field = painter.field, let e = field.element, field.editor.sessionID == session else { return false }
        if before == 1, after == 0, takesCodeKeys(e, field) {
            codeKey("backspace", e, field)
            return true
        }
        if before == 1, after == 0, stepTokens(field, e, "backspace") { return true }
        let result = codePoints
            ? field.editor.deleteSurroundingTextInCodePoints(beforeCodePoints: before, afterCodePoints: after, session: session)
            : field.editor.deleteSurroundingText(beforeUTF16: before, afterUTF16: after, session: session)
        return finishImeEdit(field, result)
    }

    func imePerformAction(_ action: UInt32, session: UInt64) -> Bool {
        if let e = imeEntry(session) { return imeAct(action, e) }
        guard let field = painter.field, let e = field.element, field.editor.sessionID == session else { return false }
        if takesCodeKeys(e, field), let key = Self.imeKeys[action] {
            codeKey(key, e, field, modifiers: action == 108 ? 1 : 0)
            return true
        }
        let edit = field.edit, selection = edit.selection
        func move(_ offset: Int) -> Bool {
            field.token = nil
            field.edit.place(offset)
            return finishImeEdit(field, LoomFieldEditResult(selectionChanged: true))
        }
        func erase(_ before: Int, _ after: Int) -> Bool {
            finishImeEdit(field, selection.isEmpty ? field.editor.deleteSurroundingText(beforeUTF16: before, afterUTF16: after, keepingComposition: false, session: session)
                : field.editor.commitText("", newCursorPosition: 1, session: session))
        }
        switch action {
        case 2, 3, 4, 6, 100:
            let committed = field.editor.finishComposingText(session: session).committed
            let entered = committed && e.kind == .codeField && field.edit.text != field.synced && painter.digits(e).entry.isComplete
            if committed { save(field) }
            let breaksLine = action == 100 && e.style.onTap == nil && e.style.secretField.isEmpty
            switch e.kind == .codeField ? .submitSecret : LoomFieldStep(.submit, in: e, breaksLine: breaksLine, empty: false) {
            case .newline: return finishImeEdit(field, field.editor.commitText("\n", newCursorPosition: 1, session: session))
            case .submitSecret: if !entered { submit(e, field.edit.text) }
            case let .submit(tap):
                if !isBusy(e) { runtime.perform(action: tap, on: e, arguments: [.string(field.edit.text)], directInput: true) }
                takeBoundText(field)
            default: break
            }
            if action == 6 { focus(nil) } else { return finishImeEdit(field, LoomFieldEditResult()) }
        case 5, 107: tab(back: false, fieldsOnly: true)
        case 7, 108: tab(back: true, fieldsOnly: true)
        case 101:
            guard stepTokens(field, e, "backspace") || removes(e, before: edit) else { return erase(1, 0) }
            takeBoundText(field)
            return finishImeEdit(field, LoomFieldEditResult())
        case 102: return erase(0, 1)
        case 103: return stepTokens(field, e, "left") || move(selection.isEmpty ? edit.before(edit.caret) : selection.lowerBound)
        case 104: return stepTokens(field, e, "right") || move(selection.isEmpty ? edit.after(edit.caret) : selection.upperBound)
        case 105: return move(0)
        case 106: return move(edit.length)
        case 109: escape(field)
        default: return false
        }
        return true
    }

    func imeDismissed(session: UInt64) {
        guard let field = painter.field, field.editor.sessionID == session else { return }
        focus(nil)
    }

    private func reveal(_ field: Field, always: Bool = true) {
        guard let e = field.element, e.kind != .codeField else { return }
        if always, e.kind == .tokenField { type.tokens(e).reveal(field.token, in: e) }
        let layout = FieldLayout(e, type, field: field, texts: painter.texts)
        guard always || layout.sizes != field.revealed else { return }
        field.revealed = layout.sizes
        if Field.multiline(e) {
            let caret = layout.caret(field.edit.caret), kept = min(field.scroll, layout.overflow)
            let above = Double(caret.minY) - Field.margin, below = Double(caret.maxY - layout.area.height) + Field.margin
            field.scroll = max(0, min(layout.overflow, kept + (above < 0 ? above : max(0, below))))
            return
        }
        let width = Double(layout.area.width), reach = layout.reach(field.edit.caret)
        field.shift = max(0, min(max(0, layout.textWidth + 2 - width), reach.lowerBound < field.shift ? reach.lowerBound : max(field.shift, reach.upperBound + 2 - width)))
    }

    private func publish() {
        if parent == nil, painter.field == nil, painter.timeEntry == nil, RenderWindows.current.stage?.publishText(on: self) == true { return }
        if let entry = painter.timeEntry { return RenderWindows.current.publish(RenderedField(session: entry.session, isSecret: true)) }
        if painter.field == nil, parent != nil || nested.values.contains(where: \.editing) { return }
        let e = painter.field?.element, edit = painter.field?.edit, secure = painter.field?.ownsInput == false || (e.map { Field.secret($0) || Field.takesKeys($0) } ?? false)
        let marked = edit?.marked
        let caret = painter.field.flatMap { self.caret($0.session, $0.edit.selection) } ?? CGRect.zero
        let field = RenderedField(session: painter.field?.session ?? 0, text: secure ? "" : edit?.text ?? "", isSecret: secure, anchor: UInt32(edit?.anchor ?? 0), caret: UInt32(edit?.caret ?? 0),
                                  marked: marked.map { UInt32($0.lowerBound)..<UInt32($0.upperBound) }, frame: caret)
        RenderWindows.current.publish(field)
        if let edit { trace(field, undo: edit.undoDepth) }
    }

    func trace(_ field: RenderedField, undo: Int) {
        guard Log.verbose else { return }
        let caret = field.frame
        let line = "field \(field.session) \(field.isSecret ? "secure" : field.text.debugDescription) selection \(field.anchor)..\(field.caret) marked \(field.marked.map { "\($0.lowerBound)..\($0.upperBound)" } ?? "none") undo \(undo) caret \(caret.minX) \(caret.minY) \(caret.width) \(caret.height)"
        if line != traced { Log.warn(line) }
        traced = line
    }

    private func owner(_ session: UInt32) -> Screen? {
        painter.field?.session == session || painter.timeEntry?.session == session ? self : nested.values.lazy.compactMap { $0.owner(session) }.first
    }

    private var heldSession: UInt32? { painter.field?.session ?? painter.timeEntry?.session ?? nested.values.lazy.compactMap(\.heldSession).first }

    public func edit(_ sent: UInt32, session asked: UInt32, range: Range<Int>?, text: String, selected: Range<Int>?) {
        let isRepeat = sent == Self.repeatedText, kind = isRepeat ? 0 : sent
        #if os(Linux) || os(Windows)
        if let typist = Self.rustTypist { return typist.rustEdit(kind, session: asked, range: range, text: text, selected: selected) }
        #endif
        let session = asked == 0 && kind == 0 ? heldSession ?? 0 : asked
        if let owner = owner(session), owner !== self { return owner.edit(kind, session: session, range: range, text: text, selected: selected) }
        if kind == 0, painter.timeEntry?.session == session { return type(text) }
        if kind == 0, text.count == 1, typeIntoGame(text.lowercased(), isRepeat: isRepeat) { return loom_host_redraw() }
        guard let field = painter.field, field.session == session, let e = field.element else { return }
        guard !Field.secret(e) && e.kind != .codeField || kind == 0 || kind == 4 else { return }
        tooltips.dismiss()
        if kind == 0, top.painter.menu != nil {
            top.painter.menu?.type(text, at: clock.now)
            return loom_host_redraw()
        }
        let marksAgain = kind == 1 && top.painter.menu != nil && range.map { field.edit[$0] } == text
        if kind != 2, !marksAgain { top.painter.menu = nil }
        if kind == 4, let taken = documentTakes(text, pastedInto: e) { guard !taken, settleField(field) else { return } }
        if KeyEntry.holds(e) {
            if kind == 4 || kind == 0 && !text.isEmpty { enter(e, KeyEntry.text(kind == 4 ? "paste" : "insert", text)) }
            return
        }
        if kind == 4, e.kind == .codeField { return pasteCode(text, into: field, element: e) }
        takeBoundText(field)
        if e.kind == .codeField { return text.isEmpty ? () : typeCode(text, into: field, element: e) }
        edited(field, pasting: kind == 4) { edit in
            switch kind {
            case 0, 4:
                if text.isEmpty, range == nil { edit.cancel() } else if !refuses(text, in: field) {
                    let insert = e.kind == .searchField ? LoomSingleLine.flattened(text) : text
                    edit.replace(range, with: kind == 4 ? edit.pasted(insert) : insert, as: kind == 0 ? .typing : .other)
                }
            case 1:
                if marksAgain, selected == nil, let range { edit.compose(range) } else { edit.mark(range, with: text, selected: selected) }
            case 2: edit.unmark()
            default: if let range { edit.select(range) }
            }
        }
    }

    private func typeIntoGame(_ letter: String, isRepeat: Bool) -> Bool {
        guard painter.field == nil, !keepsShortcuts else { return false }
        if let child = keyboardChild, child.typeIntoGame(letter, isRepeat: isRepeat) { return true }
        return playKey(letter, modifiers: isRepeat ? 32 : 0) != nil
    }

    public func caret(_ session: UInt32, _ range: Range<Int>) -> CGRect? {
        #if os(Linux) || os(Windows)
        if let caret = Self.rustCaret(session, range) { return caret }
        #endif
        if let owner = owner(session), owner !== self { return owner.caret(session, range) }
        guard let field = painter.field, field.session == session, let e = field.element else { return nil }
        if KeyEntry.holds(e) { return fieldFrame(session) }
        if e.kind == .codeField {
            let entry = painter.digits(e).entry
            return window(e).then(placement).bounds(LoomCodeCells(count: entry.digits.count, in: e.frame.size).frame(entry.cell(at: range.lowerBound)))
        }
        let layout = FieldLayout(e, type, field: field, texts: painter.texts), area = layout.area
        var rect = layout.caret(range.lowerBound)
        if !range.isEmpty, let first = layout.rects(range).first { rect = first }
        let left = min(max(rect.minX, area.minX), area.maxX), top = min(max(rect.minY, area.minY), area.maxY)
        return window(e).then(placement).bounds(CGRect(x: left, y: top, width: max(0, min(rect.maxX, area.maxX) - left), height: max(0, min(rect.maxY, area.maxY) - top)))
    }

    public func fieldFrame(_ session: UInt32) -> CGRect? {
        if let owner = owner(session), owner !== self { return owner.fieldFrame(session) }
        guard let field = painter.field, field.session == session, let e = field.element else { return nil }
        return window(e).then(placement).bounds(CGRect(origin: .zero, size: e.frame.size))
    }

    public func index(_ session: UInt32, _ p: CGPoint) -> Int? {
        #if os(Linux) || os(Windows)
        if let index = Self.rustIndex(session, p) { return index }
        #endif
        if let owner = owner(session), owner !== self { return owner.index(session, owner.placement.inverse?.apply(p) ?? p) }
        guard let field = painter.field, field.session == session, let e = field.element, !KeyEntry.holds(e), e.kind != .codeField else { return nil }
        return spot(e, field, p).offset
    }

    public func paste(_ text: String) {
        #if os(Linux) || os(Windows)
        if let typist = Self.rustTypist { return typist.rustEdit(4, session: 0, range: nil, text: text, selected: nil) }
        #endif
        if painter.field == nil, let child = nested.values.first(where: \.editing) { return child.paste(text) }
        top.painter.menu = nil
        if let field = painter.field, let e = field.element, let taken = documentTakes(text, pastedInto: e) { guard !taken, settleField(field) else { return } }
        type(text)
    }

    public func type(_ text: String) {
        hideTooltips()
        if let entry = painter.timeEntry, let e = entry.element {
            if let time = entry.type(text, busy: isBusy(e)) { change(e, time) }
            return
        }
        if painter.field == nil, let child = nested.values.first(where: \.editing) { return child.type(text) }
        guard let field = painter.field else { return }
        takeBoundText(field)
        guard !refuses(text, in: field) else { return }
        if let e = field.element, KeyEntry.holds(e) { return enter(e, KeyEntry.text("paste", text)) }
        if let e = field.element, e.kind == .codeField { return pasteCode(text, into: field, element: e) }
        let insert = field.element?.kind == .searchField ? LoomSingleLine.flattened(text) : text
        edited(field, pasting: true) { $0.replace(with: $0.pasted(insert)) }
    }

    static func codeCell(of e: Element, at local: CGPoint) -> Int? { LoomCodeCells(count: Field.limit(e), in: e.frame.size).index(at: local) }

    private func change(_ e: Element, _ field: Field, _ body: (inout LoomCodeEntry) -> Void) {
        let digits = painter.digits(e)
        body(&digits.entry)
        _ = field.editor.reset(text: digits.entry.code)
        field.edit.place(digits.entry.caret)
    }

    private func pickCell(_ e: Element, _ field: Field, at p: CGPoint) {
        guard let cell = inside(p, of: e).flatMap({ Self.codeCell(of: e, at: $0) }) else { return }
        change(e, field) { $0.focused = cell }
    }

    private func focus(_ e: Element, cell: Int) {
        focus(e)
        guard let field = painter.field, field.element === e, cell < Field.limit(e) else { return }
        settle(field)
        change(e, field) { $0.focused = cell }
        refresh(field)
    }

    private func report(_ e: Element, _ field: Field, kind: String) {
        _ = field.unsaved()
        keep(e, field.edit.text, kind: kind)
    }

    private func pasteCode(_ text: String, into field: Field, element e: Element) {
        guard !e.style.disabled, !isBusy(e), let digits = LoomCodeEntry.pasted([text]), digits.count == Field.limit(e) else { return }
        change(e, field) {
            for (cell, digit) in digits.enumerated() { _ = $0.set(digit, at: cell) }
            $0.focused = digits.count - 1
        }
        report(e, field, kind: "paste")
        submit(e, field.edit.text)
        refresh(field)
    }

    private func typeCode(_ text: String, into field: Field, element e: Element) {
        guard !e.style.disabled, !isBusy(e) else { return }
        let digits = LoomCodeEntry.digits(in: text)
        if digits.isEmpty { refuse(e) }
        for digit in digits where painter.field === field {
            var submits = false
            change(e, field) {
                guard let cell = $0.focused else { return }
                _ = $0.set(digit, at: cell)
                let next = $0.advance(from: cell)
                ($0.focused, submits) = (next.focus ?? cell, next.submits)
            }
            report(e, field, kind: "type")
            if submits {
                submit(e, field.edit.text)
                break
            }
        }
        refresh(field)
    }

    private func takesCodeKeys(_ e: Element, _ field: Field) -> Bool { e.kind == .codeField && field.edit.marked == nil }

    private func codeKey(_ name: String, _ e: Element, _ field: Field, modifiers: UInt32 = 0) {
        switch LoomCodeFieldKey(Self.documented[name] ?? name, modifiers: Self.flags(modifiers), locked: e.style.disabled, busy: isBusy(e)) {
        case .delete:
            var deletes = false
            change(e, field) {
                guard let cell = $0.focused else { return }
                deletes = $0.set(nil, at: cell)
                $0.focused = max(0, cell - 1)
            }
            if deletes { report(e, field, kind: "delete") }
        case let .move(right):
            var submits = false
            change(e, field) {
                guard let next = $0.move(right: right) else { return }
                ($0.focused, submits) = (next.focus, next.submits)
            }
            if submits { submit(e, field.edit.text) }
        case .submit: submit(e, field.edit.text)
        case .refuse: refuse(e)
        case let .leave(forward): return tab(back: !forward)
        case .pass where name == "tab": return tab(back: modifiers & 1 != 0)
        case .digit, .ignore, .pass: return
        }
        refresh(field)
    }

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
    public static let keys: [String] = [editKeys, "bdefghijklmnopqrstuwy0123456789".map(String.init), ["menu"], LoomKeyNames.signs, ["f11"]].flatMap { $0 }
    static let documented = ["enter": "return", "backspace": "delete", "delete": "forwardDelete", "left": "left", "right": "right", "up": "up", "down": "down",
                                     "home": "home", "end": "end", "escape": "escape", "pageup": "pageUp", "pagedown": "pageDown", "space": "space"]

    var openMenu: EditMenu? {
        get { top.painter.menu.flatMap { $0.owner === self ? $0 : nil } }
        set {
            guard newValue != nil || openMenu != nil else { return }
            top.painter.menu = newValue
            top.painter.menu?.owner = self
        }
    }
    var closingMenu: EditMenu? { painter.closingMenu }
    public var enclosing: Screen? { parent }
    public var viewport: CGSize { size }
    public var nestedScreens: [Screen] { Array(nested.values) }
    public var holdsKeyboard: Bool { painter.field?.element != nil || painter.timeEntry?.element != nil || focused != nil || nested.values.contains(where: \.holdsKeyboard) }

    public func unfocus() {
        wantedFocus = nil
        focus(nil)
    }

    var isRustTyping: Bool {
        #if os(Linux) || os(Windows)
        return Self.rustTypist === self
        #else
        return false
        #endif
    }

    public var editing: Bool { isRustTyping || painter.field?.element != nil || painter.timeEntry?.element != nil || nested.values.contains(where: \.editing) }

    public func show(_ values: [String: Value]) {
        updates.merge(values) { $1 }
        loom_host_redraw()
    }

    @discardableResult
    public func send(_ name: String, _ arguments: [Value] = []) -> Bool { runtime.handle(name, arguments) }

    public func meta(_ key: String) -> Value? { openingMeta[key] ?? document.meta[key] }

    var playsFixture: Bool { probe != nil || painter.isFixture }

    public func localized(_ key: String) -> String { environment.localized(key) }

    public var unmetNeeds: [String] {
        LoomScreenHeader(id: title, meta: document.meta).requires.filter { !LoomScreenHeader(id: title, requires: [$0]).isSatisfied(hasAccount: true, state: state) }
    }

    func text(_ spans: [Span], width: Double = .infinity) -> TextBlock { type.block(Typesetter.Key(spans: spans, width: width)) }

    func ink(_ name: String) -> Ink { type.palette.ink(.token(name), "text") }

    func face(_ spec: FontSpec) -> Face { type.palette.face(spec) }

    public func passEvent() { passed = true }

    public var isWriting: Bool { painter.field?.edit.text.isEmpty == false || nested.values.contains(where: \.isWriting) }
    public var isComposingText: Bool {
        #if os(Linux) || os(Windows)
        if Self.composesInRust { return true }
        #endif
        return painter.field?.edit.marked != nil || nested.values.contains(where: \.isComposingText)
    }

    private func handles(_ name: String) -> Bool { (routesKeys || name != "key") && document.handlers.contains { $0.name == name } }

    public func offers(_ name: String, _ arguments: [Value]) -> Bool {
        let outer = passed
        defer { passed = outer }
        passed = false
        return runtime.handle(name, arguments) && !passed
    }

    private func documentID(_ e: Element, _ handler: String) -> String? {
        handles(handler) && ([.textField, .searchField].contains(e.kind) || handler == "fieldKey" && KeyEntry.holds(e)) ? LoomFocusTraversal.fieldId(e) : nil
    }

    private func offersKey(_ name: String, in field: Element?, send: Bool = false, modifiers: UInt32) -> Bool {
        if let id = field.flatMap({ documentID($0, "fieldKey") }),
           offers("fieldKey", [.string(name), .string(id), .bool(send), Self.modifiers(modifiers)]) { return true }
        return handles("key") && offers("key", [.string(name), Self.modifiers(modifiers), .bool(modifiers & 32 != 0)])
    }

    private func documentTakes(_ name: String, typedInto e: Element, modifiers: UInt32, window: (() -> Bool)?) -> Bool? {
        if let window {
            let outer = passed
            defer { passed = outer }
            passed = false
            if window() { return true }
            if passed { return false }
        }
        guard let key = Self.fieldKey(name), documentID(e, "fieldKey") != nil else { return nil }
        return offersKey(key, in: e, send: name == "enter" && (modifiers & 5 == 0 || modifiers & 16 != 0), modifiers: modifiers)
    }

    public func takesShortcut(_ name: String, modifiers: UInt32) -> Bool {
        guard routesShortcutKeys, modifiers & 30 == 18, LoomKeyNames.shortcut(0, characters: name, modifiers: .control) != nil, !keepsShortcuts else { return false }
        if editing ? ["a", "c", "x", "z"].contains(name) : name == "c" && copyingScreen != nil { return false }
        if let child = keyboardChild, child.takesShortcut(name, modifiers: modifiers) { return true }
        guard Self.shortcutKeys(name, modifiers: modifiers).contains(where: { offersKey($0, in: painter.field?.element, modifiers: modifiers) }) else { return false }
        hideTooltips()
        loom_host_redraw()
        return true
    }

    private func documentTakes(_ text: String, pastedInto e: Element) -> Bool? {
        documentID(e, "paste").map { offers("paste", [.string($0), .string(e.style.secretField.isEmpty ? text : "")]) }
    }

    private func settleField(_ original: Field) -> Bool {
        let changed = runtime.hasPendingChanges
        if changed {
            keepElements()
            _ = layout(in: size)
        }
        guard let field = painter.field, field.element.map(Field.opens) == true, fieldIsVisible(field.element) else { return false }
        if changed, field.sync() {
            refresh(field)
        }
        return painter.field === original
    }

    public func wantFocus(_ id: String, selectAll: Bool) {
        leaving = nil
        if runtime.hasPendingChanges || !focusField(id, selectAll: selectAll) { wantedFocus = (id, selectAll) }
        loom_host_redraw()
    }

    public func endEditing() {
        wantedFocus = nil
        leaving = painter.field
        loom_host_redraw()
    }

    func focusField(_ id: String?, selectAll: Bool, reveals: Bool = true) -> Bool {
        var found: Element?
        forEachVisibleField(pickers: true) { e in
            if found == nil, !e.style.disabled, id == nil || Self.chain(e).contains(where: { $0.style.id == id }) { found = e }
        }
        guard let found, hasKeyboard() else { return false }
        if reveals { unrevealed = found }
        return focus(found, selectAll: selectAll)
    }

    public func takes(_ name: String, modifiers: UInt32) -> Bool {
        if showsMenu {
            key(name, modifiers: modifiers)
            return true
        }
        if name == "escape" ? endsOwnStep() : operate(name) { return true }
        if let child = keyboardChild, child.takes(name, modifiers: modifiers) { return true }
        guard let name = name == "tab" && document.functions.contains("ui.pass") ? name : Self.documented[name] else { return false }
        hideTooltips()
        loom_host_redraw()
        passed = false
        if let taken = playKey(name, modifiers: modifiers) { return taken }
        return routesKeys && runtime.handle("key", [.string(name), Self.modifiers(modifiers), .bool(modifiers & 32 != 0)]) && !passed
    }

    public func key(_ name: String, modifiers: UInt32, window: (() -> Bool)? = nil) {
        wakeHostedPage()
        hideTooltips()
        let fieldBefore = painter.field?.element, selectedBefore = painter.field?.edit.selected
        defer { if painter.field?.element === fieldBefore { offerKeySelection(unless: selectedBefore) } }
        if painter.menu == nil, openMenu != nil { return top.key(name, modifiers: modifiers) }
        if name == "escape", cancelDrag() { return }
        let extending = modifiers & 1 != 0, command = modifiers & 16 != 0, word = modifiers & 4 != 0 || (modifiers & 2 != 0 && modifiers & 16 != 0)
        loom_host_redraw()
        if let action = painter.menu?.press(LoomMenuKeyPress(key: Self.documented[name], modifiers: Self.flags(modifiers), isRepeat: modifiers & 32 != 0)) {
            switch action {
            case let .activate(row): if let chosen = painter.menu?.rows[row].command { choose(chosen) }
            case .close: painter.menu = nil
            default: break
            }
            return
        }
        #if os(Linux) || os(Windows)
        if let typist = Self.rustTypist { return typist.rustKey(name, modifiers: modifiers, window: window) }
        #endif
        if name == "c", !editing, let screen = copyingScreen { return screen.copy(screen.painter.selection?.selected ?? "", ofSelection: true) }
        if name == "escape", painter.field?.edit.marked == nil, closeSwipes() { return }
        if let entry = painter.timeEntry {
            if window?() != true { if entry.tabsOut(name, back: extending) { tab(back: extending) } else if case .leave = entry.key(name, back: extending, busy: entry.element.map(isBusy) == true) { focus(nil) } }
            return
        }
        if let child = keyboardChild { return child.key(name, modifiers: modifiers, window: window) }
        func addsLine(_ e: Element?) -> Bool { name == "enter" && modifiers & 5 != 0 && !command && e.map(LoomFieldStep.takesLines) == true }
        if let field = painter.field, let e = field.element, !field.keepsKey(name, modifiers: modifiers) {
            if !addsLine(e), let key = FieldTexts.key(e), pressed?(key.name, name, field.edit.selection) == true { return }
            if let taken = documentTakes(name, typedInto: e, modifiers: modifiers, window: window) {
                guard !taken, settleField(field) else { return }
            }
        }
        if name == "tab", painter.field?.element?.kind != .codeField { return tab(back: extending) }
        if operate(name) { return }
        guard let field = painter.field, let e = field.element else { return page(name, back: extending, repeats: modifiers & 32 != 0) }
        if KeyEntry.holds(e) { return entryKey(name, e, modifiers: modifiers) }
        takeBoundText(field)
        let far = command && modifiers & 8 != 0
        if field.edit.marked != nil, name != "z" {
            edited(field) { if ["backspace", "escape"].contains(name) { $0.cancel() } else { $0.unmark() } }
            if ["backspace", "escape"].contains(name) { return }
        }
        if !command, !word, hostTakes(name) { return }
        if e.kind == .codeField, name != "escape" { return codeKey(name, e, field, modifiers: modifiers) }
        if !word, !command, !extending || name == "backspace" || name == "enter", stepTokens(field, e, name) { if name == "enter", e.style.onTap == nil { returned?() }; return }
        let edit = field.edit, selection = edit.selection
        let layout = FieldLayout(e, type, field: field, texts: painter.texts)
        func left() -> Int { far ? layout.edge(edit.caret, end: false).offset : word ? field.word(from: edit.caret, forward: false, deleting: name == "backspace") : edit.before(edit.caret) }
        func right() -> Int { far ? layout.edge(edit.caret, end: true).offset : word ? field.word(from: edit.caret, forward: true, deleting: name == "delete") : edit.after(edit.caret) }
        func move(_ offset: Int) { edited(field) { $0.place(offset, extending: extending) } }
        func move(to spot: FieldSpot) {
            field.place(spot, extending: extending)
            refresh(field)
        }
        func step(_ lines: Int) {
            move(to: layout.step(extending ? edit.caret : lines < 0 ? selection.lowerBound : selection.upperBound, lines: lines))
        }
        let steps = selection.isEmpty || extending || word
        var name = name
        if name == "left" || name == "right" {
            if far { return move(to: layout.edge(edit.caret, end: name == "right")) }
            if steps, !word, let spot = layout.beside(edit.caret, right: name == "right") { return move(to: spot) }
            if layout.isRightToLeft(at: edit.caret) { name = name == "left" ? "right" : "left" }
        }
        switch name {
        case "enter":
            switch LoomFieldStep(.submit, in: e, breaksLine: addsLine(e), empty: false) {
            case .newline: edited(field) { $0.replace(with: "\n", as: .typing) }
            case .submitSecret: submit(e, edit.text)
            case let .submit(action): if !isBusy(e) { runtime.perform(action: action, on: e, arguments: [.string(edit.text)], directInput: true) }
            default: if !LoomFieldStep.takesLines(e) { returned?() }
            }
        case "backspace":
            if removes(e, before: edit) { return }
            let start = far || word || e.style.secure ? left() : edit.erased(before: edit.caret)
            edited(field) { $0.replace(selection.isEmpty ? start..<edit.caret : selection, with: "", as: .deleting) }
        case "delete": edited(field) { $0.replace(selection.isEmpty ? edit.caret..<right() : selection, with: "", as: .deleting) }
        case "left": move(steps ? left() : selection.lowerBound)
        case "right": move(steps ? right() : selection.upperBound)
        case "home", "up", "end", "down":
            let back = name == "home" || name == "up"
            if LoomSystem.current == .windows, command, edit.multiline, name == "up" || name == "down" {
                return move(LoomFieldCaret.paragraphStep(in: edit.text as NSString, from: edit.caret, forward: !back))
            }
            guard !command else { return move(back ? 0 : edit.length) }
            if name == "up" || name == "down" { return step(back ? -1 : 1) }
            move(to: layout.edge(extending ? edit.caret : back ? selection.lowerBound : selection.upperBound, end: !back))
        case "pageup": step(-layout.page)
        case "pagedown": step(layout.page)
        case "escape": escape(field)
        case "a": edited(field) { $0.select(0..<edit.length) }
        case "c", "x":
            guard !Field.secret(e), !selection.isEmpty, Self.copyVisible(edit.selected) else { return }
            if name == "x" { edited(field) { $0.replace(selection, with: "") } }
        case "z": edited(field) { edit in
            if extending { edit.redo() } else { edit.revert() }
        }
        default: break
        }
    }

    private func tab(back: Bool, fieldsOnly: Bool = false) {
        session.realizeAllRows(containing: Self.tabKinds)
        let current = painter.field?.element ?? painter.timeEntry?.element ?? focused
        let stops = tabStops(keeping: current, fieldsOnly: fieldsOnly)
        if !fieldsOnly, let current, let at = stops.firstIndex(where: { $0 === current }), at == (back ? 0 : stops.count - 1),
           sequence(first: self, next: \.parent).contains { $0.handsOverFocus?(self, back) == true } { return }
        guard let next = LoomFocusTraversal.next(in: stops, after: current, forward: !back) else { return }
        focusControl(next)
        if !fieldsOnly, let field = painter.field, let e = field.element, !Field.takesKeys(e) { selectAllText(in: field) }
    }

    public func focusControl(_ next: Element) {
        if next.kind == .timePicker {
            focus(next, field: 0)
        } else if Field.takes(next) {
            focus(next)
        } else {
            focus(nil)
            focused = next
            loom_host_redraw()
        }
        unrevealed = next
    }

    private var menuScreen: Screen? { painter.menu?.isReady == true ? self : nested.values.lazy.compactMap(\.menuScreen).first }

    private var openPanel: AnyObject? { top.menuScreen?.painter.menu?.panel }

    func accessNodes(readsSensitive: Bool = loom_access_screen_reader(), in area: CGRect? = nil, isEmbedded: Bool = false) -> [Access.Node] {
        if let screen = menuScreen, let nodes = screen.painter.menu?.accessNodes(for: screen) { return nodes }
        let current = focused ?? painter.field?.element ?? painter.timeEntry?.element ?? spoken, shown = placement.bounds(CGRect(origin: .zero, size: size))
        let mark = isEmbedded ? hostMark(in: area?.intersection(shown) ?? shown) : nil
        if isAccessibilityHidden, let mark { return [mark] }
        var nodes = rustNodes(current, readsSensitive: readsSensitive, in: area?.intersection(shown) ?? shown) ?? access(current, readsSensitive: readsSensitive).nodes(runtime.root, in: area?.intersection(shown) ?? shown)
        if let takesAccess = accessHitTest() {
            for index in nodes.indices where nodes[index].screen === self && !nodes[index].frame.isEmpty && !takesAccess(CGPoint(x: nodes[index].frame.midX, y: nodes[index].frame.midY)) { nodes[index].frame = .zero }
        }
        if let first = mark ?? hostNode(in: area?.intersection(shown) ?? shown) { nodes.insert(first, at: 0) }
        if !nested.isEmpty {
            if !isEmbedded { nodes = Self.placeHosts(nodes, readsSensitive: readsSensitive) }
            Access.joinHosts(&nodes)
        }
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
            focus(nil)
            releaseKeys()
        }
        for child in nested.values { child.release(except: screen) }
    }

    public func perform(_ node: Access.Node, _ action: Access.Action, value: Double, text: String) {
        guard node.panel === openPanel else { return }
        if node.owner != nil { return performHosted(node, action, value: value, text: text) }
        if node.panel != nil {
            if node.enabled || action == .reveal { node.act?(action, value) }
            return loom_host_redraw()
        }
        let e = node.element, s = e.style
        guard LoomFocusTraversal.isVisible(e, in: runtime, forTab: false), !isBusy(e) else { return }
        loom_host_redraw()
        if let hit = node.textAction { return perform(action, on: hit, of: e) }
        if action == .reveal {
            if e.kind == .tokenField {
                let token = token(node)
                guard token != nil || node.part == 0 else { return }
                type.tokens(e).reveal(token, in: e)
            }
            if e.kind == .segments, node.role == .radioButton {
                if painter.scrollsTitles(e) { painter.strip(e).reveal(Int(node.part)) }
                return reveal(e, segmentFrames(of: e).dropFirst(Int(node.part)).first)
            }
            let links = node.role == .link && node.part > 0 ? type.links(e).map(\.frame) : [], index = Int(node.part) - 1
            return reveal(e, links.indices.contains(index) ? links[index] : nil)
        }
        if node.part == Access.scrollPart { return s.disabled ? () : scrollActions.turn(e, action, toPercent: value, in: self) }
        if action == .press || action == .menu, node.enabled, !s.disabled, !hostShows(e) { return }
        if let link = node.link, action == .press {
            guard node.enabled, !s.disabled else { return }
            return open(e, link)
        }
        guard !s.disabled || action == .named || (action == .press && s.onTap != nil) else { return }
        if e.kind == .timePicker { return adjust(e, Int(node.part) - 1, action, to: value) }
        if e.kind == .codeField { return action == .focus && node.part > 0 ? focus(e, cell: Int(node.part) - 1) : () }
        switch action {
        case .press:
            if let press = e.accessibilityPressAction(trust: runtime.trust) {
                if !s.disabled { runtime.perform(action: press, on: e, directInput: true) }
                return
            }
            guard Self.interactive(e) else { return }
            if e.kind == .searchField { return s.disabled ? () : focus(e) }
            if e.kind == .tokenField, node.part > 0 { return s.disabled ? () : (token(node).map { choose($0, of: e) } ?? ()) }
            let middle = window(e).apply(CGPoint(x: e.frame.width / 2, y: e.frame.height / 2))
            if e.kind == .segments {
                guard node.role == .radioButton, let segment = segmentFrames(of: e).dropFirst(Int(node.part)).first else { return }
                menuPoint = layer(e).apply(CGPoint(x: segment.midX, y: segment.midY))
                return pick(e, Int(node.part))
            }
            activate(e, inside(middle, of: e) ?? .zero, middle, 0, flipping: e.kind == .toggle ? e : nil)
        case .menu:
            guard node.allowed.contains(.menu), let owner = e.menuOwner, let menu = owner.style.onMenu,
                  let area = e.kind == .segments ? segmentFrames(of: e).dropFirst(Int(node.part)).first : CGRect(origin: .zero, size: owner.layerFrame.size) else { return }
            let middle = layer(e.kind == .segments ? e : owner).apply(CGPoint(x: area.midX, y: area.midY))
            showMenu(owner, menu, inside(middle, of: owner) ?? .zero, middle)
        case .increment, .decrement:
            let up = action == .increment
            if let adjust = s.onAccessibilityAdjust { return runtime.perform(action: adjust, on: e, arguments: [.bool(up)], directInput: true) }
            step(e, by: up ? 1 : -1)
        case .focus:
            if Field.takes(e) { focus(e) }
            if e.kind == .tokenField, let field = painter.field, field.element === e {
                field.token = nil
                reveal(field)
            }
        case .edit:
            if KeyEntry.holds(e) { return enter(e, KeyEntry.text("set", value.isFinite ? String(value) : text)) }
            if !Field.takes(e) { return value.isFinite ? step(e, to: value) : () }
            focus(e)
            if let field = painter.field, field.element === e {
                let input = value.isFinite ? String(value) : text
                edited(field) { $0.unmark(); $0.replace(0..<$0.length, with: e.kind == .searchField ? LoomSingleLine.flattened(input) : input) }
            }
        case .select:
            guard let (anchor, caret) = node.text?.spots(text), painter.field?.element !== e || painter.field?.edit.marked == nil else { return }
            focus(e)
            guard let field = painter.field, field.element === e else { return }
            field.place(field.whole(anchor))
            field.place(field.whole(caret), extending: true)
            refresh(field, notify: false)
            onFieldSync?(field, true)
        case .named:
            guard let command = node.actions.selection(at: value, matching: .init(for: e, moves: rowMoves(e), charts: chartSteps(e))) else { return }
            switch command {
            case let .move(offset): moveRow(of: e, by: offset)
            case let .swipe(id, action):
                guard let row = node.actions.row else { return }
                runtime.perform(action: action, on: row, arguments: [.string(id)], directInput: true)
            case let .named(named): runtime.perform(action: named.action, on: e, arguments: [.int(named.index)], directInput: true)
            case let .chart(step):
                if case let .series(series) = step { return legendTarget(e).toggle(index: series).map { showSeries($0, in: e) } ?? () }
                if let range = ChartPreview.of(e).state.take(step) { choose(range, in: e) }
            }
        case .reveal: break
        }
    }

    private func adjust(_ e: Element, _ index: Int, _ action: Access.Action, to value: Double) {
        guard LoomTimeValue(e.style.markers).fields.indices.contains(index) else { return }
        if action == .focus { return focus(e, field: index) }
        let entry = [painter.timeEntry, adjusted].compactMap { $0 }.first { $0.element === e } ?? TimeEntry(e, index: index, session: 0)
        adjusted = entry
        if let time = entry.adjust(index, action, to: value, busy: isBusy(e)) { change(e, time) }
    }

    func step(_ e: Element, by direction: Int) {
        if e.kind == .stepSlider { return chooseStep(Double(shownStep(e) + direction), in: e) }
        if e.kind == .slider, let next = LoomSliderStep.value(from: currentValue(e.style), by: direction, style: e.style) {
            change(e, .double(next))
        }
    }

    private func step(_ e: Element, to value: Double) {
        if e.kind == .stepSlider {
            chooseStep(value, in: e)
        } else if e.kind == .slider, let next = LoomSliderStep.value(to: value, from: currentValue(e.style), style: e.style) {
            change(e, .double(next))
        }
    }

    func reveal(_ e: Element, _ part: CGRect? = nil, pages: Bool = true, margin: CGFloat = 0) {
        var parent = e.parent
        while let scroll = parent {
            defer { parent = scroll.parent }
            guard scroll.kind.isScroll, pages || !scroll.isPager else { continue }
            finishOpening()
            land(scroll)
            guard let back = window(scroll).inverse else { continue }
            let frame = part.map(layer(e).then(back).bounds) ?? window(e).then(back).bounds(CGRect(origin: .zero, size: e.frame.size)), size = scroll.frame.size
            let top = max(0, scroll.contentInsetTop), bottom = size.height - max(0, scroll.contentInsetBottom)
            let room = top < bottom ? (top: top, bottom: bottom) : (top: 0, bottom: size.height)
            func step(_ low: CGFloat, _ high: CGFloat, _ from: CGFloat, _ to: CGFloat) -> CGFloat { low < from ? low - from - margin : high > to ? min(high - to + margin, low - from) : 0 }
            if scroll.kind == .hscroll {
                scroll.scrollOffset.x = max(0, min(scroll.contentSize.width - size.width, scroll.scrollOffset.x + step(frame.minX, frame.maxX, 0, size.width)))
            } else {
                scroll.settleScroll(at: max(0, min(scroll.maxScrollOffset, scroll.scrollOffset.y + step(frame.minY, frame.maxY, room.top, room.bottom))))
            }
        }
    }

    private func scrollForKeys() -> Element? {
        hit(runtime.root, pointer ?? CGPoint(x: size.width / 2, y: size.height / 2), { e, _ in e.kind == .scroll && e.maxScrollOffset > 0 })?.element
            ?? LoomFocusTraversal.firstScroll(in: runtime.root, isVisible: { !painter.look($0).hidden })
    }

    private func page(_ name: String, back: Bool, repeats: Bool) {
        guard let e = scrollForKeys(), let step = LoomFocusedControlKey.scrollStep(for: name, back: back, page: e.pageDistance, includesArrows: true) else { return }
        let end = min(max(0, (scrollActions.destination(of: e) ?? e.scrollOffset.y) + step), e.maxScrollOffset)
        if !repeats, name != "up", name != "down" {
            painter.scrolled = (e, clock.now)
            return scrollActions.glide(e, to: name == "home" ? .anchor("top", offset: 0) : name == "end" ? .anchor("bottom", offset: 0) : .offset(end))
        }
        apply(ScrollStep(to: end, of: e), to: e)
    }
}

extension Screen: LoomGestureHost {
    package var usesDirectInput: Bool { true }
    package var tracksPointer: Bool {
        get { painter.followsPointer }
        set { if newValue { painter.followsPointer = true } }
    }
    package func hit(_ e: Element, _ p: CGPoint, _ match: (Element) -> Bool) -> (Element, CGPoint)? { hit(p, match) }
    package func isInteractive(_ e: Element) -> Bool { Self.interactive(e) }
    package func isMirrored(_ e: Element) -> Bool { window(e).isMirrored }
    package func rect(of e: Element) -> CGRect { window(e).bounds(CGRect(origin: .zero, size: e.frame.size)) }
    package func pointInElement(_ p: CGPoint, of e: Element) -> CGPoint? { inside(p, of: e) }
    package func dragWillBegin() {
        cancelLongPress()
        if let reorder = painter.reorder, !reorder.drag.isActive {
            reorder.cancelHold?()
            painter.reorder = nil
        }
        painter.pressed = nil
        endPress()
    }
    package func dragDidEnd() { painter.followsPointer = false }
}

#if LOOM_PORTABLE
extension Screen: LoomSecretFieldHost {
    public func secretField(_ name: String) -> LoomSecretField {
        guard !name.isEmpty else { return LoomSecretField() }
        if let input = secretInputs[name] { return input.field }
        let field = LoomSecretField()
        bindSecretField(name, field)
        return field
    }

    public func bindSecretField(_ name: String, _ field: LoomSecretField) {
        guard !name.isEmpty, secretInputs[name]?.field !== field else { return }
        if let previous = secretInputs[name] { previous.field.detach(previous) }
        secretInputs[name] = DesktopSecretInput(screen: self, name: name, field: field)
        if shown && !drawing { syncInputs() }
    }

    public func search(in e: Element) -> LoomSurfaceSearch? {
        guard e.kind == .searchField else { return nil }
        let field = painter.field.flatMap { $0.element === e ? $0 : nil }
        return LoomSurfaceSearch(field?.edit.text ?? painter.texts.text(e), isOpen: field != nil || painter.texts.search(e) != nil, isResponder: field != nil)
    }

    public func setSearchText(_ text: String, in e: Element) {
        guard let current = search(in: e), current.text != text else { return }
        let field = painter.field.flatMap { $0.element === e ? $0 : nil } ?? Field(e, texts: painter.texts, session: 0, since: clock.now)
        edited(field) { $0.replace(0..<$0.length, with: text) }
        if painter.texts.search(e) != nil { painter.texts.keepSearch(field, in: runtime) }
    }

    public func closeSearch(in e: Element) {
        guard let current = search(in: e) else { return }
        setSearchText("", in: e)
        if current.isResponder { return focus(nil) }
        guard current.isOpen else { return }
        painter.texts.forgetSearch(e)
        reportFocus(e, focused: false, responder: false)
    }
}
#endif
