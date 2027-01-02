@testable import LoomDesktop
@_spi(LoomDesktop) @testable import LoomRenderer
import LoomCore
@testable import LoomNavigation
@testable import LoomUI
import XCTest

class DocumentMenuCase: DocumentsCase {
    var events: [String] = []
    let spot = CGPoint(x: 40, y: 30)

    override func setUpWithError() throws {
        prepareDesktopText()
        try super.setUpWithError()
        size = CGSize(width: 480, height: 400)
        try "".write(to: folder.appendingPathComponent("prelude.loom"), atomically: true, encoding: .utf8)
        try """
        [{"name": "ui", "summary": "Host", "functions": [
          {"name": "menu", "summary": "Menu", "kind": "action", "access": "user", "parameters": ["event", "items", "hoverEvent", "options"], "parameterTypes": ["string", "[any]", "string", "record"], "optional": 2},
          {"name": "menu", "summary": "Menu", "kind": "async", "access": "user", "parameters": ["items"], "parameterTypes": ["[any]"], "returnType": "any"}
        ]}]
        """.write(to: folder.appendingPathComponent("TelegramLibraries.json"), atomically: true, encoding: .utf8)
    }

    var menu: DocumentMenu? { Desktop.window.menu.flatMap { $0.isShown ? $0 : nil } }
    var levels: [LoomMenuPresenter.Level] { menu?.presenter.levels ?? [] }

    func open(_ source: String, rightToLeft: Bool = false, showingMenu: Bool = false) throws {
        try write("page", "import ui\n" + source)
        var options = ["--prelude", folder.appendingPathComponent("prelude.loom").path]
        if rightToLeft {
            try write("mirrored", "")
            let mock = folder.appendingPathComponent("page.mirrored.json")
            try "{\"direction\": \"rtl\"}".write(to: mock, atomically: true, encoding: .utf8)
            options += ["--mock", mock.path]
        }
        try start("page", options)
        page?.hear { [unowned self] name, arguments in events.append(([name] + arguments.map(\.text)).joined(separator: " ")) }
        draw()
        if showingMenu { openMenu() }
    }

    func page(_ items: String) -> String {
        """
        on picked(id) { emit("pick", id) }
        on opened() { emit("opened") }
        on closed() { emit("closed") }
        Rect().fillWidth().fillHeight().onMenu { ui.menu("picked", \(items), "", ["open": "opened", "close": "closed"]) }.onTap { emit("tap") }
        """
    }

    let actions = """
    ["Reply", ["title": "Info", "header": true], ["title": "Pin", "id": "pin", "enabled": false], ["title": "Mute", "id": "mute"], ["title": "Delete", "id": "delete"]]
    """

    func openMenu() {
        click(spot, button: 1)
        draw(after: 1)
    }

    func box(_ level: Int = 0) throws -> CGRect {
        let panel = try XCTUnwrap(levels.indices.contains(level) ? levels[level] : nil, "level \(level)").surface.panel
        return panel.convert(panel.bounds, to: nil)
    }

    func place(_ level: Int, _ id: String) throws -> CGRect {
        let view = try XCTUnwrap(levels.indices.contains(level) ? levels[level].content as? LoomView : nil, "level \(level)")
        return view.convert(view.rect(of: try XCTUnwrap(view.element(id: id), id)), to: nil)
    }

    func middle(_ level: Int, _ row: Int) throws -> CGPoint {
        let frame = try place(level, "menu.\(row)")
        return CGPoint(x: frame.midX, y: frame.midY)
    }

    func rest(_ seconds: Double) {
        RunLoop.main.run(until: Date(timeIntervalSinceNow: seconds))
        draw(after: seconds)
    }

    func keys(_ names: String..., modifiers: UInt32 = 0) throws {
        for name in names { try press(name, modifiers) }
    }

    func type(_ text: String, session: UInt32 = 0) {
        typeText(0, session: session, text: text)
        draw()
    }

