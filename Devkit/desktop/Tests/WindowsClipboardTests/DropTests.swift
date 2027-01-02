#if LOOM_PLATFORM_SERVICES
import HostInput
import PlatformServices
#endif
import XCTest
@testable import WindowsClipboard

final class DropTests: XCTestCase {
    #if LOOM_PLATFORM_SERVICES && (os(Linux) || os(Windows))
    func testSharedPathKeepsTheServerNameFromFoundation() throws {
        let url = try XCTUnwrap(URL(string: "file://xn--mnchen-3ya/share/a%20b"))
        let host = try XCTUnwrap(URLComponents(url: url, resolvingAgainstBaseURL: true)?.host)
        XCTAssertEqual(HostPasteboard.windowsPath(url), "\\\\\(host)\\share\\a b")
        for address in ["file://host%5Cdir/share/a", "file://host%2Fdir/share/a"] {
            XCTAssertNil(HostPasteboard.windowsPath(try XCTUnwrap(URL(string: address))))
        }
        #if os(Windows)
        XCTAssertEqual(HostPasteboard.windowsPath(URL(fileURLWithPath: #"C:\dir\a b.txt"#)), #"C:\dir\a b.txt"#)
        #endif
    }
    #endif

    #if os(Windows) && LOOM_PLATFORM_SERVICES
    func testADroppedFileOfAShareCanBeRead() throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString) #1 東京.txt")
        try Data("from the share".utf8).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        let local = file.path.replacingOccurrences(of: "/", with: "\\"), path = #"\\localhost\"# + local.prefix(1) + "$" + local.dropFirst(2)
        let url = URL(fileURLWithPath: path)
        XCTAssertEqual(HostPasteboard.windowsPath(url), path)
        try XCTSkipUnless(FileManager.default.fileExists(atPath: "//localhost/C$"), "the drives of this computer are not shared")
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), "from the share")
    }
    #endif
}
