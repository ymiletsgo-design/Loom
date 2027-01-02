@testable import LoomDesktop
@_spi(LoomDesktop) @testable import LoomRenderer
import LoomCompiler
import LoomCore
import XCTest

final class HostTests: ScreenTestCase {
    override var size: CGSize { CGSize(width: 200, height: 100) }
    private let point = CGPoint(x: 50, y: 50)

    private func geometryWidths(_ screen: Screen, _ frames: () -> Void) -> [Int] {
        screen.clock.uptime = { 0 }
        var widths: [Int] = []
        screen.hear { _, args in if let width = args.first?.asInt { widths.append(width) } }
        frames()
        return widths
    }

    func testAThemeChangeKeepsTheFramesOfTextsAndTheColorOfASpan() throws {
        let screen = try open("""
        VStack(alignment: .leading) {
            Text("MMM").id("plain")
            Text(spans: [["text": "MMM", "color": "red"], ["text": "MMM"]]).id("rich")
        }.font(size: 32, weight: .heavy).lineHeight(1.25).color(.accent)
        """)
        let day = screen.type.palette, texts = try ["plain", "rich"].map { try element(screen, $0) }, frames = texts.map(\.frame)
        XCTAssertEqual(frames.map(\.height), [40, 40])
        screen.wear(Palette(isDark: true))
        let picture = try XCTUnwrap(TestPNG.decode(pictureData(screen, ["--scale", "1"]))), colors = ["accent", "red"]
        XCTAssertEqual(texts.map(\.frame), frames)
        XCTAssertEqual(try colors.map { try picture.holds(XCTUnwrap(screen.type.palette.colors[$0])) }, [true, true])
        XCTAssertEqual(try colors.map { try picture.holds(XCTUnwrap(day.colors[$0])) }, [false, false])
    }

    func testRichTextRunBoundariesPreserveMarkByteOffsets() throws {
        let pieces = ["🎉e", "\u{301}🪁", "中"]
        let spans = Value.list([.record(["text": .string(pieces[0])]),
                                .record(["text": .string(pieces[1]), "link": .string("target")]),
                                .record(["text": .string(pieces[2]), "italic": .bool(true)])])
        let screen = try open("state runs = []; VStack { Text(spans: runs).id(\"text\") }", ["runs": spans])
        let styles = try XCTUnwrap(screen.hostedPage?.textStyles(element(screen, "text")))
        XCTAssertEqual(Array(styles.text.utf8), pieces.flatMap { Array($0.utf8) })
        XCTAssertEqual(styles.faces.map(\.range), [0..<5, 5..<11, 11..<14])
        XCTAssertEqual(styles.faces.map { $0.flags & 1 }, [0, 0, 1])
        XCTAssertEqual(styles.links.map(\.target), ["target"])
        XCTAssertEqual(styles.links.map(\.range), [5..<11])
    }

    func testSourcesFeedTheirState() throws {
        let screen = try make("""
        import time
        state now = 0 from time.now(1000)
        Rect().fillWidth().fillHeight().onTap { emit("now", now > 0) }
        """)
        var value = ""
        screen.emitted = { value = $0 + " " + ($1.first?.text ?? ""); return true }
        screen.frame(size, scale: 1, time: 0)
        screen.click(point)
        XCTAssertEqual(value, "now true")
    }

    func testTheDocumentStartsWithTheDirection() throws {
        for rightToLeft in [false, true] {
            let screen = try open("""
            VStack { Rect().onAppear { emit("appeared", env.rtl) }.onChange(of: env.rtl) { emit("changed", env.rtl) } }
            """, rightToLeft: rightToLeft)
            XCTAssertEqual(events, ["appeared \(rightToLeft)"])
        }
    }

    func testDocumentTokensFollowTheirStateAndTheTheme() throws {
        let screen = try open("""
        meta background = "card"
        meta tokens = ["card": "accent"]
        meta tokensState = "t"
        state t = ["card": "#ff0000"]
        Rect().fillWidth().fillHeight().onTap { t = ["card": "text"] }
        """)
        XCTAssertEqual(screen.background, Ink(rgb: 0xff0000))
        screen.click(point)
        screen.frame(size, scale: 1, time: 1)
        XCTAssertEqual(screen.ink("card"), Ink(rgb: 0x000000))
        screen.wear(Palette(isDark: true))
        XCTAssertEqual(screen.ink("card"), Ink(rgb: 0xffffff))
        XCTAssertEqual(screen.background, Ink(rgb: 0xffffff))
    }

