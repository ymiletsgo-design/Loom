import CLoomBridge
import CLoomHost
import Foundation
import LoomBridge
import LoomCore
import LoomGeometry
@_spi(LoomDesktop) import LoomUI

final class RustHostedPage: ElementBodies, HostTextCache {
    private struct Appearance: Equatable { let theme: Int, isDark: Bool, locale: String }
    struct Surface: Equatable {
        var size: CGSize; let scale: Double; var flags: Int; let resources: Int, below: CGFloat, fields: [Value], indicator: Value?, spoken: String?
        func values(_ now: Double, _ names: Value? = nil) -> [Value] {
            let grid = RenderWindows.current.grid(density: scale)
            let extra = below > 0 ? [names ?? .null, indicator ?? .null, .double(Double(below))] : indicator.map { [names ?? .null, $0] } ?? names.map { [$0] } ?? []
            return [.double(Double(size.width)), .double(Double(size.height)), .double(now), .double(Double(grid.factor)), .double(Double(grid.backing)), .int(flags), .null, .int(resources)] + fields + extra
        }
    }
    struct RowRules: Equatable { var fades = false, suppressesMotion = false, isRigid = false, backdrop: String? }
    private var currentSurface: Surface? {
        guard var next = surface, let size = (runtime.delegate as? Screen)?.shownSize else { return surface }
        next.size = size
        return next
    }
    private(set) var now = 0.0, hasRow = false, hasTab = false
    private(set) var hasLiftedRow = false
    private var rowEditor: UInt32?
    private var holdsTab = false { didSet { if holdsTab != oldValue { RenderWindows.current.show(cursor: holdsTab ? UInt32(LOOM_CURSOR_CLOSED_HAND) : .max, held: true) } } }
    private let swipes: RowSwipes
    private(set) var usesSwipes = false, hasSwipeNews = false
    var rowRules = RowRules() { didSet { if rowRules != oldValue { sendRowRules() } } }

    private let clock: Clock
    private let runtime: LoomRustSession
    fileprivate let generation: UInt64?
    private var session: LoomRustSession? { appearance != nil && generation == runtime.handle?.id ? runtime : nil }
    private var appearance: Appearance?, colors = Value.null, wallpaper: (mode: LoomWallpaperMode?, phase: Int) = (nil, 0)
    private var sentTextVersion: UInt64?
    private let retiredLock = NSLock()
    private var retiredHostTexts: [String] = []
    private(set) var needsHostTexts = false
    private var page: LoomBridgeObject? { session?.handle }
    func focusTakes(_ name: String) -> Bool? { page?.focusTakes(name) }
    private(set) var keyTarget: Element?
    func followKeys() { keyTarget = target([.string("keyboardFocus")]) }
    private(set) var frameRevision: UInt64?
    var spelling: (frame: UInt64?, revision: Int?, session: UInt32?)?
    var guessing: (() -> Void)?
    var isAwake = true, framesCurrent = false
    var pinScroll: (UInt64, CGPoint)?
    private var skipsEntrances = false
    private var concealed: [ElementLink] = [], flown: Flights.Mark?, concealsAgain = false, holds: [(element: ElementLink?, at: Double)] = []
    private(set) var airborne: [UInt64] = [], held: [UInt64] = []
    private var hostPress: ElementLink?
    private(set) var holdsPagerChain = false
    private var heldPagers: [ObjectIdentifier: Bool] = [:], pagerStepped = false
    final class RowGhost {
        fileprivate let id: Int
        fileprivate weak var page: RustHostedPage?
        fileprivate init(_ id: Int, _ page: RustHostedPage) { (self.id, self.page) = (id, page) }
        deinit { page?.drop([id]) }
    }
    private var slides: [(row: ElementLink, move: [Value])] = [], ghosts: [AnyHashable: (row: Int, until: Double)] = [:], slotsMoved = false, drafts: [Value] = [], followed: Double??, mountsRead: UInt64?
    private(set) var isMoving = false, clearsTokens = false, deadline = Double.infinity
    private(set) var listsMoved = false, scrollGeneration = 0, scrolls: [LoomRustScroll] = [], surface: Surface?
    private var marked: (way: [Value]?, others: Int?) = (nil, nil), markedText: HostedText?, rowCounts: [ObjectIdentifier: Int] = [:]
    private(set) var raisedScrolls: [Int] = []
    private(set) var scrolling = false
    var holdsLists: Bool { (hasRow || !isAwake) && !scrolls.isEmpty }
    var isPulled: Bool { scrolls.contains { $0.isPulled } }
    var scrollOffset: CGPoint? { scrolls.first?.offset }

    var handle: UInt64? { page?.id }

    func takesDrops() -> Bool { observe([.string("takesDrops")])?.firstFlag == true }

    func drop(_ contents: LoomDropContents, phase: String, at point: CGPoint) -> Bool {
        guard let session, settle() else { return false }
        let taken = session.drop(contents, phase: phase, at: point)
        _ = readMotion()
        return taken
    }

    init(_ screen: Screen) {
        (runtime, clock, swipes) = (screen.runtime, screen.clock, screen.painter.swipes)
        generation = runtime.handle?.id
        hasSwipeNews = swipes.tracks || !swipes.isEmpty
        swipes.page = self
    }

    func closeRows() -> Bool {
        guard usesSwipes, let session, session.handle === page else { return false }
        var closed = false
        _ = session.accept([.string("closeRows"), .double(clock.now), .bool((session.delegate as? Screen)?.reducesMotion != true), .bool(false)], reply: { closed = $0.byte() == 1 })
        if closed {
            (surface, hasSwipeNews) = (nil, true)
            followSwipes()
            requestHostFrame(195)
        }
        return closed
    }

    deinit {
        if holdsTab { RenderWindows.current.show(cursor: .max, held: true) }
        session?.stopPageRows()
    }

    func remove(_ id: String, through generation: UInt64) {
        retiredLock.withLock { if !retiredHostTexts.contains(id) { retiredHostTexts.append(id) } }
    }

