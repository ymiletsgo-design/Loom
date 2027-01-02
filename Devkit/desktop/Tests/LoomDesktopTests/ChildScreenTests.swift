@testable import LoomDesktop
@testable import LoomRenderer
import LoomCompiler
import LoomCore
import XCTest

final class ChildScreenTests: DesktopTextTestCase {
    override var size: CGSize { CGSize(width: 200, height: 300) }
    private let childCard = "VStack(spacing: 0) { Media(\"screen:child\").fillWidth().id(\"card\") }"

    private func draw(_ screen: Screen, scale: Double = 1) { screen.frame(size, scale: scale, time: 0) }

    private func frame(_ id: String, in screen: Screen) throws -> CGRect { try LoomDesktopTests.element(screen, id).frame }

    func testReplacingMessagesReleasesTheOpeningList() throws {
        let document = try LoomCompiler.compile("state messages = []\nRect()")
        weak var first: LoomParsedSpans?
        let screen: Screen
        do {
            let message = LoomParsedSpans(plain: "First")
            first = message
            screen = try Screen(document: document, title: "", size: size, state: ["messages": .list([.spans(message)])])
        }
        XCTAssertEqual(screen.runtime.value(of: "messages")?.asList?.count, 1)
        screen.runtime.set("messages", .list([]))
        draw(screen)
        XCTAssertNil(first)
        XCTAssertEqual(screen.runtime.value(of: "messages"), .list([]))
    }

    func testOpeningArgumentsStillSupplyMetadataAfterAChange() throws {
        let document = try LoomCompiler.compile("state amount = 100\nmeta width = amount\nRect()")
        let screen = try Screen(document: document, title: "", size: size, state: ["amount": .int(200)])
        screen.runtime.set("amount", .null)
        XCTAssertEqual(screen.meta("width"), .int(200))
    }

    func testAnEmbeddedScreenKeepsTheRoundedCornersOfItsMedia() throws {
        let window = try make("ZStack { Media(\"child\").frame(width: 80, height: 80).cornerRadius(40) }.fillWidth().fillHeight().background(\"#ffffff\")")
        let child = try make("Rect().fill(\"#000000\").fillWidth().fillHeight()")
        window.embedded = { _ in child }
        let picture = try XCTUnwrap(TestPNG.decode(film(window, size, 1, steps: 0) { _ in }))
        XCTAssertEqual([picture.rgb(62, 112).r, picture.rgb(100, 150).r], [255, 0])
    }

    func testANoticeStaysForItsTimeInAWindowThatHasBeenOpenForLonger() throws {
        let window = try make("state shown = false\nVStack { if shown { Media(\"screen:notice\").frame(width: 200, height: 100) } }")
        let notice = try make("state closed = false\non appear() { after(5) { closed = true } }\nText(\"Copied\")")
        window.embedded = { $0 == "screen:notice" ? notice : nil }
        for time in [0.0, 60] { window.frame(size, scale: 1, time: time) }
        notice.send("appear")
        window.show(["shown": .bool(true)])
        for (time, closed) in [(60.0, false), (64.9, false), (65.1, true)] {
            window.frame(size, scale: 1, time: time)
            XCTAssertEqual(notice.runtime.value(of: "closed"), .bool(closed), "\(time)")
        }
    }

