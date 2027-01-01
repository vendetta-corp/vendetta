import Foundation

/// A new agent's form: what the owner picked, and the kit's answer to it (`new_agent::new_agent`): what it shows,
/// why nothing starts as picked, and what `create` names. The kit is asked as something changes, so views read only this.
public struct NewAgentForm: Equatable, Sendable {
    /// What the form chooses from.
    public struct Known: Equatable, Sendable {
        /// The projects an agent can start in, Chats first.
        public var projects: [ProjectSession]
        /// The server said its projects; until then one missing may still come.
        public var listed: Bool
        /// The owner's projects whose chats run in a sandbox, by name.
        public var sandboxed: Set<String>
        /// The groups of what others share while their Vendetta does not answer.
        public var away: Set<String>
        public var options: LaunchOptions?
        public var harnesses: [WireHarness]
        /// The workers that are runs, by name.
        public var runWorkers: [String]
        /// The app's own computer by name, when known.
        public var own: String?

        public init(
            projects: [ProjectSession] = [], listed: Bool = false, sandboxed: Set<String> = [], away: Set<String> = [],
            options: LaunchOptions? = nil, harnesses: [WireHarness] = [], runWorkers: [String] = [], own: String? = nil
        ) {
            self.projects = projects
            self.listed = listed
            self.sandboxed = sandboxed
            self.away = away
            self.options = options
            self.harnesses = harnesses
            self.runWorkers = runWorkers
            self.own = own
        }
    }

    public private(set) var known = Known()
    /// The project it starts in: the one picked, else the one it opened from, each as it was once it is no longer listed, else Chats.
    public private(set) var project: ProjectSession?
    /// What the form shows for the picks.
    public private(set) var shown: KitNewAgent
    /// What `create` names of them.
    public private(set) var create: [String: JSON] = [:]
    /// The harness's choices, its models those its login runs.
    public private(set) var choices: LaunchChoices?
    /// Where it starts, as the project lists it, or last did.
    public private(set) var place: WireProjectPlace?
    /// Every place its picker shows, in the kit's order: one picked that is gone, too.
    public private(set) var places: [PlaceView] = []
    /// The kinds of run, the one picked among them once it is gone.
    public private(set) var runs: [WireRunKind] = []
    /// Each project's row, by its id.
    public private(set) var rows: [String: KitProjectRow] = [:]
    /// A manager, whose team has a model and effort too.
    public var manager = false {
        didSet {
            guard manager != oldValue else { return }
            rowsFor = nil
            read()
        }
    }

    /// What the team it joins runs with, by harness: empty until read, nil when it joins none.
    public var joins: TeamChoices? {
        didSet { if joins != oldValue { read() } }
    }

    /// It joins a team whose `joins` is not read yet.
    public var teamUnread = false {
        didSet { if teamUnread != oldValue { read() } }
    }

    private var opened: String?
    private var elseChats: Bool
    private var picked: ProjectSession?
    /// The project it opened from, as last listed.
    private var from: ProjectSession?
    private var chosen: String?
    private var seen: WireProjectPlace?
    /// The kinds of run as that place was last listed: a kind goes with the last worker that makes it.
    private var seenRuns: [WireRunKind]?
    private var typedRun = ""
    private var provider = ""
    /// The harness the login, model, effort, and team below were picked for.
    private var pickedFor = ""
    private var login: Login?
    private var pick = LaunchPick()
    private var team = LaunchPick()
    /// The owner's choice of headless (`true` = Headless, `false` = Regular); nil takes the default.
    private var headless: Bool?
    private var optionsJSON = ""
    private var harnessesJSON = "[]"
    /// The harnesses `rows` speak of: the one picked, and the one shown.
    private var rowsFor: [String]?

    /// `opened` is the project it opened from and `place` the place first picked there; without one it starts in
    /// Chats, or, not `elseChats`, in none until one is picked.
    public init(opened: String? = nil, place: String? = nil, elseChats: Bool = true) {
        self.opened = opened
        self.elseChats = elseChats
        chosen = place
        shown = Self.blank
    }