    func testTheFocusedCellOfACodeIsFramed() throws {
        func shot(_ steps: String...) throws -> Data {
            let screen = try make("state code = \"123\"\nVStack { CodeField(count: 4, code: $code) }", size: CGSize(width: 220, height: 40))
            return try pictureData(screen, steps)
        }
        let cells = try [35, 85, 135, 185].map { try shot("--click", "\($0),20") }
        XCTAssertEqual(Set(cells).count, 4)
        XCTAssertEqual(try shot("--click", "185,20", "--key", "left"), cells[2])
    }

    func testAnImageTakesItsNaturalSizeOnceDecoded() throws {
        let folder = try temporaryFolder()
        let page = folder.appendingPathComponent("page.loom")
        try """
        state box = ["width": 0]
        VStack {
          Image("photo:sample").geometry($box)
          if box.width > 40 { Text("wide").onAppear { emit("wide", box.width) } }
        }
        """.write(to: page, atomically: true, encoding: .utf8)
        let screen = try Screen(Options([page.path]))
        screen.images.wear(icons: nil, pictures: { _ in ([0, 0, 0, 255], 1, 1) })
        var state: UInt32 = 0, widths: [String] = []
        screen.images.probe = { _ in (state, CGSize(width: 80, height: 60)) }
        screen.emitted = { widths += $1.map(\.text); return true }
        screen.frame(size, scale: 1, time: 0)
        XCTAssertEqual(widths, [])
        state = 1
        screen.frame(size, scale: 1, time: 1)
        XCTAssertEqual(widths, ["80"])
    }

    func testAnEmbeddedScreenPassesTheWheelOnAtTheEndOfItsScroll() throws {
        let window = try make("""
        ScrollView { VStack {
            Media("screen:child").frame(width: 200, height: 60)
            Rect().frame(width: 200, height: 300).onTap { emit("below") }
        } }
        """), child = try make("""
        ScrollView { Rect().frame(width: 200, height: 200).onTap { emit("card") } }
        """)
        var events: [String] = []
        window.embedded = { $0 == "screen:child" ? child : nil }
        window.hear { name, _ in events.append(name) }
        child.hear { name, _ in events.append(name) }
        window.frame(size, scale: 1, time: 0)
        let point = CGPoint(x: 50, y: 30)
        for _ in 0..<3 {
            window.scroll(point, dx: 0, dy: -100, precise: false)
            window.click(point)
        }
        XCTAssertEqual(events, ["card", "card", "below"])
    }

    func testASecretFieldGivesItsTextOnlyToTheHost() throws {
        let screen = try make("""
        VStack { TextField("Password").secretField("password").frame(width: 200, height: 100).onChange { emit("changed", newValue.length) } }
        """)
        var submitted = "", events: [String] = []
        screen.submitted = { submitted = $0 + ":" + $1 }
        screen.emitted = { events.append(([$0] + $1.map(\.text)).joined(separator: " ")); return true }
        screen.frame(size, scale: 1, time: 0)
        XCTAssertTrue(screen.focus(on: "password"))
        screen.setText("password", "secret")
        screen.key("enter", modifiers: 0)
        XCTAssertEqual(submitted, "password:secret")
        XCTAssertFalse(events.joined().contains("secret"))
    }

    func testScrollIndicatorStaysInsideItsTrackAndCanBeHidden() throws {
        let screen = try open("""
        state showKnob = true
        ScrollView {
            Rect().frame(height: 400).fillWidth()
        }.fillWidth().fillHeight().elastic("none").scrollerInsets(top: 20, bottom: 10).scrollIndicators(showKnob)
        """)
        let scroll = try XCTUnwrap(screen.hit(point, { $0.kind == .scroll })?.element)
        let top = try XCTUnwrap(screen.knob(of: scroll))
        XCTAssertEqual(top.minY, 20)
        XCTAssertEqual(top.height, 24)
        screen.scroll(point, dx: 0, dy: -400, precise: true)
        XCTAssertEqual(screen.knob(of: scroll)?.maxY, 90)
        screen.show(["showKnob": .bool(false)])
        screen.frame(size, scale: 1, time: 1)
        let hidden = try XCTUnwrap(screen.hit(point, { $0.kind == .scroll })?.element)
        screen.move(CGPoint(x: hidden.frame.maxX - 3, y: 30), held: false)
        XCTAssertNil(screen.bar.shown)
        screen.scroll(point, dx: 0, dy: 400, precise: true)
        XCTAssertEqual(hidden.scrollOffset.y, 0)
    }

