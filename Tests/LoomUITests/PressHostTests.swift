import AppKit
import CLoomMacDisplay
import XCTest
@testable import LoomCompiler
@testable import LoomCore
@testable import LoomUI

final class PressHostTests: LoomUITestCase {
    func testWindowMovingBackToItsOriginalPositionCancelsTheTap() throws {
        let view = shown(try openPage("""
        state taps = 0
        ZStack(alignment: .topLeading) { Rect().frame(width: 80, height: 60).margin(leading: 100, top: 50).onTap { taps += 1 } }
        """, width: 400, height: 300, encoded: true))
        XCTAssertEqual(view.dragThreshold, 3)
        let window = try XCTUnwrap(view.window)
        let origin = window.frame.origin
        let start = CGPoint(x: 130, y: 70)
        view.mouseDown(with: event(view, .leftMouseDown, start))
        window.setFrameOrigin(CGPoint(x: origin.x + 50, y: origin.y))
        NotificationCenter.default.post(name: NSWindow.didMoveNotification, object: window)
        window.setFrameOrigin(origin)
        view.mouseUp(with: event(view, .leftMouseUp, start))
        XCTAssertEqual(integer(view, "taps"), 0)
    }
}

final class ToggleLensTests: VisibleWindowTestCase {
    private func makeView(_ body: String = "Toggle(value: on).onTap { on = !on }") throws -> (LoomMacPageView, Element, MountedSwitch) {
        try switchPage("state on = false\nVStack { \(body) }")
    }

