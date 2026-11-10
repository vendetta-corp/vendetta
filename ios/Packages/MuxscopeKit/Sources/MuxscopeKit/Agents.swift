import Foundation

/// A conversation from Muxscope's activity history: live agents and exited
/// ones that can be resumed.
public struct HistoryEntry: Equatable, Sendable, Identifiable {
    /// A handle valid until the server lists history again.
    public var id: String
    public var title: String
    public var provider: String
    public var project: String
    public var state: AgentState
    public var exited: Bool
    public var updated: Date
    /// The app chat of this conversation, when it has one.
    public var topic: String?
    /// Muxscope's identity for the conversation, which notification links hash.
    public var conversationKey: String
    /// The owner keeps the conversation: auto-delete never removes it.
    public var kept: Bool
    /// When auto-delete will remove this stopped conversation; only while it would.
    public var deletesMs: Int64?
    /// The project machine the agent runs in; nil for the computer's own.
    public var machine: WireAgentMachine?
    /// The project file that declares the agent.
    public var declared: WireDeclared?

    public init(wire: WireHistoryEntry) {
        id = wire.id
        title = wire.title
        provider = wire.provider
        project = wire.project
        state = AgentState(wire.state)
        exited = wire.state == .exited
        updated = Date(timeIntervalSince1970: TimeInterval(wire.updated_ms) / 1000)
        topic = wire.topic
        conversationKey = wire.conversation_key
        kept = wire.kept
        deletesMs = exited && !wire.kept ? wire.deletes_ms : nil
        machine = wire.machine
        declared = wire.declared
    }

    /// The entry as shown beside its chat: the chat's topic events are newer
    /// than the history read, so keeping and its machine follow them, and a chat live again,
    /// or one this device is resuming, is no longer deleted.
    public func following(_ chat: Topic?, resuming: Bool = false) -> HistoryEntry {
        var entry = self
        if let chat {
            entry.kept = chat.kept
            entry.deletesMs = chat.deletesMs
            entry.machine = chat.machine
            entry.declared = chat.declared
            if chat.state != .exited { entry.deletesMs = nil }
        }
        if !exited || resuming { entry.deletesMs = nil }
        return entry
    }

    /// History in the server's order: live first, running leading, then by activity.
    public static func list(_ value: JSON) -> [HistoryEntry] {
        ((try? value["entries"].decode([WireHistoryEntry].self)) ?? []).map(HistoryEntry.init(wire:))
    }

    public func matches(_ query: String) -> Bool {
        query.isEmpty || title.localizedCaseInsensitiveContains(query)
            || project.localizedCaseInsensitiveContains(query)
    }
}

/// What deleting an exited conversation deletes, for the owner to confirm,
/// and the plan to send back unchanged.
public struct HistoryDeletion: Equatable, Sendable, Identifiable {
    /// A topic or chat the deletion removes.
    public struct Place: Equatable, Sendable, Hashable {
        public var platform: String
        public var name: String

        /// As a confirmation names it, such as Telegram topic “Coach”.
        public var label: String {
            let kind =
                switch platform {
                case "telegram": "Telegram topic"
                case "discord": "Discord channel"
                case "app": "App chat"
                default: platform.capitalized
                }
            return "\(kind) “\(name)”"
        }
    }

    public var entry: HistoryEntry
    public var plan: String
    public var title: String
    public var places: [Place]
    public var id: String { entry.id }

    public init?(_ value: JSON, entry: HistoryEntry) {
        guard let plan = value["plan"].string, !plan.isEmpty else { return nil }
        self.entry = entry
        self.plan = plan
        title = value["title"].string.flatMap { $0.isEmpty ? nil : $0 } ?? entry.title
        places = (value["topics"].array ?? []).compactMap { topic in
            guard let platform = topic["platform"].string, let name = topic["name"].string else { return nil }
            return Place(platform: platform, name: name)
        }
    }
}

