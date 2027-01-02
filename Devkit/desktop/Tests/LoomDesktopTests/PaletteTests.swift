@testable import LoomRenderer
import LoomCore
import LoomUI
import XCTest
#if os(macOS)
import AppKit
#endif

final class PaletteTests: XCTestCase {
    private func packed(_ text: String) throws -> UInt32? {
        Palette(isDark: false).ink(ColorRef(string: text))?.packed
    }

    #if os(macOS)
    func testSystemColoursAreThoseOfTheMac() throws {
        for (theme, name) in [("Day", NSAppearance.Name.aqua), ("Night", .darkAqua)] {
            let palette = Palette(isDark: theme == "Night")
            for (token, color) in [("systemBlue", NSColor.systemBlue), ("systemTeal", .systemTeal), ("systemOrange", .systemOrange), ("systemYellow", .systemYellow)] {
                var shown: NSColor?
                try XCTUnwrap(NSAppearance(named: name)).performAsCurrentDrawingAppearance { shown = color.usingColorSpace(.sRGB) }
                let rgb = try XCTUnwrap(shown), ink = Ink(Double(rgb.redComponent), Double(rgb.greenComponent), Double(rgb.blueComponent))
                XCTAssertEqual(palette.ink(.token(token))?.packed, ink.packed, "\(token) in \(theme)")
            }
        }
    }
    #endif

    func testThePaletteIsTheDefaultThemeInTheColoursOfTelegram() throws {
        for (name, theme, telegram) in [("Day", LoomTheme.light, ["background", "groupedBackground"]), ("Night", .dark, [])] {
            let palette = Palette(isDark: name == "Night"), shared = theme.colors.filter { !$0.key.hasPrefix("system") }
            let other = shared.filter { palette.colors[$0.key]?.packed != Ink($0.value)?.packed }.keys.sorted()
            XCTAssertEqual(other, telegram, name)
            XCTAssertEqual(palette.colors["overlay"]?.packed, name == "Day" ? 0x66 : 0x99)
            XCTAssertEqual(palette.colors["clear"], .clear)
        }
        XCTAssertEqual(try packed("background"), 0xefef_f3ff)
        XCTAssertEqual(try packed("groupedBackground"), 0xefef_f3ff)
    }

    func testShadesScaleTheBrightnessOfTheirToken() throws {
        XCTAssertEqual(try packed("red.darker"), 0xd932_29ff)
        XCTAssertEqual(try packed("red*0.85"), 0xd932_29ff)
        XCTAssertEqual(try packed("white.lighter"), 0xffff_ffff)
        XCTAssertNil(try packed("nope.darker"))
    }

    func testAMixWithAFadedColourKeepsTheStrongerInk() throws {
        XCTAssertEqual(try packed("accent+clear~0.5"), 0x2481_cc80)
        XCTAssertEqual(try packed("black+white@0.5~0.5"), 0x5555_55bf)
        XCTAssertEqual(try packed("black+white~0.5"), 0x8080_80ff)
    }

    func testAnHSBMixTakesTheShorterHueArc() throws {
        XCTAssertEqual(try packed("mixhsb(red,blue,0.5)"), 0xda45_ffff)
    }

    func testColoursBlendInTheGenericRGBSpaceOfMacOS() throws {
        XCTAssertEqual(try packed("mix(red,blue,0.25)"), 0xcd48_6fff)
        XCTAssertEqual(try packed("mix(black,white,0.5)"), 0x9292_92ff)
        XCTAssertEqual(try packed("mix(white,white,0.5)"), 0xffff_ffff)
        XCTAssertNil(try packed("mix(red,nope,0.5)"))
    }

    func testTokensResolveAgainstTheThemeAndLaterLayersWin() throws {
        var palette = Palette(isDark: false)
        palette.apply(tokens: [.record(LoomRecord(["red": .string("blue"), "card": .string("red"), "text": .string("nope@")])),
                               .record(LoomRecord(["card": .string("missing"), "red": .string("#010203")]))])
        XCTAssertEqual(palette.ink(.token("red"))?.packed, 0x0102_03ff)
        XCTAssertEqual(palette.ink(.token("card"))?.packed, 0xff3b_30ff)
        XCTAssertEqual(palette.ink(.token("text"))?.packed, 0x0000_00ff)
    }

    func testFontFaceFollowsSharedPrecedence() {
        let palette = Palette(isDark: false)
        let digitsOverMono = palette.face(FontSpec(monospaced: true, digits: true))
        XCTAssertEqual(digitsOverMono.family, Palette.system)
        XCTAssertTrue(digitsOverMono.tabular)
        let appDesign = palette.face(FontSpec(design: FontSpec.designCode("app")))
        XCTAssertEqual(appDesign.family, Palette.system)
        let mono = palette.face(FontSpec(monospaced: true))
        XCTAssertEqual(mono.family, Palette.monospaced)
        XCTAssertFalse(mono.tabular)
    }

    func testTheFontChosenForTheAppReachesEveryStyleThatNamesNoFontOfItsOwn() throws {
        var theme = LoomTheme(colors: [:], isDark: false)
        let plain = Palette(theme)
        theme.fontFamily = .serif
        let chosen = Palette(theme), rounded = FontSpec(design: FontSpec.designCode("rounded")), app = FontSpec(design: FontSpec.designCode("app"))
        let specs = [FontSpec(), FontSpec(style: "headline"), FontSpec(digits: true), FontSpec(monospaced: true), rounded, app]
        XCTAssertEqual(specs.map { chosen.face($0).family }, [Palette.serif, Palette.serif, Palette.serif, Palette.monospaced, Palette.rounded, Palette.system])
        XCTAssertEqual(specs.map { chosen.face($0).weight }, specs.map { plain.face($0).weight })
        XCTAssertTrue(chosen.face(specs[2]).tabular)
        XCTAssertFalse(chosen.hasFonts(of: plain))
        XCTAssertNotEqual(chosen.identity, plain.identity)
        defer { LoomFontFamily.current = .system }
        LoomFontFamily.current = .serif
        XCTAssertEqual([app, FontSpec()].map { plain.face($0).family }, [Palette.serif, Palette.system])
    }
}
