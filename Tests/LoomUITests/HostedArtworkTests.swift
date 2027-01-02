import AppKit
import LoomApp
import XCTest
@testable import LoomCompiler
@testable import LoomCore
@_spi(LoomTools) @testable import LoomUI
import class LoomUI.LoomLayerHost

private final class RecordingArtwork: LoomHostedArtwork {
    var sizes: [CGSize] = []
    var hosts = 0
    var playback: [Bool] = []

    override func arrange(_ element: LoomMediaSlot, size: CGSize, scale: CGFloat, theme: LoomTheme) { sizes.append(size) }
    override func hostChanged() { hosts += 1 }
    override func playbackChanged() { playback.append(isPlayable) }
}

private final class PointerWindow: NSWindow {
    var pointer = NSPoint.zero
    override var mouseLocationOutsideOfEventStream: NSPoint { pointer }
}

final class HostedArtworkTests: XCTestCase {
    func testDirectPageMountsAndReleasesTheLayerAtItsMediaSlot() throws {
        let artwork = RecordingArtwork()
        let doc = try LoomCompiler.compile("""
            state shown = true
            VStack(spacing: 0) { if shown { Media("art").frame(width: 24, height: 16) } }
            """)
        var context = LoomUIContext(theme: .light, localize: { $0 })
        context.platform.directPage = "artwork"
        let app = LoomApplicationPage(id: "artwork", document: doc, context: context, initialState: [:],
                                      frame: CGRect(x: 0, y: 0, width: 100, height: 60), layers: { _ in artwork }, trust: .app)
        app.startSources()
        XCTAssertTrue(artwork.host === app.platformView)
        XCTAssertNotNil(artwork.layer.superlayer)
        XCTAssertEqual(artwork.sizes.last, CGSize(width: 24, height: 16))
        app.set(["shown": .bool(false)])
        app.platformView.layoutSubtreeIfNeeded()
        XCTAssertNil(artwork.layer.superlayer)
        XCTAssertNil(artwork.host)
        XCTAssertFalse(artwork.isPlayable)
    }

    func testArtworkFollowsItsElementHostAndPlayback() throws {
        let artwork = RecordingArtwork()
        let doc = try Document(data: LoomCompiler.compile("state shown = true\nVStack(spacing: 0) { if shown { Media(\"art\").frame(width: 24, height: 16) } }").encoded())
        let view = openPage(document: doc, frame: CGRect(x: 0, y: 0, width: 100, height: 60), layers: { _ in artwork })
        let window = makeWindow(view)
        view.updateNow()
        XCTAssertEqual(artwork.sizes.last, CGSize(width: 24, height: 16))
        XCTAssertTrue(artwork.host === view && artwork.hosts == 1)
        XCTAssertNil(artwork.playbackVisibleAncestorID)
        XCTAssertTrue(artwork.playsMedia)

        artwork.setPlayable(true)
        XCTAssertTrue(artwork.isPlayable)
        XCTAssertEqual(artwork.playback.last, true)

        view.publish("shown", .bool(false))
        view.updateNow()
        XCTAssertNil(artwork.layer.superlayer)
        XCTAssertFalse(artwork.containsPointer())
    }

    func testArtworkKnowsWhetherThePointerIsOverIt() throws {
        let artwork = RecordingArtwork()
        let doc = try Document(data: LoomCompiler.compile("VStack(spacing: 0) { Media(\"art\").frame(width: 24, height: 16) }").encoded())
        let view = openPage(document: doc, frame: CGRect(x: 0, y: 0, width: 100, height: 60), layers: { _ in artwork })
        let window = PointerWindow(view)
        view.updateNow()
        let frame = artwork.layer.convert(artwork.layer.bounds, to: view.layer)
        window.pointer = view.convert(CGPoint(x: frame.midX, y: frame.midY), to: nil)
        XCTAssertTrue(artwork.containsPointer())
        let cover = NSView(frame: view.bounds)
        view.addSubview(cover)
        XCTAssertTrue(artwork.containsPointer(), "a view inside the host does not cover it")
        window.pointer = view.convert(CGPoint(x: frame.maxX + 5, y: frame.midY), to: nil)
        XCTAssertFalse(artwork.containsPointer())
        XCTAssertFalse(artwork.containsPointer(exposed: false))
    }

    func testControlFollowsAReplacedView() {
        let control = LoomHostedControl(NSView()), next = NSView(frame: CGRect(x: 0, y: 0, width: 12, height: 8))
        control.view = next
        XCTAssertTrue((control as LoomNativeControl).view === next)
    }

