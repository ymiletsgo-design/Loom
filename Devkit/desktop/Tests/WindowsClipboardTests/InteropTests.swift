#if os(Windows) && LOOM_PLATFORM_SERVICES
import Foundation
import HostInput
import PlatformServices
import WinSDK
import XCTest
@testable import WindowsClipboard

final class InteropTests: XCTestCase {
    private let board: PlatformPasteboard = HostPasteboard.connect() ?? MemoryPasteboard()

    func testSystemClipboard() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["LOOM_CLIPBOARD_SMOKE"] == "1")
        let count = board.changeCount, value = "東京 🦋\nHello", html = "<b>東京</b> 🦋", rtf = Data(#"{\rtf1 {\b a}}"#.utf8)
        board.declareTypes([.html, .rtf, .string])
        XCTAssertTrue(board.setString(html, forType: .html))
        XCTAssertTrue(board.setData(rtf, forType: .rtf))
        XCTAssertTrue(board.setString(value, forType: .string))
        XCTAssertNotEqual(board.changeCount, count)
        XCTAssertEqual(board.types.prefix(3), [.html, .rtf, .string])
        XCTAssertEqual(board.string(forType: .html), html)
        XCTAssertEqual(board.data(forType: .rtf), rtf)
        XCTAssertEqual(board.string(forType: .string), value)
        let message = PlatformPasteboardType("TelegramRichTextMessagePboardType"), payload = Data([0, 0xff, 0, 1])
        board.addTypes([message, .concealed])
        XCTAssertTrue(board.setData(payload, forType: message))
        XCTAssertEqual(board.availableType(from: [message]), message)
        XCTAssertEqual(board.availableType(from: [.concealed]), .concealed)
        XCTAssertEqual(board.data(forType: message)?.prefix(payload.count), payload)
        XCTAssertEqual(board.string(forType: .string), value)
        XCTAssertTrue(board.setString("https://example.org/#emoji", forType: .url))
        XCTAssertEqual(board.string(forType: .url), "https://example.org/#emoji")
        board.clearContents()
        XCTAssertTrue(board.types.isEmpty)
        XCTAssertNil(board.string(forType: .string))
        XCTAssertTrue(board.setString("https://example.org/", forType: .url))
        XCTAssertEqual(board.string(forType: .string), "https://example.org/")
        XCTAssertFalse(WindowsPlatform.copy("bad\0value"))
        XCTAssertEqual(board.string(forType: .string), "https://example.org/")
    }

    func testACancelledTaskLeavesTheClipboardAsItIs() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["LOOM_CLIPBOARD_SMOKE"] == "1")
        let window = try XCTUnwrap(CreateWindowExW(0, Array("STATIC".utf16) + [0], nil, 0, 0, 0, 0, 0, HWND(bitPattern: -3), nil, nil, nil))
        defer { DestroyWindow(window) }
        XCTAssertTrue(board.copy("live"))
        let board = board, count = board.changeCount
        let calls: [() -> Bool] = [{ board.copy("cancelled") }, { board.string(forType: .string) != nil }, { WindowsPlatform.copy("cancelled") }]
        for call in calls {
            let ended = DispatchSemaphore(value: 0)
            XCTAssertTrue(OpenClipboard(window))
            let task = Task.detached {
                XCTAssertFalse(call())
                ended.signal()
            }
            Thread.sleep(forTimeInterval: 0.03)
            task.cancel()
            Thread.sleep(forTimeInterval: 0.02)
            XCTAssertTrue(CloseClipboard())
            ended.wait()
        }
        XCTAssertEqual(board.changeCount, count)
        XCTAssertEqual(board.string(forType: .string), "live")
        XCTAssertTrue(WindowsPlatform.copy("next"))
        XCTAssertEqual(board.string(forType: .string), "next")
    }

    func testNativeHandlesAndBytes() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["LOOM_CLIPBOARD_SMOKE"] == "1")
        let urls = try ["file:///C:/Documents/one.txt", "file:///C:/Documents/%F0%9F%9A%80%20two.doc"].map { try XCTUnwrap(URL(string: $0)) }
        let image = try XCTUnwrap(PlatformImage(width: 64, height: 32, pixels: PlatformPixels(premultipliedRGBA: Data(repeating: 255, count: 64 * 32 * 4))))
        func cycle() {
            XCTAssertTrue(board.write(fileURLs: urls, images: [image]))
            XCTAssertTrue(board.setString("⭐️", forType: .string))
            XCTAssertTrue(board.canReadImage)
            XCTAssertNotNil(board.data(forType: .png))
            XCTAssertEqual(board.filePaths, [#"C:\Documents\one.txt"#, #"C:\Documents\🚀 two.doc"#])
            XCTAssertEqual(board.string(forType: .string), "⭐️")
            board.clearContents()
        }
        func handles() -> [DWORD] {
            var count: DWORD = 0
            XCTAssertTrue(GetProcessHandleCount(GetCurrentProcess(), &count))
            return [count, GetGuiResources(GetCurrentProcess(), DWORD(GR_USEROBJECTS)), GetGuiResources(GetCurrentProcess(), DWORD(GR_GDIOBJECTS))]
        }
        for _ in 0..<5 { cycle() }
        let before = handles()
        for _ in 0..<100 { cycle() }
        let after = handles()
        print("100 cycles, kernel/user/GDI \(before) -> \(after)")
        XCTAssertLessThanOrEqual(after[0], before[0])
        XCTAssertEqual(after.dropFirst(), before.dropFirst())
    }

    func testDesktopRoundTrips() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["LOOM_CLIPBOARD_INTEROP"] == "1")
        let desktop = (0..<3).reduce(URL(fileURLWithPath: #filePath)) { path, _ in path.deletingLastPathComponent() }
        let script = desktop.appendingPathComponent("windows/clipboard.ps1")
        let root = desktop.appendingPathComponent(".build/" + UUID().uuidString, isDirectory: true)
        let source = root.appendingPathComponent("source", isDirectory: true)
        let target = root.appendingPathComponent("target", isDirectory: true)
        let files = FileManager.default
        try files.createDirectory(at: source, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        try files.createDirectory(at: target, withIntermediateDirectories: true)
        func native(_ url: URL) throws -> String { try XCTUnwrap(HostPasteboard.windowsPath(url)) }
        func run(_ step: String) throws {
            let task = Process()
            task.executableURL = URL(fileURLWithPath: #"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"#)
            task.arguments = ["-NoProfile", "-Sta", "-ExecutionPolicy", "RemoteSigned", "-File", try native(script), step, try native(root)]
            try task.run()
            task.waitUntilExit()
            XCTAssertEqual(task.terminationStatus, 0)
        }
        let greeting = "Loom 🦋 東京\nSecond line"
        XCTAssertTrue(board.copy(greeting))
        let sequence = board.changeCount
        try run("Notepad")
        XCTAssertNotEqual(board.changeCount, sequence)
        XCTAssertEqual(board.string(forType: .string), greeting)
        let names = ["a space.txt", "b 🎨.txt"]
        for name in names { try Data(name.utf8).write(to: source.appendingPathComponent(name)) }
        XCTAssertTrue(board.writeFileURLs(names.map { source.appendingPathComponent($0) }))
        try run("Explorer")
        XCTAssertEqual(board.filePaths, try names.map { try native(target.appendingPathComponent($0)) })
        for name in names { XCTAssertEqual(try Data(contentsOf: target.appendingPathComponent(name)), Data(name.utf8)) }
        board.clearContents()
    }
}
#endif
