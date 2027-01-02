#if os(Linux) || os(Windows)
@testable import LoomDesktop
@testable import LoomRenderer
import LoomCompiler
@testable import LoomCore
import LoomUI
import XCTest

final class RustHostedPicksTests: XCTestCase {
    private var reference = HostedFrames(), time = 0.0, told: [String] = []

    private static let pages = [
        "Segments(titles: [\"Day\", \"Night\", \"Dusk\"], selected: at)\(act).frame(width: 240, height: 40)",
        "Segments(titles: [\"Day\", \"Night\", \"Dusk\"], selected: at)\(act).background(\"#3a86ff\").frame(width: 240, height: 40)",
        "StepSlider(value: at, steps: [\"S\", \"M\", \"L\", \"XL\"], markers: [12, 16])\(act).frame(width: 260, height: 70)",
        "StepSlider(value: at, steps: [\"S\", \"M\", \"L\", \"XL\"], markers: [12, 16])\(act).frame(width: 260, height: 70).opacity(0.5)",
    ]
    private static let act = ".onChange { at = newValue\n emit(\"pick\", newValue) }"
    private static let bar = """
    meta tabGroup = "tabs"
    meta tabGroupState = "group"
    state group = ["selected": 0, "reorder": false, "hidden": false]
    on tabSelect(index, dragged) { group = [...group, "selected": index]
        emit("pick", index) }
    ZStack(alignment: .topLeading) {
        HStack(spacing: 0) { for i in range(3) key i { Text("Tab " + str(i)).frame(width: 80, height: 40).id("tabs.item." + str(i)) } }
            .id("tabs").frame(width: 240, height: 40).background(.background)
    }.frame(width: 320, height: 100)
    """

    override func setUp() {
        super.setUp()
        prepareDesktopText()
        keepGlass()
        (GlassSetting.requested, GlassSetting.supported) = (.gpui, { true })
        hold(LoomTabGroup.now, { [unowned self] in time }) { LoomTabGroup.now = $0 }
        hold(LoomTabGroup.eventTime, { [unowned self] in time }) { LoomTabGroup.eventTime = $0 }
        hold(LoomTabGroup.reduceMotion, { false }) { LoomTabGroup.reduceMotion = $0 }
    }

    private func open(_ line: String, rtl: Bool = false) throws -> Screen {
        (time, told) = (0, [])
        let source = line.hasPrefix("meta") ? line : "state at = 1\nZStack { \(line) }.frame(width: 320, height: 100).background(.background)"
        let screen = try Screen(document: LoomCompiler.compile(source), title: "", size: CGSize(width: 320, height: 100), state: [:], rightToLeft: rtl)
        screen.clock.uptime = { [unowned self] in self.time }
        screen.painter.keyWindow = { true }
        screen.hear { [unowned self] name, values in self.told.append(([name] + values.map(\.text)).joined(separator: " ")) }
        return screen
    }

    private func shot(_ screen: Screen, _ scale: Double = 1, after pause: Double = 0, step: @escaping (Int) -> Bool = { _ in false }) throws -> Data {
        time += pause
        defer { XCTAssertTrue(screen.drawsRustPage) }
        return try captureData(screen.size, scale, frame: { screen.frame(screen.size, scale: $0, time: self.time) }, step: step)
    }

    private func film(_ line: String, rust: Bool, _ scale: Double, rtl: Bool) throws -> [Data] {
        if !rust {
            let frame = try reference.next(name)
            told = try XCTUnwrap(frame.events)
            return try XCTUnwrap(frame.film)
        }
        let screen = try open(line, rtl: rtl), y = line.hasPrefix("Step") ? 60.0 : 50.0
        let from = CGPoint(x: 160, y: y), to = CGPoint(x: 236, y: y)
        var steps: [(pause: Double, act: () -> Void)] = [(0, {}), (0, { screen.pagePress(0, from) }), (0.1, {}), (0.4, {})]
        steps += [(0.05, { screen.hostedPointer([[.int(6), .double(to.x), .double(to.y), .double(Double(screen.dragThreshold))]], at: to, modifiers: 0) }), (0.4, {}), (0, { screen.pagePress(1, to) })]
        steps += [0.1, 0.1, 0.3, 0.8].map { ($0, {}) }
        var shots = try steps.map { step in
            step.act()
            time += step.pause
            return try shot(screen, scale)
        }
        screen.runtime.set("at", .int(0))
        shots += try [0, 0.1, 0.8].map { try shot(screen, scale, after: $0) }
        return shots
    }

    func testSegmentsAndStepsAreDrawnByRustAsBySwift() throws {
        for line in Self.pages {
            for (scale, rtl, isFlat) in [(1.0, false, false), (1.25, false, false), (2, true, false), (1, false, true)] {
                GlassSetting.systemReducesTransparency = isFlat
                let swift = try film(line, rust: false, scale, rtl: rtl), said = told
                let rust = try film(line, rust: true, scale, rtl: rtl)
                XCTAssertEqual(rust.count, swift.count)
                XCTAssertEqual(zip(swift, rust).enumerated().filter { $1.0 != $1.1 }.map(\.offset), [], "\(line) \(scale) \(rtl) \(isFlat)")
                XCTAssertGreaterThan(Set(swift).count, 3)
                XCTAssertEqual(told, said)
                XCTAssertEqual(told.count, 1)
            }
        }
    }

    private func tap(_ source: String, at point: CGPoint, wait: Double) throws -> Screen {
        let screen = try open(source)
        _ = try shot(screen)
        screen.pagePress(0, point)
        _ = try shot(screen, after: 0.05)
        screen.pagePress(1, point)
        _ = try shot(screen, after: wait)
        return screen
    }

    func testAPickThatWaitsReachesTheAppOnceWhenThePageCloses() throws {
        for waits in [0.1, 1] {
            let screen = try tap(Self.pages[2], at: CGPoint(x: 236, y: 60), wait: waits)
            XCTAssertEqual(told.count, waits < 0.42 ? 0 : 1)
            screen.reportSteps()
            screen.reportSteps()
            _ = try shot(screen, after: 1)
            XCTAssertEqual(told, ["pick 3"])
        }
    }

    #if os(Linux)
    func testAThumbThatRisesWithoutGlassIsDrawnOnce() throws {
        if ProcessInfo.processInfo.environment["LOOM_GLASS"] != "flat" {
            let child = Process()
            child.executableURL = URL(fileURLWithPath: CommandLine.arguments[0])
            child.arguments = ["LoomDesktopTests.RustHostedPicksTests/\(#function.dropLast(2))"]
            child.environment = ProcessInfo.processInfo.environment.merging(["LOOM_GLASS": "flat"]) { $1 }
            try child.run()
            child.waitUntilExit()
            return XCTAssertEqual(child.terminationStatus, 0)
        }
        GlassSetting.requested = .flat
        for line in Self.pages.suffix(2) {
            let swift = try film(line, rust: false, 1.25, rtl: false), rust = try film(line, rust: true, 1.25, rtl: false)
            XCTAssertEqual(zip(swift, rust).enumerated().filter { $1.0 != $1.1 }.map(\.offset), [], line)
        }
    }

    func testAClickOnATabReachesTheApp() throws {
        _ = try tap(Self.bar, at: CGPoint(x: 200, y: 20), wait: 1)
        XCTAssertEqual(told, ["pick 2"])
    }
    #endif
}
#endif
