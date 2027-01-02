#if os(Linux) || os(Windows)
import CLoomHost
import LoomUI
@testable import LoomDesktop
@_spi(LoomDesktop) @testable import LoomRenderer
import LoomCompiler
@testable import LoomCore
import XCTest

final class RustHostedPageTests: XCTestCase {
    private let size = CGSize(width: 400, height: 240), listSize = CGSize(width: 300, height: 400)
    private var reference = HostedFrames()

    private func open(_ source: String, _ size: CGSize, _ parts: [String: Screen] = [:], libraries: LoomLibraries = .standard) throws -> Screen {
        let screen = try Screen(document: LoomCompiler.compile(source, libraries: libraries), title: "", size: size, state: [:], libraries: libraries)
        screen.embedded = { parts[$0] }
        return screen
    }

    private func compare(_ message: String = "", _ picture: () throws -> (Data, pages: [Screen], count: Int)) throws {
        let (shown, pages, count) = try picture()
        for page in pages {
            XCTAssertTrue(page.drawsRustPage, message)
            XCTAssertEqual(page.runtime.value(of: "count"), .int(count), message)
        }
        let frame = try reference.next(name)
        XCTAssertEqual(frame.count, count, message)
        XCTAssertEqual(shown, frame.picture, message)
    }

    func testUnconfirmedGroupKeepsThePublicSibling() throws {
        let row = #"HStack { ZStack { Rect().fill(.red).frame(width: 40, height: 20) }PLACE; Rect().fill(.green).frame(width: 30, height: 20) }"#
        func shot(_ modifier: String) throws -> Data { try pictureData(open(row.replacingOccurrences(of: "PLACE", with: modifier), size)) }
        XCTAssertEqual(try shot(".preventsCapture()"), try shot(".opacity(0)"))
        XCTAssertNotEqual(try shot(".preventsCapture()"), try shot(""))
    }

    private func counter(_ width: Int) -> String {
        """
        state count = 0
        VStack {
            Text("Pressed \\(count) times")
            Button("Press me").frame(width: \(width), height: 60).onTap { count += 1 }
            if count == 0 { Text("Leaves").transition("fade/3/linear|fade/3/linear") }
        }
        """
    }

    func testAThemeThatChangesReachesTheOpenRustPageOnce() throws {
        let source = "VStack { Text(\"Words\").font(\"body\").foreground(\"accent\") }.fillWidth().fillHeight().background(\"card\")"
        let night = Palette(isDark: true), serif = FontSpec(LoomFontFamily.serif.font(13, weight: .regular))
        let changes: [(String, (inout Palette) -> Void)] = [
            ("one color", { $0.adopt(["accent": Ink(1, 0, 0)], fonts: $0.fonts) }),
            ("one size", { $0.adopt([:], fonts: $0.fonts.merging(["body": (24, "regular")]) { $1 }) }),
            ("family", { $0.write(in: "serif", nativeFonts: [:]) { _, _, _ in serif } }),
            ("font of the app", { $0.write(in: "", nativeFonts: ["body": FontSpec(.systemFont(ofSize: 24))]) { _, _, _ in nil } }),
            ("another palette", { $0 = night }),
        ]
        func shot(_ screen: Screen) throws -> (picture: Data, page: UInt64) {
            let picture = try pictureData(screen, steps: [.wait(1)])
            return (picture, try XCTUnwrap(screen.hostedPage?.handle))
        }
        for (name, change) in changes {
            for inPlace in [false, true] where !inPlace || ["one color", "another palette"].contains(name) {
                let screen = try open(source, size), message = "\(name), \(inPlace ? "in place" : "by wear")"
                screen.theme.adopt([:], fonts: screen.theme.fonts)
                screen.wear(screen.theme)
                let before = try shot(screen)
                var next = screen.theme
                change(&next)
                if inPlace { change(&screen.theme) } else { screen.wear(next) }
                let after = try shot(screen), later = try shot(screen)
                let fresh = try open(source, size)
                fresh.wear(next)
                XCTAssertNotEqual(after.picture, before.picture, message)
                XCTAssertEqual(after.picture, try shot(fresh).picture, message)
                if name == "font of the app" { XCTAssertEqual(after.picture, try shot(open(source.replacingOccurrences(of: "\"body\"", with: "size: 24"), size)).picture, message) }
                XCTAssertEqual(later.picture, after.picture, message)
                XCTAssertEqual(later.page, after.page, message)
            }
        }
    }

    func testOnlyAnEmptySecretHostDrawsThePublicPlaceholderInRust() throws {
        let field = "TextField(\"Password\").secretField(\"word\").frame(width: 200, height: 30)"
        let later = "state on = false\nVStack { Button(\"On\").frame(width: 400, height: 100).onTap { on = true }; if on { \(field) } }"
        for source in [field, later, "component Door() { \(field) }\nVStack { Door() }", "ScrollView { VStack { for i in range(9) key i { \(field) } } }", "Text(\"\").secretText(\"word\")"] {
            let screen = try open(source, size), empty = try pictureData(screen)
            XCTAssertTrue(screen.drawsRustPage, source)
            let pressed = try pictureData(screen, steps: [.click(200, 50), .wait(1)])
            XCTAssertEqual([screen.editing, screen.drawsRustPage], [source == field, source != field], source)
            screen.setSecretText("held", for: "word")
            let protected = try pictureData(screen, steps: [.wait(1)])
            XCTAssertFalse(screen.drawsRustPage, source)
            for (step, picture) in [empty, pressed, protected].enumerated() { let bytes = try XCTUnwrap(TestPNG.decode(picture)).rgba; XCTAssertEqual(Set(stride(from: 0, to: bytes.count, by: 4).map { Array(bytes[$0 ..< $0 + 4]) }), [[0, 0, 0, 255]], "\(step) \(source)") }
        }
    }

