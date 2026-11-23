import Foundation

/// What a Live Activity shows: the server's `content-state`, as the kit's
/// `live::Content` writes it (`crates/kit/src/live.rs`). ActivityKit decodes it
/// with plain `Codable`, so every key is the property's own one-word name and
/// every time is integer milliseconds, never a `Date`. Tones and the kind stay
/// strings, so a value this build doesn't know never fails the whole update.
public struct LiveContent: Codable, Hashable, Sendable {
    public var title: String
    public var subtitle: String?
    public var status: Status?
    public var progress: Progress?
    public var timer: Timer?
    public var counters: [Counter]?
    /// An SF Symbol name.
    public var icon: String?
    /// `ask`, `alarm`, `ok`, `accent`, or `muted`.
    public var tone: String?
    /// The status activity's counts.
    public var summary: Summary?
    /// The status activity's busy projects: needing the owner first, then the busiest.
    public var projects: [ProjectRow]?
    /// How many more busy projects there are than `projects` lists.
    public var more: Int?
    /// The status activity's usage: one provider's weekly then 5-hour window, or each provider's weekly, Claude first.
    public var usage: [Usage]?
    /// What made an agent activity: the agent's title, or the plugin's or
    /// process's name. Never on the status activity.
    public var source: String?
    /// The chat a tap opens.
    public var topic: String?

    public init(
        title: String, subtitle: String? = nil, status: Status? = nil, progress: Progress? = nil,
        timer: Timer? = nil, counters: [Counter]? = nil, icon: String? = nil, tone: String? = nil,
        summary: Summary? = nil, projects: [ProjectRow]? = nil, more: Int? = nil, usage: [Usage]? = nil,
        source: String? = nil, topic: String? = nil
    ) {
        self.title = title
        self.subtitle = subtitle
        self.status = status
        self.progress = progress
        self.timer = timer
        self.counters = counters
        self.icon = icon
        self.tone = tone
        self.summary = summary
        self.projects = projects
        self.more = more
        self.usage = usage
        self.source = source
        self.topic = topic
    }

    public struct Status: Codable, Hashable, Sendable {
        public var text: String
        public var tone: String?
        public init(text: String, tone: String? = nil) {
            self.text = text
            self.tone = tone
        }
    }

    public struct Progress: Codable, Hashable, Sendable {
        public var value: Int
        public var total: Int
        public init(value: Int, total: Int) {
            self.value = value
            self.total = total
        }
        /// 0 to 1, whatever the server sent.
        public var fraction: Double { total > 0 ? min(max(Double(value) / Double(total), 0), 1) : 0 }
    }

    /// `ends` counts down to that instant; `starts` counts up from it.
    public struct Timer: Codable, Hashable, Sendable {
        public var ends: Int64?
        public var starts: Int64?
        public init(ends: Int64? = nil, starts: Int64? = nil) {
            self.ends = ends
            self.starts = starts
        }
    }

    public struct Counter: Codable, Hashable, Sendable {
        public var label: String
        public var value: String
        public init(label: String, value: String) {
            self.label = label
            self.value = value
        }
    }

    public struct Summary: Codable, Hashable, Sendable {
        public var needs: Int
        public var working: Int
        public init(needs: Int, working: Int) {
            self.needs = needs
            self.working = working
        }
    }

    /// One busy project: its name as the apps show it, its colour (0 to 11,
    /// `LivePalette`), and its agents that need the owner and work.
    public struct ProjectRow: Codable, Hashable, Sendable {
        public var name: String
        public var color: Int?
        public var needs: Int
        public var working: Int
        public init(name: String, color: Int? = nil, needs: Int, working: Int) {
            self.name = name
            self.color = color
            self.needs = needs
            self.working = working
        }
    }

    /// How much of one provider's limit is left, as the Overview's
    /// usage strip reads it: whole percent left, the window as the strip
    /// labels it ("5h", "wk"), and when it resets.
    public struct Usage: Codable, Hashable, Sendable {
        public var name: String
        public var left: Int
        public var window: String
        public var resets: Int64?
        public init(name: String, left: Int, window: String, resets: Int64? = nil) {
            self.name = name
            self.left = left
            self.window = window
            self.resets = resets
        }
        /// Under 20% left: drawn in the attention colour.
        public var low: Bool { left < 20 }
        /// Under 10% left: the compact island shows it too.
        public var critical: Bool { left < 10 }
    }

    /// The link a tap follows: the chat, or nothing (the app opens as it was).
    public var link: URL? {
        guard let topic, !topic.isEmpty,
            let escaped = topic.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed)
        else { return nil }
        return URL(string: "vendetta://topic/\(escaped)")
    }
}

/// Which activity: messaging's status, an agent's own, or command mode's
/// line, which the app starts, updates, and ends itself.
public enum LiveKind: String, Codable, Hashable, Sendable {
    case status
    case agent
    case command
}

/// The activity's fixed attributes as the server's start push sets them
/// (`attributes-type` `VendettaActivity`): `key` names this one activity, so its
/// update token goes back to the server under it.
public struct LiveAttributes: Codable, Hashable, Sendable {
    public var kind: LiveKind
    public var key: String
    public init(kind: LiveKind, key: String) {
        self.kind = kind
        self.key = key
    }
}
