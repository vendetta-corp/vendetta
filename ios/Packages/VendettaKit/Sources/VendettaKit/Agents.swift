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
    /// Whose shared project it is in; nil for one of this person's.
    public var shared: WireSharedFrom?
    /// The project file that declares the agent.
    public var declared: WireDeclared?
    /// Its picture: its chat's, else the one Vendetta drew for the conversation.
    public var picture: ChatPicture?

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
        shared = wire.shared
        declared = wire.declared
        picture = ChatPicture(wire: wire.avatar)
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
            entry.picture = chat.picture
            if chat.state != .exited && !chat.ephemeral { entry.deletesMs = nil }
        }
        if (!exited && !entry.ephemeral) || resuming { entry.deletesMs = nil }
        return entry
    }

    /// History in the server's order: newest first by last activity (`updatedMs`).
    public static func list(_ value: JSON) -> [HistoryEntry] {
        ((try? value["entries"].decode([WireHistoryEntry].self)) ?? []).map(HistoryEntry.init(wire:))
    }

    /// History's sections: the unmuted on top, live then exited, and the
    /// muted below them (owner, 2026-12-08), each newest first by the time its rows show, `active`;
    /// those of one time keep the order given. One without a time is only starting, and comes first.
    public static func sections(
        _ entries: [HistoryEntry], active: (HistoryEntry) -> Date
    ) -> (live: [HistoryEntry], exited: [HistoryEntry], muted: [HistoryEntry]) {
        let times = entries.map { entry -> Date in
            let time = active(entry)
            return time.timeIntervalSince1970 == 0 ? .distantFuture : time
        }
        let entries = entries.indices.sorted { times[$0] != times[$1] ? times[$0] > times[$1] : $0 < $1 }.map { entries[$0] }
        return (entries.filter { !$0.muted && !$0.exited }, entries.filter { !$0.muted && $0.exited }, entries.filter(\.muted))
    }

    public func matches(_ query: String) -> Bool {
        query.isEmpty || title.localizedCaseInsensitiveContains(query)
            || projectTitle.localizedCaseInsensitiveContains(query)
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
        launchDeletionWords(titles: deletions.map(\.title)).message
    }

    /// The confirmation's question: one by its title, several by count.
    public static func question(_ deletions: [AgentDeletion]) -> String {
        launchDeletionWords(titles: deletions.map(\.title)).question
    }

    /// This one deleted, as the toast names it; `continues` is the answer's:
    /// why what its agent was doing goes on without it.
    public func deleted(continues: String? = nil) -> DeletedChat {
        DeletedChat(title: title, continues: continues)
    }

    /// This one, which goes once `computer` is back; `kept` as far as is known here.
    public func waits(for computer: String?, kept: Bool) -> WaitingChat {
        WaitingChat(title: title, computer: computer, kept: kept)
    }

    /// This one not deleted, and why; `uncertain` when it may have been.
    public func stayed(_ why: String, uncertain: Bool = false) -> StayedChat {
        StayedChat(title: title, why: why, uncertain: uncertain)
    }

    /// The toast once done: how many went, which stayed and why, and whose work goes on.
    public static func outcome(deleted: [DeletedChat], waiting: [WaitingChat] = [], stayed: [StayedChat] = []) -> AgentToast {
        launchDeletionOutcome(deleted: deleted, waiting: waiting, stayed: stayed)
    }
}