    func update(palette: Palette, theme: Int, type: Typesetter, names: (version: UInt64, list: Value)?, hostText: (String) -> HostedText?, size: CGSize, scale: Double, time: Double, flags: Int, insets: (top: CGFloat, bottom: CGFloat)?, pause: Value = .null) -> Bool {
        let forward = time >= now
        now = time
        guard let handle = runtime.handle, handle.id == generation else { return false }
        let screen = runtime.delegate as? Screen
        let refreshPins = screen?.painter.rowPins?.beginFrame() == true
        let next = Appearance(theme: theme, isDark: palette.isDark, locale: runtime.environment?.localized("Language.Name") ?? "")
        let opens = next != appearance, spoken = screen?.hostingView?.accessibilityRowID
        if spoken != surface?.spoken || opens && spoken != nil,
           runtime.handle?.observe([.string("keepSpokenRow"), .string(spoken ?? "")]) == nil { return false }
        let namesToSend = opens || names?.version != sentTextVersion ? names?.list : nil
        sentTextVersion = names?.version
        let fields = Value.list([.double(Double(type.textFieldInset)), .bool(type.alignsTextFieldsByWritingDirection), .bool(type.secrets.isEmpty)])
        let nextSurface = Surface(size: size, scale: scale, flags: flags, resources: runtime.layoutRevision &+ type.imageRevision, below: screen?.painter.below ?? 0, fields: [
            insets.map { .double(Double($0.top)) } ?? .null, insets.map { .double(Double($0.bottom)) } ?? .null, .list([]), fields, pause
        ], indicator: LoomScrollIndicator.pageStyle(dark: palette.isDark), spoken: spoken)
        guard runtime.leasePageRows() else { return false }
        if opens {
            let glass = ["glassBase": nil, "glassBaseLight": "light", "glassBaseDark": "dark"].compactMapValues { palette.baseGlassTint($0) }
            (colors, wallpaper) = (.record(palette.colors.merging(glass) { $1 }.mapValues { ink in .list([ink.r, ink.g, ink.b, ink.a].map { .double(min(1, max(0, $0))) }) }), (nil, 0))
            if appearance != nil {
                guard step(nextSurface, [], [], namesToSend, theme: (colors, .null)) else { return false }
                appearance = next
            } else {
                usesSwipes = runtime.document.uses(.reveal, .onSwipe)
                if let painter = screen?.painter, !painter.reusesChildren || !painter.reusesRows {
                    _ = handle.observe([.string("listChildren"), .bool(painter.reusesChildren), .bool(painter.reusesRows)])
                }
                guard render(nextSurface.values(now, namesToSend), [], theme: (colors, .null)), runtime.handle?.id == generation else { return false }
                (appearance, surface) = (next, nextSurface)
                if rowRules != RowRules() { sendRowRules() }
                guard readMotion(), settle(restoring: true) else { return false }
            }
            return giveHostTexts(hostText) && hang(palette)
        }
        let dropped = retiredLock.withLock { let list = retiredHostTexts; retiredHostTexts.removeAll(); return list }
        if !dropped.isEmpty {
            guard observe([.string("dropHostTexts"), .list(dropped.map(Value.string))]) != nil else { return false }
            needsHostTexts = true
        }
        guard settle(nextSurface), hang(palette) else { return false }
        if forward, namesToSend == nil, !runtime.dirty, nextSurface == surface, !isMoving, !needsHostTexts, deadline > time, screen?.bar.held == nil, !refreshPins { return true }
        return giveHostTexts(hostText, names: namesToSend, stepping: true) && step(nextSurface, [], []) && giveHostTexts(hostText) && hang(palette)
    }

    func giveHostTexts(_ fetch: (String) -> HostedText?, names: Value? = nil, stepping: Bool = false) -> Bool {
        for _ in 0 ..< (stepping ? 1 : 8) where needsHostTexts || names != nil {
            guard var reader = observe([.string("neededHostTexts")] + (names.map { [$0] } ?? [])),
                  let batch: [Value] = reader.items(minimum: 12, { input in
                      guard let name = input.text(), let raw = input.integer(8) else { return nil }
                      return fetch(name)?.rustPacket(id: name, generation: Int64(bitPattern: raw)) ?? .list([.string(name), .int(Int(truncatingIfNeeded: raw)), .int(2)])
                  }), reader.isAtEnd else { return false }
            if batch.isEmpty { needsHostTexts = false; return true }
            guard observe([.string("hostTextLayouts"), .list(batch)]) != nil, stepping || tick() else { return false }
        }
        return true
    }

    private func hang(_ palette: Palette) -> Bool {
        guard let surface, runtime.document.uses(.gradient), observe([.string("needsWallpaper")])?.firstFlag == true, palette.wallpaper() != wallpaper else { return true }
        wallpaper = palette.wallpaper()
        return step(surface, [], [], theme: (colors, LoomWallpaperMode.packet(wallpaper)))
    }

    typealias PresentedArt = (name: String, place: Affine, size: CGSize, opacity: Double, projected: Bool)
    func presentedArt() -> [PresentedArt]? {
        guard var reply = observe([.string("presentedArt")]) else { return nil }
        var result: [PresentedArt] = []
        while !reply.isAtEnd {
            guard let name = reply.text(), let a = reply.double(), let b = reply.double(), let c = reply.double(), let d = reply.double(),
                  let x = reply.double(), let y = reply.double(), let size = reply.size(), let opacity = reply.double(), let projected = reply.byte() else { return nil }
            result.append((name, Affine(a: a, b: b, c: c, d: d, tx: x, ty: y), size, opacity, projected != 0))
        }
        return result
    }

    struct Presentation {
        let frame: CGRect, opacity: Double, x: Double, y: Double, fill: Ink, covers: Bool, moves: Bool, sx: Double, border: Double, radii: Radii
        let side: Double?, trim: Double?, maskWidth: Double?, blur: Double?, radius: Double?, shadow: Float?, shadowX: Double?
        let reveal: Double?, letters: Double?, maskEnd: Double?, path: [Double]?, mask: [Double]?
    }

    func presentation(_ id: String, letters: Int = 0) -> Presentation? {
        guard var data = observe([.string("presentation"), .string(id), .int(letters)]), let frame = data.rect(), let opacity = data.double(),
              let x = data.double(), let y = data.double(), let r = data.double(), let g = data.double(), let b = data.double(), let a = data.double(),
              let covers = data.byte(), let moves = data.byte(), let sx = data.double(), let border = data.double(),
              let tl = data.double(), let tr = data.double(), let br = data.double(), let bl = data.double(), let smooth = data.byte() else { return nil }
        var radii = Radii(tl, isSmooth: smooth != 0)
        (radii.tr, radii.br, radii.bl) = (tr, br, bl)
        func field() -> Double? { data.byte() == 1 ? data.double() : nil }
        func path() -> [Double]? {
            guard let count = data.count(), count > 0 else { return nil }
            return (0..<count).compactMap { _ in data.double() }
        }
        return Presentation(frame: frame, opacity: opacity, x: x, y: y, fill: Ink(r, g, b, a), covers: covers != 0, moves: moves != 0, sx: sx, border: border, radii: radii,
                            side: field(), trim: field(), maskWidth: field(), blur: field(), radius: field(), shadow: field().map(Float.init), shadowX: field(),
                            reveal: field(), letters: field(), maskEnd: field(), path: path(), mask: path())
    }

