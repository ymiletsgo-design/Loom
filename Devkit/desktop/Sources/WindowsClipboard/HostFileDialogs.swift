#if os(Windows) && LOOM_PLATFORM_SERVICES
import CLoomHost
import Foundation
import HostInput
import PlatformServices
import PlatformWindows
import ucrt

final class HostFileDialogs: OpenPanelPhotoPicker {
    static let replies = HostReplies<(UInt32, String)>()
    let choosesFoldersWithFiles = false
    private let panels: DesktopFilePanelRegistry
    private let window: () -> UInt64

    init(window: @escaping () -> UInt64 = { 0 }, deliver: @escaping (@escaping () -> Void) -> Void = WindowsPlatform.onMain) {
        self.window = window
        panels = DesktopFilePanelRegistry(deliver: deliver, observeParentClose: { ($0 as? WindowsParentWindow)?.observeClose($1) })
    }

    func isOpen(over window: AnyObject) -> Bool { panels.isOpen(over: window) }
    func mimeType(forExtension ext: String) -> String? { lookup(ext, isExtension: true) }
    func filenameExtension(forMIMEType type: String) -> String? { lookup(type, isExtension: false) }

    func open(_ request: PlatformOpenPanelRequest, host: PlatformPanelHost, willPresent: ((PlatformPanel) -> Void)?,
              completion: @escaping (PlatformPanelResult<[URL]>) -> Void) -> PlatformPanel {
        panels.present(host: host, willPresent: willPresent, completion: completion) { panel in
            show(["title": request.message, "button": request.prompt, "folder": request.directoryURL?.absoluteString, "extensions": request.allowedFileExtensions,
                  "types": request.allowedContentTypeIdentifiers, "files": request.canChooseFiles, "folders": request.canChooseDirectories,
                  "multiple": request.allowsMultipleSelection], over: host, panel) { $0 }
        }
    }

    func save(_ request: PlatformSavePanelRequest, host: PlatformPanelHost, willPresent: ((PlatformPanel) -> Void)?,
              completion: @escaping (PlatformPanelResult<URL>) -> Void) -> PlatformPanel {
        panels.present(host: host, willPresent: willPresent, completion: completion) { panel in
            show(["save": true, "title": request.message, "button": request.prompt, "folder": request.directoryURL?.absoluteString,
                  "name": request.nameFieldStringValue, "extensions": request.allowedFileExtensions], over: host, panel) { $0.first }
        }
    }

    private func show<Value>(_ request: [String: Any?], over host: PlatformPanelHost, _ panel: DesktopFilePanel<Value>, value: @escaping ([URL]) -> Value?) {
        let parent = if case let .sheet(window) = host { (window as? WindowsParentWindow)?.windowHandle ?? 0 } else { UInt64(0) }
        let id = Self.replies.add { kind, text in
            let urls = text.split(separator: "\n").compactMap { URL(string: String($0)) }
            panel.complete(kind == 2 ? .cancelled : (kind == 1 ? value(urls) : nil).map { .chosen($0) } ?? .failed)
        }
        let started = loom_dialog_show(id, parent == 0 ? window() : parent, HostWebText.json(request.compactMapValues { $0 }) ?? "") { id, kind, text in
            HostFileDialogs.replies.answer(id, (kind, String(cString: text)))
        }
        if started { panel.setCancelHandler { loom_dialog_cancel(id) } } else { Self.replies.answer(id, (3, "")) }
    }

    private func lookup(_ text: String, isExtension: Bool) -> String? {
        guard !text.utf8.contains(0), let value = loom_file_association(text, isExtension, { ucrt._strdup($0) }) else { return nil }
        defer { ucrt.free(value) }
        return String(cString: value)
    }
}
#endif
