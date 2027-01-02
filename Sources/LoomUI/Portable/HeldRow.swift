import Foundation
import LoomCore

extension LoomHeldRow {
    init?(firstShownIn scroll: Element, of runtime: LoomRustSession) {
        for rows in runtime.lazyForEaches {
            guard let (owner, top) = rows.verticalListPlace, owner === scroll,
                  let (key, offset) = LoomRowSearch.firstShown(in: rows, from: scroll.scrollOffset.y - top, height: scroll.frame.height, key: { runtime.rowKey(of: $0) }) else { continue }
            self.init(key: key, offset: top + offset - scroll.scrollOffset.y)
            return
        }
        return nil
    }
}

public extension LoomPageView {
    func rowPosition(in scope: String? = nil) -> LoomScrollPosition? {
        #if LOOM_PORTABLE
        if let view = self as? LoomView { return scope.map(view.scrollPosition) ?? view.scrollPosition() }
        #endif
        guard let page = rowSession?.handle, var reply = page.observe([.string("heldRow"), scope.map(Value.string) ?? .int(-1), .double(0)]),
              let offset = reply.double(), let key = reply.value() else { return nil }
        return .init(key: key, offset: offset)
    }

    func rowViewport(in scope: String) -> (offset: CGFloat, height: CGFloat, limit: CGFloat)? {
        guard let scroll = scrollView(scope) else { return nil }
        #if LOOM_PORTABLE
        if let element = scroll as? Element, element.kind == .hscroll { return nil }
        #endif
        return (scroll.scrollOffset.y, scroll.frame.height, scroll.maxScrollOffset)
    }

    var pageScroll: (any LoomScrollMetrics)? {
        #if LOOM_PORTABLE
        if let view = self as? LoomView { return view.firstScroll() }
        #endif
        return LoomPageScroll(rowSession?.handle)
    }

    var isScrolledByReveal: Bool {
        #if LOOM_PORTABLE
        if let view = self as? LoomView { return view.isPlacingMinimalReveal }
        #endif
        return rowSession?.handle?.observe([.string("movedByReveal"), .null])?.firstFlag == true
    }

    func scrollPage(to y: CGFloat, animated: Bool, completion: ((Bool) -> Void)? = nil) {
        #if LOOM_PORTABLE
        if let view = self as? LoomView {
            guard let scroll = view.firstScroll() else { completion?(false); return }
            return view.scroll(scroll, toOffset: y, animated: animated, completion: completion)
        }
        #endif
        #if os(macOS) && !LOOM_PORTABLE
        let glides = animated && window != nil && (self as? LoomMacPageView)?.showsMotion == true
        #else
        let glides = animated && window != nil
        #endif
        guard let session = rowSession, session.handle?.observe([.string("scrollFlight"), .null, .double(y), .bool(glides)]) != nil else {
            completion?(false)
            return
        }
        #if os(macOS) && !LOOM_PORTABLE
        (self as? LoomMacPageView)?.awaitScroll(completion)
        #endif
        session.dirty = true
        needsLayout = true
    }

    func scrollRows(in scope: String, to y: CGFloat, animated: Bool) {
        #if LOOM_PORTABLE
        if let view = self as? LoomView {
            if let scroll = view.scrollElement(id: scope) { view.scroll(scroll, toOffset: y, animated: animated) }
            return
        }
        #endif
        guard let session = rowSession, let page = session.handle else { return }
        if page.observe([.string("scrollEnqueue"), .string(scope), .int(2), .string(""), .double(Double(y)), .bool(animated), .double(.nan), .bool(true)]) != nil {
            session.dirty = true
            needsLayout = true
            updateNow()
        }
    }

    func jumpRows(in scope: String, to y: CGFloat, position: LoomScrollPosition? = nil, duration: Double, timing: LoomTiming? = nil, completion: ((Bool) -> Void)? = nil) {
        #if LOOM_PORTABLE
        if let view = self as? LoomView {
            guard let scroll = view.scrollElement(id: scope) else { completion?(false); return }
            return view.scroll(scroll, toOffset: y, position: position, animated: duration > 0, duration: duration, timing: timing, completion: completion)
        }
        #else
        let row = position.map { Value.list([$0.key, .double($0.offset)]) } ?? .null
        guard let page = self as? LoomMacPageView,
              var reply = page.session.handle?.observe([.string("scrollFlight"), .string(scope),
                .list([.double(y), .double(duration), .double(page.text.scale), timing?.points ?? .null, row]),
                .bool(page.showsMotion), .bool(page.reducedMotion)]),
              let action = reply.byte() else { completion?(false); return }
        page.awaitScroll(action == 1 ? completion : nil)
        page.session.dirty = true
        needsLayout = true
        if action == 2 { updateNow() }
        if action != 1 { completion?(true) }
        #endif
    }