    func titles(_ level: Int = 0) -> [String] { levels.indices.contains(level) ? levels[level].entries.map(\.title) : [] }
    func selected() -> [Int?] { levels.map(\.selected) }

    func delivered() -> [String] {
        rest(0.01)
        return events
    }
}

final class DocumentMenuTests: DocumentMenuCase {
    func testARightClickOpensTheMenuAndAPickRunsItsHandler() throws {
        try open(page(actions), showingMenu: true)
        XCTAssertEqual(titles(), ["Reply", "Info", "Pin", "Mute", "Delete"])
        XCTAssertEqual(try box().minX, spot.x + 2, accuracy: 0.5)
        XCTAssertEqual(try box().minY, spot.y, accuracy: 0.5)
        XCTAssertEqual(delivered(), ["opened"])
        for row in [1, 2] {
            click(try middle(0, row))
            XCTAssertNotNil(menu, "\(row)")
        }
        click(try middle(0, 4))
        XCTAssertNil(menu)
        openMenu()
        click(try middle(0, 0))
        XCTAssertEqual(delivered(), ["opened", "pick delete", "closed", "opened", "pick 0", "closed"])
    }

    func testAClickOutsideOnlyClosesTheMenu() throws {
        try open(page(actions), showingMenu: true)
        XCTAssertEqual(delivered(), ["opened"])
        click(try middle(0, 2))
        click(CGPoint(x: 440, y: 380))
        XCTAssertNil(menu)
        XCTAssertEqual(delivered(), ["opened", "closed"])
        click(CGPoint(x: 440, y: 380))
        XCTAssertEqual(delivered().last, "tap")
    }

    func testTheHoverIsUnderThePointerAfterTheMenuCloses() throws {
        let row = "Rect().fillWidth().frame(height: 50).hoverColor(\"text@0.1\").onMenu { ui.menu(\"picked\", [\"A\"]) }.id(\"row.\\(i)\")"
        try open("on picked(id) { }\nVStack(spacing: 0) { for i in range(0, 7) key i { \(row) } }.fillHeight(alignment: .top)")
        try XCTUnwrap(Desktop.stage).window.root.addSubview(TestSheet(frame: CGRect(x: 400, y: 0, width: 80, height: 50)))
        draw()
        for (path, id, clicks) in [([325], "row.6", false), ([325], "row.6", true), ([375], nil, false), ([375], nil, true), ([325, 25], nil, false), ([325, 25], nil, true), ([], nil, false)] as [([CGFloat], String?, Bool)] {
            openMenu()
            for y in path { move(to: CGPoint(x: 440, y: y)) }
            if path.isEmpty { mouse(3, 0, 0, 0, 1, 0) }
            if clicks, let y = path.last { click(CGPoint(x: 440, y: y)) } else { for _ in levels { try keys("escape") } }
            rest(0.1)
            XCTAssertNil(menu)
            XCTAssertEqual(page?.painter.hoverColored?.style.id, id, "\(path) \(clicks)")
        }
    }

    func testAnOpenMenuFollowsTheSystemTheme() throws {
        try open(page(actions), showingMenu: true)
        let opener = try XCTUnwrap(page.flatMap { Desktop.stage?.view(of: $0) })
        for dark in [true, false] {
            opener.theme = dark ? .dark : .light
            Desktop.window.followSystemTheme()
            draw()
            XCTAssertEqual(menu?.presenter.style.dark, dark)
            XCTAssertEqual(menu?.presenter.style.backdrop, .blur)
            XCTAssertEqual(menu.map { Double($0.presenter.style.fill.alpha) } ?? 0, dark ? 0.35 : 0.45, accuracy: 0.01)
            XCTAssertEqual(levels.map { $0.content.theme.isDark }, [dark])
        }
    }

