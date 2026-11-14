import Foundation
import MuxscopeKit

#if DEBUG

// MARK: The dashboard plugin, as the mock serves it

/// The dashboard plugin's Overview page and its nav entry, built from the
/// mock's overview as `plugins/dashboard/src/page.rs` builds it from the
/// worker's, and its patches as messaging sends them. `MUX_NO_PLUGIN_UI`
/// leaves the layer out, so the app shows no slots.
extension MockSocket {
    nonisolated(unsafe) static var uiOn = ProcessInfo.processInfo.environment["MUX_NO_PLUGIN_UI"] == nil
    /// The page as each open one was last sent, by page id.
    nonisolated(unsafe) static var uiSent: [String: (rev: Double, nodes: [String: JSON])] = [:]
    nonisolated(unsafe) static var uiBadge: Int?
    /// The socket the app reads now: only it gets the plugin's frames, so a
    /// socket a finished test left behind piles up nothing.
    nonisolated(unsafe) static weak var uiOwner: MockSocket?
    /// A reread is waiting: events within half a second make one.
    nonisolated(unsafe) static var uiPending = false

    /// The `ui` frame: the dashboard's nav entry with its badge.
    func uiFrame() -> JSON {
        Self.uiOwner = self
        let needs = overview()["attention"].array?.count ?? 0
        Self.uiBadge = needs
        return [
            "type": "ui", "version": 1,
            "contributions": [
                ["plugin": "dashboard", "id": "overview", "slot": "nav", "label": "Overview", "icon": ["symbol": "grid"],
                 "home": true, "modes": ["advanced"], "order": 0, "badge": .number(Double(needs)), "on": ["page": "overview"]],
            ],
        ]
    }

    /// `ui_open`, `ui_close`, and `ui_action`; true when it was one.
    func handleUi(_ frame: JSON) -> Bool {
        switch frame["type"].string {
        case "ui_open":
            Self.uiOwner = self
            let page = frame["page"].string ?? ""
            guard frame["plugin"] == "dashboard", page == "overview" else {
                push(["type": "ui_page", "request": frame["request"], "plugin": frame["plugin"], "page": frame["page"], "gone": true])
                return true
            }
            let rev = (Self.uiSent[page]?.rev ?? 0) + 1
            let built = Self.dashboardPage(overview())
            Self.uiSent[page] = (rev, built)
            push([
                "type": "ui_page", "request": frame["request"], "plugin": "dashboard", "page": "overview", "rev": .number(rev),
                "title": "Overview", "root": "top", "nodes": .object(built),
            ])
            return true
        case "ui_close":
            Self.uiSent[frame["page"].string ?? ""] = nil
            return true
        case "ui_action":
            push(["type": "ui_action_result", "request": frame["request"], "ok": false, "message": "The dashboard has no actions"])
            return true
        default:
            return false
        }
    }

