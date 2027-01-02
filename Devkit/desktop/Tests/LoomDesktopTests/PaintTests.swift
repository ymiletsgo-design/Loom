@testable import LoomDesktop
@testable import LoomRenderer
import LoomCompiler
import LoomCore
import XCTest

final class PaintTests: DesktopTextTestCase {
    func testTextFollowsItsContainerAndTheTheme() throws {
        let screen = try open("""
        state loud = false
        VStack { HStack { Text("MM").id("label") } }.font(size: loud ? 60 : 12, weight: .heavy).color(loud ? .red : .accent)
        """)
        func sizes() throws -> [Double] { try XCTUnwrap(screen.hostedPage?.textStyles(element(screen, "label"))).faces.map(\.face.size) }
        XCTAssertEqual(try sizes(), [12])
        let day = try XCTUnwrap(screen.type.palette.colors["red"])
        screen.show(["loud": .bool(true)])
        screen.wear(Palette(isDark: true))
        screen.frame(size, scale: 1, time: 1)
        XCTAssertEqual(try sizes(), [60])
        let picture = try XCTUnwrap(TestPNG.decode(pictureData(screen, ["--scale", "1"]))), night = try XCTUnwrap(screen.type.palette.colors["red"])
        XCTAssertNotEqual(night, day)
        XCTAssertTrue(picture.holds(night))
        XCTAssertFalse(picture.holds(day))
    }
}
