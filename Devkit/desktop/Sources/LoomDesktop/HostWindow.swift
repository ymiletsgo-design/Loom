import CLoomHost
import Foundation
import LoomCore
import LoomGeometry
import LoomNavigation
import LoomRenderer
import LoomUI

final class HostWindow: LoomRenderWindow {
    let id: UInt32
    var screen: Screen? {
        didSet {
            guard let oldValue, oldValue !== screen else { return }
            if let screen { Desktop.retitle(screen.title) }
            if let flights = oldValue.flights { screen?.take(flights) }
        }
    }
    var shown: [Screen] { screen.map { [$0] } ?? [] }
    var menu: DocumentMenu?
    var tookWheelPress = false
    var isBorderless = false
    var floats = false
    var owner: LoomViewWindow?
    var stage: DesktopStage? { didSet { withExtendedLifetime(oldValue) {} } }
    var announcements = Announcements()
    let typing = LoomTyping()
    var size = CGSize.zero
    var workArea = CGRect.zero { didSet { rescale() } }
    var interfaceScale: CGFloat = 1 {
        didSet { if interfaceScale != oldValue { loom_host_scale_window(id, Float(interfaceScale)) } }
    }
    var place: LoomWindowPlace?
    var wasClosed: (() -> Void)?

    private(set) lazy var frames = LoomWindowFrames(now: { LoomHostMotion.now() }) { [weak self] wait in
        guard let self else { return }
        if Desktop.window === self, Desktop.frameHost.selected() == id { return Desktop.frameHost.link(wait) }
        perform { if Desktop.frameHost.selected() == self.id { Desktop.frameHost.link(wait) } }
    }

    init(id: UInt32) {
        self.id = id
        if id == 0 { (RenderWindows.all, RenderWindows.current) = ([self], self) }
    }

    var isFullScreen: Bool? { place.map { $0.state == LoomWindowPlace.State.fullScreen.rawValue } }
    var visibleScreenFrame: CGRect? {
        let hidden = (1 - 1 / interfaceScale) / 2
        return workArea.isEmpty ? nil : workArea.insetBy(dx: workArea.width * hidden, dy: workArea.height * hidden)
    }
    fileprivate func rescale() {
        if !floats { interfaceScale = LoomInterfaceScale(percent: Desktop.percent, backing: 1, display: workArea.size).factor }
    }
    func retitle(_ title: String) { Desktop.retitle(title) }
    func shield(_ isShielded: Bool) { Desktop.shield(isShielded) }
    func signal() { Desktop.signal() }
    func dragFiles(_ paths: [String], from screen: Screen, picture: () -> (FlightPicture, CGRect)?) -> Bool { Desktop.dragFiles(paths, from: screen, picture: picture) }

    var flights: Flights? { screen?.flights }

    func followSystemTheme() {
        perform { menu?.followTheme() }
    }

    func perform<T>(_ work: () throws -> T) rethrows -> T {
        let current = Desktop.window, selected = loom_host_select_window(id)
        Desktop.window = self
        defer {
            _ = loom_host_select_window(selected)
            Desktop.window = current
        }
        return try work()
    }

    func open(_ title: String, size: CGSize, at place: LoomWindowPlace?, minimumSize: CGSize?) {
        start(at: place, minimumSize: minimumSize)
        loom_host_open_window(id, title, Float(size.width), Float(size.height), floats, isBorderless, perform { lead() } ?? 0)
    }

    func lead() -> UInt64? {
        screen?.offered = { [weak self] told in self?.perform { offered(told) } ?? (0, nil, []) }
        screen?.located = { [weak self] asked in self?.perform { located(asked) } }
        LoomTypingHold.changed = { Desktop.windows.values.forEach { $0.screen?.askAgain() } }
        return stage?.lead { [weak self] arrange in
            self?.perform {
                defer { RunLoopAlarm.follow() }
                #if os(Android)
                Desktop.stage?.window.coveredHeight = CGFloat(loom_host_content_inset_bottom())
                #endif
                SystemDisplay.followRenderer()
                Desktop.drawsFrames = true
                Shot.advance(to: Desktop.now(at: LoomHostClock.now))
                Desktop.stepFrames()
                arrange()
                LeftTimers.stop()
            }
        }
    }

    func close() {
        guard Desktop.windows[id] === self else { return }
        LoomPortableInput.shared.passedPress = nil
        loom_host_close_window(id)
    }

    func ended() {
        screen?.letGoOfFiles()
        flights?.end()
        menu?.close()
        (screen, stage, owner, RenderWindows.parts[id]) = (nil, nil, nil, nil)
        Desktop.leaves(self)
    }
}

