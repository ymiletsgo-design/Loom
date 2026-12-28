#if os(Linux) || os(Windows)
import CLoomBridge
import CLoomHost
import Foundation
import LoomBridge
import LoomCore

final class RustHostedPage {
    static var isOn = ProcessInfo.processInfo.environment["TG_RUST_UI_PAGES"] != "0"
    private static var pages: [UInt64: Unowned] = [:], lastHost: UInt64 = 0
    private struct Unowned { weak var page: RustHostedPage? }
    private struct Opening: Equatable { let runtime: ObjectIdentifier, theme: Int, isDark: Bool, locale: String }
    struct Surface: Equatable { let size: CGSize, scale: Double, flags: Int, fields: [Value] }
    struct RowRules: Equatable { var fades = false, backdrop: String? }
    private(set) var now = 0.0
    private let swipes: RowSwipes
    private(set) var usesSwipes = false, holdsSwipes = true, isSwiping = false, hasTokenFields = false
    private var held: LoomRustSwipe.Held?, swiped: (id: Int, element: Weak)?
    private struct Weak { weak var element: Element? }
    var rowRules = RowRules() { didSet { if rowRules != oldValue { sendRowRules() } } }

    private let clock: Clock
    private var session: LoomRustSession?, opening: Opening?
    private var page: LoomBridgeObject? { session?.handle }
    private var pins: [UInt64: Element] = [:], pinShifts: [UInt64: CGFloat] = [:], pinEntriesRead: [LoomRowPinEntry]?
    final class RowGhost {
        fileprivate let id: Int
        fileprivate weak var page: RustHostedPage?
        fileprivate init(_ id: Int, _ page: RustHostedPage) { (self.id, self.page) = (id, page) }
        deinit { page?.drop([id]) }
    }
    private var slides: [(row: ElementLink, move: [Value])] = [], ghosts: [AnyHashable: (row: Int, until: Double)] = [:], fades: [(row: Int, command: [Value])] = [], recordsRows = false
    private weak var runtime: LoomRuntime?
    private(set) var takesKeys = false, reason: String?, isMoving = false, deadline = Double.infinity
    private(set) var scrolls: [LoomRustScroll] = [], surface: Surface?
    private var isAwake = true, rowCounts: [ObjectIdentifier: Int] = [:], turned: (instance: Int, at: Double)?
    private(set) var pulled: [Element] = [], turnedList: (element: Element, at: Double)?
    var holdsLists: Bool { !isAwake && !scrolls.isEmpty }
    var scrollOffset: CGPoint? { scrolls.first?.offset }

    var handle: UInt64? { page?.id }

    init(_ clock: Clock, _ swipes: RowSwipes) {
        (self.clock, self.swipes) = (clock, swipes)
        swipes.forgetRust()
    }

    deinit { runtime?.setRustSync(false) }

    static func wheelRefusal(_ document: Document) -> String? {
        if !loomRustControls, document.uses(.reveal, .onSwipe) { return "swipe actions" }
        if document.uses(.pager), document.uses(.reveal, .onSwipe) { return "swipe actions on pages that turn" }
        return nil
    }

    private static func takesKeys(_ runtime: LoomRuntime) -> Bool {
        guard runtime.document.nodes.contains(where: { [.textField, .tokenField, .timePicker, .keyEntry, .codeField].contains($0.kind) }),
              !["key", "fieldKey", "paste"].contains(where: runtime.hasHandler) else { return false }
        return runtime.document.nodes.allSatisfy { node in
            switch node.kind {
            case .textField: return !node.props.contains { [.onChange, .onTap, .onFocus, .secure, .limit, .allow, .secretField].contains($0.key) }
            case .tokenField: return runtime.document.slot(named: "$focusedField") == nil && !node.props.contains { [.onChange, .onTap, .onFocus, .secure, .limit, .allow, .secretField].contains($0.key) }
            case .codeField where node.props.contains { $0.key == .secretField }: return false
            case .timePicker, .keyEntry, .codeField: return runtime.document.slot(named: "$focusedField") == nil && (node.kind == .timePicker || !node.props.contains { $0.key == .onFocus })
            case .searchField: return false
            default: return !node.kind.isScroll || !holdsPicker(node, runtime.document.nodes)
            }
        }
    }

