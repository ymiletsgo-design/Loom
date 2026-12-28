#if os(Linux) || os(Windows)
import Foundation
import LoomCore

extension Screen {
    static var rustKeys = ProcessInfo.processInfo.environment["TG_RUST_KEYS"] != "0"
    private static var rustField = (identity: [UInt8](), shown: RenderedField(session: .max - 1)), typesEntry = false, typesCode = false
    private(set) static var pressesRustField = false
    static var composesInRust: Bool { rustTypist != nil && rustField.shown.marked != nil }

    static var rustTypist: Screen? { rustTypingScreen.flatMap { $0.drawsRustPage && $0.hostedPage != nil ? $0 : nil } }

    func publishRustField() {
        guard Self.rustTypist === self else { return }
        guard var answer = askRustField([]) else { Self.rustField.identity = []; return RenderWindows.current.publish(RenderedField(session: 0)) }
        let hidesText = [12, 44, 48].contains(answer.data.count)
        (Self.typesEntry, Self.typesCode) = (answer.data.count == 44, answer.data.count == 48)
        let identity = answer.bytes(8), isSame = identity == Self.rustField.identity
        let session = isSame ? Self.rustField.shown.session : Self.rustField.shown.session - 1
        if hidesText {
            let frame = answer.data.count > 12 ? placement.bounds(answer.frame()) : .zero, caret = Self.typesCode ? UInt32(answer.number()) : 0
            Self.rustField = (identity, RenderedField(session: session, isSecret: true, anchor: caret, caret: caret, frame: frame))
            return RenderWindows.current.publish(Self.rustField.shown)
        }
        var field = RenderedField(session: session, text: answer.string())
        (field.anchor, field.caret) = (UInt32(answer.number()), UInt32(answer.number()))
        let from = UInt32(answer.number()), to = UInt32(answer.number())
        if from != .max { field.marked = from..<to }
        let undo = answer.number()
        field.frame = placement.bounds(answer.frame())
        Self.rustField = (identity, field)
        RenderWindows.current.publish(field)
        trace(field, undo: undo)
    }

    private func askRustField(_ question: [Value]) -> RustAnswer? {
        hostedPage?.send([[.int(17)] + question], at: .zero, modifiers: 0).map { RustAnswer(data: $0) }
    }

    static func rustCaret(_ session: UInt32, _ range: Range<Int>) -> CGRect? {
        guard let typist = rustTypist, session == rustField.shown.session, var answer = typist.askRustField([.int(range.lowerBound), .int(range.upperBound)]) else { return nil }
        return typist.placement.bounds(answer.frame())
    }

    static func rustIndex(_ session: UInt32, _ p: CGPoint) -> Int? {
        guard let typist = rustTypist, session == rustField.shown.session else { return nil }
        let p = typist.placement.inverse?.apply(p) ?? p
        guard var answer = typist.askRustField([.double(Double(p.x)), .double(Double(p.y)), .null]) else { return nil }
        return answer.number()
    }

    private static var pressedRustTokenScreen: Screen?

    func pressRustToken() -> Bool {
        guard drawsRustPage, hostedPage?.takesKeys == true, hostedPage?.holdsToken == true else { return false }
        takeRustKeys()
        Self.pressedRustTokenScreen = self
        return true
    }

    func releaseRustToken(_ p: CGPoint, modifiers: UInt32) -> Bool {
        guard Self.pressedRustTokenScreen === self else { return false }
        Self.pressedRustTokenScreen = nil
        hostedPointer([[.int(1), .double(Double(p.x)), .double(Double(p.y)), .null, .bool(false)]], at: p, modifiers: modifiers)
        runRustTokenCalls()
        if drawsRustPage, hostedPage?.takesKeys == true, hostedPage?.tokenHasFocus == true {
            Self.rustTypingScreen = self
            publishRustField()
        } else if Self.rustTypist === self {
            publishRustField()
        }
        return true
    }

    private func runRustTokenCalls() {
        guard let calls = hostedPage?.takeTokenCalls(), !calls.isEmpty else { return }
        for (element, id) in calls {
            if let action = element.style.onRemove {
                runtime.perform(action: action, on: element, arguments: [id.map(Value.int) ?? .null], directInput: true)
            }
        }
        hostedPage?.follow(runtime)
    }

    func takeRustKeys() {
        guard let typist = Self.rustTypist, typist !== self else { return }
        typist.sendRust([[.int(16), .int(-1)]])
        Self.leaveRustField()
    }

    func pressRustField(_ p: CGPoint, clicks: Int, modifiers: UInt32) -> Bool {
        Self.pressesRustField = false
        guard Self.rustKeys, painter.bar.target(at: p, in: self) == nil, !hostKeepsFocus(at: p) else { return false }
        takeRustKeys()
        guard drawsRustPage, hostedPage?.takesKeys == true, painter.field == nil, painter.timeEntry == nil else { return false }
        Self.rustTypingScreen = self
        Self.pressesRustField = sendRust([[.int(16), .null, .double(Double(p.x)), .double(Double(p.y)), .int(clicks), .bool(modifiers & 1 != 0)]])
        return Self.pressesRustField
    }

    func dragRustEntry(_ p: CGPoint, modifiers: UInt32) {
        guard Self.pressesRustField, Self.typesEntry, Self.rustTypist === self else { return }
        sendRust([[.int(21), .double(Double(p.x)), .double(Double(p.y)), .bool(modifiers & 1 != 0)]])
    }

