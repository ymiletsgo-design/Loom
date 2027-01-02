#if os(macOS)
import CLoomHost
import CoreText
@testable import LoomDesktop
@testable import LoomRenderer
import LoomCore
import XCTest

final class FontWeightTests: XCTestCase {
    private static let text = "Weights of 1234 letters", size = 40.0
    private static let weights: [(String, LoomFontWeight)] = [
        ("ultraLight", .ultraLight), ("thin", .thin), ("light", .light), ("regular", .regular), ("medium", .medium),
        ("semibold", .semibold), ("bold", .bold), ("heavy", .heavy), ("black", .black),
    ]

    func testEachWeightIsAsWideAsInCoreText() throws {
        prepareDesktopText()
        let palette = Palette(isDark: false), shaper = HostTextShaper()
        for (design, slants) in [("default", [false, true]), ("rounded", [false, true]), ("serif", [false])] {
            for (name, weight) in Self.weights {
                let face = palette.face(FontSpec(size: Self.size, weight: name, design: FontSpec.designCode(.string(design))))
                let system = LoomFont.systemFont(ofSize: Self.size, weight: weight)
                let upright = design == "default" ? system : system.designed(design, size: Self.size)
                for italic in slants {
                    let font = italic ? upright.italicized() : upright
                    let line = CTLineCreateWithAttributedString(NSAttributedString(string: Self.text, attributes: [.font: font]))
                    let width = shaper.width(of: Self.text, style: shaper.style(face, italic: italic))
                    XCTAssertEqual(width, CTLineGetTypographicBounds(line, nil, nil, nil), accuracy: 0.05, "\(design) \(name) italic \(italic)")
                }
            }
        }
    }

    func testMonospacedWeightsGetHeavierInOrder() {
        prepareDesktopText()
        let ink = ["light", "regular", "medium", "semibold", "bold", "heavy"].map { name -> Int in
            let mask = loom_label_mask("Weights", Palette.monospaced, Float(Self.size), Float(Palette.weight(name)), 0, 1, 0, 60, true, "")
            var pixels = [UInt8](repeating: 0, count: Int(mask.width) * Int(mask.height))
            return loom_label_mask_copy(&pixels, pixels.count) ? pixels.reduce(0) { $0 + Int($1) } : 0
        }
        XCTAssertEqual(ink, Array(Set(ink)).sorted())
    }
}
#endif
