import Foundation
import LiveActivity
import MuxscopeKit
import UIKit

#if canImport(ActivityKit)
import ActivityKit
#endif

/// The Live Activities this phone shows, as the server needs them: the
/// push-to-start token that lets it start one while the app is closed, and
/// each activity's key and update token. `frame` is the `live` frame, sent on
/// every connect and whenever any of them changes. The server updates and
/// ends the activities; the app starts the status one itself while it is in
/// the foreground and none runs, which needs no push, and keeps only one.
@MainActor
final class LiveActivities {
    private var startToken: String?
    private var watched: Set<String> = []
    private var changed: (() -> Void)?
    /// What the app has seen, for the frame's `info`: whether the token stream
    /// ever yielded, and the last local start's outcome.
    private var startTokenSeen = false
    private var lastRequest: String?

    /// The device's switch for the status activity, in Settings; on by default.
    static let statusKey = "liveStatus"
    var statusOn: Bool { UserDefaults.standard.object(forKey: Self.statusKey) as? Bool ?? true }

    /// Turns the status activity on or off for this device: off ends it here,
    /// and the next frame tells the server to stop starting it.
    func setStatus(_ on: Bool) {
        UserDefaults.standard.set(on, forKey: Self.statusKey)
        #if canImport(ActivityKit)
            if !on {
                for activity in Activity<MuxscopeActivity>.activities where activity.attributes.kind == .status {
                    Task { await activity.end(nil, dismissalPolicy: .immediate) }
                }
            }
        #endif
        changed?()
    }

    /// Whether iOS lets Muxscope show Live Activities, and update them often.
    static var system: (enabled: Bool, frequent: Bool) {
        #if canImport(ActivityKit)
            let authorization = ActivityAuthorizationInfo()
            return (authorization.areActivitiesEnabled, authorization.frequentPushesEnabled)
        #else
            return (false, false)
        #endif
    }

    /// Starts watching; `changed` runs whenever the frame would differ.
    func begin(changed: @escaping () -> Void) {
        guard self.changed == nil else { return }
        self.changed = changed
        #if canImport(ActivityKit)
            if #available(iOS 17.2, *) {
                Task { @MainActor in
                    for await token in Activity<MuxscopeActivity>.pushToStartTokenUpdates {
                        startToken = Self.hex(token)
                        startTokenSeen = true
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

    /// `{type: "live", start?, activities: [{key, token?}], status, info}`: every
    /// activity still showing, active or stale, and what the server logs to
    /// tell why nothing starts: never a token.
    var frame: JSON {
        var frame: [String: JSON] = [
            "type": "live", "activities": .array(activities), "status": .bool(statusOn), "info": .object(info),
        ]
        if let startToken { frame["start"] = .string(startToken) }
        return .object(frame)
    }

    private var info: [String: JSON] {
        var info: [String: JSON] = [
            "os": .string(UIDevice.current.systemVersion),
            "start_token": .bool(startToken != nil),
            "start_token_seen": .bool(startTokenSeen),
        ]
        if let lastRequest { info["request"] = .string(lastRequest) }
        #if canImport(ActivityKit)
            let authorization = ActivityAuthorizationInfo()
            info["enabled"] = .bool(authorization.areActivitiesEnabled)
            info["frequent"] = .bool(authorization.frequentPushesEnabled)
            info["push_to_start"] = .bool({ if #available(iOS 17.2, *) { true } else { false } }())
        #endif
        return info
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

    /// Starts the status activity with `content` when none runs, and ends all
    /// but the newest when the server's start and this one crossed. Only in
    /// the foreground, where iOS lets an app start one.
    func ensureStatus(_ content: LiveContent) {
        #if canImport(ActivityKit)
            let running = Activity<MuxscopeActivity>.activities
                .filter { $0.attributes.kind == .status && ($0.activityState == .active || $0.activityState == .stale) }
                .sorted { Self.started($0.attributes.key) > Self.started($1.attributes.key) }
            for extra in running.dropFirst() {
                Task { await extra.end(nil, dismissalPolicy: .immediate) }
            }
            guard running.isEmpty, statusOn else { return }
            guard ActivityAuthorizationInfo().areActivitiesEnabled else {
                lastRequest = "disabled"
                changed?()
                return
            }
            let key = "status@\(Int64(Date().timeIntervalSince1970 * 1000))"
            do {
                let activity = try Activity.request(
                    attributes: MuxscopeActivity(kind: .status, key: key),
                    content: ActivityContent(state: content, staleDate: nil, relevanceScore: 50),
                    pushType: .token)
                lastRequest = "started"
                watch(activity)
            } catch {
                // The error's kind only: never content or tokens.
                lastRequest = "failed: \(String(describing: type(of: error))) \((error as NSError).code)"
            }
            changed?()
        #endif
    }

    private static func started(_ key: String) -> Int64 {
        key.split(separator: "@").last.flatMap { Int64($0) } ?? 0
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

    /// The status activity's first content, from the chats the app holds,
    /// until the server's first update counts the Overview's lanes:
    /// `project` names each chat's project and colour.
    static func status(_ topics: [Topic], project: (Topic) -> (name: String, color: Int?)) -> LiveContent {
        let live = topics.filter { $0.state != .exited }
        let asking = live.filter { $0.state.needsAttention }
        let working = live.filter { $0.state == .running || $0.state == .starting }
        var rows: [LiveContent.ProjectRow] = []
        for topic in asking + working {
            let (name, color) = project(topic)
            let index = rows.firstIndex { $0.name == name } ?? {
                rows.append(.init(name: String(name.prefix(32)), color: color, needs: 0, working: 0))
                return rows.count - 1
            }()
            if topic.state.needsAttention { rows[index].needs += 1 } else { rows[index].working += 1 }
        }
        rows.sort { ($0.needs, $0.needs + $0.working) > ($1.needs, $1.needs + $1.working) }
        let shown = Array(rows.prefix(4))
        return LiveContent(
            title: shown.first.map { $0.name } ?? "All quiet",
            summary: .init(needs: asking.count, working: working.count),
            projects: shown, more: rows.count > shown.count ? rows.count - shown.count : nil,
            topic: asking.first?.id ?? working.first?.id)
    }
}
