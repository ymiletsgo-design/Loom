import CLoomHost
@testable import LoomRenderer
@testable import LoomCore

final class TokenTests: DesktopTextTestCase {
    override var size: CGSize { CGSize(width: 300, height: 200) }

    private func openTokens(_ field: String, people: Int = 3, named: Bool = true, query: String = "", rightToLeft: Bool = false,
                            focused: Bool = false, below: String = "", state: String = "") throws -> Screen {
        let screen = try open("""
        state people = \(list(people, named: named))
        state query = "\(query)"
        \(state)
        on add(id) { people = people + [["id": id, "title": "Added"]] }
        on drop(id) { people = filter(people, p => p.id != id) }
        on replace(id, text) { people = people + [["id": id, "title": "Added"]]; query = text }
        on read() { emit("query", query) }
        VStack(spacing: 0, alignment: .leading) {
            \(field)
                .onRemove { emit("remove", id == nil ? "nil" : id); people = filter(people, p => p.id != id) }
                .onChange { emit("change", newValue) }
            \(below)
            Spacer()
        }
        """, rightToLeft: rightToLeft)
        if focused { screen.focus(on: "t") }
        return screen
    }

    private func list(_ people: Int, named: Bool = true) -> String {
        "[" + (0..<people).map { "[\"id\": \($0 + 1), \"title\": \"\(named ? "P\($0 + 1)" : "")\"]" }.joined(separator: ", ") + "]"
    }

    private static let plain = "TokenField(\"Find\", text: $query, tokens: people).id(\"t\")"

    private func press(_ screen: Screen, _ keys: String..., modifiers: UInt32 = 0, selects: [String]? = nil, line: UInt = #line) {
        for key in keys {
            screen.key(key, modifiers: modifiers)
            screen.frame(size, scale: 1, time: 0)
        }
        if let selects { XCTAssertEqual(selected(screen), selects, line: line) }
    }

    private func send(_ screen: Screen, _ name: String, _ arguments: [Value] = []) {
        screen.send(name, arguments)
        screen.frame(size, scale: 1, time: 0)
    }

    private func tokens(_ screen: Screen) -> [Access.Node] { screen.accessNodes().filter { $0.role == .button } }
    private func selected(_ screen: Screen) -> [String] { tokens(screen).filter { $0.selected == true }.map(\.label) }
    private func field(_ screen: Screen) throws -> Access.Node { try XCTUnwrap(screen.accessNodes().first { $0.role == .field }) }

    private func frame(_ screen: Screen, _ index: Int) -> CGRect { tokens(screen).dropFirst(index).first?.frame ?? .zero }

    private func point(_ screen: Screen, _ index: Int, clear: Bool = false) -> CGPoint {
        let frame = frame(screen, index)
        return CGPoint(x: clear ? frame.maxX - 14.5 : frame.minX + 4, y: frame.midY)
    }

    private func chips(_ screen: Screen, at time: Double? = nil, in bounds: CGSize? = nil, scale: Double = 1) throws -> [LoomPresentedChip] {
        if let time { screen.frame(bounds ?? size, scale: scale, time: time) }
        let handle = try XCTUnwrap(screen.hostedPage?.handle)
        var items: [LoomPresentedChip] = []
        while case let chip = loom_host_page_chip(handle, UInt32(items.count)), chip.part != 0 { items.append(chip) }
        XCTAssertFalse(items.isEmpty)
        return items
    }