    private var rustPickers: [Element] {
        var found: [Element] = []
        func collect(_ e: Element) {
            if [.timePicker, .keyEntry, .codeField].contains(e.kind) { found.append(e) }
            e.children.forEach(collect)
        }
        collect(runtime.root)
        return found
    }

    private static func leaveRustField() {
        rustTypingScreen = nil
        guard !rustField.identity.isEmpty else { return }
        rustField = ([], RenderedField(session: rustField.shown.session))
        RenderWindows.current.publish(RenderedField(session: 0))
    }

    func rustKey(_ name: String, modifiers: UInt32, window: (() -> Bool)?) {
        if !Self.composesInRust, window?() == true { return }
        let flags = [(1, 17), (2, 18), (4, 19), (16, 20)].reduce(UInt32(0)) { modifiers & $1.0 != 0 ? $0 | 1 << $1.1 : $0 }
        if name == "tab" {
            if Self.typesCode, sendRust([[.int(11), .string(name), .null, .int(Int(flags))]]) { return }
            sendRust([[.int(5), .bool(modifiers & 1 == 0)], [.int(19)]])
            return _ = sendRust([[.int(15)]])
        }
        let extending = modifiers & 1 != 0, command = modifiers & 16 != 0, word = modifiers & 4 != 0 || (modifiers & 2 != 0 && modifiers & 16 != 0)
        if ["left", "right", "backspace", "enter"].contains(name), !Self.composesInRust, !word, !command,
           !extending || name == "backspace" || name == "enter", hostedPage?.tokenHasFocus == true,
           sendRust([[.int(4), .string(name), .bool(modifiers & 32 != 0)]], modifiers: flags) {
            if name == "enter" { returned?() }
            return
        }
        guard Self.rustField.identity.isEmpty else { return _ = sendRust([[.int(11), .string(name), name.count == 1 ? .string(name) : .null, .int(Int(flags))]]) }
        sendRust([[.int(4), .string(name), .bool(modifiers & 32 != 0)]], modifiers: flags)
        for (e, does) in hostedPage?.takeKeys() ?? [] {
            switch does {
            case let .bool(up): step(e, by: up ? 1 : -1)
            case let .int(index): e.kind == .stepSlider ? chooseStep(Double(index), in: e) : pick(e, index)
            default: press(e, flipping: e.kind == .toggle ? e : nil)
            }
        }
    }

    func rustEdit(_ kind: UInt32, session: UInt32, range: Range<Int>?, text: String, selected: Range<Int>?) {
        guard session == 0 || session == Self.rustField.shown.session else { return }
        let place = range.map { [Value.int($0.lowerBound), .int($0.upperBound)] } ?? [], end = text.utf16.count
        switch kind {
        case 0: sendRust([[.int(12), .string(text)] + place])
        case 1: sendRust([[.int(14), .string(text)] + place + [.int(selected?.lowerBound ?? end), .int(selected?.upperBound ?? end)]])
        case 2: sendRust([[.int(15)]])
        case 3: sendRust([[.int(18)] + place])
        case 4: sendRust([[.int(13), .string(text)]])
        default: break
        }
    }

    @discardableResult
    private func sendRust(_ events: [[Value]], modifiers: UInt32 = 0) -> Bool {
        defer { redraw() }
        guard let data = hostedPage?.send(events, at: .zero, modifiers: modifiers), data.count > 4, events.first?.first != .int(5) else { return false }
        let flags = data[4]
        var answer = RustAnswer(data: data, at: 5)
        if flags & 2 != 0 { _ = Self.copyVisible(answer.string()) }
        if flags & 4 != 0 { _ = runtime.set(slot: answer.number(), .string(answer.string())) }
        if flags & 32 != 0 {
            wakeHostedPage()
            let pickers = rustPickers
            var reports = LoomRustReader(data, start: answer.at)
            for _ in 0..<(reports.count() ?? 0) {
                guard let place = reports.count(), let kind = reports.byte(), let value = reports.value(), pickers.indices.contains(place) else { break }
                switch kind {
                case 1: submit(pickers[place], value.text)
                case 2: pickers[place].style.onChange.map { runtime.perform(action: $0, on: pickers[place], arguments: [value], directInput: false) }
                case 3: keep(pickers[place], value.fields?["code"]?.text ?? "", kind: value.fields?["kind"]?.text ?? "")
                default: change(pickers[place], value)
                }
            }
            hostedPage?.follow(runtime)
        }
        if flags & 64 != 0 { Self.beep() }
        runRustTokenCalls()
        if flags & 8 != 0 { Self.leaveRustField() } else { publishRustField() }
        if flags & 16 != 0 { returned?() }
        return flags & 1 != 0
    }
}

private struct RustAnswer {
    let data: [UInt8]
    var at = 4

    mutating func bytes(_ count: Int) -> [UInt8] {
        defer { at = min(data.count, at + count) }
        return Array(data[at..<min(data.count, at + count)])
    }

    mutating func number() -> Int { bytes(4).reversed().reduce(0) { $0 << 8 | Int($1) } }
    mutating func string() -> String { String(decoding: bytes(number()), as: UTF8.self) }
    mutating func double() -> Double { Double(bitPattern: bytes(8).reversed().reduce(0) { $0 << 8 | UInt64($1) }) }
    mutating func frame() -> CGRect { CGRect(x: double(), y: double(), width: double(), height: double()) }
}
#endif