    func testControlKeepsItsViewAndDefaults() {
        let view = NSView(frame: .zero), control = LoomHostedControl(view)
        XCTAssertTrue(control.view === view)
        XCTAssertEqual(control.frame(for: CGRect(x: 1, y: 2, width: 3, height: 4)), CGRect(x: 1, y: 2, width: 3, height: 4))
        XCTAssertFalse(control.followsAncestorOpacity || control.followsAncestorMotion || control.followsAncestorTransforms)
    }

    func testControlCanKeepTheSizeOfItsView() {
        let control = LoomHostedControl(NSView(frame: CGRect(x: 0, y: 0, width: 30, height: 40)), keepsSize: true)
        XCTAssertEqual(control.frame(for: CGRect(x: 1, y: 2, width: 3, height: 4)), CGRect(x: 1, y: 2, width: 30, height: 40))
    }

    func testTextGhostFollowsItsCenterAndTint() throws {
        let image = try XCTUnwrap(LoomRaster.text(size: CGSize(width: 10, height: 6), scale: 2) {})
        XCTAssertEqual(CGSize(width: image.width, height: image.height), CGSize(width: 20, height: 12))
        let ghost = LoomTextGhost(image, frame: CGRect(x: 0, y: 0, width: 10, height: 6), scale: 2, tint: NSColor.red.cgColor)
        ghost.tintOpacity = 0.5
        XCTAssertEqual(ghost.tintOpacity, 0.5)
        ghost.center(in: CGRect(x: 0, y: 0, width: 30, height: 20), atLeast: CGSize(width: 40, height: 1))
        XCTAssertEqual(ghost.frame, CGRect(x: -5, y: 0, width: 40, height: 20))
        let host = NSView(frame: CGRect(x: 0, y: 0, width: 50, height: 50))
        host.wantsLayer = true
        ghost.attach(to: host)
        XCTAssertTrue(ghost.layer.superlayer === host.layer)
        XCTAssertFalse(ghost.motion("rise", in: host).flippedParent)
        XCTAssertTrue(ghost.motion("rise", in: NSTextView()).flippedParent)
        ghost.pose(y: 3, scale: 0.5)
        XCTAssertTrue(CATransform3DEqualToTransform(ghost.layer.transform, CATransform3DScale(CATransform3DMakeTranslation(0, 3, 0), 0.5, 0.5, 1)))
    }

    func testTextGhostPicturesDrawWithTheirOwnContext() throws {
        for flipped in [true, false] {
            var seen: Bool?
            let image = try XCTUnwrap(LoomRaster.text(size: CGSize(width: 4, height: 4), scale: 1, flipped: flipped) {
                seen = NSGraphicsContext.current?.isFlipped
                NSColor.red.setFill()
                CGRect(x: 0, y: 0, width: 4, height: 2).fill()
            })
            XCTAssertEqual(seen, flipped)
            let pixels = NSBitmapImageRep(cgImage: image)
            XCTAssertEqual(pixels.colorAt(x: 1, y: 0)?.alphaComponent, flipped ? 1 : 0)
            XCTAssertEqual(pixels.colorAt(x: 1, y: 3)?.alphaComponent, flipped ? 0 : 1)
        }
        XCTAssertNil(NSGraphicsContext.current)
    }

    func testALabelPictureIsPlacedFromTheBottomLeft() throws {
        let label = LoomCoreTextBackend.Label("Hi", font: LoomFont.systemFont(ofSize: 20), color: .black), side = 60
        let picture = try XCTUnwrap(label.picture(size: CGSize(width: side, height: side), at: CGPoint(x: 6, y: 4), scale: 1)), pixels = NSBitmapImageRep(cgImage: picture)
        let inked = (0 ..< side * side).filter { (pixels.colorAt(x: $0 % side, y: $0 / side)?.alphaComponent ?? 0) > 0.5 }
        let rows = inked.map { $0 / side }, columns = inked.map { $0 % side }
        XCTAssertGreaterThanOrEqual(CGFloat(try XCTUnwrap(rows.min())), 56 - ceil(label.size.height))
        XCTAssertLessThan(try XCTUnwrap(rows.max()), 56)
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(columns.min()), 6)
        XCTAssertLessThan(CGFloat(try XCTUnwrap(columns.max())), 6 + ceil(label.size.width))
    }

    func testModalSourceKeepsTheCurrentOneForAForeignHost() {
        let view = NSView()
        LoomModalMorphContext.withSource(host: view) {
            XCTAssertTrue(LoomModalMorphContext.current?() === view)
            LoomModalMorphContext.withSource(host: nil) { XCTAssertTrue(LoomModalMorphContext.current?() === view) }
        }
    }
}

private final class TestNativePlayer: EmptyControl, LoomNativePlaybackControl {
    var playable: [Bool] = []
    func setPlayable(_ playable: Bool) { self.playable.append(playable) }
}

final class HostedPlaybackTests: VisibleWindowTestCase, LoomFrameSource {
    private var players: [String: TestPlayer] = [:]

