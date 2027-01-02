import Foundation
import LoomCore; import LoomUI
#if os(Windows)
import WinSDK
#endif

public struct Ink: Hashable {
    public var r, g, b, a: Double

    public init(_ r: Double, _ g: Double, _ b: Double, _ a: Double = 1) {
        self.r = r
        self.g = g
        self.b = b
        self.a = a
    }

    public init(rgb: UInt32, _ alpha: Double = 1) {
        self.init(Double(rgb >> 16 & 0xff) / 255, Double(rgb >> 8 & 0xff) / 255, Double(rgb & 0xff) / 255, alpha)
    }

    public init(rgba: UInt32) { self.init(ColorRef.components(rgba)) }

    init?(_ color: LoomColor) {
        guard let parts = color.srgbComponents else { return nil }
        self.init(parts)
    }

    public static let clear = Ink(0, 0, 0, 0)

    public var packed: UInt32 { ColorRef.packed(components) }

    func faded(_ k: Double) -> Ink { Ink(r, g, b, a * k) }
    public func opaque(_ alpha: Double) -> Ink { Ink(r, g, b, alpha) }

    public init(h: Double, s: Double, v: Double, a: Double) {
        let c = LoomHSBColor(hue: h, saturation: s, brightness: v).rgb
        self.init(c.red, c.green, c.blue, a)
    }

    private init(_ c: SIMD4<Double>) { self.init(c.x, c.y, c.z, c.w) }
    private var components: SIMD4<Double> { SIMD4(r, g, b, a) }

    func shaded(_ k: Double) -> Ink { Ink(ColorRef.scaledBrightness(components, k)) }
    func mixedPremultiplied(_ o: Ink, _ t: Double) -> Ink { Ink(ColorRef.mixedComponents(components, o.components, t)) }
    func blended(_ o: Ink, _ t: Double) -> Ink { Ink(ColorRef.blendedComponents(components, o.components, t)) }
    func blendedHSB(_ o: Ink, _ t: Double) -> Ink { Ink(ColorRef.blendedHSBComponents(components, o.components, t)) }
}

public struct Face: Hashable {
    var family: String
    var size: Double
    var weight: Double
    var tabular = false
    var features: UInt16 = 0

    public init(family: String, size: Double, weight: Double, tabular: Bool = false, features: UInt16 = 0) {
        (self.family, self.size, self.weight, self.tabular, self.features) = (family, size, weight, tabular, features)
    }

    var flags: UInt32 { UInt32(features) << 16 | (tabular ? 8 : 0) }
}

public struct Palette {
    private(set) var colors: [String: Ink]
    private(set) var fonts = LoomThemeFonts.styles
    private(set) var family = ""
    private(set) var nativeFonts: [String: FontSpec] = [:]
    private var appFont: (LoomThemeFonts.Source, _ size: CGFloat, LoomFontWeight) -> FontSpec? = { _, _, _ in nil }
    public let isDark: Bool
    var baseGlassTint: (_ appearance: String?) -> Ink? = { _ in nil }
    var wallpaper: () -> (mode: LoomWallpaperMode?, phase: Int) = { (nil, 0) }

    private static let telegram: [String: (day: UInt32, night: UInt32)] = [
        "highlight": (0xf0f0f3ff, 0x323236ff), "grayIcon": (0x9e9ea3ff, 0x7d7d82ff),
        "storyUnreadStart": (0x34c76fff, 0x34c76fff), "storyUnreadEnd": (0x3da1fdff, 0x3da1fdff), "storyRead": (0xd8d8e1ff, 0x55555aff),
    ]

    private static let derived: [(String, String)] = [
        ("link", "accent"), ("chatName", "text"), ("chatListHover", "highlight"), ("sidebar", "background"), ("sidebarSelected", "clear"), ("sidebarIcon", "text"), ("sidebarText", "text"),
        ("sidebarIconSelected", "accent"), ("sidebarTextSelected", "accent"), ("sidebarBadge", "accent"), ("sidebarBadgeMuted", "grayIcon"),
        ("searchField", "surface"), ("searchFieldFocused", "surface"), ("searchFieldBorder", "separator"), ("onlineDot", "accent"), ("accentIcon", "accent"), ("delivery", "accentIcon"), ("draftLabel", "red"),
        ("chatListService", "secondary"), ("chatListPreview", "secondary"), ("chatListDate", "secondary"), ("chatListArchiveName", "text"), ("sectionBar", "surface"), ("sectionBarText", "secondary"),
        ("accentFill", "accent"), ("panelBackground", "card"), ("boxTitle", "text"), ("rowText", "text"), ("controlOff", "grayIcon"), ("toggleOff", "track"), ("disabledTrack", "track"),
        ("buttonHover", "highlight"), ("buttonRipple", "highlight"), ("dangerHover", "highlight"), ("divider", "background"), ("shadowLine", "separator"),
        ("tooltip", "background"), ("tooltipText", "text"), ("tooltipBorder", "separator"), ("toast", "background"), ("toastText", "text"),
        ("filledButton", "accent"), ("accentHighlight", "accent"), ("filledButtonHover", "accentHighlight"), ("filledButtonText", "accentText"),
    ]

