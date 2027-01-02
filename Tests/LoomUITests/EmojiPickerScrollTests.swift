import AppKit
import XCTest
@testable import LoomCompiler
@testable import LoomCore
@_spi(LoomTools) @testable import LoomUI

private final class GridPlayer: LoomHostedLayer {
    let layer = CALayer()
    let key: String
    var playable: [Bool] = []

    init(key: String) { self.key = key }

    func update(_ element: LoomMediaSlot, size: CGSize, scale: CGFloat, space: CGColorSpace, theme: LoomTheme) {}
    var playsMedia: Bool { true }
    func setPlayable(_ playable: Bool) { self.playable.append(playable) }
}

final class EmojiPickerScrollTests: LoomUITestCase {
    private var made: [String: GridPlayer] = [:]

    override func tearDown() {
        made = [:]
        super.tearDown()
    }

    private func host(_ source: String, size: CGSize = CGSize(width: 360, height: 480), items: [Value], players: Bool = false) throws -> (LoomMacPageView, [String: GridPlayer]) {
        let document = try Document(data: LoomCompiler.compile(source).encoded())
        let view = openPage(document: document, frame: NSRect(origin: .zero, size: size), rendersInitially: false)
        made = [:]
        if players {
            view.hostedLayers = { [weak self] element in
                let player = GridPlayer(key: element.image)
                self?.made[element.image] = player
                return player
            }
        }
        keepWindow(view)
        set(view, "items", .list(items))
        view.refreshInlinePlayback()
        return (view, made)
    }

    private func cells(_ count: Int, headersEvery: Int = 0, animated: Bool = false) -> [Value] {
        (0..<count).map { id in
            let header = headersEvery > 0 && id % headersEvery == 0
            return .record([
                "id": .int(id),
                "header": .bool(header),
                "title": .string(header ? "S\(id / max(headersEvery, 1))" : "c\(id)"),
                "animated": .bool(animated && !header),
                "hue": .int(id),
            ])
        }
    }

    private let grid = """
    state items = []
    ScrollView {
        LazyGrid(columns: 4, spacing: 4, cellHeight: 44) {
            for it in items key it.id {
                if it.header { Text(it.title).font(size: 12).fillWidth().background(.background).section().sticky().id("h\\(it.id)") }
                else if it.animated { Media("emoji:\\(it.hue)").frame(width: 34, height: 34).id("c\\(it.id)") }
                else { Text(it.title).font(size: 22).fillWidth().fillHeight().id("c\\(it.id)") }
            }
        }.padding(h: 8)
    }.grow()
    """

    private func visibleLayers(_ view: LoomMacPageView) -> [String] {
        var out: [String] = []
        func visit(_ layer: CALayer, _ depth: Int) {
            guard layer.convert(layer.bounds, to: view.renderer.root).intersects(view.renderer.root.bounds) else { return }
            out.append("\(depth) \(type(of: layer)) \(layer.frame) \(layer.isHidden) \(layer.zPosition)")
            for child in layer.sublayers ?? [] { visit(child, depth + 1) }
        }
        visit(view.renderer.root, 0)
        return out
    }

    @MainActor func testCoveredGridScrollMovesTheLayerWithoutWalkingUnchangedCells() throws {
        let (view, _) = try host(grid, items: cells(400, headersEvery: 40))
        let scroll = try XCTUnwrap(view.firstScroll())
        view.scroll(scroll, by: 79)
        view.scroll(scroll, by: 1)
        let renders = view.renderPasses
        let cells = (1...24).map { view.attachmentLayer(id: "c\($0)") }
        view.scroll(scroll, by: 2)
        XCTAssertEqual(view.renderPasses, renders)
        XCTAssertTrue(zip(cells, (1...24)).allSatisfy { $0 === view.attachmentLayer(id: "c\($1)") })
        XCTAssertEqual(scroll.scrollOffset.y, 82, accuracy: 0.5)
        XCTAssertEqual(try XCTUnwrap(view.pageRect(id: "h0")).minY, scroll.frame.minY, accuracy: 0.5)
    }