    private static func holdsPicker(_ node: Node, _ nodes: [Node]) -> Bool {
        node.children.contains { nodes.indices.contains(Int($0)) && ([.timePicker, .keyEntry, .codeField].contains(nodes[Int($0)].kind) || holdsPicker(nodes[Int($0)], nodes)) }
    }

    private static func opening(_ runtime: LoomRuntime, _ palette: Palette) -> Opening {
        Opening(runtime: ObjectIdentifier(runtime), theme: palette.identity, isDark: palette.isDark, locale: runtime.environment?.localized("Language.Name") ?? "")
    }

    func shows(_ runtime: LoomRuntime, _ palette: Palette) -> Bool { opening == Self.opening(runtime, palette) }

    func update(_ runtime: LoomRuntime, palette: Palette, type: Typesetter, size: CGSize, scale: Double, time: Double, flags: Int, layout: () -> Void) -> Bool {
        now = time
        let next = Self.opening(runtime, palette)
        let nextSurface = Surface(size: size, scale: scale, flags: flags, fields: [.null, .null, .list([]), .list([.double(Double(type.textFieldInset)), .bool(type.alignsTextFieldsByWritingDirection), .bool(type.secrets.isEmpty)])])
        if next != opening {
            if page != nil {
                wake(layout)
                swipes.forgetRust()
                holdsSwipes = true
            }
            opening = next
            self.runtime = runtime
            return open(runtime, palette, type, nextSurface) && settle()
        }
        guard page != nil, settle(nextSurface) else { return false }
        runtime.deferFlushForRust()
        let events = runtime.takeRustEvents()
        if events.isEmpty, fades.isEmpty, nextSurface == surface, !isMoving, deadline > time { return true }
        for fade in fades { _ = observe(fade.command) }
        fades = []
        return step(nextSurface, events, [])
    }

    func follow(_ runtime: LoomRuntime) {
        runtime.deferFlushForRust()
        if let surface { _ = step(surface, runtime.takeRustEvents(), []) }
    }

    private func step(_ next: Surface, _ events: [Value], _ scrolls: [Value]) -> Bool {
        guard let page else { return false }
        surface = next
        pinEntriesRead = nil
        let packet = LoomRustPacket(.list([.list(values(next)), .list([]), .list(events), .list(scrolls)])).bytes
        reason = nil
        let answer = page.use { loom_page_advance($0, packet, packet.count) }
        guard answer.state == LOOM_BRIDGE_DONE else { reason = reason ?? "step refused"; return false }
        return readMotion(turnedAt: events.isEmpty && scrolls.isEmpty ? now : nil)
    }

    func send(_ events: [[Value]], at p: CGPoint, modifiers: UInt32) -> [UInt8]? {
        guard settle(), let page, let surface else { return nil }
        let at: [Value] = [.double(Double(p.x)), .double(Double(p.y)), .int(Int(modifiers))]
        let packet = LoomRustPacket(.list([.list(values(surface)), .list([]), .list(at), .list(events.map { .list($0) })])).bytes
        pinEntriesRead = nil
        guard let data = try? page.use({ loom_page_input($0, packet, packet.count) }).bytes() else { return nil }
        _ = readMotion()
        return data
    }

    func point(_ events: [[Value]], at p: CGPoint, modifiers: UInt32) -> (redraws: Bool, cursor: UInt32??, consumed: Bool) {
        guard let data = send(events, at: p, modifiers: modifiers), data.count >= 9 else { return (false, nil, false) }
        let number = { (start: Int) in (0..<4).reduce(UInt32(0)) { $0 | UInt32(data[start + $1]) << (8 * $1) } }
        let looks = Int(number(5))
        var cursor: UInt32??
        for start in stride(from: 9, to: 9 + 5 * looks, by: 5) where data[start] == 4 {
            let kind = number(start + 1)
            cursor = .some(kind == .max ? nil : kind)
        }
        return (data.count > 9 + 5 * looks, cursor, data[4] != 0)
    }

