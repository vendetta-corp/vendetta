import Foundation
import SwiftUI

// What People, a person, and a project's sharing show: one read for every
// screen, and one write per change. Built on a fixture until the contract
// (docs/dev/plans/sharing.md) names its methods.

/// One thing shared: Claude, Git, Voice, a skill, an MCP server, a whole vault, or one item.
enum ShareWhat: Hashable, Sendable {
    case claude, git, voice
    case skill(String)
    case mcp(String)
    case vault(String)
    case item(String)

    /// The rows Sharing has, in its order.
    enum Kind: String, CaseIterable, Identifiable, Sendable {
        case claude, git, voice, skills, mcp, passwords
        var id: String { rawValue }

        var title: String {
            switch self {
            case .claude: "Claude"
            case .git: "Git"
            case .voice: "Voice"
            case .skills: "Skills"
            case .mcp: "MCP servers"
            case .passwords: "Passwords"
            }
        }

        var symbol: String {
            switch self {
            case .claude: "asterisk"
            case .git: "arrow.triangle.branch"
            case .voice: "mic"
            case .skills: "doc.text"
            case .mcp: "powerplug"
            case .passwords: "key"
            }
        }

        /// A switch, not a picker.
        var isSwitch: Bool { [.claude, .git, .voice].contains(self) }
    }

    var kind: Kind {
        switch self {
        case .claude: .claude
        case .git: .git
        case .voice: .voice
        case .skill: .skills
        case .mcp: .mcp
        case .vault, .item: .passwords
        }
    }

    /// As the store keys it: `claude`, `skill:NAME`, `vault:REF`.
    var key: String {
        switch self {
        case .claude: "claude"
        case .git: "git"
        case .voice: "voice"
        case .skill(let name): "skill:\(name)"
        case .mcp(let name): "mcp:\(name)"
        case .vault(let ref): "vault:\(ref)"
        case .item(let ref): "item:\(ref)"
        }
    }

    init?(key: String) {
        switch key {
        case "claude": self = .claude
        case "git": self = .git
        case "voice": self = .voice
        default:
            let parts = key.split(separator: ":", maxSplits: 1).map(String.init)
            guard parts.count == 2, !parts[1].isEmpty else { return nil }
            switch parts[0] {
            case "skill": self = .skill(parts[1])
            case "mcp": self = .mcp(parts[1])
            case "vault": self = .vault(parts[1])
            case "item": self = .item(parts[1])
            default: return nil
            }
        }
    }
}

/// Where a shared thing comes from, on the screen showing it.
enum ShareSource: Hashable, Sendable {
    /// Shared on this person or project itself.
    case here
    case everyone
    /// The project's owner has it.
    case person(String)
}

/// Who a share goes to.
enum ShareTarget: Hashable, Sendable {
    case everyone
    case person(String)
    /// A project, by its owner (nil: mine) and name.
    case project(owner: String?, name: String)
}

struct SharedItem: Hashable, Identifiable, Sendable {
    var what: ShareWhat
    var label: String
    var source: ShareSource = .here
    var id: String { what.key }
}

/// One step of fixing an address: a link to open or text to copy.
struct FixStep: Hashable, Identifiable, Sendable {
    var label: String
    var detail: String?
    var url: URL?
    var copy: String?
    var id: String { label }
}

enum AddressState: Hashable, Sendable {
    case live
    /// Not reachable at the address yet: the steps that make it so.
    case fix([FixStep])
    case offline
}

/// One of a person's projects, theirs or mine.
struct PersonProject: Hashable, Identifiable, Sendable {
    enum Relation: Hashable, Sendable {
        /// Theirs; `withMe` when they shared it with me.
        case theirs(withMe: Bool)
        /// Mine, shared with them.
        case mine
    }

    var name: String
    var relation: Relation
    var id: String { "\(relation == .mine ? "mine" : "theirs")/\(name)" }
}

struct SharingPerson: Hashable, Identifiable, Sendable {
    enum Status: Hashable, Sendable { case online, offline, starting }

    var name: String
    var display: String
    var status: Status
    /// Runs an older Vendetta than mine: Update shows.
    var outdated = false
    var address: String
    var addressState: AddressState = .live
    /// Where they can reach their Vendetta while the address is not live.
    var fallback: String?
    var github: String?
    var ownMaster = true
    var projects: [PersonProject] = []
    /// What they get, with where each comes from.
    var sharing: [SharedItem] = []
    var id: String { name }

    var needsFixing: Bool { if case .fix = addressState { true } else { false } }
}

