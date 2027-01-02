import AppKit
import XCTest
@testable import LoomCompiler
@testable import LoomCore
@testable import LoomUI

final class LoomLayerHostPlaneTests: XCTestCase {
    func testALoopingEmitterKeepsItsLoadingMask() throws {
        let doc = try document("""
        ZStack {
            Particles(image: "star", birthRate: 6, lifetime: 1.5).frame(width: 20, height: 20)
            Rect().fill(.accent).frame(width: 16, height: 16).mask { Image("peer:mask").frame(width: 16, height: 16) }
        }
        """)
        let images = FakeImageSource()
        let host = LoomLayerHost(document: doc, size: CGSize(width: 20, height: 20), images: images, trust: .app)
        host.playsMedia = true
        XCTAssertEqual(images.loads.map(\.name), ["peer:mask"])
    }

    private let planes = """
    state front = []
    state back = []
    state hits = 0
    on takes(plane, x, y) { takes = plane == "front" && x >= 30 && x < 50 && y >= 40 && y < 60 }
    on touch(plane, x, y, phase, t) { hits = hits + 1; last = [plane, x, y, phase] }
    state takes = false
    state last = nil
    ZStack(alignment: .topLeading) {
        for id in back key id {
            Media(id).frame(width: 20, height: 20).offset(x: 30, y: 40).id("sprite:" + id)
        }
        ZStack(alignment: .topLeading) {
            for id in front key id {
                Media(id).frame(width: 20, height: 20).offset(x: 30, y: 40).id("sprite:" + id)
            }
        }.fillWidth().fillHeight().aboveNatives()
    }.fillWidth().fillHeight()
    """

    func testAboveNativesDrawsInPlaceUntilTheOwnerTakesTheForeground() throws {
        let host = LoomLayerHost(document: try document(planes), initialState: ["front": .list([.string("a")])], size: CGSize(width: 100, height: 100), scale: 2)
        let inPlace = try XCTUnwrap(host.element(id: "sprite:a")?.renderObject as? CALayer)
        XCTAssertTrue(inPlace.isDescendant(of: host.layer))
        let foreground = host.foreground
        host.updateNow()
        let raised = try XCTUnwrap(host.element(id: "sprite:a")?.renderObject as? CALayer)
        XCTAssertTrue(raised.isDescendant(of: foreground))
        XCTAssertFalse(raised.isDescendant(of: host.layer))
        XCTAssertEqual(foreground.convert(raised.bounds, from: raised).origin, CGPoint(x: 30, y: 40))
        XCTAssertTrue((foreground.sublayers ?? []).allSatisfy { !$0.masksToBounds }, "a foreground subtree without a clip() ancestor draws past the host's bounds as it would in place")
    }

    func testSlotsPlaceBothPlanesInOneCoordinateSpaceAndDeliverHostPoints() throws {
        let host = LoomLayerHost(document: try document(planes), initialState: ["front": .list([.string("a")])], size: .zero, scale: 2)
        let page = CALayer()
        page.frame = CGRect(x: 0, y: 0, width: 400, height: 600)
        let content = LoomLayerHostSlot(plane: .content, name: "back")
        let foreground = LoomLayerHostSlot(plane: .foreground, name: "front")
        content.layer.frame = CGRect(x: 0, y: 100, width: 400, height: 300)
        foreground.layer.frame = page.bounds
        page.addSublayer(content.layer)
        page.addSublayer(foreground.layer)
        content.host = host
        foreground.host = host
        content.hostFrame = CGRect(x: 10, y: 20, width: 200, height: 150)
        host.updateNow()
        XCTAssertEqual(host.size, CGSize(width: 200, height: 150))
        XCTAssertEqual(host.foreground.position, CGPoint(x: 10, y: 120))
        let sprite = try XCTUnwrap(host.element(id: "sprite:a")?.renderObject as? CALayer)
        XCTAssertEqual(page.convert(sprite.bounds, from: sprite).origin, CGPoint(x: 40, y: 160))

        foreground.probe = "takes"
        XCTAssertEqual(foreground.hostPoint(CGPoint(x: 45, y: 165)), CGPoint(x: 35, y: 45))
        XCTAssertTrue(foreground.takesPointer(at: CGPoint(x: 45, y: 165)))
        XCTAssertFalse(foreground.takesPointer(at: CGPoint(x: 15, y: 165)))
        content.probe = "takes"
        XCTAssertFalse(content.takesPointer(at: CGPoint(x: 45, y: 65)), "the probe gets the slot's name")

        XCTAssertTrue(foreground.deliver("touch", at: CGPoint(x: 45, y: 165), [.string("press")]))
        XCTAssertEqual(host.value(of: "last"), .list([.string("front"), .double(35), .double(45), .string("press")]))

        content.hostFrame = CGRect(x: 30, y: 20, width: 200, height: 150)
        XCTAssertEqual(host.foreground.position, CGPoint(x: 30, y: 120), "the foreground follows the content when it moves")
        foreground.host = nil
        XCTAssertNil(host.foreground.superlayer)
    }

    func testASlotDeliversTheEventTimeLastAndKeepsItsLayerStill() throws {
        let host = LoomLayerHost(document: try document("""
        state time = 0
        state label = ""
        on touch(plane, x, y, phase, t) { time = t; label = phase }
        Rect().frame(width: 10, height: 10)
        """), size: CGSize(width: 100, height: 100), scale: 2)
        let page = CALayer(), slot = LoomLayerHostSlot(plane: .content, name: "back")
        page.addSublayer(slot.layer)
        slot.host = host
        XCTAssertTrue(slot.deliver("touch", at: .zero, [.string("press")]))
        XCTAssertEqual(host.value(of: "label"), .string("press"))
        let time = try XCTUnwrap(host.value(of: "time")?.asDouble)
        XCTAssertEqual(time, NSApp?.currentEvent?.timestamp ?? CACurrentMediaTime(), accuracy: 5)
        XCTAssertEqual(slot.layer.actions.map { Set($0.keys) }, ["bounds", "position", "sublayers"])
    }
}
