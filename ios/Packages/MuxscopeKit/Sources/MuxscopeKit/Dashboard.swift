import Foundation

/// A lane of the overview's dashboard: what the owner is needed for, what
/// works, what waits for a prompt, and what ended today.
public enum DashboardLane: String, CaseIterable, Codable, Sendable, Identifiable {
    case needs, working, ready, ended

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .needs: return "Needs you"
        case .working: return "Working"
        case .ready: return "Ready"
        case .ended: return "Ended today"
        }
    }

    /// The tab's name on a phone, where the strip is narrow.
    public var shortTitle: String { self == .ended ? "Ended" : title }

    /// The state its glyph shows.
    public var state: AgentState {
        switch self {
        case .needs: return .question
        case .working: return .running
        case .ready: return .idle
        case .ended: return .exited
        }
    }
}

/// What the owner narrowed the dashboard to; empty lists keep everything.
public struct DashboardFilter: Codable, Equatable, Hashable, Sendable {
    public var projects: [String]
    public var providers: [String]
    public var query: String
    /// Managers' chats picked: each shows with its whole team, members and
    /// their own teams at any depth.
    public var managers: [String]
    /// Every chat's managers' chats, from the chats: what the team filter
    /// follows, not a filter itself; never saved.
    public var teams: [String: [String]]

    public init(
        projects: [String] = [], providers: [String] = [], query: String = "", managers: [String] = [],
        teams: [String: [String]] = [:]
    ) {
        self.projects = projects
        self.providers = providers
        self.query = query
        self.managers = managers
        self.teams = teams
    }

    enum CodingKeys: String, CodingKey { case projects, providers, query, managers, teams }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        projects = try c.decodeIfPresent([String].self, forKey: .projects) ?? []
        providers = try c.decodeIfPresent([String].self, forKey: .providers) ?? []
        query = try c.decodeIfPresent(String.self, forKey: .query) ?? ""
        managers = try c.decodeIfPresent([String].self, forKey: .managers) ?? []
        teams = try c.decodeIfPresent([String: [String]].self, forKey: .teams) ?? [:]
    }

    /// Nothing picked and nothing searched.
    public var isEmpty: Bool { chips.isEmpty }

    /// Every chat's managers, as the team filter follows them.
    public static func teams(_ topics: [String: Topic]) -> [String: [String]] {
        topics.compactMapValues { $0.managers.isEmpty ? nil : $0.managers }
    }

    /// This filter following the chats' teams, which also name the managers the team menu offers.
    public func following(_ topics: [String: Topic]) -> DashboardFilter {
        var filter = self
        filter.teams = Self.teams(topics)
        return filter
    }

    /// What a device keeps of it: the picks, without the search or the teams.
    public var kept: DashboardFilter { DashboardFilter(projects: projects, providers: providers, managers: managers) }

    /// One active part of the filter, as a chip that removes it.
    public enum Chip: Hashable, Sendable, Identifiable {
        case project(String)
        case provider(String)
        case team(String)
        case search(String)

        public var id: String {
            switch self {
            case .project(let name): return "project:\(name)"
            case .provider(let name): return "provider:\(name)"
            case .team(let chat): return "team:\(chat)"
            case .search: return "search"
            }
        }
    }

    /// Every active part: each project, each provider, each team, the search.
    public var chips: [Chip] {
        let query = query.trimmingCharacters(in: .whitespaces)
        return projects.map(Chip.project) + providers.map(Chip.provider) + managers.map(Chip.team)
            + (query.isEmpty ? [] : [.search(query)])
    }

    /// The filter without one of its parts.
    public func removing(_ chip: Chip) -> DashboardFilter {
        var filter = self
        switch chip {
        case .project(let name): filter.projects.removeAll { $0 == name }
        case .provider(let name): filter.providers.removeAll { $0 == name }
        case .team(let chat): filter.managers.removeAll { $0 == chat }
        case .search: filter.query = ""
        }
        return filter
    }

    /// Picks or drops one manager's team.
    public func toggling(team chat: String) -> DashboardFilter {
        var filter = self
        if let index = filter.managers.firstIndex(of: chat) { filter.managers.remove(at: index) } else { filter.managers.append(chat) }
        return filter
    }
}