    private func mouse(_ type: NSEvent.EventType, at e: Element, dx: CGFloat = 0, in view: LoomMacPageView) -> NSEvent {
        let r = view.rect(of: e)
        let p = view.convert(NSPoint(x: r.midX + dx, y: r.midY), to: nil)
        return NSEvent.mouseEvent(with: type, location: p, modifierFlags: [], timestamp: 0, windowNumber: view.window!.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
    }

    private func click(_ toggle: Element, in view: LoomMacPageView) {
        view.mouseDown(with: mouse(.leftMouseDown, at: toggle, in: view))
        view.mouseUp(with: mouse(.leftMouseUp, at: toggle, in: view))
    }

    private func pressSpace(in view: LoomMacPageView) throws {
        view.window?.makeFirstResponder(view)
        let toggle = try XCTUnwrap(view.elements(where: { $0.kind == .toggle }).first)
        if try XCTUnwrap(view.session.handle?.observe([.string("keyboardFocus")])).isAtEnd { XCTAssertTrue(view.automationKey("tab")) }
        var focus = try XCTUnwrap(view.session.handle?.observe([.string("keyboardFocus")]))
        _ = try XCTUnwrap(focus.integer(8))
        XCTAssertEqual(focus.count(), Int(toggle.node))
        fieldKey(49, view, " ")
    }

    private func show(_ view: LoomMacPageView, at time: Double) {
        if view.display.advance(to: time) { view.needsLayout = true }
        view.updateNow()
    }

    private func assertOver(_ lens: CGRect?, _ knob: CGRect?, _ note: String = "", line: UInt = #line) {
        guard let lens, let knob else { return XCTFail("no lens or no knob \(note)", line: line) }
        XCTAssertEqual(lens.minX, knob.minX, accuracy: 1e-6, note, line: line)
        XCTAssertEqual(lens.minY, knob.minY, accuracy: 1e-6, note, line: line)
        XCTAssertEqual(lens.width, knob.width, accuracy: 1e-6, note, line: line)
        XCTAssertEqual(lens.height, knob.height, accuracy: 1e-6, note, line: line)
    }

    func testPressShowsTheGlassLensOverTheLiftedThumbAndReleaseDropsIt() throws {
        for lens in [true, false] {
            hold(LoomControlLens.enabled, { lens }) { LoomControlLens.enabled = $0 }
            let glassy = lens && LoomLensLayers.available
            let (view, toggle, shown) = try makeView()
            show(view, at: Date().timeIntervalSince1970)
            let rest = try XCTUnwrap(shown.knobFrame)
            XCTAssertEqual(rest.size, CGSize(width: 26 * shown.unit, height: 16 * shown.unit))
            XCTAssertNil(shown.lens)
            view.mouseDown(with: mouse(.leftMouseDown, at: toggle, in: view))
            let start = Date().timeIntervalSince1970
            let lifted = try XCTUnwrap(shown.knobFrame)
            XCTAssertEqual(lifted.size, CGSize(width: 40 * shown.unit, height: 24 * shown.unit))
            XCTAssertEqual(lifted.midY, rest.midY)
            XCTAssertEqual(shown.knob?.cornerRadius, lifted.height / 2)
            XCTAssertEqual(shown.knob?.opacity, 1)
            XCTAssertEqual(shown.lens != nil, glassy)
            show(view, at: start + 0.1)
            if !lens { XCTAssertNil(shown.lens) }
            XCTAssertEqual(Double(try XCTUnwrap(shown.knob).opacity), glassy ? 0.5 : 1, accuracy: 0.01)
            show(view, at: start + 0.2)
            if !lens { XCTAssertNil(shown.lens) }
            XCTAssertEqual(shown.knob?.opacity, glassy ? 0 : 1)
            XCTAssertNil(shown.knob?.animation(forKey: "opacity"))
            if !lens {
                XCTAssertTrue(shown.isLifted)
                show(view, at: start + 1)
                XCTAssertNil(shown.lens)
                XCTAssertEqual(shown.knob?.opacity, 1)
                XCTAssertEqual(view.mountedLensCount, 0)
            }
            show(view, at: start + 2)
            XCTAssertEqual(shown.knob?.opacity, glassy ? 0 : 1)
            if glassy {
                let glass = try XCTUnwrap(shown.glass)
                XCTAssertTrue(glass.root.superlayer === shown.lens)
                XCTAssertEqual(try XCTUnwrap(glass.surface?.backdrop.opacity), 1, accuracy: 1e-3)
                XCTAssertNotNil(glass.surface)
                assertOver(shown.lensFrame, lifted)
            } else {
                XCTAssertNil(shown.lens)
            }
            view.mouseUp(with: mouse(.leftMouseUp, at: toggle, in: view))
            let released = Date().timeIntervalSince1970
            view.updateNow()
            XCTAssertEqual(view.runtime.value(of: "on"), .bool(true))
            XCTAssertTrue(shown.isOn)
            XCTAssertEqual(try XCTUnwrap(shown.knobFrame).size, rest.size)
            XCTAssertEqual(shown.knob?.opacity, glassy ? 0 : 1)
            XCTAssertEqual(shown.lens != nil, glassy)
            show(view, at: released + 0.1)
            XCTAssertEqual(Double(try XCTUnwrap(shown.knob).opacity), glassy ? 0.5 : 1, accuracy: 0.01)
            show(view, at: released + 0.2)
            XCTAssertEqual(shown.knob?.opacity, 1)
            show(view, at: start + 5)
            XCTAssertEqual(shown.knob?.opacity, 1)
            XCTAssertNil(shown.lens, "lens \(lens)")
            XCTAssertEqual(view.mountedLensCount, 0)
        }
    }

    func testDragMovesTheLensWithTheThumb() throws {
        for lens in [true, false] {
            hold(LoomControlLens.enabled, { lens }) { LoomControlLens.enabled = $0 }
            let glassy = lens && LoomLensLayers.available
            let (view, toggle, shown) = try makeView()
            let start = Date().timeIntervalSince1970
            show(view, at: start)
            let rest = try XCTUnwrap(shown.knobFrame)
            view.mouseDown(with: mouse(.leftMouseDown, at: toggle, in: view))
            show(view, at: start + 1)
            let held = try XCTUnwrap(shown.knobFrame)
            if glassy { assertOver(shown.lensFrame, held, "held") }
            let offset = 18 * shown.unit / (6 + 3 * shown.unit)
            view.mouseDragged(with: mouse(.leftMouseDragged, at: toggle, dx: 6, in: view))
            show(view, at: start + 1.1)
            let dragged = try XCTUnwrap(shown.knobFrame)
            XCTAssertEqual(dragged.midX - held.midX, offset, accuracy: 1e-6)
            XCTAssertEqual(dragged.size, held.size)
            if glassy {
                assertOver(shown.lensFrame, dragged, "dragged")
                view.mouseDragged(with: mouse(.leftMouseDragged, at: toggle, dx: 3, in: view))
                show(view, at: start + 1.2)
                let back = try XCTUnwrap(shown.knobFrame)
                XCTAssertNotEqual(back.midX, dragged.midX)
                assertOver(shown.lensFrame, back, "dragged back")
                XCTAssertEqual(shown.knob?.opacity, 0)
            } else {
                XCTAssertNil(shown.lens)
            }
            view.mouseUp(with: mouse(.leftMouseUp, at: toggle, dx: 6, in: view))
            XCTAssertEqual(shown.knobFrame, rest)
            show(view, at: start + 4)
            XCTAssertEqual(shown.knobFrame, rest)
            XCTAssertEqual(shown.knob?.opacity, 1)
            XCTAssertNil(shown.lens, "lens \(lens)")
        }
    }

    func testResigningKeyOrActiveCancelsAPress() throws {
        hold(LoomControlLens.enabled, { true }) { LoomControlLens.enabled = $0 }
        for name in [NSWindow.didResignKeyNotification, NSApplication.didResignActiveNotification] {
            let (view, toggle, shown) = try makeView()
            view.mouseDown(with: mouse(.leftMouseDown, at: toggle, in: view))
            view.mouseDragged(with: mouse(.leftMouseDragged, at: toggle, dx: 12, in: view))
            XCTAssertTrue(shown.isLifted)
            XCTAssertTrue(shown.isOn)
            NotificationCenter.default.post(name: name, object: name == NSWindow.didResignKeyNotification ? view.window : nil)
            XCTAssertFalse(shown.isLifted, name.rawValue)
            XCTAssertFalse(shown.isOn, name.rawValue)
            XCTAssertNil(shown.lens, name.rawValue)
            XCTAssertEqual(shown.knob?.opacity, 1)
            view.mouseUp(with: mouse(.leftMouseUp, at: toggle, dx: 12, in: view))
            view.updateNow()
            XCTAssertEqual(view.runtime.value(of: "on"), .bool(false), name.rawValue)
        }
    }

    private func switchPage(_ source: String) throws -> (LoomMacPageView, Element, MountedSwitch) {
        let view = try openPage(source, width: 200, height: 100, encoded: true)
        shown(view)
        let toggle = try XCTUnwrap(view.elements(where: { $0.kind == .toggle }, limit: 1).first)
        XCTAssertEqual(view.isLive, true)
        let mounted = MountedSwitch(view: view, toggle: toggle)
        XCTAssertNotNil(mounted.knob)
        XCTAssertNotNil(mounted.track)
        return (view, toggle, mounted)
    }

    func testADisabledViewRunsItsTapAndKeepsItsSwitch() throws {
        for source in [
            "Toggle(value: false).disabled(true).onTap { taps += 1 }",
            "HStack { Toggle(value: false) }.disabled(true).onTap { taps += 1 }",
        ] {
            let (view, toggle, shown) = try switchPage("state taps = 0\nVStack { \(source) }")
            view.mouseDown(with: mouse(.leftMouseDown, at: toggle, in: view))
            view.mouseUp(with: mouse(.leftMouseUp, at: toggle, in: view))
            let row = try XCTUnwrap(toggle.parent)
            view.tap(toggle.style.disabled ? toggle : row)
            view.updateNow()
            XCTAssertEqual(view.runtime.value(of: "taps"), .int(2), source)
            XCTAssertFalse(shown.isOn, source)
        }
    }

    func testFlippingASwitchBackBeforeTheHostAnswersAsksForTheShownSide() throws {
        let source = "state on = false\nstate asked = []\nVStack { Toggle(value: on).onChange { asked = asked + [newValue] } }"
        let (view, toggle, shown) = try switchPage(source)
        click(toggle, in: view)
        XCTAssertTrue(shown.isOn)
        try pressSpace(in: view)
        view.updateNow()
        XCTAssertFalse(shown.isOn)
        XCTAssertEqual(view.runtime.value(of: "asked"), .list([.bool(true), .bool(false)]))
    }

    func testKeyboardAndVoiceOverPressMoveTheSwitchLikeAClick() throws {
        for controlled in [false, true] {
            let (view, _, shown) = try switchPage("state on = false\nstate asks = 0\nVStack { Toggle(value: on).controlled(\(controlled)).onTap { asks = asks + 1 } }")
            try pressSpace(in: view)
            XCTAssertEqual(view.runtime.value(of: "asks"), .int(1))
            XCTAssertEqual(shown.isOn, !controlled, "controlled \(controlled)")
            let (spoken, _, pressed) = try switchPage("state on = false\nstate asks = 0\nVStack { Toggle(value: on).controlled(\(controlled)).onTap { asks = asks + 1 } }")
            let item = try XCTUnwrap(spoken.accessibilityChildren()?.compactMap { $0 as? LoomAccessibilityElement }.first { $0.accessibilityRole() == .checkBox })
            XCTAssertTrue(item.accessibilityPerformPress())
            XCTAssertEqual(spoken.runtime.value(of: "asks"), .int(1))
            XCTAssertEqual(pressed.isOn, !controlled, "controlled \(controlled)")
        }
    }

    func testReuseClearsTheLens() throws {
        hold(LoomControlLens.enabled, { true }) { LoomControlLens.enabled = $0 }
        let (view, toggle, shown) = try switchPage("state on = false\nstate round = 0\nVStack { for i in [round] key i { Toggle(value: on).onTap { on = !on } } }")
        let start = Date().timeIntervalSince1970
        show(view, at: start)
        let rest = try XCTUnwrap(shown.knobFrame)
        view.mouseDown(with: mouse(.leftMouseDown, at: toggle, in: view))
        XCTAssertTrue(shown.isLifted)
        show(view, at: start + 1)
        if LoomLensLayers.available {
            assertOver(shown.lensFrame, shown.knobFrame)
            XCTAssertEqual(shown.knob?.opacity, 0)
            XCTAssertEqual(view.mountedLensCount, 1)
        }
        view.runtime.set("round", .int(1))
        view.updateNow()
        let next = try XCTUnwrap(view.elements(where: { $0.kind == .toggle }, limit: 1).first)
        let reused = MountedSwitch(view: view, toggle: next)
        XCTAssertEqual(reused.knobFrame, rest)
        XCTAssertNil(reused.lens)
        XCTAssertEqual(reused.knob?.opacity, 1)
        XCTAssertEqual(view.mountedLensCount, 0)
        view.mouseUp(with: mouse(.leftMouseUp, at: next, in: view))
        XCTAssertEqual(reused.knobFrame, rest)
        show(view, at: start + 2)
        XCTAssertNil(reused.lens)
        XCTAssertEqual(reused.knob?.opacity, 1)
    }
}

struct MountedSwitch {
    let view: LoomMacPageView
    let toggle: Element