/// A project's sharing: who it is shared with and what its agents get.
struct ProjectSharing: Hashable, Identifiable, Sendable {
    var name: String
    /// The person who made it; nil when mine.
    var owner: String?
    var container = true
    /// Mine: the people I share it with. Theirs: whether they share it with me.
    var sharedWith: [String] = []
    var sharedWithMe = false
    /// Every item its agents get: its own (`.here`) and those from Everyone or its owner.
    var sharing: [SharedItem] = []
    var id: String { "\(owner ?? "")/\(name)" }
    var target: ShareTarget { .project(owner: owner, name: name) }
}

struct PeopleOverview: Hashable, Sendable {
    var everyone: [SharedItem]
    var people: [SharingPerson]
    /// My projects and theirs, each with its own list.
    var projects: [ProjectSharing]
}

/// One thing a picker offers.
struct PickOption: Hashable, Identifiable, Sendable {
    var what: ShareWhat
    var label: String
    var detail: String?
    /// The vault a single item lives in.
    var vault: String?
    /// Why it cannot be shared, such as a name another source already uses.
    var problem: String?
    var id: String { what.key }
}

/// What a new person's Connect card shows.
struct ConnectCard: Hashable, Sendable {
    var address: String
    var code: String
    /// What the QR code holds: the address with the code.
    var qr: String
    var expires: Date
    var fallback: String?

    func invite(_ display: String) -> String {
        "Vendetta for \(display)\nOpen \(address) and enter the code \(code).\nThe code works until \(expires.formatted(date: .omitted, time: .shortened))."
    }
}

/// Adding a person, as it goes.
struct AddingPerson: Hashable, Identifiable, Sendable {
    var name: String
    var display: String
    var line: String
    var failed: String?
    var card: ConnectCard?
    var id: String { name }
}

@MainActor
@Observable
final class PeopleStore {
    private(set) var overview: PeopleOverview?
    private(set) var error: String?
    /// People being added, by name.
    private(set) var adding: [String: AddingPerson] = [:]
    /// Changes on their way, by `target|what`.
    private(set) var busy: Set<String> = []
    private var fixture = PeopleFixture()

    func load() async {
        overview = fixture.overview
        error = nil
    }

    func person(_ name: String) -> SharingPerson? { overview?.people.first { $0.name == name } }

    func project(owner: String?, name: String) -> ProjectSharing? {
        overview?.projects.first { $0.owner == owner && $0.name == name }
    }

    /// What `target` gets, with where each comes from.
    func items(_ target: ShareTarget) -> [SharedItem] {
        switch target {
        case .everyone: overview?.everyone ?? []
        case .person(let name): person(name)?.sharing ?? []
        case .project(let owner, let name): project(owner: owner, name: name)?.sharing ?? []
        }
    }

    func set(_ target: ShareTarget, _ what: ShareWhat, on: Bool, label: String? = nil) async {
        let key = "\(target)|\(what.key)"
        busy.insert(key)
        defer { busy.remove(key) }
        fixture.set(target, what, on: on, label: label)
        overview = fixture.overview
    }

    func isBusy(_ target: ShareTarget, _ what: ShareWhat) -> Bool { busy.contains("\(target)|\(what.key)") }

    /// What a picker offers for `kind`.
    func options(_ kind: ShareWhat.Kind) -> [PickOption] { fixture.options(kind) }

    /// Single items matching `query`, for Passwords' search.
    func searchItems(_ query: String) async -> [PickOption] {
        let query = query.trimmingCharacters(in: .whitespaces).lowercased()
        guard !query.isEmpty else { return [] }
        return fixture.items.filter { $0.label.lowercased().contains(query) || ($0.vault ?? "").lowercased().contains(query) }
    }

    func setOwnMaster(_ name: String, _ on: Bool) async {
        fixture.update(name) { $0.ownMaster = on }
        overview = fixture.overview
    }

    func rename(_ name: String, to display: String) async {
        fixture.update(name) { $0.display = display }
        overview = fixture.overview
    }

    func remove(_ name: String) async {
        fixture.remove(name)
        overview = fixture.overview
    }

    func update(_ name: String) async {
        fixture.update(name) { $0.outdated = false }
        overview = fixture.overview
    }

    func share(project: String, with person: String) async {
        fixture.share(project: project, with: person, on: true)
        overview = fixture.overview
    }

    func unshare(project: String, with person: String) async {
        fixture.share(project: project, with: person, on: false)
        overview = fixture.overview
    }

    func leave(project: String, owner: String) async {
        fixture.leave(project: project, owner: owner)
        overview = fixture.overview
    }