    func testAnAwaitedMenuReturnsThePickOrNil() throws {
        try open("""
        Rect().fillWidth().fillHeight().onTap { let picked = await ui.menu([["title": "One", "id": "one"], "Two"]); emit("got", picked ?? "none") }
        """)
        click(spot)
        click(try middle(0, 1))
        click(spot)
        try keys("escape")
        XCTAssertNil(menu)
        XCTAssertEqual(delivered(), ["got 1", "got none"])
    }

    func testTheKeyboardWalksTheMenu() throws {
        try open(page(actions), showingMenu: true)
        for (key, row) in [("down", 0), ("down", 3), ("down", 4), ("up", 3), ("up", 0), ("up", 4)] {
            try keys(key)
            XCTAssertEqual(selected(), [row], key)
        }
        try keys("up", "enter")
        XCTAssertEqual(delivered(), ["opened", "pick mute", "closed"])
        openMenu()
        try keys("escape")
        XCTAssertNil(menu)
        XCTAssertEqual(delivered().suffix(2), ["opened", "closed"])
    }

    func testLettersSelectARow() throws {
        try open(page("[\"Copy\", \"Copy Link\"]"), showingMenu: true)
        for letter in ["c", "o", "p", "y"] { type(letter) }
        XCTAssertEqual(selected(), [0])
        type(" ")
        type("l")
        XCTAssertEqual(selected(), [1])
    }

    func testTextGoesToTheMenuAndNotToTheFieldUnderIt() throws {
        try open("""
        state text = ""
        on picked(id) { emit("pick", id) }
        VStack(spacing: 0) {
            TextField("Name", text: $text).id("name").frame(width: 200, height: 40)
            Rect().fillWidth().fillHeight().onMenu { ui.menu("picked", ["One", "Two"]) }
        }
        """)
        try tap("name")
        let session = try XCTUnwrap(page?.editorSession)
        type("a", session: session)
        click(CGPoint(x: 200, y: 200), button: 1)
        XCTAssertTrue(try XCTUnwrap(Desktop.stage).takesPaste())
        typeText(4, session: session, text: "TEST123")
        type("t", session: session)
        XCTAssertEqual(page?.runtime.value(of: "text"), .string("a"))
        XCTAssertEqual(selected(), [1])
        try keys("backspace", "delete", "escape")
        XCTAssertNil(menu)
        type("b", session: session)
        XCTAssertEqual(page?.runtime.value(of: "text"), .string("ab"))
    }

    func testTheMenuStaysInsideTheWindowScrollsAndClosesWhenTheSizeChanges() throws {
        try open(page("map(range(40), i => \"Row \" + str(i))"))
        click(CGPoint(x: 470, y: 390), button: 1)
        let window = CGRect(origin: .zero, size: size)
        XCTAssertEqual(try box().intersection(window), try box())
        XCTAssertGreaterThan(try box().height, 300, "the menu may use the height of the window")
        try keys("up")
        rest(0.5)
        XCTAssertEqual(selected(), [39])
        XCTAssertTrue(try box().insetBy(dx: -1, dy: -1).contains(try place(0, "menu.39")))
        size.height = 300
        draw()
        XCTAssertNil(menu)
        XCTAssertEqual(delivered(), ["opened", "closed"])
    }

    func testAPressCanDragToAnItem() throws {
        try open("""
        on picked(id) { emit("pick", id) }
        Rect().fillWidth().fillHeight().tapOnPress().onTap { ui.menu("picked", ["One", "Two"]) }
        """)
        mouse(1, 40, 30, 0, 1, 0)
        draw()
        let row = try middle(0, 1)
        mouse(0, Float(row.x), Float(row.y), 1, 1, 0)
        mouse(2, Float(row.x), Float(row.y), 0, 1, 0)
        XCTAssertEqual(delivered(), ["pick 1"])
        XCTAssertNil(menu)
    }