    @MainActor func testCellsEnteringAndLeavingTheViewportGainAndLoseLayers() throws {
        let (view, _) = try host(grid, items: cells(300))
        let scroll = try XCTUnwrap(view.firstScroll())
        let firstVisible = try XCTUnwrap(view.attachmentLayer(id: "c1"))
        XCTAssertNotNil(firstVisible.superlayer)
        view.scroll(scroll, by: 2_400)
        view.updateNow()
        XCTAssertNil(view.attachmentLayer(id: "c1"))
        let later = view.elements(where: { $0.style.id.hasPrefix("c") }).compactMap { Int($0.style.id.dropFirst()) }.max() ?? 0
        XCTAssertGreaterThan(later, 40)
        XCTAssertNotNil(view.attachmentLayer(id: "c\(later)"))
        view.scroll(scroll, by: -2_400)
        view.updateNow()
        XCTAssertNotNil(view.attachmentLayer(id: "c1"))
    }

    @MainActor func testAnimatedCellsStartAndStopAtTheViewportEdges() throws {
        let assumed = LoomFrameClock.assumeVisible
        LoomFrameClock.assumeVisible = true
        defer { LoomFrameClock.assumeVisible = assumed }
        let (view, players) = try host(grid, items: cells(200, animated: true), players: true)
        XCTAssertFalse(players.isEmpty)
        let scroll = try XCTUnwrap(view.firstScroll())
        func playing(_ key: String) -> Bool { made[key]?.playable.last == true }
        let initiallyVisible = players.keys.filter { key in
            guard let element = view.element(id: "c\(key.dropFirst(6))") else { return false }
            return view.rect(of: element).intersects(view.visibleRect)
        }
        XCTAssertFalse(initiallyVisible.isEmpty)
        for key in initiallyVisible { XCTAssertTrue(playing(key), key) }
        view.scroll(scroll, by: 3)
        view.scroll(scroll, by: 900)
        view.refreshInlinePlayback()
        for key in initiallyVisible {
            if let element = view.element(id: "c\(key.dropFirst(6))"), view.rect(of: element).intersects(view.visibleRect) {
                XCTAssertTrue(playing(key), key)
            } else {
                XCTAssertFalse(playing(key), key)
            }
        }
        let nowVisible = made.keys.filter { key in
            guard let element = view.element(id: "c\(key.dropFirst(6))") else { return false }
            return view.rect(of: element).intersects(view.visibleRect)
        }
        XCTAssertFalse(nowVisible.isEmpty)
        for key in nowVisible { XCTAssertTrue(playing(key), key) }
    }

    @MainActor func testInsertRemoveResizeAndNestedScrollKeepPlaybackAndPins() throws {
        let assumed = LoomFrameClock.assumeVisible
        LoomFrameClock.assumeVisible = true
        defer { LoomFrameClock.assumeVisible = assumed }
        let source = """
        state items = []
        VStack(spacing: 0) {
            ScrollView(.horizontal) {
                HStack(spacing: 4) { for i in range(8) key i { Text("t\\(i)").frame(width: 28, height: 28) } }
            }.frame(height: 36)
            ScrollView {
                LazyGrid(columns: 3, spacing: 4, cellHeight: 40) {
                    for it in items key it.id {
                        if it.header { Text(it.title).fillWidth().sticky().id("h\\(it.id)") }
                        else { Media("emoji:\\(it.hue)").frame(width: 30, height: 30).id("c\\(it.id)") }
                    }
                }
            }.grow().id("grid")
        }
        """
        var items = cells(180, headersEvery: 24, animated: true)
        let (view, players) = try host(source, items: items, players: true)
        let scroll = try XCTUnwrap(view.element(id: "grid"))
        view.scroll(scroll, by: 120)
        items.insert(.record(["id": .int(999), "header": .bool(false), "title": .string("n"), "animated": .bool(true), "hue": .int(3)]), at: 2)
        set(view, "items", .list(items))
        view.refreshInlinePlayback()
        XCTAssertNotNil(view.element(id: "c999"))
        items.remove(at: 2)
        set(view, "items", .list(items))
        try XCTUnwrap(view.window).setContentSize(NSSize(width: 300, height: 420))
        view.layoutSubtreeIfNeeded()
        view.updateNow()
        view.scroll(scroll, by: 16)
        view.refreshInlinePlayback()
        XCTAssertEqual(try XCTUnwrap(view.pageRect(id: "h0")).minY, scroll.frame.minY, accuracy: 0.5)
        let visiblePlayers = players.filter { key, _ in
            guard let element = view.element(id: "c\(key.dropFirst(6))") else { return false }
            return view.rect(of: element).intersects(view.visibleRect)
        }
        XCTAssertFalse(visiblePlayers.isEmpty)
        for (key, player) in visiblePlayers { XCTAssertEqual(player.playable.last, true, key) }
    }
}