    var layers: [CALayer] {
        view.updateNow()
        CATransaction.flush()
        guard let root = view.layer else { return [] }
        let area = view.rect(of: toggle).insetBy(dx: -12, dy: -12)
        var found: [CALayer] = []
        func visit(_ layer: CALayer) {
            let frame = root.convert(layer.bounds, from: layer)
            if layer !== root, !frame.isEmpty, area.contains(frame) { found.append(layer) }
            if !(LoomMacKeptPaint(layer) is LoomLensLayers) { layer.sublayers?.forEach(visit) }
        }
        visit(root)
        return found
    }

    private var parts: [CALayer] { layers.filter { $0.backgroundColor != nil && $0.cornerRadius > 0 } }
    private func frame(_ layer: CALayer?) -> CGRect? { layer.flatMap { view.layer?.convert($0.bounds, from: $0) } }

    var knob: CALayer? { parts.last { $0.shadowOpacity > 0 } }
    var track: CALayer? { parts.first { $0.shadowOpacity == 0 } }
    var lens: CALayer? { layers.first { LoomMacKeptPaint($0) is LoomLensLayers } }
    var glass: LoomLensLayers? { lens.flatMap { LoomMacKeptPaint($0) as? LoomLensLayers } }
    var lensFrame: CGRect? {
        frame(glass?.surface?.surface)
    }
    var knobFrame: CGRect? { frame(knob) }
    var trackFrame: CGRect? { frame(track) }
    var unit: CGFloat {
        let size = view.rect(of: toggle).size
        return min(size.width / 44, size.height / 24)
    }
    var isLifted: Bool { (knobFrame?.width ?? 0) > 26 * unit + 0.5 }
    var isOn: Bool {
        guard let knob = knobFrame, let track = trackFrame else { return false }
        return view.userInterfaceLayoutDirection == .rightToLeft ? knob.midX < track.midX : knob.midX > track.midX
    }
}