/// One agent on the dashboard: where it is in the overview's lists, under a
/// key (its conversation) that stays the same as it moves between lanes.
public struct DashboardCard: Codable, Equatable, Hashable, Sendable, Identifiable {
    public var key: String
    /// `attention`, `running`, `ready`, or `ended`.
    public var list: String
    public var index: Int

    public var id: String { key }

    public init(key: String, list: String, index: Int) {
        self.key = key
        self.list = list
        self.index = index
    }
}

/// The overview as lanes of cards, from the kit's `dashboard_lanes`, with the
/// projects and providers its filters offer.
public struct Dashboard: Equatable, Sendable {
    public struct Lane: Codable, Equatable, Sendable {
        public var id: DashboardLane
        public var cards: [DashboardCard]

        public init(id: DashboardLane, cards: [DashboardCard]) {
            self.id = id
            self.cards = cards
        }
    }

    public var lanes: [Lane]
    public var projects: [String]
    public var providers: [String]
    /// The chats of the managers with a card on the dashboard, by title: the team filter's choices.
    public var managers: [String]

    public init(
        lanes: [Lane] = DashboardLane.allCases.map { Lane(id: $0, cards: []) }, projects: [String] = [], providers: [String] = [],
        managers: [String] = []
    ) {
        self.lanes = lanes
        self.projects = projects
        self.providers = providers
        self.managers = managers
    }

    private struct Reply: Decodable {
        var lanes: [Lane]
        var projects: [String]
        var providers: [String]
        var managers: [String]?
    }

    /// The dashboard for an overview and a filter, as the kit lays it out.
    public static func read(_ overview: WireOverview, filter: DashboardFilter = DashboardFilter()) -> Dashboard {
        guard let data = try? JSONEncoder().encode(overview), let json = String(data: data, encoding: .utf8),
            let filterData = try? JSONEncoder().encode(filter), let filterJSON = String(data: filterData, encoding: .utf8)
        else { return Dashboard() }
        return parse(dashboardLanes(overview: json, filter: filterJSON))
    }

    /// The kit's reply; every lane, empty, when it cannot be read.
    public static func parse(_ json: String) -> Dashboard {
        guard let reply = try? JSONDecoder().decode(Reply.self, from: Data(json.utf8)) else { return Dashboard() }
        let lanes = DashboardLane.allCases.map { lane in
            reply.lanes.first { $0.id == lane } ?? Lane(id: lane, cards: [])
        }
        return Dashboard(lanes: lanes, projects: reply.projects, providers: reply.providers, managers: reply.managers ?? [])
    }

    public func cards(_ lane: DashboardLane) -> [DashboardCard] {
        lanes.first { $0.id == lane }?.cards ?? []
    }

    public func count(_ lane: DashboardLane) -> Int { cards(lane).count }

    /// The lane a card is in, by key.
    public func lane(of key: String) -> DashboardLane? {
        lanes.first { $0.cards.contains { $0.key == key } }?.id
    }

    /// The lane a phone opens on: Needs you when anything needs the owner, else Working.
    public var opening: DashboardLane { count(.needs) > 0 ? .needs : .working }
}

extension WireOverview {
    /// The agent a dashboard card points at.
    public func agent(_ card: DashboardCard) -> WireOverviewAgent? {
        let list: [WireOverviewAgent]
        switch card.list {
        case "attention": list = attention
        case "running": list = running
        case "ready": list = ready
        case "ended": list = ended
        default: return nil
        }
        return list.indices.contains(card.index) ? list[card.index] : nil
    }

    /// The dashboard's verdict: how many agents need the owner and work, or all quiet.
    public var verdict: String {
        var parts: [String] = []
        if !attention.isEmpty { parts.append(attention.count == 1 ? "1 agent needs you" : "\(attention.count) agents need you") }
        if !running.isEmpty { parts.append("\(running.count) working") }
        return parts.isEmpty ? "all quiet" : parts.joined(separator: " · ")
    }

