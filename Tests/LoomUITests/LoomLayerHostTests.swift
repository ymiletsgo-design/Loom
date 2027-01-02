import AppKit
import XCTest
@testable import LoomCompiler
@testable import LoomCore
@_spi(LoomTools) @testable import LoomUI

private final class VisibilityPlayer: LoomHostedLayer {
    let layer = CALayer()
    var owners: [NSView?] = []
    func update(_ element: LoomMediaSlot, size: CGSize, scale: CGFloat, space: CGColorSpace, theme: LoomTheme) {}
    func hosted(in view: NSView?) { owners.append(view) }
}

final class LoomLayerHostTests: XCTestCase {
    private func layerTree(_ layer: CALayer) -> [CALayer] { [layer] + (layer.sublayers ?? []).flatMap(layerTree) }

    func testAWorkerCanMeasureAndHandThePreparedLayerToTheMainThread() throws {
        let doc = try document("Rect().fill(.accent).frame(width: 24, height: 18).id(\"badge\")")
        let shown = expectation(description: "mounted")
        DispatchQueue.global().async {
            let host = LoomLayerHost(document: doc, size: CGSize(width: 24, height: 18), rendersInitially: false)
            host.onUpdate = { XCTAssertTrue(Thread.isMainThread) }
            XCTAssertEqual(host.fittingSize(), host.size)
            host.updateNow()
            DispatchQueue.main.async {
                XCTAssertNotNil(host.element(id: "badge")?.renderObject)
                XCTAssertEqual(host.renderPasses, 1)
                shown.fulfill()
            }
        }
        wait(for: [shown], timeout: 2)
    }

    func testRendersTheDocumentIntoAPlainLayerTree() throws {
        let host = LoomLayerHost(document: try document("""
        HStack(spacing: 4) {
            Rect().frame(width: 20, height: 10).fill("red").id("a")
            Rect().frame(width: 30, height: 16).fill("blue").id("b")
        }
        """), size: CGSize(width: 100, height: 40), scale: 2)
        XCTAssertFalse(host.layer is NSView)
        let a = try XCTUnwrap(host.element(id: "a"))
        let b = try XCTUnwrap(host.element(id: "b"))
        XCTAssertEqual(host.frame(of: a).size, CGSize(width: 20, height: 10))
        XCTAssertEqual(host.frame(of: b).size, CGSize(width: 30, height: 16))
        XCTAssertEqual(host.frame(of: b).minX - host.frame(of: a).maxX, 4)
        for item in [a, b] {
            let layer = try XCTUnwrap(item.renderObject as? CALayer)
            XCTAssertTrue(layerTree(host.layer).contains { $0 === layer })
            XCTAssertEqual(host.layer.convert(layer.bounds, from: layer), host.frame(of: item))
        }
        XCTAssertGreaterThan(host.renderPasses, 0)
    }

    func testDrawsTheShadersOfItsDocument() throws {
        try XCTSkipUnless(LoomShaders.isAvailable, "no Metal device")
        let allowed = LoomShaders.allowsDocumentPrograms
        defer { LoomShaders.allowsDocumentPrograms = allowed }
        for (name, programs) in [("hostedSolid", true), ("hostedSolidPortable", false)] {
            LoomShaders.allowsDocumentPrograms = programs
            let source = "shader \(name) \"\"\"\nLOOM_FILL(\(name)) { return loom_color(u.args[0]); }\n\"\"\"\nMetalView(\"\(name)\", \"red\").frame(width: 10, height: 10)"
            let host = LoomLayerHost(document: try document(source), size: CGSize(width: 10, height: 10), trust: .app, scale: 1)
            let deadline = Date().addingTimeInterval(10)
            let drawn = { self.layerTree(host.layer).contains { ($0 as? LoomLayer)?.shader.map { $0.shown > 0 } ?? false } }
            while !drawn(), Date() < deadline { RunLoop.main.run(until: Date().addingTimeInterval(0.02)) }
            XCTAssertTrue(drawn(), name)
        }
    }

