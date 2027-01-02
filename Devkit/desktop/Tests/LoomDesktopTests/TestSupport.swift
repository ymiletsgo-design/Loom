import CLoomBridge
import CLoomHost
import Foundation
import LoomApp; import LoomCompiler
import LoomGeometry
@_exported import XCTest
@testable import LoomCore
@testable import LoomDesktop
@testable import LoomNavigation
@testable import LoomRenderer
@testable import LoomUI

func find(_ screen: Screen, _ id: String) -> Element? { screen.element(withId: id) }

func element(_ screen: Screen, _ id: String) throws -> Element { try XCTUnwrap(find(screen, id)) }

struct Drawn: Equatable {
    let name: String
    let alpha: Double
    let rect: CGRect
}

extension Screen {
    var replayedRows: Int {
        guard var read = hostedPage?.observe([.string("rowReplay")]), let count = read.count() else { XCTFail("Missing row counts"); return 0 }
        return count
    }

    func hear(_ event: @escaping (String, [Value]) -> Void) {
        emitted = { event($0, $1); return true }
    }
}

func node(_ screen: Screen, _ label: String) throws -> Access.Node { try XCTUnwrap(screen.accessNodes().first { $0.label == label }) }

func slot(_ index: Int) -> CGRect { CGRect(x: 4 + 98 * index, y: 4, width: 98, height: 40) }

func loudest(within seconds: Double) -> Float {
    var loudest: Float = 0, block = [Float](repeating: 0, count: 960)
    for _ in 0..<Int(seconds * 100) {
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
        _ = loom_mixer_render(0, &block, block.count)
        loudest = max(loudest, block.max() ?? 0)
    }
    return loudest
}

func stageFrames(_ size: CGSize, _ count: Int = 1, step: Double) {
    for _ in 0..<count {
        _ = RunLoop.main.run(mode: .default, before: .distantPast)
        Desktop.ahead += step
        loom_host_stage_frame(Float(size.width), Float(size.height), 1, LoomHostClock.now, frame)
    }
}

class ScreenTestCase: XCTestCase {
    var size: CGSize { CGSize(width: 200, height: 200) }
    var holdsClock: Bool { false }
    var events: [String] = []
    var time = 0.0

    func numbers(_ values: some Sequence<Int>) -> Value { .list(values.map(Value.int)) }

    func make(_ source: String, _ state: [String: Value] = [:], size: CGSize? = nil, rightToLeft: Bool = false, trust: LoomTrust = .app, held: Bool = false) throws -> Screen {
        let screen = try Screen(document: LoomCompiler.compile(source), title: "", size: size ?? self.size, state: state, rightToLeft: rightToLeft, trust: trust)
        if held || holdsClock { screen.clock.uptime = { 0 } }
        screen.hear { [unowned self] name, arguments in events.append(([name] + arguments.map(\.text)).joined(separator: " ")) }
        (events, time) = ([], 0)
        return screen
    }

    func seen(_ steps: () -> Void) -> [String] {
        events = []
        steps()
        return events
    }

    func take() -> [String] {
        defer { events = [] }
        return events
    }

    func open(_ source: String, _ state: [String: Value] = [:], size: CGSize? = nil, rightToLeft: Bool = false, trust: LoomTrust = .app, held: Bool = false) throws -> Screen {
        let screen = try make(source, state, size: size, rightToLeft: rightToLeft, trust: trust, held: held)
        draw(screen, at: 0, size: size)
        return screen
    }

    func draw(_ screen: Screen, at time: Double, size: CGSize? = nil) { screen.frame(size ?? self.size, scale: 1, time: time) }
}

private var scenePage: UInt64 = 0

extension Scenes {
    private var presented: LoomSceneFrame { loom_host_scene_frame(screen.hostedPage?.handle ?? 0, 0, nil, 0) }
    var images: Int { presented.count }
    var isRunning: Bool { screen.hostedPage?.observe([.string("sceneMotion")])?.firstFlag == true }