    func testARustPageThatIsTurnedScaledFadedBlendedOrRoundedDrawsAsSwiftAndTakesPresses() throws {
        let looks = [(".rotation(90)", 180, 190), (".scale(1.4)", 280, 145), (".scale(x: 1.3, y: 0.7)", 285, 135), (".opacity(0.6)", 200, 140), (".blend(\"multiply\")", 200, 140), (".cornerRadius(topLeading: 40, bottomTrailing: 20).scale(1.2).opacity(0.7)", 200, 140),
                     (".offset(x: 13.3, y: 7.7).scale(0.83).rotation(20).opacity(0.7).blend(\"multiply\")", 200, 140), (".cornerRadius(20).frame(width: 210, height: 126).background(.white).cornerRadius(60).clip().offset(x: on ? 0 : 30).animation(duration: 4, curve: \"linear\").onAppear { on = true }", 200, 140), (".opacity(on ? 1 : 0.2).scale(on ? 1 : 0.6).animation(duration: 4, curve: \"linear\").onAppear { on = true }", 200, 135)]
        for (look, x, y) in looks {
            try compare(look) {
                let part = try open(counter(180), CGSize(width: 200, height: 120))
                let whole = try open("state on = false\nZStack { Rect().fill(\"#80C0A0\").frame(width: 120, height: 240); Media(\"screen:child\").frame(width: 200, height: 120)\(look) }", size, ["screen:child": part])
                return (try pictureData(whole, steps: [.click(Double(x), Double(y)), .wait(1)]), [part], 1)
            }
        }
    }

    func testReplacingAnEmojiKeepsTheSessionUntilFocusChanges() throws {
        prepareDesktopText()
        let screen = try open("state draft = \"a😀b\"\nVStack { for i in range(2) key i { TextField(text: $draft).id(\"same\").frame(width: 150, height: 36) } }", size)
        _ = try film(screen, size, 1, steps: 1) { _ in screen.key("tab", modifiers: 0) }
        let session = try XCTUnwrap(screen.editorSession), first = try XCTUnwrap(screen.rustFieldElement)
        screen.edit(1, session: session, range: 1..<3, text: "中", selected: 1..<1)
        screen.frame(CGSize(width: 440, height: 240), scale: 1, time: 1)
        XCTAssertEqual(screen.editorSession, session)
        let page = try XCTUnwrap(screen.hostedPage?.handle), caret = try XCTUnwrap(screen.caret(session, 1..<1))
        screen.runtime.environment = DefaultEnvironment(strings: ["Language.Name": "Arabic"])
        screen.session.engine.rightToLeft = true
        screen.wear(Palette(isDark: true))
        screen.frame(CGSize(width: 440, height: 240), scale: 2, time: 2)
        XCTAssertEqual(screen.session.engine.measurePage(screen.runtime, size).width, 150)
        XCTAssertEqual(screen.hostedPage?.handle, page)
        XCTAssertEqual(screen.fieldFrame(session)?.size, CGSize(width: 150, height: 36))
        XCTAssertTrue(Screen.composesInRust)
        XCTAssertEqual(screen.editorSession, session)
        XCTAssertEqual(try XCTUnwrap(screen.caret(session, 1..<1)).midY, caret.midY, accuracy: 1)
        screen.edit(0, session: session, range: nil, text: "文", selected: nil)
        screen.key("tab", modifiers: 0)
        let second = try XCTUnwrap(screen.editorSession)
        XCTAssertNotEqual(second, session)
        XCTAssertNil(screen.fieldFrame(session))
        XCTAssertFalse(try XCTUnwrap(screen.rustFieldElement) === first)
        screen.key("tab", modifiers: 1)
        XCTAssertNotEqual(try XCTUnwrap(screen.editorSession), second)
        screen.edit(0, session: session, range: nil, text: "late", selected: nil)
        XCTAssertEqual(screen.runtime.value(of: "draft"), .string("a文b")); XCTAssertTrue(screen.drawsRustPage)
    }

    func testSpokenRowsRejectEarlierRevisions() throws {
        let screen = try open("state rows = [1,2]\nstate count = 0\nVStack(spacing: 0) { for row in rows key row { Text(\"Same\").frame(width: 100, height: 40).accessibilityAction([\"Choose\", \"Flip\"]) { if action == 1 { rows = [2,1] } else { count += row } } }; Text(\"hidden value\").accessibility(role: \"sensitive\"); Spacer() }", CGSize(width: 100, height: 120))
        func read() throws -> [Access.Node] {
            _ = try pictureData(screen, steps: [.wait(1)]); XCTAssertTrue(screen.drawsRustPage)
            let nodes = screen.accessNodes(readsSensitive: false, in: CGRect(x: 0, y: 0, width: 100, height: 54))
            XCTAssertFalse(nodes.contains { $0.label.contains("hidden value") || $0.value.contains("hidden value") })
            return nodes.filter { $0.label == "Same" }
        }
        let old = try read(), held = try XCTUnwrap(old.last)
        XCTAssertEqual(old.map(\.frame.height), [40, 14])
        screen.perform(try XCTUnwrap(old.first), .named, value: 1, text: "")
        screen.perform(held, .named, value: 0, text: "")
        XCTAssertEqual(screen.runtime.value(of: "count"), .int(0))
        let moved = try XCTUnwrap(read().first); XCTAssertEqual(moved.id, held.id)
        screen.perform(held, .named, value: 0, text: "")
        screen.runtime.set("rows", .list([.int(1)]))
        let fresh = try XCTUnwrap(read().first)
        for (node, expected) in [(moved, 0), (fresh, 1)] {
            screen.perform(node, .named, value: 0, text: ""); XCTAssertEqual(screen.runtime.value(of: "count"), .int(expected))
        }
    }

    func testAScreenReaderHearsAndUsesARustPageAsASwiftPage() throws {
        let source = """
        state count = 0
        state log = ""
        state on = false
        state rows = ["One", "Two"]
        state level = 2.0
        VStack(spacing: 4) {
            HStack { Text("Night") Toggle(isOn: $on).padding(5).rotation(30) }.rotation(30)
            Text(log).onTap { log = log + "t" }.accessibility("Log", value: log)
            for row in rows key row { Text(row).accessibilityAction("Open") { log = log + row } }.onMove { rows = ["Two", "One"] }
            Slider(value: $level, min: 0, max: 10).frame(width: 120, height: 20).accessibility("Level")
        }
        """
        let steps: [(String, Access.Action, Double)] = [("Log", .press, 0), ("Night", .press, 0), ("", .press, 0), ("Two", .named, 1), ("One", .named, 0), ("Level", .increment, 0), ("Level", .edit, 7)]
        try compare {
            let screen = try open(source, size)
            var heard: [String] = []
            for (label, action, value) in [("", .focus, 0)] + steps {
                screen.accessNodes().first { $0.label == label }.map { screen.perform($0, action, value: value, text: "") }
                _ = try pictureData(screen, steps: [.wait(1)])
                XCTAssertTrue(screen.accessNodes().allSatisfy { $0.owner is RustHostedPage })
                heard += screen.accessNodes().map { "\($0.role) \($0.label) \($0.value) \($0.flags) \($0.names) \($0.frame.applying(.init(scaleX: 100, y: 100)).integral)" }
            }
            return (Data(heard.joined(separator: "\n").utf8), [screen], 0)
        }
    }

