@testable import LoomDesktop
@testable import LoomRenderer
import LoomCompiler
import LoomCore
import XCTest

final class SegmentsTests: ScreenTestCase {
    override func setUpWithError() throws { prepareDesktopText() }

    private func open(_ source: String, _ size: CGSize = CGSize(width: 400, height: 60), rightToLeft: Bool = false, state: [String: Value] = [:]) throws -> (screen: Screen, segments: Element) {
        let screen = try Screen(document: LoomCompiler.compile(source), title: "", size: size, state: state, rightToLeft: rightToLeft)
        screen.frame(size, scale: 1, time: 0)
        var found: Element?
        screen.runtime.root.forEachDescendant { if $0.kind == .segments { found = $0 } }
        return (screen, try XCTUnwrap(found))
    }

    private static let folders = "Segments(titles: [\"Personal\", \"Work and projects\", \"Channels\", \"Groups\", \"Unread messages\", \"Archive\"], binding: $folder).frame(width: 300)"

    func testASwipeThatTurnsThePageGoesOnOverTheTitles() throws {
        let size = CGSize(width: 300, height: 100)
        let (screen, segments) = try open("state folder = 0\nstate page = 0\nZStack { Pager(selection: $page) { Rect(); \(Self.folders) }.frame(width: 300, height: 100) }", size)
        _ = try pictureData(screen, steps: Array(repeating: .scroll(280, 50, -20, 0), count: 8))
        XCTAssertEqual(screen.segmentFrames(of: segments).first?.minX, 3)
        _ = try pictureData(screen, steps: [.swipe(280, 50, 0), .wait(5)])
        XCTAssertEqual(screen.runtime.value(of: "page"), .int(1))
        let rest = screen.segmentFrames(of: segments)
        XCTAssertEqual(rest.first?.minX, 3)
        _ = try pictureData(screen, steps: [.scroll(280, 50, -20, 0)])
        XCTAssertEqual(screen.segmentFrames(of: segments), rest.map { $0.offsetBy(dx: -20, dy: 0) })
    }
}