    private func places(_ runtime: LoomRuntime) -> [(element: Element, place: LoomRustPlace)] {
        var known: [Int32: [Element]] = [:]
        let keep = { (element: Element) in if element.kind.isScroll { known[element.node, default: []].append(element) } }
        keep(runtime.root)
        runtime.root.forEachDescendant(keep)
        return scrolls.compactMap { scroll in
            var same = known[scroll.node] ?? []
            if same.count > 1 || scrolls.contains(where: { $0.node == scroll.node && $0.instance != scroll.instance }) {
                guard let locals = locals(scroll.instance) else { return nil }
                same = same.filter { $0.locals.elementsEqual(locals) }
            }
            return same.count == 1 ? (same[0], LoomRustPlace(same[0], scroll, lists: runtime.lazyForEaches)) : nil
        }
    }

    private func locals(_ instance: Int) -> [Value]? {
        guard var reader = observe([.string("field"), .int(instance)]), reader.slice(4) != nil else { return nil }
        return reader.values()
    }

    private func ask(_ request: [Value]) -> [Value]? {
        var reader = observe(request)
        return reader?.values()
    }

    private func rows(_ node: Int32) -> (rust: [(id: Int, locals: [Value])], swift: [Element]) {
        var elements: [Element] = []
        runtime?.root.forEachDescendant { if $0.node == node { elements.append($0) } }
        return ((ask([.string("rows"), .int(Int(node))]) ?? []).compactMap {
            guard case let .list(row) = $0, row.count == 2, case let .int(id) = row[0], case let .list(locals) = row[1] else { return nil }
            return (id, locals)
        }, elements)
    }

    private func pairs(_ node: Int32, with locals: (_ rust: [(id: Int, locals: [Value])]) -> [Value]?) -> [(id: Int, element: Element)] {
        let (rust, swift) = rows(node)
        guard let locals = locals(rust) else { return [] }
        let ids = rust.filter { $0.locals == locals }, elements = swift.filter { $0.locals.elementsEqual(locals) }
        return ids.count == elements.count ? zip(ids, elements).map { ($0.id, $1) } : []
    }

    private func element(_ id: Int, _ node: Int32) -> Element? {
        if let swiped, swiped.id == id, let e = swiped.element.element, e.parent != nil { return e }
        let found = pairs(node) { $0.first { $0.id == id }?.locals }.first { $0.id == id }?.element
        if let found { swiped = (id, Weak(element: found)) }
        return found
    }

    func takeKeys() -> [(Element, Value)] {
        (ask([.string("keys")]) ?? []).compactMap(LoomRustSwipe.Call.init).compactMap { call in element(call.id, call.node).map { ($0, call.argument) } }
    }

    var holdsToken: Bool {
        guard hasTokenFields, var reader = observe([.string("tokenHeld")]) else { return false }
        return reader.byte() == 1
    }

    var tokenHasFocus: Bool {
        guard hasTokenFields, var reader = observe([.string("tokenFocus")]) else { return false }
        return reader.byte() == 1
    }

    func takeTokenCalls() -> [(Element, Int?)] {
        guard hasTokenFields else { return [] }
        return (ask([.string("tokenCalls")]) ?? []).compactMap(LoomRustSwipe.Call.init).compactMap { call in
            element(call.id, call.node).map { ($0, call.argument.asInt) }
        }
    }

    func takeSwipes() {
        guard usesSwipes, !holdsSwipes, isSwiping || !swipes.isEmpty, let read = ask([.string("swipes")]).flatMap(LoomRustSwipe.read) else { return }
        holdsSwipes = true
        held = read.held
        swipes.take(read.rows, held: held, root: runtime?.root) { element($0, $1) }
    }

    func followSwipes(wake: () -> Void) {
        guard usesSwipes, !holdsSwipes, let read = ask([.string("swipes")]).flatMap(LoomRustSwipe.read) else { return }
        held = read.held
        if read.rows.allSatisfy(swipes.holds) {
            swipes.take(read.rows, held: held, root: nil) { _, _ in nil }
        } else { wake() }
        for call in read.calls {
            if swiped?.id != call.id || swiped?.element.element?.parent == nil { wake() }
            if let e = element(call.id, call.node) { swipes.answer(call, on: e) }
        }
    }

    func endSwipes() {
        if usesSwipes, let held, held.kind != .row, let e = element(held.id, held.node) { swipes.resume(held, on: e) }
        swipes.forgetRust()
    }

