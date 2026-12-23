import Foundation
import VendettaKit

#if DEBUG

/// A mock plugin call refused, with what the plugin says.
struct MockRefusal: Error {
    var message: String
}

// MARK: The mock's plugins, as messaging serves them

/// The dashboard plugin's Overview page and its nav entry, built from the
/// mock's overview as `plugins/dashboard/src/page.rs` builds it from the
/// worker's, and its patches as messaging sends them.
extension MockSocket {
    /// A page as a mock plugin builds it.
    struct MockPage {
        var title: String
        var root: String
        var nodes: [String: JSON]
    }

    /// The page as each open one was last sent, by `plugin/page`.
    nonisolated(unsafe) static var uiSent: [String: (rev: Double, page: MockPage)] = [:]
    /// The contributions as last sent.
    nonisolated(unsafe) static var uiContributions: [JSON]?
    /// The socket the app reads now: only it gets the plugins' frames, so a
    /// socket a finished test left behind piles up nothing. Sockets claim it on
    /// their sessions' threads while tests read it on the main one: a weak
    /// reference loaded while it is stored frees its side table twice, so it is
    /// held behind a lock.
    static var uiOwner: MockSocket? {
        get { uiOwnerLock.withLock { uiOwnerHeld } }
        set { uiOwnerLock.withLock { uiOwnerHeld = newValue } }
    }
    private static let uiOwnerLock = NSLock()
    nonisolated(unsafe) private static weak var uiOwnerHeld: MockSocket?
    /// A reread is waiting: events within half a second make one.
    nonisolated(unsafe) static var uiPending = false

    /// Every contribution: the dashboard's nav entry with its badge, then the other mock plugins'.
    func contributions() -> [JSON] {
        let needs = Self.lanes(overview())["needs"]?.count(where: Self.counted) ?? 0
        var list: [JSON] = [
            ["plugin": "dashboard", "id": "overview", "slot": "nav", "label": "Overview", "icon": ["symbol": "grid"],
             "home": true, "order": 0, "badge": .number(Double(needs)), "on": ["page": "overview"]],
        ]
        if MockApps.on { list += MockApps.contributions }
        if MockResources.on { list.append(MockResources.contribution()) }
        return list + diffContributions + forgesContributions
    }

    /// This socket reads the plugins' pages now, unless a newer one does: a model a finished
    /// test left running reconnects and reopens its pages, and must not take them from the
    /// model in use, whose patches would then go to it.
    func claimUi() {
        Self.uiOwnerLock.withLock {
            if let owner = Self.uiOwnerHeld, owner !== self, owner.generation > generation { return }
            Self.uiOwnerHeld = self
        }
    }

    /// The `ui` frame.
    func uiFrame() -> JSON {
        claimUi()
        MockResources.startTicking()
        let list = contributions()
        Self.uiContributions = list
        return ["type": "ui", "version": 1, "contributions": .array(list)]
    }

    /// A plugin's page as it stands; nil when it has none of that name.
    func mockPage(_ plugin: String, _ page: String) -> MockPage? {
        if plugin == "dashboard", page == "overview" {
            var nodes = Self.dashboardPage(overview())
            if MockResources.on { MockResources.overview(&nodes) }
            return MockPage(title: "Overview", root: "top", nodes: nodes)
        }
        if plugin == "dashboard", page == "projects" {
            return MockPage(title: "Projects", root: "top", nodes: Self.projectsPage(overview()))
        }
        if MockResources.on, plugin == "resources", page == "resources" { return MockResources.page() }
        if MockSocket.togglesOn, plugin == "vendetta", page == "settings" { return MockSocket.togglesPage() }
        if MockApps.on, let found = MockApps.page(plugin, page) { return found }
        return nil
    }