    func picture(_ index: Int) -> (width: Int, height: Int, pixels: [UInt8])? {
        guard let handle = screen.hostedPage?.handle else { return nil }
        scenePage = handle
        loom_host_stage_frame(Float(screen.size.width), Float(screen.size.height), Float(screen.painter.scale), screen.clock.advanced) { w, h, scale, _ in
            _ = loom_host_page_draw(scenePage, w, h, scale)
        }
        scenePage = 0
        guard screen.canCapture(screen.runtime.root) else { return nil }
        let frame = loom_host_scene_frame(handle, index, nil, 0)
        guard frame.width > 0, frame.height > 0 else { return nil }
        var pixels = [UInt8](repeating: 0, count: frame.width * frame.height * 4)
        let read = loom_host_scene_frame(handle, index, &pixels, pixels.count)
        return read.width == frame.width && read.height == frame.height ? (frame.width, frame.height, pixels) : nil
    }
}

class SceneTestCase: DesktopTextTestCase {
    override var holdsClock: Bool { true }

    override func setUp() {
        super.setUp()
        hold(GlassHost.capturing, false) { GlassHost.capturing = $0 }
        loom_host_scene_draw_ms(1)
        addTeardownBlock { loom_host_scene_draw_ms(0) }
    }
}

class DesktopTextTestCase: ScreenTestCase {
    override class func setUp() {
        super.setUp()
        prepareDesktopText()
    }

    override func setUp() {
        super.setUp()
        hold(GlassHost.capturing, false) { GlassHost.capturing = $0 }
    }

    func searchPlace(_ screen: Screen, _ id: String, _ offset: Int) throws -> CGPoint {
        let other = screen.rustFieldElement?.style.id
        if other != id {
            XCTAssertTrue(screen.focus(on: id))
            draw(screen, at: 0)
        }
        let caret = try XCTUnwrap(screen.typing.flatMap { screen.caret($0.session, offset..<offset) })
        if let other, other != id { XCTAssertTrue(screen.focus(on: other)) } else if other == nil { screen.unfocus() }
        return CGPoint(x: caret.minX, y: caret.midY)
    }
}

class DesktopStageTestCase: XCTestCase {
    override func setUpWithError() throws {
        try super.setUpWithError()
        DesktopStage.install()
    }

    override func tearDown() {
        Desktop.leaveStage()
        super.tearDown()
    }
}

class LayerWindowTestCase: OpenStageTestCase {
    var size = CGSize(width: 400, height: 300)

    func openWindow(_ title: String, with views: LoomHostView..., in existingWindow: LoomViewWindow? = nil) throws {
        window = existingWindow ?? LoomViewWindow(size: size)
        for view in views { window.root.addSubview(view) }
        stage = try DesktopStage(window, title: title)
        stage.show()
    }

    func shown(_ key: String) -> [LoomRecord] { stage.shown(key) }
}

class DesktopStageTextTestCase: DesktopStageTestCase {
    override class func setUp() {
        super.setUp()
        prepareDesktopText()
    }
}

class SteppedScreenTestCase: ScreenTestCase {
    func run(_ screen: Screen, _ seconds: Double) {
        for _ in 0..<Int((seconds * 60).rounded()) {
            time += 1.0 / 60
            draw(screen, at: time)
        }
    }

    func set(_ screen: Screen, _ name: String, _ value: Value) {
        screen.runtime.set(name, value)
        draw(screen, at: time)
    }
}

let twoFields = """
    state note = ""
    state draft = ""
    VStack(spacing: 10) {
        TextField("Note", text: $note).fillWidth().id("note")
        TextField("Draft", text: $draft).lineLimit(4).fillWidth().id("draft")
    }
    """

class OpenStageTestCase: DesktopStageTextTestCase {
    var window: LoomViewWindow!
    var stage: DesktopStage!

    func sendLed(_ events: @escaping () -> Void) { ledSteps([events]) }

