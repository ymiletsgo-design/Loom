@testable import LoomRenderer
import LoomCompiler
import LoomCore
import XCTest

final class LinkColorTests: DesktopTextTestCase {
    private func shows(_ ink: Ink, _ text: String, theme: [String: String]) throws -> Bool {
        var night = Palette(isDark: true)
        night.adopt(theme.compactMapValues { ColorRef.hexRGBA($0).map(Ink.init(rgba:)) }, fonts: night.fonts)
        let document = try LoomCompiler.compile("VStack { \(text).font(size: 60, weight: .heavy) }")
        let screen = try Screen(document: document, title: "", size: CGSize(width: 300, height: 100), state: [:], palette: night)
        return try XCTUnwrap(TestPNG.decode(pictureData(screen, ["--scale", "1"]))).holds(ink)
    }

    func testLinksTakeTheLinkColorOfTheTheme() throws {
        let night = ["accent": "#2ea6ff", "link": "#62bcf9"]
        for text in ["Text(\"a [M](c)\").markdown()", "Text(spans: [[\"text\": \"M\", \"link\": \"c\"]])"] {
            XCTAssertTrue(try shows(Ink(rgb: 0x62bcf9), text, theme: night), text)
            XCTAssertFalse(try shows(Ink(rgb: 0x2ea6ff), text, theme: night), text)
        }
    }

    func testAnOwnColorWins() throws {
        let night = ["accent": "#2ea6ff", "link": "#62bcf9"]
        for (text, color) in [("Text(\"a [M](c)\").markdown([\"links\": true, \"linkColor\": \"#ff0000\"])", 0xff0000), ("Text(spans: [[\"text\": \"M\", \"link\": \"c\", \"color\": \"#00ff00\"]])", 0x00ff00)] {
            XCTAssertTrue(try shows(Ink(rgb: UInt32(color)), text, theme: night), text)
            XCTAssertFalse(try shows(Ink(rgb: 0x62bcf9), text, theme: night), text)
        }
    }

    func testAThemeWithoutALinkColorUsesTheAccent() throws {
        XCTAssertTrue(try shows(Ink(rgb: 0x2ea6ff), "Text(\"a [M](c)\").markdown()", theme: ["accent": "#2ea6ff"]))
        let day = Palette(isDark: false)
        XCTAssertEqual(day.ink(.token("link")), day.ink(.token("accent")))
    }
}