    /// Before anything is known.
    private static let blank = newAgentForm(ask: "{}", options: "", harnesses: "[]")

    public mutating func know(_ known: Known) {
        guard known != self.known else { return }
        self.known = known
        optionsJSON = known.options?.json ?? ""
        harnessesJSON = Self.json(known.harnesses) ?? "[]"
        rowsFor = nil
        read()
    }

    /// The project an agent starts in with none picked, `opened` by its title. Opened from one it cannot start in, none: the owner picks,
    /// rather than starting elsewhere.
    public static func first(_ projects: [ProjectSession], opened: String?, elseChats: Bool = true) -> ProjectSession? {
        if let opened { return projects.first { $0.title == opened } }
        return elseChats ? projects.first(where: \.isChats) ?? projects.first : nil
    }

    /// Another project starts on its own default place.
    public mutating func pick(project: ProjectSession) {
        if project.id != self.project?.id { choose(nil) }
        picked = project
        read()
    }

    /// Starts in `project`, by its title, instead, listed already or not, on its default place.
    public mutating func open(from project: String) {
        opened = project
        (picked, from) = (nil, nil)
        choose(nil)
        read()
    }

    /// Picked again, a place keeps the name typed for its new run.
    public mutating func pick(place: String) {
        guard place != chosen else { return }
        choose(place)
        read()
    }

    private mutating func choose(_ place: String?) {
        (chosen, seen, seenRuns, typedRun, headless) = (place, nil, nil, "", nil)
    }

    /// The name typed for the new run the place makes.
    public var runName: String {
        get { typedRun }
        set {
            guard newValue != typedRun else { return }
            (typedRun, chosen) = (newValue, chosen ?? shown.place?.place)
            read()
        }
    }

    /// The one a sandbox shows by itself is a pick too, and goes along to the next place. A harness the place
    /// refuses takes none, wherever a menu lets it through.
    public mutating func pick(provider: String) {
        guard provider != self.provider, shown.harnesses.first(where: { $0.id == provider })?.reason == nil else { return }
        self.provider = provider
        headless = nil
        read()
    }

    /// Picks Regular (`false`) or Headless (`true`).
    public mutating func pick(headless value: Bool) {
        guard value != headless else { return }
        headless = value
        read()
    }

    /// A login by its `id`.
    public mutating func pick(login id: String) {
        guard let entry = shown.logins.first(where: { $0.id == id && $0.allowed }) else { return }
        keep()
        login = Login(provider: entry.provider, source: entry.source)
        read()
    }

    /// The agent's own model and effort.
    public var agentPick: LaunchPick {
        get { LaunchPick(shown.pick) }
        set {
            keep()
            pick = newValue
            read()
        }
    }

    /// What a manager's agents run on.
    public var teamPick: LaunchPick {
        get { LaunchPick(shown.team) }
        set {
            keep()
            team = newValue
            read()
        }
    }

    /// The login a start takes.
    public var takenLogin: KitLoginEntry? { shown.logins.first(where: \.selected) }

    /// The project or its place is why nothing starts, which the note says.
    public var blocked: Bool { shown.refused != nil && shown.refused == shown.note }

    /// Another place may be picked: the project has several, or the one picked is gone.
    public var picksPlace: Bool { project?.picksPlace == true || shown.lost != nil }

    /// What the form offers is still being read, and nothing read earlier stands for it.
    public var reading: Bool { !shown.settled }

    /// The model, effort, and those of its team, as their menus show them; nil for a harness that lists no model.
    public func models(_ choices: LaunchChoices, team: Bool = false) -> LaunchMenu? {
        .models(choices, picked: (team ? teamPick : agentPick).model, start: team ? shown.teamDefault : shown.default, team: team)
    }

    /// Nil where the model takes no effort.
    public func efforts(team: Bool = false) -> LaunchMenu? {
        .efforts(
            team ? shown.teamEfforts : shown.efforts, picked: (team ? teamPick : agentPick).effort,
            start: team ? shown.teamDefault : shown.default, team: team)
    }