    @discardableResult
    func ledSteps(_ steps: [() -> Void], wait: Double = 0) -> Data {
        let size = window.root.bounds.size
        var picture = Data()
        guard let page = Desktop.main.lead() else { XCTFail("the stage leads no page"); return picture }
        loom_host_open_window(0, "Loom", Float(size.width), Float(size.height), false, false, page)
        var next = 0
        XCTAssertNoThrow(picture = try captureData(size, wait: wait, step: { _ in
            guard next < steps.count else { return false }
            steps[next]()
            next += 1
            return true
        }))
        return picture
    }

    func press(_ name: String, _ modifiers: UInt32 = 0) throws { key(0, UInt32(try XCTUnwrap(Screen.keys.firstIndex(of: name), name)), modifiers) }

    func makeMenu(_ entries: [LoomMenuEntry], context: LoomUIContext = LoomUIContext(theme: .light, localize: { $0 }), consumeOutsideClick: Bool = false) throws -> LoomMenuPresenter {
        let rows = try LoomCompiler.compile("""
        state items = []
        VStack(spacing: 0) { for item, i in items { Rect().frame(width: 160, height: 28).onTap { emit("menuPick", i) }.id("menu.\\(i)") } }.frame(width: 160)
        """)
        return LoomMenuPresenter(entries: entries, style: .init(backdrop: .veil, dark: false, fill: .white, consumeOutsideClick: consumeOutsideClick)) { items in
            LoomView(document: rows, context: context, initialState: ["items": items], trust: .app, rendersInitially: false)
        }
    }

    override func tearDown() {
        (window, stage) = (nil, nil)
        super.tearDown()
    }
}

class WindowStageTestCase: OpenStageTestCase {
    var size: CGSize { CGSize(width: 400, height: 300) }
    var title: String { "Loom" }

    override func setUpWithError() throws {
        try super.setUpWithError()
        window = LoomViewWindow(size: size)
        stage = try DesktopStage(window, title: title)
        stage.show()
    }

    func lift() {
        _ = stage.endScroll(.ended)
    }
}

final class TestSheet: LoomHostView, PaintedPane {
    var picture: UInt32?
    let cursor: UInt32 = 2
    var text: PaneText?
    var edits: [PaneEdit] = [], scrolls = true
    var log: [String] = [], heard: [UInt32] = []
    func edit(_ change: PaneEdit) { edits.append(change) }
    func place(_: CGRect, clip _: CGRect, in _: UInt32) {}
    func unplace() {}
    func takeFocus(step: Int32) { log.append("take \(step)") }
    func focusChanged(_ focused: Bool) { log.append(focused ? "focus" : "blur") }
    func mouse(_ kind: UInt32, at p: CGPoint, button: UInt32, clicks: UInt32, modifiers: UInt32) {
        heard.append(kind)
        log.append("mouse \(kind) \(Int(p.x)),\(Int(p.y))")
    }
    func scroll(at p: CGPoint, dx: Double, dy: Double, modifiers: UInt32) -> Bool { log.append("scroll \(Int(p.x)),\(Int(p.y)) \(Int(dy))"); return scrolls }
}

class HostedEditorTestCase: OpenStageTestCase {
    var size: CGSize { CGSize(width: 400, height: 300) }
    var view: LoomView!
    var editor: LoomTypesetEditor!

    override func tearDown() {
        editor?.detach()
        (view, editor) = (nil, nil)
        super.tearDown()
    }

    func settle() { stageFrames(size, 4, step: 0.5) }

