#if os(Windows) && LOOM_PLATFORM_SERVICES
import CLoomHost
import Foundation
import HostInput
import PlatformServices

public protocol HostWebPane: PlatformHost {
    var page: HostWebPage? { get set }
    var isDark: Bool { get }
    func pageTookFocus()
    func pageGaveFocus(back: Bool)
    func pageWasPressed(_ button: UInt32, at point: CGPoint)
    func pageOffersKey(_ name: String, modifiers: UInt32) -> Bool
}

public final class HostWebViews: PlatformWebViews {
    private struct Open { weak var page: HostWebPage? }

    public let opensLockedDownPages = false
    public static var makePane: () -> HostWebPane? = { nil }
    private static let answers = HostReplies<Result<Any?, PlatformWebScriptError>>()
    private static var pages: [UInt32: Open] = [:]
    private static var lastID: UInt32 = 0
    private static let observes: Void = loom_web_observe({ id, key, modifiers in
        HostWebViews.pages[id]?.page?.pane?.pageOffersKey(String(cString: key), modifiers: modifiers) ?? false
    }, { id, kind, number, value, first, second in
        let first = String(cString: first), second = String(cString: second)
        if kind == .answer { return HostWebViews.answers.answer(UInt32(number), value != 0 ? .success(HostWebText.value(first)) : .failure(PlatformWebScriptError(first))) }
        HostWebViews.pages[id]?.page?.receive(kind, number, value, first, second)
    })
    private let folder: String

    public init(folder: URL) { self.folder = folder.path }

    static var lastPage: HostWebPage? { pages[lastID]?.page }
    public static var isAvailable: Bool { loom_web_available() }

    public func makeView(_ setup: PlatformWebViewSetup, _ handler: @escaping (PlatformWebEvent) -> Void) -> PlatformWebView {
        _ = Self.observes
        Self.lastID &+= 1
        let page = HostWebPage(Self.lastID, setup.loaders, pane: setup.isLockedDown ? nil : Self.makePane(), handler)
        Self.pages[page.id] = Open(page: page)
        var options = HostWebText.options(setup, folder: folder)
        options["locked"] = setup.isLockedDown
        page.opened(HostWebText.json(options).map { loom_web_open(page.id, $0) } ?? false)
        return page
    }

    public func canLoad(scheme: String) -> Bool { Self.ask(0, "loads", ["scheme": scheme]) }
    public func clearCache() { loom_web_clear_cache(folder) }

    fileprivate static func close(_ id: UInt32) {
        loom_web_close(id)
        pages[id] = nil
    }

    @discardableResult
    fileprivate static func ask(_ id: UInt32, _ action: String, _ values: [String: Any], ticket: UInt32 = 0) -> Bool {
        HostWebText.json(values).map { loom_web_ask(id, UInt64(ticket), action, $0) } ?? false
    }

    fileprivate static func ask(_ id: UInt32, _ action: String, _ values: [String: Any], _ answer: @escaping (Result<Any?, PlatformWebScriptError>) -> Void) {
        let ticket = answers.add(answer)
        if !ask(id, action, values, ticket: ticket) { answers.answer(ticket, .failure(PlatformWebScriptError("The page is closed."))) }
    }
}

public final class HostWebPage: PlatformWebView {
    let id: UInt32
    fileprivate private(set) var pane: HostWebPane?
    public private(set) var url: URL?
    public private(set) var canFind = false
    private var handler: ((PlatformWebEvent) -> Void)?
    private var items: (list: [HostWebHistoryItem], current: Int) = ([], 0)
    private let loads = HostWebLoads()
    private let loaders: HostWebLoaders
    private(set) var hasFocus = false

    fileprivate init(_ id: UInt32, _ loaders: [String: PlatformWebViewSetup.Loader], pane: HostWebPane?, _ handler: @escaping (PlatformWebEvent) -> Void) {
        (self.id, self.pane, self.handler) = (id, pane, handler)
        self.loaders = HostWebLoaders(loaders)
        pane?.page = self
    }

    deinit { close() }

    private var isOpen: Bool { handler != nil }

    fileprivate func opened(_ isOpened: Bool) {
        canFind = isOpened
        if !isOpened { leavePane() }
    }

    private func leavePane() {
        pane?.page = nil
        pane?.removeFromSuperview()
        pane = nil
    }

    public func show(in window: UInt32, area: CGRect, clip: CGRect, under covers: [CGRect] = [], isReachable: Bool = true) {
        place(in: loom_window_handle(window), area: area, clip: clip, under: covers, isReachable: isReachable)
    }

    func place(in window: UInt64, area: CGRect, clip: CGRect, under covers: [CGRect] = [], isReachable: Bool = true) {
        let width = pane?.bounds.width ?? 0
        loom_web_place_under(id, window, LoomWebArea(area), LoomWebArea(clip), width > 0 ? Double(area.width / width) : 1, covers.map(LoomWebArea.init), covers.count, isReachable, pane?.isDark ?? false)
    }

    public func hide() { place(in: 0, area: .zero, clip: .zero) }
    public func focus(step: Int32 = 0) { loom_web_focus(id, true, step) }
    public func unfocus() { loom_web_focus(id, false, 0) }

    public func sizeChanged() { handler?(.resized) }
    public func windowChanged() { handler?(.window(pane?.hostWindow)) }