    func testAnEmbeddedScreenTakesDroppedFiles() throws {
        let window = try make("""
        VStack { Media("screen:child").fillWidth().fillHeight() }.onDrop { emit("window") }
        """), child = try make("""
        Rect().fillWidth().fillHeight().onDropHover { emit("hover", hovering) }.onDrop { emit("drop", files.count) }
        """), hoverOnly = try make("""
        Rect().fillWidth().fillHeight().onDropHover { emit("hover", hovering) }
        """)
        var events: [String] = []
        let record = { (name: String, arguments: [Value]) -> Bool in
            events.append(([name] + arguments.map(\.text)).joined(separator: " "))
            return true
        }
        window.embedded = { $0 == "screen:child" ? child : nil }
        window.emitted = record
        child.emitted = record
        hoverOnly.emitted = record
        window.frame(size, scale: 1, time: 0)
        window.files = ["a", "b"]
        window.dropFiles(at: point)
        XCTAssertEqual(events, ["hover true", "drop 2", "hover false"])
        events = []
        window.embedded = { $0 == "screen:child" ? hoverOnly : nil }
        window.frame(size, scale: 1, time: 0)
        window.files = ["a"]
        window.dropFiles(at: point)
        XCTAssertEqual(events, ["hover true", "hover false", "window"])
    }

    func testATextMakesRoomForEachPictureOnceDecoded() throws {
        let folder = try temporaryFolder()
        let page = folder.appendingPathComponent("page.loom")
        try """
        state box = nil
        HStack {
          Text { Span("#").image("photo:first"); Span("#").image("photo:second") }
            .font(size: 16).geometry($box).onChange { emit("width", newValue.width) }
          Spacer()
        }
        """.write(to: page, atomically: true, encoding: .utf8)
        let options = try Options([page.path, "--wait", "0", "--wait", "0", "--shot", folder.appendingPathComponent("shot.png").path])
        let screen = try Screen(options)
        screen.images.wear(icons: nil, pictures: { _ in ([0, 0, 0, 255], 1, 1) })
        let pictures = ["photo:first", "photo:second"].compactMap { if case let .bitmap(id, _)? = screen.images.art($0) { id } else { nil } }
        var decoded = 0, widths: [String] = []
        screen.images.probe = { (pictures.prefix(decoded).contains($0) ? 1 : 0, CGSize(width: 80, height: 60)) }
        screen.emitted = { widths += $1.map(\.text); return true }
        Desktop.pause = { _ in decoded += 1 }
        defer { Desktop.pause = nil }
        XCTAssertTrue(try Desktop.run(screen, options))
        let values = widths.compactMap(Double.init)
        guard values.count == 3 else { return XCTFail("\(widths)") }
        XCTAssertGreaterThan(values[0], 0)
        XCTAssertLessThan(values[0], 80)
        XCTAssertEqual(values[1], 80 + values[0] / 2, accuracy: 1)
        XCTAssertEqual(values[2], 160)
    }

    private func pictures(_ screen: Screen, _ names: [String]) throws -> [String: CGRect] {
        screen.images.wear(icons: nil, pictures: { ([UInt8(names.firstIndex(of: $0) ?? 0), 0, 0, 255], 1, 1) })
        let drawn = try paintedImages(names) { XCTAssertTrue(try Desktop.run(screen, Options(["pictures.loom", "--shot", temporaryFile(".png").path]))) }
        return Dictionary(drawn.map { ($0.name, $0.rect) }, uniquingKeysWith: { _, next in next })
    }

    func testAPictureInTextFollowsTheAlignmentOfItsLine() throws {
        let screen = try make("""
        VStack {
            for side in ["start", "center", "end"] {
                Text(spans: [["text": "A longer first line\\n"], ["image": side, "text": "*"]]).textAlign(side).fillWidth()
            }
        }
        """)
        let pictures = try pictures(screen, ["start", "center", "end"])
        XCTAssertEqual(try XCTUnwrap(pictures["start"]).minX, 1.25, accuracy: 0.25)
        XCTAssertEqual(try XCTUnwrap(pictures["center"]).midX, size.width / 2 + 1, accuracy: 1)
        XCTAssertEqual(try XCTUnwrap(pictures["end"]).maxX, size.width + 0.5, accuracy: 1)
    }

