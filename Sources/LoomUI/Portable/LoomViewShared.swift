import CLoomBridge
import Foundation
import LoomApp; import LoomCore
import LoomNavigation

public func delay(_ delay: Double, onQueue queue: DispatchQueue = .main, closure: @escaping () -> Void) {
    queue.asyncAfter(deadline: .now() + delay, execute: closure)
}

extension LoomSpinnerBinding {
    public static var presentToast: ((LoomHostWindow, Bool, @escaping () -> Void) -> (() -> Void)?)?
}

#if LOOM_PORTABLE
extension LoomView: LoomSecretFieldHost, LoomPageView {}
#endif

public extension LoomPlatformView {
    static var isReplacingAppearance: Bool { LoomAppearance.isChanging }

    static var busyLoadingText = "Loading"
    static var busyDoneText = "Done"
    static var buttonPointer = false
    static var buttonFeedback = false
    static var buttonHoverFallback = true
    package static var buttonFeedbackFlags: Int { (buttonFeedback ? 16384 | (buttonHoverFallback ? 32768 : 0) : 0) | (allowsPressScaling ? 0 : 2097152) }
    static var allowsPressScaling = true
    package static var scheduleLongPressWork: (TimeInterval, DispatchWorkItem) -> Void = { delay, item in
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: item)
    }
    static var showsRedraws = LoomRedrawMarks.shownAtStart { didSet { if showsRedraws != oldValue { LoomRedrawMarks.show(showsRedraws) } } }
    @_spi(LoomTools) static var appIsActive: () -> Bool = { input.isActive }
}

#if LOOM_PORTABLE
public extension LoomView {
    func startSources() {
        runtime.activateSources()
    }

    func loomRuntime(_ runtime: LoomRustSession, emitted name: String, args: [Value]) {
        onEmit?(name, args)
    }

    @discardableResult
    func handle(_ name: String, _ arguments: [Value] = [], directInput: Bool = false) -> Bool {
        let handled = runtime.handle(name, arguments, directInput: directInput)
        if handled, !committed || presentationUpdate != nil || runtime.awaitsFlush || hasPendingUpdate || heldRows.needsPlacement { updateNow() }
        return handled
    }

    func publish(_ name: String, _ value: Value) {
        if Thread.isMainThread {
            runtime.set(name, value)
        } else {
            runtime.publish(name, value)
        }
    }

    var activeElementRect: CGRect? { activeElement.map { rect(of: $0) } }
    func update(context: LoomUIContext, document: Document?) { update(context: context, document: document, bindLazyRowResources: nil) }
    func reload(context: LoomUIContext, document: Document) { reload(context: context, document: document, bindLazyRowResources: nil) }

    func update(context: LoomUIContext, document: Document?, bindLazyRowResources: ((LoomView) -> Void)?) {
        guard !runtime.isPreparingLazyRowResource, !isRetiringRuntime, !rowRetirement.holds((context, document, bindLazyRowResources)) else { return }
        let next = document ?? runtime.document
        if next == runtime.document {
            refreshContext(context, documentWasExplicit: document != nil)
        } else {
            let retired = scrollReplies.detach()
            replaceDocument(next, context: context, bindLazyRowResources: bindLazyRowResources)
            for entry in retired { entry.finish(false) }
        }
    }

    func performPresentationUpdate(_ changes: () -> Void) {
        guard presentationUpdate == nil else {
            changes()
            return
        }
        presentationUpdate = (nil, false)
        changes()
        guard let pending = presentationUpdate else { return }
        presentationUpdate = nil
        let before = renderPasses
        if let theme = pending.theme { self.theme = theme }
        if pending.renders, renderPasses == before { updateNow() }
    }

    func updateNow(quietAppears: Bool) {
        guard quietAppears else {
            updateNow()
            return
        }
        performQuietAppears { updateNow() }
    }

    func updateNow(preservingScrollOffsetOf scroll: Element) {
        preparePreservedScrollOffset(scroll)
        updateNow()
    }

    func setPlaybackActive(_ active: Bool) {
        guard playbackActive != active else { return }
        playbackActive = active
        if !active { releasePointerLock() }
        if active {
            runtime.activateSources()
        } else {
            runtime.suspendSources()
        }
        refreshInlinePlayback()
    }

    func setScrollInsets(top: CGFloat, bottom: CGFloat) {
        scrollInsets = (top, bottom); if committed, applyScrollInsets() { updateNow() }
    }

    func invalidateMedia(_ matching: (String) -> Bool) {
        invalidateMediaSizes(childSlots.compactMap { matching($0.style.image) ? .string($0.style.image) : nil })
        if committed { updateNow() }
    }

    @discardableResult
    func bindLazyRowResources(to target: Element? = nil, prepare: @escaping (LoomLazyRowLifetime, Value) -> Void,
                              retire: @escaping (LoomLazyRowLifetime) -> Void) -> Bool {
        guard !isRetiringRuntime, trust == .app, let list = target ?? (pageLists.count == 1 ? pageLists.first : nil),
              runtime.bindLazyRowResources(to: list, prepare: prepare, retire: retire) else { return false }
        return true
    }