    func overscroll(in scope: String) -> CGFloat {
        return scrollView(scope).map { $0.scrollOffset.y - $0.clampedScrollOffset($0.scrollOffset.y) } ?? 0
    }

    func autoscroll(in scope: String, with event: LoomInputEvent, atMost step: CGFloat = .infinity) {
        LoomDragScroll.timer = nil
        guard window != nil, let session = rowSession,
              session.handle?.observe([.string("scrollFlight"), .string(scope), .double(convert(event.locationInWindow, from: nil).y), .double(step)]) != nil else { return }
        session.dirty = true
        needsLayout = true
        updateNow()
        LoomDragScroll.keep { [weak self] in self?.autoscroll(in: scope, with: event, atMost: 24) }
    }

    func stopScroll(in scope: String) {
        #if LOOM_PORTABLE
        if let view = self as? LoomView {
            if let scroll = view.scrollElement(id: scope) { view.scrollByUser(scroll, by: 0) }
            return
        }
        #endif
        _ = rowSession?.handle?.observe([.string("scrollFlight"), .string(scope), .bool(false)])
    }

    func holdRows(in scope: String? = nil, at position: LoomScrollPosition?, once: Bool = false, updatesNow: Bool = true) {
        #if LOOM_PORTABLE
        if let view = self as? LoomView {
            if once, let position, let scroll = scope.map({ view.scrollElement(id: $0) }) ?? view.firstScroll() { view.anchorNextUpdate(position, in: scroll) }
            else if let scope { _ = view.setScrollPosition(position, inScrollWithID: scope, updateImmediately: updatesNow) }
            else { view.setScrollPosition(position, updateImmediately: updatesNow) }
            return
        }
        #endif
        guard rowSession?.request([.string("holdRow"), scope.map(Value.string) ?? .null] + (position.map { [$0.key, .double($0.offset), .bool(once)] } ?? [])) != nil, position != nil else { return }
        needsLayout = true
        if updatesNow { updateNow() }
    }

    func scrollView(_ name: String) -> (any LoomScrollMetrics)? {
        #if LOOM_PORTABLE
        if let view = self as? LoomView { return view.scrollElement(id: name) ?? view.element(id: name).flatMap { $0.kind == .hscroll ? $0 : nil } }
        #endif
        return LoomPageScroll(rowSession?.handle, target: .string(name))
    }

    func shownScroll(in scope: String) -> (offset: CGFloat, glides: Bool, touched: Bool, rest: CGFloat, jumps: Bool)? {
        #if LOOM_PORTABLE
        if let view = self as? LoomView {
            return view.scrollElement(id: scope).map { (view.animatedScrollOffset(of: $0) ?? $0.scrollOffset.y, view.isGliding($0), view.isScrollTouched($0), view.restingScrollOffset(of: $0), view.scrollFlight(of: $0) != nil) }
        }
        #endif
        guard let scroll = LoomPageScroll(rowSession?.handle, target: .string(scope), report: .string("motion")) else { return nil }
        var touched = false
        #if os(macOS) && !LOOM_PORTABLE
        touched = (self as? LoomMacPageView)?.fingersRest == true
        #endif
        return (scroll.scrollOffset.y, scroll.flags == 1, touched, scroll.goal ?? scroll.scrollOffset.y, scroll.goal != nil)
    }

    @discardableResult func followScrolls(_ report: @escaping () -> Void) -> () -> Void {
        #if LOOM_PORTABLE
        guard let view = self as? LoomView else { return {} }
        let id = view.addScrollObserver(strips: true) { _ in report() }
        return { [weak view] in view?.removeScrollObserver(id) }
        #else
        return (self as? LoomMacPageView)?.scrollFollowers.add(report) ?? {}
        #endif
    }

    func animateNextUpdate(_ duration: Double, curve: LoomCurve?) { rowSession?.animateNextFlush(duration, curve: curve) }

    func updateQuietly(movingRows duration: Double = 0) {
        #if LOOM_PORTABLE
        if let view = self as? LoomView { return duration > 0 ? view.updateNow(movingRows: duration) : view.updateNow(quietAppears: true) }
        #endif
        guard let session = rowSession else { return }
        if duration > 0 {
            session.moveRows(duration)
            session.animateNextFlush(duration, curve: LoomCurve(kind: .timing("easeOut"), duration: duration, delay: 0))
        }
        _ = session.handle?.observe([.string("skipEntrances")])
        needsLayout = true
        updateNow()
    }