    var nextWake: Double? { nextWake(includingParts: false) }
    func nextWake(includingParts: Bool) -> Double? {
        var reply = observe([.string(includingParts ? "nextWake" : "frameWake"), .double(now)])
        return reply?.double()
    }

    var hasLeavingViews: Bool { observe([.string("leaving")])?.firstFlag == true }

    func advanceSlots(at time: Double) -> Bool {
        defer { slotsMoved = false }
        if let screen = runtime.delegate as? Screen, screen.painter.scrollPaths != nil, !followPage(screen) { return false }
        guard let surface = currentSurface, session?.dirty == true || isMoving else {
            var reply = observe([.string("slotsRevision")])
            let last = mountsRead
            mountsRead = reply?.integer(8)
            return slotsMoved || mountsRead != last
        }
        now = time
        return settle(surface) && step(surface, [], [])
    }

    fileprivate func giveGradientSpaces(stepping: Bool = false) -> Bool {
        guard let spaces = (runtime.delegate as? Screen)?.hostingView?.gradientSpaces, let session,
              spaces.revision != (session.gradientSpaces?.revision ?? (0, 0)) else { return true }
        let names = spaces.registrations.map { space in
            Value.list([.string(space.name), .double(Double(space.offset)), .int(space.generation)])
        }
        guard observe([.string("gradientSpaces"), .int(spaces.revision.version), .list(names)]) != nil else { return false }
        session.gradientSpaces = (spaces.revision, { [weak spaces] in spaces?.color(in: $0) })
        return stepping || tick()
    }

    func follow() {
        runtime.deferFlushForRust()
        if let surface = currentSurface { _ = step(surface, [], []) }
    }

    private func step(_ next: Surface, _ events: [[Value]], _ scrolls: [Value], _ names: Value? = nil, theme: (Value, Value)? = nil) -> Bool {
        guard let session, giveGradientSpaces(stepping: true) else { return false }
        if skipsEntrances, !events.isEmpty || session.dirty { skipsEntrances = false; _ = observe([.string("skipEntrances")]) }
        if let painter = (runtime.delegate as? Screen)?.painter, painter.followsPointer {
            painter.followsPointer = false
            _ = observe([.string("followPointer")])
        }
        (surface, concealsAgain) = (next, true)
        guard events.allSatisfy({ session.deliver($0) != nil }) else { return false }
        guard render(next.values(now, names), scrolls, theme: theme) else { return false }
        if keyTarget != nil { followKeys() }
        return readMotion()
    }

    func hearMedia() -> Bool {
        guard let surface = currentSurface, giveGradientSpaces(stepping: true) else { return false }
        var heard = false
        return session?.deliver([.int(14)], reply: { heard = $0.byte() == 1 }) != nil && heard && step(surface, [], [])
    }

    private var editChoice: PageMenu.Choice?

    func takeEditChoice() -> PageMenu.Choice? {
        defer { editChoice = nil }
        return editChoice
    }

    func send(_ events: [[Value]], at p: CGPoint, modifiers: UInt32, editor: Value? = nil, activation: ((Element) -> Void)? = nil) -> [UInt8]? {
        guard ready(for: events.first?.first?.asInt), let page, let surface = currentSurface else { return nil }
        let report = events.first?.first?.asInt.map { (0...7).contains($0) || (11...19).contains($0) && $0 != 17 || $0 == 21 } == true
        let at: [Value] = [.double(Double(p.x)), .double(Double(p.y)), .int(Int(modifiers))] + (report ? [.bool(true)] + (editor.map { [$0] } ?? []) : [])
        let packet = LoomRustPacket(.list([.list(surface.values(now)), .list([]), .list(at), .list(events.map { .list($0) })])).bytes
        guard var data = try? page.use({ loom_page_input($0, packet, packet.count) }).bytes() else { return nil }
        editChoice = PageMenu.Choice.take(from: &data)
        if events.first?.first == .int(11), data.count > 5, data[4] & 2 != 0 {
            var copy = LoomRustReader(data, start: 5)
            if let text = copy.text() { _ = Screen.copyVisible(text) }
        }
        if let activation, let kind = events.first?.first?.asInt, [0, 1, 4].contains(kind), let e = target([.string("activation")]) { activation(e) }
        guard !report || session?.acceptInput(&data, events: events) == true else { return nil }
        if let kind = events.first?.first?.asInt, kind == 5 || kind == 26 || keyTarget != nil && [0, 4].contains(kind) { followKeys() }
        if events.first?.first == .int(0) { hasLiftedRow = false }
        _ = readMotion(hover: events.first?.first == .int(2) && session?.dirty == false && !runtime.hasPendingChanges)
        return data
    }

    @discardableResult
    func ready(for kind: Int?) -> Bool {
        guard settle(), var surface = currentSurface else { return false }
        guard kind == 0, runtime.document.meta["tabGroup"] != nil, (GlassSetting.active == .gpui && TabGroup.lensEnabled()) != (surface.flags & 2048 == 0) else { return true }
        surface.flags ^= 2048
        return step(surface, [], [])
    }

    typealias Position = (element: Element, place: LoomRustScroll, lists: [Element])

    func places(_ runtime: LoomRustSession) -> [Position] {
        scrolls.compactMap { scroll in
            guard let element = runtime.projectedElement(instance: scroll.identity) else { return nil }
            scroll.applyStyle(to: element, in: runtime)
            let lists = scroll.row.map { row in runtime.lazyForEaches.filter { $0.node == row.node && $0.verticalListPlace?.scroll === element } } ?? []
            return (element, scroll, lists)
        }
    }

    // Chat reads the resting and displayed positions together, sometimes between wheel events.
    private var lastScroll: (link: ElementLink, model: CGPoint, offsets: (shown: CGPoint, goal: CGFloat?))?

    func scrollOffsets(of element: Element) -> (shown: CGPoint, goal: CGFloat?)? {
        guard element.kind.isScroll || element.kind == .tokenField, let runtime = session,
              LoomLazyAnchor.isAttached(element, in: runtime) else { return nil }
        if let lastScroll, lastScroll.link.element === element, lastScroll.model == element.scrollOffset { return lastScroll.offsets }
        let owner = element.scrollInstance.map { Value.int(Int(truncatingIfNeeded: $0)) } ?? path(element).map(Value.list)
        guard let owner, var reply = observe([.string("scrollOffsets"), owner]), let x = reply.double(), let y = reply.double() else { return nil }
        let offsets = (shown: CGPoint(x: x, y: y), goal: reply.double().map { CGFloat($0) })
        lastScroll = (element.link, element.scrollOffset, offsets)
        return offsets
    }

    private func ask(_ request: [Value]) -> [Value]? { var reader = observe(request); return reader?.values() }