    /// The colour of a project the overview names, or of another person's shared one.
    public func color(_ project: String, person: String? = nil) -> UInt32? {
        colors?.first { $0.project == project && $0.person == person }?.color
    }

    /// Every kept colour by project, a shared one's as `project@person`.
    public var projectColors: [String: UInt32] {
        var map: [String: UInt32] = [:]
        for kept in colors ?? [] { map[kept.person.map { "\(kept.project)@\($0)" } ?? kept.project] = kept.color }
        return map
    }

    /// The overview with a project's colour changed, as the next read will say.
    public func recolored(_ project: String, person: String? = nil, to color: UInt32) -> WireOverview {
        var kept = (colors ?? []).filter { !($0.project == project && $0.person == person) }
        kept.append(WireProjectColor(project: project, person: person, color: color))
        return WireOverview(
            as_of_ms: as_of_ms, attention: attention, running: running, ready: ready, ended: ended, projects: projects,
            schedules: schedules, tasks: tasks, project_files: project_files, colors: kept)
    }
}

extension WireOverviewAgent {
    /// What a card's second line says: the question or approval asked, what
    /// it is doing, or, ready, its last reply.
    public var cardLine: String {
        if state == .idle, let reply = peek?.last(where: { !$0.owner && !$0.text.isEmpty }) { return reply.text }
        return detail
    }

    /// The card's line is a tool call, drawn in mono: a name and its arguments, as `Bash(cargo test)`.
    public var cardLineIsCall: Bool {
        guard state == .running || state == .approval else { return false }
        return Self.isCall(detail)
    }

    static func isCall(_ text: String) -> Bool {
        let line = text.drop { $0 == "⏺" || $0 == " " }
        guard let open = line.firstIndex(of: "("), open > line.startIndex, line.last == ")" else { return false }
        return line[line.startIndex..<open].allSatisfy { $0.isLetter || $0.isNumber || "_:.-".contains($0) }
    }
}

/// A chat's team on a dashboard card: a manager's team size, or a member's first manager.
public enum TeamBadge: Equatable, Sendable {
    case manages(Int)
    case member(of: String)

    public var text: String {
        switch self {
        case .manages(let count): return "Manages \(count)"
        case .member(let manager): return "↳ \(manager)"
        }
    }

    /// The badge for the agent of chat `topic`; none without a chat or a team.
    public static func of(_ topic: String?, in topics: [String: Topic]) -> TeamBadge? {
        guard let topic, let chat = topics[topic] else { return nil }
        if chat.manager {
            return .manages(topics.values.filter { $0.managers.contains(topic) }.count)
        }
        if let first = chat.managers.first, let manager = topics[first] { return .member(of: manager.title) }
        return nil
    }
}

/// What a needs-you card answers in place from its chat: the open question's
/// options when one press answers it, Allow and Deny for a permission dialog,
/// or nothing, which the card offers as Open.
public enum CardAnswer: Equatable, Sendable {
    /// The question's options, the recommended first, each pressing its own button.
    case options(message: Message, prompt: String, options: [QuestionCard.Option])
    case approval(message: Message, allow: Choice, deny: Choice)

    public var message: Message {
        switch self {
        case .options(let message, _, _), .approval(let message, _, _): return message
        }
    }

    /// The answer for a chat's messages, newest last: its newest open menu.
    public static func of(_ messages: [Message]) -> CardAnswer? {
        for message in messages.reversed() where message.from == .agent && !message.buttons.isEmpty {
            if let card = QuestionCard(message: message) {
                // One question, one choice, nothing typed: anything more opens the chat.
                guard !card.multi, !card.freeform, (card.steps ?? 1) <= 1, !card.review, !card.options.isEmpty else { return nil }
                let options = card.options.filter(\.recommended) + card.options.filter { !$0.recommended }
                return .options(message: message, prompt: card.prompt, options: options)
            }
            let choices = message.buttons.flatMap { $0 }
            if let allow = choices.first(where: { $0.data.hasSuffix(":allow") }),
                let deny = choices.first(where: { $0.data.hasSuffix(":deny") })
            {
                return .approval(message: message, allow: allow, deny: deny)
            }
        }
        return nil
    }
}
