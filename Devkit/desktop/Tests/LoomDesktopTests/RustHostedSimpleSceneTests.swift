#if os(Linux) || os(Windows)
@testable import LoomDesktop
@testable import LoomRenderer
import LoomCompiler
import LoomCore
import XCTest

final class RustHostedSimpleSceneTests: XCTestCase {
    private func screen(_ source: String, size: CGSize) throws -> Screen {
        let libraries = LoomLibraries.standard
        return try Screen(document: LoomCompiler.compile(source, libraries: libraries), title: "",
                          size: size, state: [:], libraries: libraries)
    }

    private func source(_ content: String) -> String {
        """
        Scene3D(camera: .ortho(size: 4, position: [0, 0, 10]), background: "#ffffff", shadows: false, paused: true) {
            \(content)
        }.frame(width: 120, height: 100)
        """
    }

    func testStaticMeshUsesRustHostAndMatchesSwiftAtBothWindowSizes() throws {
        let previous = RustHostedPage.isOn
        defer { RustHostedPage.isOn = previous }
        for size in [CGSize(width: 180, height: 130), CGSize(width: 260, height: 200)] {
            RustHostedPage.isOn = false
            let swift = try screen(source("Mesh(.box).size(2)"), size: size)
            let swiftPixels = try pictureData(swift, steps: [.wait(1)])
            let empty = try screen(source(""), size: size)
            let emptyPixels = try pictureData(empty, steps: [.wait(1)])
            XCTAssertFalse(swift.drawsRustPage)
            XCTAssertFalse(swiftPixels.isEmpty)
            XCTAssertNotEqual(swiftPixels, emptyPixels, "the native reference must actually draw the mesh")

            RustHostedPage.isOn = true
            let rust = try screen(source("Mesh(.box).size(2)"), size: size)
            let rustPixels = try pictureData(rust, steps: [.wait(1)])
            XCTAssertTrue(rust.drawsRustPage, "a supported 3D scene must use the Rust page rather than fall back")
            XCTAssertEqual(rustPixels, swiftPixels)
        }
    }

    func testPhysicsSceneKeepsTheFallback() throws {
        let previous = RustHostedPage.isOn
        defer { RustHostedPage.isOn = previous }
        RustHostedPage.isOn = true
        let live = try screen(source("Mesh(.box).size(2).body3d(.static)"), size: CGSize(width: 180, height: 130))
        _ = try pictureData(live, steps: [.wait(1)])
        XCTAssertFalse(live.drawsRustPage, "physics cannot be silently stripped from a hosted scene")
    }
}
#endif
