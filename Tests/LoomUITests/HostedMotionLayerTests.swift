import AppKit
import XCTest
@testable import LoomCompiler
@testable import LoomCore
@testable import LoomUI

private final class MotionLayer: LoomHostedMotionLayer {
    let layer = CALayer()
    let video = CALayer()
    var resizes: [(CGSize, LoomCurve?)] = []
    var shown: [Bool] = []

    init() { layer.addSublayer(video) }

    func resize(to size: CGSize, curve: LoomCurve?) {
        resizes.append((size, curve))
        LoomCurve.place(layer, in: CGRect(origin: .zero, size: size), curve: curve)
        LoomCurve.place(video, in: CGRect(origin: .zero, size: size), curve: curve)
    }

    func setShown(_ shown: Bool) { self.shown.append(shown) }
    func update(_ element: LoomMediaSlot, size: CGSize, scale: CGFloat, space: CGColorSpace, theme: LoomTheme) {}
}

private final class PlainLayer: LoomHostedLayer {
    let layer = CALayer()
    func update(_ element: LoomMediaSlot, size: CGSize, scale: CGFloat, space: CGColorSpace, theme: LoomTheme) {}
}

final class HostedMotionLayerTests: XCTestCase {
    private let source = """
    state big = false
    state shown = true
    state time = 0.2
    ZStack(alignment: .topLeading) {
        if shown {
            Media("video").frame(width: big ? 200 : 80, height: big ? 120 : 60).offset(x: big ? 40 : 0)
                .animation(mass: 3, stiffness: 1000, damping: 500, springDuration: 0.5, duration: time).id("video")
            Media("plain").frame(width: big ? 200 : 80, height: 20).animation(duration: 0.2).id("plain")
        }
    }.frame(width: 300, height: 200)
    """

    private func stage() throws -> (LoomMacPageView, NSWindow, [MotionLayer], [PlainLayer]) {
        var motion: [MotionLayer] = [], plain: [PlainLayer] = []
        let view = openPage(document: try Document(data: LoomCompiler.compile(source).encoded()), frame: NSRect(x: 0, y: 0, width: 300, height: 200), trust: .app, rendersInitially: false)
        view.hostedLayers = { element in
            if element.image == "video" {
                motion.append(MotionLayer())
                return motion[motion.count - 1]
            }
            plain.append(PlainLayer())
            return plain[plain.count - 1]
        }
        let window = makeWindow(view)
        addTeardownBlock { window.close() }
        view.updateNow()
        return (view, window, motion, plain)
    }

    private func springs(_ layer: CALayer, _ key: String) throws -> CASpringAnimation {
        try XCTUnwrap(layer.animation(forKey: key) as? CASpringAnimation, key)
    }

    func testTheSublayersTakeTheElementsSpring() throws {
        let (view, _, motion, plain) = try stage()
        let hosted = try XCTUnwrap(motion.first)
        XCTAssertEqual(hosted.resizes.map(\.0), [CGSize(width: 80, height: 60)])
        XCTAssertNil(hosted.resizes[0].1, "the first size is immediate")
        view.runtime.set("big", .bool(true))
        view.updateNow()
        XCTAssertEqual(hosted.resizes.map(\.0), [CGSize(width: 80, height: 60), CGSize(width: 200, height: 120)])
        let own = try XCTUnwrap(view.element(id: "video")?.renderObject as? LoomLayer)
        let reference = try springs(own, "bounds")
        for layer in [hosted.layer, hosted.video] {
            XCTAssertEqual(layer.frame, CGRect(x: 0, y: 0, width: 200, height: 120))
            for key in ["bounds", "position"] {
                let spring = try springs(layer, key)
                XCTAssertEqual([spring.mass, spring.stiffness, spring.damping], [3, 1000, 500])
                XCTAssertEqual(spring.duration, reference.duration)
                XCTAssertEqual(spring.speed, reference.speed)
                XCTAssertEqual(spring.timingFunction, reference.timingFunction)
            }
        }
        XCTAssertNil(try XCTUnwrap(plain.first).layer.animationKeys(), "a plain hosted layer is still resized silently")
        XCTAssertEqual(plain[0].layer.frame.width, 200)
        view.runtime.set("time", .int(0))
        view.updateNow()
        view.runtime.set("big", .bool(false))
        view.updateNow()
        XCTAssertNil(hosted.resizes.last?.1)
        XCTAssertNil(hosted.video.animation(forKey: "bounds"), "a zero duration moves at once")
        XCTAssertEqual(hosted.video.frame, CGRect(x: 0, y: 0, width: 80, height: 60))
        XCTAssertEqual(hosted.resizes.count, 3, "an update without a new size does not resize")
    }

    func testShownFollowsTheWindowNotTheKeyWindow() throws {
        LoomFrameClock.assumeVisible = true
        defer { LoomFrameClock.assumeVisible = false }
        let (view, window, motion, _) = try stage()
        let hosted = try XCTUnwrap(motion.first)
        XCTAssertFalse(window.isKeyWindow)
        XCTAssertEqual(hosted.shown, [true])
        view.isHidden = true
        XCTAssertEqual(hosted.shown, [true, false])
        view.isHidden = false
        XCTAssertEqual(hosted.shown, [true, false, true])
        window.contentView = nil
        XCTAssertEqual(hosted.shown.last, false)
        window.contentView = view
        XCTAssertEqual(hosted.shown.last, true)
        view.runtime.set("shown", .bool(false))
        view.updateNow()
        XCTAssertEqual(hosted.shown, [true, false, true, false, true, false], "a removed layer is told once")
    }
}
