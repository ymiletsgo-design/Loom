#if os(Windows) && LOOM_PLATFORM_SERVICES
import CLoomHost
import Foundation
import PlatformServices

enum HostNotificationError: Error { case refused }

final class HostNotifications: PlatformNotifications {
    private static let shared = HostNotifications()
    private static let connection: UInt32 = 1
    private static var listed: [UInt64] = []

    weak var delegate: PlatformNotificationsDelegate?
    private let queue = DispatchQueue(label: "org.telegram.loom.notifications")
    private var replies: [String: PlatformNotificationReplyAction] = [:]
    private var notifications: [UInt64: PlatformDeliveredNotification] = [:]

    static func connect(app: String, name: String, icon: String? = nil) -> HostNotifications? {
        loom_toasts_connect(app, name, icon ?? "") { ticket, answer, text in
            HostNotifications.shared.receive(ticket, answer, String(cString: text))
        } ? shared : nil
    }

    var isSupported: Bool { loom_toasts_setting() != 0 }

    func setCategories(_ categories: [PlatformNotificationCategory]) {
        queue.async { [self] in
            loom_toasts_clear()
            replies = Dictionary(categories.compactMap { category in category.reply.map { (category.identifier, $0) } }, uniquingKeysWith: { $1 })
        }
    }

    func requestAuthorization(_ completion: @escaping (Bool) -> Void) { authorizationStatus { completion($0 == .authorized) } }
    func soundsEnabled(_ completion: @escaping (Bool) -> Void) { requestAuthorization(completion) }
    func authorizationStatus(_ completion: @escaping (PlatformNotificationAuthorization) -> Void) {
        queue.async {
            let setting = loom_toasts_setting()
            WindowsPlatform.onMain { completion(setting == 1 ? .authorized : setting == 2 ? .denied : .unsupported) }
        }
    }

    func post(_ request: PlatformNotificationRequest, completion: ((Error?) -> Void)?) {
        queue.async { [self] in
            let ticket = show(request)
            let notification = PlatformDeliveredNotification(identifier: request.identifier, userInfo: request.userInfo)
            if ticket != 0 { notifications[ticket] = notification }
            WindowsPlatform.onMain { [self] in
                if ticket != 0 { delegate?.platformNotificationDelivered(notification) }
                completion?(ticket == 0 ? HostNotificationError.refused : nil)
            }
        }
    }

    func delivered(_ completion: @escaping ([PlatformDeliveredNotification]) -> Void) {
        queue.async { [self] in
            Self.listed = []
            loom_toasts_list { HostNotifications.listed.append($0) }
            let items = Self.listed.compactMap { notifications[$0] }
            WindowsPlatform.onMain { completion(items) }
        }
    }

    func pending(_ completion: @escaping ([PlatformDeliveredNotification]) -> Void) { WindowsPlatform.onMain { completion([]) } }
    func removePending(identifiers: [String]) {}
    func removeDelivered(identifiers: [String]) {
        queue.async {
            let bytes: [UInt8] = identifiers.flatMap { $0.utf8 + [0xFF] }
            loom_notifications_remove(loom_notifications_remove_delivered, Self.connection, bytes, bytes.count)
        }
    }

    private func show(_ request: PlatformNotificationRequest) -> UInt64 {
        func text(_ value: String) -> String { value.replacingOccurrences(of: "\0", with: "", options: .literal) }
        let account = request.userInfo["accountId"] as? Int64, reply = request.categoryIdentifier.flatMap { replies[$0] }
        let sound = request.soundName.map { $0.utf8.contains(0) ? "" : $0 }
        let image = request.image, pixels = [UInt8](image?.pixels?.premultipliedRGBA ?? Data())
        return loom_post_toast(account != nil, account ?? 0, request.identifier, text(request.title), text(request.subtitle ?? ""), text(request.body),
                               sound, request.dismissButtonTitle.map(text), reply.map { text($0.buttonTitle) }, text(reply?.placeholder ?? ""),
                               UInt32(clamping: image?.width ?? 0), UInt32(clamping: image?.height ?? 0), pixels, pixels.count)
    }

    private func receive(_ ticket: UInt64, _ answer: LoomToastAnswer, _ text: String) {
        queue.async { [self] in
            guard let notification = notifications.removeValue(forKey: ticket) else { return }
            let response: PlatformNotificationResponse? = switch answer {
            case .opened: .opened
            case .dismissed: .dismissedWithButton
            case .replied: .replied(text)
            case .forgotten: nil
            }
            guard let response else { return }
            WindowsPlatform.onMain { [self] in delegate?.platformNotification(notification, didReceive: response) }
        }
    }
}
#endif