    /// A fresh code for a person's devices.
    func connect(_ name: String) async -> ConnectCard? {
        guard let person = person(name) else { return nil }
        return PeopleFixture.card(person.address, fallback: person.fallback)
    }

    func add(display: String) async {
        let name = Self.suggest(display)
        guard !name.isEmpty else { return }
        adding[name] = AddingPerson(name: name, display: display, line: "Making \(display)'s Vendetta…")
        try? await Task.sleep(for: .seconds(VendettaApp.testing ? 0.5 : 1.5))
        adding[name]?.line = "Starting \(display)'s Vendetta…"
        try? await Task.sleep(for: .seconds(VendettaApp.testing ? 0.5 : 1.5))
        let person = fixture.add(name: name, display: display)
        overview = fixture.overview
        adding[name]?.line = "\(display) is ready"
        adding[name]?.card = PeopleFixture.card(person.address, fallback: nil)
    }

    func retryAdd(_ name: String) async {
        guard let display = adding[name]?.display else { return }
        await add(display: display)
    }

    func doneAdding(_ name: String) { adding[name] = nil }

    /// Problems with a new person's name, or nil.
    func nameProblem(_ display: String) -> String? {
        let trimmed = display.trimmingCharacters(in: .whitespaces)
        if trimmed.isEmpty { return nil }
        if Self.suggest(trimmed).isEmpty { return "Use at least one letter or digit." }
        if trimmed.count > 64 { return "Keep it under 64 characters." }
        let taken = (overview?.people ?? []).contains {
            $0.name == Self.suggest(trimmed) || $0.display.caseInsensitiveCompare(trimmed) == .orderedSame
        }
        return taken ? "Someone has that name already." : nil
    }

    /// The name on this computer a display name becomes.
    static func suggest(_ display: String) -> String {
        let folded = display.folding(options: [.diacriticInsensitive, .caseInsensitive], locale: nil).lowercased()
        let kept = folded.unicodeScalars.filter { CharacterSet.lowercaseLetters.contains($0) || CharacterSet.decimalDigits.contains($0) }
        return String(String.UnicodeScalarView(kept).prefix(32))
    }
}

// MARK: - Words

extension PeopleOverview {
    /// You's one line: how many projects, and with whom they are shared.
    var mine: String {
        let projects = projects.filter { $0.owner == nil }
        let shared = projects.filter { !$0.sharedWith.isEmpty }
        let people = Set(shared.flatMap(\.sharedWith)).sorted().map { name in self.people.first { $0.name == name }?.display ?? name }
        var line = projects.count == 1 ? "1 project" : "\(projects.count) projects"
        if !shared.isEmpty {
            line += " · \(shared.count) shared with " + (people.count == 1 ? people[0] : "\(people.count) people")
        }
        return line
    }
}

extension SharingPerson {
    /// People's one line: what they get, then their projects.
    var summary: String {
        if needsFixing { return "Address not live yet" }
        if status == .starting { return "Starting…" }
        let switches = ShareWhat.Kind.allCases.filter(\.isSwitch).filter { kind in sharing.contains { $0.what.kind == kind } }
        let rest = sharing.filter { !$0.what.kind.isSwitch }.count
        var parts = switches.map(\.title)
        if rest > 0 { parts.append("\(rest) more") }
        if parts.isEmpty { parts.append("Nothing shared") }
        let theirs = projects.filter { if case .theirs = $0.relation { true } else { false } }.count
        if theirs > 0 { parts.append(theirs == 1 ? "1 project" : "\(theirs) projects") }
        return parts.joined(separator: " · ")
    }

    var statusLine: String {
        var parts: [String] = []
        switch (status, addressState) {
        case (_, .fix): parts.append("Address not live yet")
        case (.starting, _): parts.append("Starting")
        case (.offline, _), (_, .offline): parts.append("Offline")
        case (.online, _): parts.append("Online")
        }
        if let github { parts.append("GitHub \(github)") }
        return parts.joined(separator: " · ")
    }

    var tone: Color {
        if needsFixing { return Quiet.ask }
        switch status {
        case .online: return addressState == .offline ? Quiet.faint : Quiet.live
        case .starting: return Quiet.ready
        case .offline: return Quiet.faint
        }
    }
}