    /// The form as a tap on `project`'s row starts it: on that project's own place.
    public func starting(in project: ProjectSession) -> NewAgentForm {
        guard project.id != self.project?.id else { return self }
        var form = self
        // The harness shown, in a sandbox too.
        form.provider = shown.provider
        form.pick(project: project)
        return form
    }

    // MARK: Reading

    private struct Login: Equatable, Encodable {
        var provider, source: String
    }

    private struct Ask: Encodable {
        var project: LaunchProjectJSON?
        var place: String?
        var seen: WireProjectPlace?
        var run_name = ""
        var run_workers: [String] = []
        var provider: String
        var shown: String?
        var picked_for = ""
        var login: Login?
        var pick = LaunchPick()
        var team = LaunchPick()
        var manager = false
        var in_team: [String: LaunchPick]?
        var team_unread = false
        var headless: Bool?
        var own: String?
    }

    private static func json(_ value: some Encodable) -> String? {
        (try? JSONEncoder().encode(value)).map { String(decoding: $0, as: UTF8.self) }
    }

    /// The picks as the form keeps them, which a new one joins.
    private mutating func keep() {
        if shown.loginDropped { login = nil }
        (pick, team, pickedFor) = (LaunchPick(shown.pick), LaunchPick(shown.team), shown.runs)
    }

    private func inSandbox(_ project: ProjectSession) -> Bool { project.group == nil && known.sandboxed.contains(project.name) }

    private mutating func read() {
        var gone = false
        if let picked {
            let now = known.projects.first { $0.id == picked.id }
            gone = known.listed && now == nil
            project = now ?? picked
            self.picked = project
        } else {
            let now = Self.first(known.projects, opened: opened, elseChats: elseChats)
            if opened != nil, let now { from = now }
            gone = known.listed && now == nil && from != nil
            project = now ?? from
        }
        let unshared = project?.group.map { !known.away.contains($0) } ?? false
        let listed = chosen.flatMap { name in project?.places.first { $0.place == name } }
        if let listed { (seen, seenRuns) = (listed, project?.runs) }
        var asked = project
        if chosen != nil, listed == nil, let seenRuns { asked?.runs = seenRuns }
        runs = asked?.runs ?? []
        shown = newAgentForm(
            ask: Self.json(Ask(
                project: asked.map { $0.launch(sandbox: inSandbox($0), gone: gone, unshared: gone && unshared) }, place: chosen, seen: seen,
                run_name: typedRun, run_workers: known.runWorkers, provider: provider, picked_for: pickedFor, login: login, pick: pick, team: team, manager: manager,
                in_team: joins?.choices, team_unread: teamUnread, headless: headless, own: known.own)) ?? "{}",
            options: optionsJSON, harnesses: harnessesJSON)
        // What the form dropped stays dropped, back where it would stand too. In a sandbox the harness is the
        // sandbox's, not the owner's.
        if shown.settled {
            if !shown.sandbox { provider = shown.provider }
            keep()
        }
        if case .object(let fields)? = try? JSON.parse(shown.create) { create = fields } else { create = [:] }
        choices = known.options?.choices(for: shown.runs).map { found in
            var found = found
            found.models = shown.models.compactMap { found.models.indices.contains(Int($0)) ? found.models[Int($0)] : nil }
            return found
        }
        place = shown.place.flatMap { view in listed ?? project?.places.first { $0.place == view.place } ?? seen }
        places = (project?.placeViews ?? []) + (shown.lost == nil ? [] : [shown.place].compactMap { $0 })
        if rowsFor != [provider, shown.provider] {
            rowsFor = [provider, shown.provider]
            let lines = newAgentRows(
                projects: Self.json(known.projects.map { $0.launch(sandbox: inSandbox($0)) }) ?? "[]",
                ask: Self.json(Ask(provider: provider, shown: shown.provider, manager: manager, own: known.own)) ?? "{}", options: optionsJSON, harnesses: harnessesJSON)
            rows = Dictionary(zip(known.projects.map(\.id), lines), uniquingKeysWith: { first, _ in first })
        }
    }

    /// Words both of the form's layouts share.
    public static let words = newAgentWords()
}

extension KitLoginEntry: Identifiable {
    public var id: String { "\(provider)=\(source)" }
}