    func testFirstLineIndentFollowsTheAvailableWidth() throws {
        let screen = try make("""
        state width = 24
        state bounds = nil
        HStack {
            VStack {
                Text(" ").firstLineIndent(60).geometry($bounds).onChange { emit("width", newValue.width) }
            }.frame(width: width)
            Spacer()
        }
        """)
        let widths = geometryWidths(screen) {
            screen.frame(size, scale: 1, time: 0)
            screen.show(["width": .int(23)])
            screen.frame(size, scale: 1, time: 1)
            screen.show(["width": .int(140)])
            screen.frame(size, scale: 1, time: 2)
        }
        XCTAssertEqual(widths, [23, 22, 60])
    }

    func testAnIndentIsRecheckedAtTheWidthLimit() throws {
        for (room, width) in [(200, 60), (60, 59)] {
            let screen = try open("ZStack { Text(\" \").firstLineIndent(60).id(\"text\") }", size: CGSize(width: room, height: 100))
            XCTAssertEqual(try element(screen, "text").frame.width, CGFloat(width), "\(room)")
        }
    }

    func testAFirstLineIndentMovesOnlyTheFirstLine() throws {
        let screen = try make("""
        VStack {
            for side in ["start", "center", "end"] {
                Text(spans: [["image": side + "1", "text": "*"], ["text": "\\n"], ["image": side + "2", "text": "*"]])
                    .firstLineIndent(40).textAlign(side).fillWidth()
            }
            HStack { Text(spans: [["image": "fit", "text": "*"]]).firstLineIndent(40); Text(spans: [["image": "next", "text": "*"]]); Spacer() }.spacing(0)
        }
        """, size: CGSize(width: size.width, height: 200))
        let pictures = try pictures(screen, ["start1", "start2", "center1", "center2", "end1", "end2", "fit", "next"])
        XCTAssertEqual(try XCTUnwrap(pictures["start1"]).minX, 41.25, accuracy: 0.25)
        XCTAssertEqual(try XCTUnwrap(pictures["start2"]).minX, 1.25, accuracy: 0.25)
        XCTAssertEqual(try XCTUnwrap(pictures["center1"]).midX, 21 + size.width / 2, accuracy: 1)
        XCTAssertEqual(try XCTUnwrap(pictures["center2"]).midX, size.width / 2 + 1, accuracy: 1)
        XCTAssertEqual(try XCTUnwrap(pictures["end1"]).maxX, size.width + 0.5, accuracy: 1)
        XCTAssertEqual(try XCTUnwrap(pictures["fit"]).minX, 41.25, accuracy: 0.25)
        XCTAssertEqual(try XCTUnwrap(pictures["next"]).minX, try XCTUnwrap(pictures["fit"]).maxX, accuracy: 1)
    }

    func testADragThatLeavesTheWindowAndReturnsDropsCleanly() throws {
        let screen = try open("Rect().fillWidth().fillHeight().onDropHover { emit(\"over\", hovering) }.onDrop { emit(\"drop\", files) }")
        XCTAssertTrue(screen.drawsRustPage)
        screen.files = ["/tmp/a"]
        XCTAssertEqual(seen { screen.dragFiles(to: point) }, ["over true"])
        XCTAssertEqual(seen { screen.dragFiles(to: nil) }, ["over false"])
        XCTAssertEqual(screen.files, [])
        screen.files = ["/tmp/b"]
        XCTAssertEqual(seen { screen.dragFiles(to: point) }, ["over true"])
        XCTAssertEqual(seen { XCTAssertTrue(screen.dropFiles(at: point)) }, ["drop [/tmp/b]", "over false"])
        XCTAssertEqual(screen.files, [])
    }

    func testAFileDroppedOntoAScrolledListHitsTheScrolledRow() throws {
        let screen = try open("ScrollView { VStack(spacing: 0) { for i in [0, 1, 2, 3] key i { Rect().frame(width: 200, height: 100).onDropHover { emit(\"over\", i, hovering) }.onDrop { emit(\"drop\", i, files) } } } }.frame(width: 200, height: 100)")
        XCTAssertTrue(screen.drawsRustPage)
        _ = screen.scroll(CGPoint(x: 100, y: 50), dx: 0, dy: -100, precise: true)
        screen.frame(size, scale: 1, time: 1)
        screen.files = ["/tmp/c"]
        XCTAssertEqual(seen { screen.dragFiles(to: CGPoint(x: 100, y: 50)) }, ["over 1 true"])
        XCTAssertEqual(seen { XCTAssertTrue(screen.dropFiles(at: CGPoint(x: 100, y: 50))) }, ["drop 1 [/tmp/c]", "over 1 false"])
        XCTAssertEqual(screen.files, [])
    }
}
