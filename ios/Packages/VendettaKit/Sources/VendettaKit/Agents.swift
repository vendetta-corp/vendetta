import Foundation

/// A conversation from Vendetta's activity history: live agents and exited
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
    /// Vendetta's identity for the conversation, which notification links hash.
    public var conversationKey: String
    /// Muted by the owner or its manager: History lists it below the rest,
    /// and searches rank it after them.
    public var muted: Bool
    /// The owner keeps the conversation: auto-delete never removes it.
    public var kept: Bool
    /// It goes once idle for the server's `ephemeral_after_ms`.
    public var ephemeral: Bool
    /// When auto-delete will remove this stopped conversation, only while it
    /// would; for an ephemeral one, live too, when it goes while idle.
    public var deletesMs: Int64?
    /// The sandbox the agent runs in; nil for the host's own.
    public var sandbox: WireAgentSandbox?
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
        muted = wire.muted
        kept = wire.kept
        ephemeral = wire.ephemeral && !wire.kept
        deletesMs = (exited || ephemeral) && !wire.kept ? wire.deletes_ms : nil
        sandbox = wire.sandbox
        declared = wire.declared
    }

    /// The entry as shown beside its chat: the chat's topic events are newer
    /// than the history read, so keeping, muting, and its sandbox follow them, and a chat live again,
    /// or one this device is resuming, is no longer deleted.
    public func following(_ chat: Topic?, resuming: Bool = false) -> HistoryEntry {
        var entry = self
        if let chat {
            entry.muted = chat.muted
            entry.kept = chat.kept
            entry.ephemeral = chat.ephemeral
            entry.deletesMs = chat.deletesMs
            entry.sandbox = chat.sandbox
            entry.declared = chat.declared
            if chat.state != .exited && !chat.ephemeral { entry.deletesMs = nil }
        }
        if (!exited && !entry.ephemeral) || resuming { entry.deletesMs = nil }
        return entry
    }

    /// History in the server's order: live first, running leading, then by activity.
    public static func list(_ value: JSON) -> [HistoryEntry] {
        ((try? value["entries"].decode([WireHistoryEntry].self)) ?? []).map(HistoryEntry.init(wire:))
    }

    /// History's sections: the unmuted on top, live then exited, and the
    /// muted below them (owner, 2026-12-08), each in the order given.
    public static func sections(_ entries: [HistoryEntry]) -> (live: [HistoryEntry], exited: [HistoryEntry], muted: [HistoryEntry]) {
        (entries.filter { !$0.muted && !$0.exited }, entries.filter { !$0.muted && $0.exited }, entries.filter(\.muted))
    }

    public func matches(_ query: String) -> Bool {
        query.isEmpty || title.localizedCaseInsensitiveContains(query)
            || project.localizedCaseInsensitiveContains(query)
    }
}

/// An agent the owner chose to delete: the one behind a chat, or a history
/// entry's conversation. The app asks where Delete was chosen, then sends
/// `agents delete` with `args`; nothing goes into the chat.
public struct AgentDeletion: Equatable, Sendable, Identifiable {
    /// The chat's ID, or the history entry's.
    public var id: String
    public var title: String
    /// What `agents delete` names: the chat, or the conversation.
    public var args: [String: JSON]

    /// The agent behind a chat.
    public static func chat(_ topic: String, title: String) -> AgentDeletion {
        AgentDeletion(id: topic, title: title, args: ["topic": .string(topic)])
    }

    /// A history entry's conversation, by its key; by its chat when it has none.
    public init(entry: HistoryEntry) {
        id = entry.id
        title = entry.title
        args = entry.conversationKey.isEmpty
            ? ["topic": entry.topic.map(JSON.string) ?? .null]
            : ["conversation_key": .string(entry.conversationKey)]
    }

    init(id: String, title: String, args: [String: JSON]) {
        self.id = id
        self.title = title
        self.args = args
    }