    private func giveSwipes() -> Bool {
        guard usesSwipes, holdsSwipes, let session else { return false }
        holdsSwipes = false
        let rows = swipes.given { e in pairs(e.node) { _ in Array(e.locals) }.first { $0.element === e }?.id }
        guard isSwiping || !rows.isEmpty else { return false }
        return session.request([.string("swipes"), .list(rows.map(\.value))]) != nil
    }

    func wake(_ layout: () -> Void) {
        wakeLists(layout)
        takeSwipes()
    }

    func wakeLists(_ layout: () -> Void) {
        runtime?.restoreDeferredFlush()
        guard !isAwake, let runtime, !scrolls.isEmpty else {
            isAwake = true
            return layout()
        }
        isAwake = true
        (pulled, turnedList) = ([], nil)
        var adopted: Set<Int> = []
        for pass in 0 ..< 5 {
            var moved = false
            for case (let element, var place) in places(runtime) {
                if adopted.insert(place.instance).inserted {
                    let old = element.scrollOffset, known = element.kind == .scroll ? place.distance(deferred: false).map { element.scrollPosition - $0 }.flatMap { abs($0 - place.offset.y) > 0.01 ? $0 : nil } : nil
                    if element.overscroll != 0 { element.settleScroll(at: element.clampedScrollOffset(element.scrollPosition)) }
                    _ = element.adoptRustScroll(content: known == nil && !runtime.hasGeometryBindings ? place.content : element.contentSize, size: place.size, offset: CGPoint(x: place.offset.x, y: known ?? place.offset.y))
                    if element.scrollOffset != old {
                        element.touchToRoot()
                        moved = true
                    }
                    element.elasticOffsets = element.kind == .scroll ? place.pull != 0 : element.overscroll != 0
                    if element.elasticOffsets { pulled.append(element) }
                    if let turned, turned.instance == place.instance { turnedList = (element, turned.at) }
                }
                guard pass > 0, element.kind == .scroll else { continue }
                if place.pull != 0 {
                    let target = place.pull + (place.pull > 0 ? element.furthestScrollOffset : 0)
                    if abs(element.scrollPosition - target) > 0.01 {
                        element.settleScroll(at: target)
                        element.touchToRoot()
                        moved = true
                    }
                } else if place.align(to: runtime.lazyForEaches, shift: 0, settled: {}) { moved = true }
            }
            if pass > 0, !moved { break }
            layout()
        }
        let known = places(runtime)
        for (element, _) in known where element.kind == .hscroll { _ = element.takeRevealAnimation() }
        rowCounts = Dictionary(uniqueKeysWithValues: known.map { (ObjectIdentifier($0.element), $0.place.count) })
    }

    func settle() -> Bool {
        now = clock.now
        return settle(nil)
    }

    private func settle(_ next: Surface?) -> Bool {
        var gave = giveSwipes()
        guard isAwake || gave else { return true }
        defer { (isAwake, rowCounts) = (false, [:]) }
        for _ in 0 ..< 4 {
            guard let surface = next ?? surface, let runtime, gave || !scrolls.isEmpty else { return true }
            let requests = !isAwake ? [] : places(runtime).compactMap { element, place in rowCounts[ObjectIdentifier(element)] ?? place.count == place.count ? place.request(deferred: false, holdsPull: true) : nil }
            if requests.isEmpty, !gave { return true }
            gave = false
            guard step(surface, [], requests) else { return false }
        }
        return true
    }

    private func values(_ s: Surface) -> [Value] {
        let grid = RenderWindows.current.grid(density: s.scale)
        return [.double(Double(s.size.width)), .double(Double(s.size.height)), .double(now), .double(Double(grid.factor)), .double(Double(grid.backing)), .int(s.flags), .null, .int(1)] + s.fields
    }

    private func open(_ runtime: LoomRuntime, _ palette: Palette, _ type: Typesetter, _ surface: Surface) -> Bool {
        (session, reason, self.surface, takesKeys) = (nil, nil, surface, Self.takesKeys(runtime))
        (pins, pinShifts, pinEntriesRead) = ([:], [:], nil)
        (slides, ghosts, fades, recordsRows) = ([], [:], [], false)
        (usesSwipes, isSwiping, held, swiped, hasTokenFields) = (runtime.document.uses(.reveal, .onSwipe), false, nil, nil, runtime.document.nodes.contains { $0.kind == .tokenField })
        let colors = Value.record(palette.colors.mapValues { ink in .list([ink.r, ink.g, ink.b, ink.a].map { .double(min(1, max(0, $0))) }) })
        runtime.setRustSync(true)
        session = LoomRustSession(runtime, text: type, settings: .list(values(surface)), colors: colors, drawsPins: true)
        guard page != nil else { reason = reason ?? "open refused"; return false }
        if rowRules != RowRules() { sendRowRules() }
        return readMotion()
    }