    func testLosingTheWindowFocusClosesTheMenu() throws {
        let active = Screen.isWindowActive
        defer { Screen.isWindowActive = active }
        var isActive = true
        Screen.isWindowActive = { isActive }
        try open(page("[\"One\"]"), showingMenu: true)
        XCTAssertNotNil(menu)
        isActive = false
        draw()
        XCTAssertNil(menu)
        XCTAssertEqual(delivered(), ["opened", "closed"])
    }

    func testAControlWithTheFocusOpensTheMenuAtItsMiddleAndKeepsTheFocus() throws {
        try open("""
        on picked(id) { emit("pick", id) }
        ZStack(alignment: .topLeading) { Rect().frame(width: 60, height: 40).margin(leading: 20, top: 10).onTap { ui.menu("picked", ["One", "Two"]) }.id("more") }
        """)
        for name in ["space", "enter"] {
            if page?.focused == nil { try keys("tab") }
            try keys(name)
            XCTAssertEqual(try box().minX, 52, accuracy: 0.5)
            XCTAssertEqual(try box().minY, 30, accuracy: 0.5)
            try keys("down", "down", "enter")
            XCTAssertNil(menu)
            XCTAssertEqual(page?.focused?.style.id, "more")
        }
        XCTAssertEqual(delivered(), ["pick 1", "pick 1"])
    }

    func testAMenuEndsWhatThePageWasDoingAndTheWheelStaysInIt() throws {
        try open("""
        state value = 0
        VStack(spacing: 0) {
            Slider(value, min: 0, max: 100, lineWidth: 3).linear(["live": false]).frame(width: 400, height: 40).onChange { value = newValue }.onScrub { emit("scrub", phase) }
            ScrollView { Rect().frame(width: 400, height: 3000) }.id("list")
        }
        """)
        mouse(1, 100, 20, 0, 1, 0)
        mouse(0, 200, 20, 1, 0, 0)
        events = []
        XCTAssertNotNil(DocumentMenu.show((0..<60).map { .string("Row \($0)") }, from: try XCTUnwrap(page), picked: { _ in }))
        XCTAssertEqual(events, ["scrub end"])
        draw(after: 1)
        mouse(0, 300, 20, 1, 0, 0)
        mouse(2, 300, 20, 0, 1, 0)
        XCTAssertEqual(events.filter { $0 != "scrub hover" }, ["scrub end"])
        let list = try XCTUnwrap(page?.element(withId: "list")), inside = try box()
        for x in [inside.midX, 460] { scroll(Float(x), 200, 0, -40, true) }
        draw()
        XCTAssertEqual(list.scrollOffset.y, 0)
        try keys("escape")
        draw(after: 1)
        scroll(300, 200, 0, -40, true)
        draw()
        XCTAssertEqual(list.scrollOffset.y, 40)
    }

    func testTheMenuLiesOverThePageUnderATitleBar() throws {
        hold(DesktopStage.frameInset, { _, _ in 37 }) { DesktopStage.frameInset = $0 }
        try open(page("[\"One\", \"Two\"]"))
        let p = CGPoint(x: 60, y: 120)
        click(p, button: 1)
        XCTAssertEqual(try box().minY, p.y, accuracy: 0.5)
        click(try middle(0, 1))
        XCTAssertEqual(delivered(), ["opened", "pick 1", "closed"])
        click(CGPoint(x: 60, y: 399), button: 1)
        XCTAssertEqual(try box().maxY, 380, accuracy: 0.5)
        try keys("escape")
        draw(after: 1)
        try open(page("[" + (0..<40).map { "\"Row \($0)\"" }.joined(separator: ", ") + "]"))
        click(p, button: 1)
        XCTAssertGreaterThanOrEqual(try box().minY, 37)
    }
}

final class DocumentMenuRowsTests: DocumentMenuCase {
    private func texts(_ level: Int = 0) -> [String] {
        var found: [String] = []
        guard levels.indices.contains(level) else {
            XCTFail("no menu level \(level)")
            return found
        }
        (levels[level].content as? LoomView)?.runtime.root.forEachDescendant { if $0.kind == .text { found.append($0.style.text) } }
        return found
    }