    func testControlsOfAnEmbeddedScreenStopWhileTheViewAroundItIsBusy() throws {
        let window = try make("state waiting = false\nVStack { Media(\"screen:child\").frame(width: 200, height: 300) }.busy(waiting)")
        let child = try make("""
        VStack(spacing: 0, alignment: .leading) {
            Button("Send") { emit("tap") }.onLongPress { emit("hold") }.frame(width: 200, height: 100)
            Slider(0, min: 0, max: 100).onChange { emit("change") }.frame(width: 200, height: 100)
        }
        """)
        var events: [String] = []
        child.hear { name, _ in events.append(name) }
        window.embedded = { $0 == "screen:child" ? child : nil }
        window.clock.uptime = { 0 }
        child.clock.uptime = { 0 }
        var time = 0.0
        func draw(waiting: Bool) {
            time += 0.1
            window.show(["waiting": .bool(waiting)])
            window.frame(size, scale: 1, time: time)
        }
        for waiting in [false, true] {
            let button = CGPoint(x: 100, y: 50)
            for (pause, expected) in [(0.0, "tap"), (1, "hold")] {
                draw(waiting: false)
                events = []
                window.down(button, button: 0, clicks: 1, modifiers: 0)
                draw(waiting: waiting)
                time += pause
                draw(waiting: waiting)
                window.up(button, button: 0, clicks: 1, modifiers: 0)
                XCTAssertEqual(events, waiting ? [] : [expected])
            }
            draw(waiting: false)
            window.down(CGPoint(x: 20, y: 150), button: 0, clicks: 1, modifiers: 0)
            draw(waiting: waiting)
            events = []
            window.move(CGPoint(x: 150, y: 150), held: true)
            window.up(CGPoint(x: 150, y: 150), button: 0, clicks: 1, modifiers: 0)
            XCTAssertEqual(events.isEmpty, waiting)
            draw(waiting: false)
            child.key("tab", modifiers: 0)
            XCTAssertNotNil(child.focused)
            draw(waiting: waiting)
            events = []
            XCTAssertTrue(window.takes("enter", modifiers: 0))
            XCTAssertEqual(events, waiting ? [] : ["tap"])
            child.unfocus()
        }
    }

    func testFieldsOfStateAreWrittenIntoTheChildWhenTheyChange() throws {
        let window = try make("""
        state name = "Alpha"
        state count = 1
        Media("screen:child", state: ["title": name, "count": count, "unknown": 5]).frame(width: 200, height: 80)
        """)
        let child = try make("state title = \"\"\nstate count = 0\nstate own = 7\nText(title)")
        window.embedded = { $0 == "screen:child" ? child : nil }
        draw(window)
        XCTAssertEqual(child.runtime.value(of: "title"), .string("Alpha"))
        XCTAssertEqual(child.runtime.value(of: "count"), .int(1))
        child.runtime.set("title", .string("typed"))
        child.runtime.set("own", .int(8))
        draw(window)
        XCTAssertEqual(child.runtime.value(of: "title"), .string("typed"))
        window.runtime.set("count", .int(2))
        draw(window)
        XCTAssertEqual(child.runtime.value(of: "count"), .int(2))
        XCTAssertEqual(child.runtime.value(of: "title"), .string("typed"))
        XCTAssertEqual(child.runtime.value(of: "own"), .int(8))
        window.runtime.set("name", .string("Beta"))
        draw(window)
        XCTAssertEqual(child.runtime.value(of: "title"), .string("Beta"))
    }

    func testAnotherChildGetsEveryField() throws {
        let window = try make("Media(\"screen:child\", state: [\"title\": \"Alpha\"]).frame(width: 200, height: 80)")
        let source = "state title = \"\"\nText(title)", first = try make(source), second = try make(source)
        window.embedded = { _ in first }
        draw(window)
        XCTAssertEqual(first.runtime.value(of: "title"), .string("Alpha"))
        window.embedded = { _ in second }
        draw(window)
        XCTAssertEqual(second.runtime.value(of: "title"), .string("Alpha"))
    }

    func testAStillWindowWritesNothing() throws {
        let window = try make("""
        state ratio = 0
        VStack(spacing: 0) {
            Media("screen:child", state: ["value": 1]).frame(width: 200, height: 80)
            Media("screen:child", state: ["value": ratio]).frame(width: 200, height: 80)
        }
        """)
        let child = try make("state value = 0\nstate writes = 0\nRect().onChange(of: value) { writes = writes + 1 }")
        window.embedded = { _ in child }
        window.runtime.set("ratio", .double(.nan))
        draw(window)
        draw(window)
        let writes = try XCTUnwrap(child.runtime.value(of: "writes")?.asInt)
        XCTAssertGreaterThan(writes, 0)
        for _ in 0..<5 { draw(window) }
        XCTAssertEqual(child.runtime.value(of: "writes"), .int(writes))
    }

