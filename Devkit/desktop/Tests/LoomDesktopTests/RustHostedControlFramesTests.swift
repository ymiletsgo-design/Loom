#if os(Linux) || os(Windows)
import LoomCompiler
import LoomCore
@testable import LoomDesktop
import LoomNavigation
@testable import LoomRenderer
@testable import LoomUI
import XCTest

final class RustHostedControlFramesTests: DesktopStageTextTestCase {
    private let size = CGSize(width: 240, height: 120)

    override func setUp() {
        super.setUp()
        hold(Desktop.drawsFrames, true) { Desktop.drawsFrames = $0 }
    }

    private func draw(_ screen: Screen, at time: Double = 1) {
        screen.frame(size, scale: 1, time: time)
        XCTAssertTrue(screen.drawsRustPage, screen.fallbackReason ?? "")
    }

    func testTheMenuOpensOnTheTitleScrolledUnderThePointer() throws {
        let document = try LoomCompiler.compile("""
        VStack(spacing: 0) {
            for i in [7, 42] key i {
                Segments(titles: ["Media", "Files", "GIFs"], selected: 0, fit: true)
                    .onMenu { emit("menu", i, segment) }.glass(radius: 20)
                    .padding(h: 50, v: 10).frame(width: 236, height: 60).id("tabs")
            }
        }
        """)
        for rtl in [false, true] {
            let screen = try Screen(document: document, title: "", size: size, state: [:], rightToLeft: rtl)
            screen.clock.uptime = { 0 }
            var menus: [[String]] = []
            screen.hear { _, args in menus.append(args.map(\.text)) }
            draw(screen)
            screen.wakeForReading()
            var strips: [Element] = []
            screen.runtime.root.forEachDescendant { if $0.kind == .segments { strips.append($0) } }
            let other = try XCTUnwrap(strips.first), tabs = try XCTUnwrap(strips.dropFirst().first)
            let before = screen.segmentFrames(of: tabs), bounds = tabs.layerFrame
            XCTAssertEqual(before.count, 3)
            XCTAssertLessThan(before.map(\.width).reduce(0, +), tabs.frame.width)
            let point = screen.layer(tabs).apply(CGPoint(x: rtl ? 14 : bounds.width - 14, y: bounds.height / 2))
            screen.hostedPointer([[.int(3), .double(point.x), .double(point.y), .double(rtl ? 1000 : -1000), .double(0), .int(0), .int(0), .bool(false), .int(0), .bool(false)]], at: point, modifiers: 0)
            draw(screen, at: 1.1)
            XCTAssertNotEqual(screen.segmentFrames(of: tabs), before)
            XCTAssertEqual(screen.segmentFrames(of: other), before)
            XCTAssertEqual(screen.opensMenu(at: point), true)
            XCTAssertEqual(menus, [["42", "2"]])
        }
    }

    func testTheGapBetweenGlassPillsHasNoMenuIndex() throws {
        hold(GlassSetting.requested, .gpui) { GlassSetting.requested = $0 }
        hold(GlassSetting.supported, { true }) { GlassSetting.supported = $0 }
        hold(GlassSetting.systemReducesTransparency, false) { GlassSetting.systemReducesTransparency = $0 }
        let document = try LoomCompiler.compile("""
        state dim = false
        ZStack {
            Segments(titles: ["One", "Two"], selected: 0, glassSize: "xl")
                .onMenu { emit("menu", segment) }.frame(width: 200, height: 60).opacity(dim ? 0.5 : 1).id("tabs")
        }.frame(width: 240, height: 120).background(.background)
        """)
        let screen = try Screen(document: document, title: "", size: size, state: [:])
        var menus: [String] = []
        screen.hear { _, args in menus += args.map(\.text) }
        _ = try captureData(size, 1, frame: { screen.frame(self.size, scale: $0, time: 1) })
        XCTAssertTrue(screen.drawsRustPage, screen.fallbackReason ?? "")
        screen.wakeForReading()
        let tabs = try element(screen, "tabs")
        let frames = screen.segmentFrames(of: tabs)
        let first = try XCTUnwrap(frames.first), last = try XCTUnwrap(frames.last)
        XCTAssertEqual(first.height, 28)
        XCTAssertEqual(last.minX - first.maxX, 5)
        let gap = CGPoint(x: first.maxX + 2, y: first.midY)
        XCTAssertEqual(screen.opensMenu(at: screen.layer(tabs).apply(gap)), true)
        XCTAssertEqual(menus, ["-1"])
        screen.runtime.set("dim", .bool(true))
        draw(screen, at: 2)
        let flat = screen.segmentFrames(of: tabs)
        XCTAssertEqual(flat.first?.height, 54)
        XCTAssertEqual(flat.first?.maxX, flat.last?.minX)
    }
}
#endif
