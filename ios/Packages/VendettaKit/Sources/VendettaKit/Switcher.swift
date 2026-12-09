import Foundation

/// A chat or a project the search lists by name.
public struct SearchChoice: Equatable, Sendable, Identifiable {
    public enum Kind: Equatable, Sendable {
        case chat(Topic)
        /// A project, with how many agents it has.
        case project(agents: Int)
    }

    public var kind: Kind
    public var title: String
    /// A chat's project; nil for a project, or the Master.
    public var project: String?
    /// Where a chat runs (`Topic.place`); nil for a project, or a chat unnamed.
    public var place: String?
    /// When it was last active, in milliseconds; a project's newest chat's.
    public var activity: Int64
    public var exited: Bool
    public var muted: Bool

    public var id: String { visit }

    /// Its key among this device's visits.
    public var visit: String {
        switch kind {
        case .chat(let topic): Switcher.chatVisit(topic.id)
        case .project: Switcher.projectVisit(title)
        }
    }

    public var isProject: Bool {
        if case .project = kind { return true }
        return false
    }
}

/// The search's list of chats and projects, ranked as the web's (the kit's
/// `switcher`): by name and when used, the muted after the rest; with nothing
/// typed, the ones last visited on this device first.
public enum Switcher {
    /// How many chats and projects the search lists.
    public static let shown = 60
    /// How many visits a device keeps: the newest.
    public static let visitsKept = 300

    public static func chatVisit(_ topic: String) -> String { "chat:\(topic)" }
    public static func projectVisit(_ project: String) -> String { "project:\(project)" }

    /// Every chat and project of `tree`, each once: the Master first, then
    /// each project's chats, then the projects.
    public static func choices(_ tree: Tree, listing: Listing) -> [SearchChoice] {
        var seen: Set<String> = []
        var out: [SearchChoice] = []
        for topic in (tree.master.map { [$0] } ?? []) + tree.sections.flatMap(\.topics) where seen.insert(topic.id).inserted {
            out.append(
                SearchChoice(
                    kind: .chat(topic), title: topic.master ? "Master" : listing.displayName(topic.id),
                    project: topic.master ? nil : listing.projectName(topic), place: topic.place,
                    activity: listing.lastActive(topic), exited: topic.state == .exited, muted: topic.muted))
        }
        var projects: Set<String> = []
        for section in tree.sections where projects.insert(section.title).inserted {
            let topics = section.topics
            out.append(
                SearchChoice(
                    kind: .project(agents: Set(topics.map(\.id)).count), title: section.title, project: nil, place: nil,
                    activity: topics.map(listing.lastActive).max() ?? 0, exited: false, muted: false))
        }
        return out
    }

    /// The choices shown for `query`, best first, at most `limit`. `visits`
    /// says when this device last showed each, by its `visit`; `current` is
    /// the visit of the one shown now.
    public static func ranked(
        _ choices: [SearchChoice], query: String, visits: [String: Int64], current: String?, limit: Int = shown
    ) -> [SearchChoice] {
        let order = switcherRank(
            choices: choices.map {
                SwitcherChoice(
                    title: $0.title, project: $0.project ?? "", activity: $0.activity, exited: $0.exited, muted: $0.muted,
                    isProject: $0.isProject, visited: visits[$0.visit], current: $0.visit == current,
                    place: $0.place ?? "")
            }, query: query, limit: UInt32(max(0, limit)))
        return order.map { choices[Int($0)] }
    }

    /// The visits with `key` shown at `at`, only the newest `kept` remembered.
    public static func withVisit(_ visits: [String: Int64], _ key: String, at: Int64, kept: Int = visitsKept) -> [String: Int64] {
        var next = visits
        next[key] = at
        guard next.count > kept else { return next }
        let newest = next.sorted { $0.value > $1.value }.prefix(kept)
        return Dictionary(uniqueKeysWithValues: newest.map { ($0.key, $0.value) })
    }

    /// Ended conversations the search offers to resume: those matching
    /// `query` by title or project with no chat listed, the unmuted first, at most 20.
    public static func resumable(_ history: [HistoryEntry], query: String, listed: (String) -> Bool) -> [HistoryEntry] {
        Array(
            history.filter { entry in entry.exited && entry.matches(query) && !(entry.topic.map(listed) ?? false) }
                .mutedLast(\.muted).prefix(20))
    }
}
