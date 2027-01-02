#if os(Windows) && LOOM_PLATFORM_SERVICES
import Foundation
import HostInput
import PlatformServices
import PlatformWindows
import XCTest
@testable import WindowsClipboard

final class NotificationTests: XCTestCase {
    func testThePlatformInstallsTheNotificationCenter() throws {
        let previous = Platform.current
        defer { Platform.install(previous) }
        WindowsPlatform.install()
        guard let center = HostNotifications.connect(app: "another", name: "Another") else { throw XCTSkip("this session has no notifications") }
        XCTAssertTrue(Platform.current.notifications === center)
        let answered = expectation(description: "answered")
        answered.expectedFulfillmentCount = 3
        center.authorizationStatus { [supported = center.isSupported] in
            XCTAssertEqual(supported, $0 != .unsupported)
            answered.fulfill()
        }
        for list in [center.delivered, center.pending] {
            list {
                XCTAssertTrue(Thread.isMainThread && $0.isEmpty)
                answered.fulfill()
            }
        }
        wait(for: [answered], timeout: 20)
    }

    func testAnotherProviderKeepsItsNotifications() {
        XCTAssertTrue(WindowsPlatform(FakeOwner()).notifications === Platform.current.notifications)
    }

    func testNotificationsInADesktopSession() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["LOOM_NOTIFICATION_SMOKE"] == "1")
        let previous = Platform.current
        defer { Platform.install(previous) }
        WindowsPlatform.install()
        let center = Platform.current.notifications
        let delegate = Log()
        center.delegate = delegate
        let reply = PlatformNotificationReplyAction(identifier: "reply", title: "Reply", buttonTitle: "Send", placeholder: "Message")
        center.setCategories([PlatformNotificationCategory(identifier: "message", reply: reply)])

        let desktop = (0..<3).reduce(URL(fileURLWithPath: #filePath)) { path, _ in path.deletingLastPathComponent() }
        let script = try XCTUnwrap(HostPasteboard.windowsPath(desktop.appendingPathComponent("windows/notifications.ps1")))
        func drive(_ step: String, _ title: String, _ text: String = "") throws {
            let task = Process()
            task.executableURL = URL(fileURLWithPath: #"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"#)
            task.arguments = ["-NoProfile", "-ExecutionPolicy", "RemoteSigned", "-File", script, step, title] + (text.isEmpty ? [] : [text])
            try task.run()
            task.waitUntilExit()
            XCTAssertEqual(task.terminationStatus, 0, "\(step) \(title)")
        }
        func post(_ identifier: String, _ title: String, account: Int64 = 1) {
            let posted = expectation(description: title)
            let request = PlatformNotificationRequest(identifier: identifier, title: title, body: "1 < 2 & 3 🦋", categoryIdentifier: "message",
                                                      userInfo: ["accountId": account], dismissButtonTitle: "Ignore")
            center.post(request) { error in
                XCTAssertNil(error)
                posted.fulfill()
            }
            wait(for: [posted], timeout: 20)
        }
        func check(_ step: String, delivered: [String], log: [String]) {
            var identifiers: [String] = []
            let listed = expectation(description: step)
            center.delivered {
                identifiers = $0.map(\.identifier)
                listed.fulfill()
            }
            wait(for: [listed], timeout: 10)
            print("notification smoke: \(step): delivered \(identifiers), events \(delegate.log)")
            XCTAssertEqual(identifiers, delivered, step)
            XCTAssertEqual(delegate.log, log, step)
            delegate.log = []
        }
        func respond(_ step: String, _ title: String, _ text: String = "") throws {
            let received = expectation(description: step)
            delegate.onResponse = { received.fulfill() }
            try drive(step, title, text)
            wait(for: [received], timeout: 10)
        }

        let allowed = expectation(description: "allowed")
        center.requestAuthorization {
            XCTAssertTrue($0)
            allowed.fulfill()
        }
        wait(for: [allowed], timeout: 10)

        post("m1", "Первое")
        try drive("shown", "Первое", ProcessInfo.processInfo.environment["LOOM_NOTIFICATION_SHOT"] ?? "")
        check("post", delivered: ["m1"], log: ["delivered m1"])
        post("m1", "Второе")
        try drive("shown", "Второе")
        try drive("gone", "Первое")
        check("replace", delivered: ["m1"], log: ["delivered m1"])
        post("m1", "Второе")
        try drive("shown", "Второе")
        check("repeat", delivered: ["m1"], log: ["delivered m1"])
        try respond("click", "Второе")
        check("click", delivered: [], log: ["opened m1"])

        post("m2", "Третье")
        try drive("shown", "Третье")
        center.removeDelivered(identifiers: ["m2"])
        try drive("gone", "Третье")
        check("remove", delivered: [], log: ["delivered m2"])

        post("m3", "Четвёртое")
        try respond("reply", "Четвёртое", "да 👋 <&>")
        check("reply", delivered: [], log: ["delivered m3", "replied(\"да 👋 <&>\") m3"])
        post("m4", "Пятое")
        try respond("dismiss", "Пятое")
        check("dismiss", delivered: [], log: ["delivered m4", "dismissedWithButton m4"])

        post("m5", "Шестое")
        try drive("center-clear", "Шестое")
        check("cleared by the user", delivered: [], log: ["delivered m5"])
        post("m6", "Седьмое")
        try respond("center-click", "Седьмое")
        check("click in the center", delivered: [], log: ["delivered m6", "opened m6"])
        post("m7", "Восьмое")
        post("m7", "Девятое", account: 2)
        try respond("center-reply", "Девятое", "из центра")
        check("reply in the center", delivered: ["m7"], log: ["delivered m7", "delivered m7", "replied(\"из центра\") m7"])
        center.removeDelivered(identifiers: ["m7"])
        check("remove the last", delivered: [], log: [])
    }
}

private final class Log: PlatformNotificationsDelegate {
    var log: [String] = []
    var onResponse: (() -> Void)?

    func platformNotificationDelivered(_ notification: PlatformDeliveredNotification) { log.append("delivered " + notification.identifier) }

    func platformNotification(_ notification: PlatformDeliveredNotification, didReceive response: PlatformNotificationResponse) {
        log.append("\(response) " + notification.identifier)
        onResponse?()
    }
}
#endif
