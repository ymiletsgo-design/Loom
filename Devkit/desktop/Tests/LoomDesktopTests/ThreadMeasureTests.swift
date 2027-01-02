#if os(Linux) || os(Windows)
import CLoomHost
import Foundation
import LoomCore
import LoomNavigation
@_spi(LoomTools) import LoomUI
import XCTest
@testable import LoomDesktop
@testable import LoomRenderer

final class ThreadMeasureTests: DesktopStageTextTestCase {
    private static let texts: [(name: String, text: String)] = [
        ("Latin", "See you at the station at half past seven, bring the tickets and an umbrella."),
        ("Russian", "Встретимся на вокзале в половине восьмого, возьми билеты и зонт, обещали дождь."),
        ("emoji", "Happy birthday 🎂🎉 from all of us 👨‍👩‍👧"),
        ("long", "The new version is out. It opens large chats at once, keeps the place where you stopped reading, and sends photos in the background.\nРаспакуй архив, запусти программу и напиши, если что-то пойдёт не так.\nMMMMM WWWWW iiiii lllll 0123456789")
    ]

    private struct Measured: Equatable {
        let size: CGSize
        let ends: [Int]
    }

    override func tearDown() {
        LoomTextShapers.reset()
        super.tearDown()
    }

    private func layout(_ text: String, width: CGFloat = 320) -> LoomHostTextLayout? {
        LoomCoreTextBackend.Label(text, font: .systemFont(ofSize: 14), color: .black).layout(width: width)?.withFixedColors()
    }

    private func measured(_ layout: LoomHostTextLayout?) -> Measured? {
        layout.map { Measured(size: $0.size, ends: $0.lines.map { NSMaxRange($0.characterRange) }) }
    }

    private func elsewhere<T>(_ body: @escaping () -> T) -> T {
        let done = DispatchSemaphore(value: 0)
        var result: T!
        DispatchQueue(label: "rows").async { result = body(); done.signal() }
        done.wait()
        return result
    }

    func testATextHasOneMeasureOnEveryThread() throws {
        for (name, text) in Self.texts {
            let here = try XCTUnwrap(measured(layout(text))), there = try XCTUnwrap(elsewhere { self.measured(self.layout(text)) })
            XCTAssertEqual(here, there, name)
        }
    }

    func testTextOfAViewThatGoesAwayIsStillMeasured() throws {
        let texts = Self.texts.map(\.text), expected = try texts.map { try XCTUnwrap(measured(layout($0))) }
        let group = DispatchGroup(), lock = NSLock()
        var wrong = 0
        for queue in 0..<6 {
            DispatchQueue(label: "rows \(queue)").async(group: group) {
                for step in 0..<300 {
                    let at = (step + queue) % texts.count
                    if self.measured(self.layout(texts[at])) != expected[at] { lock.withLock { wrong += 1 } }
                }
            }
        }
        var swaps = 0
        let deadline = Date().addingTimeInterval(120)
        repeat {
            LoomTextShapers.current = LabelShaper(try XCTUnwrap(Palette(isDark: false)))
            swaps += 1
            XCTAssertEqual(measured(layout(texts[swaps % texts.count])), expected[swaps % texts.count])
        } while group.wait(timeout: .now() + 0.0002) == .timedOut && Date() < deadline
        XCTAssertEqual(group.wait(timeout: .now()), .success)
        XCTAssertGreaterThan(swaps, 1)
        XCTAssertEqual(wrong, 0)
    }

    func testManyQueuesMeasureWhileTheWindowDoes() throws {
        let texts = Self.texts.map(\.text) + (0..<40).map { "message number \($0) — сообщение \($0) 🎉" }, widths: [CGFloat] = [120, 320, 600]
        let expected = try widths.map { width in try texts.map { try XCTUnwrap(measured(layout($0, width: width))) } }
        let group = DispatchGroup(), lock = NSLock()
        var wrong = 0
        for queue in 0..<8 {
            DispatchQueue(label: "rows \(queue)").async(group: group) {
                for step in 0..<texts.count * widths.count * 3 {
                    let at = (step * 7 + queue * 13) % (texts.count * widths.count), (text, width) = (at % texts.count, at / texts.count)
                    if self.measured(self.layout(texts[text], width: widths[width])) != expected[width][text] { lock.withLock { wrong += 1 } }
                }
            }
        }
        var mains = 0
        let deadline = Date().addingTimeInterval(120)
        while group.wait(timeout: .now() + 0.001) == .timedOut, Date() < deadline {
            let at = mains % texts.count
            XCTAssertEqual(measured(layout(texts[at], width: widths[1])), expected[1][at])
            mains += 1
        }
        XCTAssertEqual(group.wait(timeout: .now()), .success)
        XCTAssertEqual(wrong, 0)
    }