    func handles(_ elements: [Element]) -> [(id: Int, index: Int, element: Element)] { runtime.handles(elements, observe: observe) }

    func target(_ query: [Value]) -> Element? {
        guard var r = observe(query), let id = r.integer(8), let node = r.count() else { return nil }
        return element(Int(truncatingIfNeeded: id), Int32(truncatingIfNeeded: node))
    }

    func element(_ id: Int, _ node: Int32) -> Element? {
        guard let element = session?.projectedElement(instance: UInt64(truncatingIfNeeded: id)), element.node == node else { return nil }
        return element
    }

    func takeCalls(_ name: String) -> [Element] {
        clearsTokens = clearsTokens && name != "cleared"
        return (ask([.string(name)]) ?? []).compactMap { call in
            guard let items = call.asList, items.count == 3, let id = items[0].asInt, let node = items[1].asInt else { return nil }
            return element(id, Int32(truncatingIfNeeded: node))
        }
    }

    func liesOnOpenRow(_ p: CGPoint) -> Bool {
        var reply = observe([.string("onOpenRow"), .double(p.x), .double(p.y), .null, .double(0)])
        return reply?.byte() == 1
    }

    func followSwipes() {
        guard hasSwipeNews, let (rows, held) = ask([.string("swipes")]).flatMap(LoomRustSwipe.read) else { return }
        hasSwipeNews = false
        if let icons = swipes.take(rows, held: held) { _ = session?.accept([.string("rowIcons"), .list(icons)]) }
    }

    func wake(_ layout: () -> Void) {
        defer { followSwipes() }
        (lastScroll, listsMoved) = (nil, false)
        runtime.restoreDeferredFlush()
        let needsPlaces = holdsLists
        isAwake = true
        guard let runtime = session else { return layout() }
        if needsPlaces, let view = (runtime.delegate as? Screen)?.hostingView, view.followsScroll {
            for (element, _, _) in places(runtime) { view.preservePendingScroll(element) }
        }
        if !needsPlaces || runtime.hasPendingChanges && runtime.dirty { layout() }
        else if !framesCurrent {
            framesCurrent = runtime.adoptFrames(runtime)
            if !framesCurrent { layout() }
        }
        rowCounts.removeAll(keepingCapacity: true)
        for (element, place, lists) in places(runtime) {
            rowCounts[ObjectIdentifier(element)] = lists.first?.rowCount ?? 0
            guard needsPlaces else { continue }
            element.rendered = true
            element.elasticOffsets = element.kind == .scroll ? place.pulledVertically : element.overscroll != 0
            if element.kind == .hscroll { _ = element.takeRevealAnimation() }
        }
    }

    func settle(_ next: Surface? = nil, restoring: Bool = false, positions: [Position]? = nil) -> Bool {
        if next == nil { now = (runtime.delegate as? Screen)?.drawing == true ? clock.advanced : clock.now }
        if let (id, old) = pinScroll, let scroll = scrolls.first(where: { $0.identity == id }),
           let element = runtime.projectedElement(instance: id), element.scrollOffset != old, element.scrollOffset != scroll.offset {
            (isAwake, element.rendered) = (true, true)
        }
        pinScroll = nil
        guard isAwake else { return true }
        defer { isAwake = false; rowCounts.removeAll(keepingCapacity: true) }
        guard let surface = next ?? currentSurface, !scrolls.isEmpty else { return true }
        let requests = holdsLists ? [] : (positions ?? places(runtime)).compactMap { element, place, lists -> Value? in
            let count = lists.first?.rowCount ?? 0
            guard !turnsItself(element), rowCounts[ObjectIdentifier(element)] ?? count == count,
                  let request = place.request(for: element, rows: lists.count == 1 ? lists[0] : nil) else { return nil }
            if element.kind != .scroll, place.offset != element.scrollOffset, scrollOffsets(of: element)?.shown == element.scrollOffset { return nil }
            (runtime.delegate as? Screen)?.hostingView?.preservePendingScroll(element)
            return request
        }
        if requests.isEmpty { return true }
        if restoring || (runtime.delegate as? Screen)?.painter.scrolled == nil { _ = observe([.string("restoreScroll")]) }
        return step(surface, [], requests)
    }

    private func sendRowRules() {
        _ = session?.request([.string("rowMoves"), .int((rowRules.fades ? 1 : 0) | (rowRules.suppressesMotion ? 2 : 0) | (rowRules.isRigid ? 4 : 0)), rowRules.backdrop.map { .string($0) } ?? .null])
        if rowRules.fades { _ = tick() }
    }

    private func render(_ settings: [Value], _ scrolls: [Value], theme: (Value, Value)?) -> Bool {
        func draw(_ layers: LoomPinLayers?) -> Bool { runtime.render(settings, scrolls, theme: theme, pins: layers) }
        guard let pins = (runtime.delegate as? Screen)?.painter.rowPins else { return draw(nil) }
        return pins.render(runtime, draw)
    }

    private func path(_ element: Element) -> [Value]? { var known: [ObjectIdentifier: [Value]] = [:]; return runtime.pagePath(to: element, &known) }

    func mark(_ selection: TextSelection?, _ ink: (Element) -> Ink, _ hosted: (Element) -> HostedText? = { _ in nil }) -> Bool {
        var text: HostedText?, range = 0..<0
        let next: [Value]? = selection.flatMap { selection in
            guard !selection.isEmpty, let e = selection.element, let way = path(e) else { return nil }
            (text, range) = (hosted(e), selection.range)
            return [.list(way), .int(range.lowerBound), .int(range.upperBound), .int(Int(ink(e).packed))]
        }
        guard next != marked.way || selection?.others != marked.others || text !== markedText else { return true }
        let boxes: [Value] = (text.map { $0.frames($0.text.units(range)) } ?? []).map { .list([.double(Double($0.minX)), .double(Double($0.minY)), .double(Double($0.width)), .double(Double($0.height))]) }
        guard observe([.string("markText")] + (next ?? []) + (boxes.isEmpty ? [] : [.list(boxes)])) != nil else { return false }
        (marked, markedText) = ((next, selection?.others), text)
        return tick()
    }

    private func letters(of hosted: HostedText) -> Value {
        let text = hosted.text, whole = text.indices.map { NSRange($0...$0, in: text) }
        return .list([.string(text), .list(hosted.shapedLines.map { line, at in
            let range = line.characterRange, inside = whole.filter { NSIntersectionRange($0, range) == $0 }
            let spots = zip(inside, LoomShapedLine.spots(inside.map { (line, $0, true) })).compactMap { letter, spot in
                spot.ink.map { ink -> Value in
                    .list([.int(letter.location), .int(NSMaxRange(letter)), .double(Double(at.x + ink.minX)), .double(Double(at.x + ink.maxX)), .bool(spot.start.primary * 2 > ink.minX + ink.maxX)])
                }
            }
            return .list([.int(range.location), .int(NSMaxRange(range)), .double(Double(at.y)), .double(Double(line.metrics.ascent)), .double(Double(line.metrics.descent)), .list(spots)])
        })])
    }