    private func sendRowRules() {
        _ = session?.request([.string("rowMoves"), .int(rowRules.fades ? 1 : 0), rowRules.backdrop.map { .string($0) } ?? .null])
        if rowRules.fades { _ = tick() }
    }

    func pinEntries() -> [LoomRowPinEntry]? {
        if let pinEntriesRead { return pinEntriesRead }
        guard var reader = observe([.string("pinEntries")]), let count = reader.count() else { return nil }
        var entries: [LoomRowPinEntry] = [], next: [UInt64: Element] = [:]
        for _ in 0..<count {
            guard let id = reader.integer(8), let node = reader.integer(4), reader.integer(4) != nil, let frame = reader.rect(), let raw = reader.value() else { return nil }
            guard let spec = LoomRowPinSpec(raw) else { continue }
            let element = Element.pinned(pins[id], node: Int32(truncatingIfNeeded: node), spec: raw, frame: frame)
            next[id] = element
            entries.append((element, spec, 0))
        }
        (pins, pinEntriesRead) = (next, entries)
        return entries
    }

    func placePins(_ shift: (Element) -> CGFloat?) -> Bool {
        let shifts = pins.compactMapValues(shift)
        guard shifts != pinShifts else { return true }
        let values = shifts.map { Value.list([.int(Int(bitPattern: UInt($0.key))), .double($0.value)]) }
        guard observe([.string("positionPins"), .list(values)]) != nil else { return false }
        pinShifts = shifts
        return tick()
    }

    private func way(to element: Element, _ known: inout [ObjectIdentifier: [Value]]) -> [Value]? {
        if let way = known[ObjectIdentifier(element)] { return way }
        guard let runtime else { return nil }
        let node = Value.int(Int(element.node)), way: [Value]
        if let parent = element.parent {
            guard let before = self.way(to: parent, &known) else { return nil }
            if let key = runtime.loopKey(of: element) {
                way = before + [node, .int(-1), key]
            } else {
                way = before + [node, .int(parent.children.prefix { $0 !== element }.filter { $0.node == element.node }.count), .null]
            }
        } else {
            guard element === runtime.root else { return nil }
            way = [node, .int(0), .null]
        }
        known[ObjectIdentifier(element)] = way
        return way
    }

    func slide(_ row: Element, by offset: CGPoint?, fades: Bool, from height: CGFloat?, duration: Double, curve: String, at start: Double) {
        let offset = offset.map { Value.list([.double(Double($0.x)), .double(Double($0.y))]) } ?? .null
        slides.append((row.link, [offset, .int(fades ? 1 : 0), height.map { .double(Double($0)) } ?? .null, .double(start), .double(duration), .string(curve)]))
    }

    func startSlides() -> Bool {
        guard !slides.isEmpty else { return true }
        var known: [ObjectIdentifier: [Value]] = [:]
        let new = slides.compactMap { slide in slide.row.element.flatMap { way(to: $0, &known) }.map { Value.list([.list($0)] + slide.move) } }
        slides = []
        return new.isEmpty || observe([.string("slideRows"), .list(new)]) != nil && tick()
    }

    func ghost(of row: Element) -> RowGhost? {
        var known: [ObjectIdentifier: [Value]] = [:]
        guard let way = way(to: row, &known), var reader = observe([.string("watchRow"), .list(way)]), let id = reader.integer(8) else { return nil }
        recordsRows = true
        return RowGhost(Int(bitPattern: UInt(id)), self)
    }

    private func recordRows() {
        guard recordsRows, let page, let surface else { return }
        recordsRows = false
        guard tick() else { return }
        loom_host_page_begin()
        _ = loom_host_page_draw(page.id, Float(surface.size.width), Float(surface.size.height), Float(surface.scale))
    }