extension Array where Element == SharedItem {
    /// One line: the names, then how many come from elsewhere.
    func line(_ kind: ShareWhat.Kind) -> String? {
        let mine = filter { $0.what.kind == kind && $0.source == .here }.map(\.label)
        let others = filter { $0.what.kind == kind && $0.source != .here }
        var parts: [String] = []
        if !mine.isEmpty { parts.append(mine.prefix(3).joined(separator: ", ") + (mine.count > 3 ? " +\(mine.count - 3)" : "")) }
        if let source = others.first?.source {
            parts.append("+\(others.count) \(source.from)")
        }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    func count(_ kind: ShareWhat.Kind) -> Int { filter { $0.what.kind == kind }.count }

    func has(_ what: ShareWhat) -> SharedItem? { first { $0.what == what } }
}

extension ShareSource {
    var from: String {
        switch self {
        case .here: ""
        case .everyone: "from Everyone"
        case .person(let name): "from \(name)"
        }
    }
}

// MARK: - Fixture

/// The people a fresh app shows until the contract's methods answer: Nora
/// online with projects both ways, Acme-web outdated, Vasil's address waiting.
struct PeopleFixture {
    var everyone: [SharedItem] = [.init(what: .skill("writing-plans"), label: "writing-plans")]
    /// What a new person gets on themselves.
    static let starting: [SharedItem] = [.init(what: .claude, label: "Claude"), .init(what: .git, label: "Git"), .init(what: .voice, label: "Voice")]
    var people: [SharingPerson] = [
        SharingPerson(
            name: "nora", display: "Nora", status: .online, address: "vendetta-nora.example.ts.net",
            github: "nora-g",
            projects: [
                .init(name: "pinebox", relation: .theirs(withMe: true)), .init(name: "groceries", relation: .theirs(withMe: false)),
                .init(name: "vendetta", relation: .mine),
            ],
            sharing: PeopleFixture.starting + [
                .init(what: .skill("humanizer"), label: "humanizer"), .init(what: .vault("pass://team"), label: "Team vault"),
                .init(what: .item("pass://github-pat"), label: "GitHub PAT"),
            ]),
        SharingPerson(
            name: "acme-web", display: "Acme-web Company", status: .online, outdated: true,
            address: "vendetta-acme-web.example.ts.net",
            projects: [.init(name: "shop", relation: .theirs(withMe: false))], sharing: PeopleFixture.starting),
        SharingPerson(
            name: "vasil", display: "Vasil", status: .online, address: "vendetta-vasil.example.ts.net",
            addressState: .fix([
                FixStep(
                    label: "Define the service in Tailscale", detail: "Opens the admin console with the name filled in",
                    url: URL(string: "https://login.tailscale.com/admin/services")),
                FixStep(label: "Approve this computer as its host", url: URL(string: "https://login.tailscale.com/admin/machines")),
                FixStep(
                    label: "Or approve every name at once", detail: "Copies a policy snippet",
                    copy: "\"autoApprovers\": {\"services\": {\"svc:vendetta-*\": [\"tag:vendetta\"]}}"),
            ]),
            fallback: "arch.example.ts.net:8746", ownMaster: false, sharing: [.init(what: .claude, label: "Claude"), .init(what: .git, label: "Git")]),
    ]
    var projects: [ProjectSharing] = [
        ProjectSharing(name: "vendetta", sharedWith: ["nora"], sharing: [.init(what: .mcp("gateway"), label: "gateway"), .init(what: .vault("pass://agents"), label: "Agents vault")]),
        ProjectSharing(name: "xdealer"),
        ProjectSharing(name: "site", container: false),
        ProjectSharing(name: "pinebox", owner: "nora", sharedWithMe: true, sharing: [.init(what: .mcp("gateway"), label: "gateway")]),
        ProjectSharing(name: "groceries", owner: "nora"),
        ProjectSharing(name: "shop", owner: "acme-web"),
    ]

    static let skills = ["humanizer", "writing-plans", "systematic-debugging", "copywriting", "cloudflare"]
    static let servers: [(String, String)] = [("gateway", "Running"), ("brave", "Running"), ("ebag", "Stopped")]
    static let vaults: [(String, String)] = [("pass://team", "Team vault"), ("pass://agents", "Agents vault"), ("pass://homelab", "Homelab")]
    var items: [PickOption] = [
        .init(what: .item("pass://github-pat"), label: "GitHub PAT", vault: "Homelab"),
        .init(what: .item("pass://cloudflare"), label: "Cloudflare API token", vault: "Homelab"),
        .init(what: .item("pass://forgejo"), label: "Forgejo bot", vault: "Team vault"),
        .init(what: .item("pass://r2"), label: "R2 upload token", vault: "Agents vault"),
    ]

    static func card(_ address: String, fallback: String?) -> ConnectCard {
        let code = String((0..<6).map { _ in "ABCDEFGHJKMNPQRSTUVWXYZ23456789".randomElement()! })
        let shown = "\(code.prefix(3))-\(code.suffix(3))"
        return ConnectCard(
            address: "https://\(address)", code: shown, qr: "https://\(address)/#pair=\(code)",
            expires: Date().addingTimeInterval(15 * 60), fallback: fallback)
    }

