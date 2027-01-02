#if LOOM_PHONE_LAB
import Foundation
import CLoomHost
import LoomCore
import LoomRenderer

private var screen: Screen?

@_cdecl("loom_android_start")
public func start() -> Bool {
    do {
        let data = try Data(contentsOf: URL(fileURLWithPath: "page.loomb"))
        let theme = Palette(isDark: FileManager.default.fileExists(atPath: "dark"))
        screen = try Screen(.init(document: Document(data: data), title: "", size: .zero, theme: theme,
            images: Images(), environment: Environment(nil), libraries: .standard, clock: Clock(runs: true)))
        if let page = screen?.leadPage() { loom_host_open_window(0, "Lab", 360, 800, false, false, page) }
        return loom_host_run("Lab", 360, 800, "")
    } catch {
        loom_android_log(String(describing: error))
        return false
    }
}
#endif
