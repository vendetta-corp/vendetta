import Foundation
import LiveActivity
import MuxscopeKit

#if canImport(ActivityKit)
import ActivityKit
#endif

/// The Live Activities this phone shows, as the server needs them: the
/// push-to-start token that lets it start one while the app is closed, and
/// each activity's key and update token. `frame` is the `live` frame, sent on
/// every connect and whenever any of them changes; the server starts,
/// updates, and ends the activities, the app never does.
@MainActor
final class LiveActivities {
    private var startToken: String?
    private var watched: Set<String> = []
    private var changed: (() -> Void)?

    /// Starts watching; `changed` runs whenever the frame would differ.
    func begin(changed: @escaping () -> Void) {
        guard self.changed == nil else { return }
        self.changed = changed
        #if canImport(ActivityKit)
            if #available(iOS 17.2, *) {
                Task { @MainActor in
                    for await token in Activity<MuxscopeActivity>.pushToStartTokenUpdates {
                        startToken = Self.hex(token)
                        self.changed?()
                    }
                }
            }
            for activity in Activity<MuxscopeActivity>.activities { watch(activity) }
            Task { @MainActor in
                for await activity in Activity<MuxscopeActivity>.activityUpdates { watch(activity) }
            }
        #endif
    }

    /// `{type: "live", start?, activities: [{key, token?}]}`: every activity
    /// still showing, active or stale.
    var frame: JSON {
        var frame: [String: JSON] = ["type": "live", "activities": .array(activities)]
        if let startToken { frame["start"] = .string(startToken) }
        return .object(frame)
    }

    private var activities: [JSON] {
        #if canImport(ActivityKit)
            return Activity<MuxscopeActivity>.activities
                .filter { $0.activityState == .active || $0.activityState == .stale }
                .map { activity in
                    var entry: [String: JSON] = ["key": .string(activity.attributes.key)]
                    if let token = activity.pushToken { entry["token"] = .string(Self.hex(token)) }
                    return .object(entry)
                }
        #else
            return []
        #endif
    }

    #if canImport(ActivityKit)
        private func watch(_ activity: Activity<MuxscopeActivity>) {
            guard watched.insert(activity.id).inserted else { return }
            changed?()
            Task { @MainActor in
                for await _ in activity.pushTokenUpdates { self.changed?() }
            }
            Task { @MainActor in
                for await state in activity.activityStateUpdates {
                    self.changed?()
                    if state == .ended || state == .dismissed { break }
                }
            }
        }
    #endif

    static func hex(_ data: Data) -> String { data.map { String(format: "%02x", $0) }.joined() }
}