/// A project a new agent can start in: a real tmux session and its folder.
public struct ProjectSession: Equatable, Sendable, Identifiable, Hashable {
    public var name: String
    public var cwd: String
    /// A project another person shares: its group here, which starts an
    /// agent at their Muxscope, and who shares it.
    public var group: String?
    public var sharedBy: String?
    /// A shared project may have an own one's name.
    public var id: String { group ?? name }

    public init(name: String, cwd: String, group: String? = nil, sharedBy: String? = nil) {
        self.name = name
        self.cwd = cwd
        self.group = group
        self.sharedBy = sharedBy
    }

    /// Projects as the server lists them: once each, most recently used first.
    public static func list(_ value: JSON) -> [ProjectSession] {
        ((try? value["sessions"].decode([WireProject].self)) ?? []).map { ProjectSession(name: $0.name, cwd: $0.cwd) }
    }

    /// The projects a new agent can start in: the server's, then the person's
    /// own container projects it does not list yet, as a fresh Muxscope has
    /// none of the first until an agent starts in one. One still being made
    /// is not ready to.
    /// One the list still reads absent is ready once its create job is done:
    /// the list was read before the machine linked.
    public static func launchable(
        _ projects: [ProjectSession], containers: [WireContainerProject], received: [WireReceivedShare] = [],
        jobs: Jobs = Jobs()
    ) -> [ProjectSession] {
        let listed = Set(projects.map(\.name))
        let ready = containers.filter {
            ($0.state != .absent || ProjectStatus(project: $0, jobs: jobs) == .running)
                && !$0.repo.isEmpty && !listed.contains($0.name)
        }
        // Projects others share with this person, agents or not, while their Muxscope is linked.
        let shared = received.compactMap { share in
            share.group.flatMap { share.state == .linked ? ProjectSession(name: share.project, cwd: "", group: $0, sharedBy: share.by) : nil }
        }
        return projects + ready.map { ProjectSession(name: $0.name, cwd: $0.repo) } + shared
    }

    /// Its folder as people read it, with the home folder as ~.
    public var shortPath: String {
        cwd.replacingOccurrences(of: "^/(home|Users)/[^/]+", with: "~", options: .regularExpression)
    }

    /// The projects matching `query` in their name or folder, ignoring case
    /// and accents: names that start with it, then names that contain it,
    /// then folders that do, each in the server's order. Without a query,
    /// all of them in that order: most recently used first.
    public static func search(_ projects: [ProjectSession], _ query: String) -> [ProjectSession] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return projects }
        let options: String.CompareOptions = [.caseInsensitive, .diacriticInsensitive]
        func rank(_ project: ProjectSession) -> Int? {
            if let range = project.name.range(of: needle, options: options) {
                return range.lowerBound == project.name.startIndex ? 0 : 1
            }
            return project.shortPath.range(of: needle, options: options) == nil ? nil : 2
        }
        return projects.enumerated()
            .compactMap { index, project in rank(project).map { (rank: $0, index: index, project: project) } }
            .sorted { ($0.rank, $0.index) < ($1.rank, $1.index) }
            .map(\.project)
    }
}

/// What a new agent can run with, as `agents options` lists it.
public struct LaunchOptions: Equatable, Sendable {
    /// The provider a new agent gets when none is chosen.
    public var defaultProvider: String
    /// Each launchable provider's suggested models, its efforts lowest first,
    /// and what agents a manager creates run with.
    public var providers: [WireLaunchProvider]

    public init(defaultProvider: String, providers: [WireLaunchProvider]) {
        self.defaultProvider = defaultProvider
        self.providers = providers
    }

    public init?(_ value: JSON) {
        guard let wire = try? value.decode(WireLaunchOptions.self) else { return nil }
        self.init(defaultProvider: wire.default_provider, providers: wire.providers)
    }

    /// A provider's choices; the empty provider is the default one.
    public func choices(for provider: String) -> WireLaunchProvider? {
        let name = provider.isEmpty ? defaultProvider : provider
        return providers.first { $0.provider == name }
    }
}

/// The model and effort chosen for a new agent; nil leaves the provider's own.
public struct LaunchPick: Equatable, Sendable {
    public var model: String?
    public var effort: String?