/// A project a new agent can start in: a project record, one repository
/// wherever its checkouts are, with the places an agent of it can start on;
/// another person's shared project, by its group; or a sandbox project the
/// records do not list yet, by its folder.
public struct ProjectSession: Equatable, Sendable, Identifiable, Hashable {
    public var name: String { didSet { look() } }
    /// Its checkout on its default place, as lists and search show it; a
    /// sandbox project the records do not list yet starts in it.
    public var cwd: String { didSet { look() } }
    /// Its folder as people read it, with the home folder as ~.
    public private(set) var shortPath = ""
    /// Each of `places` as pickers and the new chat show it, in order: asked
    /// of the kit as the project changes, so views read only these.
    public private(set) var placeViews: [PlaceView] = []
    /// Starting here asks where: one's own record with more than one place,
    /// as the kit decides it. A tap on one starts it at once only when there
    /// is nothing to choose.
    public private(set) var offersPlaces = false
    /// A new agent here picks a place: one's own record, or Chats, with more than one.
    public private(set) var picksPlace = false
    /// A project another person shares: its group here, which starts an
    /// agent at their Vendetta, and who shares it.
    public var group: String? { didSet { look() } }
    public var sharedBy: String?
    /// Its record's id, which `create` takes as `project_id` and
    /// `project_set` as `id`; nil for one another person shares and an
    /// unlisted sandbox project.
    public var record: String? { didSet { look() } }
    /// The record's colour, 0 to 11.
    public var color: UInt32?
    /// Where an agent of it starts unless another place is chosen: `auto`, or the computer the owner set.
    public var defaultPlace: String
    /// Every place an agent of it could start on, the default first.
    public var places: [WireProjectPlace] { didSet { look() } }
    /// The kinds of run its places make, by which those are worded and drawn.
    public var runs: [WireRunKind] { didSet { look() } }
    /// Its checkouts and worktrees, by which its chats are grouped.
    public var checkouts: [WireProjectCheckout]
    /// The built-in Chats project.
    public var builtIn: Bool { didSet { look() } }
    /// A shared project may have an own one's name.
    public var id: String { group ?? name }
    /// As lists title it: a shared one with its sharer.
    public var title: String { ProjectGroup.title(name, sharedBy: sharedBy) }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(id)
        hasher.combine(name)
    }

    public init(
        name: String, cwd: String, group: String? = nil, sharedBy: String? = nil, record: String? = nil,
        color: UInt32? = nil, defaultPlace: String = ProjectPlace.host, places: [WireProjectPlace] = [],
        runs: [WireRunKind] = [], checkouts: [WireProjectCheckout] = [], builtIn: Bool = false
    ) {
        self.name = name
        self.cwd = cwd
        self.group = group
        self.sharedBy = sharedBy
        self.record = record
        self.color = color
        self.defaultPlace = defaultPlace
        self.places = places
        self.runs = runs
        self.checkouts = checkouts
        self.builtIn = builtIn
        look()
    }

    /// Asks the kit, in one call, for its folder and places as views show them,
    /// and whether starting here asks where.
    private mutating func look() {
        let view = launchSessionView(project: kitJSON)
        shortPath = view.shortPath
        placeViews = view.places
        offersPlaces = view.offersPlaces
        picksPlace = view.picksPlace
    }

    /// The project as the kit's launch reads it; `sandbox`: its chats run in one, `gone`: picked, no longer listed,
    /// and `unshared`: its sharer shares it no more.
    func launch(sandbox: Bool = false, gone: Bool = false, unshared: Bool = false) -> LaunchProjectJSON {
        LaunchProjectJSON(
            name: name, cwd: cwd, record: record, group: group, by: sharedBy, default_place: defaultPlace, places: places,
            runs: runs.map { .init(kind: $0.kind, name: $0.name) }, chats: isChats, sandbox: sandbox, gone: gone, unshared: unshared)
    }

    private var kitJSON: String {
        (try? JSONEncoder().encode(launch())).map { String(decoding: $0, as: UTF8.self) } ?? "{}"
    }

    /// `place` as views show it, one of `places`.
    public func view(_ place: WireProjectPlace) -> PlaceView {
        placeViews.first { $0.place == place.place }
            ?? PlaceView(
                place: place.place, title: place.place, name: place.place, host: nil, sandboxName: nil,
                detail: "", note: "", status: "", starts: false, sandbox: place.kind == .sandbox, newSandbox: false, run: nil, canBeDefault: false, glyph: "desktop")
    }

    public init(choice: WireProjectChoice, runs: [WireRunKind] = []) {
        let home = choice.places.first { $0.place == choice.default_place }?.checkout
            ?? choice.checkouts.first { $0.place == choice.default_place && !$0.gone }?.path
            ?? choice.checkouts.first { !$0.gone }?.path ?? ""
        // Chats offers only the places that take a chat.
        let places = choice.chats ? choice.places.filter { $0.refused == nil } : choice.places
        let auto = choice.pinned == true ? nil : choice.auto
        // Chats names no folder: each chat there gets its own.
        self.init(
            name: choice.name, cwd: choice.chats ? "" : home, record: choice.id, color: choice.color,
            defaultPlace: auto?.place ?? choice.default_place, places: (choice.auto.map { [$0] } ?? []) + places,
            runs: runs, checkouts: choice.checkouts, builtIn: choice.chats)
    }

    /// Chats, Vendetta's own project: a new agent there gets a folder of its
    /// own. Until the records are read, the app knows it by this.
    public static let chats = ProjectSession(name: Kit.constants.chats, cwd: "", record: "chats", builtIn: true)

    /// Whether this is one's own Chats, which an agent starts in by naming no project.
    public var isChats: Bool { builtIn || (group == nil && record == nil && name == Kit.constants.chats) }

    /// The projects as `agents projects` lists them: every record, Chats among them.
    public static func list(_ value: JSON) -> [ProjectSession] {
        guard let choices = try? value.decode(WireProjectChoices.self) else { return [] }
        return choices.projects.map { ProjectSession(choice: $0, runs: choices.runs ?? []) }
    }

    /// The place a launch on `chosen` runs on: that one when listed, else the
    /// default; nil when the record lists no place.
    public func place(_ chosen: String?) -> WireProjectPlace? {
        chosen.flatMap { name in places.first { $0.place == name } }
            ?? places.first { $0.place == defaultPlace } ?? places.first
    }

    /// The projects a new agent can start in: Chats first, then the server's,
    /// as a fresh Vendetta has none of the first until an agent starts in one,
    /// then those of `groups` other people share while their Vendetta answers, by title.
    public static func launchable(_ projects: [ProjectSession], groups: some Sequence<ProjectGroup> = []) -> [ProjectSession] {
        let shared = groups.filter { $0.sharedBy != nil && $0.startsAgents }.sorted { ($0.title, $0.id) < ($1.title, $1.id) }
        return [projects.first(where: \.isChats) ?? chats] + projects.filter { !$0.isChats }
            + shared.map { ProjectSession(name: $0.name, cwd: "", group: $0.id, sharedBy: $0.sharedBy) }
    }

    /// The projects matching `query` in their title or folder, ignoring case
    /// and accents: names that start with it, then names that contain it,
    /// then folders that do, each in the server's order. Without a query,
    /// all of them in that order: most recently used first.
    public static func search(_ projects: [ProjectSession], _ query: String) -> [ProjectSession] {
        launchSearch(names: projects.map(\.title), cwds: projects.map(\.cwd), query: query).map { projects[Int($0)] }
    }
}

