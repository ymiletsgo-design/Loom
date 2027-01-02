import AppKit
import XCTest
@testable import LoomCompiler
@testable import LoomCore
@testable import LoomUI

final class TabGroupTests: LoomUITestCase {
    private var clock: TimeInterval = 100

    override func setUp() {
        LoomTabGroup.reduceMotion = { false }
        LoomTabGroup.lensEnabled = { false }
        clock = 100
    }

    override func tearDown() {
        LoomTabGroup.reduceMotion = { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }
        LoomTabGroup.lensEnabled = { !NSWorkspace.shared.accessibilityDisplayShouldReduceTransparency }
        super.tearDown()
    }

    func makeView(reorder: Bool = true, hidden: Bool = false, locked: Bool = false, meta: Bool = true) throws -> LoomMacPageView {
        let view = shown(try openPage("""
        \(meta ? "meta tabGroup = \"tabs\"" : "")
        meta tabGroupState = "group"
        state locked = \(locked)
        state waiting = false
        state group = ["selected": 0, "reorder": \(reorder), "hidden": \(hidden)]
        state tabs = ["a", "b", "c", "d"]
        state log = ""
        on tabPreview(index, animated) { log = log + "p" + str(index) + ";" }
        on tabSelect(index, dragged) {
            log = log + "s" + str(index) + (dragged ? "d" : "") + ";"
            group = ["selected": index, "reorder": group.reorder, "hidden": group.hidden]
        }
        on tabRepeat(index) { log = log + "r" + str(index) + ";" }
        on tabReorder(from, to) { log = log + "m" + str(from) + str(to) + ";" }
        ZStack(alignment: .topLeading) {
            ZStack(alignment: .topLeading) {
                ZStack(alignment: .topLeading) {
                    for i in range(count(tabs)) key tabs[i] {
                        Rect().background("#ff0000").frame(width: 98, height: 40).margin(leading: 4 + i * 98, top: 4).id("tabs.item." + tabs[i])
                            .accessibility(tabs[i], role: "radioButton", value: i == group.selected)
                    }
                }.id("tabs.items").frame(width: 400, height: 48)
            }.id("tabs").frame(width: 400, height: 48).margin(leading: 0, top: 100)
                .accessibility("Tabs", role: "tabGroup").disabled(locked).busy(waiting)
        }
        """, width: 400, height: 200, encoded: true))
        XCTAssertEqual(view.isLive, true)
        show(view)
        return view
    }

    private func show(_ view: LoomMacPageView, after time: TimeInterval = 0) {
        clock += time
        view.updateNow()
        var surface = view.surface
        surface[2] = .double(clock)
        XCTAssertTrue(view.session.render(surface, []))
    }

    private func tabs(_ view: LoomMacPageView) -> MountedTabs { MountedTabs(view: view, ids: ["a", "b", "c", "d"].map { "tabs.item." + $0 }) }

    private func selected(_ view: LoomMacPageView) -> Int? {
        show(view, after: 2)
        return tabs(view).selected
    }

    private func item(_ index: Int) -> CGPoint { CGPoint(x: 4 + CGFloat(index) * 98 + 49, y: 124) }

    private func log(_ view: LoomMacPageView) -> String { view.runtime.value(of: "log")?.asString ?? "" }

    private func assertCancelled(_ view: LoomMacPageView, by cause: String, _ cancel: () throws -> Void) throws {
        view.mouseDown(with: event(view, .leftMouseDown, item(0), at: 0))
        view.mouseDragged(with: event(view, .leftMouseDragged, item(2), at: 0))
        XCTAssertTrue(tabs(view).isHeld, cause)
        try cancel()
        XCTAssertFalse(tabs(view).isHeld, cause)
        view.mouseUp(with: event(view, .leftMouseUp, item(2), at: 0))
        XCTAssertFalse(log(view).contains("s"), cause)
        XCTAssertTrue(log(view).hasSuffix("p-1;"), cause)
        XCTAssertEqual(selected(view), 0, cause)
    }

    func testResigningKeyOrActiveCancelsAHeldTab() throws {
        for name in [NSWindow.didResignKeyNotification, NSApplication.didResignActiveNotification] {
            let view = try makeView()
            try assertCancelled(view, by: name.rawValue) {
                NotificationCenter.default.post(name: name, object: name == NSWindow.didResignKeyNotification ? view.window : nil)
            }
        }
    }
}

struct MountedTabs {
    let view: LoomMacPageView
    let ids: [String]

    private func ask(_ command: [Value]) -> LoomRustReader? {
        view.updateNow()
        return view.session.handle?.observe(command)
    }

    var isHeld: Bool {
        var reply = ask([.string("tabState")])
        return (reply?.byte() ?? 0) & 1 != 0
    }

    var marker: CGRect? {
        var reply = ask([.string("tabMarker")])
        guard reply?.byte() != nil else { return nil }
        return reply?.rect()
    }

    func item(_ id: String) -> (x: CGFloat, scale: CGFloat)? {
        var reply = ask([.string("tabItem"), .string(id)])
        guard let x = reply?.double(), let scale = reply?.double() else { return nil }
        return (CGFloat(x), CGFloat(scale))
    }

    private func floats(_ command: [Value], skipping bytes: Int = 0) -> [Double]? {
        var reply = ask(command)
        for _ in 0 ..< bytes where reply?.byte() == nil { return nil }
        var found: [Double] = []
        while let next = reply?.double() { found.append(next) }
        return found.isEmpty ? nil : found
    }

    var stretch: [Double]? { floats([.string("tabStretch")]) }
    var stretchTarget: [Double]? { floats([.string("tabInteraction")], skipping: 1) }
    var spring: [Double]? { floats([.string("tabSpring")]).map { Array($0.prefix(3)) } }
    var isPicked: Bool {
        var reply = ask([.string("tabInteraction")])
        return (reply?.byte() ?? 0) & 4 != 0
    }

    func lens(at time: TimeInterval) -> CGRect? {
        guard let pose = floats([.string("tabLens"), .double(time)]), pose.count >= 4 else { return nil }
        return CGRect(x: pose[0], y: pose[1], width: pose[2], height: pose[3])
    }

    var layers: [CALayer] {
        view.updateNow()
        func walk(_ layer: CALayer) -> [CALayer] { [layer] + (layer.sublayers ?? []).flatMap(walk) }
        return view.layer.map(walk) ?? []
    }

    func frame(_ layer: CALayer) -> CGRect { view.layer.map { $0.convert(layer.bounds, from: layer) } ?? .null }

    var selected: Int? {
        guard let marker else { return nil }
        let gaps = ids.map { item($0).map { abs($0.x - marker.minX) } ?? .infinity }
        return gaps.min().flatMap { $0 < 1 ? gaps.firstIndex(of: $0) : nil }
    }
}