    /// `ui_open`, `ui_close`, and `ui_action`; true when it was one.
    func handleUi(_ frame: JSON) -> Bool {
        let plugin = frame["plugin"].string ?? "", page = frame["page"].string
        let key = "\(plugin)/\(page ?? "")"
        switch frame["type"].string {
        case "ui_open":
            claimUi()
            guard let built = mockPage(plugin, page ?? "") else {
                push(["type": "ui_page", "request": frame["request"], "plugin": frame["plugin"], "page": frame["page"], "gone": true])
                return true
            }
            let rev = (Self.uiSent[key]?.rev ?? 0) + 1
            Self.uiSent[key] = (rev, built)
            push([
                "type": "ui_page", "request": frame["request"], "plugin": .string(plugin), "page": .string(page ?? ""), "rev": .number(rev),
                "title": .string(built.title), "root": .string(built.root), "nodes": .object(built.nodes),
            ])
            return true
        case "ui_close":
            Self.uiSent[key] = nil
            return true
        case "ui_action":
            // Only the model in use acts: a newer socket is a finished test's model reconnecting.
            Self.uiOwner = self
            action(frame)
            return true
        default:
            return false
        }
    }

    /// A `ui_action`: the node's `on` (or its action's, or its ask's
    /// choice's) as the plugin published it, run by the plugin that owns it;
    /// its page's patch, then the answer.
    private func action(_ frame: JSON) {
        let plugin = frame["plugin"].string ?? "", page = frame["page"].string
        let request = frame["request"]
        func answer(_ result: Result<JSON, MockRefusal>) {
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: 250_000_000)
                self.refreshUi()
                switch result {
                case .success(let value):
                    var out: [String: JSON] = ["type": "ui_action_result", "request": request, "ok": true]
                    for (key, field) in value.object ?? [:] { out[key] = field }
                    self.push(.object(out))
                case .failure(let refusal):
                    self.push(["type": "ui_action_result", "request": request, "ok": false, "message": .string(refusal.message)])
                }
            }
        }
        let node = frame["node"].string ?? ""
        var on: JSON = .null
        if let page {
            guard let built = mockPage(plugin, page), let found = built.nodes[node] else {
                return answer(.failure(.init(message: "That is no longer on the page.")))
            }
            let item = frame["item"].int, choice = frame["choice"].int
            let source = item.map { found["actions"][$0] } ?? found
            on = choice.map { source["ask"]["choices"][$0]["on"] } ?? source["on"]
        } else {
            on = (Self.uiContributions ?? []).first { $0["plugin"].string == plugin && $0["id"].string == node }?["on"] ?? .null
        }
        guard on["action"].string != nil else { return answer(.failure(.init(message: "Nothing to run there."))) }
        if plugin == "dashboard", page == "projects", on["action"].string == "pin_project", let project = on["args"]["project"].string {
            let pinned = on["args"]["pinned"].bool ?? false
            Self.pinned.set(project: project, pinned: pinned)
            push(["type": "pinned", "agents": .array(Self.pinned.agents.map(JSON.string)), "projects": .array(Self.pinned.projects.map(JSON.string))])
            return answer(.success(["notice": .string(pinned ? "Pinned project" : "Unpinned project")]))
        }
        if MockApps.on, let result = MockAppsPlugin.shared.call(plugin: plugin, on: on, context: frame["context"]) {
            return answer(result)
        }
        answer(.failure(.init(message: plugin == "dashboard" ? "The dashboard has no actions" : "No plugin answers that.")))
    }

    /// After an event: one reread for every event within half a second, as
    /// the plugin settles before it reads, never one per event.
    func refreshUiSoon() {
        // The world is one: an event on any socket rereads the pages of the one in use.
        guard Self.uiOwner != nil, !Self.uiPending else { return }
        Self.uiPending = true
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 500_000_000)
            Self.uiPending = false
            Self.uiOwner?.refreshUi()
        }
    }

    /// Each open page's patch, and the contributions when they changed.
    func refreshUi() {
        guard Self.uiOwner === self else { return }
        for (key, sent) in Self.uiSent {
            let parts = key.split(separator: "/", maxSplits: 1).map(String.init)
            guard parts.count == 2, let built = mockPage(parts[0], parts[1]) else { continue }
            var set: [String: JSON] = [:]
            for (node, value) in built.nodes where sent.page.nodes[node] != value { set[node] = value }
            for node in sent.page.nodes.keys where built.nodes[node] == nil { set[node] = .null }
            guard !set.isEmpty || built.root != sent.page.root || built.title != sent.page.title else { continue }
            let rev = sent.rev + 1
            Self.uiSent[key] = (rev, built)
            var patch: [String: JSON] = [
                "type": "ui_patch", "plugin": .string(parts[0]), "page": .string(parts[1]), "rev": .number(rev), "set": .object(set),
            ]
            if built.root != sent.page.root { patch["root"] = .string(built.root) }
            if built.title != sent.page.title { patch["title"] = .string(built.title) }
            push(.object(patch))
        }
        if Self.uiContributions != contributions() { push(uiFrame()) }
    }

    // MARK: The page, as page.rs builds it

    static let lanes: [(id: String, list: String, title: String, tab: String, state: String, empty: String)] = [
        ("needs", "attention", "Needs you", "Needs you", "question", "Nothing waiting"),
        ("working", "running", "Working", "Working", "running", "Nothing working"),
        ("ready", "ready", "Ready", "Ready", "idle", "Nothing ready"),
        ("ended", "ended", "Ended today", "Ended", "exited", "Nothing ended today"),
    ]

    /// An agent's identity in the lanes, as the worker's `lane_key`.
    private static func key(_ agent: JSON) -> String {
        let conversation = agent["conversation_key"].string ?? ""
        return conversation.isEmpty ? agent["id"].string ?? "" : conversation
    }

    /// Whether an agent shows only once muted ones are asked for.
    private static func quiet(_ agent: JSON) -> Bool { agent["muted"] == true && agent["state"] != "approval" }

    /// Why the owner's list holds an agent's chat back, as messaging knows it.
    private static func putAway(_ agent: JSON) -> String? {
        guard let topic = agent["topic"].string else { return nil }
        if settledChats.contains(topic) { return "settled" }
        return snoozed[topic].flatMap { $0 > Date().timeIntervalSince1970 * 1000 ? "snoozed" : nil }
    }

    /// As the server's sweep: a snoozed chat is awake again at its time.
    func wakeMock(_ topic: String, at until: Double) {
        let wait = until / 1000 - Date().timeIntervalSince1970
        DispatchQueue.main.asyncAfter(deadline: .now() + wait) { [weak self] in
            guard let self, Self.snoozed[topic] == until else { return }
            Self.snoozed[topic] = nil
            if let awake = snapshot()["topics"].array?.first(where: { $0["id"].string == topic }) {
                event(["type": "topic", "topic": awake])
            }
        }
    }

    /// Whether the Overview's counts hold an agent.
    private static func counted(_ agent: JSON) -> Bool { !quiet(agent) && putAway(agent) == nil }

    /// The chats put away, as the Overview's line and a project's row say them.
    private static func awayWords(_ agents: [JSON]) -> String {
        let parts = ["snoozed", "settled"].map { (why: String) -> (Int, String) in (agents.count { putAway($0) == why }, why) }.filter { $0.0 > 0 }
        return parts.map { "\($0.0) \($0.1)" }.joined(separator: " and ") + (parts.reduce(0) { $0 + $1.0 } == 1 ? " chat" : " chats")
    }

    /// Each lane's agents, each once in the first that holds it: one out of usage waits on the owner.
    private static func lanes(_ overview: JSON) -> [String: [JSON]] {
        var seen: Set<String> = []
        var out: [String: [JSON]] = [:]
        for lane in lanes {
            for agent in overview[lane.list].array ?? [] where !key(agent).isEmpty && seen.insert(key(agent)).inserted {
                out[lane.id == "ready" && agent["state"] == "limited" ? "needs" : lane.id, default: []].append(agent)
            }
        }
        return out.mapValues(sortByLastReply)
    }

    /// The project files' notices, on the Overview and on its projects.
    private static func fileNotices(_ overview: JSON, _ nodes: inout [String: JSON]) -> [JSON] {
        var notices: [JSON] = []
        for file in overview["project_files"].array ?? [] {
            let name = file["project"].string ?? ""
            let key = "notice:file:\(file["folder"].string ?? "")"
            guard nodes[key] == nil else { continue }
            let pending = file["pending"].array?.count ?? 0
            let error = file["error"].string.flatMap { $0.isEmpty ? nil : $0 }
            let text: String =
                switch (file["state"].string, error) {
                case ("untrusted", let error?): "vendetta.toml does not check; fix it before trusting its folder: \(error)"
                case ("untrusted", nil): "vendetta.toml waits for you to trust its folder"
                case ("invalid", let error?): "vendetta.toml is invalid: \(error)"
                case ("invalid", nil): "vendetta.toml is invalid"
                case ("missing", _): "vendetta.toml is missing; what it declared runs on"
                default: "\(pending) added to vendetta.toml wait\(pending == 1 ? "s" : "") for your approval"
                }
            nodes[key] = [
                "kind": "notice", "kicker": .string(name), "text": .string(text), "tone": error == nil ? "ask" : "alarm",
                "on": ["navigate": ["project": ["name": .string(name)]]],
            ]
            notices.append(.string(key))
        }
        return notices
    }

    static func dashboardPage(_ overview: JSON) -> [String: JSON] {
        let shown = lanes(overview)
        // Every chat's managers by conversation key, as the worker's `teams` gives them.
        var managers: [String: [String]] = [:]
        for (manager, members) in teams {
            for member in members { managers["conv-\(member)", default: []].append("conv-\(manager)") }
        }
        let leading = Set(managers.values.flatMap { $0 })
        func team(_ card: String) -> [String] {
            var seen = [card]
            var at = 0
            while at < seen.count {
                for manager in managers[seen[at]] ?? [] where !seen.contains(manager) { seen.append(manager) }
                at += 1
            }
            return seen
        }
        var nodes: [String: JSON] = [:]
        var laneKeys: [JSON] = []
        let asking = (shown["needs"] ?? []).count(where: counted), busy = (shown["working"] ?? []).count(where: counted)
        var projects: [(needs: Bool, name: String)] = []
        var liveProjects: Set<String> = []
        var providers: Set<String> = []
        var leaders: [(key: String, title: String)] = []
        var held: [String: [JSON]] = [:]
        for lane in lanes {
            var cards: [JSON] = []
            for agent in shown[lane.id] ?? [] {
                let card = key(agent)
                let project = agent["project"].string ?? ""
                let provider = agent["provider"].string ?? ""
                if lane.id != "ended", !project.isEmpty, counted(agent) { liveProjects.insert(project) }
                let needs = lane.id == "needs" && putAway(agent) == nil
                if let at = projects.firstIndex(where: { $0.name == project }) {
                    projects[at].needs = projects[at].needs || needs
                } else {
                    projects.append((needs, project))
                }
                if !provider.isEmpty { providers.insert(provider) }
                let title = agent["title"].string ?? ""
                if leading.contains(card), !leaders.contains(where: { $0.key == card }) { leaders.append((card, title)) }
                let facets: [String: JSON] = [
                    "project": [.string(project)], "provider": [.string(provider)],
                    "team": .array(team(card).map(JSON.string)), "muted": ["show"], "away": ["show"],
                ]
                var node: [String: JSON] = [
                    "kind": "agent", "style": "card", "agent": agent, "facets": .object(facets),
                    "search": [.string(title), agent["detail"], .string(project), .string(provider)],
                ]
                if quiet(agent) {
                    node["only"] = ["muted": ["show"]]
                } else if let why = putAway(agent) {
                    // Messaging puts these behind the page's line.
                    node["only"] = ["away": ["show"]]
                    held[why, default: []].append(.string("agent:\(card)"))
                }
                // One out of usage waits with nothing to answer.
                if lane.id == "needs", agent["state"] != "limited" { node["answers"] = true }
                if agent["manager"] == true || leading.contains(card) {
                    node["actions"] = [
                        ["label": "Show team", "aria": "Show the team of {title}", "icon": ["symbol": "team"],
                         "on": ["filter": ["team": [.string(card)]]]],
                    ]
                }
                nodes["agent:\(card)"] = .object(node)
                cards.append(.string("agent:\(card)"))
            }
            var node: [String: JSON] = [
                "kind": "lane", "id": .string(lane.id), "title": .string(lane.title), "state": .string(lane.state), "count": "visible",
                "empty": .string(lane.empty), "children": .array(cards),
            ]
            if lane.id == "ended" { node["tab_count"] = false }
            if lane.tab != lane.title { node["tab_title"] = .string(lane.tab) }
            if lane.id == "needs" {
                node["tone"] = "ask"
                node["footer"] = ["coming"]
            }
            nodes["lane:\(lane.id)"] = .object(node)
            laneKeys.append(.string("lane:\(lane.id)"))
        }
        // Each manager's direct members as `team:MANAGER:MEMBER`; muted members stay hidden unless Show muted is on.
        let cardNodes = nodes.filter { $0.key.hasPrefix("agent:") }
        func members(_ manager: String, path: [String]) -> [JSON] {
            (teams[String(manager.dropFirst("conv-".count))] ?? []).compactMap { member -> JSON? in
                let card = "conv-\(member)"
                guard !path.contains(card), case .object(var node) = cardNodes["agent:\(card)"] else { return nil }
                let key = "team:\(manager):\(card)"
                let team = members(card, path: path + [card])
                if !team.isEmpty { node["team"] = .array(team) }
                nodes[key] = .object(node)
                return .string(key)
            }
        }
        for (key, node) in cardNodes {
            let card = String(key.dropFirst("agent:".count))
            let team = members(card, path: [card])
            if !team.isEmpty, case .object(var object) = node {
                object["team"] = .array(team)
                nodes[key] = .object(object)
            }
        }
        nodes["lanes"] = ["kind": "lanes", "open": asking > 0 ? "lane:needs" : "lane:working", "animate": "move", "children": .array(laneKeys)]
        projects.sort { a, b in
            if (a.name == "Chats") != (b.name == "Chats") { return a.name == "Chats" }
            return a.needs != b.needs ? a.needs : a.name < b.name
        }
        leaders.sort { ($0.title, $0.key) < ($1.title, $1.key) }
        let line: [JSON] = held.isEmpty ? [] : [["id": "away", "label": "Put away", "style": "line", "options": [["value": "show", "label": "Shown"]]]]
        nodes["filters"] = [
            "kind": "filter_bar",
            "facets": .array([
                ["id": "muted", "label": "Hide muted", "style": "toggle", "options": [["value": "show", "label": "Show muted"]]],
                ["id": "project", "label": "Project", "style": "menu",
                 "options": .array(projects.filter { !$0.name.isEmpty }.map { ["value": .string($0.name), "label": .string($0.name), "project": ["name": .string($0.name)]] })],
                ["id": "provider", "label": "Harness", "style": "menu",
                 "options": .array(providers.sorted().map { ["value": .string($0), "label": .string($0), "provider": .string($0)] })],
                ["id": "team", "label": "Team", "style": "menu", "icon": ["symbol": "team"],
                 "options": .array(leaders.map { ["value": .string($0.key), "label": .string($0.title)] })],
            ] + line),
        ]
        let verdict = [asking > 0 ? "\(asking) \(asking == 1 ? "needs" : "need") you" : nil, busy > 0 ? "\(busy) working" : nil]
            .compactMap { $0 }.joined(separator: " · ")
        nodes["head"] = [
            "kind": "header", "title": "Overview", "subtitle": .string(verdict.isEmpty ? "All quiet" : verdict), "search": true,
            "search_label": "Search agents", "trailing": ["projects_btn", "new"],
        ]
        nodes["projects_btn"] = [
            "kind": "button", "label": "Projects", "icon": ["symbol": "cards"], "style": "secondary",
            "on": ["page": "projects"],
        ]
        nodes["new"] = [
            "kind": "button", "label": "New agent", "icon": ["symbol": "plus"], "style": "primary", "show": "wide",
            "on": ["navigate": ["new_agent": [:]]],
        ]
        var notices: [JSON] = []
        // A worker an install left on its old build (MUX_REPLACED_WORKER), as plugins/dashboard words it.
        if ProcessInfo.processInfo.environment["MUX_REPLACED_WORKER"] != nil {
            nodes["notice:worker"] = [
                "kind": "notice", "kicker": "Restart the worker", "text": "It still runs the old build", "tone": "alarm",
            ]
            notices.append("notice:worker")
        }
        for schedule in overview["schedules"]["problems"].array ?? [] {
            let id = schedule["id"].string ?? ""
            let name = schedule["name"].string ?? id
            let (kicker, text, tone) =
                switch schedule["status"].string {
                case "recovery": ("Paused", "\(name): check the last run", "ask")
                case "uncertain": ("Last run: outcome unknown", name, "ask")
                default: ("Last run failed", name, "alarm")
                }
            var notice: [String: JSON] = [
                "kind": "notice", "kicker": .string(kicker), "tone": .string(tone), "text": .string(text),
                "on": ["navigate": ["schedule": ["id": .string(id)]]],
            ]
            if let project = schedule["project"].string, !project.isEmpty { notice["project"] = ["name": .string(project)] }
            nodes["notice:schedule:\(id)"] = .object(notice)
            notices.append(.string("notice:schedule:\(id)"))
        }
        notices += fileNotices(overview, &nodes)
        nodes["notices"] = ["kind": "list", "style": "notices", "children": .array(notices)]
        let zone = overview["tasks"]["timezone"]
        let next = overview["schedules"]["next"].array ?? []
        let today = overview["tasks"]["items"].array ?? []
        var coming: [JSON] = []
        for schedule in next.prefix(3) {
            let id = schedule["id"].string ?? ""
            var row: [String: JSON] = [
                "kind": "row", "title": .string(schedule["name"].string ?? id), "spans": [["time": schedule["next_ms"], "style": "run"]],
                "on": ["navigate": ["schedule": ["id": .string(id)]]],
            ]
            if let project = schedule["project"].string, !project.isEmpty { row["project"] = ["name": .string(project)] }
            nodes["run:\(id)"] = .object(row)
            coming.append(.string("run:\(id)"))
        }
        for task in today {
            let id = task["id"].string ?? ""
            var span: [String: JSON] = ["time": task["due_ms"], "style": "due", "all_day": task["all_day"], "zone": zone]
            var row: [String: JSON] = ["kind": "row", "title": task["title"], "on": ["navigate": ["task": ["id": .string(id)]]]]
            if task["overdue"] == true {
                span["tone"] = "alarm"
                row["tone"] = "alarm"
            }
            row["spans"] = [.object(span)]
            nodes["task:\(id)"] = .object(row)
            coming.append(.string("task:\(id)"))
        }
        let projectNames = Set(projects.map(\.name).filter { !$0.isEmpty } + Self.projects.values)
        let activeCount = liveProjects.count
        let projectsText = projectNames.isEmpty ? "None yet"
            : activeCount > 0 ? "\(projectNames.count) · \(activeCount) active" : "\(projectNames.count)"
        nodes["coming:projects"] = ["kind": "row", "title": "Projects", "spans": [["text": .string(projectsText), "faint": true]], "on": ["page": "projects"]]
        coming.append("coming:projects")
        nodes["coming"] = ["kind": "list", "title": "Coming up", "show": "narrow", "children": .array(coming)]
        nodes["strip:projects"] = ["kind": "row", "kicker": "Projects", "label": "Projects", "spans": [["text": .string(projectsText), "faint": .bool(projectNames.isEmpty), "mono": true]], "on": ["page": "projects"]]
        var nextSpans: [JSON] = []
        let more = { (count: Int) -> [JSON] in count > 1 ? [["text": .string("+\(count - 1)"), "faint": true, "mono": true]] : [] }
        if let schedule = next.first {
            nextSpans.append(["time": schedule["next_ms"], "style": "run"])
            nextSpans.append(["text": schedule["name"].string == nil ? schedule["id"] : schedule["name"]])
            if let project = schedule["project"].string, !project.isEmpty { nextSpans.append(["text": .string(project), "faint": true]) }
            nextSpans += more(next.count)
        }
        if next.isEmpty { nextSpans.append(["text": "Nothing scheduled", "faint": true]) }
        nodes["strip:next"] = ["kind": "row", "kicker": "Next", "label": "Next runs", "spans": .array(nextSpans), "on": ["navigate": ["schedules": [:]]]]
        var todaySpans: [JSON] = []
        if today.isEmpty {
            todaySpans.append(["text": "Nothing due", "faint": true])
        } else {
            let overdue = today.filter { $0["overdue"] == true }.count
            if overdue > 0 { todaySpans.append(["text": .string("\(overdue) overdue"), "tone": "alarm"]) }
            todaySpans.append(["text": (today.first { $0["overdue"] == true } ?? today[0])["title"]])
            todaySpans += more(today.count)
        }
        nodes["strip:today"] = ["kind": "row", "kicker": "Today", "label": "Today's tasks", "spans": .array(todaySpans), "on": ["navigate": ["tasks": [:]]]]
        nodes["usage"] = ["kind": "usage"]
        nodes["strip"] = [
            "kind": "stack", "axis": "row", "style": "strip", "show": "wide", "title": "Coming up", "children": ["strip:projects", "strip:next", "strip:today", "usage"],
        ]
        nodes["away:line"] = [
            "kind": "row", "put_away": ["snoozed": .array(held["snoozed"] ?? []), "settled": .array(held["settled"] ?? [])],
            "on": ["filter": ["away": ["show"]]],
        ]
        nodes["away"] = ["kind": "list", "children": ["away:line"]]
        nodes["top"] = ["kind": "stack", "children": ["head", "filters", "notices", "lanes", "away", "strip"]]
        return nodes
    }

    static func projectsPage(_ overview: JSON) -> [String: JSON] {
        var counts: [String: (needs: Int, working: Int, ready: Int, ended: Int)] = [:]
        for name in Self.projects.values where !name.isEmpty { counts[name] = counts[name] ?? (0, 0, 0, 0) }
        var away: [String: [JSON]] = [:]
        for (slot, agents) in lanes(overview) {
            for agent in agents where !quiet(agent) {
                let name = agent["project"].string ?? ""
                guard !name.isEmpty else { continue }
                if putAway(agent) != nil {
                    if slot != "ended" { away[name, default: []].append(agent) }
                    continue
                }
                var c = counts[name] ?? (0, 0, 0, 0)
                if slot == "needs" { c.needs += 1 }
                else if slot == "working" { c.working += 1 }
                else if slot == "ready" { c.ready += 1 }
                else { c.ended += 1 }
                counts[name] = c
            }
        }
        let ordered = counts.sorted { a, b in
            if (a.key == "Chats") != (b.key == "Chats") { return a.key == "Chats" }
            let pa = Self.pinned.projects.firstIndex(of: a.key), pb = Self.pinned.projects.firstIndex(of: b.key)
            if (pa != nil) != (pb != nil) { return pa != nil }
            if let pa, let pb, pa != pb { return pa < pb }
            if (a.value.needs > 0) != (b.value.needs > 0) { return a.value.needs > 0 }
            if (a.value.working > 0) != (b.value.working > 0) { return a.value.working > 0 }
            if (a.value.ready > 0) != (b.value.ready > 0) { return a.value.ready > 0 }
            return a.key < b.key
        }
        var nodes: [String: JSON] = [:]
        var children: [JSON] = []
        for (name, c) in ordered {
            let isChats = name == "Chats"
            let isPinned = !isChats && Self.pinned.pinned(project: name)
            var spans: [JSON] = []
            if isPinned { spans.append(["text": "Pinned", "tone": "accent"]) }
            if c.needs > 0 { spans.append(["text": .string("\(c.needs) \(c.needs == 1 ? "needs you" : "need you")"), "tone": "ask"]) }
            if c.working > 0 { spans.append(["text": .string("\(c.working) working"), "tone": "ok"]) }
            if c.ready > 0 { spans.append(["text": .string("\(c.ready) ready")]) }
            if c.needs == 0 && c.working == 0 && c.ready == 0 {
                let words = away[name].map(awayWords) ?? (c.ended > 0 ? "\(c.ended) ended today" : "No live agents")
                spans.append(["text": .string(words), "faint": true])
            }
            var actions: [JSON] = [["label": "New agent here", "icon": ["symbol": "plus"], "on": ["navigate": ["new_agent": ["project": .string(name)]]]]]
            if !isChats {
                actions.append(["label": isPinned ? "Unpin project" : "Pin project", "icon": ["symbol": "pin"], "on": ["action": "pin_project", "args": ["project": .string(name), "pinned": .bool(!isPinned)]]])
            }
            actions.append(["label": "Open project", "on": ["navigate": ["project": ["name": .string(name)]]]])
            let key = "project:\(name)"
            nodes[key] = [
                "kind": "row", "project": ["name": .string(name)], "title": .string(name), "spans": .array(spans),
                "search": [.string(name)], "on": ["navigate": ["project": ["name": .string(name)]]], "actions": .array(actions),
            ]
            children.append(.string(key))
        }
        let active = ordered.filter { $0.value.needs + $0.value.working + $0.value.ready > 0 }.count
        let subtitle = ordered.isEmpty ? "No projects yet"
            : active > 0 ? "\(ordered.count) \(ordered.count == 1 ? "project" : "projects") · \(active) active"
            : "\(ordered.count) \(ordered.count == 1 ? "project" : "projects")"
        nodes["head"] = ["kind": "header", "title": "Projects", "subtitle": .string(subtitle), "search": true, "search_label": "Search projects", "trailing": ["back", "new"]]
        nodes["back"] = ["kind": "button", "label": "Overview", "style": "ghost", "back": true, "on": ["page": "overview"]]
        nodes["new"] = ["kind": "button", "label": "New agent", "icon": ["symbol": "plus"], "style": "primary", "on": ["navigate": ["new_agent": [:]]]]
        nodes["notices"] = ["kind": "list", "style": "notices", "children": .array(fileNotices(overview, &nodes))]
        nodes["list"] = children.isEmpty
            ? ["kind": "empty", "title": "No projects yet", "text": "Start an agent in a folder to track its project here."]
            : ["kind": "list", "children": .array(children)]
        nodes["top"] = ["kind": "stack", "children": ["head", "notices", "list"]]
        return nodes
    }

    /// `MUX_TOGGLES=1`: a settings page of toggle rows, one of each state a row draws.
    static var togglesOn: Bool { ProcessInfo.processInfo.environment["MUX_TOGGLES"] == "1" }

    static func togglesPage() -> MockPage {
        var nodes: [String: JSON] = [:]
        nodes["head"] = ["kind": "header", "title": "Settings", "subtitle": "What agents and plugins may do"]
        nodes["vaults"] = ["kind": "section", "title": "Vaults agents see", "children": ["v:personal", "v:work", "v:shared"]]
        nodes["v:personal"] = [
            "kind": "toggle_row", "title": "Personal", "detail": "Password manager", "value": true,
            "on": ["action": "agents_see", "args": ["vault": "personal", "on": false]], "source": "here",
            "confirm_off": "Agents stop seeing Personal.",
        ]
        nodes["v:work"] = [
            "kind": "toggle_row", "title": "Work", "detail": "Password manager · read only", "value": false,
            "on": ["action": "agents_see", "args": ["vault": "work", "on": true]],
        ]
        nodes["v:shared"] = ["kind": "toggle_row", "title": "Shared", "detail": "Password manager", "value": true, "locked": true, "status": "in config", "source": "coordinator"]
        nodes["creds"] = ["kind": "section", "title": "Credentials", "children": ["c:token", "c:key", "c:busy"]]
        nodes["c:token"] = [
            "kind": "toggle_row", "title": "telegram · token", "detail": "From the password manager", "status": "config", "tone": "ok",
            "actions": [
                ["label": "Copy reference", "icon": ["symbol": "copy"], "on": ["copy": "ref://telegram"]],
                ["label": "Every agent", "pressed": true, "on": ["action": "grant", "args": ["to": "all"]]],
                ["label": "Only the Master", "on": ["action": "grant", "args": ["to": "master"]]],
                ["label": "No agent", "on": ["action": "grant", "args": ["to": "none"]]],
            ],
        ]
        nodes["c:key"] = [
            "kind": "toggle_row", "title": "A very long credential name that has to wrap onto a second line on a phone",
            "detail": "Read by a command in config", "status": "Unavailable", "tone": "muted",
        ]
        nodes["c:busy"] = ["kind": "toggle_row", "title": "YOLO", "detail": "Agents act without asking", "value": false, "busy": true, "on": ["action": "yolo"]]
        nodes["top"] = ["kind": "stack", "children": ["head", "vaults", "creds"]]
        return MockPage(title: "Settings", root: "top", nodes: nodes)
    }
}

#endif