    func select(_ e: Element, at p: CGPoint, _ mode: Int, _ range: Range<Int>? = nil, on page: CGPoint? = nil) -> (text: TextSelection, isCovered: Bool)? {
        let hosted = (runtime.delegate as? Screen)?.type.hosted(e), origin = hosted?.origin(in: e) ?? .zero
        let ask: [Value] = [.int(mode), .double(Double(p.x - origin.x)), .double(Double(p.y - origin.y)),
                            range.map { .list([.int($0.lowerBound), .int($0.upperBound)]) } ?? .null, hosted.flatMap { mode == TextSelection.drag ? nil : letters(of: $0) } ?? .null]
        return selection(e, ask + (page.map { [.double(Double($0.x)), .double(Double($0.y))] } ?? []))
    }

    func isSelected(_ e: Element, at p: CGPoint) -> Bool {
        let origin = (runtime.delegate as? Screen)?.type.hosted(e)?.origin(in: e) ?? .zero
        return selection(e, [.double(Double(p.x - origin.x)), .double(Double(p.y - origin.y))]) != nil
    }

    func text(_ e: Element, at p: CGPoint = .zero) -> PointedText? {
        if let hosted = (runtime.delegate as? Screen)?.type.hosted(e) { return hosted.text(at: p, in: e) }
        guard let way = path(e), var reply = observe([.string("textAt"), .list(way), .double(Double(p.x)), .double(Double(p.y))]),
              let text = reply.text(), let facts = reply.byte() else { return nil }
        var found = PointedText(text: text, isOnLetters: facts & 1 != 0, isInside: facts & 2 != 0, isConcealed: facts & 4 != 0, hasLinks: facts & 8 != 0, touchesSpoiler: facts & 16 != 0)
        if let target = reply.text(), let header = reply.text(), let start = reply.count(), let end = reply.count(), let frame = reply.rect() {
            found.link = (target, start < end ? nil : header, start < end ? start..<end : nil, frame)
        }
        return found
    }

    func textStyles(_ e: Element) -> (text: String, faces: [(range: Range<Int>, face: Face, flags: UInt64)], links: [(range: Range<Int>, target: String)])? {
        guard let way = path(e), var reply = observe([.string("textStyles"), .list(way)]), let text = reply.text(),
              let faces = reply.items({ item in item.offsets().flatMap { range in item.face().flatMap { face in
                  item.integer(4).map { (range, Face(family: face.family, size: face.size, weight: face.weight, tabular: $0 & 8 != 0), $0) }
              } } }),
              let links = reply.items({ item in item.offsets().flatMap { range in item.text().map { (range, $0) } } }) else { return nil }
        return (text, faces, links)
    }

    func ruler(_ e: Element, _ width: CGFloat?) -> (face: Face, width: CGFloat, lines: Int)? {
        guard let way = path(e), var reply = observe([.string("textRuler"), .list(way), width.map { .double(Double($0)) } ?? .null]),
              let face = reply.face(), let full = reply.double(), let lines = reply.count() else { return nil }
        return (face, CGFloat(full), lines)
    }

    var selectedText: String? { var reply = observe([.string("selectionCopy")]); return reply?.text() }

    func selection(_ e: Element, _ ask: [Value] = []) -> (text: TextSelection, isCovered: Bool)? {
        guard let way = path(e), var reply = observe([.string("markText"), .list(way), .list(ask)]),
              let covered = reply.byte(), let start = reply.count(), let end = reply.count(), let shown = reply.text(), let others = reply.count() else { return nil }
        return (TextSelection(element: e, text: shown, range: start..<end, others: others), covered == 1)
    }

    func focus(_ element: Element?) {
        let way = element.flatMap(path)
        guard element == nil || way != nil else { return }
        _ = send([[.int(26), way.map(Value.list) ?? .null]], at: .zero, modifiers: 0)
    }

    func movingParts(_ parts: [Element]) -> Set<ObjectIdentifier> {
        var known: [ObjectIdentifier: [Value]] = [:]
        let asked = parts.compactMap { part in runtime.pagePath(to: part, &known).map { (ObjectIdentifier(part), Value.list($0)) } }
        guard !asked.isEmpty, var reply = observe([.string("movingParts"), .list(asked.map { $0.1 })]) else { return [] }
        var moving = Set<ObjectIdentifier>()
        for (id, _) in asked where reply.byte() == 1 { moving.insert(id) }
        return moving
    }

    func slide(_ row: Element, by offset: CGPoint?, fades: Bool, from height: CGFloat?, duration: Double, curve: String, at start: Double) {
        let offset = offset.map { Value.list([.double(Double($0.x)), .double(Double($0.y))]) } ?? .null
        slides.append((row.link, [offset, .int(fades ? 1 : 0), height.map { .double(Double($0)) } ?? .null, .double(start), .double(duration), .string(curve)]))
    }

    func followPage(_ screen: Screen) -> Bool {
        let paths = screen.scrollPathPage() === screen ? nil : screen.painter.scrollPaths
        paths?.follow(screen)
        let offset = paths.map(\.offset)
        guard offset != followed else { return true }
        (followed, slotsMoved) = (offset, true)
        return observe([.string("scrollPathPage")] + (offset.map { [$0.map(Value.double) ?? .null] } ?? [])) != nil && tick()
    }

    func startSlides() -> Bool {
        guard !slides.isEmpty else { return true }
        var known: [ObjectIdentifier: [Value]] = [:]
        let new = slides.compactMap { slide in slide.row.element.flatMap { runtime.pagePath(to: $0, &known) }.map { Value.list([.list($0)] + slide.move) } }
        slides = []
        return new.isEmpty || observe([.string("slideRows"), .list(new)]) != nil && tick()
    }

    func giveDrafts(of screen: Screen) -> Bool {
        let new = screen.painter.texts.drafts(in: screen)
        guard new != drafts else { return true }
        drafts = new
        return observe([.string("drafts"), .list(new)]) != nil && tick()
    }

    func giveRaised(of screen: Screen) -> Bool {
        let painter = screen.painter
        let planes = painter.scrollPlanes.compactMap { plane -> (id: Int, kind: Int)? in
            if case let .over(id) = plane { return (id, 1) }
            return plane.host.map { ($0, 0) }
        }.sorted { $0 < $1 }
        let presented = handles(painter.presentedElements?() ?? []).map { Value.int($0.id) }
        guard !planes.isEmpty || !presented.isEmpty || !raisedScrolls.isEmpty else { return true }
        raisedScrolls = planes.map(\.id) + (presented.isEmpty ? [] : [-1])
        var reply = observe([.string("raiseInScrolls"), .list(planes.flatMap { [.int($0.kind), .int($0.id)] }), .list(presented)])
        guard let changed = reply?.byte() else { return false }
        return changed == 0 || tick()
    }