    /// After an event: one reread for every event within half a second, as
    /// the plugin settles before it reads, never one per event.
    func refreshUiSoon() {
        guard Self.uiOn, Self.uiOwner === self, !Self.uiPending else { return }
        Self.uiPending = true
        Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: 500_000_000)
            Self.uiPending = false
            self?.refreshUi()
        }
    }

    /// Each open page's patch, and the nav entry when its badge moved.
    func refreshUi() {
        guard Self.uiOn, Self.uiOwner === self else { return }
        let overview = overview()
        if let sent = Self.uiSent["overview"] {
            let built = Self.dashboardPage(overview)
            var set: [String: JSON] = [:]
            for (key, node) in built where sent.nodes[key] != node { set[key] = node }
            for key in sent.nodes.keys where built[key] == nil { set[key] = .null }
            if !set.isEmpty {
                let rev = sent.rev + 1
                Self.uiSent["overview"] = (rev, built)
                push(["type": "ui_patch", "plugin": "dashboard", "page": "overview", "rev": .number(rev), "set": .object(set)])
            }
        }
        if Self.uiBadge != overview["attention"].array?.count { push(uiFrame()) }
    }

    // MARK: The page, as page.rs builds it

    static let lanes: [(id: String, list: String, title: String, tab: String, state: String, empty: String)] = [
        ("needs", "attention", "Needs you", "Needs you", "question", "Nothing waiting"),
        ("working", "running", "Working", "Working", "running", "Nothing working"),
        ("ready", "ready", "Ready", "Ready", "idle", "Nothing ready"),
        ("ended", "ended", "Ended today", "Ended", "exited", "Nothing ended today"),
    ]

    static func dashboardPage(_ overview: JSON) -> [String: JSON] {
        func key(_ agent: JSON) -> String {
            let conversation = agent["conversation_key"].string ?? ""
            return conversation.isEmpty ? agent["id"].string ?? "" : conversation
        }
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
        var seen: Set<String> = []
        var laneKeys: [JSON] = []
        var needs = 0
        var projects: [(needs: Bool, name: String)] = []
        var providers: Set<String> = []
        var leaders: [(key: String, title: String)] = []
        for lane in lanes {
            var cards: [JSON] = []
            for agent in overview[lane.list].array ?? [] {
                let card = key(agent)
                let project = agent["project"].string ?? ""
                let provider = agent["provider"].string ?? ""
                if let at = projects.firstIndex(where: { $0.name == project }) {
                    projects[at].needs = projects[at].needs || lane.id == "needs"
                } else {
                    projects.append((lane.id == "needs", project))
                }
                if !provider.isEmpty { providers.insert(provider) }
                guard !card.isEmpty, seen.insert(card).inserted else { continue }
                let title = agent["title"].string ?? ""
                if leading.contains(card), !leaders.contains(where: { $0.key == card }) { leaders.append((card, title)) }
                var node: [String: JSON] = [
                    "kind": "agent", "style": "card", "agent": agent,
                    "facets": ["project": [.string(project)], "provider": [.string(provider)], "team": .array(team(card).map(JSON.string))],
                    "search": [.string(title), agent["detail"], .string(project), .string(provider)],
                ]
                if lane.id == "needs" { node["answers"] = true }
                if leading.contains(card) {
                    node["actions"] = [
                        ["label": "Show team", "aria": "Show the team of {title}", "icon": ["symbol": "team"],
                         "on": ["filter": ["team": [.string(card)]]]],
                    ]
                }
                nodes["agent:\(card)"] = .object(node)
                cards.append(.string("agent:\(card)"))
            }
            if lane.id == "needs" { needs = cards.count }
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
        nodes["lanes"] = ["kind": "lanes", "open": needs > 0 ? "lane:needs" : "lane:working", "animate": "move", "children": .array(laneKeys)]
        projects.sort { $0.needs != $1.needs ? $0.needs : $0.name < $1.name }
        leaders.sort { ($0.title, $0.key) < ($1.title, $1.key) }
        nodes["filters"] = [
            "kind": "filter_bar",
            "facets": [
                ["id": "project", "label": "Project", "style": "chips",
                 "options": .array(projects.filter { !$0.name.isEmpty }.map { ["value": .string($0.name), "label": .string($0.name), "project": ["name": .string($0.name)]] })],
                ["id": "provider", "label": "Provider", "style": "menu",
                 "options": .array(providers.sorted().map { ["value": .string($0), "label": .string($0), "provider": .string($0)] })],
                ["id": "team", "label": "Team", "style": "menu", "icon": ["symbol": "team"],
                 "options": .array(leaders.map { ["value": .string($0.key), "label": .string($0.title)] })],
            ],
        ]
        let attention = overview["attention"].array?.count ?? 0
        let working = overview["running"].array?.count ?? 0
        let verdict = [attention > 0 ? "\(attention) \(attention == 1 ? "agent needs" : "agents need") you" : nil, working > 0 ? "\(working) working" : nil]
            .compactMap { $0 }.joined(separator: " · ")
        nodes["head"] = [
            "kind": "header", "title": "Overview", "subtitle": .string(verdict.isEmpty ? "all quiet" : verdict), "search": true,
            "search_label": "Search agents", "trailing": ["new"],
        ]
        nodes["new"] = [
            "kind": "button", "label": "New agent", "icon": ["symbol": "plus"], "style": "primary", "show": "wide",
            "on": ["navigate": ["new_agent": [:]]],
        ]
        var notices: [JSON] = []
        let problems = ["failed": "Last run failed", "uncertain": "Last run uncertain", "recovery": "Needs recovery"]
        for schedule in overview["schedules"]["problems"].array ?? [] {
            let id = schedule["id"].string ?? ""
            let prompt = schedule["prompt"].string ?? ""
            var notice: [String: JSON] = [
                "kind": "notice", "kicker": .string(problems[schedule["problem"].string ?? ""] ?? "Last run failed"), "tone": "alarm",
                "text": .string(prompt.isEmpty ? id : prompt), "on": ["navigate": ["schedule": ["id": .string(id)]]],
            ]
            if let project = schedule["project"].string, !project.isEmpty { notice["project"] = ["name": .string(project)] }
            nodes["notice:schedule:\(id)"] = .object(notice)
            notices.append(.string("notice:schedule:\(id)"))
        }
        for file in overview["project_files"].array ?? [] {
            let name = file["project"].string ?? ""
            let key = "notice:file:\(file["folder"].string ?? "")"
            guard nodes[key] == nil else { continue }
            let pending = file["pending"].array?.count ?? 0
            let text: String =
                switch file["state"].string {
                case "untrusted": "muxscope.toml waits for you to trust its folder"
                case "invalid": "muxscope.toml is invalid"
                case "missing": "muxscope.toml is missing; what it declared runs on"
                default: "\(pending) added to muxscope.toml wait\(pending == 1 ? "s" : "") for your approval"
                }
            nodes[key] = [
                "kind": "notice", "kicker": .string(name), "text": .string(text), "tone": file["state"] == "invalid" ? "alarm" : "ask",
                "on": ["navigate": ["project": ["name": .string(name)]]],
            ]
            notices.append(.string(key))
        }
        nodes["notices"] = ["kind": "list", "style": "notices", "children": .array(notices)]
        let zone = overview["tasks"]["timezone"]
        let next = Array((overview["schedules"]["next"].array ?? []).prefix(3))
        let today = overview["tasks"]["items"].array ?? []
        var coming: [JSON] = []
        for schedule in next {
            let id = schedule["id"].string ?? ""
            var row: [String: JSON] = [
                "kind": "row", "title": .string(id), "spans": [["time": schedule["next_ms"], "style": "run", "zone": zone]],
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
        nodes["coming"] = ["kind": "list", "title": "Coming up", "show": "narrow", "children": .array(coming)]
        var nextSpans: [JSON] = []
        for schedule in next {
            nextSpans.append(["time": schedule["next_ms"], "style": "run", "zone": zone])
            nextSpans.append(["text": schedule["id"]])
            if let project = schedule["project"].string, !project.isEmpty { nextSpans.append(["text": .string(" · \(project)"), "faint": true]) }
        }
        if next.isEmpty { nextSpans.append(["text": "Nothing scheduled", "faint": true]) }
        nodes["strip:next"] = ["kind": "row", "kicker": "Next", "label": "Next runs", "spans": .array(nextSpans), "on": ["navigate": ["schedules": [:]]]]
        var todaySpans: [JSON] = []
        if today.isEmpty {
            todaySpans.append(["text": "Nothing due", "faint": true])
        } else {
            todaySpans.append(["text": .string("\(today.count)"), "mono": true])
            let overdue = today.filter { $0["overdue"] == true }.count
            if overdue > 0 { todaySpans.append(["text": .string("\(overdue) overdue"), "tone": "alarm"]) }
            for task in today.prefix(2) {
                todaySpans.append(task["overdue"] == true ? ["text": task["title"], "tone": "alarm"] : ["text": task["title"]])
            }
        }
        nodes["strip:today"] = ["kind": "row", "kicker": "Today", "label": "Today's tasks", "spans": .array(todaySpans), "on": ["navigate": ["tasks": [:]]]]
        nodes["usage"] = ["kind": "usage"]
        nodes["strip"] = [
            "kind": "stack", "axis": "row", "style": "strip", "show": "wide", "title": "Coming up", "children": ["strip:next", "strip:today", "usage"],
        ]
        nodes["top"] = ["kind": "stack", "children": ["head", "filters", "notices", "lanes", "strip"]]
        return nodes
    }
}

#endif