/// `launch::LaunchProject`.
struct LaunchProjectJSON: Encodable {
    /// `launch::RunWords`.
    struct Run: Encodable { var kind, name: String }
    var name, cwd: String
    var record, group, by: String?
    var default_place: String
    var places: [WireProjectPlace]
    var runs: [Run]
    var chats, sandbox, gone, unshared: Bool
}

/// A project search: the kit finds the projects as the query or the
/// projects change, so a view reads `found` without asking.
public struct ProjectSearch: Equatable, Sendable {
    public var query = "" { didSet { if query != oldValue { look() } } }
    public var projects: [ProjectSession] = [] { didSet { if projects != oldValue { look() } } }
    /// `projects` matching `query`, best first (`ProjectSession.search`).
    public private(set) var found: [ProjectSession] = []

    public init() {}

    private mutating func look() { found = ProjectSession.search(projects, query) }
}

/// A model the owner types: the kit checks it as the text changes, so a
/// view reads `model` without asking.
public struct TypedModel: Equatable, Sendable {
    public var text = "" { didSet { model = text.isEmpty ? nil : LaunchPick.model(text) } }
    /// The model as the worker takes it; nil while it is not one.
    public private(set) var model: String?

    public init() {}
}

/// One launchable provider's choices: its suggested models and what agents a
/// manager creates run with, from `agents options`, and from its harness its
/// efforts, lowest first, and whether a running agent of it takes another
/// model and effort (`live`).
public struct LaunchChoices: Equatable, Sendable {
    public var provider: String
    /// Each by the id a launch takes and the name its picker shows.
    public var models: [WireLaunchModel]
    /// Models an earlier list named and this one leaves out, for a pick made before.
    var dropped: [WireLaunchModel] = []
    public var efforts: [String]
    public var live: Bool
    public var team: WireLaunchChoice
    public init(provider: String, models: [WireLaunchModel], efforts: [String] = [], live: Bool = false, team: WireLaunchChoice) {
        self.provider = provider
        self.models = models
        self.efforts = efforts
        self.live = live
        self.team = team
    }

    /// Whether it suggests model `id`.
    public func suggests(_ id: String) -> Bool { models.contains { $0.id == id } }

    /// How its picker names model `id`, one an earlier list named by that name; any other, as typed.
    public func name(_ id: String) -> String { (models + dropped).first { $0.id == id }?.name ?? id }