    func testTwoRustPagesInOnePageEachKeepTheirPlaceUnderSwiftGlass() throws {
        let source = """
        ZStack {
            HStack(spacing: 0) {
                Media("screen:a").frame(width: 200, height: 160)
                Media("screen:b").frame(width: 200, height: 160)
            }
            VStack { Text("Glass").frame(width: 160, height: 30).glass(); Spacer() }.padding(44)
        }
        """
        try compare {
            let parts = try ["screen:a", "screen:b"].map { ($0, try open(counter(180), CGSize(width: 200, height: 160))) }
            let whole = try open(source, size, Dictionary(uniqueKeysWithValues: parts))
            return (try pictureData(whole, steps: [.click(100, 130), .wait(1), .click(300, 130), .wait(1)]), parts.map(\.1), 1)
        }
    }

    private typealias Act = (Screen) -> Void
    private func joined(_ parts: [Act]...) -> [Act] { parts.flatMap { $0 } }
    private let lift: Act = { _ in loom_host_send_swipe(150, 260, 0) }
    private let rest: Act = { _ in }
    private func rests(_ count: Int) -> [Act] { Array(repeating: rest, count: count) }
    private func wheel(_ dy: Double, at y: Double = 260, dx: Double = 0) -> Act { { _ in loom_host_send_scroll(150, Float(y), Float(dx), Float(dy)) } }
    private func press(_ y: Double) -> Act { { _ in for kind: UInt32 in 0...1 { loom_host_send_mouse(kind, 150, Float(y), false, 1) } } }
    private func release(_ y: Double) -> Act { { _ in loom_host_send_mouse(2, 150, Float(y), false, 1) } }
    private func tap(_ y: Double) -> [Act] { [press(y), release(y)] }
    private func lead(_ screen: Screen, _ size: CGSize) throws { loom_host_open_window(0, "Loom", Float(size.width), Float(size.height), false, false, try XCTUnwrap(screen.leadPage())) }

    private func beside(_ picture: Data) throws -> [UInt8] {
        let shown = try XCTUnwrap(TestPNG.decode(picture))
        return (0 ..< shown.rgba.count).lazy.filter { $0 / 4 % shown.width < 290 }.map { shown.rgba[$0] }
    }

    private func compareScrolling(_ acts: [Act], against control: [Act]? = nil, stacks: [String] = ["LazyVStack(spacing: 3)", "VStack(spacing: 3)"], pictures: [Int], held least: Int, special: String = "", foot: String = "", height: String = "24 + (i % 5) * 7", jumps: Bool = false, movesBar: Bool = false, look: String = "", line: UInt = #line) throws {
        for rows in stacks {
            let row = ##"Text("Row \(i) \(last == i ? "on" : "")").padding(6).frame(width: 280, height: "## + height + ##").background(last == i ? "#ff8800" : "#dde4ff").onTap { last = i; log = log + "\(i)," }"## + look
            let source = """
            import scroll
            state rows = []
            state last = -1
            state draft = "a"
            state log = ""
            state box = null
            state wide = false
            on timed() { withAnimation(0.3) { wide = !wide } }
            VStack(spacing: 0) { Text("Last \\(log)").frame(width: 300, height: 40)
                ScrollView\(foot.isEmpty ? "" : "(anchor: .bottom)") { \(rows) { for i in rows key i { \(special)\(row)\(special.isEmpty ? "" : " }") } } }.frame(width: 300\(foot.isEmpty ? ", height: 360" : ""))
                \(foot)
            }
            """
            try compareRun(source, acts, against: control, names: ["log"], state: ["rows": .list((100..<300).map(Value.int))], rows: rows, pictures: pictures, held: least, jumps: jumps, movesBar: movesBar, line: line)
        }
    }

    private typealias Played = (picture: Data, offsets: [Double], values: [Value?])

    private func playLists(_ source: String, _ acts: [Act], against control: [Act]?, _ names: [String], _ state: [String: Value], steps: Int, held least: Int?, libraries: LoomLibraries = .standard, line: UInt, start: (Screen) throws -> Void = { _ in }) throws -> (actual: Played, expected: Played) {
        func play(_ replay: [Act]) throws -> Played {
            let screen = try Screen(document: LoomCompiler.compile(source, libraries: libraries), title: "", size: listSize, state: state, libraries: libraries)
            try start(screen)
            try lead(screen, listSize)
            var offsets: [Double] = [], held = 0
            let picture = try film(screen, listSize, 1, steps: steps) { step in
                offsets.append(Double(screen.hostedPage?.scrollOffset?.y ?? screen.runtime.root.firstScrollDescendant?.scrollOffset.y ?? -1))
                held += screen.drawsRustPage ? 1 : 0
                replay[step](screen)
            }
            XCTAssertGreaterThanOrEqual(held, steps == replay.count ? least ?? (steps / 3 + 1) : least == nil ? 2 : 1, line: line)
            return (picture, offsets, names.map { screen.runtime.value(of: $0) })
        }
        let actual = try play(acts)
        if let control { return (actual, try play(control)) }
        let frame = try reference.next(name), offsets = try XCTUnwrap(frame.offsets), values = try frame.decodedValues()
        XCTAssertEqual(offsets.count, steps, line: line)
        XCTAssertEqual(values.count, names.count, line: line)
        return (actual, (frame.picture, offsets, values))
    }

