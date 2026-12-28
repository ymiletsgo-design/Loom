#if os(Linux) || os(Windows)
@testable import LoomDesktop
@testable import LoomRenderer
import LoomCompiler
import LoomCore
import XCTest

final class RustHostedTokenFieldTests: XCTestCase {
    func testRecipientWindowClicksKeysAndRemoveExactlyOnce() throws {
        let priorPage = RustHostedPage.isOn, priorKeys = Screen.rustKeys
        defer { RustHostedPage.isOn = priorPage; Screen.rustKeys = priorKeys }
        Screen.rustKeys = true
        let size = CGSize(width: 300, height: 200)
        let source = """
        state people = [["id": 1, "title": "P1"], ["id": 2, "title": "P2"], ["id": 3, "title": "P3"]]
        state query = "abc"
        state removals = 0
        VStack(spacing: 0, alignment: .leading) {
            TokenField("Find", text: $query, tokens: people).id("t")
                .onRemove { removals += 1; people = filter(people, p => p.id != id) }
            Spacer()
        }
        """
        var initialReference: Data?, finalReference: Data?
        for rust in [false, true] {
            RustHostedPage.isOn = rust
            let screen = try Screen(document: LoomCompiler.compile(source), title: "", size: size, state: [:])
            let initial = try pictureData(screen, steps: [.wait(1)])
            if rust { XCTAssertEqual(initial, initialReference) } else { initialReference = initial }
            XCTAssertEqual(screen.drawsRustPage, rust, "must test the hosted engine, not silently fall back")
            func tokens() -> [Access.Node] {
                screen.accessNodes().filter { $0.role == .button && $0.label.hasPrefix("P") }
            }
            func selected() -> [String] {
                tokens().filter { $0.selected == true }.map(\.label)
            }
            func key(_ name: String) throws {
                screen.key(name, modifiers: 0)
                _ = try pictureData(screen, steps: [.wait(1)])
                XCTAssertEqual(screen.drawsRustPage, rust)
            }
            func click(_ label: String, clear: Bool = false) throws {
                let frame = try XCTUnwrap(tokens().first { $0.label == label }).frame
                _ = try pictureData(screen, steps: [.click(Double(clear ? frame.maxX - 14.5 : frame.minX + 4), Double(frame.midY)), .wait(1)])
                XCTAssertEqual(screen.drawsRustPage, rust)
            }
            XCTAssertEqual(tokens().map(\.label), ["P1", "P2", "P3"])
            try click("P2")
            XCTAssertEqual(selected(), ["P2"])
            try key("left")
            XCTAssertEqual(selected(), ["P1"])
            try key("right")
            XCTAssertEqual(selected(), ["P2"])
            try key("backspace")
            XCTAssertEqual(screen.runtime.value(of: "removals"), .int(1))
            XCTAssertEqual(tokens().map(\.label), ["P1", "P3"])
            XCTAssertEqual(selected(), ["P3"])
            try click("P1", clear: true)
            XCTAssertEqual(screen.runtime.value(of: "removals"), .int(2))
            XCTAssertEqual(tokens().map(\.label), ["P3"])
            XCTAssertEqual(screen.runtime.value(of: "query"), .string("abc"))
            let final = try pictureData(screen, steps: [.click(150, 150), .wait(1)])
            XCTAssertEqual(screen.drawsRustPage, rust)
            if rust { XCTAssertEqual(final, finalReference) } else { finalReference = final }
        }
    }
}
#endif