    func skipNextEntrances() { skipsEntrances = true }

    func placement(of element: Element) -> BodyPlacement? {
        guard element.style.hasBody, let way = path(element), var r = observe([.string("bodyPose"), .list(way)]),
              let x = r.double(), let y = r.double(), let cos = r.double(), let sin = r.double() else { return nil }
        return BodyPlacement(shift: CGPoint(x: x, y: y), cos: cos, sin: sin)
    }
    func camera(of container: Element) -> Affine? {
        guard container.style.hasPhysics, let way = path(container), var r = observe([.string("bodyCamera"), .list(way)]),
              let x = r.double(), let y = r.double(), let zoom = r.double() else { return nil }
        return Affine(a: zoom, d: zoom, tx: x, ty: y)
    }

    func physicsPointer(_ phase: Int, _ p: CGPoint) -> Bool {
        guard var r = observe([.string("physicsPointer"), .int(phase), .double(p.x), .double(p.y)]), !r.isAtEnd else { return false }
        while let event = r.text(), let args = r.values() {
            if !event.isEmpty { _ = runtime.handle(event, args) }
        }
        isMoving = true
        return true
    }

    func shownOpacity(of e: Element, indicator: Bool = false) -> Double? {
        var answer = path(e).flatMap { observe([.string(indicator ? "shownIndicator" : "shownOpacity"), .list($0)]) }
        return answer?.double()
    }

    func shownShaderFrames(of e: Element) -> Int {
        var answer = path(e).flatMap { observe([.string("shownShaderFrames"), .list($0)]) }
        return Int(clamping: answer?.integer(8) ?? 0)
    }

    func segmentFrames(of e: Element) -> [CGRect] {
        guard let path = path(e), var reply = observe([.string("segmentSlots"), .list(path)]) else { return [] }
        return reply.items(minimum: 32) { $0.rect() } ?? []
    }

    func secretText(_ name: String) -> String? {
        var reply = observe([.string("secretField"), .string(name)])
        return reply?.text()
    }

    func writeSecret(_ text: String, to name: String) {
        if observe([.string("secretField"), .string(name), .string(text)])?.firstFlag == true { _ = tick() }
    }

    func tokenRect(_ e: Element, token id: Int64) -> CGRect? {
        guard let path = path(e), let id = Int(exactly: id) else { return nil }
        var reply = observe([.string("tokenRect"), .list(path), .int(id)])
        return reply?.rect()
    }

    func hold(_ element: Element, pressed: Bool) -> Bool {
        guard pressed || hostPress?.element === element else { return false }
        hostPress = pressed ? element.link : nil
        holds.append((hostPress, clock.now))
        return true
    }

    func giveHolds() -> Bool {
        guard !holds.isEmpty else { return true }
        var known: [ObjectIdentifier: [Value]] = [:]
        let asked = holds; holds = []
        for hold in asked {
            let way = hold.element?.element.flatMap { self.runtime.pagePath(to: $0, &known) }
            guard observe([.string("hold"), way.map { .list($0) } ?? .null, .double(hold.at)]) != nil else { return false }
        }
        return tick()
    }

    func conceal(in screen: Screen, flights: Flights?, onLaunch: Bool = false) -> Bool {
        let elements = screen.painter.concealedElements, mark = page.flatMap { flights?.mark(of: screen, $0.id) }
        guard mark != flown || mark != nil && flights?.fades == true || concealsAgain && (mark != nil || !elements.isEmpty) || !concealed.elementsEqual(elements, by: { $0.element === $1 }) else { return true }
        var known: [ObjectIdentifier: [Value]] = [:]
        let paths = elements.compactMap { runtime.pagePath(to: $0, &known).map(Value.list) }
        guard var answer = observe([.string("conceal"), .list(paths)] + (mark.flatMap { flights?.placing($0, at: screen.clock.advanced) } ?? [.list([])])), let changes = answer.byte() else { return false }
        (concealed, flown, concealsAgain) = (elements.map(\.link), mark, false)
        airborne = answer.items(minimum: 8) { $0.integer(8) } ?? []
        held = answer.items(minimum: 8) { $0.integer(8) } ?? []
        if onLaunch && changes != 0 { session?.dirty = true; return true }
        return changes == 0 || tick()
    }

    func followHost(_ screen: Screen) -> Bool {
        skipsEntrances = false
        guard !screen.focusPulses.isEmpty else { return true }
        let pulses = screen.focusPulses
        screen.focusPulses = []
        let signs = pulses.compactMap { pulse in pulse.target.element.map { Value.list([.int(0), .string($0.style.id), .double(pulse.start)]) } }
        if tick(signs) { return true }
        let pending = pulses.filter { pulse in !screen.focusPulses.contains { $0.target === pulse.target } }
        screen.focusPulses += pending
        return false
    }

    func revealFocus(_ element: Element) {
        if let path = path(element) { _ = send([[.int(19), .list(path)]], at: .zero, modifiers: 0) }
    }

    func ghost(of row: Element) -> RowGhost? {
        guard let way = path(row), var reader = observe([.string("watchRow"), .list(way)]), let id = reader.integer(8) else { return nil }
        session?.beforeRowChange = { [weak self, weak session] in
            session?.beforeRowChange = nil
            guard let self, self.session === session, let page, let surface, tick() else { return }
            _ = loom_host_page_draw(page.id, Float(surface.size.width), Float(surface.size.height), Float(surface.scale))
        }
        return RowGhost(Int(bitPattern: UInt(id)), self)
    }

    func fade(_ ghost: RowGhost, as id: AnyHashable, at place: CGPoint, duration: Double, start: Double) {
        session?.beforeRowChange?()
        ghost.page = nil
        ghosts = ghosts.filter { $0.value.until > start }
        ghosts[id] = (ghost.id, start + duration)
        deadline = -.infinity
        _ = observe([.string("fadeRow"), .int(ghost.id), .double(Double(place.x)), .double(Double(place.y)), .double(start), .double(duration)])
    }

    func removeGhosts(_ ids: Set<AnyHashable>) { drop(ids.compactMap { ghosts.removeValue(forKey: $0)?.row }) }

    private func drop(_ rows: [Int]) {
        if !rows.isEmpty { _ = observe([.string("dropRows"), .list(rows.map { .int($0) })]) }
    }