    func fade(_ ghost: RowGhost, as id: AnyHashable, at place: CGPoint, duration: Double, start: Double) {
        recordRows()
        ghost.page = nil
        ghosts = ghosts.filter { $0.value.until > start }
        ghosts[id] = (ghost.id, start + duration)
        fades.append((ghost.id, [.string("fadeRow"), .int(ghost.id), .double(Double(place.x)), .double(Double(place.y)), .double(start), .double(duration)]))
    }

    func removeGhosts(_ ids: Set<AnyHashable>) {
        drop(ids.compactMap { ghosts.removeValue(forKey: $0)?.row })
    }

    private func drop(_ rows: [Int]) {
        fades.removeAll { rows.contains($0.row) }
        if !rows.isEmpty { _ = observe([.string("dropRows"), .list(rows.map { .int($0) })]) }
    }

    private func tick() -> Bool {
        let packet = Array("LPI0".utf8) + (0..<8).map { UInt8(truncatingIfNeeded: now.bitPattern >> (8 * $0)) }
        return page?.use { loom_page_advance($0, packet, packet.count) }.state == LOOM_BRIDGE_DONE && readMotion()
    }

    fileprivate func observe(_ command: [Value]) -> LoomRustReader? { page?.observe(command) }

    @discardableResult
    func readMotion(turnedAt time: Double? = nil) -> Bool {
        guard let page, let bytes = try? page.use({ loom_page_motion($0) }).bytes(), let motion = LoomRustScroll.read(motion: bytes) else { return false }
        if let time, let list = zip(scrolls, motion.scrolls).first(where: { $0.instance == $1.instance && $0.node == $1.node && $0.offset.y != $1.offset.y }) { turned = (list.0.instance, time) }
        (isMoving, isSwiping, deadline, scrolls) = (motion.flags & 1 != 0, motion.flags & 8 != 0, motion.deadline, motion.scrolls)
        return true
    }

}

extension Screen {
    func updateHostedPage(_ size: CGSize, scale: Double, time: Double) -> String? {
        let runtime = self.runtime, identity = ObjectIdentifier(runtime)
        if document.uses(.scrollPath), scrollPathPage() !== self { return "scroll path of another page" }
        if let refused = hostedRefusal, refused.runtime == identity { return refused.reason }
        func refuse(_ reason: String) -> String { hostedRefusal = (identity, reason); return reason }
        if hostedPage == nil, document.uses(.physics), document.uses(.body, .joint, .game) { return refuse("host physics bodies") }
        if painter.isStage { return "stage" }
        if reorder != nil { return "rows are dragged" }
        if painter.swipes.tracks, hostedPage?.shows(runtime, theme) != true { return "scrolling" }
        if frameRoot?.flights?.isIdle == false, frameRoot === self || document.hasFlightTargets || document.uses(.flightSource) { return "a view flies" }
        if !scrollActions.isIdle && !runtime.hasGeometryBindings || wheelRoll != nil || hostedPage == nil && (elasticEdge != nil || painter.scrolled.map { indicator($0.element) > 0 } == true) { return "scrolling" }
        if !pageSwipes.isEmpty || !slides.isEmpty || hostedPage == nil && painter.strips.contains(where: { $0.element?.revealAnimationFrom.isNaN == false }) { return "pages turn" }
        if !nested.isEmpty { return "child page" }
        if embedded != nil || !inLayers.isEmpty || painter.art != nil, document.nodes.contains(where: { $0.kind == .media }) { return "embedded media" }
        if painter.menu != nil || painter.field != nil || painter.timeEntry != nil { return "open menu or field" }
        if focused != nil { return "keyboard focus" }
        if !painter.lights.isEmpty { return "lit row" }
        takeUpdates(in: size)
        session.engine.scale = CGFloat(scale)
        painter.scale = CGFloat(scale)
        let held = hostedPage ?? RustHostedPage(clock, painter.swipes)
        if runtime.hasGeometryBindings, session.awaitsRows { session.buildMoreRows() }
        let hear = {
            if held.holdsLists { held.wakeLists { self.relayout() } }
            self.runHandlers(in: size, at: time)
        }
        if needsSwiftLayout { hear() }
        hostedPage = held
        held.rowRules = .init(fades: session.hostRules.fadesOffscreenMoves, backdrop: session.hostRules.moveBackdrop)
        let flags = (theme.isDark ? 1 : 0) | (rightToLeft ? 2 : 0) | (LoomStandardLibrary.reduceMotion ? 4 : 0) | 16 | (GlassSetting.reducesTransparency ? 32 : 0) | (!painter.glass.keyWindow() ? 64 : 0) | (painter.nativeControls.contains(.textField) ? 128 : 0)
        let step = { held.update(runtime, palette: self.theme, type: self.type, size: size, scale: scale, time: time, flags: flags, layout: { self.relayout() }) }
        let places = held.scrolls.map(\.offset)
        guard step() else { return refuse(held.reason ?? "page refused") }
        if needsSwiftLayout, !places.isEmpty, places != held.scrolls.map(\.offset) {
            hear()
            guard step() else { return refuse(held.reason ?? "page refused") }
        }
        if runtime.hasLoadMore, var more = held.observe([.string("loadMore")]) {
            while let id = more.text() { _ = runtime.handle("loadMore", [.string(id)]) }
        }
        if probe != nil || runtime.dropTargets || scenes != nil || physicsSimulation != nil, var frames = held.observe([.string("openingFrames")]) { _ = runtime.root.adoptPageFrames(&frames) }
        physicsSimulation?.sync()
        if !painter.swipes.isEmpty || held.isSwiping {
            held.followSwipes { held.wake { relayout() } }
            if held.holdsSwipes { _ = held.settle() }
            painter.swipes.playIcons()
        }
        painter.rowMoves.removeSettled(at: time)
        guard held.startSlides() else { return refuse(held.reason ?? "moved rows") }
        if let pins = painter.rowPins, !pins.update(self, on: held, again: step) { return refuse(held.reason ?? "pinned views") }
        return nil
    }