    func mountEditor(frame: CGRect, attributes: [NSAttributedString.Key: Any]? = nil, extra: [LoomHostView] = [], in shown: LoomViewWindow? = nil, prepare: (LoomView) -> LoomHostView = { $0 }) throws {
        view = LoomView(document: try LoomCompiler.compile("Rect().fillWidth().fillHeight()"), context: LoomUIContext(theme: .light, localize: { $0 }), frame: frame, trust: .app)
        window = shown ?? LoomViewWindow(size: size)
        extra.forEach { window.root.addSubview($0) }
        window.root.addSubview(prepare(view))
        stage = try DesktopStage(window, title: "Editor")
        stage.show()
        editor = LoomTypesetEditor(attributes: attributes)
        editor.caretBlinkInterval = 0
        editor.attach(to: view)
    }
}

extension PaintStage {
    func element(_ id: String) throws -> Element {
        func search(_ e: Element) -> Element? { e.style.id == id ? e : e.children.lazy.compactMap(search).first }
        return try XCTUnwrap(session.runtime.root.flatMap(search))
    }
}

extension DesktopStage {
    func shown(_ key: String) -> [LoomRecord] {
        guard case let .list(items)? = screen.runtime.value(of: "views") else { return [] }
        return items.compactMap { item in
            guard case let .record(record) = item, record[key] != .string("") else { return nil }
            return record
        }
    }

    func draw(in size: CGSize, at time: Double = 0) {
        arrange(in: size, scale: 1, time: time)
        screen.frame(size, scale: 1, time: time)
    }
}

class TestRenderWindow: LoomRenderWindow {
    let id: UInt32
    let typing = LoomTyping()
    var isOccluded = false
    var screen: Screen?
    var isActive: Bool { loom_host_active() }
    var wake: Double?
    var redraws = 0
    var offers: [String] = []
    var cursors: [UInt32] = []
    var keyboards: [Bool?] = []
    var field: RenderedField?
    var announcements = Announcements()
    var shown: [Screen] { [screen].compactMap { $0 } }
    var stage: DesktopStage?

    init(_ id: UInt32 = 0) { self.id = id }

    func perform<T>(_ work: () throws -> T) rethrows -> T {
        let current = RenderWindows.current
        RenderWindows.current = self
        defer { RenderWindows.current = current }
        return try work()
    }

    func redraw(_ reason: UInt32) { redraws += 1 }
    func wake(after seconds: Double, reason: UInt32) { wake = seconds }
    func retitle(_ title: String) {}
    func show(cursor: UInt32, held: Bool) { cursors.append(cursor) }
    func dragFiles(_ paths: [String], from screen: Screen, picture: () -> (FlightPicture, CGRect)?) -> Bool { false }
    func dragText(_ text: String) { offers.append(text) }
    func publish(_ field: RenderedField) {
        keyboards.append(field.opensKeyboard)
        self.field = field
    }
}

struct PaintedText {
    let text: String, segments: [(range: NSRange, text: String)]
    fileprivate let page: RustHostedPage, place: Int, generation: Int

    var letters: [(range: NSRange, rect: CGRect)] {
        var at = 0
        return text.flatMap { letter in
            let range = NSRange(location: at, length: letter.utf16.count)
            at = NSMaxRange(range)
            return rects(range).map { (range, $0) }
        }
    }

    func rects(_ bytes: Range<Int>) -> [CGRect] { rects(text.units(bytes)) }

    private func rects(_ range: NSRange) -> [CGRect] {
        segments.enumerated().flatMap { index, segment -> [CGRect] in
            let part = NSIntersectionRange(segment.range, range)
            guard part.length > 0, var reply = page.observe([.string("findMarks"), .int(generation), .list([index, part.location - segment.range.location, part.length].map(Value.int)), .null]),
                  reply.count() == 1, reply.count() == place else { return [] }
            return reply.items { $0.rect() } ?? []
        }
    }
}

func shapedWidth(_ text: String, _ face: Face) -> Double {
    let shaper = HostTextShaper()
    return shaper.width(of: text, style: shaper.style(face))
}

extension Screen {
    func letters(_ e: Element, _ bytes: Range<Int>) throws -> [CGRect] { try painted(e).rects(bytes) }