    func testAFieldThatIsNotANumberIsNotWrittenAgainWithItsNeighbour() throws {
        let window = try make("""
        state ratio = 0
        state count = 1
        Media("screen:child", state: ["ratio": ratio, "point": [ratio, 1], "count": count]).frame(width: 200, height: 80)
        """)
        let child = try make("state ratio = 0\nstate point = []\nstate count = 0\nText(str(count))")
        window.embedded = { _ in child }
        window.runtime.set("ratio", .double(.nan))
        draw(window)
        child.runtime.set("ratio", .double(0.5))
        child.runtime.set("point", .null)
        window.runtime.set("count", .int(2))
        draw(window)
        XCTAssertEqual(child.runtime.value(of: "count"), .int(2))
        XCTAssertEqual(child.runtime.value(of: "ratio"), .double(0.5))
        XCTAssertEqual(child.runtime.value(of: "point"), .null)
    }

    func testAChildWithoutAHeightIsAsTallAsItsDocument() throws {
        let window = try make("""
        state rows = 2
        VStack(spacing: 0) { Media("screen:child", state: ["rows": rows]).fillWidth().id("card"); Rect().frame(height: 10).id("below") }
        """)
        let child = try make("""
        state rows = 0
        VStack(spacing: 0) { for i in range(rows) { Rect().fillWidth().frame(height: 40) } }.fillWidth()
        """)
        draw(window)
        XCTAssertEqual(try frame("card", in: window).height, 0)
        window.embedded = { $0 == "screen:child" ? child : nil }
        draw(window)
        XCTAssertEqual(try frame("card", in: window).size, CGSize(width: 200, height: 80))
        XCTAssertEqual(child.size, CGSize(width: 200, height: 80))
        window.runtime.set("rows", .int(3))
        draw(window)
        XCTAssertEqual(try frame("card", in: window).height, 120)
        XCTAssertEqual(try frame("below", in: window).minY - frame("card", in: window).minY, 120)
        XCTAssertEqual(child.size.height, 120)
        window.embedded = nil
        draw(window)
        XCTAssertEqual(try frame("card", in: window).height, 0)
    }

    func testAChildWrapsItsTextAtTheWidthOfItsPlace() throws {
        let window = try make("VStack { Media(\"screen:child\", state: [\"title\": \"one two three four five six seven eight nine ten\"]).frame(width: 80) }")
        let child = try make("state title = \"\"\nVStack { Text(title).lineLimit(20).id(\"title\") }")
        window.embedded = { _ in child }
        draw(window)
        let title = try LoomDesktopTests.element(child, "title"), lines = try child.letters(title, 0..<48)
        XCTAssertGreaterThan(lines.count, 2)
        XCTAssertEqual(child.size.width, 80)
        XCTAssertGreaterThanOrEqual(child.size.height, try XCTUnwrap(lines.last).maxY)
    }

    func testAChildIsMeasuredAgainWhenItsTextChanges() throws {
        let long = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen"
        let window = try make("""
        state name = "A"
        VStack(spacing: 0) { Media("screen:child", state: ["title": name]).fillWidth().id("card"); Rect().frame(height: 10).id("below") }
        """)
        let child = try make("state title = \"\"\nVStack(spacing: 0) { Text(title).lineLimit(10) }.fillWidth()")
        window.embedded = { _ in child }
        draw(window)
        let line = try frame("card", in: window).height
        XCTAssertGreaterThan(line, 0)
        for (name, grows) in [(long, true), ("A", false), (long, true)] {
            window.runtime.set("name", .string(name))
            draw(window)
            let card = try frame("card", in: window)
            if grows { XCTAssertGreaterThan(card.height, line * 1.5) } else { XCTAssertEqual(card.height, line) }
            XCTAssertEqual(try frame("below", in: window).minY, card.maxY)
            XCTAssertEqual(child.size.height, card.height)
        }
    }

    func testAChildThatFillsItsPlaceKeepsTheSizeOfThePlace() throws {
        let sources: [(place: String, card: CGSize)] = [
            ("VStack(spacing: 0) { Media(\"screen:child\").fillWidth().fillHeight().id(\"card\"); Rect().frame(height: 100) }", CGSize(width: 200, height: 200)),
            ("VStack(spacing: 0) { Media(\"screen:child\").fillWidth().grow().id(\"card\"); Rect().frame(height: 100) }", CGSize(width: 200, height: 200)),
            ("VStack(spacing: 0) { Media(\"screen:child\").fillWidth().aspect(2).id(\"card\"); Rect().frame(height: 100) }", CGSize(width: 200, height: 100)),
            ("ScrollView { VStack(spacing: 0) { Media(\"screen:child\").fillWidth().fillHeight().id(\"card\") } }", CGSize(width: 200, height: 600)),
            ("VStack { HStack(spacing: 0) { Media(\"screen:child\").grow().id(\"card\"); Rect().frame(width: 50, height: 10) } }", CGSize(width: 150, height: 600)),
        ]
        for (place, card) in sources {
            let window = try make(place), child = try make("ScrollView { Rect().fillWidth().frame(height: 600) }.id(\"feed\")")
            window.embedded = { _ in child }
            draw(window)
            XCTAssertEqual(try frame("card", in: window).size, card, place)
        }
    }