    func inputRustPage(_ handle: UInt64, _ size: CGSize, scale: Double, at p: CGPoint, events: [[Value]]) -> (consumed: Bool, moved: Bool) {
        let grid = RenderWindows.current.grid(density: scale)
        let surface: [Value] = [.double(Double(size.width)), .double(Double(size.height)), .double(rustPageNow), .double(Double(grid.factor)), .double(Double(grid.backing)), .int(hostedPage?.surface?.flags ?? rustFlags), .null, .int(hostedPage == nil ? 0 : 1)] + (hostedPage?.surface?.fields ?? [])
        let at: [Value] = [.double(Double(p.x)), .double(Double(p.y)), .int(Int(scrollModifiers))]
        let packet = LoomRustPacket(.list([.list(surface), .list([]), .list(at), .list(events.map { .list($0) })])).bytes
        guard let data = try? loom_page_input(handle, packet, packet.count).bytes(), data.count >= 9 else { return (false, false) }
        hostedPage?.readMotion(turnedAt: clock.now)
        let looks = (0..<4).reduce(0) { $0 | Int(data[5 + $1]) << (8 * $1) }
        return (data[4] != 0, data.count > 9 + 5 * looks)
    }

    var rustFlags: Int { (theme.isDark ? 1 : 0) | (rightToLeft ? 2 : 0) | (LoomStandardLibrary.reduceMotion ? 4 : 0) | (GlassSetting.reducesTransparency ? 32 : 0) }

    func wheelRustPage(_ handle: UInt64, _ size: CGSize, scale: Double, at p: CGPoint, dx: Double, dy: Double, precise: Bool, phase: Int, momentum: Int) -> (consumed: Bool, moved: Bool) {
        let line = precise ? 1 : Self.wheelLineHeight
        let wheel: [Value] = [.int(3), .double(Double(p.x)), .double(Double(p.y)), .double(dx / line), .double(dy / line), .int(phase), .int(momentum), .bool(precise), .int(Int(scrollModifiers)), .bool(painter.swipes.isInverted())]
        var events: [[Value]] = [[.int(9), .bool(Self.rollsWheel)], wheel]
        if hostedPage?.usesSwipes == true {
            let refused = painter.swipes.refusals(dx: dx, dy: dy, precise: precise)
            events.insert([.int(13), .bool(refused.late), .bool(refused.trailing), .bool(refused.leading)], at: 1)
        }
        return inputRustPage(handle, size, scale: scale, at: p, events: events)
    }
}
#endif