    func baseline(_ e: Element) throws -> CGFloat {
        let face = try XCTUnwrap(hostedPage?.textStyles(e)?.faces.first).face
        return try XCTUnwrap(painted(e).letters.first).rect.minY + CGFloat(HostTextShaper().metrics(face).ascent)
    }

    func painted(_ e: Element) throws -> PaintedText {
        let page = try XCTUnwrap(hostedPage), text = try XCTUnwrap(page.text(e)).text
        var texts: [Element] = []
        runtime.root.forEachInSubtree { if $0.kind == .text, $0.style.secretText.isEmpty { texts.append($0) } }
        XCTAssertNotNil(page.observe([.string("findTexts"), .list([]), .bool(true)]))
        var reply = try XCTUnwrap(page.observe([.string("findGlyphs"), .null, .int(1 << 20), .list([])]))
        let generation = try XCTUnwrap(reply.count())
        XCTAssertNotNil(reply.byte())
        let segments = try XCTUnwrap(reply.items { item in item.count().flatMap { start in item.text().map { (range: NSRange(location: start, length: $0.utf16.count), text: $0) } } })
        return PaintedText(text: text, segments: segments, page: page, place: try XCTUnwrap(texts.firstIndex { $0 === e }), generation: generation)
    }
}

func windowQuestion(_ size: CGSize, _ time: Double) -> [UInt8] {
    [4] + [Double(size.width), Double(size.height), 1, time].flatMap { number in (0 ..< 8).map { UInt8(truncatingIfNeeded: number.bitPattern >> ($0 * 8)) } }
}

func windowAnswer(_ screen: Screen, _ size: CGSize, _ time: Double) -> UInt8? {
    guard let answer = screen.runtime.answersWindow?(windowQuestion(size, time)) else { return nil }
    func number(at start: Int) -> Int { (0 ..< 4).reduce(0) { $0 | Int(answer[start + $1]) << ($1 * 8) } }
    return answer[(0 ..< number(at: 0)).reduce(4) { at, _ in at + 4 + number(at: at) + 17 }]
}

func showAsDrawn(_ screens: [Screen]) throws {
    for page in screens.compactMap(\.runtime.pageSession?.handle) { _ = try page.present(page.scope(), success: true) }
}

func texts(_ element: Element) -> [String] {
    (element.kind == .text ? [element.style.text] : []) + element.children.flatMap(texts)
}

func pixel(_ image: LoomPixelImage, _ x: Int, _ y: Int) -> [UInt8] { Array(image.pixels[y * image.bytesPerRow + x * 4 ..< y * image.bytesPerRow + x * 4 + 4]) }

extension Screen { func pagePress(_ kind: Int, _ p: CGPoint) { hostedPointer([[.int(kind), .double(p.x), .double(p.y)] + (kind == 0 ? [.int(1)] : [.null, .bool(false), .int(1)])], at: p, modifiers: 0) } }

func runLed(_ screen: Screen, _ options: Options) throws -> Bool {
    if Desktop.stage == nil, let page = screen.leadPage() {
        loom_host_open_window(0, screen.title, Float(screen.initialSize.width), Float(screen.initialSize.height), false, false, page)
    }
    return try Desktop.run(screen, options)
}

func pictureData(_ screen: Screen, _ options: [String] = [], steps: [Options.Step] = []) throws -> Data {
    let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".png")
    defer { try? FileManager.default.removeItem(at: file) }
    var request = try Options(["page.loom"] + options + ["--shot", file.path])
    request.steps += steps
    XCTAssertTrue(try runLed(screen, request))
    return try Data(contentsOf: file)
}

func pictureData(_ source: String, _ size: CGSize, _ options: [String] = [], trust: LoomTrust? = nil) throws -> Data {
    let document = try trust.map { try LoomCompiler.compile(source, trust: $0) } ?? LoomCompiler.compile(source)
    return try pictureData(Screen(document: document, title: "", size: size, state: [:]), options)
}