    fileprivate func receive(_ kind: LoomWebEventKind, _ number: UInt64, _ value: Int32, _ first: String, _ second: String) {
        let answer: (Int32) -> Void = { [id] in loom_web_answer(id, number, $0) }
        switch kind {
        case .address:
            url = URL(string: first)
            if let url { handler?(.address(url)) }
        case .started: handler?(.started)
        case .redirected: handler?(.redirected(loads.load(UInt32(number))))
        case .committed:
            handler?(.committed(loads.load(UInt32(number))))
            handler?(.resized)
        case .finished: handler?(.finished)
        case .failed:
            let reasons: [PlatformWebLoadError] = [.other, .cancelled, .interrupted, .hostNotFound]
            handler?(.failed(reasons[Int(value)], isCommitted: number != 0))
        case .title: handler?(.title(first))
        case .progress: handler?(.progress(Double(value) / 100))
        case .back: handler?(.canGoBack(value != 0))
        case .items: items = (HostWebHistoryItem.items(first.split(separator: " ").compactMap { Int($0) }, known: items.list), Int(value))
        case .decide:
            let targets: [PlatformWebNavigationRequest.Target] = [.mainFrame, .newWindow, .subframe]
            let request = PlatformWebNavigationRequest(url: URL(string: first), isLink: value & 1 != 0, isFromMainFrame: true, target: targets[Int(value >> 1)])
            handler?(.decide(request, PlatformReply(fallback: false) { answer($0 ? 1 : 0) }))
        case .message: handler?(.message(PlatformWebMessage(body: HostWebText.value(first), isMainFrame: value != 0, origin: HostWebText.origin(second))))
        case .window: if let url = URL(string: first) { handler?(.newWindow(url)) }
        case .alert: handler?(.alert(first, PlatformReply(fallback: ()) { answer(1) }))
        case .confirm: handler?(.confirm(first, PlatformReply(fallback: false) { answer($0 ? 1 : 0) }))
        case .permission: handler?(.capture(value == 1 ? .microphone : .camera, PlatformReply(fallback: .ask) { answer($0 == .allow ? 1 : $0 == .deny ? 0 : -1) }))
        case .resource:
            loaders.serve(first, number) { [id] response in
                guard let response else { return answer(0) }
                let headers = response.headers.map { "\(HostWebPage.line($0)):\(HostWebPage.line($1))" }.joined(separator: "\n"), body = [UInt8](response.body)
                loom_web_respond_bytes(id, number, Int32(clamping: response.status), headers, body.isEmpty ? [0] : body, body.count)
            }
        case .answer: break
        case .closed: handler?(.closed)
        case .focused:
            hasFocus = value != 0
            if hasFocus { pane?.pageTookFocus() }
        case .left: pane?.pageGaveFocus(back: value != 0)
        case .pressed:
            let place = CGPoint(x: CGFloat(Float(bitPattern: UInt32(number >> 32))), y: CGFloat(Float(bitPattern: UInt32(truncatingIfNeeded: number))))
            WindowsPlatform.onMain { [weak self] in self?.pane?.pageWasPressed(UInt32(value), at: place) }
        }
    }

    private static func line(_ text: String) -> String { String(String.UnicodeScalarView(text.unicodeScalars.filter { $0.value >= 32 })) }

    public var host: PlatformHost? { pane }
    public var history: (back: [PlatformWebHistoryItem], forward: [PlatformWebHistoryItem]) {
        guard items.list.indices.contains(items.current) else { return ([], []) }
        return (Array(items.list[..<items.current]), Array(items.list[(items.current + 1)...]))
    }

    public func load(_ request: PlatformWebRequest) -> PlatformWebLoad? {
        guard isOpen else { return nil }
        let (number, load) = loads.start()
        loom_web_load(id, number, request.url.absoluteString, request.referrer)
        return load
    }

    public func loadFile(_ url: URL) { _ = load(PlatformWebRequest(url)) }
    public func reload() { loom_web_reload(id) }
    public func stopLoading() { loom_web_stop(id) }
    public func goBack() { history.back.last.map(go) }
    public func goForward() { history.forward.first.map(go) }
    public func go(to item: PlatformWebHistoryItem) { if let item = item as? HostWebHistoryItem { HostWebViews.ask(id, "go", ["item": item.number]) } }

    public func run(_ script: String, completion: ((Any?) -> Void)?) {
        if isOpen { HostWebViews.ask(id, "run", ["script": script]) { completion?((try? $0.get()) ?? nil) } }
    }

    public func call(_ function: String, arguments: [String: Any], isolated: Bool, completion: @escaping (Result<Any?, PlatformWebScriptError>) -> Void) {
        let arguments = isOpen ? arguments : [:]
        guard JSONSerialization.isValidJSONObject(arguments) else { return completion(.failure(PlatformWebScriptError("The arguments can't be sent to the page."))) }
        HostWebViews.ask(id, "call", ["function": function, "arguments": arguments, "isolated": isolated], completion)
    }

    public func find(_ text: String, backwards: Bool, completion: @escaping (Bool) -> Void) {
        HostWebViews.ask(id, "find", ["text": text, "backwards": backwards]) { completion(((try? $0.get()) ?? nil) as? Bool ?? false) }
    }

    public func setBackground(_ color: PlatformColor) {
        func byte(_ value: CGFloat) -> UInt8 { UInt8((min(max(value, 0), 1) * 255).rounded()) }
        let parts = color.components.count < 4 ? Array(repeating: color.components.first ?? 0, count: 3) : color.components
        loom_web_set_background(id, byte(parts[0]), byte(parts[1]), byte(parts[2]))
    }

    public func close() {
        guard isOpen else { return }
        (handler, url, canFind, items) = (nil, nil, false, ([], 0))
        loaders.cancel()
        HostWebViews.close(id)
        leavePane()
    }
}

private extension LoomWebArea {
    init(_ rect: CGRect) {
        let left = Int32(rect.minX.rounded()), top = Int32(rect.minY.rounded())
        self.init(x: left, y: top, width: Int32(rect.maxX.rounded()) - left, height: Int32(rect.maxY.rounded()) - top)
    }
}
#endif
