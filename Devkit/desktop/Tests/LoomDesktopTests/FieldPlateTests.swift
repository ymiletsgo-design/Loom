@testable import LoomDesktop
@testable import LoomRenderer
import LoomCompiler
import LoomCore
import XCTest

final class FieldPlateTests: XCTestCase {
    private func plates(_ controls: Set<NodeKind>) throws -> [Ink?] {
        let source = "state text = \"\"\nVStack { TextField(\"a\", text: $text) TextField(\"b\", text: $text).background(\"#ff0000\") SearchField(\"c\", text: $text) }"
        let type = Typesetter(palette: Palette(isDark: false), images: Images())
        let document = try LoomCompiler.compile(source), session = LoomLayoutSession(document: document, measurer: type, trust: .app)
        let painter = Painter(type: type, images: type.images, document: document), root = session.layout(in: CGSize(width: 300, height: 200))
        painter.nativeControls = controls
        var inks: [Ink?] = []
        root.forEachDescendant { if Field.takes($0) { inks.append(painter.ink($0)) } }
        return inks
    }

    func testAFieldOfTheAppHasNoBackgroundAsOnTheMac() throws {
        let colors = Palette(isDark: false).colors, red = Ink(1, 0, 0), search = try plates([])[2]
        XCTAssertEqual(try plates([]), [colors["surface"], red, search])
        XCTAssertNotNil(search)
        XCTAssertEqual(try plates([.textField]), [nil, nil, search])
    }

    func testTelegramsPreludeTurnsNativeFieldsOn() throws {
        let folder = try temporaryFolder()
        let prelude = folder.appendingPathComponent("prelude.loom")
        try Data().write(to: prelude)
        XCTAssertEqual(try Prelude(prelude).nativeControls, [])
        try Data("[]".utf8).write(to: folder.appendingPathComponent("TelegramLibraries.json"))
        XCTAssertEqual(try Prelude(prelude).nativeControls, [.textField])
        XCTAssertEqual(try Prelude(nil).nativeControls, [])
    }
}