let swiftMotionFixtures = (0..<3).reduce(URL(fileURLWithPath: #filePath)) { path, _ in path.deletingLastPathComponent() }
    .appendingPathComponent(LoomSystem.current == .windows ? "fixtures/windows" : "fixtures")
private(set) var capture: (frame: ((Double) -> Void)?, step: (Int) -> Bool)?
private var captureWait = 0.0

func presentFrame(_ screen: Screen, _ size: CGSize, scale: Double = 1) {
    let previous = capture
    capture = ({ screen.frame(size, scale: $0, time: 0) }, { _ in false })
    defer { capture = previous }
    loom_host_stage_frame(Float(size.width), Float(size.height), Float(scale), 0) { _, _, scale, _ in capture?.frame?(Double(scale)) }
}

func captureData(_ size: CGSize, _ scale: Double = 1, wait: Double = 0, frame: ((Double) -> Void)? = nil, step: @escaping (Int) -> Bool = { _ in false }) throws -> Data {
    let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".png")
    capture = (frame, step)
    captureWait = wait
    defer { capture = nil; try? FileManager.default.removeItem(at: file) }
    XCTAssertTrue(loom_host_capture(file.path, Float(size.width), Float(size.height), Float(scale), { width, height, scale, time in
        if let paint = capture?.frame { paint(Double(scale)) } else { LoomDesktopTests.frame(width, height, scale, time) }
    }, { capture?.step(Int($0)) == true ? captureWait : -1 }))
    return try Data(contentsOf: file)
}

func frame(_ width: Float, _ height: Float, _ scale: Float, _ time: Double) {
    let size = CGSize(width: Double(width), height: Double(height)), time = Desktop.now(at: time)
    Desktop.stage?.arrange(in: size, scale: Double(scale), time: time)
    Desktop.drawsFrames = true
    Desktop.stepFrames()
    Desktop.screen?.frame(size, scale: Double(scale), time: time)
    LeftTimers.stop()
}

func scrolls(at _: CGPoint, file: StaticString = #filePath, line: UInt = #line) -> Bool {
    XCTFail("the wheel press asks the page in Rust", file: file, line: line)
    return false
}

private func told(_ kind: UInt8, _ head: [UInt8] = [], _ words: [UInt32] = [], _ numbers: [Float] = [], _ text: String = "") -> [UInt8] {
    [kind] + head + words.flatMap { word in (0 ..< 4).map { UInt8(truncatingIfNeeded: word >> ($0 * 8)) } }
        + numbers.flatMap { number in (0 ..< 8).map { UInt8(truncatingIfNeeded: Double(number).bitPattern >> ($0 * 8)) } } + Array(text.utf8)
}

func mouse(_ kind: UInt32, _ x: Float, _ y: Float, _ button: UInt32, _ clicks: UInt32, _ modifiers: UInt32) {
    _ = offered(told(0, [], [kind == 6 ? 0 : kind == 7 ? 1 : kind, button, clicks, modifiers], [x, y]))
}

func scroll(_ x: Float, _ y: Float, _ dx: Float, _ dy: Float, _ precise: Bool, modifiers: UInt32 = 0) {
    for turn: UInt8 in 0 ... 1 where offered(told(1, [turn, precise ? 1 : 0], [modifiers], [x, y, dx, dy])).flags & 1 != 0 { return }
}

func key(_ kind: UInt32, _ code: UInt32, _ modifiers: UInt32) {
    guard kind == 0 else { _ = offered(told(2, [2], [modifiers])); return }
    guard Int(code) < Screen.keys.count else { return }
    for turn: UInt8 in 0 ... 1 where offered(told(2, [turn], [modifiers], [], Screen.keys[Int(code)])).flags & 1 != 0 { return }
}

func keyUp(_ name: String, physical: UInt32 = 0) {
    _ = offered(told(3, [], [physical], [], name))
}

func typeText(_ kind: UInt32, session: UInt32, range: Range<Int>? = nil, text: String, selected: Range<Int>? = nil, physical: UInt32 = 0) {
    let ends = [range, selected].flatMap { $0.map { [UInt32($0.lowerBound), UInt32($0.upperBound)] } ?? [.max, .max] }
    _ = offered(told(4, [], [kind, physical, session] + ends, [], text))
}

func paintedData(_ size: CGSize, _ frame: @escaping (Double) -> Void) throws -> Data { try captureData(size, frame: frame) }

func capturedPixels(_ picture: Data, byteCount: Int, draw: (@escaping () -> Void) throws -> Void) throws -> [UInt8] {
    let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".png")
    defer { try? FileManager.default.removeItem(at: file) }
    try picture.write(to: file)
    let id = loom_image_open(file.path)
    defer { loom_image_close(id) }
    var bytes = [UInt8](repeating: 0, count: byteCount), read = false
    try draw { if !read { read = loom_image_copy(id, &bytes, byteCount) } }
    XCTAssertTrue(read)
    return bytes
}

