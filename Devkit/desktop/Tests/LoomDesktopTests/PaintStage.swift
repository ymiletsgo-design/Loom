@_spi(PixelProof) @testable import LoomRenderer
import LoomCompiler
@testable import LoomCore
import XCTest

class PaintStage {
    let screen: Screen
    let session: LoomLayoutSession
    let painter: Painter
    var size: CGSize
    var time = 0.0
    var paper: Ink?
    var before: ((Double) -> Void)?

    var hasTransitions: Bool? { screen.hostedPage.map { $0.observe([.string("transitioning")])?.firstFlag == true } }

    init(_ source: String, _ size: CGSize = CGSize(width: 200, height: 160), theme: String = "Day", paper: Ink? = nil, trust: LoomTrust? = nil, follows: Bool = false, visibleRowsOnly: Bool? = nil) throws {
        let palette = Palette(isDark: theme == "Night")
        let document = try trust.map { try LoomCompiler.compile(source, trust: $0) } ?? LoomCompiler.compile(source)
        screen = try Screen(document: document, title: "", size: size, state: [:], palette: palette, trust: trust ?? .app)
        screen.clock.useRecordedTime()
        session = screen.session
        painter = screen.painter
        (self.size, self.paper) = (size, paper)
        if paper == nil { painter.isActive = { true } }
        session.hostRules.buildsRowsAheadLater = visibleRowsOnly ?? follows
    }

    func set(_ slot: String, _ value: Value) { session.runtime.set(slot, value) }

    @discardableResult
    func frame(_ time: Double, _ changes: [String: Value] = [:]) -> Double? {
        for (name, value) in changes { session.runtime.set(name, value) }
        before?(time)
        screen.background = paper ?? painter.palette.ink(.token("background"), "background")
        screen.frame(size, scale: Double(painter.scale), time: time)
        return screen.hostedPage?.nextWake(includingParts: true)
    }

    @discardableResult
    func draw(after seconds: Double = 1.0 / 60, _ changes: [String: Value] = [:]) -> Double? {
        time += seconds
        return frame(time, changes)
    }

    func find(_ id: String) -> Element? {
        func find(_ e: Element) -> Element? { e.style.id == id ? e : e.children.lazy.compactMap(find).first }
        return find(session.runtime.root)
    }

    func shot(_ times: Double...) throws -> Data {
        var times = times.isEmpty ? [0] : times
        return try paintedData(size) { _ in
            times.forEach { self.frame($0) }
            times.removeFirst(times.count - 1)
        }
    }
}