    func testManyShortTextsFromSeveralQueues() throws {
        let group = DispatchGroup(), lock = NSLock()
        var wrong = 0
        for queue in 0..<8 {
            DispatchQueue(label: "rows \(queue)").async(group: group) {
                for number in 0..<2500 {
                    let text = "\(queue) \(number)"
                    if let layout = self.layout(text), layout.size.width > 0, layout.lines.count == 1 { continue }
                    lock.withLock { wrong += 1 }
                }
            }
        }
        XCTAssertEqual(group.wait(timeout: .now() + 300), .success)
        XCTAssertEqual(wrong, 0)
        for text in ["0 1", "3 1234", "7 2499"] {
            let here = try XCTUnwrap(measured(layout(text))), there = try XCTUnwrap(elsewhere { self.measured(self.layout(text)) })
            XCTAssertEqual(here, there, text)
        }
    }

    func testAPictureOnTheSameThreadTakesNothingAway() {
        let text = Self.texts[3].text, expected = measured(layout(text))
        let both = elsewhere { () -> [Measured?] in
            let before = self.measured(self.layout(text))
            XCTAssertTrue(loom_ink_begin())
            let during = self.measured(self.layout(text))
            loom_ink_end()
            return [before, during, self.measured(self.layout(text))]
        }
        XCTAssertEqual(both, [expected, expected, expected])
    }

    func testCostOfAHistory() throws {
        guard let count = ProcessInfo.processInfo.environment["LOOM_MEASURE_HISTORY"].flatMap(Int.init) else { throw XCTSkip("only for a measurement") }
        let kind = ProcessInfo.processInfo.environment["LOOM_MEASURE_KIND"] ?? "chat"
        let texts = (0..<count).map { number -> String in
            switch kind {
            case "short": return number % 3 == 0 ? "OK" : number % 3 == 1 ? "\(number % 24):\(number % 60)" : "Name \(number)"
            case "lines": return "first line\nsecond line \(number % 10)\nthird line"
            default: return "\(number) " + Self.texts[number % Self.texts.count].text
            }
        }
        let done = DispatchSemaphore(value: 0), began = DispatchTime.now()
        var ended = began
        let queues = ProcessInfo.processInfo.environment["LOOM_MEASURE_QUEUES"].flatMap(Int.init) ?? 1, group = DispatchGroup(), lock = NSLock()
        var slowest = 0.0
        for queue in 0..<queues {
            DispatchQueue(label: "rows \(queue)").async(group: group) {
                for index in stride(from: queue, to: texts.count, by: queues) {
                    let start = DispatchTime.now()
                    _ = self.layout(texts[index])
                    let took = Double(DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1e6
                    lock.withLock { slowest = max(slowest, took) }
                }
            }
        }
        group.notify(queue: DispatchQueue(label: "end")) {
            ended = .now()
            done.signal()
        }
        var waits: [Double] = []
        let shaper = HostTextShaper(), style = shaper.style(Face(family: Palette.system, size: 13, weight: 400))
        while done.wait(timeout: .now()) == .timedOut {
            let start = DispatchTime.now()
            _ = shaper.width(of: "line \(waits.count)", style: style)
            waits.append(Double(DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1e6)
            if ProcessInfo.processInfo.environment["LOOM_MEASURE_IDLE"] != nil { done.wait(); break }
            Thread.sleep(forTimeInterval: 0.0005)
        }
        waits.sort()
        if let status = try? String(contentsOfFile: "/proc/self/status", encoding: .utf8) {
            print("HISTORY memory", status.split(separator: "\n").filter { $0.hasPrefix("VmHWM") || $0.hasPrefix("VmRSS") }.joined(separator: " "))
        }
        print("HISTORY \(kind) \(count) messages on \(queues) queues, slowest message \(slowest) ms, all \(Double(ended.uptimeNanoseconds - began.uptimeNanoseconds) / 1e6) ms, main thread \(waits.count) lines, median \(waits.isEmpty ? 0 : waits[waits.count / 2]) ms, longest \(waits.last ?? 0) ms")
    }
}
#endif