    /// As `harnesses` say of it; a provider no harness has takes no effort.
    public func with(harnesses: [WireHarness]) -> LaunchChoices {
        let harness = harnesses.first { $0.id == provider }
        var choices = self
        choices.efforts = harness?.efforts ?? []
        choices.live = harness?.capabilities.contains("changes_model_live") == true
        return choices
    }
}

/// A model's or an effort's menu: what it offers, the one that runs marked, and that one in words.
public struct LaunchMenu: Equatable, Sendable {
    public struct Item: Equatable, Hashable, Sendable {
        /// Nil picks nothing: a team's Default, or a model not listed that runs then.
        public var id: String?
        public var name: String
    }
    public var items: [Item]
    public var selected: String?
    public var value: String

    /// `picked` is the owner's own; else what runs is `start`, in words `label`. A `team`'s Default stays
    /// a choice of its own, which follows its settings.
    /// Nil where neither says one: then there is nothing to show.
    private init?(_ listed: [Item], picked: Item?, start: String?, label: String, team: Bool) {
        guard picked != nil || start != nil else { return nil }
        let known = listed.contains { $0.id == start }
        let unpicked = start == nil ? nil : team ? LaunchPick.defaultLabel(label) : known ? nil : label
        items = (unpicked.map { [Item(id: nil, name: $0)] } ?? []) + listed
        if let picked, !listed.contains(where: { $0.id == picked.id }) { items.append(picked) }
        selected = picked?.id ?? (unpicked == nil ? start : nil)
        value = picked?.name ?? unpicked ?? label
    }

    /// The models of `choices`, and one typed or listed before.
    public static func models(_ choices: LaunchChoices, picked: String?, start: KitStartDefault, team: Bool = false) -> LaunchMenu? {
        LaunchMenu(
            choices.models.map { Item(id: $0.id, name: $0.name) }, picked: picked.map { Item(id: $0, name: choices.name($0)) },
            start: start.model, label: start.modelLabel, team: team)
    }