    override func tearDown() {
        players.removeAll()
        super.tearDown()
    }

    func testVisibleAncestorReplaysInABackgroundWindow() throws {
        let player = TestPlayer(key: "preview", playbackVisibleAncestorID: "row")
        let view = openPage(document: try LoomCompiler.compile("""
        ZStack { Media("preview").frame(width: 30, height: 30) }.frame(width: 360, height: 42).id("row")
        """), frame: CGRect(x: 0, y: 0, width: 360, height: 100), layers: { _ in player })
        XCTAssertEqual(player.playable, [])
        let window = keepWindow(view, style: [.titled])
        XCTAssertFalse(window.isKeyWindow)
        view.refreshInlinePlayback()
        XCTAssertEqual(player.playable.last, true)
        let count = player.playable.count
        view.refreshInlinePlayback()
        XCTAssertGreaterThan(player.playable.count, count)
        window.contentView = nil
        XCTAssertEqual(player.playable.last, false)
    }

    func testNativePlaybackControlsPlayOnlyInTheViewportWhileScrolling() throws {
        var made: [String: TestNativePlayer] = [:]
        let view = try hostedPage(#"""
        ScrollView { VStack(spacing: 10) {
            for r in range(60) key r { Media("cell\(r)").frame(width: 30, height: 30).id("cell\(r)") }
        }.fillWidth() }.fillHeight()
        """#, configure: { $0.setFrameSize(CGSize(width: 200, height: 200)) }) { slot, _ in
            let control = TestNativePlayer()
            made[slot.image] = control
            return control
        }
        view.refreshInlinePlayback()
        XCTAssertGreaterThan(made.count, 10)
        func visible() -> Set<String> {
            Set(made.keys.filter { view.pageRect(id: $0)?.intersects(view.visibleRect) == true })
        }
        let shown = visible()
        XCTAssertFalse(shown.isEmpty)
        for (key, player) in made { XCTAssertEqual(player.playable.last ?? false, shown.contains(key), key) }
        let scroll = try XCTUnwrap(view.firstScroll())
        for _ in 0..<82 {
            view.scroll(scroll, by: 2)
            view.refreshInlinePlayback()
        }
        let current = visible()
        XCTAssertFalse(shown.subtracting(current).isEmpty)
        XCTAssertFalse(current.isEmpty)
        for key in shown.union(current) { XCTAssertEqual(made[key]?.playable.last, current.contains(key), key) }
        view.window?.contentView = nil
        view.refreshInlinePlayback()
        for key in current { XCTAssertEqual(made[key]?.playable.last, false) }
    }

    private func clippedMedia(_ source: String) throws -> LoomMacPageView {
        let view = openPage(document: try LoomCompiler.compile(source), frame: CGRect(x: 0, y: 0, width: 400, height: 2000), layers: { [unowned self] slot in
            let player = TestPlayer(key: slot.image)
            players[slot.image] = player
            return player
        })
        let clip = layerBackedView()
        clip.frame = view.frame
        keepWindow(clip)
        clip.addSubview(view)
        return view
    }

    private func show(_ view: LoomMacPageView, y: CGFloat, height: CGFloat) {
        view.updateNow()
        let area = CGRect(x: 0, y: y, width: 400, height: height)
        view.window?.setContentSize(area.size)
        view.setFrameOrigin(CGPoint(x: 0, y: area.maxY - view.frame.height))
        XCTAssertEqual(view.visibleRect, area)
        view.refreshInlinePlayback()
    }

    func testHostedPlayersFollowScaledAndOffsetContainers() throws {
        let view = try clippedMedia("""
        state shift = 0
        state zoom = 1
        state own = 0
        VStack(spacing: 0, alignment: .leading) {
            VStack(spacing: 0, alignment: .leading) {
                VStack(spacing: 0) { Media("inner").frame(width: 16, height: 16) }.frame(width: 100, height: 100)
            }.offset(y: shift).scale(zoom)
            Media("leaf").frame(width: 16, height: 16).offset(y: own)
            Spacer()
        }
        """)
        func playing(y: CGFloat, height: CGFloat) -> [String] {
            show(view, y: y, height: height)
            return players.filter { $0.value.playable.last == true }.keys.sorted()
        }
        XCTAssertEqual(playing(y: 0, height: 90), ["inner"])
        XCTAssertEqual(playing(y: 100, height: 16), ["leaf"])
        view.runtime.set("shift", .int(1000))
        XCTAssertEqual(playing(y: 0, height: 90), [])
        XCTAssertEqual(playing(y: 1000, height: 90), ["inner"])
        view.runtime.set("shift", .int(0))
        XCTAssertEqual(playing(y: 0, height: 90), ["inner"])
        view.runtime.set("own", .int(500))
        XCTAssertEqual(playing(y: 100, height: 16), [])
        XCTAssertEqual(playing(y: 600, height: 16), ["leaf"])
        XCTAssertEqual(playing(y: 20, height: 15), [])
        view.runtime.set("zoom", .int(4))
        XCTAssertEqual(playing(y: 20, height: 15), ["inner"])
    }

    func testHostedPlayersFollowRowEditsAndMovedContainers() throws {
        let view = try clippedMedia("""
        state rows = [1, 2, 3]
        state gap = 0
        state size = 16
        VStack(spacing: 0, alignment: .leading) {
            Spacer().frame(height: gap)
            VStack(spacing: 0, alignment: .leading) {
                for r in rows key r { VStack(spacing: 0) { Media("p\\(r)").frame(width: 16, height: size) }.frame(width: 16, height: 100) }
            }
            Spacer()
        }
        """)
        func playing(_ rows: [Int], y: CGFloat, height: CGFloat) -> [Int] {
            view.runtime.set("rows", .list(rows.map { .int($0) }))
            show(view, y: y, height: height)
            return rows.filter { players["p\($0)"]?.playable.last == true }
        }
        XCTAssertEqual(playing([1, 2, 3], y: 90, height: 60), [2])
        let second = try XCTUnwrap(players["p2"]?.layer)
        let frame = second.convert(second.bounds, to: view.layer)
        XCTAssertEqual(playing([1, 2, 3, 4], y: 290, height: 60), [4])
        XCTAssertEqual(playing([1, 2, 3], y: 290, height: 60), [])
        XCTAssertEqual(players["p4"]?.playable.last, false)
        XCTAssertTrue(players["p2"]?.layer === second)
        XCTAssertEqual(second.convert(second.bounds, to: view.layer), frame)
        XCTAssertEqual(playing([5, 1, 2, 3], y: 190, height: 60), [2])
        XCTAssertEqual(playing([1, 2, 3], y: 190, height: 60), [3])
        XCTAssertEqual(playing([3, 1, 2], y: 0, height: 60), [3])
        view.runtime.set("gap", .int(100))
        XCTAssertEqual(playing([3, 1, 2], y: 0, height: 60), [])
        XCTAssertEqual(playing([3, 1, 2], y: 90, height: 60), [3])
        XCTAssertEqual(playing([3, 1, 2], y: 160, height: 30), [])
        view.runtime.set("size", .int(80))
        XCTAssertEqual(playing([3, 1, 2], y: 160, height: 15), [3])
    }

    func testNativePlayersPlayWhileTheirDirectPageShowsThem() throws {
        let document = try LoomCompiler.compile("""
        state isFar = false
        VStack { Media("near").frame(width: 30, height: 30); Media("far").frame(width: 30, height: 30).offset(y: isFar ? 400 : 0) }
        """)
        var made: [String: TestNativePlayer] = [:]
        var context = LoomUIContext(theme: .light, localize: { $0 })
        context.platform.directPage = "players"
        let app = LoomApplicationPage(id: "players", document: document, context: context, initialState: [:], frame: CGRect(x: 0, y: 0, width: 100, height: 100),
                                      media: { element, _ in let player = TestNativePlayer(); made[element.image] = player; return player }, trust: .app)
        defer { app.page?.close() }
        XCTAssertNotNil(app.page)
        keepWindow(app.platformView)
        func settle() { app.platformView.updateNow(); RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05)) }
        settle()
        let near = try XCTUnwrap(made["near"]), far = try XCTUnwrap(made["far"])
        XCTAssertEqual([near.playable.last, far.playable.last], [true, true])
        app.platformView.publish("isFar", true)
        settle()
        XCTAssertEqual([near.playable.last, far.playable.last], [true, false])
        app.platformView.isHidden = true
        settle()
        XCTAssertEqual(near.playable.last, false)
        app.platformView.isHidden = false
        settle()
        XCTAssertEqual(near.playable, [true, false, true])
    }

    private final class Player: LoomHostedPlaybackLayer {
        static var live = 0
        let layer = CALayer(), playsMedia = true
        var onPlaybackEvent: ((Value) -> Void)?
        private(set) var playable: [Bool] = []
        init() { Player.live += 1 }
        deinit { Player.live -= 1 }
        func update(_ element: LoomMediaSlot, size: CGSize, scale: CGFloat, space: CGColorSpace, theme: LoomTheme) {}
        func setPlayable(_ playable: Bool) {
            self.playable.append(playable)
            guard self.playable == [true] else { return }
            for event in [LoomMediaPlaybackEvent.loaded(frames: 4), LoomMediaPlaybackEvent.reached(frame: 2), .record(["event": .string("loop"), "frame": .int(3)]),
                          LoomMediaPlaybackEvent.ended(frame: 3), LoomMediaPlaybackEvent.failed()] { onPlaybackEvent?(event) }
        }
    }

    private var rate = 30
    private let lock = NSLock()
    private var asked: Set<String> = []

    func open(_ key: String, reply: @escaping @Sendable (LoomFrameInfo?) -> Void) {
        if providesOutlines {
            if key == "outlineNew" { lock.withLock { opened = reply } }
            return
        }
        reply(key.hasPrefix("gone") ? nil : .init(width: 8, height: 8, frames: 4, rate: rate))
    }
    func frames(_ key: String, first: Int, count: Int, step: Int, width: Int, height: Int, reply: @escaping @Sendable (LoomFrameBytes?) -> Void) {
        lock.withLock { for frame in 0..<count { _ = asked.insert("\(key) \(first + frame * step)") } }
        reply(.init(rowBytes: width * 4, data: Array(repeating: 255, count: width * height * count * 4)))
    }
    func close(_ key: String) {}

    private func open(_ source: String, encoded: Bool, state: [String: Value] = [:], made: @escaping (Player) -> Void = { _ in }) throws -> LoomApplicationPage {
        hold(LoomFrames.source, self) { LoomFrames.source = $0 }
        hold(LoomFramesLayer.reducesMotion, { false }) { LoomFramesLayer.reducesMotion = $0 }
        var context = LoomUIContext(theme: .light, localize: { $0 })
        context.platform.directPage = "pictures"
        let document = try LoomCompiler.compile(source, trust: .app)
        let app = LoomApplicationPage(id: "pictures", document: encoded ? try Document(data: document.encoded()) : document, context: context, initialState: state,
                                      frame: CGRect(x: 0, y: 0, width: 200, height: 200), layers: { _ in let player = Player(); made(player); return player }, trust: .app)
        app.onFailure = { XCTFail(String(describing: $0)) }
        XCTAssertNotNil(app.page)
        addTeardownBlock { app.page?.close() }
        app.startSources()
        return app
    }

    private func settle(_ app: LoomApplicationPage, _ seconds: Double = 0.1, until done: () -> Bool = { false }) {
        let limit = Date().addingTimeInterval(seconds)
        repeat { app.platformView.updateNow(); RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01)) } while !done() && Date() < limit
    }

    private func told(_ app: LoomApplicationPage, _ name: String) -> [String] { app.value(of: name)?.asList?.compactMap(\.asString) ?? [] }

    private func pictures(in layer: CALayer?) -> [CALayer] {
        guard let layer else { return [] }
        return (layer.contentsGravity == .resizeAspect && layer.contents != nil ? [layer] : []) + (layer.sublayers ?? []).flatMap { pictures(in: $0) }
    }

    func testEveryMovingPictureStartsAndTellsItsPage() throws {
        let source = """
        state once = []
        state loops = []
        state gone = []
        state drawn = []
        func line(e) = e.event + " " + string(e.frame ?? e.frames ?? "")
        VStack {
            Media("frames:NAMEonce:once").frame(width: 8, height: 8).onChange { once = once + [line(newValue)] }
            Media("frames:NAMEloop:loop").frame(width: 8, height: 8).onChange { loops = loops + [line(newValue)] }
            Media("frames:goneNAME:once").frame(width: 8, height: 8).onChange { gone = gone + [line(newValue)] }
            Media("layer:art").frame(width: 8, height: 8).onChange { drawn = drawn + [line(newValue)] }
            Text(spans: [["text": "a", "emoji": "frames:NAMEink:loop"]]).size(12)
        }
        """
        var logs: [[[String]]] = []
        for encoded in [false, true] {
            let app = try open(source.replacingOccurrences(of: "NAME", with: encoded ? "encoded" : "compiled"), encoded: encoded)
            keepWindow(app.platformView)
            settle(app, 3) { told(app, "once").count == 2 && !told(app, "loops").isEmpty && !told(app, "gone").isEmpty && told(app, "drawn").count == 5 && lock.withLock { asked.filter { $0.contains("ink ") }.count == (encoded ? 8 : 4) } }
            XCTAssertEqual(pictures(in: app.platformView.layer).count, 3, "two pictures and the one in the text, encoded: \(encoded)")
            XCTAssertEqual(lock.withLock { asked.filter { $0.contains("ink ") }.count }, encoded ? 8 : 4, "the picture in the text plays all its frames, encoded: \(encoded)")
            logs.append(["once", "loops", "gone", "drawn"].map { told(app, $0) })
        }
        XCTAssertEqual(logs[0], [["load 4", "end 3"], ["load 4"], ["failed "], ["load 4", "frame 2", "loop 3", "end 3", "failed "]])
        XCTAssertEqual(logs[1], logs[0])
    }

    func testTheMovingPicturesOfALayerHostPlayOnlyWhileTheHostPlays() throws {
        hold(LoomFrames.source, self) { LoomFrames.source = $0 }
        hold(LoomFramesLayer.reducesMotion, { false }) { LoomFramesLayer.reducesMotion = $0 }
        let host = LoomLayerHost(document: try LoomCompiler.compile("""
        state name = "first"
        state told = []
        VStack { if name != "" { Media("frames:hosted" + name + ":once").frame(width: 8, height: 8).onChange { told = told + [newValue.event] } } }
        """, trust: .app), size: CGSize(width: 40, height: 40), trust: .app)
        func waitFor(_ count: Int) -> [String] {
            let limit = Date().addingTimeInterval(1)
            repeat { host.updateNow(); RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01)) } while (host.value(of: "told")?.asList?.count ?? 0) < count && Date() < limit
            return host.value(of: "told")?.asList?.compactMap(\.asString) ?? []
        }
        XCTAssertFalse(waitFor(2).contains("end"))
        host.playsMedia = true
        XCTAssertEqual(waitFor(2), ["load", "end"])
        host.set("name", .string("second"))
        XCTAssertEqual(waitFor(4), ["load", "end", "load", "end"])
        XCTAssertEqual(pictures(in: host.layer).count, 1)
        host.set("name", .string(""))
        host.updateNow()
        XCTAssertEqual(pictures(in: host.layer).count, 0)
    }

    func testAMovingPictureRestsWhileNobodySeesItAndGoesWithItsRow() throws {
        let source = """
        state shows = true
        state above = 0
        state taps = []
        state plays = []
        VStack(spacing: 0) {
            for row in range(above) key row { Rect().frame(width: 8, height: 8) }
            if shows {
                Media("layer:art").frame(width: 8, height: 8).onChange { taps = taps + [newValue.event] }
                Media("frames:restNAME:once").frame(width: 8, height: 8).onChange { plays = plays + [newValue.event] }
            }
        }
        """
        rate = 5
        for encoded in [false, true] {
            let before = Player.live
            weak var player: Player?
            let app = try open(source.replacingOccurrences(of: "NAME", with: encoded ? "encoded" : "compiled"), encoded: encoded) { player = $0 }
            let window = keepWindow(app.platformView), root = try XCTUnwrap(app.platformView)
            func plays(_ expected: Bool, _ why: String) {
                settle(app, 2) { player?.playable.last == expected }
                XCTAssertEqual(player?.playable.last, expected, "\(why), encoded: \(encoded)")
            }
            plays(true, "shown")
            settle(app, 2) { told(app, "plays") == ["load"] }
            root.isHidden = true
            plays(false, "hidden")
            settle(app, 1)
            XCTAssertEqual(told(app, "plays"), ["load"], "a hidden picture rests, encoded: \(encoded)")
            root.isHidden = false
            plays(true, "shown again")
            window.contentView = nil
            plays(false, "out of the window")
            window.contentView = root
            plays(true, "back in the window")
            app.set(["above": .int(3), "taps": .list([])])
            settle(app, 2) { told(app, "plays").count == 2 }
            XCTAssertEqual(told(app, "plays"), ["load", "end"], "after rows came above it, encoded: \(encoded)")
            player?.onPlaybackEvent?(.record(["event": .string("loop"), "frame": .int(3)]))
            player?.onPlaybackEvent?(LoomMediaPlaybackEvent.ended(frame: 3))
            XCTAssertEqual(told(app, "taps"), ["loop", "end"], "after rows came above it, encoded: \(encoded)")
            settle(app)
            let count = player?.playable.count
            settle(app, 0.3)
            XCTAssertEqual(player?.playable.count, count, "at rest, encoded: \(encoded)")
            XCTAssertFalse(app.platformView.hasPendingUpdate)
            let last = player?.onPlaybackEvent
            app.set(["shows": .bool(false)])
            settle(app, 2) { player == nil }
            XCTAssertNil(player, "encoded: \(encoded)")
            XCTAssertEqual(Player.live, before)
            XCTAssertTrue(pictures(in: root.layer).isEmpty)
            last?(.record(["event": .string("loop"), "frame": .int(3)]))
            app.set(["above": .int(1)])
            XCTAssertEqual(app.value(of: "above"), 1, "a late word of a picture that is gone, encoded: \(encoded)")
        }
    }

    func testAMovingPictureKeepsItsCutOnEitherPageView() throws {
        let source = """
        state rows = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]
        state chosen = 0
        ScrollView { LazyVStack(spacing: 0) {
            for row in rows key row {
                HStack {
                    if row == 2 { Media("layer:art").frame(width: 50, height: 50).LOOK }
                    Text("row \\(row)")
                }.frame(height: 60).fillWidth().background(row == chosen ? color(.accent) : color(.accent, 0)).id("row\\(row)")
            }
        }.fillWidth() }.frame(width: 200, height: 200)
        """
        for look in ["cornerRadius(25).clip()", "cornerRadius(80)", "cornerRadius(12, curve: \"continuous\").clip()", "cornerRadius(topLeading: 9, topTrailing: 9).clip()", "clip()", "opacity(1)"] {
            var cuts: [[String]] = []
            for encoded in [false, true] {
                var player: Player?
                let app = try open(source.replacingOccurrences(of: "LOOK", with: look), encoded: encoded) { player = $0 }
                keepWindow(app.platformView)
                func cut(_ step: String) throws -> String {
                    settle(app)
                    let art = try XCTUnwrap(player?.layer, step)
                    var holder = art.superlayer
                    while let layer = holder, !layer.masksToBounds, layer.superlayer != nil { holder = layer.superlayer }
                    guard let layer = holder, layer.bounds.size == CGSize(width: 50, height: 50) else { return step + " uncut" }
                    var curve = ""
                    if #available(macOS 10.15, *), layer.cornerRadius > 0 { curve = layer.cornerCurve.rawValue }
                    return "\(step) \(layer.cornerRadius) \(layer.cornerRadius > 0 ? layer.maskedCorners.rawValue : 0) \(curve) \(art.convert(art.bounds, to: layer))"
                }
                var steps = [try cut("rest")]
                app.set(["chosen": .int(2)])
                steps.append(try cut("selected"))
                XCTAssertTrue(app.platformView.reveal(id: "row4", animated: false, flash: false))
                steps.append(try cut("scrolled"))
                app.set(["rows": .list([1, 3, 4, 2, 5, 6, 7, 8, 9, 10, 11, 12].map { .int($0) })])
                steps.append(try cut("moved"))
                app.set(["chosen": .int(0)])
                steps.append(try cut("left"))
                cuts.append(steps)
            }
            XCTAssertEqual(cuts[1], cuts[0], look)
            XCTAssertEqual(cuts[0].contains { $0.hasSuffix("uncut") }, look == "opacity(1)", look)
        }
    }

    func testAMovingPictureStopsWhenItIsScrolledAway() throws {
        let source = """
        ScrollView { VStack(spacing: 0) {
            Media("layer:art").frame(width: 8, height: 8).id("art")
            Rect().frame(width: 8, height: 1200)
            Rect().frame(width: 8, height: 8).id("low")
        } }.frame(width: 200, height: 200)
        """
        for encoded in [false, true] {
            var player: Player?
            let app = try open(source, encoded: encoded) { player = $0 }
            keepWindow(app.platformView)
            for (id, plays) in [("art", true), ("low", false), ("art", true)] {
                XCTAssertTrue(app.platformView.reveal(id: id, animated: false, flash: false))
                settle(app, 1) { player?.playable.last == plays }
                XCTAssertEqual(player?.playable.last, plays, "\(id), encoded: \(encoded)")
            }
        }
    }

    private var pending: [String: (LoomPixelImage?) -> Void] = [:]
    private var opened: (@Sendable (LoomFrameInfo?) -> Void)?
    private var colors: [LoomColor] = []
    var providesOutlines = false
    func outline(_ key: String, size: CGSize, color: LoomColor, reply: @escaping (LoomPixelImage?) -> Void) -> LoomImageRequest? {
        colors.append(color)
        pending[key] = reply
        return LoomImageRequest(cancel: {})
    }

    func testVisibleUntilFirstPictureAndNeverOnAHit() throws {
        providesOutlines = true
        hold(LoomFrames.source, self) { LoomFrames.source = $0 }
        hold(LoomFramesLayer.reducesMotion, { false }) { LoomFramesLayer.reducesMotion = $0 }
        let size = CGSize(width: 24, height: 24)
        let image = try XCTUnwrap(LoomBitmap.image([0, 0, 0, 255], width: 1, height: 1, bytesPerRow: 4, space: LoomRasterSpace.sRGB))
        func show(_ key: String, _ previous: LoomFramesLayer? = nil, _ ink: LoomColor = LoomTheme.rgb(0)) throws -> LoomFramesLayer {
            try XCTUnwrap(LoomFramesLayer.inline("frames:\(key):still:keep", after: previous, size: size, scale: 1, tint: ink) as? LoomFramesLayer)
        }
        let player = try show("outlineOld"), layer = player.layer
        XCTAssertTrue(pending.isEmpty)
        player.setPlayable(true)
        let stale = try XCTUnwrap(pending["outlineOld"])
        stale(image)
        XCTAssertTrue((layer.contents as AnyObject?) === image)
        XCTAssertEqual(layer.animationKeys(), ["loom.outline"])
        player.setPlayable(false)
        stale(image)
        XCTAssertNil(layer.contents)
        XCTAssertNil(layer.animation(forKey: "loom.outline"))
        player.setPlayable(true)
        let blank = try XCTUnwrap(pending["outlineOld"])
        blank(nil)
        XCTAssertEqual(layer.cornerRadius, 4)
        XCTAssertNotNil(layer.backgroundColor)
        _ = try show("outlineNew", player)
        XCTAssertNil(layer.backgroundColor)
        stale(image)
        XCTAssertNil(layer.contents)
        let first = try XCTUnwrap(pending["outlineNew"])
        LoomFramesLayer.reducesMotion = { true }
        let white = LoomTheme.rgb(0xffffff)
        _ = try show("outlineNew", player, white)
        XCTAssertEqual(colors.last, white)
        first(image)
        XCTAssertNil(layer.contents)
        let latest = try XCTUnwrap(pending["outlineNew"])
        latest(image)
        XCTAssertEqual(layer.opacity, 0.2)
        XCTAssertTrue(layer.animationKeys()?.isEmpty ?? true)
        layer.speed = 0
        CATransaction.begin()
        defer { CATransaction.commit() }
        let deadline = Date().addingTimeInterval(2)
        while lock.withLock({ opened == nil }), Date() < deadline { awaitMain(after: 0.01) }
        try XCTUnwrap(lock.withLock { opened })(.init(width: 24, height: 24, frames: 1, rate: 30))
        let limit = Date().addingTimeInterval(2)
        while layer.opacity != 1 && Date() < limit { RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01)) }
        latest(image)
        XCTAssertEqual(layer.opacity, 1)
        XCTAssertEqual((try XCTUnwrap(layer.contents) as! CGImage).width, 24)
        XCTAssertEqual(layer.animation(forKey: kCATransition)?.duration, 0.2)
        let requests = colors.count
        let hit = try show("outlineNew")
        hit.setPlayable(true)
        XCTAssertNotNil(hit.layer.contents)
        XCTAssertEqual(colors.count, requests)
    }
    func testLoadingGridDoesNotUpdateThePage() throws {
        providesOutlines = true
        hold(LoomFrames.source, self) { LoomFrames.source = $0 }
        hold(LoomFramesLayer.reducesMotion, { true }) { LoomFramesLayer.reducesMotion = $0 }
        let document = try LoomCompiler.compile("""
        state rows = []
        VStack(spacing: 8) {
            HStack(spacing: 12) {
                for r in [1, 2, 3, 4, 5] key r { Media("frames:pack\\(r):loop").frame(width: 56, height: 56) }
            }
            ScrollView {
                LazyGrid(columns: 10, spacing: 4, rowSpacing: 4) {
                    for r in rows key r { Media("frames:tile\\(r):loop:tint").frame(width: 24, height: 24) }
                }
            }.fillHeight()
        }.padding(12).background(.background)
        """, trust: .app)
        let view = openPage(document: document, initialState: ["rows": .list((0..<300).map { .int($0) })],
                            frame: CGRect(x: 0, y: 0, width: 360, height: 264), trust: .app, rendersInitially: false)
        keepWindow(view)
        view.updateNow()
        let scroller = try XCTUnwrap(view.firstScroll())
        let paths = ["M12 22 L3 13 C-3 5 6 -1 12 6 C18 -1 27 5 21 13 Z",
                     "M12 1 L15 8 L23 9 L17 15 L19 23 L12 19 L5 23 L7 15 L1 9 L9 8 Z",
                     "M2 20 L2 3 L8 7 Q12 5 16 7 L22 3 L22 16 Q22 24 2 20 Z",
                     "M14 0 L2 14 L10 14 L8 24 L22 9 L14 9 Z"]
        var seen = Set<String>()
        for step in 0...32 {
            if step == 1 { view.replaceTheme(.dark); view.updateNow() }
            if step > 1 { view.scroll(scroller, by: 28) }
            view.refreshInlinePlayback()
            let counts = [view.renderPasses, view.text.layouts]
            let ink = view.theme.color(nil, default: "text")
            let batch = pending
            pending.removeAll()
            if step < 2 {
                XCTAssertFalse(batch.isEmpty)
                XCTAssertEqual(colors.last, ink)
            }
            for (name, deliver) in batch {
                if name.hasPrefix("tile") { seen.insert(name) }
                let index = Int(name.dropFirst(4)) ?? 0
                if index % 5 == 0 { deliver(nil); continue }
                var shape = LoomPictureDrawing(size: CGSize(width: 56, height: 56), scale: 2)
                shape.clip(to: shape.bounds, path: paths[index % 5 - 1], box: CGSize(width: 24, height: 24))
                shape.fill(shape.bounds, ink)
                deliver(try XCTUnwrap(shape.image()))
            }
            XCTAssertEqual([view.renderPasses, view.text.layouts], counts)
        }
        XCTAssertEqual(seen.count, 300)
    }
}