    func secretField(_ name: String) -> LoomSecretField {
        if let field = secretFields[name] { return field }
        let field = LoomSecretField()
        bindSecretField(name, field)
        return field
    }

    func element(withId id: String) -> Element? {
        element(id: id)
    }

    func textInputResponder(id: String) -> LoomPlatformResponder? {
        updateIfPending()
        guard let element = element(id: id) else { return nil }
        if let responder = slots?.focusTarget(of: pageSlot(element) ?? element) { return responder }
        return LoomInputLookup.input(at: element).map(inputTarget(of:))
    }

    func firstTextInputResponder() -> LoomPlatformResponder? {
        guard hasTextInput, let focusHandle, let next = nextTab(.string("editor"), focusHandle) else { return nil }
        return inputTarget(of: next.element)
    }

    func setInteractionHidden(_ hidden: Bool, id: String) {
        if hidden { holdInteraction(true, id: id) } else { releaseInteraction(id: id) }
    }

    func interactionView(id: String) -> LoomPlatformView? {
        interactionView(id: id, capturesSnapshot: true)
    }

    func nativeView(id: String) -> LoomPlatformView? { element(id: id).flatMap(nativeView(for:)) }

    @discardableResult
    func releaseNative(id: String) -> LoomPlatformView? { element(id: id).flatMap(releaseNative(for:)) }

    @discardableResult
    func releaseNativeControl(id: String) -> LoomNativeControl? { element(id: id).flatMap(releaseNativeControl(for:)) }

    func scroll(_ element: Element, by dy: CGFloat) {
        scrollByUser(element, by: dy)
    }

    func setGradientSpace(_ name: String, offset: CGFloat, color: @escaping (CGFloat) -> LoomColor) {
        gradientSpaceStore.set(name, offset: offset, color: color)
        gradientSpaceDidChange(name)
    }

    func removeGradientSpace(_ name: String) {
        if gradientSpaceStore.remove(name) { gradientSpaceDidChange(name) }
    }

    @discardableResult
    func scroll(id: String, toOffset y: CGFloat, animated: Bool, duration: Double = 0.35, timing: LoomTiming? = nil, completion: ((Bool) -> Void)? = nil) -> Bool {
        updateIfPending()
        guard let scroll = scrollElement(id: id) else { return false }
        self.scroll(scroll, toOffset: y, animated: animated, duration: duration, timing: timing, completion: completion)
        return true
    }
}
extension LoomView {
    package var hearsPointer: Bool { tracksPointerInActiveApp ? Self.appIsActive() : window?.isKeyWindow != false }

    package func isInteractive(_ element: Element) -> Bool {
        element.isInteractive(nativeKinds: nativeKinds)
    }

    func nativeChanged(_ element: Element, _ value: Value) {
        let apply = { LoomNativeControlChange.apply(value, to: element, in: self.runtime) { self.tapPointArguments($0, nil) } }
        if LoomNativeControlChange.flushes(element) {
            flushingNativeChange(apply)
        } else {
            apply()
        }
    }

    func publishFocusedField() {
        FocusPlan.publish(focusedInputElement, after: publishedFocusedField, in: runtime) { publishedFocusedField = $0 }
    }

    func resumeRetiredRowUpdate() {
        rowRetirement.resume { update(context: $0.context, document: $0.document, bindLazyRowResources: $0.binder) }
    }

    private func invalidateMediaSizes(_ names: [Value]) {
        let page = names.isEmpty ? nil : runtime.pageSession ?? layoutEngine.hostedSession
        if page?.request([.string("mediaChanged"), .list(names)]) != nil { page?.dirty = true } else { layoutEngine.mediaGeneration &+= 1 }
    }

    func childDocumentsChanged(from old: [String: LoomChildDocument]) {
        syncChildDocumentHooks()
        let changes = LoomChildDocumentChanges.compare(old, childDocuments)
        guard !changes.isEmpty else { return }
        invalidateMediaSizes(changes.keys.map(Value.string))
        pendingChildViews = .init()
        for element in childSlots where changes[element.style.image] != nil { slots?.unmount(element) }
        if committed { updateNow() }
    }

    func observeVisibleRect() {
        guard visibleRects.restart(attached: window != nil, hasCallback: observesVisibleRect) else { return }
        let report: () -> Void = { [weak self] in self?.reportVisibleRect() }
        for view in sequence(first: self as LoomPlatformView, next: \.superview) {
            visibleRects.observers.append(NotificationCenter.default.observe(LoomPlatformView.frameDidChangeNotification, of: view, report))
        }
        reportVisibleRect()
    }
    func reportVisibleRect() {
        guard window != nil, observesVisibleRect else { return }
        let rect = visibleRect
        guard visibleRects.update(rect) else { return }
        onVisibleRectChange?(rect)
        visibleRectDidChange()
    }

    var interactionRoot: Element { runtime.root }
    var interactionBounds: CGRect { bounds }
    func interactionElement(_ id: String) -> Element? { element(id: id) }
    func makeInteractionProxy(_ id: String) -> LoomInteractionView { LoomInteractionView(host: self, elementId: id) }

    func attachInteractionProxy(_ proxy: LoomInteractionView) {
        if proxy.superview !== self { addSubview(proxy, positioned: .below, relativeTo: nil) }
    }
}
#endif