    /// The efforts of the model that runs, lowest first; nil where it takes none.
    public static func efforts(_ efforts: [String], picked: String?, start: KitStartDefault, team: Bool = false) -> LaunchMenu? {
        efforts.isEmpty ? nil : LaunchMenu(
            efforts.map { Item(id: $0, name: $0) }, picked: picked.map { Item(id: $0, name: $0) },
            start: start.effort, label: start.effort ?? "", team: team)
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
    /// Each harness's name as asked, until the list changes: every row's avatar asks as it draws.
    nonisolated(unsafe) private static var names: [String: String] = [:]

    public static var current: [WireHarness] {
        get { lock.withLock { list } }
        set {
            let json = json(newValue)
            lock.withLock { (list, text, names) = (newValue, json, [:]) }
        }
    }

    /// The list as the kit's bindings take it.
    static var json: String { lock.withLock { text } }

    static func json(_ list: [WireHarness]) -> String {
        (try? JSONEncoder().encode(list)).flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
    }

    /// A harness's declared name; an id no harness has, as itself.
    public static func name(_ id: String) -> String {
        if let known = lock.withLock({ names[id] }) { return known }
        let from = lock.withLock { text }
        let name = wordsProviderName(harnesses: from, provider: id)
        // Kept only while the list it came from is the one held.
        lock.withLock { if text == from { names[id] = name } }
        return name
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
}

/// What a new agent can run with, as `agents options` lists it.
public struct LaunchOptions: Equatable, Sendable {
    /// The provider a new agent gets when none is chosen.
    public var defaultProvider: String
    /// Each launchable provider's choices.
    public var providers: [LaunchChoices]
    /// How long an ephemeral conversation stays idle before it goes.
    public var ephemeralAfterMs: Int64
    /// Per place, per provider that can run headless there, whether headless is the default.
    public var headless: [String: [String: Bool]]

    /// The options as received, which the kit's form reads.
    public var json: String

    public init(
        defaultProvider: String, providers: [LaunchChoices], ephemeralAfterMs: Int64 = 30 * 60_000,
        headless: [String: [String: Bool]] = [:], json: String = "{}"
    ) {
        self.defaultProvider = defaultProvider
        self.providers = providers
        self.ephemeralAfterMs = ephemeralAfterMs
        self.headless = headless
        self.json = json
    }

    public init?(_ value: JSON, harnesses: [WireHarness] = []) {
        guard let wire = try? value.decode(WireLaunchOptions.self) else { return nil }
        let providers = wire.providers.map { LaunchChoices(provider: $0.provider, models: $0.models, team: $0.team) }
        self.init(defaultProvider: wire.default_provider, providers: providers, ephemeralAfterMs: wire.ephemeral_after_ms,
                  headless: wire.headless ?? [:], json: value.serialized())
        self = with(harnesses: harnesses)
    }

    /// The logins a running agent can go on with, the one it runs on selected; empty until that is
    /// known, or with no other. `worker` is its computer, `own` the one these options are of, `host`
    /// its computer's name as shown.
    public func logins(for agent: AgentInfo, worker: String?, own: String?, host: String?) -> [KitLoginEntry] {
        struct Running: Encodable {
            var provider: String
            var worker, own, host: String?
            var login: WireAgentLogin?
            var logins: [WireAgentLogin]
        }
        let running = Running(
            provider: agent.provider ?? "", worker: worker, own: own, host: host, login: agent.login, logins: agent.logins ?? [])
        guard let data = try? JSONEncoder().encode(running) else { return [] }
        return runningLogins(options: json, agent: String(decoding: data, as: UTF8.self))
    }

    /// Whether `provider` can run headless on `worker` (or `"host"` when nil/empty).
    public func canHeadless(on worker: String?, own: String?, provider: String) -> Bool {
        guard !provider.isEmpty else { return false }
        let place = (worker?.isEmpty == false ? worker! : "host")
        let map = headless[place]
            ?? (own == place ? headless["host"] : nil)
            ?? (place == "host" ? own.flatMap { headless[$0] } : nil)
        return map?[provider] != nil
    }

    /// What `provider` offers beside `model`, on the app's `own` computer; for a manager's `team`, in the
    /// project it names, empty for none.
    public func offer(_ provider: String, model: String? = nil, team: String? = nil, own: String?) -> KitLaunchOffer {
        launchOffer(options: json, harnesses: KnownHarnesses.json, provider: provider, model: model, team: team, own: own)
    }

    /// Whether these are worth asking again now `before` became the known harnesses: one that only now
    /// runs had not said what it starts with.
    public func missesDefaults(before: [WireHarness], own: String?) -> Bool {
        launchDefaultsMissing(options: json, before: KnownHarnesses.json(before), harnesses: KnownHarnesses.json, own: own)
    }

    /// Each provider's choices as `harnesses` now say.
    public func with(harnesses: [WireHarness]) -> LaunchOptions {
        var options = self
        options.providers = providers.map { $0.with(harnesses: harnesses) }
        return options
    }

    /// These options, still naming the models `before` named that they leave out.
    public func naming(from before: LaunchOptions?) -> LaunchOptions {
        var options = self
        options.providers = providers.map { choices in
            guard let old = before?.providers.first(where: { $0.provider == choices.provider }) else { return choices }
            var choices = choices
            choices.dropped = (old.models + old.dropped).filter { !choices.suggests($0.id) }
            return choices
        }
        return options
    }

    /// A provider's choices; the empty provider is the default one.
    public func choices(for provider: String) -> LaunchChoices? {
        let name = provider.isEmpty ? defaultProvider : provider
        return providers.first { $0.provider == name }
    }
}

/// The model and effort chosen for a new agent; nil leaves the provider's own.
public struct LaunchPick: Equatable, Sendable, Encodable {
    public var model: String?
    public var effort: String?

    public init(model: String? = nil, effort: String? = nil) {
        self.model = model
        self.effort = effort
    }

    /// A typed model as the worker takes it; nil if it is not one.
    public static func model(_ typed: String) -> String? { launchTypedModel(typed: typed) }

    /// Why the worker would refuse `typed`; nil when it takes it.
    public static func problem(_ typed: String) -> String? { launchModelProblem(typed: typed) }

    public init(_ wire: WireLaunchChoice?) {
        self.init(model: wire?.model, effort: wire?.effort)
    }

    init(_ kit: KitLaunchPick) { self.init(model: kit.model, effort: kit.effort) }

    /// The parts chosen, as the wire takes them; a part left out is the fallback's.
    public var fields: [String: JSON] {
        var fields: [String: JSON] = [:]
        if let model { fields["model"] = .string(model) }
        if let effort { fields["effort"] = .string(effort) }
        return fields
    }

    /// What an unset choice shows: "Default", with the config's fallback when there is one.
    public static func defaultLabel(_ fallback: String?) -> String {
        guard let fallback, !fallback.isEmpty else { return defaults.none }
        return defaults.named.replacingOccurrences(of: "\u{0}", with: fallback)
    }

    /// The kit's words for an unset choice, asked once: alone, and around a stand-in fallback.
    private static let defaults = (none: launchDefaultLabel(fallback: nil), named: launchDefaultLabel(fallback: "\u{0}"))
}

/// A running agent moved to another model, effort, or both: `agents set_choice`.
public enum AgentChoice {
    /// Whether the chat's agent could take a change: it runs here, not on a
    /// sandbox or another person's share.
    public static func possible(_ topic: Topic?) -> Bool {
        guard let topic else { return false }
        return topic.state != .exited && topic.shared == nil && topic.sandbox == nil
    }

    /// Whether it takes one now: its provider changes model and effort live too.
    public static func offered(_ topic: Topic?, _ choices: LaunchChoices?) -> Bool {
        possible(topic) && choices?.live == true
    }

    /// `set_choice`'s arguments: only the part changed.
    public static func set(topic: String, _ pick: LaunchPick) -> JSON {
        var args = pick.fields
        args["topic"] = .string(topic)
        return .object(args)
    }

    /// What the owner is told once the agent took it, or will once its turn ends.
    public static func summary(_ change: WireAgentChoiceChange, choices: LaunchChoices? = nil) -> String {
        launchChoiceSummary(model: change.model.map { choices?.name($0) ?? $0 }, effort: change.effort, queued: change.queued)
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
    public func summary(_ provider: String, fallback: KitStartDefault?) -> String {
        let pick = self[provider]
        return launchTeamSummary(
            pick: KitLaunchPick(model: pick.model, effort: pick.effort),
            fallback: KitLaunchPick(model: fallback?.model == nil ? nil : fallback?.modelLabel, effort: fallback?.effort))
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

/// The owner's pins (docs/app-protocol.md, `pinned`): agents by topic ID in
/// the order pinned and projects by name in pin order, kept by the server and
/// the same on every device.
public struct Pins: Equatable, Sendable {
    public var agents: [String] = []
    public var projects: [String] = []

    public init(agents: [String] = [], projects: [String] = []) {
        self.agents = agents
        self.projects = projects
    }

    public func pinned(project: String) -> Bool { projects.contains(project) }
    public func pinned(agent topic: String) -> Bool { agents.contains(topic) }

    var kit: KitPinned { KitPinned(agents: agents, projects: projects) }

    init(_ kit: KitPinned) { self.init(agents: kit.agents, projects: kit.projects) }

    /// Pins or unpins a chat's agent, as the server does (the kit's rule): a
    /// new pin goes last, one pinned already stays where it is.
    public mutating func set(agent topic: String, pinned: Bool) {
        self = Pins(pinsWithAgent(pins: kit, topic: topic, pinned: pinned))
    }

    /// Pins or unpins a project, as the server does (the kit's rule): before
    /// the pinned project `before`, else last; a pinned one named again with
    /// `before` moves there, to the end when `before` names no other pinned project.
    public mutating func set(project: String, pinned: Bool, before: String? = nil) {
        self = Pins(pinsWithProject(pins: kit, project: project, pinned: pinned, before: before))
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
    /// The one it runs on.
    public var login: WireAgentLogin?

    enum CodingKeys: String, CodingKey {
        case provider, supported, model, context, session, limits, plan, credits, logins, login
        case asOfMs = "as_of_ms"
    }

    /// Its logins as details show them, `host` its computer by name: "Claude on
    /// the coordinator · Codex on desk"; nil when it reports none.
    public func loginsLine(on host: String?) -> String? {
        guard let logins, !logins.isEmpty else { return nil }
        return logins.map { wordsLogin(provider: $0.provider.rawValue, source: $0.source.rawValue, host: host) }.joined(separator: " · ")
    }

    /// The declared name of the harness whose usage it is.
    public var providerName: String {
        KnownHarnesses.name(provider ?? "")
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
    staleMs.map { Spans.staleFor($0, now: now) }
}

/// When a limited agent's usage limit resets, as its chat says it: "Resets
/// in 2h 10m", or "Resets soon" once due; nil when unknown.
public func limitResets(_ resetsMs: Int64?, now: Date = Date()) -> String? {
    let words = wordsLimitResets(resetsMs: resetsMs, nowMs: Int64(now.timeIntervalSince1970 * 1000))
    return words.isEmpty ? nil : words
}

/// When auto-delete removes a stopped conversation, as its row says it: in
/// days, in hours under a day, in minutes under an hour, each rounded down,
/// and "Deletes soon" once due; nil without a time.
public func deletesIn(_ deletesMs: Int64?, now: Date = Date()) -> String? {
    deletesMs.map { Spans.deletesIn($0, now: now) }
}