    public init(model: String? = nil, effort: String? = nil) {
        self.model = model
        self.effort = effort
    }

    /// What still applies after the provider changes from `old` to `new`:
    /// everything for the same provider, else a model the new one suggests
    /// and an effort it takes.
    public func kept(from old: WireLaunchProvider?, to new: WireLaunchProvider?) -> LaunchPick {
        if let old, let new, old.provider == new.provider { return self }
        return LaunchPick(
            model: model.flatMap { new?.models.contains($0) == true ? $0 : nil },
            effort: effort.flatMap { new?.efforts.contains($0) == true ? $0 : nil })
    }

    /// A typed model as the worker takes it: one word, not starting with -,
    /// at most 256 bytes; nil if it is not one.
    public static func model(_ typed: String) -> String? {
        let model = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !model.isEmpty, model.utf8.count <= 256, !model.hasPrefix("-"),
            !model.unicodeScalars.contains(where: { CharacterSet.whitespacesAndNewlines.contains($0) || CharacterSet.controlCharacters.contains($0) })
        else { return nil }
        return model
    }

    public init(_ wire: WireLaunchChoice?) {
        self.init(model: wire?.model, effort: wire?.effort)
    }

    /// Neither chosen: both are the fallback's.
    public var isEmpty: Bool { model == nil && effort == nil }

    /// The parts chosen, as the wire takes them; a part left out is the fallback's.
    public var fields: [String: JSON] {
        var fields: [String: JSON] = [:]
        if let model { fields["model"] = .string(model) }
        if let effort { fields["effort"] = .string(effort) }
        return fields
    }

    /// What an unset choice shows: "Default", with the config's fallback when there is one.
    public static func defaultLabel(_ fallback: String?) -> String {
        fallback.map { "Default (\($0))" } ?? "Default"
    }
}

/// What the agents a manager creates run with, by provider, unless its create
/// names its own: `agents team_choices` and `set_team_choice` answer with it.
/// A part not chosen is the provider's `team` in `options`.
public struct TeamChoices: Equatable, Sendable {
    public var choices: [String: LaunchPick]

    public init(_ choices: [String: LaunchPick] = [:]) {
        self.choices = choices
    }

    public init?(_ value: JSON) {
        guard let wire = try? value.decode(WireTeamChoices.self) else { return nil }
        self.init(wire.choices.mapValues(LaunchPick.init))
    }

    /// One provider's choice; empty when it has none.
    public subscript(provider: String) -> LaunchPick {
        choices[provider] ?? LaunchPick()
    }

    /// A new manager's `team` for `create`: the provider's chosen parts, or nil
    /// when both are the fallback's, so the create leaves `team` out.
    public static func create(provider: String, _ pick: LaunchPick) -> JSON? {
        pick.isEmpty ? nil : .object([provider: .object(pick.fields)])
    }

    /// `set_team_choice`'s arguments: the provider's whole pair, a part left
    /// out being the fallback's.
    public static func set(topic: String, provider: String, _ pick: LaunchPick) -> JSON {
        var args = pick.fields
        args["topic"] = .string(topic)
        args["provider"] = .string(provider)
        return .object(args)
    }

    /// What a provider's agents run on, in words: each chosen part, else the
    /// fallback's marked as the default, else the provider's own.
    public func summary(_ provider: String, fallback: WireLaunchChoice?) -> String {
        let pick = self[provider]
        let model = pick.model ?? fallback?.model.map { "\($0) (default)" } ?? "its default model"
        let effort = pick.effort.map { "\($0) effort" } ?? fallback?.effort.map { "\($0) effort (default)" } ?? "its default effort"
        return "\(model), \(effort)"
    }
}

/// A manager's team choices as its screen edits them: what the worker last
/// answered, and the one change out for each provider, shown meanwhile. An
/// answer replaces them all; a refusal leaves the provider as it was.
public struct TeamChoiceEditor: Equatable, Sendable {
    /// The worker's last answer; nil until the first arrives.
    public private(set) var saved: TeamChoices?
    /// Each provider's change awaiting the worker's answer.
    public private(set) var sending: [String: LaunchPick] = [:]