    func testShaderNumbersAreReadyInTheDrawThatNeedsThem() throws {
        try XCTSkipUnless(LoomShaders.isAvailable, "no Metal device")
        let source = """
        state level = 0.25
        shader hostedNumbers \"""
        LOOM_FILL(hostedNumbers) { return half4(half(inputs.sample0(float2(0.5)).r), half(inputs.sample1(position).r), 0.0, 1.0); }
        \"""
        MetalView("hostedNumbers", textures: [["values": [level], "width": 1, "height": 1], ["noise": 7, "width": 4, "height": 4]]).frame(width: 10, height: 10)
        """
        let host = LoomLayerHost(document: try document(source), size: CGSize(width: 10, height: 10), trust: .app, scale: 1)
        let shader = { self.layerTree(host.layer).compactMap { ($0 as? LoomLayer)?.shader }.first }
        let deadline = Date().addingTimeInterval(10)
        while shader()?.inputs?.binding(1) == nil, Date() < deadline { RunLoop.main.run(until: Date().addingTimeInterval(0.02)) }
        let state = try XCTUnwrap(shader()), noise = try XCTUnwrap(state.inputs?.binding(1))
        let drawn = state.draws
        for (step, level) in [0.5, 0.75].enumerated() {
            host.set("level", .double(level))
            host.updateNow()
            let numbers = try XCTUnwrap(state.inputs?.binding(0)?.texture)
            var value: Float = 0
            numbers.getBytes(&value, bytesPerRow: 4, from: MTLRegionMake2D(0, 0, 1, 1), mipmapLevel: 0)
            XCTAssertEqual(value, Float(level))
            XCTAssertTrue(state.inputs?.binding(1) === noise)
            XCTAssertEqual(state.draws, drawn + step + 1)
        }
    }

    private func resizingHost(_ motion: String = "") throws -> LoomLayerHost {
        LoomLayerHost(document: try document("""
        state wide = false
        HStack { Rect().frame(width: wide ? 60 : 20, height: 10).fill("red")\(motion).id("r") }
        """), size: CGSize(width: 100, height: 40))
    }

    func testStateChangesRenderAgain() throws {
        let host = try resizingHost()
        let r = try XCTUnwrap(host.element(id: "r"))
        XCTAssertEqual(r.frame.width, 20)
        let passes = host.renderPasses
        host.set("wide", .bool(true))
        XCTAssertTrue(host.hasPendingUpdate)
        host.updateNow()
        XCTAssertEqual(r.frame.width, 60)
        XCTAssertGreaterThan(host.renderPasses, passes)
        let layer = try XCTUnwrap(r.renderObject as? CALayer)
        XCTAssertEqual(host.layer.convert(layer.bounds, from: layer).width, 60)
    }

    func testScheduledFlushRunsWithoutTheOwner() throws {
        let host = LoomLayerHost(document: try document("""
        state n = 1
        HStack { Rect().frame(width: 10 * n, height: 10).fill("red").id("r") }
        """), size: CGSize(width: 100, height: 40))
        let rendered = expectation(description: "update")
        host.onUpdate = { rendered.fulfill() }
        host.set("n", .int(3))
        wait(for: [rendered], timeout: 2)
        XCTAssertEqual(host.element(id: "r")?.frame.width, 30)
    }

    func testReportsIntrinsicSizeAndFitsItsLayer() throws {
        let host = LoomLayerHost(document: try document("""
        state count = 1
        HStack(spacing: 2) { for i in range(count) { Rect().frame(width: 10, height: 12).fill("red") } }.padding(3)
        """), rendersInitially: false)
        host.sizesToFit = true
        host.updateNow()
        XCTAssertEqual(host.intrinsicSize, CGSize(width: 16, height: 18))
        XCTAssertEqual(host.layer.bounds.size, CGSize(width: 16, height: 18))
        host.set("count", .int(3))
        host.updateNow()
        XCTAssertEqual(host.intrinsicSize, CGSize(width: 40, height: 18))
        XCTAssertEqual(host.layer.bounds.size, CGSize(width: 40, height: 18))
        XCTAssertEqual(host.fittingSize(), CGSize(width: 40, height: 18))
    }

    func testFollowsTheLayerSizeTheOwnerSets() throws {
        let host = LoomLayerHost(document: try document("Rect().fill(\"red\").id(\"r\")"), size: CGSize(width: 20, height: 20))
        XCTAssertEqual(host.element(id: "r")?.frame.size, CGSize(width: 20, height: 20))
        host.layer.bounds = CGRect(x: 0, y: 0, width: 50, height: 30)
        host.layer.layoutIfNeeded()
        XCTAssertEqual(host.element(id: "r")?.frame.size, CGSize(width: 50, height: 30))
        host.size = CGSize(width: 12, height: 8)
        XCTAssertEqual(host.element(id: "r")?.frame.size, CGSize(width: 12, height: 8))
    }

