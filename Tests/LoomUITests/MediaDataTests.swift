import AppKit
import XCTest
@testable import LoomCompiler
@testable import LoomCore
@testable import LoomUI

private final class MockLottieMedia: LoomNativeControl {
    let view = NSView()
    var source: LoomMediaSource?
    var revisions: [Int] = []
    var payloadText: String?

    func update(_ element: LoomMediaSlot, theme: LoomTheme, animated: Bool) {
        let parsed = LoomMediaSource(element.image)
        source = parsed
        guard let payload = parsed?.payload else { return }
        if revisions.last != payload.revision { revisions.append(payload.revision) }
        payloadText = String(data: payload.data, encoding: .utf8)
    }
}

private final class MockLottieLayer: LoomHostedPlaybackLayer {
    let layer = CALayer()
    var onPlaybackEvent: ((Value) -> Void)?
    var source: LoomMediaSource?
    var revisions: [Int] = []

    func update(_ element: LoomMediaSlot, size: CGSize, scale: CGFloat, space: CGColorSpace, theme: LoomTheme) {
        let parsed = LoomMediaSource(element.image)
        source = parsed
        guard let payload = parsed?.payload else { return }
        if revisions.last != payload.revision { revisions.append(payload.revision) }
    }
}

final class MediaDataTests: XCTestCase {
    private let id = "mock.welcome"
    private var made: [MockLottieMedia] = []

    override func tearDown() {
        LoomMediaData.remove(id: id)
        made = []
        super.tearDown()
    }

    private func mockJSON(_ frames: Int) -> Data {
        Data("{\"v\":\"5.7.4\",\"fr\":60,\"ip\":0,\"op\":\(frames),\"w\":64,\"h\":64,\"layers\":[]}".utf8)
    }

    private func view(_ source: String) throws -> LoomMacPageView {
        let view = try openPage(source, width: 200, height: 100)
        view.media = { [unowned self] e, _ in
            guard LoomMediaSource(e.image)?.kind == "lottie" else { return nil }
            let m = MockLottieMedia()
            self.made.append(m)
            return m
        }
        view.updateNow()
        return view
    }

    func testRegisteredBytesReachTheHostControlAndReloadInPlace() throws {
        let source = LoomMediaData.register(mockJSON(60), id: id)
        XCTAssertEqual(source, "lottie:data:\(id)")
        XCTAssertNil(LoomMediaSource("sticker:data:\(id)")?.payload)
        let view = try view("ZStack { Media(\"\(source):loop:from=0:to=30\").frame(width: 64, height: 64) }")
        let control = try XCTUnwrap(made.first)
        XCTAssertEqual(made.count, 1)
        XCTAssertEqual(control.source?.to, 30)
        XCTAssertTrue(control.source?.loop == true)
        XCTAssertTrue(control.payloadText?.contains("\"op\":60") == true)
        XCTAssertEqual(control.revisions.count, 1)

        LoomMediaData.register(mockJSON(90), id: id)
        XCTAssertEqual(made.count, 1)
        XCTAssertEqual(control.revisions.count, 2)
        XCTAssertTrue(control.payloadText?.contains("\"op\":90") == true)
        _ = view
    }

    func testPlaybackFlagsFollowStateWithoutRecreatingTheControl() throws {
        let source = LoomMediaData.register(mockJSON(60), id: id)
        let view = try view("""
        state paused = false
        state taps = 0
        ZStack { Media(paused ? "\(source):paused:play=\\(taps)" : "\(source):play=\\(taps)").frame(width: 64, height: 64) }
        """)
        let control = try XCTUnwrap(made.first)
        XCTAssertTrue(control.source?.playing == true)
        XCTAssertEqual(control.source?.replay, "0")
        view.runtime.set("paused", .bool(true))
        view.runtime.set("taps", .int(1))
        view.updateNow()
        XCTAssertEqual(made.count, 1)
        XCTAssertTrue(control.source?.playing == false)
        XCTAssertEqual(control.source?.replay, "1")
    }

    func testFrameTriggersParse() throws {
        XCTAssertEqual(LoomMediaPlaybackEvent.reached(frame: 30), .record(["event": .string("frame"), "frame": .int(30)]))
        XCTAssertEqual(LoomMediaPlaybackEvent.loaded(frames: 60), .record(["event": .string("load"), "frames": .int(60)]))
    }

    func testHostedLayersReloadRegisteredBytesAndSendPlaybackEventsInAView() throws {
        let source = LoomMediaData.register(mockJSON(60), id: id)
        var layers: [MockLottieLayer] = []
        let view = openPage(document: try LoomCompiler.compile("""
        state frames = 0
        state hits = []
        state taps = 0
        ZStack {
            Media("\(source):at=15,45").frame(width: 64, height: 64).onChange {
                if newValue.event == "load" { frames = newValue.frames }
                if newValue.event == "frame" { hits = hits + [newValue.frame] }
            }
        }.onTap { taps += 1 }
        """), frame: NSRect(x: 0, y: 0, width: 200, height: 100), layers: { e in
            guard LoomMediaSource(e.image)?.kind == "lottie" else { return nil }
            let layer = MockLottieLayer()
            layers.append(layer)
            return layer
        })
        view.updateNow()
        let layer = try XCTUnwrap(layers.first)
        XCTAssertEqual(layer.source?.frameTriggers, [15, 45])
        XCTAssertEqual(layer.revisions.count, 1)
        LoomMediaData.register(mockJSON(90), id: id)
        XCTAssertEqual(layers.count, 1)
        XCTAssertEqual(layer.revisions.count, 2)
        LoomMediaData.register(mockJSON(30), id: "mock.other")
        LoomMediaData.remove(id: "mock.other")
        XCTAssertEqual(layer.revisions.count, 2)

        layer.onPlaybackEvent?(LoomMediaPlaybackEvent.loaded(frames: 90))
        layer.onPlaybackEvent?(LoomMediaPlaybackEvent.reached(frame: 15))
        layer.onPlaybackEvent?(LoomMediaPlaybackEvent.reached(frame: 45))
        view.updateNow()
        XCTAssertEqual(view.runtime.value(of: "frames"), .int(90))
        XCTAssertEqual(view.runtime.value(of: "hits"), .list([.int(15), .int(45)]))
        XCTAssertEqual(view.runtime.value(of: "taps"), .int(0))
    }
}