    public init() {}

    public mutating func loaded(_ choices: TeamChoices) {
        saved = choices
    }

    /// A provider's pair as shown: the change out for it, else what was saved.
    public func shown(_ provider: String) -> LaunchPick {
        sending[provider] ?? saved?[provider] ?? LaunchPick()
    }

    public func isSending(_ provider: String) -> Bool { sending[provider] != nil }

    /// Starts changing a provider to `pick`; false, changing nothing, while
    /// one for it is out, before the choices loaded, or when nothing changes.
    public mutating func change(_ provider: String, to pick: LaunchPick) -> Bool {
        guard saved != nil, sending[provider] == nil, pick != shown(provider) else { return false }
        sending[provider] = pick
        return true
    }

    /// The worker took a provider's change and answered with every choice.
    public mutating func answered(_ provider: String, _ choices: TeamChoices) {
        sending[provider] = nil
        saved = choices
    }

    /// The worker refused a provider's change, or its answer is unknown: it
    /// shows what was saved again.
    public mutating func refused(_ provider: String) {
        sending[provider] = nil
    }
}

/// Pinned projects and chats, in the owner's order.
public struct Pins: Codable, Equatable, Sendable {
    public var projects: [String] = []
    public var chats: [String] = []

    public init() {}

    public func pinned(project: String) -> Bool { projects.contains(project) }
    public func pinned(chat: String) -> Bool { chats.contains(chat) }

    public mutating func toggle(project: String) {
        if let index = projects.firstIndex(of: project) { projects.remove(at: index) } else { projects.append(project) }
    }

    public mutating func toggle(chat: String) {
        if let index = chats.firstIndex(of: chat) { chats.remove(at: index) } else { chats.append(chat) }
    }

    /// Pinned projects first in pin order, then the rest in their own order;
    /// inside each, pinned chats first in pin order, and so in each team at any depth.
    public func arrange(_ tree: Tree) -> Tree {
        func rank(_ id: String, in order: [String]) -> Int { order.firstIndex(of: id) ?? Int.max }
        func pinnedFirst<Item>(_ items: [Item], _ id: (Item) -> String) -> [Item] {
            let pinned = items.filter { chats.contains(id($0)) }.sorted { rank(id($0), in: chats) < rank(id($1), in: chats) }
            return pinned + items.filter { !chats.contains(id($0)) }
        }
        var sections = tree.sections.map { section -> TreeSection in
            var section = section
            func arranged(_ rows: [TreeRow]) -> [TreeRow] {
                pinnedFirst(rows, \.id).map { row in
                    var row = row
                    row.team = arranged(row.team)
                    return row
                }
            }
            section.rows = arranged(section.rows)
            return section
        }
        let top = sections.filter { projects.contains($0.title) }.sorted { rank($0.title, in: projects) < rank($1.title, in: projects) }
        sections = top + sections.filter { !projects.contains($0.title) }
        return Tree(master: tree.master, sections: sections)
    }
}

/// What an agent's own records say about it: its model, how much of its
/// context window is in use, the session's tokens, and plan limits. A part
/// its provider does not record is nil.
public struct AgentInfo: Decodable, Equatable, Sendable {
    public struct Model: Decodable, Equatable, Sendable {
        public var id: String?
        public var name: String?
        public var provider: String?
        public var effort: String?
        public var detail: String?
    }

    public struct Context: Decodable, Equatable, Sendable {
        public var used: Int?
        public var window: Int?

        /// The share of the window in use, 0...1, when both are known.
        public var fraction: Double? {
            guard let used, let window, window > 0 else { return nil }
            return min(1, Double(used) / Double(window))
        }
    }

    public struct Session: Decodable, Equatable, Sendable {
        public var input: Int?
        public var output: Int?
        public var cacheRead: Int?
        public var cacheWrite: Int?
        public var reasoning: Int?
        public var costUSD: Double?
        public var responses: Int?

        enum CodingKeys: String, CodingKey {
            case input, output, reasoning, responses
            case cacheRead = "cache_read"
            case cacheWrite = "cache_write"
            case costUSD = "cost_usd"
        }
    }