    func tick(_ signs: [Value] = []) -> Bool {
        let packet = signs.isEmpty ? Array("LPI0".utf8) + (0..<8).map { UInt8(truncatingIfNeeded: now.bitPattern >> (8 * $0)) }
                                   : LoomRustPacket(.list([.double(now), .list(signs)])).bytes
        return page?.use { loom_page_advance($0, packet, packet.count) }.state == LOOM_BRIDGE_DONE && readMotion()
    }

    func turnScrollBar(_ id: UInt64, to target: Value) -> Bool {
        settle() && observe([.string("turnScrollBar"), .int(Int(truncatingIfNeeded: id)), target, .double(now)]) != nil && readMotion(turnedAt: now)
    }

    func observe(_ command: [Value]) -> LoomRustReader? { session?.request(command, observing: true) }

    private func turnsItself(_ pager: Element) -> Bool { pager.isPager && (heldPagers[ObjectIdentifier(pager)] == true || pager.pagerOffset == 0 && pager.revealAnimationFrom.isNaN) }

    func turnPagers(_ chain: [Value], within timeout: Double) {
        var turned = false
        guard settle(), let session, session.accept([.string("turnPagers"), .double(now), .double(timeout), .list(chain)], reply: { turned = $0.byte() == 1 }) != nil,
              turned, readMotion() else { return }
        _ = syncPagers()
    }

    func syncPagers() -> Bool {
        guard pagerStepped || !heldPagers.isEmpty else { return false }
        pagerStepped = false
        var moved = false
        for place in scrolls {
            guard let pager = runtime.projectedElement(instance: place.identity), pager.isPager else { continue }
            let id = ObjectIdentifier(pager)
            if let drag = place.draggedPage {
                guard drag.count == pager.pageCount else { continue }
                heldPagers[id] = true
                pager.adoptPager(selected: drag.selected, keeping: drag.kept)
                let next = pager.clampedScrollOffset(place.offset.x)
                moved = moved || next != pager.scrollOffset.x
                (pager.scrollOffset.x, pager.pagerOffset, pager.revealAnimationFrom) = (next, pager.pagerOffset(showing: next), .nan)
                continue
            }
            guard !holdsPagerChain else { continue }
            guard pager.pagerKeep >= 0 || pager.pagerOffset != 0 || !pager.revealAnimationFrom.isNaN || place.offset.x != pager.scrollOffset.x || heldPagers[id] != nil else { continue }
            let before = (pager.scrollOffset.x, pager.pagerKeep)
            guard var state = observe([.string("pagerState"), .int(place.instance)]), state.count() == pager.pageCount, let selected = state.count(), let kept = state.count() else { continue }
            pager.adoptPager(selected: selected - 1, keeping: kept - 1)
            let x = state.double().map { CGFloat($0) }
            let next = pager.clampedScrollOffset(x ?? place.offset.x)
            (pager.scrollOffset.x, pager.pagerOffset, pager.revealAnimationFrom) = (next, pager.pagerOffset(showing: next), .nan)
            heldPagers[id] = x != nil ? true : pager.pagerKeep >= 0 ? false : nil
            moved = moved || before != (next, pager.pagerKeep)
        }
        return moved
    }

    @discardableResult
    func readMotion(turnedAt time: Double? = nil, hover: Bool = false) -> Bool {
        lastScroll = nil
        guard let motion = page?.motion else { framesCurrent = false; return false }
        framesCurrent = framesCurrent && !isMoving && (hover || frameRevision == motion.revision && motion.flags & 17 == 0)
        frameRevision = motion.revision
        let runtime = session
        scrolling = motion.flags & 4 != 0
        (pagerStepped, holdsPagerChain) = (true, motion.holdsPagers)
        let pulled = isPulled, moved = time == nil && !pulled ? nil : zip(scrolls, motion.scrolls).first { $0.identity == $1.identity && $0.offset != $1.offset }
        if hasRow, motion.flags & 32 == 0, let runtime {
            _ = session?.adoptFrames(runtime)
            (runtime.delegate as? Screen)?.hostingView?.hostIsBehind = true
        }
        if hasRow != (motion.flags & 32 != 0) { rowEditor = hasRow ? nil : (runtime?.delegate as? Screen)?.editorSession }
        (hasRow, hasLiftedRow, clearsTokens) = (motion.flags & 32 != 0, motion.hasLiftedRow, motion.flags & 64 != 0)
        (hasTab, holdsTab) = (motion.tab & 1 != 0, motion.tab & 2 != 0)
        if !scrolls.elementsEqual(motion.scrolls, by: { $0.identity == $1.identity && $0.offset == $1.offset && $0.lead == $1.lead }) {
            (scrollGeneration, listsMoved, slotsMoved, concealsAgain, framesCurrent) = (scrollGeneration &+ 1, true, true, true, false)
        }
        hasSwipeNews = hasSwipeNews || motion.flags & 8 != 0
        (isMoving, needsHostTexts, deadline, scrolls) = (motion.flags & 1 != 0, motion.needsHostTexts, motion.deadline, motion.scrolls)
        if let time = time ?? (pulled ? now : nil), let runtime {
            if let (identity, place) = moved.map({ ($0.1.identity, $0.1) }), let e = runtime.projectedElement(instance: identity), let screen = runtime.delegate as? Screen {
                place.applyStyle(to: e, in: runtime)
                screen.painter.scrolled = (e, time)
                if pulled {
                    e.elasticOffsets = e.kind == .scroll && place.pulledVertically
                    _ = e.adoptRustScroll(content: place.content, size: place.size, offset: place.offset, lead: place.lead, preservingOverscroll: false)
                }
            }
        }
        finishRowLift()
        return true
    }

    func finishRowLift() {
        guard let editor = rowEditor, hasLiftedRow, let screen = runtime.delegate as? Screen, screen.drawsRustPage else { return }
        rowEditor = nil
        if screen.editorSession == editor { screen.leaveRust() }
    }
}

extension Screen {
    public func pulse(_ element: Element, since: TimeInterval) {
        let target = element.link
        focusPulses.removeAll { $0.target === target }
        focusPulses.append((target, clock.now - LoomHostClock.now + since))
        requestHostFrame(184)
    }

    public func revealRow(_ id: String, scale: CGFloat, animated: Bool, flash: Bool) -> Bool {
        if hostedPage == nil, let view = hostingView, updateHostedPage(view.bounds.size, scale: scale, time: clock.now) != nil { return false }
        guard let page = hostedPage, page.settle(), var reply = page.observe([.string("revealRow"), .string(id), .double(scale), .bool(animated), .bool(flash)]),
              reply.byte() == 1, page.tick() else { return false }
        return runtime.adoptFrames(runtime)
    }

