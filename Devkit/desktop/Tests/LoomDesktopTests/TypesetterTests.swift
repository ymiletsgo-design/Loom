import CLoomHost
@testable import LoomCore
import XCTest
@testable import LoomRenderer
#if canImport(CoreText)
import CoreText
#endif

func prepareDesktopText() {
    XCTAssertNoThrow(try paintedData(CGSize(width: 16, height: 16)) { _ in })
}

private struct SplitMix: RandomNumberGenerator {
    var state: UInt64

    mutating func next() -> UInt64 {
        state &+= 0x9E37_79B9_7F4A_7C15
        var value = state
        value = (value ^ value >> 30) &* 0xBF58_476D_1CE4_E5B9
        value = (value ^ value >> 27) &* 0x94D0_49BB_1331_11EB
        return value ^ value >> 31
    }
}

private func measured(_ text: String, advance: (NSRange) -> CGFloat) -> LoomClusterText {
    var end = 0
    return LoomClusterText(text.map { character in
        let start = end
        end += character.utf16.count
        var style = LoomClusterStyle(font: .systemFont(ofSize: 13))
        style.attachment = advance(NSRange(start..<end))
        return .init(String(character), style: style)
    })
}

private func lineEnds(_ text: String, _ count: (Int) -> Int) -> [Int] {
    var ends: [Int] = []
    while (ends.last ?? 0) < text.utf16.count { ends.append((ends.last ?? 0) + count(ends.last ?? 0)) }
    return ends
}

final class TypesetterTests: XCTestCase {
    private let face = Face(family: Palette.system, size: 14, weight: 400)

    private func labelShaper() throws -> LabelShaper {
        let shaper = LabelShaper(Palette(isDark: false)), previous = LoomTextShapers.current
        LoomTextShapers.current = shaper
        addTeardownBlock { LoomTextShapers.current = previous }
        return shaper
    }

    #if os(Linux) || os(Windows)
    func testLabelsHaveTheSameLineBreaksOffTheMainThread() throws {
        let shaper = try labelShaper(), done = expectation(description: "breaks")
        let text = LoomClusterText([.init("see https://t.me/a :) and 1/2", style: LoomClusterStyle(font: .systemFont(ofSize: 14)))])
        func ends(_ width: CGFloat) -> [Int]? { LoomStackedLines(text, maxWidth: width)?.lines.map { NSMaxRange($0.characterRange) } }
        XCTAssertEqual([ends(50), ends(62)], [[4, 12, 17, 26, 29], [4, 12, 22, 29]])
        XCTAssertEqual(shaper.readingParts(of: "שלום 12").map(\.level), [1, 2])
        DispatchQueue.global().async {
            XCTAssertEqual([ends(50), ends(62)], [[4, 12, 17, 26, 29], [4, 12, 22, 29]])
            done.fulfill()
        }
        wait(for: [done], timeout: 10)
    }

    func testInvisibleTextHasNoWidthOnAnyThread() throws {
        _ = try labelShaper()
        let done = expectation(description: "widths")
        func widths() -> [CGFloat?] {
            ["\u{3164}", "\u{200B}", "\u{2060}", "\u{FEFF}", "\u{200E}"].map { text in
                LoomStackedLines(LoomClusterText([.init(text, style: LoomClusterStyle(font: .systemFont(ofSize: 14)))]), maxWidth: 200)?.size.width
            }
        }
        XCTAssertEqual(widths(), [0, 0, 0, 0, 0], "main thread")
        DispatchQueue.global().async {
            XCTAssertEqual(widths(), [0, 0, 0, 0, 0], "another thread")
            done.fulfill()
        }
        wait(for: [done], timeout: 10)
    }
    #endif

    func testLabelsHaveTheSameWidthsOffTheMainThread() throws {
        let shaper = try labelShaper(), style = LoomClusterStyle(font: .systemFont(ofSize: 13), kern: 0.25)
        func advances(_ text: String) -> [CGFloat] { shaper.clusters(of: text, style: style).map(\.advance) }
        let texts = ["Look at ", "#samples", "Привет, дом", "שלום 12", "👍 ok\nnext"], shown = texts.map(advances)
        XCTAssertFalse(shown.contains { $0.isEmpty })
        XCTAssertNotEqual(shown[0].first, 13 * 0.68 + 0.25)
        let done = expectation(description: "widths")
        DispatchQueue.global().async {
            DispatchQueue.concurrentPerform(iterations: 40) { XCTAssertEqual(advances(texts[$0 % texts.count]), shown[$0 % texts.count]) }
            done.fulfill()
        }
        wait(for: [done], timeout: 10)
    }

    #if canImport(CoreText)
    func testRandomLinesEndWhereCoreTextEndsThem() throws {
        try XCTSkipIf(ProcessInfo.processInfo.operatingSystemVersion.majorVersion < 27, "Older systems break lines by an earlier edition of the Unicode rules")
        let parts = ["word", "и", "דג", "7", "12", "https://t.me/a/2", "a/b-c", "кто-то", "בן-אדם", "f(x)$", "(12)%", "$(5)", "$(a)", "1,000.50", "10–15", "24/7", "e.g.", "天气", "。", "👍", ":)", ":-(",
                     "...", "!", "?!", "( a )", "->", "-v", "–b", "/help", "&", "=>", "№5", "100%", "[a]+b", "@name", "#tag", "\u{A0}"]
        let font = CTFontCreateWithName("Menlo" as CFString, 12, nil)
        var random = SplitMix(state: 3)
        func typesetter(_ text: String) -> CTTypesetter {
            CTTypesetterCreateWithAttributedString(NSAttributedString(string: text, attributes: [kCTFontAttributeName as NSAttributedString.Key: font]))
        }
        for _ in 0..<3000 {
            let text = (0..<Int.random(in: 2...14, using: &random)).map { _ in parts.randomElement(using: &random)! + ["", " ", " ", " ", "  "].randomElement(using: &random)! }.joined()
            let setter = typesetter(text)
            func width(_ end: Int) -> CGFloat { end == 0 ? 0 : CGFloat(CTLineGetTypographicBounds(CTTypesetterCreateLine(setter, CFRange(location: 0, length: end)), nil, nil, nil)) }
            let breaker = measured(text) { width(NSMaxRange($0)) - width($0.location) }.breaker()
            for _ in 0..<4 {
                let columns = Double.random(in: 60...300, using: &random)
                XCTAssertEqual(lineEnds(text) { breaker.count(at: $0, width: CGFloat(columns)) }, lineEnds(text) { CTTypesetterSuggestLineBreak(setter, $0, columns) }, "\(text.debugDescription) \(columns)")
            }
        }
    }
    #endif

    func testShapingIsSharedBetweenColorsAndForgetsOldText() {
        let shaper = HostTextShaper(), style = shaper.style(face)
        func letters() -> [[CGFloat]] {
            LoomClusterText([.init("shared text\nsecond", style: LoomClusterStyle(font: .systemFont(ofSize: 14)))]).breaker().rest(at: 0).glyphs
                .map { [CGFloat($0.range.location), CGFloat($0.range.length), $0.advance] }
        }
        let first = shaper.width(of: "shared text\nsecond", style: style), shown = letters()
        XCTAssertGreaterThan(first, 0)
        XCTAssertEqual(shown.reduce(0) { $0 + $1[1] }, 18)
        for index in 0..<2048 { _ = shaper.width(of: "\(index)", style: style) }
        XCTAssertEqual(shaper.width(of: "shared text\nsecond", style: style), first)
        XCTAssertEqual(letters(), shown)
    }
}
