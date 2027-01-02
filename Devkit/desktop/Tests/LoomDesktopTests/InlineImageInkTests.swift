@testable import LoomDesktop
@testable import LoomRenderer
import CLoomHost
import LoomCore
import XCTest

func paintedImages(_ names: [String], _ draw: () throws -> Void) rethrows -> [Drawn] {
    for (index, name) in names.enumerated() { loom_host_watch_image(UInt32(index + 1), name) }
    defer { loom_host_watch_image(0, "") }
    try draw()
    return (0..<UInt32.max).lazy.map(loom_host_painted_image).prefix { $0.tag != 0 }.map {
        Drawn(name: names[Int($0.tag) - 1], alpha: $0.alpha, rect: CGRect(x: $0.x, y: $0.y, width: $0.width, height: $0.height))
    }
}

final class InlineImageInkTests: ScreenTestCase {
    override var size: CGSize { CGSize(width: 300, height: 100) }

    private static var source: ((String, String, Ink) -> LoomPageImage?)?

    @discardableResult
    private func pictures(_ answer: @escaping (String, String, Ink, LoomPageImage) -> LoomPageImage?) -> UInt32 {
        let id = loom_image_create()
        XCTAssertTrue(loom_image_show(id, 1, 1, [255, 0, 0, 128], 4))
        let picture = HostPicture(id: id)
        Self.source = { answer($0, $1, $2, picture) }
        addTeardownBlock {
            InlineImageInkTests.source = nil
            loom_image_close(id)
            _ = Images()
        }
        loom_host_page_image_source { name, mode, width, height, scale, color, request in
            let name = String(cString: name), mode = String(cString: mode)
            return InlineImageInkTests.source?(name, mode, Ink(rgba: color)) ?? Images.requestImage(name, mode, width, height, scale, color, request, media: false)
        }
        return id
    }

    func testRepeatedPictureFollowsItsRunAcrossColourAndThemeChanges() throws {
        prepareDesktopText()
        let source = """
        state swap = false
        VStack {
            Text(spans: [
                ["text": "#", "image": "badge", "color": swap ? "accent" : "text"],
                ["text": "#", "image": "badge", "color": swap ? "text" : "accent"],
                ["text": "#", "emoji": "badge", "link": "open"],
                ["text": "#", "image": "badge"],
                ["text": "#", "image": "badge", "color": "#00000000"]
            ]).color(.red)
            Image("badge").frame(width: 16, height: 16)
        }
        """
        let screen = try make(source)
        var inks = [Ink?](), names = [String](), modes = [String]()
        pictures { name, mode, ink, picture in
            if Screen.placingRustPage === screen {
                names.append(name)
                modes.append(mode)
                inks.append(ink)
            }
            return picture
        }
        func frame(_ time: Double) -> [Ink?] {
            (inks, names, modes) = ([], [], [])
            screen.frame(size, scale: 1, time: time)
            XCTAssertEqual(names, ["badge", "badge", "badge", "badge", "badge", "emoji:badge"])
            XCTAssertEqual(modes, ["", "fit", "fit", "fit", "fit", ""])
            return inks
        }
        let day = screen.type.palette
        XCTAssertEqual(frame(0), [day.colors["text"], day.colors["text"], day.colors["accent"], day.colors["red"], .clear, day.colors["link"]])
        screen.runtime.set("swap", .bool(true))
        XCTAssertEqual(frame(1), [day.colors["text"], day.colors["accent"], day.colors["text"], day.colors["red"], .clear, day.colors["link"]])
        screen.wear(Palette(isDark: true))
        let night = screen.type.palette
        XCTAssertEqual(frame(2), [night.colors["text"], night.colors["accent"], night.colors["text"], night.colors["red"], .clear, night.colors["link"]])
    }

    func testHostCanTintOneUseOfAPictureAndDeclineTheOther() throws {
        let source = """
        Text { Span("#").image("template").color("#33cc4480"); Span("#").image("photo").color(.blue) }
        """
        func shot(useFallback: Bool = false, _ tint: @escaping (Ink) -> Ink?) throws -> Data {
            let stage = try PaintStage(source)
            var usedFallback = false
            let id = pictures { name, _, ink, original in
                if name == "photo", useFallback { return nil }
                guard name == "template", let color = tint(ink) else { return original }
                var picture = original
                (picture.has_tint, picture.fallback_tint) = (true, color.packed)
                return picture
            }
            stage.painter.images.host = { name, _ in
                usedFallback = true
                XCTAssertEqual(name, "photo")
                return HostPicture(id: id)
            }
            let image = try stage.shot()
            XCTAssertEqual(usedFallback, useFallback)
            return image
        }
        let painted = try shot(useFallback: true) { $0 }
        XCTAssertEqual(painted, try shot { _ in Ink(rgba: 0x33cc4480) })
        XCTAssertNotEqual(painted, try shot { _ in nil })
    }
}