extension Desktop {
    static let main = HostWindow(id: 0)
    static var windows: [UInt32: HostWindow] = [0: main] {
        didSet { RenderWindows.all = Array(windows.values) }
    }
    static var window = main { didSet { RenderWindows.current = window } }
    private static var lastWindow: UInt32 = 0
    static var percent = LoomWindowScalePlan.defaultPercent { didSet { windows.values.forEach { $0.rescale() } } }

    static var screen: Screen? {
        get { window.screen }
        set { window.screen = newValue }
    }
    static var stage: DesktopStage? {
        get { window.stage }
        set { window.stage = newValue }
    }

    private static weak var returnOwner: AnyObject?

    static func dropsReturn(isRepeat: Bool) -> Bool {
        let owner = stage?.keyOwner ?? window
        if !isRepeat { returnOwner = owner }
        return returnOwner !== owner
    }

    static func holder(of id: String) -> Screen? { stage?.holder(of: id) ?? screen }

    static func makeWindow(_ fill: (HostWindow) throws -> Void) rethrows -> HostWindow {
        lastWindow += 1
        let made = HostWindow(id: lastWindow)
        try made.perform { try fill(made) }
        windows[made.id] = made
        return made
    }

    static var onHold: (@escaping @convention(c) (Bool, Bool) -> Void) -> Void = { loom_host_on_hold($0) }

    static func followWindows() {
        loom_host_on_place { Desktop.window.moved(to: $0) }
        loom_host_on_corner { Desktop.window.stands(at: CGPoint(x: Double($0), y: Double($1))) }
        loom_host_on_work_area { Desktop.windows[$0]?.workArea = $1.frame }
        onHold { Desktop.window.stage?.hold($0, pulled: $1) }
        loom_host_on_window({ id in
            if let next = Desktop.windows[id] { Desktop.window = next }
        }, { id in
            guard let closed = Desktop.windows[id] else { return }
            closed.ended()
            closed.wasClosed?()
            if id != 0 { Desktop.windows[id] = nil }
            LeftTimers.stop()
        })
    }
}

extension HostWindow {
    var isHidden: Bool { Desktop.isHidden(id) }
    var isOccluded: Bool { isHidden }
    var frameScreen: LoomFrameScreen? { Desktop.drivesFrames ? frames : nil }
    private var takesFocus: Bool { (stage?.window as? LoomPresentedWindow)?.canBecomeKey != false }
    fileprivate var frontOrder: (Int, Int, UInt32) { (isHidden ? 1 : 0, takesFocus ? 0 : 1, id) }
}

extension Desktop {
    static weak var front: HostWindow? { didSet { if front !== oldValue { LoomWindowFrames.currentChanged() } } }

    static var drivesFrames = false {
        didSet {
            LoomWindowFrames.current = { drivesFrames ? stepping?.frames : nil }
            LoomWindowFrames.driving = { window in
                let all = RenderWindows.all, host = all.count == 1 ? all.first : all.first { window != nil && $0.stage?.window === window }
                return host?.frameScreen as? LoomWindowFrames
            }
            LoomWindowFrames.currentChanged()
        }
    }

    static var isHidden: (UInt32) -> Bool = loom_window_hidden
    static var frameHost = FrameHost()
    private static weak var stepped: HostWindow?

    struct FrameHost {
        var selected: () -> UInt32 = { loom_host_select_window(Desktop.window.id) }
        var link: (Double) -> Void = loom_host_link
        var refresh: () -> Double = loom_host_refresh
        var drawing: () -> Void = loom_host_drawing
    }

    fileprivate static func nextFront(after window: HostWindow) -> HostWindow? {
        windows.values.filter { $0 !== window && $0.screen != nil }.min { $0.frontOrder < $1.frontOrder }
    }

    static var stepping: HostWindow? {
        guard let front, front.isHidden, let next = nextFront(after: front), !next.isHidden else { return front }
        return next
    }

    static func stepFrames() {
        RenderWindows.followFocus()
        guard drivesFrames else { return }
        if front !== window, front == nil || Screen.isWindowActive() { front = window }
        if stepping !== stepped {
            stepped = stepping
            LoomWindowFrames.currentChanged()
        }
        guard window.frames.isRunning else { return }
        window.frames.step(at: LoomHostMotion.now(), refresh: frameHost.refresh())
        frameHost.drawing()
    }

    static func leaves(_ window: HostWindow) {
        if front === window { front = nextFront(after: window) }
    }
}

extension Desktop {
    static func announce(_ text: String) {
        let window = windows.values.first { $0.perform { Screen.isWindowActive() } } ?? main
        window.perform {
            window.announcements.add(text)
            loom_host_redraw(34)
        }
    }
}