    func testAChildWithAListHasTheHeightOfItsRows() throws {
        for height in [20, 100] {
            let window = try make("VStack(spacing: 0) { Media(\"screen:child\", state: [\"rows\": 3]).fillWidth().id(\"card\") }")
            let child = try make("""
            state rows = 0
            List(spacing: 0) { for i in range(rows) key i { Rect().fillWidth().frame(height: \(height)) } }.fillWidth()
            """)
            window.embedded = { _ in child }
            draw(window)
            XCTAssertEqual(try frame("card", in: window).height, CGFloat(height * 3))
        }
    }

    func testAChildInsideAChildChangesTheHeightOfBoth() throws {
        let inner = try make("Rect().fillWidth().frame(height: 100)")
        for above in [0, 2000] {
            let window = try make("ScrollView { VStack(spacing: 0) { Rect().frame(height: \(above)); \(childCard) } }"), child = try make(childCard)
            window.embedded = { _ in child }
            for page in [nil, inner, nil] {
                child.embedded = page.map { page in { _ in page } }
                draw(window)
                XCTAssertEqual(try frame("card", in: window).height, page == nil ? 0 : 100, "\(above)")
            }
        }
    }

    func testAChildIsMeasuredAtTheScaleOfTheWindow() throws {
        let window = try make(childCard), child = try make(childCard)
        let inner = try make("import theme\nstate scale = 0 from theme.scale()\nRect().fillWidth().frame(height: scale * 50)")
        window.embedded = { _ in child }
        child.embedded = { _ in inner }
        draw(child, scale: 2)
        for scale in [1.0, 2.0, 1.0] {
            draw(window, scale: scale)
            XCTAssertEqual(try frame("card", in: window).height, CGFloat(scale * 50))
        }
    }

    func testAnOpenChildTakesTheFontSizesOfItsNewParent() throws {
        let folder = try temporaryFolder()
        let page = folder.appendingPathComponent("page.loom")
        try childCard.write(to: page, atomically: true, encoding: .utf8)
        var large = Palette(isDark: false)
        large.adopt([:], fonts: large.fonts.merging(["body": (40, "regular")]) { $1 })
        let source = "VStack(spacing: 0) { Text(\"Title\").id(\"title\") }.fillWidth()"
        func title(_ child: Screen) throws -> CGRect {
            let window = try Screen(Options([page.path]))
            window.wear(large)
            window.embedded = { _ in child }
            draw(window)
            XCTAssertEqual(try frame("card", in: window).height, child.size.height)
            return try frame("title", in: child)
        }
        let open = try self.open(source)
        let small = try frame("title", in: open).height, fresh = try title(self.open(source))
        XCTAssertGreaterThan(fresh.height, small * 2)
        XCTAssertEqual(try title(open), fresh)
        XCTAssertEqual(open.size.height, fresh.height)
        XCTAssertEqual(open.session.engine.measurePage(open.runtime, CGSize(width: size.width, height: .infinity)).height, fresh.height)
    }

    func testAChildFollowsTheThemeOfItsParentAndKeepsItsState() throws {
        let media = "Media(\"screen:child\").frame(width: 200, height: 80)"
        let window = try make(media), child = try make("state taps = 0\n\(media)")
        let inner = try make("meta background = \"card\"\nmeta tokens = [\"card\": \"accent\"]\nRect()")
        window.embedded = { _ in child }
        child.embedded = { _ in inner }
        draw(window)
        let light = (child.background, inner.background)
        child.runtime.set("taps", .int(3))
        window.wear(Palette(isDark: true))
        draw(window)
        let dark = Palette(isDark: true)
        XCTAssertNotEqual(child.background, light.0)
        XCTAssertEqual(child.background, dark.ink(.token("background")))
        XCTAssertEqual(inner.background, dark.ink(.token("accent")))
        XCTAssertEqual(child.runtime.value(of: "taps"), .int(3))
        window.wear(Palette(isDark: false))
        draw(window)
        XCTAssertEqual(child.background, light.0)
        XCTAssertEqual(inner.background, light.1)
    }

