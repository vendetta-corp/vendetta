import Foundation
import UserNotifications
import VendettaKit

/// The notifications iOS still shows that are done with: a chat read up to a
/// message, here or on another device, or a question or approval answered.
/// The server sends a clear push to every device (`aps.badge` and `clear`);
/// the app also removes them itself as reads and answers reach it.
enum DeliveredNotices {
    /// One clear: a chat's notices up to `upto`, or the one for `message`.
    struct Clear: Equatable {
        var topic: String?
        var upto: String?
        var message: String?
    }

    /// A clear push's `clear` list.
    static func parse(_ value: Any?) -> [Clear] {
        (value as? [[String: Any]] ?? []).map { entry in
            Clear(
                topic: entry["topic"] as? String,
                upto: entry["upto"] as? String,
                message: entry["message"] as? String)
        }
    }

    /// Whether a delivered notice, by its payload, is one `clear` removes (`crates/kit/src/push.rs`).
    static func matches(_ info: [AnyHashable: Any], _ clear: Clear) -> Bool {
        pushCleared(
            topic: info["topic"] as? String, message: info["message"] as? String, clearTopic: clear.topic,
            upto: clear.upto, clearMessage: clear.message)
    }

    /// Only those `sent` says are from the computer whose ids `clears` names, by the worker the notice names.
    static func remove(_ clears: [Clear], sent: @escaping @Sendable (String?) -> Bool) {
        guard !clears.isEmpty else { return }
        let center = UNUserNotificationCenter.current()
        center.getDeliveredNotifications { delivered in
            let done = delivered.filter { notice in
                let info = notice.request.content.userInfo
                return sent(info["worker"] as? String) && clears.contains { matches(info, $0) }
            }
            if !done.isEmpty { center.removeDeliveredNotifications(withIdentifiers: done.map(\.request.identifier)) }
        }
    }
}