    func testEventsAndForwardedClicks() throws {
        let host = LoomLayerHost(document: try document("""
        state taps = 0
        on reset() { taps = 0 }
        HStack(spacing: 0) {
            Rect().frame(width: 20, height: 20).fill("red").onTap { taps += 1; emit("tapped", taps) }.id("button")
            Rect().frame(width: 20, height: 20).fill("blue")
        }
        """), size: CGSize(width: 40, height: 20))
        var events: [(String, [Value])] = []
        host.onEmit = { events.append(($0, $1)) }
        XCTAssertTrue(host.takesClick(at: CGPoint(x: 5, y: 5)))
        XCTAssertFalse(host.takesClick(at: CGPoint(x: 30, y: 5)))
        XCTAssertFalse(host.click(at: CGPoint(x: 30, y: 5)))
        XCTAssertTrue(host.click(at: CGPoint(x: 5, y: 5)))
        XCTAssertTrue(host.click(at: CGPoint(x: 15, y: 15)))
        XCTAssertEqual(host.value(of: "taps"), .int(2))
        XCTAssertEqual(events.map(\.0), ["tapped", "tapped"])
        XCTAssertEqual(events.last?.1, [.int(2)])
        XCTAssertTrue(host.handle("reset"))
        XCTAssertEqual(host.value(of: "taps"), .int(0))
        XCTAssertEqual(host.element(at: CGPoint(x: 5, y: 5))?.style.id, "button")
        guard LoomSwiftTrial.rustOnly else { return }
        XCTAssertTrue(host.runtime.pageSession is LoomRustSession)
        XCTAssertEqual(host.runtime.stats.evaluations, 0)
    }

    private let green = LoomTheme(colors: ["accent": color(0, 1, 0)], isDark: false)
    private func rgb(_ element: Element) throws -> [Double]? {
        let layer = try XCTUnwrap(element.renderObject as? CALayer)
        return layerTree(layer).compactMap { $0.backgroundColor ?? ($0 as? CAShapeLayer)?.fillColor }.first?.components?.prefix(3).map { Double($0) }
    }

    func testThemeChangesRecolorTheLayers() throws {
        let red = LoomTheme(colors: ["accent": color(1, 0, 0)], isDark: false)
        let host = LoomLayerHost(document: try document("Rect().frame(width: 10, height: 10).fill(.accent).id(\"r\")"), theme: red, size: CGSize(width: 10, height: 10))
        let element = try XCTUnwrap(host.element(id: "r"))
        XCTAssertEqual(try rgb(element), [1, 0, 0])
        host.theme = green
        host.updateNow()
        XCTAssertEqual(try rgb(element), [0, 1, 0])
    }

    func testADeferredHostRendersOnlyWhenAskedAndWithTheLatestTheme() throws {
        let host = LoomLayerHost(document: try document("HStack { Rect().frame(width: 10, height: 10).fill(.accent).id(\"r\") }"), rendersInitially: false)
        host.size = CGSize(width: 20, height: 20)
        host.sizesToFit = true
        host.theme = green
        host.set("unused", .int(1))
        XCTAssertEqual(host.renderPasses, 0)
        XCTAssertNil(host.element(id: "r")?.renderObject)
        host.updateNow()
        XCTAssertEqual(host.renderPasses, 1)
        XCTAssertEqual(try rgb(XCTUnwrap(host.element(id: "r"))), [0, 1, 0])
    }

    func testAnAnimatedLayerFadeFinishesWithoutAnotherEvent() throws {
        let doc = try document("state shown = false\nZStack { Rect().fill(\"black\") }.opacity(shown ? 0.9 : 0).animation(duration: 0.05)")
        let host = LoomLayerHost(document: doc, size: CGSize(width: 32, height: 32), trust: .app, scale: 1)
        for shown in [true, false] {
            host.set("shown", .bool(shown))
            awaitMain(after: 0.2)
            XCTAssertEqual(try XCTUnwrap(coreAnimationImage(of: host.layer).colorAt(x: 16, y: 16)).alphaComponent, shown ? 0.9 : 0, accuracy: 0.02)
        }
    }