    func testAChildOpenedInADarkWindowIsDark() throws {
        let window = try make("Media(\"screen:child\").frame(width: 200, height: 80)"), child = try make("Rect()")
        window.wear(Palette(isDark: true))
        window.embedded = { _ in child }
        draw(window)
        XCTAssertEqual(child.background, window.background)
    }

    func testAnOverlayLeavesToTheScreenBelowWhatItsControlsDoNotTake() throws {
        let inputs = ".onTap { emit(\"tap\") }.onHover { emit(\"hover\", hovering) }.onMenu { emit(\"menu\") }.onMagnify { emit(\"pinch\") }.onDrop { emit(\"drop\") }"
        let page = try make("ZStack(alignment: .topLeading) { Media(\"below\").fillWidth().fillHeight(); Media(\"above\").fillWidth().fillHeight() }.fillWidth().fillHeight()")
        let below = try make("ScrollView { Rect().frame(width: 200, height: 900)\(inputs) }.fillWidth().fillHeight()")
        let above = try make("""
        state shown = true
        ZStack(alignment: .topLeading) {
            Rect().frame(width: 40, height: 40).background("#FF0000").margin(leading: 10, top: 10)
            Media("unclaimed").frame(width: 40, height: 40).margin(leading: 60, top: 10)
            if shown { ZStack { Media("claimed").frame(width: 40, height: 40) }.frame(width: 40, height: 40).margin(leading: 120, top: 10)\(inputs) }
        }.fillWidth().fillHeight()
        """)
        page.embedded = { $0 == "below" ? below : above }
        var events: [String] = []
        for (name, screen) in [("below", below), ("above", above)] {
            screen.hear { event, arguments in events.append(([name, event] + arguments.map(\.text)).joined(separator: " ")) }
        }
        draw(page)
        func heard(at x: CGFloat, _ y: CGFloat) throws -> [String] {
            let host = below.drawsRustPage ? below.hostedPage : nil, p = CGPoint(x: x, y: y), scroll = try XCTUnwrap(below.hit(p) { $0.kind == .scroll }?.element)
            events = []
            page.move(p, held: false)
            for button in [0, 1] as [UInt32] {
                page.click(p, button: button)
            }
            page.pinch(p, by: 0, .began)
            page.pinch(p, by: 0, .cancelled)
            page.files = ["a"]
            page.dropFiles(at: p)
            page.scroll(p, dx: 0, dy: -30, precise: true)
            if (host?.scrollOffset?.y ?? scroll.scrollOffset.y) != 0 { events.append("below scrolls") }
            if let host, let id = host.handles([scroll]).first?.id { XCTAssertTrue(host.turnScrollBar(UInt64(bitPattern: Int64(id)), to: .int(0))) } else { scroll.settleScroll(at: 0) }
            page.move(CGPoint(x: -10, y: -10), held: false)
            return events
        }
        func all(_ name: String, scrolls: Bool = true) -> [String] {
            ["hover true", "tap", "menu", "pinch", "pinch", "drop"].map { "\(name) \($0)" } + (scrolls ? ["below scrolls"] : []) + ["\(name) hover false"]
        }
        for (x, y) in [(30, 30), (80, 30), (28, 178)] as [(CGFloat, CGFloat)] { XCTAssertEqual(try heard(at: x, y), []) }
        XCTAssertEqual(try heard(at: 140, 30), all("above", scrolls: false))
        above.passesThroughNonInteractive = true
        for (x, y) in [(30, 30), (80, 30), (28, 178)] as [(CGFloat, CGFloat)] { XCTAssertEqual(try heard(at: x, y), all("below")) }
        XCTAssertEqual(try heard(at: 140, 30), all("above"))
        above.runtime.set("shown", .bool(false))
        draw(page)
        XCTAssertEqual(try heard(at: 140, 30), all("below"))
    }
}
