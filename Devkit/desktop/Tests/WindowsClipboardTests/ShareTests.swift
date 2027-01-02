#if os(Windows) && LOOM_PLATFORM_SERVICES
import Foundation
import PlatformServices
import PlatformWindows
import WinSDK
import XCTest
@testable import WindowsClipboard

final class ShareTests: XCTestCase {
    func testThePlatformSharesThroughWindows() {
        XCTAssertTrue(WindowsPlatform(FakeOwner()).sharing is DesktopSharing)
    }

    func testAWindowBehindOthersSharesNothing() {
        let sharing = WindowsPlatform(FakeOwner()).sharing
        var results: [Bool] = []
        sharing.showPicker(items: [.text("text")], relativeTo: .zero, in: TestWindow(), preferredEdge: .minY) { results.append($0) }
        withExtendedLifetime(sharing) { XCTAssertEqual(results, [false]) }
    }

    func testTheShareWindow() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["LOOM_SHARE_SMOKE"] == "1")
        let parent = TestWindow(DWORD(WS_VISIBLE)), window = parent.window
        let front = GetWindowThreadProcessId(GetForegroundWindow(), nil)
        AttachThreadInput(GetCurrentThreadId(), front, true)
        SetForegroundWindow(window)
        AttachThreadInput(GetCurrentThreadId(), front, false)
        let sharing = WindowsPlatform(FakeOwner()).sharing
        let link = try XCTUnwrap(URL(string: "https://telegram.org/blog"))
        let file = URL(fileURLWithPath: #"C:\Windows\win.ini"#), missing = URL(fileURLWithPath: #"C:\loom-missing\file.txt"#)
        let shares: [(items: [PlatformShareItem], answered: [Bool], close: (HWND) -> Void)] = [
            ([.text("Loom share test"), .url(link)], [], { PostMessageW($0, UINT(WM_CLOSE), 0, 0) }),
            ([.file(file)], [], { PostMessageW($0, UINT(WM_CLOSE), 0, 0) }),
            ([.file(missing)], [false], { PostMessageW($0, UINT(WM_CLOSE), 0, 0) }),
            ([.text("Loom share test")], [], { _ in DestroyWindow(window) }),
        ]
        for (items, answered, close) in shares {
            XCTAssertTrue(Self.wait { GetForegroundWindow() == window }, "the test window is not in front")
            var results: [Bool] = [], repeated: [Bool] = []
            sharing.showPicker(items: items, relativeTo: .zero, in: parent, preferredEdge: .minY) {
                XCTAssertTrue(Thread.isMainThread)
                results.append($0)
            }
            sharing.showPicker(items: [.text("repeated")], relativeTo: .zero, in: parent, preferredEdge: .minY) { repeated.append($0) }
            XCTAssertEqual(repeated, [false])
            var opened: HWND?
            XCTAssertTrue(Self.wait {
                opened = Self.shareWindow()
                return opened != nil
            }, "no share window for \(items)")
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 3))
            XCTAssertEqual(results, answered, "\(items)")
            opened.map(close)
            XCTAssertTrue(Self.wait { Self.shareWindow() == nil && !results.isEmpty })
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.5))
            XCTAssertEqual(results, [false], "\(items)")
        }
    }

    private static func wait(_ condition: () -> Bool) -> Bool {
        for _ in 0..<200 where !condition() { RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05)) }
        return condition()
    }

    private static func shareWindow() -> HWND? {
        var name = [WCHAR](repeating: 0, count: 64), process: DWORD = 0, shell: DWORD = 0
        let front = GetForegroundWindow()
        GetClassNameW(front, &name, 64)
        GetWindowThreadProcessId(front, &process)
        GetWindowThreadProcessId(GetShellWindow(), &shell)
        return process == shell && String(decodingCString: name, as: UTF16.self) == "ApplicationFrameWindow" ? front : nil
    }
}

private final class TestWindow: WindowsParentWindow {
    let window: HWND?

    init(_ style: DWORD = 0) {
        window = CreateWindowExW(0, Array("STATIC".utf16) + [0], Array("Loom share".utf16) + [0], DWORD(WS_OVERLAPPEDWINDOW) | style,
                                 100, 100, 700, 500, nil, nil, nil, nil)
    }

    deinit { DestroyWindow(window) }

    var windowHandle: UInt64 { UInt64(UInt(bitPattern: window)) }

    func observeClose(_ handler: @escaping () -> Void) -> PlatformObservation { PlatformBlockObservation {} }
}
#endif
