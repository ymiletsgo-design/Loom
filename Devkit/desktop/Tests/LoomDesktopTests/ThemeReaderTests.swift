@testable import LoomDesktop
@testable import LoomRenderer
import LoomCompiler
import LoomCore
import XCTest

final class ThemeReaderTests: ScreenTestCase {
    override var size: CGSize { CGSize(width: 200, height: 100) }
    private let point = CGPoint(x: 50, y: 50)

    private func numbers(_ value: Value?) -> [Double]? { value?.asList?.compactMap(\.asDouble) }

    private func numbers(_ ink: Ink) -> [Double] { [ink.r, ink.g, ink.b, ink.a] }

    func testComponentsAndKeyFollowTheTheme() throws {
        let screen = try open("""
        import theme
        state ink = nil from theme.components(.text)
        state pair = nil from theme.components([.accent, "#ff000080", "nosuchtoken"])
        state key = 0 from theme.key()
        Text(str(key))
        """)
        XCTAssertEqual(numbers(screen.runtime.value(of: "ink")), [0, 0, 0, 1])
        let pair = try XCTUnwrap(screen.runtime.value(of: "pair")?.asList)
        XCTAssertEqual(pair.count, 3)
        XCTAssertEqual(numbers(pair.first), numbers(screen.ink("accent")))
        XCTAssertEqual(numbers(pair.dropFirst().first), [1, 0, 0, 128.0 / 255])
        XCTAssertEqual(pair.last, .null)
        let light = try XCTUnwrap(screen.runtime.value(of: "key")?.asInt)
        screen.wear(Palette(isDark: true))
        screen.frame(size, scale: 1, time: 1)
        XCTAssertEqual(numbers(screen.runtime.value(of: "ink")), [1, 1, 1, 1])
        XCTAssertEqual(numbers(screen.runtime.value(of: "pair")?.asList?.first), numbers(screen.ink("accent")))
        XCTAssertNotEqual(screen.runtime.value(of: "key")?.asInt, light)
        screen.wear(Palette(isDark: false))
        screen.frame(size, scale: 1, time: 2)
        XCTAssertEqual(screen.runtime.value(of: "key")?.asInt, light)
    }

    func testComponentsIncludeTheTokensOfTheDocument() throws {
        let screen = try open("""
        import theme
        meta tokens = ["card": "accent"]
        meta tokensState = "t"
        state t = ["card": "#ff0000"]
        state card = nil from theme.components(.card)
        Rect().fillWidth().fillHeight().onTap { t = ["card": "#0000ff"] }
        """)
        XCTAssertEqual(numbers(screen.runtime.value(of: "card")), [1, 0, 0, 1])
        _ = try pictureData(screen, steps: [.click(point.x, point.y)])
        screen.frame(size, scale: 1, time: 1)
        XCTAssertEqual(numbers(screen.runtime.value(of: "card")), [0, 0, 1, 1])
    }

    func testScaleFollowsTheWindow() throws {
        let screen = try make("import theme\nstate scale = 0 from theme.scale()\nText(str(scale))")
        screen.frame(size, scale: 1.5, time: 0)
        XCTAssertEqual(screen.runtime.value(of: "scale")?.asDouble, 1.5)
        screen.frame(size, scale: 2, time: 1)
        XCTAssertEqual(screen.runtime.value(of: "scale")?.asDouble, 2)
    }
}