    func updateHostedPage(_ size: CGSize, scale: Double, time: Double) -> String? {
        let runtime = self.runtime
        takeUpdates(in: size)
        if let page = hostedPage, page.generation != runtime.handle?.id {
            page.wake { relayout() }
            hostedPage = nil
        }
        let scrolling = runtime.pageSession?.pendingScroll == true
        if scrolling {
            runtime.pageSession?.pendingScroll = false
            scrollActions.movingPage = runtime.pageSession
            finishOpening()
            var positions = hostedPage?.places(runtime)
            if positions?.contains(where: { $0.element.overscroll != 0 && $0.element.scrollOffset != $0.place.offset }) == true {
                relayout()
                hostedPage?.readMotion()
                positions = nil
            }
            hostedPage?.isAwake = true
            guard hostedPage?.settle(positions: positions) != false else { return "pending scroll" }
        }
        (session.engine.scale, session.engine.interfaceScale, session.engine.mediaGeneration) = (CGFloat(scale), RenderWindows.current.interfaceScale, type.imageRevision)
        painter.scale = CGFloat(scale)
        let held = hostedPage ?? RustHostedPage(self)
        if runtime.hasGeometryBindings, session.awaitsRows { session.buildMoreRows() }
        hostedPage = held
        held.rowRules = .init(fades: session.hostRules.fadesOffscreenMoves, suppressesMotion: session.hostRules.suppressesRowMotion, isRigid: session.hostRules.rigidRows, backdrop: session.hostRules.moveBackdrop)
        let frames = (hostingView?.window?.canBecomeKey == false ? 1 << 27 : 0) | (LoomFrames.source?.providesOutlines == true ? 1 << 28 : 0)
        let flags = rustFlags | frames | LoomView.buttonFeedbackFlags | 4096 | 16777216 | (hostingView?.overlayEffects == nil ? 4194304 : 0) | (pointerCursor == nil ? 0 : 8388608) | (parent?.painter.isStage == true && hostingView?.masksToBounds == false ? 524288 : 0) | (document.meta["tabGroup"] == nil ? 0 : (GlassSetting.active == .gpui && TabGroup.lensEnabled() ? 0 : 2048) | (stillsTabs == reducesMotion ? 0 : 131072)) | 16 | (painter.keyWindow() ? 0 : 64) | (painter.isActive() ? 512 : 0) | (painter.nativeControls.contains(.textField) ? 128 : 0)
        let insets = hostingView?.scrollInsets ?? fittedList.map { (top: $0.contentInsetTop, bottom: $0.contentInsetBottom) }
        let step = { held.update(palette: self.theme, theme: self.themeIdentity, type: self.type, names: self.hostingView?.registeredTextNames, hostText: { self.rustHostText($0) }, size: size, scale: scale, time: time, flags: flags, insets: insets, pause: self.hostLoopPause) }
        func failure(_ operation: String) -> String { "prepare surface \(operation) \(runtime.failure as? LoomPageFailure ?? .unavailable)" }
        guard step() else { return failure("render") }
        guard held.giveGradientSpaces() else { return failure("gradient spaces") }
        (session.engine.hostedSession, session.engine.mediaGeneration) = (runtime, type.imageRevision)
        if held.clearsTokens {
            held.wake { relayout() }
            type.grown += held.takeCalls("cleared").map { ($0, true, $0.scrollOffset.y) }
            _ = clearQueries()
        }
        loadMore.check(runtime) { _ = runtime.handle("loadMore", [.string($0)]) }
        held.followSwipes()
        guard held.followPage(self) else { return failure("scroll path of another page") }
        painter.rowMoves.removeSettled(at: time)
        guard held.startSlides(), held.giveDrafts(of: self), held.giveRaised(of: self) else { return failure("rows") }
        runtime.retirePageRows()
        guard held.conceal(in: self, flights: painter.flights), held.giveHolds() else { return failure("views that the app hides or holds") }
        guard held.followHost(self) else { return failure("effects") }
        if let selection = painter.selection {
            if runtime.hasPendingChanges { _ = runtime.flush() }
            painter.selection = selection.element.flatMap { e in
                fieldIsVisible(e) ? held.selection(e).flatMap { type.hosted(e)?.text.utf8.elementsEqual($0.text.text.utf8) != false ? $0.text : nil } : nil
            }
        }
        guard held.mark(painter.selection, painter.selectionInk(of:), type.hosted) else { return failure("marked text") }
        guard held.giveHostTexts(rustHostText) else { return failure("host text layouts") }
        return nil
    }

    func rustHostText(_ name: String) -> HostedText? {
        if let held = hostedPage { hostingView?.attachHostText(name, to: held) }
        return type.hostedText?(LoomHostText.spans(id: name, generation: 0, text: ""))
    }

    func inputRustPage(at p: CGPoint, events: [[Value]]) -> (consumed: Bool, moved: Bool) {
        guard let hostedPage, let handle = hostedPage.handle, let known = hostedPage.surface else { return (false, false) }
        let finishesPagers = hostedPage.holdsPagerChain && events.count == 1 && events[0].first == .int(27)
        let surface = known.values(finishesPagers ? clock.now : rustPageNow)
        let report = finishesPagers || document.uses(.vertical) || runtime.hasGeometryBindings || runtime.scrollHandlers || hostedPage.usesSwipes || runtime.hasHandler("liveScroll")
        let at: [Value] = [.double(Double(p.x)), .double(Double(p.y)), .int(Int(scrollModifiers))] + (report ? [.bool(true)] : [])
        let packet = LoomRustPacket(.list([.list(surface), .list([]), .list(at), .list(events.map { .list($0) })])).bytes
        guard var data = try? loom_page_input(handle, packet, packet.count).bytes(), !report || runtime.acceptInput(&data, events: events), data.count >= 9 else { return (false, false) }
        hostedPage.readMotion(turnedAt: clock.now)
        if hostedPage.needsHostTexts { _ = hostedPage.giveHostTexts(rustHostText) }
        let looks = (0..<4).reduce(0) { $0 | Int(data[5 + $1]) << (8 * $1) }
        return (data[4] != 0, data.count > 9 + 5 * looks)
    }

    var rustFlags: Int { (theme.isDark ? 1 : 0) | (rightToLeft ? 2 : 0) | (reducesMotion ? 4 : 0) | (GlassSetting.reducesTransparency ? 32 : 0) | (GlassSetting.blurs ? 0 : 65536) | (painter.isFixture ? 256 : 0) | (GlassHost.capturing ? 262144 : 0) }
}

private extension LoomRustReader {
    mutating func offsets() -> Range<Int>? {
        guard let start = count(), let end = count(), start <= end else { return nil }
        return start..<end
    }

    mutating func face() -> Face? {
        guard let family = text(), let size = double(), let weight = double() else { return nil }
        return Face(family: family, size: size, weight: weight)
    }
}