    func testAListOfChoicesLiesOverItsControlWithTheCheckedRow() throws {
        try open("Rect().fillWidth().fillHeight()")
        let area = CGRect(x: 100, y: 150, width: 220, height: 26), stage = try XCTUnwrap(Desktop.stage), pane = LoomHostView(frame: area)
        stage.window.root.addSubview(pane)
        var picked: [Int?] = []
        for (count, checked) in [(3, 1), (3, nil), (60, 58)] as [(Int, Int?)] {
            let rows = (0..<count).map { DocumentMenu.Row(title: "Choice \($0)", isEnabled: true, isHeader: false, isChecked: $0 == checked) }
            XCTAssertNotNil(DocumentMenu.show(rows, from: nil, over: pane, in: Desktop.window, covering: area, picked: { picked.append($0) }))
            draw()
            XCTAssertEqual(selected(), [checked ?? 0])
            XCTAssertTrue(CGRect(origin: .zero, size: size).contains(try box()))
            XCTAssertTrue(try box().insetBy(dx: -1, dy: -1).contains(try place(0, "menu.\(checked ?? 0)")))
            guard count == 3 else { continue }
            XCTAssertEqual(try box().minX, area.minX, accuracy: 0.5)
            XCTAssertEqual(try box().width, area.width, accuracy: 0.5)
            XCTAssertEqual(try place(0, "menu.\(checked ?? 0)").midY, area.midY, accuracy: 0.6)
            try keys("down", "enter")
        }
        pane.removeFromSuperview()
        rest(0.1)
        XCTAssertNil(menu, "a menu goes with the view that opened it")
        XCTAssertEqual(picked, [2, 1, nil])
    }

    func testALongTitleIsCutInTheRowAndWholeInTheMenu() throws {
        let long = "This is a deliberately long menu item title that exceeds thirty characters"
        try open(page("[[\"title\": \"\(long)\", \"id\": \"a\"]]"), showingMenu: true)
        XCTAssertEqual(texts(), [String(long.prefix(27)) + "..."])
        XCTAssertEqual(titles(), [long])
        click(try middle(0, 0))
        XCTAssertEqual(delivered().suffix(2), ["pick a", "closed"])
    }

    func testAScreenReaderReadsTheMenuInsteadOfThePage() throws {
        try open("""
        on picked(id) { emit("pick", id) }
        HStack { Text("Ann") }.onTap { }.onMenu {
            ui.menu("picked", ["Reply", ["title": "Delete", "enabled": false], ["title": "More", "id": "more", "checked": true], ["title": "Reactions", "header": true]])
        }
        """)
        let root = try XCTUnwrap(Desktop.screen)
        func nodes() -> [Access.Node] { root.accessNodes().filter { !$0.label.isEmpty } }
        func node(_ label: String) throws -> Access.Node { try XCTUnwrap(nodes().first { $0.label == label }, label) }
        func perform(_ label: String, _ action: Access.Action) throws {
            let node = try node(label)
            (node.screen ?? root).perform(node, action, value: .nan, text: "")
            draw()
        }
        try perform("Ann", .menu)
        XCTAssertEqual(nodes().map(\.label), ["Reply", "Delete", "More", "Reactions"])
        XCTAssertEqual(nodes().map(\.role), [.menuItem, .menuItem, .menuItem, .text])
        XCTAssertEqual(nodes().map(\.enabled), [true, false, true, true])
        XCTAssertEqual(try node("More").selected, true)
        XCTAssertEqual(nodes().filter(\.focused).map(\.label), [])
        try keys("down")
        XCTAssertEqual(nodes().filter(\.focused).map(\.label), ["Reply"])
        try perform("More", .press)
        XCTAssertNil(menu)
        XCTAssertEqual(delivered().last, "pick more")
        rest()
        XCTAssertEqual(nodes().map(\.label), ["Ann"])
    }
}
