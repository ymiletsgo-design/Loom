#if os(Linux) || os(Windows)
import Foundation
import LoomCompiler
import LoomCore
@testable import LoomUI
import XCTest
@testable import LoomDesktop
@testable import LoomRenderer

final class FontFamilyTests: DesktopStageTextTestCase {
    func testARegisteredFaceShapesTheTextOfATheme() {
        let query: Value = ["name": "IBMPlexSans-SmBld", "size": 20]
        _ = LoomTextMeasure.font(query)
        let devkit = (0..<4).reduce(URL(fileURLWithPath: #filePath)) { path, _ in path.deletingLastPathComponent() }
        let file = devkit.appendingPathComponent("gpui/fonts/IBMPlexSans-SemiBold.ttf")
        XCTAssertNil(LoomFont.named(file.path, size: 20))
        LoomFont.register(file)
        let family = LoomFontFamily(id: "plex", postScriptName: "IBMPlexSans", styles: [(.medium, "SmBld")])
        let font = family.medium(20)
        XCTAssertEqual(font.fontName, "IBMPlexSans-SmBld")
        XCTAssertEqual(LoomTextMeasure.font(query), font)
        XCTAssertEqual(font.weight, .semibold)
        XCTAssertEqual(font.ascender - font.descender, 26, accuracy: 0.01)
        let clusters = LoomTextShapers.current.clusters(of: "mmmm", style: LoomClusterStyle(font: font))
        XCTAssertEqual(clusters.reduce(0) { $0 + $1.advance }, 71.04, accuracy: 0.1)
    }

    func testAFontThatAHostChoseKeepsItsFamilyOnTheWayToTheFace() throws {
        let palette = Palette(isDark: false)
        XCTAssertEqual(palette.face(FontSpec(LoomFont(face: LoomFontFace(name: "Fira Sans"), size: 17))).family, "Fira Sans")
        XCTAssertEqual(palette.face(FontSpec(.systemFont(ofSize: 17))).family, Palette.system)
        XCTAssertEqual(palette.face(FontSpec(.monospacedSystemFont(ofSize: 17, weight: .regular))).family, Palette.monospaced)
    }

    func testAStyleOfTheAppIsDrawnInItsOwnFont() throws {
        var theme = LoomTheme(colors: [:], isDark: false)
        theme.fontFamily = .serif
        let plain = Palette(theme), regular = try XCTUnwrap(LoomFont.named("Menlo-Regular", size: 11.5)), bold = try XCTUnwrap(LoomFont.named("CourierNewPS-BoldMT", size: 11.5))
        theme.nativeFonts = ["title": .systemFont(ofSize: 14, weight: .medium), "address": regular, "address.bold": bold]
        let palette = Palette(theme), half = "UQBmZSoDVqNkYIHyXwWOLkgW"
        let faces = [FontSpec(style: "address"), FontSpec(style: "address", weight: "bold"), FontSpec(style: "title"), FontSpec(style: "title", size: 20)].map(palette.face)
        XCTAssertEqual(faces, [Face(family: Palette.monospaced, size: 11.5, weight: 400), Face(family: Palette.monospaced, size: 11.5, weight: 700),
                               Face(family: Palette.system, size: 14, weight: 500), Face(family: Palette.serif, size: 20, weight: 600)])
        let asks = try LoomCompiler.compile("""
        import text
        state size = []
        on measure(words) { size = text.measure(words, ["name": "Menlo-Regular", "size": 11.5]) }
        Rect()
        """)
        let page = LoomRules(document: asks, libraries: .standard, trust: .app)
        page.handle("measure", [.string(half)])
        XCTAssertEqual(page.value(of: "size")?.asList?.first, .double(shapedWidth(half, faces[0]).rounded(.up)))
        XCTAssertFalse(palette.hasFonts(of: plain))
        XCTAssertNotEqual(palette.identity, plain.identity)
    }

    func testAPageAndAPictureAreDrawnInTheFontsThatTheThemeGivesToTheirTexts() throws {
        let size = CGSize(width: 320, height: 60), menlo = try XCTUnwrap(LoomFont.named("Menlo-Regular", size: 11.5))
        func theme(_ points: CGFloat) -> LoomTheme {
            var theme = LoomTheme(colors: [:], isDark: false)
            theme.nativeFonts = ["probe": .systemFont(ofSize: 14), "probe.bold": .systemFont(ofSize: points, weight: .bold), "address": menlo]
            return theme
        }
        func screen(_ text: String) throws -> Screen { try Screen(document: LoomCompiler.compile(text), title: "", size: size, state: [:]) }
        func page(_ screen: Screen, _ theme: LoomTheme) throws -> Data {
            screen.wear(Palette(theme))
            let picture = try pictureData(screen, steps: [.wait(1)])
            XCTAssertTrue(screen.drawsRustPage)
            return picture
        }
        func picture(_ ink: LoomPictureDrawing.Page, _ theme: LoomTheme) throws -> [UInt8] {
            ink.prepare(state: [:], size: size, theme: theme)
            return try XCTUnwrap(ink.renderedImage(scale: 1)).pixels
        }
        func words(_ look: String) -> String { "Text(\"Words 0:12\")" + look }
        func runs(_ bold: String, _ look: String) -> String { "Text(spans: [[\"text\": \"Words \"], [\"text\": \"0:12\", \"weight\": \"bold\"\(bold)]])" + look }
        for (named, exact) in [
            (words(".font(\"probe\")"), { _ in words(".font(size: 14)") }),
            (words(".font(\"probe\", weight: \"bold\")"), { words(".font(size: \($0), weight: \"bold\")") }),
            (words(".font(\"probe\", weight: \"bold\").monospaced()"), { _ in words(".font(size: 13, weight: \"bold\").monospaced()") }),
            (words(".font(\"probe\", weight: \"bold\").monospaced(\"digits\")"), { _ in words(".font(size: 13, weight: \"bold\").monospaced(\"digits\")") }),
            (words(".font(\"address\")"), { _ in words(".font(size: 11.5).monospaced()") }),
            (runs("", ".font(\"probe\")"), { runs(", \"size\": \($0)", ".font(size: 14)") }),
        ] as [(String, (Int) -> String)] {
            let worn = try screen(named), ink = LoomPictureDrawing.Page(document: try LoomCompiler.compile(named))
            for points in [28, 20] {
                let theme = theme(CGFloat(points)), exact = exact(points)
                XCTAssertEqual(try page(worn, theme), try page(screen(exact), theme), "\(named) \(points)")
                XCTAssertEqual(try picture(ink, theme), try picture(LoomPictureDrawing.Page(document: LoomCompiler.compile(exact)), theme), "\(named) \(points)")
            }
        }
        let title = words(".font(\"title\")"), worn = try screen(title), ink = LoomPictureDrawing.Page(document: try LoomCompiler.compile(title))
        for (sizes, points, weight) in [
            (nil, 20, "semibold"), ([:], 13, "regular"), (["body": (16, "bold")], 16, "bold"), ([:], 13, "regular"), (nil, 20, "semibold"),
        ] as [(LoomThemeIdentity.FontSizes?, Int, String)] {
            let theme = LoomTheme(colors: [:], fontSizes: sizes, isDark: false), exact = words(".font(size: \(points), weight: \"\(weight)\")")
            XCTAssertEqual(Palette(theme).face(FontSpec(style: "title")), Face(family: Palette.system, size: Double(points), weight: Palette.weight(weight)))
            XCTAssertEqual(try page(worn, theme), try page(screen(exact), theme), "\(points)")
            XCTAssertEqual(try picture(ink, theme), try picture(LoomPictureDrawing.Page(document: LoomCompiler.compile(exact)), theme), "\(points)")
        }
    }

    func testAPageAndAPictureGetTheFontsOfTheirThemeOnceAndAgainOnlyWhenTheFontsChange() throws {
        let size = CGSize(width: 320, height: 60), document = try LoomCompiler.compile("Text(\"Words\").font(\"probe\").foreground(\"accent\")")
        func theme(_ points: CGFloat, _ accent: UInt32) -> LoomTheme {
            var theme = LoomTheme(colors: ["accent": LoomTheme.rgb(accent)], isDark: false)
            theme.nativeFonts = ["probe": .systemFont(ofSize: points)]
            return theme
        }
        let screen = try Screen(document: document, title: "", size: size, state: [:], palette: Palette(theme(14, 0xff0000)))
        let ink = LoomPictureDrawing.Page(document: document)
        XCTAssertEqual(screen.runtime.stats.fontTables, 1)
        var pages: [Data] = [], pictures: [[UInt8]] = []
        for (points, accent, tables) in [(14, 0xff0000, 1), (14, 0x0000ff, 1), (28, 0x0000ff, 2), (28, 0xff0000, 2), (14, 0xff0000, 3)] as [(CGFloat, UInt32, Int)] {
            let theme = theme(points, accent)
            screen.wear(Palette(theme))
            for time in 1...3 {
                screen.frame(size, scale: 1, time: Double(pages.count * 3 + time))
                ink.prepare(state: [:], size: size, theme: theme)
            }
            pages.append(try pictureData(screen))
            pictures.append(try XCTUnwrap(ink.renderedImage(scale: 1)).pixels)
            XCTAssertTrue(screen.drawsRustPage)
            XCTAssertEqual(screen.runtime.stats.fontTables, tables, "\(points) \(accent)")
            XCTAssertEqual(ink.session?.stats.fontTables, tables, "\(points) \(accent)")
        }
        XCTAssertEqual(Set(pages).count, 4)
        XCTAssertEqual(Set(pictures).count, 4)
        XCTAssertEqual(pages.first, pages.last)
        XCTAssertEqual(pictures.first, pictures.last)
    }

    private func styles(_ text: String, _ palette: Palette? = nil) throws -> (faces: [Face], frame: CGRect) {
        let size = CGSize(width: 300, height: 100), screen = try Screen(document: LoomCompiler.compile("VStack { \(text).id(\"text\") }"), title: "", size: size, state: [:], palette: palette)
        screen.frame(size, scale: 1, time: 0)
        let label = try element(screen, "text")
        return (try XCTUnwrap(screen.hostedPage?.textStyles(label)).faces.map(\.face), label.frame)
    }

    func testARunThatNamesItsFontGetsThatFamily() throws {
        let spans = #"Text(spans: [["text": "plain"], ["text": "named", "name": "Fira Sans"], ["text": "code", "code": true, "mono": true], ["text": "run", "name": "Fira Sans", "rounded": true]])"#
        let faces = try styles(spans).faces
        XCTAssertEqual(faces.map(\.family), [Palette.system, "Fira Sans", Palette.monospaced, Palette.rounded])
        XCTAssertEqual(faces.map { $0.size - faces[0].size }, [0, 0, -1, 0])
        var theme = LoomTheme(colors: [:], isDark: false)
        theme.nativeFonts = ["probe": LoomFont(face: LoomFontFace(name: "Fira Sans"), size: 15)]
        XCTAssertEqual(try styles(spans + #".font("probe")"#, Palette(theme)).faces.map(\.family), ["Fira Sans", "Fira Sans", Palette.monospaced, Palette.rounded])
    }

    func testAFamilyThatIsNotInstalledStillDrawsAndMeasuresTextWithTheFallbackFont() throws {
        let name = "No Such Family Installed 4f1c", plain = try styles("Text(spans: [[\"text\": \"Hello world\"]])"), unknown = try styles("Text(spans: [[\"text\": \"Hello world\", \"name\": \"\(name)\"]])")
        XCTAssertEqual(unknown.faces.map(\.family), [name])
        XCTAssertGreaterThan(unknown.frame.width, 20)
        XCTAssertGreaterThan(unknown.frame.height, 8)
        XCTAssertEqual(unknown.frame.width, plain.frame.width, accuracy: 0.5, "no installed font of that name: the fallback font sets the text")
        XCTAssertEqual(unknown.frame.height, plain.frame.height, accuracy: 0.5)
        var spec = FontSpec(size: 15)
        spec.family = name
        let face = Palette(isDark: false).face(spec)
        XCTAssertEqual(face.family, name)
        XCTAssertGreaterThan(shapedWidth("Hello", face), 10)
    }
}
#endif