    func updateRows(in scope: String, holding position: LoomScrollPosition?, keepingOffset: Bool, animated: Bool) {
        let duration = structuralAnimation
        if !animated { structuralAnimation = 0 }
        defer { structuralAnimation = duration }
        #if LOOM_PORTABLE
        if let view = self as? LoomView {
            if let position { _ = view.setScrollPosition(position, inScrollWithID: scope, updateImmediately: false) }
            if keepingOffset, let scroll = view.scrollElement(id: scope) { view.updateNow(preservingScrollOffsetOf: scroll) }
            else { view.updateNow() }
            if position != nil { _ = view.setScrollPosition(nil, inScrollWithID: scope) }
            return
        }
        #endif
        guard let session = rowSession else { return }
        if let position {
            _ = session.request([.string("holdRow"), .string(scope), position.key, .double(position.offset), .bool(true)])
        } else if keepingOffset {
            _ = session.handle?.observe([.string("keepOffset"), .string(scope)])
        }
        needsLayout = true
        updateNow()
    }
}

public struct LoomScrollPosition: Equatable {
    public var key: Value
    public var offset: CGFloat
    public init(key: Value, offset: CGFloat) { (self.key, self.offset) = (key, offset) }
    var row: LoomHeldRow { LoomHeldRow(key: key, offset: offset) }
}

#if LOOM_PORTABLE
public extension LoomView {
    typealias LoomScrollPosition = LoomUI.LoomScrollPosition
    func scrollElement(id: String) -> Element? { scrollIndex.scroll(id: id, in: runtime, committed: committed) }
    func scrollPosition() -> LoomScrollPosition? { firstScroll().flatMap { scrollPosition(of: $0) } }
    func scrollPosition(id: String) -> LoomScrollPosition? { scrollElement(id: id).flatMap { scrollPosition(of: $0) } }
    func scrollPosition(of scroll: Element) -> LoomScrollPosition? {
        return LoomHeldRow(firstShownIn: scroll, of: runtime).map { LoomScrollPosition(key: $0.key, offset: $0.offset) }
    }
    func setScrollPosition(_ position: LoomScrollPosition?, in scroll: Element? = nil, updateImmediately: Bool = true) {
        #if DEBUG
        if LoomView.anchorLog { NSLog("loom.anchor hold %@ offset %.1f", position.map { "\($0)" } ?? "release", (scroll ?? firstScroll())?.scrollOffset.y ?? -1) }
        #endif
        if let scroll { heldRows.set(position?.row, in: scroll) } else { heldRows.first = position?.row }
        if updateImmediately, position != nil, committed { updateNow() }
    }
    @discardableResult
    func setScrollPosition(_ position: LoomScrollPosition?, inScrollWithID id: String, updateImmediately: Bool = true) -> Bool {
        guard let scroll = scrollElement(id: id) else { return false }
        setScrollPosition(position, in: scroll, updateImmediately: updateImmediately); return true
    }
    func anchorNextUpdate(_ position: LoomScrollPosition, in scroll: Element) {
        heldRows.set(position.row, in: scroll, once: true)
    }
}
#endif

#if LOOM_PORTABLE
extension LoomView {
    #if DEBUG
    static let anchorLog = ProcessInfo.processInfo.environment["TG_LOOM_ANCHOR_LOG"] == "1"
    #endif
    func releaseHeldPositionForNavigation(_ scroll: Element? = nil) {
        heldRows.release(scroll, firstScroll: scrollIndex.first(in: runtime))
    }
    private func visitHeldRows(_ visit: (Element, LoomHeldRow, ObjectIdentifier?) -> Void) {
        if let row = heldRows.first, let scroll = scrollIndex.first(in: runtime) { visit(scroll, row, nil) }
        for (id, held) in heldRows.lists {
            if let scroll = held.scroll { visit(scroll, held.row, id) } else { heldRows.lists[id] = nil }
        }
    }
    func rebaseHeldRows() {
        visitHeldRows { scroll, row, id in
            let source = runtime
            if let offset = row.settledOffset(in: scroll, of: source), runtime === source, heldRows[id] == row { heldRows[id]?.offset = offset }
        }
    }
    func placeHeldRows() -> Bool {
        var moved = false
        visitHeldRows { scroll, row, id in
            let source = runtime
            guard let place = row.place(in: scroll, of: source), runtime === source, heldRows[id] == row else { return }
            if row.index != place.index { heldRows[id]?.index = place.index }
            guard let target = place.target else { return }
            if let entry = scrollReplies.entry(scroll) { runtime.scrollInstall(entry.ticket, before: scroll.scrollOffset.y, placed: target, limit: scroll.maxScrollOffset, scale: 1, now: runtime.pageTime) }
            scroll.settleScroll(at: target)
            moved = true
        }
        return moved
    }
}
#endif