    public struct Limit: Decodable, Equatable, Sendable, Identifiable {
        public var name: String
        public var scope: String?
        public var usedPercent: Double?
        public var windowMinutes: Int?
        public var resetsAtMs: Int64?
        public var asOfMs: Int64?

        public var id: String { name + "|" + (scope ?? "") }

        enum CodingKeys: String, CodingKey {
            case name, scope
            case usedPercent = "used_percent"
            case windowMinutes = "window_minutes"
            case resetsAtMs = "resets_at_ms"
            case asOfMs = "as_of_ms"
        }
    }

    public struct Credits: Decodable, Equatable, Sendable {
        public var hasCredits: Bool?
        public var unlimited: Bool?
        public var balance: String?

        enum CodingKeys: String, CodingKey {
            case unlimited, balance
            case hasCredits = "has_credits"
        }
    }

    public var provider: String?
    public var supported: Bool?
    public var asOfMs: Int64?
    public var model: Model?
    public var context: Context?
    public var session: Session?
    public var limits: [Limit]?
    public var plan: String?
    public var credits: Credits?

    enum CodingKeys: String, CodingKey {
        case provider, supported, model, context, session, limits, plan, credits
        case asOfMs = "as_of_ms"
    }

    /// The provider's name as people write it.
    public var providerName: String {
        switch (model?.provider ?? provider ?? "").lowercased() {
        case "claude", "anthropic": return "Claude"
        case "codex": return "Codex"
        case "openai": return "OpenAI"
        case "omp": return "OMP"
        case "opencode": return "OpenCode"
        case "gemini", "google": return "Gemini"
        case "aider": return "Aider"
        case let other: return other.isEmpty ? "Agent" : other.prefix(1).uppercased() + other.dropFirst()
        }
    }

    /// A count of tokens as 950, 12.3k, or 4.5M.
    public static func tokens(_ count: Int) -> String {
        func short(_ value: Double, _ unit: String) -> String {
            let text = value < 100 ? String(format: "%.1f", value) : String(format: "%.0f", value)
            return (text.hasSuffix(".0") ? String(text.dropLast(2)) : text) + unit
        }
        switch count {
        case ..<1000: return "\(count)"
        case ..<1_000_000: return short(Double(count) / 1000, "k")
        default: return short(Double(count) / 1_000_000, "M")
        }
    }

    /// How long until a limit resets: "2h 14m", "3d 4h", or "now".
    public static func countdown(to resetsAtMs: Int64, from now: Date = Date()) -> String {
        let seconds = Int((Double(resetsAtMs) / 1000 - now.timeIntervalSince1970).rounded())
        guard seconds > 59 else { return "now" }
        let minutes = seconds / 60
        let (days, hours) = (minutes / 1440, minutes / 60 % 24)
        if days > 0 { return hours > 0 ? "\(days)d \(hours)h" : "\(days)d" }
        if minutes >= 60 { return minutes % 60 > 0 ? "\(minutes / 60)h \(minutes % 60)m" : "\(minutes / 60)h" }
        return "\(minutes)m"
    }

    /// A plan as people write it: "max 20x" is "Max 20x".
    public static func planName(_ plan: String) -> String {
        plan.split(separator: " ").map { $0.prefix(1).uppercased() + $0.dropFirst() }.joined(separator: " ")
    }
}

/// When auto-delete removes a stopped conversation, as its row says it: in
/// days, in hours under a day, in minutes under an hour, each rounded down,
/// and "Deletes soon" once due; nil without a time.
public func deletesIn(_ deletesMs: Int64?, now: Date = Date()) -> String? {
    guard let deletesMs else { return nil }
    let whole = Int(((Double(deletesMs) - now.timeIntervalSince1970 * 1000) / 60_000).rounded(.down))
    if whole < 1 { return "Deletes soon" }
    if whole < 60 { return "Deletes in \(whole)m" }
    if whole < 1440 { return "Deletes in \(whole / 60)h" }
    return "Deletes in \(whole / 1440)d"
}
