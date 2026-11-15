import Foundation
import UserNotifications

/// The notifications iOS still shows that are done with: a chat read up to a
/// message, here or on another device, or a question or approval answered.
/// The server sends a clear push to every device (`aps.badge` and `clear`);
/// the app also removes them itself as reads and answers reach it.
enum DeliveredNotices {
    /// One clear: a chat's notices up to `upto`, or the one for `message`.
    struct Clear: Equatable {
        var topic: String?
        var upto: UInt64?
        var message: String?
    }

    /// A clear push's `clear` list.
    static func parse(_ value: Any?) -> [Clear] {
        (value as? [[String: Any]] ?? []).map { entry in
            Clear(
                topic: entry["topic"] as? String,
                upto: (entry["upto"] as? String).flatMap(UInt64.init),
                message: entry["message"] as? String)
        }
    }

    /// Whether a delivered notice, by its payload, is one `clear` removes.
    static func matches(_ info: [AnyHashable: Any], _ clear: Clear) -> Bool {
        guard info["topic"] as? String == clear.topic else { return false }
        let message = info["message"] as? String
        if let wanted = clear.message { return message == wanted }
        guard let upto = clear.upto else { return false }
        // A notice that names no message is the chat's older kind: it goes with the chat.
        return message.flatMap(UInt64.init).map { $0 <= upto } ?? true
    }

    static func remove(_ clears: [Clear]) {
        guard !clears.isEmpty else { return }
        let center = UNUserNotificationCenter.current()
        center.getDeliveredNotifications { delivered in
            let done = delivered.filter { notice in
                let info = notice.request.content.userInfo
                return clears.contains { matches(info, $0) }
            }
            if !done.isEmpty { center.removeDeliveredNotifications(withIdentifiers: done.map(\.request.identifier)) }
        }
    }
}