    /// Each list resolved: a person's own plus Everyone's; a project's own
    /// plus Everyone's, plus its owner's for a person's.
    var overview: PeopleOverview {
        let resolvedPeople = people.map { person in
            var person = person
            person.sharing = merged(person.sharing.filter { $0.source == .here }, everyone.map { item(item: $0, .everyone) })
            return person
        }
        let resolvedProjects = projects.map { project in
            var project = project
            var inherited = everyone.map { item(item: $0, .everyone) }
            if let owner = project.owner, let person = people.first(where: { $0.name == owner }) {
                inherited = merged(person.sharing.map { item(item: $0, .person(person.display)) }, inherited)
            }
            project.sharing = merged(project.sharing.filter { $0.source == .here }, inherited)
            return project
        }
        return PeopleOverview(everyone: everyone, people: resolvedPeople, projects: resolvedProjects)
    }

    private func item(item: SharedItem, _ source: ShareSource) -> SharedItem {
        var item = item
        item.source = source
        return item
    }

    /// `own` first, then what `inherited` adds that `own` has not.
    private func merged(_ own: [SharedItem], _ inherited: [SharedItem]) -> [SharedItem] {
        own + inherited.filter { item in !own.contains { $0.what == item.what } }
    }

    mutating func set(_ target: ShareTarget, _ what: ShareWhat, on: Bool, label: String?) {
        let label = label ?? Self.label(what, items: items)
        func apply(_ list: inout [SharedItem]) {
            list.removeAll { $0.what == what }
            if on { list.append(SharedItem(what: what, label: label)) }
        }
        switch target {
        case .everyone: apply(&everyone)
        case .person(let name):
            if let index = people.firstIndex(where: { $0.name == name }) { apply(&people[index].sharing) }
        case .project(let owner, let name):
            if let index = projects.firstIndex(where: { $0.owner == owner && $0.name == name }) { apply(&projects[index].sharing) }
        }
    }

    static func label(_ what: ShareWhat, items: [PickOption]) -> String {
        switch what {
        case .claude: "Claude"
        case .git: "Git"
        case .voice: "Voice"
        case .skill(let name), .mcp(let name): name
        case .vault(let ref): vaults.first { $0.0 == ref }?.1 ?? ref
        case .item(let ref): items.first { $0.what == .item(ref) }?.label ?? ref
        }
    }

    func options(_ kind: ShareWhat.Kind) -> [PickOption] {
        switch kind {
        case .skills:
            Self.skills.map { name in
                PickOption(
                    what: .skill(name), label: name,
                    problem: name == "cloudflare" ? "Another source has a skill named cloudflare" : nil)
            }
        case .mcp:
            Self.servers.map { PickOption(what: .mcp($0.0), label: $0.0, detail: $0.1) }
        case .passwords:
            Self.vaults.map { PickOption(what: .vault($0.0), label: $0.1, detail: "Whole vault") } + items
        case .claude, .git, .voice: []
        }
    }

    mutating func update(_ name: String, _ change: (inout SharingPerson) -> Void) {
        if let index = people.firstIndex(where: { $0.name == name }) { change(&people[index]) }
    }

    mutating func remove(_ name: String) {
        people.removeAll { $0.name == name }
        projects.removeAll { $0.owner == name }
        for index in projects.indices { projects[index].sharedWith.removeAll { $0 == name } }
    }

    mutating func add(name: String, display: String) -> SharingPerson {
        let person = SharingPerson(
            name: name, display: display, status: .online, address: "vendetta-\(name).example.ts.net", sharing: Self.starting)
        people.append(person)
        return person
    }

    mutating func share(project: String, with person: String, on: Bool) {
        guard let index = projects.firstIndex(where: { $0.owner == nil && $0.name == project }) else { return }
        projects[index].sharedWith.removeAll { $0 == person }
        if on { projects[index].sharedWith.append(person) }
        update(person) { person in
            person.projects.removeAll { $0.relation == .mine && $0.name == project }
            if on { person.projects.append(.init(name: project, relation: .mine)) }
        }
    }

    mutating func leave(project: String, owner: String) {
        if let index = projects.firstIndex(where: { $0.owner == owner && $0.name == project }) { projects[index].sharedWithMe = false }
        update(owner) { person in
            if let index = person.projects.firstIndex(where: { $0.name == project && $0.relation != .mine }) {
                person.projects[index].relation = .theirs(withMe: false)
            }
        }
    }
}
