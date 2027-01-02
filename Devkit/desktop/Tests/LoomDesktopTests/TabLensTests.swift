@testable import LoomDesktop
@testable import LoomRenderer
import CLoomHost
import LoomCompiler
@testable import LoomCore
import XCTest

extension RustHostedPage {
    func tabLens(at time: Double) -> (frame: CGRect, size: CGSize, optics: Double, lift: Double, moves: Bool)? {
        guard var lens = observe([.string("tabLens"), .double(time)]), let frame = lens.rect(), let size = lens.size(),
              let optics = lens.double(), let lift = lens.double(), let moves = lens.byte() else { return nil }
        return (frame, size, optics, lift, moves == 1)
    }

    var hasLens: Bool { observe([.string("tabLens"), .double(0)])?.isAtEnd == false }
}

final class TabLensTests: XCTestCase {
    private let size = CGSize(width: 440, height: 100)
    private var time = 0.0

    private static let bar = """
    meta tabGroup = "tabs"
    meta tabGroupState = "group"
    state tabs = ["a", "b", "c", "d"]
    state group = ["selected": 1, "reorder": false, "hidden": false]
    state log = ""
    on tabSelect(index, dragged) {
        log = log + "s" + str(index) + (dragged ? "d" : "") + ";"
        group = [...group, "selected": index]
    }
    on tabRepeat(index) { log = log + "r" + str(index) + ";" }
    on tabReorder(from, to) { log = log + "m" + str(from) + str(to) + ";" }
    ZStack(alignment: .topLeading) {
        Rect().fill("#ffffff").frame(width: 440, height: 100)
        ZStack(alignment: .topLeading) {
            ZStack(alignment: .topLeading) {
                for i in range(count(tabs)) key tabs[i] {
                    ZStack(alignment: .topLeading) {
                        ZStack { Rect().fill("#00c000").frame(width: 24, height: 24) }.frame(width: 24, height: 24).margin(leading: 37, top: 8).id("tabs.icon." + tabs[i])
                    }.frame(width: 98, height: 40).margin(leading: 4 + i * 98, top: 4).id("tabs.item." + tabs[i])
                }
            }.id("tabs.items").frame(width: 400, height: 48)
        }.id("tabs").frame(width: 400, height: 48).glass(radius: 24).margin(leading: 20, top: 26)
    }.fillWidth().fillHeight()
    """
    private static let plain = bar.replacingOccurrences(of: ".glass(radius: 24)", with: "")
    private static let inks = "meta tabGroupInk = \"text\"\nmeta tabGroupSelectedInk = \"accent\"\n"

    override func setUpWithError() throws {
        prepareDesktopText()
        keepGlass()
        hold(TabGroup.lensEnabled, { true }) { TabGroup.lensEnabled = $0 }
        (GlassSetting.requested, GlassSetting.supported, GlassSetting.systemReducesTransparency) = (.gpui, { true }, false)
    }

    private func group(_ selected: Int, reorder: Bool = false, hidden: Bool = false) -> Value { .record(["selected": .int(selected), "reorder": .bool(reorder), "hidden": .bool(hidden)]) }

    private func open(_ source: String = bar, _ state: Value? = nil, rightToLeft: Bool = false) throws -> Screen {
        let screen = try Screen(document: LoomCompiler.compile(source), title: "", size: size, state: state.map { ["group": $0] } ?? [:], rightToLeft: rightToLeft)
        screen.clock.uptime = { 0 }
        screen.frame(size, scale: 2, time: time)
        return screen
    }

    private func item(_ index: Int, _ shift: Int = 0) -> CGPoint { CGPoint(x: 20 + 4 + 98 * index + 49 + shift, y: 50) }
    private func frame(_ screen: Screen, after pause: Double) { time += pause; screen.frame(size, scale: 2, time: time) }
    private func press(_ screen: Screen, _ p: CGPoint) throws { _ = try pictureData(screen, steps: [.mouse(1, p.x, p.y)]) }

    func testTheLensNeedsTheWishOfTheAppAndGlassThatWorks() throws {
        let cases: [(name: String, wish: Bool, wanted: GlassBackend, supported: Bool, reduced: Bool)] = [
            ("all agree", true, .gpui, true, false), ("the app does not want it", false, .gpui, true, false), ("the person switched glass off", true, .flat, true, false),
            ("the renderer has no glass", true, .gpui, false, false), ("the system reduces transparency", true, .gpui, true, true),
        ]
        for (name, wish, wanted, supported, reduced) in cases {
            TabGroup.lensEnabled = { wish }
            (GlassSetting.requested, GlassSetting.supported, GlassSetting.systemReducesTransparency) = (wanted, { supported }, reduced)
            let screen = try open()
            try press(screen, item(1))
            XCTAssertEqual(screen.hostedPage?.hasLens, name == "all agree", name)
            XCTAssertEqual(screen.hostedPage?.tabLens(at: 0) != nil, name == "all agree", name)
        }
    }

    func testABarThatIsHiddenOrGoneLetsTheIconsOfItsTabsGo() throws {
        let source = Self.inks + Self.bar.replacingOccurrences(of: "state log = \"\"", with: "state log = \"\"\nstate gone = false").replacingOccurrences(of: ".id(\"tabs\")", with: ".id(gone ? \"\" : \"tabs\")")
        for (name, value) in [("group", group(1, hidden: true)), ("gone", .bool(true))] {
            let screen = try open(source)
            weak var icon: Element?
            icon = screen.element(withId: "tabs.icon.a")
            XCTAssertNotNil(icon, name)
            screen.runtime.set(name, value)
            screen.runtime.set("tabs", .list([]))
            frame(screen, after: 1)
            XCTAssertNil(icon, name)
        }
    }

    func testTheInkLiesWhereTheTabDrawsItsIcon() throws {
        let icon = "ZStack { Rect().fill(\"#00c000\").frame(width: 24, height: 24) }.frame(width: 24, height: 24).margin(leading: 37, top: 8)"
        let sources = [
            "a picture with padding": Self.bar.replacingOccurrences(of: icon, with: "Image(\"\").frame(width: 24, height: 24).padding(leading: 6, top: 4).margin(leading: 31, top: 4)"),
            "a tab with an offset": Self.bar.replacingOccurrences(of: ".id(\"tabs.item.\"", with: ".offset(y: 6).id(\"tabs.item.\""),
        ]
        for (name, source) in sources {
            XCTAssertNotEqual(source, Self.bar, name)
            let screen = try open(Self.inks + source), page = try XCTUnwrap(screen.hostedPage)
            let icons = ["a", "b", "c", "d"].compactMap { screen.element(withId: "tabs.icon." + $0) }
            XCTAssertEqual(icons.count, 4, name)
            for icon in icons {
                var frame = try XCTUnwrap(page.observe([.string("rect"), .string(icon.style.id), .bool(true)]))
                let drawn = screen.layer(icon).apply(.zero), inked = icon.layerFrame(in: try XCTUnwrap(frame.rect())).origin
                XCTAssertEqual(inked.x, drawn.x, accuracy: 0.01, name)
                XCTAssertEqual(inked.y, drawn.y, accuracy: 0.01, name)
            }
        }
    }
}
