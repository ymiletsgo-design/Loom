@testable import LoomDesktop
@testable import LoomRenderer
import CLoomHost
import LoomCompiler
import LoomCore
import XCTest

final class InterfaceScaleTests: DesktopTextTestCase {
    private typealias Point = (x: Double, y: Double)

    private static let scenes: [(name: String, source: String)] = [
        ("text", """
        VStack(alignment: .leading, spacing: 5) {
            Text("The quick brown fox").font(size: 13)
            Text("jumps over the lazy dog").font(size: 11).color("listGray")
            Text("Letters of a long line that has to wrap in the narrow window, and once more").font(size: 15).fontWeight(.medium).fillWidth()
        }.padding(9)
        """),
        ("lines and borders", """
        VStack(spacing: 7) {
            Divider()
            Rect().background("card").frame(width: 61, height: 23).border("accent", 1).cornerRadius(7)
            Rect().frame(width: 45, height: 19).border("#ff0000", 0.5)
            HStack(spacing: 3) { Rect().fill("text").frame(width: 1, height: 17); Rect().fill("accent").frame(width: 3, height: 17) }
        }.padding(11)
        """),
        ("clips, shadows and gradients", """
        HStack(spacing: 13) {
            ZStack { Rect().gradient(colors: ["#ff8000", "#0080ff"]).frame(width: 90, height: 70); Circle().fill("#ffffff").frame(width: 33, height: 33) }
                .frame(width: 57, height: 57).cornerRadius(13, curve: "continuous").clip()
            Rect().background("card").frame(width: 51, height: 41).cornerRadius(9).shadow(color: "#000000", radius: 8, y: 3, opacity: 0.5)
        }.padding(17)
        """),
        ("turned and scaled parts", """
        HStack(spacing: 23) {
            Text("Turned").font(size: 14).rotation(20)
            Rect().fill("accent").frame(width: 31, height: 31).scale(1.3).opacity(0.6)
            Path("M0 0 L10 0 L10 10 Z").fill("#00a000").frame(width: 37, height: 29)
        }.padding(25)
        """),
        ("glass", """
        ZStack {
            HStack(spacing: 0) { for i in range(12) { Rect().fill(i % 2 == 0 ? "#ff8000" : "#0080ff").fillHeight().frame(width: 40) } }
            Text("Glass").font(size: 14).padding(h: 19, v: 11).glass(radius: 17)
        }.fillWidth().fillHeight()
        """),
        ("a scrolled list", """
        state y = 37
        ScrollView(offset: $y) { VStack(spacing: 0) { for i in range(30) { Text("Row " + str(i)).font(size: 13).padding(h: 12, v: 7).fillWidth(); Divider() } } }.fillWidth().fillHeight()
        """)
    ]

    override func tearDown() {
        (Desktop.percent, Desktop.window.workArea) = (100, .zero)
        super.tearDown()
    }

    private func open(_ source: String, _ size: CGSize, night: Bool) throws -> Screen {
        let screen = try Screen(document: LoomCompiler.compile(source), title: "", size: size, state: [:])
        if night { screen.painter.type.palette = Palette(isDark: true) }
        return screen
    }

    /// `hostScales: false` lays out as at that scale, but the host shows the window as it is.
    private func shot(_ screen: Screen, percent: Int, monitor: Double, hostScales: Bool = true, _ steps: [Options.Step]) throws -> TestPNG.Picture {
        let file = temporaryFile(".png")
        var options = try Options(["scale.loom", "--shot", file.path, "--scale", "\(monitor)"])
        options.steps = steps
        Desktop.percent = percent
        if !hostScales { loom_host_scale_window(Desktop.window.id, 1) }
        defer { Desktop.percent = 100 }
        XCTAssertTrue(try runLed(screen, options))
        return try XCTUnwrap(TestPNG.decode(Data(contentsOf: file)))
    }

    private func compare(_ name: String, _ source: String, night: Bool, percent: Int, monitor: Double, _ steps: [Options.Step] = [],
                         file: StaticString = #filePath, line: UInt = #line) throws {
        let window = CGSize(width: 600, height: 300), factor = Double(percent) / 100, view = CGSize(width: window.width / factor, height: window.height / factor)
        let scaled = try shot(open(source, window, night: night), percent: percent, monitor: monitor, steps)
        let wanted = try shot(open(source, view, night: night), percent: percent, monitor: monitor * factor, hostScales: false, steps)
        let label = "\(name), \(percent) % at \(monitor), \(night ? "night" : "day")"
        XCTAssertEqual([scaled.width, scaled.height], [Int(600 * monitor), Int(300 * monitor)], label, file: file, line: line)
        guard scaled.width == wanted.width, scaled.height == wanted.height else { return XCTFail("\(label): \(wanted.width)x\(wanted.height) wanted", file: file, line: line) }
        var wrong = 0, largest = 0, first: Point?
        for index in scaled.rgba.indices where scaled.rgba[index] != wanted.rgba[index] {
            wrong += 1
            largest = max(largest, abs(Int(scaled.rgba[index]) - Int(wanted.rgba[index])))
            if first == nil { first = (Double(index / 4 % scaled.width), Double(index / 4 / scaled.width)) }
        }
        XCTAssertEqual(wrong, 0, "\(label): \(wrong) values differ, by \(largest) at most, first at \(first.map { "\($0.x), \($0.y)" } ?? "-")", file: file, line: line)
    }

    func testAScaledWindowHasThePixelsOfASmallerOneOnASharperMonitor() throws {
        for (name, source) in Self.scenes {
            for (percent, monitor) in [(125, 1.0), (125, 2.0), (150, 1.0), (150, 2.0)] {
                for night in [false, true] { try compare(name, source, night: night, percent: percent, monitor: monitor) }
            }
        }
    }

    func testTheScaleChangesThePictureAndAutoFollowsTheScreenInPoints() throws {
        let source = Self.scenes[1].source, window = CGSize(width: 600, height: 300)
        for monitor in [1.0, 2.0] {
            let shots = try [0, 110, 100].map { try shot(open(source, window, night: false), percent: $0, monitor: monitor, []).rgba }
            XCTAssertTrue(shots[0] == shots[1], "a screen of \(Desktop.window.workArea) at \(monitor)")
            XCTAssertTrue(shots[1] != shots[2], "at \(monitor)")
        }
    }

    func testAMenuInTheCornerLiesWholeInTheScaledWindow() throws {
        let source = """
        state name = "Ann"
        VStack { Spacer(); HStack { Spacer(); TextField("Name", text: $name).frame(width: 120, height: 28) } }.fillWidth().fillHeight()
        """
        for percent in [125, 150] {
            let factor = Double(percent) / 100
            let steps: [Options.Step] = [.menu(600 / factor - 20, 300 / factor - 10), .wait(1)]
            try compare("menu", source, night: false, percent: percent, monitor: 1, steps)
        }
    }
}