    private func compareRun(_ source: String, _ acts: [Act], against control: [Act]? = nil, names: [String], state: [String: Value] = [:], rows: String = "", pictures: [Int] = [3, 4, 5, 9, 12, 20, 30, 47, 50, 51, 52, 53, 54, 56, 60, 70], held least: Int? = nil, jumps: Bool = false, movesBar: Bool = false, libraries: LoomLibraries = .standard, line: UInt = #line, start: (Screen) throws -> Void = { _ in }) throws {
        for steps in pictures.filter({ $0 <= acts.count }) + [acts.count] {
            let (rust, expected) = try playLists(source, acts, against: control, names, state, steps: steps, held: least, libraries: libraries, line: line, start: start)
            XCTAssertEqual(rust.values, expected.values, "\(rows) \(steps)", line: line)
            if !jumps, !names.contains("page"), !movesBar || !rows.hasPrefix("Lazy") { for (step, pair) in zip(rust.offsets, expected.offsets).enumerated() { XCTAssertEqual(pair.0, pair.1, accuracy: 0.01, "\(rows) \(steps) step \(step)", line: line) } }
            if names.contains("y"), let y = expected.values[0]?.asDouble, y > 0, rust.picture != expected.picture {
                let a = try XCTUnwrap(TestPNG.decode(rust.picture)), b = try XCTUnwrap(TestPNG.decode(expected.picture))
                XCTAssertEqual(a.rgba.count, b.rgba.count)
                XCTAssertTrue(a.rgba.dropFirst(80 * 300 * 4).elementsEqual(b.rgba.dropFirst(80 * 300 * 4)))
                XCTAssertLessThanOrEqual(zip(a.rgba, b.rgba).map { abs(Int($0) - Int($1)) }.max() ?? 255, 1, "\(steps)", line: line)
            } else if !jumps { XCTAssertTrue(try rust.picture == expected.picture || movesBar && beside(rust.picture) == beside(expected.picture), "\(rows) \(steps)", line: line) }
        }
    }

    func testRowPartsAreScopedToTheListDuringPlacement() throws {
        let source = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../../../Tests/Fixtures/row-owners.loom")
        let view = LoomView(document: try LoomCompiler.compile(String(contentsOf: source, encoding: .utf8)), frame: CGRect(x: 0, y: 0, width: 200, height: 90), trust: .app)
        view.set("rows", .list((0..<60).map(Value.int)))
        view.updateNow()
        XCTAssertNotNil(view.presentedPage)
        XCTAssertEqual(view.rowPart(key: .int(1), id: "part", within: "right")?.frame.minX, 138)
        XCTAssertNil(view.rowPart(key: .int(1), id: "part"))
    }