    func testAnimatedStateChangesRunCoreAnimationOnTheLayers() throws {
        let host = try resizingHost(".animation(duration: 0.3)")
        let layer = try XCTUnwrap(host.element(id: "r")?.renderObject as? CALayer)
        XCTAssertNil(layer.animationKeys())
        host.set("wide", .bool(true))
        host.updateNow()
        XCTAssertFalse(layer.animationKeys()?.isEmpty ?? true)
        XCTAssertEqual(layer.bounds.width, 60)
    }

    func testShimmerRunsInALayerHost() throws {
        let host = LoomLayerHost(document: try document("""
        HStack { Rect().frame(width: 80, height: 12).gradient(type: "shimmer", colors: ["#00000020", "#FFFFFF80"], band: 40, duration: 1.2).id("s") }
        """), size: CGSize(width: 100, height: 20))
        let layer = try XCTUnwrap(host.element(id: "s")?.renderObject as? CALayer)
        let animated = layerTree(layer).filter { !($0.animationKeys()?.isEmpty ?? true) }
        XCTAssertFalse(animated.isEmpty)
    }

    func testAHostCapturedWhileAPageIsDrawnHasItsLetters() throws {
        final class Labels: LoomImageSource {
            let draw: () -> CGImage?
            var image: CGImage?
            init(_ draw: @escaping () -> CGImage?) { self.draw = draw }
            func handles(_ name: String) -> Bool { name == "label" }
            func loadImage(_ name: String, size: CGSize, scale: CGFloat, update: @escaping (CGImage?, Bool) -> Void) -> LoomImageRequest? {
                image = draw()
                update(image, false)
                return nil
            }
        }
        let registry = LoomHostText()
        for (hosted, updates) in [(false, true), (false, false), (true, true), (true, false)] {
            let name = "\(hosted ? "Host" : "Plain") text drawn \(updates ? "before" : "by") the capture"
            let string = NSAttributedString(string: name, attributes: [.font: NSFont.systemFont(ofSize: 20), .foregroundColor: NSColor.black])
            let generation = registry.register("label", try XCTUnwrap(TextSystem.shapeAttributedText(string, maxWidth: 400, alignment: .leading)).withFixedColors())
            var span: LoomRecord = ["text": .string(name)]
            if hosted { span["host"] = .string("label"); span["gen"] = .int(Int(generation)) }
            let label = try document("state spans = []\nText(spans: spans).size(20).foreground(\"#000000\")"), state = ["spans": Value.list([.record(span)])]
            let source = Labels {
                let host = LoomLayerHost(document: label, initialState: state, size: CGSize(width: 400, height: 30), trust: .app, scale: 2, rendersInitially: updates, hostTextRegistry: registry)
                return LoomLayerSnapshot.image(of: host)
            }
            let lines = ["Above", "Below"].map { "Text(spans: [[\"text\": \"\($0): \", \"color\": \"#ff0000\"], [\"text\": \"\(name)\", \"color\": \"#0000ff\"]])" }
            let page = "VStack(spacing: 0) { \(lines[0]) Image(\"label\").frame(width: 400, height: 30) \(lines[1]) }"
            let view = try openPage(page, width: 400, height: 90, images: source)
            let nested = try XCTUnwrap(source.image?.dataProvider?.data as Data?), ready = source.draw(), alone = try XCTUnwrap(ready?.dataProvider?.data as Data?)
            XCTAssertTrue(alone.contains { $0 != 0 }, name)
            XCTAssertTrue(nested.contains { $0 != 0 }, name)
            XCTAssertTrue(nested == alone, name)
            let expected = try openPage(page, width: 400, height: 90, images: Labels { ready })
            XCTAssertEqual(view.snapshotImage(scale: 2)?.dataProvider?.data as Data?, expected.snapshotImage(scale: 2)?.dataProvider?.data as Data?, name)
            var context = LoomUIContext(theme: .light, localize: { $0 })
            context.platform.directPage = "outer"
            source.image = nil
            let app = LoomApplicationPage(id: "outer", document: try document(page), context: context, initialState: [:],
                                          frame: CGRect(x: 0, y: 0, width: 400, height: 90), images: source, trust: .app)
            XCTAssertTrue(app.platformView is LoomMacPageView)
            let delivered = expectation(description: name)
            app.onReady = { delivered.fulfill() }
            app.startSources()
            wait(for: [delivered], timeout: 2)
            XCTAssertEqual(source.image?.dataProvider?.data as Data?, alone, name)
        }
    }
}
