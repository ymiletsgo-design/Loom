#if os(Windows) && LOOM_PLATFORM_SERVICES
import CLoomHost
import Foundation
import HostInput
import PlatformServices
import PlatformWindows

final class HostShare: DesktopShareTransport {
    private static let replies = HostReplies<Bool>()

    func showShareUI(_ request: DesktopShareRequest, for window: AnyObject, completion: @escaping (Bool) -> Void) {
        let items = request.items.map {
            switch $0 {
            case let .text(text): ["text", text]
            case let .uri(url): ["uri", url.absoluteString]
            case let .file(url): ["file", url.absoluteString]
            }
        }
        let id = Self.replies.add(completion)
        let windowHandle = (window as? WindowsParentWindow)?.windowHandle ?? 0
        let shown = loom_share_show(id, windowHandle, HostWebText.json(["items": items]) ?? "") { id, shared in
            WindowsPlatform.onMain { HostShare.replies.answer(id, shared) }
        }
        if !shown { Self.replies.answer(id, false) }
    }
}
#endif