    func testRowsStayBelowTheBarOfAWindowAndItsModalAsInSwift() throws {
        prepareDesktopText()
        hold(Desktop.drawsFrames, true) { Desktop.drawsFrames = $0 }
        hold(LoomView.makeSurface, { try? Screen($0) }) { LoomView.makeSurface = $0 }
        let document = try LoomCompiler.compile(##"""
        state last = -1
        state rows = []
        ScrollView {
            VStack(spacing: 0) {
                for i in rows key i {
                    Text("Row \(i)").frame(width: 280, height: 40)
                        .background(last == i ? "#ff8800" : "#dde4ff").hoverColor("#00ff00").onTap { last = i }
                }
            }
        }.frame(width: 300, height: 400)
        """##)
        func run(_ rust: Bool, _ steps: Int) throws -> (picture: Data, last: Value?, offset: CGFloat?) {
            if !rust {
                let frame = try reference.next(name)
                return (frame.picture, try frame.singleValue(), frame.offsets?.first.map { CGFloat($0) })
            }
            let view = LoomView(document: document, context: LoomUIContext(theme: .light, localize: { $0 }), frame: CGRect(origin: .zero, size: self.listSize), trust: .app)
            let screen = try XCTUnwrap(view.surface as? Screen)
            screen.runtime.set("rows", .list((0 ..< 20).map(Value.int)))
            view.updateNow()
            func bar(_ height: CGFloat) { _ = screen.fitList(in: self.listSize, inset: height, scale: 1, time: 0) }
            bar(50)
            try lead(screen, self.listSize)
            let acts: [Act] = [
                { _ in loom_host_send_mouse(0, 150, 70, false, 1) }, press(70), release(70),
                lift, wheel(-120), { _ in bar(64) },
                { _ in view.setScrollInsets(top: 46, bottom: 60) }, wheel(-1000), rest,
                { _ in view.setScrollInsets(top: 0, bottom: 0) }, wheel(1000), rest
            ]
            let picture = try film(screen, self.listSize, 1, steps: steps) { step in
                XCTAssertTrue(screen.drawsRustPage, "\(step)")
                acts[step](screen)
            }
            XCTAssertTrue(screen.drawsRustPage, "\(steps)")
            let offset = screen.hostedPage?.scrollOffset?.y ?? view.firstScroll()?.scrollOffset.y
            if steps == 0 { XCTAssertEqual(screen.accessNodes().first { $0.label == "Row 0" }?.frame.minY, 50) }
            if steps >= 3 { XCTAssertEqual(screen.runtime.value(of: "last"), .int(0)) }
            if steps == 5 { XCTAssertEqual(offset, 120) }
            if steps == 9 || steps == 12 {
                screen.wakeHostedPage()
                XCTAssertEqual(view.firstScroll()?.furthestScrollOffset, steps == 9 ? 506 : 400)
            }
            return (picture, screen.runtime.value(of: "last"), offset)
        }
        for steps in [0, 1, 3, 5, 6, 7, 9, 12] {
            let rust = try run(true, steps), swift = try run(false, steps)
            XCTAssertEqual(rust.last, swift.last, "\(steps)")
            XCTAssertEqual(rust.offset, swift.offset, "\(steps)")
            XCTAssertTrue(rust.picture == swift.picture, "\(steps)")
        }
    }

    func testRowsStayBelowTheBarWhenTabAndScrollToChooseARow() throws {
        prepareDesktopText()
        let source = #"""
        import scroll
        ScrollView {
            VStack(spacing: 0) {
                for i in range(24) key i {
                    Button("Row \(i)").id("row\(i)").frame(width: 280, height: 40).onTap { scroll.to("row12", "top", false) }
                }
            }
        }.frame(width: 300, height: 400)
        """#
        func run(_ rust: Bool, _ acts: [Act]) throws -> Data {
            if !rust { return try reference.next(name).picture }
            let screen = try open(source, self.listSize)
            _ = screen.measure(width: self.listSize.width, limit: self.listSize.height, inset: 46, scale: 1, time: 0)
            try lead(screen, self.listSize)
            let picture = try film(screen, self.listSize, 1, steps: acts.count) { i in
                if i == 0 {
                    XCTAssertTrue(screen.drawsRustPage)
                    XCTAssertEqual(screen.accessNodes().first { $0.label == "Row 0" }?.frame.minY, 46)
                }
                acts[i](screen)
            }
            XCTAssertTrue(screen.drawsRustPage)
            if acts.count == 1 { XCTAssertEqual(screen.focused?.style.id, "row0") }
            if acts.count == 4 {
                screen.wakeHostedPage()
                let row = try XCTUnwrap(find(screen, "row12"))
                XCTAssertEqual(screen.window(row).apply(.zero).y, 46)
            }
            return picture
        }
        let tab: Act = { _ in _ = loom_host_send_key(HostKeystroke.name("tab"), false, false) }
        for acts in [[tab], [wheel(60), rest], [press(65), release(65), rest, rest]] {
            XCTAssertTrue(try run(true, acts) == run(false, acts), "\(acts.count)")
        }
        func noList(_ rust: Bool) throws -> Data {
            if !rust { return try reference.next(name).picture }
            let screen = try open("Text(\"No rows\")", self.listSize)
            XCTAssertNil(screen.fitList(in: self.listSize, inset: 50, scale: 1, time: 0).list)
            let picture = try paintedData(self.listSize) { screen.frame(self.listSize, scale: $0, time: 0) }
            XCTAssertTrue(screen.drawsRustPage)
            return picture
        }
        XCTAssertEqual(try noList(true), try noList(false))
    }

    func testAPageWithAListScrollsInRustAsInSwiftAndTakesPressesOnTheRightRow() throws {
        let acts = joined([wheel(-13), wheel(-400), wheel(-2000), wheel(-37.5), press(260), release(260), wheel(-90), wheel(150), press(300), release(300), press(120), release(120)], rests(120), [wheel(-700), { $0.key("home", modifiers: 0) }], rests(120), [wheel(-333), press(200), release(200), wheel(-3, false)], rests(120), [press(330), release(330), rest])
        try compareScrolling(acts, pictures: [4, 5, 6, 7, 11, 133], held: 200)
        try compareScrolling([wheel(-21), wheel(-44), rest], stacks: ["LazyVStack"], pictures: [1], held: 3, foot: "Text(\"Footer\").frame(height: 30).geometry($box)", look: ".busy(wide)")
    }

    func testKeysMoveAListThatRustScrolledAndGivesBackAsInSwift() throws {
        let ends = Array(repeating: wheel(-900), count: 12)
        let runs: [[Act]] = [
            joined([wheel(-333), key("pagedown")], rests(120), [wheel(-41), press(200), release(200)], rests(120), [key("down"), rest, wheel(-7), key("pageup")], rests(120), [wheel(12), press(260), release(260), rest]),
            joined([wheel(-500), key("pagedown"), rest, rest, wheel(-30), wheel(-30)], rests(120), [key("end")], rests(120), [wheel(55), key("home")], rests(120), [wheel(-20), press(200), release(200), rest]),
            joined([wheel(-60), wheel(-70), lift, glide(-65), glide(-50), key("pagedown"), rest, rest], rests(120), [wheel(-20), key("up", 32), key("up", 32), rest, press(200), release(200), rest]),
            joined([wheel(9), wheel(20), key("pagedown")], rests(120), [wheel(-15), press(200), release(200), rest]),
            joined(ends, [wheel(-40), key("pageup")], rests(120), [wheel(25), press(200), release(200), rest]),
        ]
        for acts in runs { try compareScrolling(acts, pictures: [2, 3, 5, 8, 14, 16, 40, 130].filter { $0 < acts.count }, held: 20, movesBar: true) }
    }

    func testAViewThatFollowsAListOfAnotherPageMovesWithItWhileRustScrolls() throws {
        func over(_ x: Double, _ y: Double) -> Act { { _ in loom_host_send_mouse(0, Float(x), Float(y), false, 1) } }
        func click(_ x: Double, _ y: Double) -> Act { { _ in for kind: UInt32 in 0...2 { loom_host_send_mouse(kind, Float(x), Float(y), false, 1) } } }
        let acts: [Act] = [rest, wheel(-30), wheel(-25), rest, wheel(-40), lift, wheel(-30), wheel(-20), wheel(-10), rest, wheel(50), rest,
                           over(56, 92), wheel(-20), rest, wheel(40), rest, click(56, 92), click(100, 30), wheel(-90), click(88, 37), over(5, 195), wheel(-1000), wheel(1175), rest, click(10, 160)]
        var pictures: Set<Data> = []
        for steps in 1 ... acts.count {
            try compare("\(steps)") {
                let list = try open("ScrollView { VStack(spacing: 2) { for i in range(90) key i { Rect().fill(i % 2 == 0 ? \"#dde4ff\" : \"#ffeedd\").frame(width: 300, height: 20) } } }.fillWidth().fillHeight()", self.listSize)
                let over = try open("state count = 0\nZStack(alignment: .topLeading) { Rect().fill(count % 2 == 0 ? \"#ff0000\" : \"#00aa00\").hoverColor(\"#0000ff\").frame(width: 20, height: 20).offset(y: 150).scrollPath(offset: 0, at: [0, 200], x: [0, 90], y: [150, 10]).onTap { count += 1 } }.fillWidth().fillHeight()", self.listSize)
                over.paintsBackground = false
                over.scrollPathPage = { [weak list] in list }
                for screen in [list, over] { screen.clock.uptime = { 0 } }
                let page = try open("ZStack(alignment: .topLeading) { Media(\"list\").fillWidth().fillHeight(); Media(\"over\").frame(width: 300, height: 400) }.fillWidth().fillHeight()", self.listSize, ["list": list, "over": over])
                try lead(page, self.listSize)
                let picture = try film(page, self.listSize, 1, steps: steps) { acts[$0](list) }
                XCTAssertTrue(list.drawsRustPage, "\(steps)")
                pictures.insert(picture)
                return (picture, [over], [18, 21, 26].filter { $0 <= steps }.count)
            }
        }
        XCTAssertGreaterThan(pictures.count, 15)
    }

    func testRowsThatComeAndGoAreHeardWhileAListScrollsInRustAsInSwift() throws {
        let timed: Act = { _ = $0.runtime.handle("timed") }
        let runs: [[Act]] = [
            joined([rest, wheel(-120), rest, wheel(-700), wheel(31), press(260), release(260)], rests(24), [wheel(-900), rest, wheel(400), press(120), release(120), rest]),
            joined([rest, wheel(-60), wheel(-70), lift, glide(-265), glide(-240), glide(-130), timed, glide(-120)], rests(24), [wheel(900), rest]),
            joined([rest, wheel(9), wheel(20), lift], rests(24), [wheel(-300), { $0.key("end", modifiers: 0) }], rests(24), rests(24), [wheel(200), press(200), release(200), rest]),
        ]
        for look in [##".onAppear { log = log + "a\(i)," }.onDisappear { log = log + "d\(i)," }"##, ##".onChange(of: last) { if last == i { log = log + "c\(i)," } }"##] {
            for acts in runs { try compareScrolling(acts, pictures: Array(3...12) + [32, 33, 34], held: 10, look: look) }
        }
    }

    func testRowsStayAboveTheMessageFieldWhenItGrowsAndShrinks() throws {
        prepareDesktopText()
        hold(Desktop.drawsFrames, true) { Desktop.drawsFrames = $0 }
        hold(LoomView.makeSurface, { try? Screen($0) }) { LoomView.makeSurface = $0 }
        let heights: [CGFloat] = [60, 106, 36, 0]
        for rows in [3, 20] {
            let source = """
            ScrollView(anchor: .bottom) {
                List(spacing: 0) {
                    for i in range(\(rows)) key i {
                        Text("Message \\(i)").frame(width: 280, height: 40).onTap { emit("open") }
                    }
                }
            }.frame(width: 300, height: 400)
            """
            let document = try LoomCompiler.compile(source)
            func run(_ rust: Bool, _ steps: Int) throws -> Data {
                if !rust { return try reference.next(name).picture }
                let view = LoomView(document: document, frame: CGRect(origin: .zero, size: self.listSize), trust: .app)
                let screen = try XCTUnwrap(view.surface as? Screen)
                view.setScrollInsets(top: 0, bottom: heights[0])
                let picture = try film(screen, self.listSize, 1, steps: steps) { i in
                    view.setScrollInsets(top: 0, bottom: heights[i + 1])
                }
                XCTAssertTrue(screen.drawsRustPage)
                let last = try XCTUnwrap(screen.accessNodes().first { $0.label == "Message \(rows - 1)" })
                XCTAssertEqual(last.frame.maxY, self.listSize.height - heights[steps])
                XCTAssertEqual(last.frame.height, 40)
                return picture
            }
            for i in heights.indices { XCTAssertEqual(try run(true, i), try run(false, i), "\(rows) rows, step \(i)") }
        }
    }

    func testRowsStayBelowTheBarAsTheNextPageSlidesIn() throws {
        let a = ##"ScrollView { VStack(spacing: 0) { for i in range(20) key i { Text("A \(i)").frame(width: 300, height: 40).background("#dde4ff") } } }"##
        let b = ##"ScrollView { VStack(spacing: 0) { for i in range(20) key i { Text("B \(i)").frame(width: 300, height: 40).background("#ffe4dd") } } }"##
        let heading = #"Text("Title").frame(width: 300, height: 30)"#
        let below = "VStack(spacing: 0) { \(heading)\n\(b).frame(height: 370) }"
        let hidden = "VStack { ScrollView { Text(\"Hidden\") }.hidden(true)\n\(b) }"
        func run(_ rust: Bool, _ steps: Int, _ first: String, _ second: String) throws -> Data {
            if !rust { return try reference.next(name).picture }
            let screen = try open("""
            state page = 0
            Pager(selection: $page) {
                \(first)
                \(second)
            }.frame(width: 300, height: 400)
            """, self.listSize)
            let acts = [wheel(0, dx: -120), wheel(0, dx: -100), lift] + rests(40)
            var time = 0.0
            screen.clock.uptime = { time }
            _ = screen.fitList(in: self.listSize, inset: 50, scale: 1, time: 0)
            try lead(screen, self.listSize)
            let picture = try captureData(self.listSize, 1, frame: { scale in
                _ = screen.fitList(in: self.listSize, inset: 50, scale: scale, time: time)
                screen.frame(self.listSize, scale: scale, time: time)
            }, step: { i in
                guard i < steps else { return false }
                time = Double(i + 1) / 60
                acts[i](screen)
                return true
            })
            if steps == 0 || steps == acts.count {
                XCTAssertTrue(screen.drawsRustPage)
                let page = steps == 0 ? first : second
                if page != heading {
                    let label = steps == 0 ? "A 0" : "B 0"
                    XCTAssertEqual(screen.accessNodes().first { $0.label == label }?.frame.minY, page == below ? 30 : 50, label)
                }
            }
            if steps == acts.count { XCTAssertEqual(screen.runtime.value(of: "page"), .int(1)) }
            return picture
        }
        for (first, second) in [(a, b), (a, below), (a, heading), (heading, b), (a, hidden)] {
            for steps in [0, 1, 2, 43] {
                XCTAssertTrue(try run(true, steps, first, second) == run(false, steps, first, second), "\(first) to \(second), step \(steps)")
            }
        }
    }

    func testListsOnPagesThatTurnScrollInRustAndThePagesTurnAsInSwift() throws {
        let list = { (name: String, color: String) in
            "ScrollView { LazyVStack(spacing: 3) { for i in range(200) key i { Text(\"\(name) \\(i)\").frame(width: 280, height: 24 + (i % 5) * 7).background(\"\(color)\").onTap { log = log + \"\(name)\\(i),\" } } } }.frame(width: 300, height: 340)"
        }
        let source = """
        state page = 0
        state log = ""
        on next() { page = page == 0 ? 1 : 0 }
        VStack(spacing: 0) {
            Text(log).frame(width: 300, height: 30)
            Button("Next").frame(width: 300, height: 30).onTap { page = page == 0 ? 1 : 0 }
            Pager(selection: $page) { \(list("a", "#dde4ff"))\n\(list("b", "#ffe4dd")) }.frame(width: 300, height: 340).onChange { log = log + "page," }
        }
        """
        let runs: [[Act]] = [
            joined([rest, wheel(-120), wheel(-60, dx: 3), wheel(-8, dx: -9), press(200), release(200), rest, lift], rests(40), [wheel(0, dx: -90), wheel(-20, dx: -120), rest, lift], rests(40), [wheel(-77), press(300), release(300), lift], rests(40), [wheel(0, dx: 200), lift], rests(40), [press(300), release(300), rest]),
            joined([rest, wheel(-300), lift, rest, press(45), release(45)], rests(40), [wheel(-50), press(200), release(200), lift, rest, { _ = $0.runtime.handle("next") }], rests(40), [press(200), release(200), rest]),
            joined([rest, wheel(0, dx: -60), wheel(-30), wheel(0, dx: -30), rest, lift], rests(40), [wheel(-30), press(200), release(200), rest]),
        ]
        for acts in runs + [Array(runs[0].dropLast(3))] { try compareRun(source, acts, names: ["log", "page"]) }
    }

    func testAViewThatHearsTheWheelBesideAListIsHeardInRustAsInSwift() throws {
        let row = "Text(\"Row \\(i)\").frame(width: 280, height: 24 + (i % 5) * 7).background(\"#dde4ff\").onTap { log = log + \"t\\(i),\" }"
        let source = """
        state log = ""
        state sum = 0
        VStack(spacing: 0) {
            Text("\\(sum) \\(log)").frame(width: 300, height: 100).background("#ffe4dd").onScroll { sum = sum + dy; log = log + phase + "/" + momentumPhase + "," }
            ScrollView { LazyVStack(spacing: 3) { for i in range(200) key i {
                if i % 20 == 19 { Rect().fill("#88cc88").frame(width: 280, height: 60).onScroll { sum = sum + dy; log = log + "r\\(i)" + phase + "," } } else { \(row) }
            } } }.frame(width: 300, height: 300)
        }
        """
        let runs: [[Act]] = [
            joined([rest, wheel(-90), wheel(-60), wheel(-20, at: 50), wheel(-30), lift, rest, wheel(-12, at: 50), wheel(-9, at: 50), wheel(-30), lift, glide(-8), glide(-4)], rests(40), [wheel(-77), press(300), release(300), lift], rests(40)),
            joined([rest, wheel(-3, false), wheel(-40, false, at: 50), wheel(-120, false), press(200), release(200), rest], rests(40), [wheel(-100), lift, glide(-60), glide(-30), wheel(5, at: 50), lift], rests(40)),
            joined([rest, wheel(-470), rest, lift], rests(40), (0 ..< 12).flatMap { [wheel(-9, at: 140 + Double($0) * 20), lift, wheel(-6, false, at: 140 + Double($0) * 20), rest] }, rests(40)),
        ]
        for acts in runs { try compareRun(source, acts, names: ["log", "sum"]) }
    }

    func testTheBoundPlaceOfAListFollowsItsScrollInRustAsInSwift() throws {
        let runs: [[Act]] = [
            joined([rest, wheel(-13), wheel(-45), wheel(-300), press(200), release(200), lift, glide(-60), glide(-30), glide(-8)], rests(40), [wheel(200), press(300), release(300), lift], rests(40)),
            joined([rest, wheel(9), wheel(20), wheel(30), lift], rests(40), [wheel(-3, false), wheel(-120, false), { $0.key("end", modifiers: 0) }], rests(80), [wheel(-20), wheel(60), lift], rests(40)),
        ]
        for rows in ["LazyVStack(spacing: 3)", "VStack(spacing: 3)"] {
            for bound in [("(offset: $y)", ""), ("(offset: $y)", ".onChange { log = log + 1; calls = calls + \"\\(y),\" }"), ("", ".geometry($box)")] {
                let source = """
                state y = 0
                state box = ["y": 0]
                state log = 0
                state calls = ""
                state last = -1
                VStack(spacing: 0) {
                    Text("\\(round(y + box.y)) \\(log) \\(last)").frame(width: 300, height: max(30, 80 - y)).background("#ffe4dd").opacity(clamp(1 - y / 400, 0.3, 1))
                    ScrollView\(bound.0) { \(rows) { for i in range(200) key i { Text("Row \\(i)").frame(width: 280, height: 24 + (i % 5) * 7).background("#dde4ff").onTap { last = i } } } }.frame(width: 300, height: 320)\(bound.1)
                }.frame(width: 300, height: 400, alignment: .top)
                """
                for acts in runs { try compareRun(source, acts, names: ["y", "box", "log", "last", "calls"]) }
            }
        }
    }

    private func type(_ text: String) -> Act { { $0.edit(0, session: 0, range: nil, text: text, selected: nil) } }
    private func key(_ name: String, _ modifiers: UInt32 = 0) -> Act { { $0.key(name, modifiers: modifiers) } }

    private func compareSteps(_ source: String, _ size: CGSize, _ acts: [(name: String, act: Act)], until ends: [Int]) throws {
        func play(rust: Bool, until end: Int) throws -> (log: [String], picture: Data) {
            if !rust {
                let frame = try reference.next(name)
                return (try XCTUnwrap(frame.events), frame.picture)
            }
            let window = TestRenderWindow(), screen = try open(source, size)
            var log: [String] = [], beeps = 0, now = 0.0
            window.screen = screen
            screen.clock.uptime = { 0 }
            Screen.beep = { beeps += 1 }
            let picture = try captureData(size, frame: { scale in window.perform { screen.frame(size, scale: scale, time: now) } }, step: { step in
                XCTAssertTrue(screen.drawsRustPage, "\(step)")
                let index = step / 2
                guard index < end else { return false }
                now += 0.05
                if step % 2 == 1 {
                    window.perform { log.append("\(acts[index].name): \(["name", "note", "code"].map { screen.runtime.value(of: $0)?.text ?? "" }) \(screen.editing) \(beeps)") }
                } else {
                    window.perform { acts[index].act(screen) }
                }
                return true
            })
            return (log, picture)
        }
        for end in ends {
            let swift = try play(rust: false, until: end), rust = try play(rust: true, until: end)
            XCTAssertEqual(swift.log, rust.log)
            XCTAssertEqual(swift.picture, rust.picture, "the picture after \(acts[end - 1].name)")
        }
    }

    func testTheAppMovesTheCursorAndShakesAsInSwift() throws {
        hold(Screen.beep, Screen.beep) { Screen.beep = $0 }
        let source = """
        state name = "abc"
        state note = ""
        state code = "1"
        state open = false
        VStack(spacing: 0, alignment: .leading) {
            TextField("Off").disabled(true).frame(width: 120, height: 30).id("off")
            HStack { TextField("Name", text: $name).frame(width: 120, height: 30) }.id("row")
            if open { TextField("Note", text: $note).frame(width: 120, height: 30).id("note") }
            CodeField(count: 3, code: $code).frame(width: 220, height: 50).id("code")
            Text("Title").id("title")
        }
        """
        let size = CGSize(width: 240, height: 180)
        let want: (String, Bool) -> Act = { id, all in { $0.wantFocus(id, selectAll: all) } }
        let shake: (String, Bool, Bool) -> Act = { id, whole, silent in { $0.wantShake(id, whole: whole, silent: silent) } }
        let open: Act = { screen in screen.change(0) { $0.set("open", .bool(true)) }; screen.wantFocus("note", selectAll: false) }
        let acts: [(String, Act)] = [
            ("first field", want("row", false)), ("typed", type("d")), ("missing", want("gone", false)), ("still typed", type("e")), ("all", want("row", true)), ("over all", type("f")),
            ("shaken field", shake("row", false, false)), ("over the shaken", type("g")), ("quiet shake", shake("row", false, true)), ("after it", type("h")), ("end", { $0.endEditing() }), ("nowhere", type("i")),
            ("opens", open), ("into the new", type("j")), ("whole", shake("title", true, false)), ("off", want("off", false)), ("the new still", type("k")), ("empty cell", shake("code", false, true)), ("digit", type("5")),
            ("shaken code", shake("code", false, false)), ("last digit", type("6")), ("full code", shake("code", false, true)), ("unfocus", { $0.unfocus() }), ("nothing", type("7")), ("unknown", shake("gone", false, false)), ("again", want("note", false)), ("the end", type("l")),
        ]
        try compareSteps(source, size, acts, until: [1, 5, 7, 9, 11, 13, 15, 18, 20, 23, acts.count])
    }

    func testATextWithoutABindingStaysWhenThePageGoesBackToRust() throws {
        for search in ["Spacer()", "SearchField(\"Find\").frame(width: 200, height: 40)", "SearchField(\"Find\").frame(width: 200, height: 40).id(\"find\")"] {
            try compare(search) {
                let screen = try open("VStack(spacing: 0) { TextField(\"Name\").frame(width: 200, height: 40).id(\"name\"); \(search); Spacer() }.frame(height: 240)", size)
                var told: [String] = []
                screen.typed = { told.append("\($0) \($1) \($2)") }
                let picture = try pictureData(screen, steps: [.click(200, 20), .type("abc"), .wait(1), .click(200, 60), .type("de"), .wait(1), .click(20, 220), .wait(1)])
                XCTAssertTrue(screen.isLed)
                XCTAssertEqual(told.first { $0.contains("abc") }, "name abc 3")
                XCTAssertEqual(screen.text("name").prefix(3), "abc")
                return (picture, [], 0)
            }
        }
    }

    func testAPageThatGoesBackToSwiftKeepsThePulledListAndTheScrollBar() throws {
        let back: Act = { $0.scrollActions.glide($0.runtime.root, by: -$0.runtime.root.scrollPosition, animated: true, in: $0) }
        try compareScrolling([wheel(-90), rest, back, rest, rest, wheel(-60), rest], pictures: [3, 4, 5], held: 2)
        try compareScrolling([wheel(-90), wheel(90), wheel(120), back, rest, rest, rest], pictures: [4, 5], held: 2)
    }

    func testAListGlidesInRustAsInSwiftAndStopsAtAPressAndAtItsEnd() throws {
        let acts = joined([wheel(-60), wheel(-70), lift, glide(-65), glide(-50), press(200), release(200), rest, wheel(-900), lift, glide(300), glide(400), glide(400), glide(100)], rests(50), [press(200), release(200), wheel(-20), lift, glide(-20), rest])
        try compareScrolling(acts, pictures: [5, 6, 7, 14, 17], held: 60)
    }

    func testRowsThatTheHostPreparesStayWhileAListScrollsInRustAsInSwiftAndAreGivenBack() throws {
        let libraries = LoomLibraries([LoomLibrary(name: "app", summary: "", functions: [LoomFunction("ready", ["row"], access: .app, summary: "")])]).merged(with: .standard)
        var ready: [Value: LoomLazyRowLifetime] = [:], held = 0, most = 0, early = 0
        libraries.implement("app.ready") { early += ready[$0[0]] == nil ? 1 : 0; return .bool(ready[$0[0]] != nil) }
        let source = """
        import app
        state rows = []
        ScrollView { LazyVStack(spacing: 3) { for i in rows key i { Text("Row \\(i)").frame(width: 280, height: 24 + (i % 5) * 7).background(app.ready(i) ? "#dde4ff" : "#ff0000") } } }.frame(width: 300, height: 400)
        """
        let add: Act = { $0.runtime.set("rows", .list((60 ..< 300).map(Value.int))) }, down = Array(repeating: wheel(-300), count: 9), up = Array(repeating: wheel(300), count: 9)
        try compareRun(source, joined(down, up, down, [add, rest], up, up, rests(3)), names: [], state: ["rows": .list((100 ..< 300).map(Value.int))], pictures: [2, 9, 12, 18, 25, 29, 33], held: 30, libraries: libraries) { screen in
            (ready, held) = ([:], 0)
            XCTAssertTrue(screen.runtime.bindLazyRowResources(to: try XCTUnwrap(screen.runtime.lazyForEaches.first), prepare: { row, _ in
                (ready[row.key], held, most) = (row, held + 1, max(most, held + 1))
            }, retire: { row in (ready[row.key], held) = (ready[row.key] == row ? nil : ready[row.key], held - 1) }))
        }
        XCTAssertEqual(early, 0)
        XCTAssertLessThan(most, 100)
    }
}
#endif
