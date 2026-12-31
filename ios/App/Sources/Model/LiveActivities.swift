import Foundation
import LiveActivity
import VendettaKit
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
                for activity in Activity<VendettaActivity>.activities where activity.attributes.kind == .status {
                    Task { await activity.end(nil, dismissalPolicy: .immediate) }
                }
            }
        #endif
        changed?()
    }

    /// Whether iOS lets Vendetta show Live Activities, and update them often.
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
                    for await token in Activity<VendettaActivity>.pushToStartTokenUpdates {
                        startToken = Self.hex(token)
                        startTokenSeen = true
                        self.changed?()
                    }
                }
            }
            // Command mode never outlives the app: one left from before is stale.
            for activity in Activity<VendettaActivity>.activities where activity.attributes.kind == .command {
                Task { await activity.end(nil, dismissalPolicy: .immediate) }
            }
            for activity in Activity<VendettaActivity>.activities { watch(activity) }
            Task { @MainActor in
                for await activity in Activity<VendettaActivity>.activityUpdates { watch(activity) }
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
            // Command mode's is the app's own: the server never pushes to it.
            return Activity<VendettaActivity>.activities
                .filter { $0.attributes.kind != .command }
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
            let running = Activity<VendettaActivity>.activities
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
                    attributes: VendettaActivity(kind: .status, key: key),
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
        private func watch(_ activity: Activity<VendettaActivity>) {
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

    // MARK: Command mode

    /// Command mode's activity ended on the phone (swiped away, or by iOS).
    var commandEnded: (() -> Void)?
    private var lastCommand: LiveContent?
    private var nextCommand: LiveContent?
    private var updatingCommand = false

    /// Command mode's activity is on the lock screen.
    var commandShowing: Bool {
        #if canImport(ActivityKit)
            Activity<VendettaActivity>.activities.contains {
                $0.attributes.kind == .command && $0.activityState == .active
            }
        #else
            false
        #endif
    }

    /// Starts command mode's activity, or updates the one running: started
    /// here with no push token, since only the app updates it.
    func command(_ content: LiveContent) {
        guard content != lastCommand else { return }
        lastCommand = content
        #if canImport(ActivityKit)
            let running = Activity<VendettaActivity>.activities.filter {
                $0.attributes.kind == .command && $0.activityState == .active
            }
            if let activity = running.first {
                // One update at a time, the newest content last.
                nextCommand = content
                guard !updatingCommand else { return }
                updatingCommand = true
                Task { @MainActor in
                    while let next = self.nextCommand {
                        self.nextCommand = nil
                        await activity.update(ActivityContent(state: next, staleDate: nil, relevanceScore: 100))
                    }
                    self.updatingCommand = false
                }
                return
            }
            guard ActivityAuthorizationInfo().areActivitiesEnabled else { return }
            let key = "command@\(Int64(Date().timeIntervalSince1970 * 1000))"
            guard
                let activity = try? Activity.request(
                    attributes: VendettaActivity(kind: .command, key: key),
                    content: ActivityContent(state: content, staleDate: nil, relevanceScore: 100), pushType: nil)
            else { return }
            Task { @MainActor in
                for await state in activity.activityStateUpdates where state == .ended || state == .dismissed {
                    if self.lastCommand != nil { self.commandEnded?() }
                    break
                }
            }
        #endif
    }

    /// Command mode ended: its activity goes at once.
    func endCommand() {
        lastCommand = nil
        #if canImport(ActivityKit)
            for activity in Activity<VendettaActivity>.activities where activity.attributes.kind == .command {
                Task { await activity.end(nil, dismissalPolicy: .immediate) }
            }
        #endif
    }

    static func hex(_ data: Data) -> String { data.map { String(format: "%02x", $0) }.joined() }

    /// The status activity's first content, from the chats the app holds, until the server's first update,
    /// and counted as the server counts it: a muted agent too, but not a muted one out of usage, nor a chat
    /// snoozed or settled, nor a group: its agents count in their own chats. It holds no answers: the server's update brings them. A tap opens the longest
    /// wait, by `active`, a chat's last activity; else the working agent active last.
    static func status(_ topics: [Topic], now: Date = Date(), active: (Topic) -> Int64) -> LiveContent {
        let at = Int64(now.timeIntervalSince1970 * 1000)
        let live = topics.filter { $0.groupChat == nil && $0.state != .exited && $0.settled == nil && ($0.snoozedUntilMs ?? 0) <= at }
        let asking = live.filter { $0.state.needsAttention }
        let limited = live.filter { $0.state == .limited && !$0.muted }
        let working = live.filter { $0.state.working }
        let summary = LiveContent.Summary(
            needs: asking.count + limited.count, working: working.count,
            approvals: asking.filter { $0.state == .approval }.count, limited: limited.count)
        func first(_ topics: [Topic]) -> Topic? { topics.min { (active($0), $0.id) < (active($1), $1.id) } }
        return LiveContent(
            title: LiveFleet(summary).headline, summary: summary,
            topic: (first(asking) ?? first(limited) ?? working.max { (active($0), $0.id) < (active($1), $1.id) })?.id)
    }
}