    public init(isDark: Bool) {
        self.isDark = isDark
        colors = LoomThemeDefaults.colors(dark: isDark).merging(Self.telegram.mapValues { isDark ? $0.night : $0.day }) { $1 }.mapValues(Ink.init(rgba:))
        if !isDark {
            let background = Ink(rgb: 0xefeff3)
            colors["background"] = background
            colors["groupedBackground"] = background
        }
        #if os(macOS)
        colors.merge(SystemColors.inks(dark: isDark)) { $1 }
        #endif
        for (key, source) in Self.derived where colors[key] == nil { colors[key] = colors[source] }
    }

    mutating func adopt(_ inks: [String: Ink], fonts styles: [String: (CGFloat, String)]) {
        colors.merge(inks) { $1 }
        for (key, source) in Self.derived where inks[key] == nil { colors[key] = colors[source] }
        fonts = styles
    }

    mutating func write(in family: String, nativeFonts: [String: FontSpec], _ appFont: @escaping (LoomThemeFonts.Source, _ size: CGFloat, LoomFontWeight) -> FontSpec?) {
        (self.family, self.nativeFonts, self.appFont) = (family, nativeFonts, appFont)
    }

    mutating func apply(tokens layers: [Value?]) {
        let base = self
        for (name, ref) in ColorRef.tokenOverrides(in: layers) {
            if let ink = base.resolve(ref) { colors[name] = ink }
        }
        if colors["toggleOff"] == base.colors["track"] { colors["toggleOff"] = colors["track"] }
    }

    public func ink(_ ref: ColorRef?, _ fallback: String) -> Ink { ref.flatMap(resolve) ?? colors[fallback] ?? Ink(0, 0, 0) }
    public func ink(_ ref: ColorRef?) -> Ink? { ref.flatMap(resolve) }

    func hasFonts(of other: Palette) -> Bool {
        family == other.family && nativeFonts == other.nativeFonts && LoomThemeIdentity.sameSizes(fonts, other.fonts)
    }

    var identity: Int {
        LoomThemeIdentity.hash(colors: colors, fontSizes: fonts, nativeFonts: nativeFonts, isDark: isDark,
                               filter: nil as Int?, family: family) { (4, [CGFloat($0.r), CGFloat($0.g), CGFloat($0.b), CGFloat($0.a)]) }
    }

    static let system = ".SystemUIFont"

    #if os(macOS)
    static let monospaced = ".AppleSystemUIFontMonospaced"
    static let serif = ".AppleSystemUIFontSerif"
    static let rounded = ".AppleSystemUIFontRounded"
    #elseif os(Windows)
    static let monospaced = "Consolas"
    static let serif = "Georgia"
    static let rounded = system
    #else
    static let monospaced = "DejaVu Sans Mono"
    static let serif = "DejaVu Serif"
    static let rounded = system
    #endif

    static func weight(_ name: String) -> Double { LoomFontWeight(named: name).number }

    var textFonts: Value { LoomThemeFonts.table(fonts, own: nativeFonts, appFont) }

    public func face(_ spec: FontSpec) -> Face {
        let native = LoomThemeFonts.native(for: spec, in: nativeFonts) { $0.size ?? 0 }, spec = native ?? spec
        let style = LoomThemeFonts.style(for: spec, in: fonts)
        let source = LoomThemeFonts.source(of: spec), design = LoomThemeFonts.design(of: spec)
        let chosen = native == nil && design == nil && spec.family == nil && source != .monospaced ? appFont(source, style.size, LoomFontWeight(named: style.weight)) : nil
        var face = Face(family: source == .monospaced || chosen?.monospaced == true ? Self.monospaced : Self.system, size: Double(style.size), weight: Self.weight(style.weight))
        face.tabular = source == .digits
        face.features = spec.featureSet
        switch design ?? chosen?.designName {
        case "rounded": face.family = Self.rounded
        case "serif": face.family = Self.serif
        case "monospaced": face.family = Self.monospaced
        default: break
        }
        if let family = spec.family ?? chosen?.family { face.family = family }
        return face
    }
}

extension Palette: LoomColorLookup {
    public func named(_ token: String) -> Ink? { colors[token] }
    public func literal(_ rgba: UInt32) -> Ink { Ink(rgba: rgba) }
    public func faded(_ color: Ink, by opacity: Double) -> Ink { color.faded(opacity) }
    public func opaque(_ color: Ink, alpha: Double) -> Ink { color.opaque(alpha) }
    public func shaded(_ color: Ink, by factor: Double) -> Ink? { color.shaded(factor) }
    public func mixed(_ from: Ink, _ to: Ink, at fraction: Double) -> Ink? { from.mixedPremultiplied(to, fraction) }
    public func blended(_ from: Ink, _ to: Ink, at fraction: Double) -> Ink? { from.blended(to, fraction) }
    public func blendedHSB(_ from: Ink, _ to: Ink, at fraction: Double) -> Ink? { from.blendedHSB(to, fraction) }
    public func missing(_ token: String) { Log.missing("color", token) }
}

public enum Log {
    public static var verbose = false
    static var record: ((String) -> Void)?
    private static var seen = Set<String>()

    static func missing(_ kind: String, _ name: String) {
        if verbose { note("missing \(kind): \(name)") }
    }

    public static func note(_ text: String) {
        guard verbose, seen.insert(text).inserted else { return }
        warn(text)
    }

    public static func warn(_ text: String) {
        record?(text)
        #if os(Windows)
        guard let handle = GetStdHandle(STD_ERROR_HANDLE), handle != INVALID_HANDLE_VALUE else { return }
        #endif
        try? FileHandle.standardError.write(contentsOf: Data(("LoomDesktop: " + text + "\n").utf8))
    }
}