    /// What goes, and what stays, under the confirmation's question.
    public static func message(_ deletions: [AgentDeletion]) -> String {
        deletions.count > 1
            ? "This deletes the chats and their history in Vendetta, with their Telegram topics and Discord channels. Files on disk stay."
            : "This deletes the chat and its history in Vendetta, with its Telegram topics and Discord channels. Files on disk stay."
    }

    /// The confirmation's question: one by its title, several by count.
    public static func question(_ deletions: [AgentDeletion]) -> String {
        deletions.count == 1 ? "Delete \(deletions[0].title)?" : "Delete \(deletions.count) Chats?"
    }

    /// What the toast says once done: those `deleted` of `total`, and the
    /// first refusal when any was refused.
    public static func outcome(deleted: [AgentDeletion], of total: Int, error: String?) -> String {
        guard let error else {
            return deleted.count == 1 ? "Deleted \(deleted[0].title)" : "Deleted \(deleted.count) chats"
        }
        return total == 1 || deleted.isEmpty ? error : "Deleted \(deleted.count) of \(total); \(error)"
    }
}

/// A project a new agent can start in: a project record, one repository
/// wherever its checkouts are, with the places an agent of it can start on;
/// another person's shared project, by its group; or a sandbox project the
/// records do not list yet, by its folder.
public struct ProjectSession: Equatable, Sendable, Identifiable, Hashable {
    public var name: String
    /// Its checkout on its default place, as lists and search show it; a
    /// sandbox project the records do not list yet starts in it.
    public var cwd: String
    /// A project another person shares: its group here, which starts an
    /// agent at their Vendetta, and who shares it.
    public var group: String?
    public var sharedBy: String?
    /// Its record's id, which `create` takes as `project_id` and
    /// `project_set` as `id`; nil for one another person shares and an
    /// unlisted sandbox project.
    public var record: String?
    /// The record's colour, 0 to 11.
    public var color: UInt32?
    /// Where an agent of it starts unless another place is chosen.
    public var defaultPlace: String
    /// Every place an agent of it could start on, the default first.
    public var places: [WireProjectPlace]
    /// Its checkouts and worktrees, by which its chats are grouped.
    public var checkouts: [WireProjectCheckout]
    /// The built-in Chats project.
    public var builtIn: Bool
    /// A shared project may have an own one's name.
    public var id: String { group ?? name }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(id)
        hasher.combine(name)
    }

    public init(
        name: String, cwd: String, group: String? = nil, sharedBy: String? = nil, record: String? = nil,
        color: UInt32? = nil, defaultPlace: String = ProjectPlace.host, places: [WireProjectPlace] = [],
        checkouts: [WireProjectCheckout] = [], builtIn: Bool = false
    ) {
        self.name = name
        self.cwd = cwd
        self.group = group
        self.sharedBy = sharedBy
        self.record = record
        self.color = color
        self.defaultPlace = defaultPlace
        self.places = places
        self.checkouts = checkouts
        self.builtIn = builtIn
    }

    public init(choice: WireProjectChoice) {
        let home = choice.places.first { $0.place == choice.default_place }?.checkout
            ?? choice.checkouts.first { $0.place == choice.default_place && !$0.gone }?.path
            ?? choice.checkouts.first { !$0.gone }?.path ?? ""
        // Chats names no folder: each chat there gets its own.
        self.init(
            name: choice.name, cwd: choice.chats ? "" : home, record: choice.id, color: choice.color, defaultPlace: choice.default_place,
            // Chats offers only the places that take a chat.
            places: choice.chats ? choice.places.filter { $0.refused == nil } : choice.places,
            checkouts: choice.checkouts, builtIn: choice.chats)
    }

    /// Chats, Vendetta's own project: a new agent there gets a folder of its
    /// own. Until the records are read, the app knows it by this.
    public static let chats = ProjectSession(name: Kit.constants.chats, cwd: "", record: "chats", builtIn: true)

    /// Whether this is one's own Chats, which an agent starts in by naming no project.
    public var isChats: Bool { builtIn || (group == nil && record == nil && name == Kit.constants.chats) }

    /// The projects as `agents projects` lists them: every record, Chats among them.
    public static func list(_ value: JSON) -> [ProjectSession] {
        ((try? value.decode(WireProjectChoices.self))?.projects ?? []).map(ProjectSession.init(choice:))
    }

    /// The place a launch on `chosen` runs on: that one when listed, else the
    /// default; nil when the record lists no place.
    public func place(_ chosen: String?) -> WireProjectPlace? {
        chosen.flatMap { name in places.first { $0.place == name } }
            ?? places.first { $0.place == defaultPlace } ?? places.first
    }

    /// Whether starting here asks where: one's own record with more than one
    /// place. A tap on one starts it at once only when there is nothing to choose.
    public var offersPlaces: Bool { !isChats && group == nil && record != nil && places.count > 1 }

    /// Whether a new agent picks a place: one's own record, or Chats, with more than one.
    public var picksPlace: Bool { (isChats || (group == nil && record != nil)) && places.count > 1 }

    /// What `create` names for an agent on `place`: its record and, away from
    /// the default, the place; Chats names nothing but another worker's place,
    /// and a project with no record its folder.
    public func createArgs(place chosen: String?) -> [String: JSON] {
        if isChats {
            guard let chosen, chosen != ProjectPlace.host, places.contains(where: { $0.place == chosen }) else { return [:] }
            return ["project_id": .string(record ?? "chats"), "place": .string(chosen)]
        }
        guard let record else { return ["project": .string(name), "cwd": .string(cwd)] }
        var args: [String: JSON] = ["project_id": .string(record)]
        if let chosen, chosen != defaultPlace, places.contains(where: { $0.place == chosen }) {
            args["place"] = .string(chosen)
        }
        return args
    }

    /// The projects a new agent can start in: Chats first, then the server's,
    /// then the person's own sandbox projects it does not list yet, as a
    /// fresh Vendetta has none of the first until an agent starts in one. One
    /// still being made is not ready to.
    /// One the list still reads absent is ready once its create job is done:
    /// the list was read before the sandbox linked.
    public static func launchable(
        _ projects: [ProjectSession], sandboxes: [WireSandboxProject], received: [WireReceivedShare] = [],
        jobs: Jobs = Jobs()
    ) -> [ProjectSession] {
        let projects = [projects.first(where: \.isChats) ?? chats] + projects.filter { !$0.isChats }
        let listed = Set(projects.map(\.name))
        let ready = sandboxes.filter {
            ($0.state != .absent || ProjectStatus(project: $0, jobs: jobs) == .running)
                && !$0.repo.isEmpty && !listed.contains($0.name)
        }
        // Projects others share with this person, agents or not, while their Vendetta is linked.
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

/// One launchable provider's choices: its suggested models and what agents a
/// manager creates run with, from `agents options`, and from its harness its
/// efforts, lowest first, and whether a running agent of it takes another
/// model and effort (`live`).
public struct LaunchChoices: Equatable, Sendable {
    public var provider: String
    /// Each by the id a launch takes and the name its picker shows.
    public var models: [WireLaunchModel]
    public var efforts: [String]
    public var live: Bool
    public var team: WireLaunchChoice
    /// Every login its agents can run on here, in the server's order.
    public var loginOptions: [LaunchLogin]
    /// The `id` of the login a start takes when none is picked.
    public var defaultLogin: String?
    /// The login provider each model runs on, by model id.
    public var modelLogins: [String: String]

    public init(
        provider: String, models: [WireLaunchModel], efforts: [String] = [], live: Bool = false, team: WireLaunchChoice,
        loginOptions: [LaunchLogin] = [], defaultLogin: String? = nil, modelLogins: [String: String] = [:]
    ) {
        self.provider = provider
        self.models = models
        self.efforts = efforts
        self.live = live
        self.team = team
        self.loginOptions = loginOptions
        self.defaultLogin = defaultLogin
        self.modelLogins = modelLogins
    }

    /// Whether it suggests model `id`.
    public func suggests(_ id: String) -> Bool { models.contains { $0.id == id } }

    /// How its picker names model `id`; one it does not suggest, as typed.
    public func name(_ id: String) -> String { models.first { $0.id == id }?.name ?? id }

    /// As `harnesses` say of it; a provider no harness has takes no effort.
    public func with(harnesses: [WireHarness]) -> LaunchChoices {
        let harness = harnesses.first { $0.id == provider }
        var choices = self
        choices.efforts = harness?.efforts ?? []
        choices.live = harness?.capabilities.contains("changes_model_live") == true
        return choices
    }
}

/// The harnesses a snapshot, welcome, or `harnesses` event lists, leaving out
/// any it cannot read.
public func harnesses(_ value: JSON) -> [WireHarness] {
    value.array?.compactMap { try? $0.decode(WireHarness.self) } ?? []
}

/// The harnesses the app last heard of, which the kit's provider names and
/// schedule targets read: the app model sets it from each snapshot, welcome,
/// and `harnesses` event.
public enum KnownHarnesses {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var list: [WireHarness] = []
    nonisolated(unsafe) private static var text = "[]"

    public static var current: [WireHarness] {
        get { lock.withLock { list } }
        set {
            let json = (try? JSONEncoder().encode(newValue)).flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
            lock.withLock { (list, text) = (newValue, json) }
        }
    }

    /// The list as the kit's bindings take it.
    static var json: String { lock.withLock { text } }

    /// A harness's declared name; an id no harness has, as itself.
    public static func name(_ id: String) -> String {
        wordsProviderName(harnesses: json, provider: id)
    }
}

/// The server's harnesses, as every screen names them and asks what they do.
extension Array where Element == WireHarness {
    public func harness(_ id: String) -> WireHarness? { first { $0.id == id } }

    /// False for an id no harness has.
    public func has(_ id: String, _ capability: String) -> Bool {
        harness(id)?.capabilities.contains(capability) == true
    }

    /// The ones a new agent can run, in the server's order.
    public var launchable: [WireHarness] { filter(\.launchable) }

    /// The launchable ones a sandbox runs.
    public var inSandboxes: [WireHarness] { filter { $0.launchable && $0.capabilities.contains("sandboxes") } }

    /// The harness a launch in a sandbox names, as the worker picks one: the
    /// chosen one when sandboxes run it, else the default when they do, else
    /// Claude, else the first they run; nil when they run none.
    public func sandboxProvider(_ chosen: String, default fallback: String?) -> String? {
        let ids = inSandboxes.map(\.id)
        if ids.contains(chosen) { return chosen }
        if let fallback, ids.contains(fallback) { return fallback }
        return ids.contains("claude") ? "claude" : ids.first
    }
}

/// What a new agent can run with, as `agents options` lists it.
public struct LaunchOptions: Equatable, Sendable {
    /// The provider a new agent gets when none is chosen.
    public var defaultProvider: String
    /// Each launchable provider's choices.
    public var providers: [LaunchChoices]
    /// How long an ephemeral conversation stays idle before it goes.
    public var ephemeralAfterMs: Int64
    /// Per project, by provider, the team model and effort its workflows set
    /// where they differ from each provider's `team`.
    public var projectTeams: [String: [String: WireLaunchChoice]]

    /// By place, then harness, what it refuses there (`launch_options.placement`).
    public var placement: JSON

    public init(
        defaultProvider: String, providers: [LaunchChoices], ephemeralAfterMs: Int64 = 30 * 60_000,
        projectTeams: [String: [String: WireLaunchChoice]] = [:], placement: JSON = .null
    ) {
        self.defaultProvider = defaultProvider
        self.providers = providers
        self.ephemeralAfterMs = ephemeralAfterMs
        self.projectTeams = projectTeams
        self.placement = placement
    }

    public init?(_ value: JSON, harnesses: [WireHarness] = []) {
        // Logins and placement are read from the value itself.
        var stripped = value
        if case .object(var object) = value, let list = value["providers"].array {
            object["providers"] = .array(list.map { provider in
                guard case .object(var fields) = provider else { return provider }
                fields["logins"] = nil
                fields["default_login"] = nil
                return .object(fields)
            })
            stripped = .object(object)
        }
        guard let wire = try? stripped.decode(WireLaunchOptions.self) else { return nil }
        let raw = value["providers"].array ?? []
        let providers = wire.providers.map { provider in
            let fields = raw.first { $0["provider"].string == provider.provider } ?? .null
            let logins = (fields["logins"].array ?? []).compactMap { login -> LaunchLogin? in
                guard let name = login["provider"].string, let source = login["source"].string else { return nil }
                return LaunchLogin(
                    provider: name, source: source, label: launchLoginLabel(harness: provider.provider, provider: name, source: source))
            }
            let fallback = fields["default_login"]
            let modelLogins = Dictionary(
                (fields["models"].array ?? []).compactMap { model in
                    model["id"].string.flatMap { id in model["login"].string.map { (id, $0) } }
                }, uniquingKeysWith: { first, _ in first })
            return LaunchChoices(
                provider: provider.provider, models: provider.models, team: provider.team, loginOptions: logins,
                defaultLogin: fallback["provider"].string.map { "\($0)=\(fallback["source"].string ?? "own")" }, modelLogins: modelLogins)
        }
        self.init(defaultProvider: wire.default_provider, providers: providers, ephemeralAfterMs: wire.ephemeral_after_ms,
                  projectTeams: wire.project_teams ?? [:], placement: value["placement"])
        self = with(harnesses: harnesses)
    }

    /// What a manager's agents of `choices`' provider run on in `project`
    /// when its team chose nothing: that project's workflows' team settings.
    public func team(_ choices: LaunchChoices, in project: String?) -> WireLaunchChoice {
        project.flatMap { projectTeams[$0]?[choices.provider] } ?? choices.team
    }

    /// Each provider's choices as `harnesses` now say.
    public func with(harnesses: [WireHarness]) -> LaunchOptions {
        var options = self
        options.providers = providers.map { $0.with(harnesses: harnesses) }
        return options
    }

    /// A provider's choices; the empty provider is the default one.
    public func choices(for provider: String) -> LaunchChoices? {
        let name = provider.isEmpty ? defaultProvider : provider
        return providers.first { $0.provider == name }
    }
}

/// How a login reads: "Claude", "Codex", "Google".
public func loginName(_ provider: WireLoginProvider) -> String {
    switch provider {
    case .claude: "Claude"
    case .codex: "Codex"
    case .google: "Google"
    }
}

/// Where a login comes from, as the apps say it.
public func loginSourceName(_ source: WireLoginSource) -> String {
    source == .coordinator ? "Coordinator" : "This worker"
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
    public func kept(from old: LaunchChoices?, to new: LaunchChoices?) -> LaunchPick {
        if let old, let new, old.provider == new.provider { return self }
        return LaunchPick(
            model: model.flatMap { new?.suggests($0) == true ? $0 : nil },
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

/// A running agent moved to another model, effort, or both: `agents set_choice`.
public enum AgentChoice {
    /// Whether the chat's agent takes a change: it runs here, not on a
    /// sandbox or another person's share, and its provider changes model and
    /// effort live.
    public static func offered(_ topic: Topic?, _ choices: LaunchChoices?) -> Bool {
        guard let topic, topic.state != .exited, topic.shared == nil, topic.sandbox == nil else { return false }
        return choices?.live == true
    }

    /// `set_choice`'s arguments: only the part changed.
    public static func set(topic: String, _ pick: LaunchPick) -> JSON {
        var args = pick.fields
        args["topic"] = .string(topic)
        return .object(args)
    }

    /// What the owner is told once the agent took it, or will once its turn ends.
    public static func summary(_ change: WireAgentChoiceChange, choices: LaunchChoices? = nil) -> String {
        let parts = [change.model.map { choices?.name($0) ?? $0 }, change.effort.map { "\($0) effort" }].compactMap { $0 }
        let pair = parts.joined(separator: ", ")
        return change.queued ? "Switches to \(pair) when this turn ends" : "Now on \(pair)"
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
        let (kit, topics, managers) = tree.kit()
        var arranged = Tree(
            kit: treeArrange(tree: kit, ids: topics.map(\.id), projects: projects, chats: chats), topics: topics, managers: managers)
        // A sandbox project with no agents keeps how its sandbox is.
        let status = Dictionary(tree.sections.map { ($0.id, $0.status) }, uniquingKeysWith: { first, _ in first })
        for index in arranged.sections.indices { arranged.sections[index].status = status[arranged.sections[index].id] ?? nil }
        return arranged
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
        /// Who serves the model, as the harness names its vendor.
        public var providerName: String?
        public var effort: String?
        public var detail: String?

        enum CodingKeys: String, CodingKey {
            case id, name, provider, effort, detail
            case providerName = "provider_name"
        }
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
    /// Where its running agent takes each login it uses.
    public var logins: [WireAgentLogin]?

    enum CodingKeys: String, CodingKey {
        case provider, supported, model, context, session, limits, plan, credits, logins
        case asOfMs = "as_of_ms"
    }

    /// Its logins as details show them: "Claude: Coordinator · Codex: This
    /// worker"; nil when it reports none.
    public var loginsLine: String? {
        guard let logins, !logins.isEmpty else { return nil }
        return logins.map { "\(loginName($0.provider)): \(loginSourceName($0.source))" }.joined(separator: " · ")
    }

    /// The declared name of the harness whose usage it is.
    public var providerName: String {
        wordsProviderName(harnesses: KnownHarnesses.json, provider: provider ?? "")
    }

    /// Who serves the model, as the harness names its vendor; else the
    /// harness's name.
    public var modelProviderName: String {
        model?.providerName ?? providerName
    }

    /// A count of tokens as 950, 12.3k, or 4.5M.
    public static func tokens(_ count: Int) -> String { wordsTokens(count: Int64(count)) }

    /// How long until a limit resets: "2h 14m", "3d 4h", or "now".
    public static func countdown(to resetsAtMs: Int64, from now: Date = Date()) -> String {
        wordsCountdown(atMs: resetsAtMs, nowMs: Int64(now.timeIntervalSince1970 * 1000))
    }

    /// A plan as people write it: "max 20x" is "Max 20x".
    public static func planName(_ plan: String) -> String {
        wordsPlanName(plan: plan)
    }
}

/// How long an agent's status has gone unreported, as its chat says it:
/// "Status stale for 3h"; nil while it is reported.
public func staleFor(_ staleMs: Int64?, now: Date = Date()) -> String? {
    staleMs.map { wordsStaleFor(staleMs: $0, nowMs: Int64(now.timeIntervalSince1970 * 1000)) }
}

/// When a limited agent's usage limit resets, as its chat says it: "Resets
/// in 2h 10m", or "Resets soon" once due; nil when unknown.
public func limitResets(_ resetsMs: Int64?, now: Date = Date()) -> String? {
    let words = wordsLimitResets(resetsMs: resetsMs, nowMs: Int64(now.timeIntervalSince1970 * 1000))
    return words.isEmpty ? nil : words
}

/// Background work keeping an ended turn running, as its chat says it in
/// place of a turn's timer: "Background · 2 jobs · 12m", since the turn ended.
public func backgroundLine(_ work: WireTopicBackground, now: Date = Date()) -> String {
    wordsBackground(
        jobs: work.jobs, sinceMs: work.since_ms > 0 ? work.since_ms : nil,
        nowMs: Int64(now.timeIntervalSince1970 * 1000))
}

/// A limited agent's state as its row says it: "Usage limit · Resets in 2h
/// 10m", or "Usage limit" alone when the reset time is unknown.
public func limitedLine(_ resetsMs: Int64?, now: Date = Date()) -> String {
    [AgentState.limited.label, limitResets(resetsMs, now: now)].compactMap { $0 }.joined(separator: " · ")
}

/// When auto-delete removes a stopped conversation, as its row says it: in
/// days, in hours under a day, in minutes under an hour, each rounded down,
/// and "Deletes soon" once due; nil without a time.
public func deletesIn(_ deletesMs: Int64?, now: Date = Date()) -> String? {
    deletesMs.map { wordsDeletesIn(deletesMs: $0, nowMs: Int64(now.timeIntervalSince1970 * 1000)) }
}
