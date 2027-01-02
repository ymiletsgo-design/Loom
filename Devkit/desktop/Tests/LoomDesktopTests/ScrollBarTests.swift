@testable import LoomDesktop
@testable import LoomRenderer
import LoomCompiler
@testable import LoomCore
import XCTest

final class ScrollBarTests: ScreenTestCase {
    private static let rows = """
    VStack(spacing: 0) {
        for row in range(25) key row { Rect().frame(width: 200, height: 40) }
    }
    """

    private func list() -> String { "ScrollView { \(Self.rows) }.fillWidth().fillHeight()" }

    private func scroll(_ screen: Screen) throws -> Element {
        try XCTUnwrap(screen.hit(CGPoint(x: 100, y: 100)) { $0.kind == .scroll }?.element)
    }

    private func step(_ screen: Screen, _ seconds: Double = 1) {
        time += seconds
        screen.frame(size, scale: 1, time: time)
    }

    private func indicatorPicture(_ theme: String, style: LoomScrollIndicator.Style?, expanded: Bool = false, age: Double = 0) throws -> TestPNG.Picture {
        let saved = LoomScrollIndicator.style
        defer { LoomScrollIndicator.style = saved }
        LoomScrollIndicator.style = style
        let stage = try PaintStage(list(), size, theme: theme)
        stage.frame(0)
        let scroll = try scroll(stage.screen), knob = try XCTUnwrap(stage.screen.knob(of: scroll))
        stage.screen.hover(CGPoint(x: knob.midX, y: knob.midY))
        if !expanded { stage.screen.hover(CGPoint(x: size.width / 2, y: size.height / 2)) }
        return try XCTUnwrap(TestPNG.decode(try stage.shot(age)))
    }

    func testTheSkinPaintsDayAndNightColorsAndTheCornerRadius() throws {
        let day = LoomColor.loomSRGB(red: 1, green: 0, blue: 0, alpha: 1)
        let night = LoomColor.loomSRGB(red: 0, green: 0, blue: 1, alpha: 1)
        func style(_ radius: CGFloat) -> LoomScrollIndicator.Style {
            .init(width: 8, radius: radius, inset: 4, day: day, night: night, top: 6, hoverWidth: 10)
        }
        let square = try indicatorPicture("Day", style: style(0))
        let round = try indicatorPicture("Day", style: style(4))
        let dark = try indicatorPicture("Night", style: style(2))
        XCTAssertTrue(square.rgb(192, 16) == (255, 0, 0))
        XCTAssertTrue(round.rgb(192, 16) == (255, 0, 0))
        XCTAssertTrue(dark.rgb(192, 16) == (0, 0, 255))
        XCTAssertTrue(square.rgb(188, 6) == (255, 0, 0))
        XCTAssertFalse(round.rgb(188, 6) == (255, 0, 0))
        let wide = try indicatorPicture("Day", style: style(2), expanded: true)
        XCTAssertTrue(wide.rgb(186, 16) == (255, 0, 0))
        XCTAssertFalse(round.rgb(186, 16) == (255, 0, 0))
    }

    func testTheSkinUsesThePaletteForMissingColorsAndCombinesAlphaWithFade() throws {
        var style = LoomScrollIndicator.Style(width: 8, radius: 2, inset: 4, day: nil, night: nil, hold: 1, fade: 1)
        for theme in ["Day", "Night"] {
            let palette = Palette(isDark: theme == "Night")
            let text = palette.ink(.token("text"), "text").faded(0.35)
            let previousInk = LoomColor.loomSRGB(red: text.r, green: text.g, blue: text.b, alpha: text.a)
            let previous = LoomScrollIndicator.Style(width: LoomScroller.width, radius: LoomScroller.width / 2, inset: LoomScroller.inset, day: previousInk, night: previousInk)
            XCTAssertEqual(try indicatorPicture(theme, style: nil).rgba, try indicatorPicture(theme, style: previous).rgba)
            style.day = nil
            style.night = nil
            let fallback = try indicatorPicture(theme, style: style)
            let ink = palette.ink(.token("secondary"), "secondary").opaque(0.6)
            let color = LoomColor.loomSRGB(red: ink.r, green: ink.g, blue: ink.b, alpha: ink.a)
            if theme == "Day" { style.day = color } else { style.night = color }
            XCTAssertEqual(try indicatorPicture(theme, style: style).rgba, fallback.rgba)
        }
        style.day = .loomSRGB(red: 1, green: 0, blue: 0, alpha: 1)
        let full = try indicatorPicture("Day", style: style)
        let fading = try indicatorPicture("Day", style: style, age: 1.5)
        style.day = .loomSRGB(red: 1, green: 0, blue: 0, alpha: 0.5)
        let translucent = try indicatorPicture("Day", style: style)
        XCTAssertEqual(fading.rgba, translucent.rgba)
        XCTAssertFalse(full.rgb(192, 16) == translucent.rgb(192, 16))
    }

    func testFilesDroppedOnTheBarReachTheScreenBelow() throws {
        let window = try open("ScrollView { Media(\"screen:child\").frame(width: 200, height: 1000) }.fillWidth().fillHeight()")
        let child = try open("Rect().fillWidth().fillHeight().onDrop { emit(\"drop\", files.count) }")
        window.embedded = { $0 == "screen:child" ? child : nil }
        step(window)
        window.files = ["/tmp/a.png"]
        XCTAssertTrue(window.dropFiles(at: CGPoint(x: 195, y: 100)))
        XCTAssertEqual(events, ["drop 1"])
    }
}

extension Screen {
    func knob(of element: Element, expanded: Bool = false) -> CGRect? {
        let insets = element.styleScrollerInsets ?? (0, 0)
        let geometry = [element.frame.width, element.frame.height, element.contentSize.height, element.scrollPosition, 1024,
                        insets.top, insets.bottom, element.contentInsetTop, element.contentInsetBottom]
        var reply = runtime.request([.string("barKnobs")] + geometry.map { .double(Double($0)) }, observing: true)
        guard let resting = reply?.rect(), reply?.double() != nil, let wide = reply?.rect() else { return nil }
        return expanded ? wide : resting
    }
}