func film(_ screen: Screen, _ size: CGSize, _ scale: Double, steps: Int, rate: Double = 60, _ act: @escaping (Int) -> Void) throws -> Data {
    var time = 0.0
    screen.clock.uptime = { time }
    return try captureData(size, scale, frame: { screen.frame(size, scale: $0, time: time) }, step: { step in
        guard step < steps else { return false }
        time = Double(step + 1) / rate
        act(step)
        return true
    })
}

extension XCTestCase {
    func picturePixel(_ picture: FlightPicture?, _ x: Int, _ y: Int) throws -> [UInt8] {
        let id = try XCTUnwrap(picture).id, width = Int(loom_image_width(id)), count = width * Int(loom_image_height(id)) * 4
        var bgra = [UInt8](repeating: 0, count: count)
        XCTAssertTrue(loom_image_copy(id, &bgra, count))
        return Array(bgra[((y * width + x) * 4)...].prefix(4))
    }

    func hold<T>(_ old: T, _ new: T, _ write: @escaping (T) -> Void) {
        write(new)
        addTeardownBlock { write(old) }
    }

    func keepGlass() {
        let glass = (GlassSetting.requested, GlassSetting.supported, GlassSetting.systemReducesTransparency)
        addTeardownBlock { (GlassSetting.requested, GlassSetting.supported, GlassSetting.systemReducesTransparency) = glass }
    }

    func temporaryFile(_ name: String) -> URL {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + name)
        addTeardownBlock { try? FileManager.default.removeItem(at: file) }
        return file
    }

    func temporaryFolder() throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        return folder
    }
}

final class DesktopInputEvent: LoomInputEvent {
    let eventKind: LoomEventKind, eventWindow: LoomHostWindow? = nil
    let eventPhase: LoomEventPhase, eventMomentum: LoomEventPhase = [], eventModifiers: LoomModifierFlags = []
    let rawScrollDelta = (x: 0.0, y: 0.0, count: 0)
    let timestamp: TimeInterval, locationInWindow: CGPoint
    let eventNumber = 0, clickCount: Int
    let deltaX: CGFloat = 0, deltaY: CGFloat = 0, scrollingDeltaX: CGFloat, scrollingDeltaY: CGFloat = 0, magnification: CGFloat = 0
    let hasPreciseScrollingDeltas: Bool, isDirectionInvertedFromDevice = false, isARepeat = false
    let rotation: Float = 0, keyCode: UInt16 = 0
    let characters: String? = nil, charactersIgnoringModifiers: String? = nil

    init(_ kind: LoomEventKind, at point: CGPoint, clickCount: Int = 1, dx: CGFloat = 0, phase: LoomEventPhase = [], precise: Bool = false, time: TimeInterval = LoomHostMotion.now()) {
        (eventKind, locationInWindow, self.clickCount, scrollingDeltaX, eventPhase, hasPreciseScrollingDeltas, timestamp) = (kind, point, clickCount, dx, phase, precise, time)
    }
}
