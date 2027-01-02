@testable import LoomDesktop
@testable import LoomRenderer
import LoomCompiler
import LoomCore
import XCTest

final class ToggleShotTests: XCTestCase {
    func testAThemeKeepsItsOwnColorOfAToggleThatIsOff() throws {
        let red = Ink(rgb: 0xff0000), gray = Ink(rgb: 0x999999), tokens: [Value?] = [.record(["track": "#ff0000"])]
        var plain = Palette(isDark: false)
        plain.apply(tokens: tokens)
        XCTAssertEqual(plain.colors["toggleOff"], red)
        var skinned = Palette(isDark: false)
        skinned.adopt(["toggleOff": gray], fonts: [:])
        skinned.apply(tokens: tokens)
        XCTAssertEqual(skinned.colors["toggleOff"], gray)
        XCTAssertEqual(skinned.colors["track"], red)
    }
}