    private func hitToken(_ screen: Screen, _ point: CGPoint) throws -> UInt64? {
        var known: [ObjectIdentifier: [Value]] = [:]
        let way = try XCTUnwrap(screen.runtime.pagePath(to: try element(screen, "t"), &known))
        var hit = try XCTUnwrap(screen.hostedPage?.observe([.string("tokenAt"), .list(way), .double(point.x), .double(point.y)]))
        return hit.byte() == nil ? nil : try XCTUnwrap(hit.integer(8))
    }
    func testTokenMotionWakesOnlyWhileMovingAndShakesTheFailedPart() throws {
        hold(LoomStandardLibrary.reduceMotionOverride, false) { LoomStandardLibrary.reduceMotionOverride = $0 }
        let screen = try openTokens(#"TokenField("Find", text: $query, tokens: people, failed: query == "bad" ? [2] : []).id("t")"#)
        func wake(_ time: Double? = nil) throws -> Double { try XCTUnwrap(chips(screen, at: time).first).wake }
        XCTAssertEqual(try wake(), .infinity)
        send(screen, "drop", [.int(1)])
        XCTAssertEqual(tokens(screen).map(\.label), ["P2", "P3"])
        XCTAssertEqual(try wake(), 1.0 / 60)
        XCTAssertEqual(try wake(1), .infinity)
        screen.show(["query": .string("bad")])
        let failed = try chips(screen, at: 2)
        XCTAssertEqual(failed.map(\.id), [2, 3])
        for token in failed { XCTAssertEqual(token.shake.isNaN ? nil : token.shake, token.id == 2 ? -3 : nil) }
        XCTAssertEqual(try wake(3), .infinity)
        let retired = point(screen, 1)
        screen.send("drop", [.int(3)])
        XCTAssertEqual(try wake(4), 1.0 / 60)
        XCTAssertNil(try hitToken(screen, retired))
        XCTAssertEqual(try wake(4.21), .infinity)
    }

    func testTokenMotionRetargetsAcrossRows() throws {
        hold(LoomStandardLibrary.reduceMotionOverride, false) { LoomStandardLibrary.reduceMotionOverride = $0 }
        for reduced in [false, true] {
            LoomStandardLibrary.reduceMotionOverride = reduced
            let screen = try openTokens(Self.plain, people: 8, named: false), before = tokens(screen)
            func chip(_ id: Int64, at time: Double? = nil) throws -> LoomPresentedChip { try XCTUnwrap(chips(screen, at: time, scale: 2).first { $0.id == id }) }
            screen.send("drop", [.int(1)])
            send(screen, "add", [.int(9)])
            XCTAssertEqual(try chips(screen).filter(\.leaving).map(\.id), [1])
            XCTAssertEqual(try chip(9).scale, reduced ? 1 : 0.6)
            XCTAssertEqual(try chip(9).opacity, 0)
            XCTAssertEqual(try hitToken(screen, CGPoint(x: 10, y: 10)), 2)
            screen.wear(Palette(isDark: true))
            XCTAssertEqual(try chip(1, at: 0.07).scale < 1, !reduced)
            XCTAssertEqual(try chip(1).opacity, 1 - (try chip(9).opacity), accuracy: 0.001)
            let point = try chip(8)
            XCTAssertTrue(point.y > frame(screen, 6).minY && point.y < before[7].frame.minY)
            screen.send("drop", [.int(2)])
            XCTAssertEqual(try [chip(8, at: 0.07).x, chip(8).y], [point.x, point.y])
            XCTAssertEqual(try chips(screen, at: reduced ? 0.28 : 0.6, scale: 2).first?.wake, .infinity)
        }
    }

    func testTokensFollowTheWidthOfTheFieldWithoutMotion() throws {
        let screen = try openTokens(Self.plain, people: 8, named: false), narrow = CGSize(width: 180, height: 200)
        let wide = tokens(screen).map(\.frame)
        XCTAssertEqual(try chips(screen, at: 1, in: narrow).last?.wake, .infinity)
        XCTAssertNotEqual(tokens(screen).map(\.frame), wide)
        screen.send("drop", [.int(1)])
        XCTAssertEqual(try chips(screen, at: 1, in: narrow).first { $0.id == 8 }?.moving, true)
        XCTAssertEqual(try chips(screen, at: 1.07).first { $0.id == 8 }?.moving, false)
        XCTAssertEqual(try chips(screen).filter(\.leaving).map(\.id), [1])
    }

    func testTokenMotionEndsWithItsWindow() throws {
        let other = try openTokens(Self.plain)
        weak var fading: RustHostedPage?
        do {
            let screen = try openTokens(Self.plain, people: 40, named: false)
            send(screen, "drop", [.int(1)])
            fading = screen.hostedPage
            XCTAssertEqual(try chips(screen).filter(\.leaving).map(\.id), [1])
            XCTAssertEqual(try chips(other, at: 0.05).first?.wake, .infinity)
        }
        XCTAssertNil(fading)
    }

    func testTheCaretFollowsTheTokens() throws {
        func caret(_ screen: Screen) throws -> CGRect {
            screen.focus(on: "t")
            return try XCTUnwrap(screen.caret(XCTUnwrap(screen.typedField).session, 0..<0))
        }
        for people in [3, 8] {
            let screen = try openTokens(Self.plain, people: people), page = try open("VStack { Text(\"Hg\").font(size: 13).id(\"line\") }"), line = try XCTUnwrap(page.element(withId: "line"))
            let drop = try XCTUnwrap(page.painted(line).letters.first).rect.midY - line.frame.height / 2, caret = try caret(screen), last = frame(screen, people - 1)
            XCTAssertEqual(caret.minX, last.maxX + 10, accuracy: 0.01)
            XCTAssertEqual(caret.midY, last.midY + drop, accuracy: 0.01)
        }
        let screen = try openTokens(Self.plain, rightToLeft: true)
        XCTAssertEqual(try caret(screen).maxX, frame(screen, 2).minX - 10, accuracy: 0.01)
    }

    private func embedded(takesFocus: Bool) throws -> (Screen, Screen) {
        let window = try open("VStack(spacing: 0) { TextField(\"Outer\").id(\"outer\"); Media(\"screen:child\").frame(width: 300, height: 100)\(takesFocus ? "" : ".takesFocus(false)") }")
        let child = try openTokens(Self.plain)
        window.embedded = { $0 == "screen:child" ? child : nil }
        window.frame(size, scale: 1, time: 0)
        XCTAssertTrue(window.focus(on: "outer"))
        return (window, child)
    }

    private func overflowing(_ source: String) throws -> Screen {
        try open("state people = \(list(40, named: false))\nstate query = \"\"\n\(source)")
    }


    private func row(beside view: String) throws -> Screen {
        try overflowing("ScrollView(axis: .horizontal) { \(Self.plain).frame(width: 300)\n\(view) }.id(\"row\")")
    }

    func testAScreenThatDeclinesFocusSelectsNoToken() throws {
        let (window, child) = try embedded(takesFocus: false)
        try pressLed(window, [point(window, 1)], size) {
            XCTAssertEqual(self.selected(window), [])
            XCTAssertFalse(child.editing)
            XCTAssertEqual(window.accessNodes().filter(\.focused).map(\.label), ["Outer"])
        }
    }

    func testAPressedTokenOfAnEmbeddedScreenTakesTheKeyboard() throws {
        let (window, _) = try embedded(takesFocus: true)
        let token = try XCTUnwrap(tokens(window).first)
        window.described[Screen.Described(id: token.id, part: token.part)] = token
        window.perform(token.id, part: token.part, action: Access.Action.press.rawValue, value: .nan, text: "")
        press(window, "backspace")
        XCTAssertEqual(events, ["remove 1"])
    }
}
