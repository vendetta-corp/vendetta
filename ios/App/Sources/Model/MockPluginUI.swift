import Foundation
import VendettaKit

#if DEBUG

// MARK: The mock's plugins, as messaging serves them

/// Another plugin's settings page (MUX_BACKUPS): an ask whose multi-line
/// field starts with what the plugin holds, which the page then shows a line
/// at a time, so a check sees what the field sent.
enum MockBackups {
    static var on: Bool { ProcessInfo.processInfo.environment["MUX_BACKUPS"] != nil }
    nonisolated(unsafe) static var skipped = "node_modules\ntarget"

    static let contribution: JSON = [
        "plugin": "backup", "id": "backups", "slot": "settings", "label": "Backups", "icon": ["symbol": "box"],
        "order": 20, "on": ["page": "backups"],
    ]

    static func page(_ plugin: String, _ page: String) -> MockSocket.MockPage? {
        guard plugin == "backup", page == "backups" else { return nil }
        let lines = skipped.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var nodes: [String: JSON] = [
            "head": ["kind": "header", "title": "Backups", "subtitle": "Nightly to the NAS"],
            "skip": [
                "kind": "button", "label": "Edit what to skip", "style": "secondary", "on": ["action": "skip"],
                "ask": [
                    "title": "What to skip", "text": "One path or pattern a line.",
                    "fields": [["id": "skip", "label": "Skipped", "kind": "multiline", "value": .string(skipped)]],
                    "choices": [["label": "Save", "style": "primary", "on": ["action": "skip"]]],
                ],
            ],
        ]
        for (index, line) in lines.enumerated() { nodes["line-\(index)"] = ["kind": "text", "text": .string("Skips line \(index + 1): “\(line)”")] }
        let children: [JSON] = ["head", "skip"] + lines.indices.map { .string("line-\($0)") }
        nodes["top"] = ["kind": "stack", "axis": "column", "children": .array(children)]
        return MockSocket.MockPage(title: "Backups", root: "top", nodes: nodes)
    }

    static func call(plugin: String, on: JSON, context: JSON) -> Result<JSON, MockRefusal>? {
        guard plugin == "backup", on["action"].string == "skip" else { return nil }
        guard let text = context["fields"]["skip"].string else { return .failure(.init(message: "Nothing to save.")) }
        skipped = text
        return .success(["notice": "Saved"])
    }
}

/// The worker's Settings → Plugins page on a joined worker, as
/// `src/plugins/install/page.rs` builds it (`MockPluginsPage`, written by its
/// `the_apps_fixture_is_current`): the fleet's installs, this worker's waits and
/// failures, and installed plugins' sources. Actions are recorded and answered with a
/// notice, but for the fleet's Install, which a worker's own page refuses as the worker
/// does. On with `MUX_PLUGINS`, or `testing`.
enum MockPlugins {
    nonisolated(unsafe) static var testing = false
    static var on: Bool { testing || ProcessInfo.processInfo.environment["MUX_PLUGINS"] != nil }
    /// The actions taken, in order: appended on the mock socket's thread and read by tests,
    /// so only under `lock`.
    static var calls: [JSON] {
        get { lock.withLock { taken } }
        set { lock.withLock { taken = newValue } }
    }
    nonisolated(unsafe) private static var taken: [JSON] = []
    private static let lock = NSLock()
    /// The worker's refusal of `fleet_install` anywhere but the coordinator's own app.
    static let confirmThere = "Confirm it in the app paired with your coordinator."

    static let contribution: JSON = [
        "plugin": .string(MockProviders.core), "id": "plugins", "slot": "settings", "label": "Plugins",
        "icon": ["symbol": "box"], "order": 30, "modes": ["advanced"], "on": ["page": "plugins"],
    ]

    static func page(_ plugin: String, _ page: String) -> MockSocket.MockPage? {
        guard plugin == MockProviders.core, page == "plugins",
              let built = try? JSONDecoder().decode(JSON.self, from: Data(MockPluginsPage.json.utf8))
        else { return nil }
        return MockSocket.MockPage(title: built["title"].string ?? "Plugins", root: built["root"].string ?? "root",
                                   nodes: built["nodes"].object ?? [:])
    }

    static func call(plugin: String, page: String?, on: JSON) -> Result<JSON, MockRefusal>? {
        guard plugin == MockProviders.core, page == "plugins" else { return nil }
        lock.withLock { taken.append(on) }
        if on["action"].string == "fleet_install" { return .failure(.init(message: confirmThere)) }
        return .success(["notice": .string("Done: \(on["action"].string ?? "")")])
    }
}

/// The dashboard plugin's Overview page and its nav entry, built from the
/// mock's overview as `plugins/dashboard/src/page.rs` builds it from the
/// worker's; the providers' pages and slots (`MockProviders`); and their
/// patches as messaging sends them.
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

    /// Every contribution: the dashboard's nav entry with its badge, then the providers'.
    func contributions() -> [JSON] {
        let needs = overview()["attention"].array?.count ?? 0
        var list: [JSON] = [
            ["plugin": "dashboard", "id": "overview", "slot": "nav", "label": "Overview", "icon": ["symbol": "grid"],
             "home": true, "modes": ["advanced"], "order": 0, "badge": .number(Double(needs)), "on": ["page": "overview"]],
        ]
        if MockProviders.on { list += MockProviders.shared.contributions }
        if MockSecrets.on { list.append(MockSecrets.shared.contribution) }
        if MockTools.on { list += MockTools.shared.contributions }
        if MockApps.on { list += MockApps.contributions }
        if MockResources.on { list.append(MockResources.contribution()) }
        if MockBackups.on { list.append(MockBackups.contribution) }
        if MockPlugins.on { list.append(MockPlugins.contribution) }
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
        if MockResources.on, plugin == "resources", page == "resources" { return MockResources.page() }
        if MockProviders.on, let found = MockProviders.shared.page(plugin, page) {
            return found
        }
        if MockSecrets.on, let found = MockSecrets.shared.page(plugin, page) { return found }
        if MockTools.on, let found = MockTools.shared.page(plugin, page) { return found }
        if MockApps.on, let found = MockApps.page(plugin, page) { return found }
        if MockBackups.on, let found = MockBackups.page(plugin, page) { return found }
        if MockPlugins.on, let found = MockPlugins.page(plugin, page) { return found }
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
        if let result = (MockBackups.on ? MockBackups.call(plugin: plugin, on: on, context: frame["context"]) : nil)
            ?? (MockSecrets.on ? MockSecrets.shared.call(plugin: plugin, page: page, on: on) : nil)
            ?? (MockPlugins.on ? MockPlugins.call(plugin: plugin, page: page, on: on) : nil)
            ?? (MockTools.on ? MockTools.shared.call(plugin: plugin, page: page, on: on) : nil)
            ?? (MockApps.on ? MockAppsPlugin.shared.call(plugin: plugin, on: on, context: frame["context"]) : nil)
            ?? MockProviders.shared.call(plugin: plugin, page: page, on: on, context: frame["context"])
        {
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
                var facets: [String: JSON] = [
                    "project": [.string(project)], "provider": [.string(provider)], "team": .array(team(card).map(JSON.string)),
                ]
                // Top level: agents with no manager, and those needing you.
                if managers[card] == nil || lane.id == "needs" { facets["level"] = ["top"] }
                var node: [String: JSON] = [
                    "kind": "agent", "style": "card", "agent": agent, "facets": .object(facets),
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
        // Each manager's direct members as `team:MANAGER:MEMBER`, shown in Top level alone, sub-managers' teams within.
        let cardNodes = nodes.filter { $0.key.hasPrefix("agent:") }
        func members(_ manager: String, path: [String]) -> [JSON] {
            (teams[String(manager.dropFirst("conv-".count))] ?? []).compactMap { member -> JSON? in
                let card = "conv-\(member)"
                guard !path.contains(card), case .object(var node) = cardNodes["agent:\(card)"] else { return nil }
                let key = "team:\(manager):\(card)"
                node["only"] = ["level": ["top"]]
                if case .object(var facets) = node["facets"] {
                    facets["level"] = nil
                    node["facets"] = .object(facets)
                }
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
        nodes["lanes"] = ["kind": "lanes", "open": needs > 0 ? "lane:needs" : "lane:working", "animate": "move", "children": .array(laneKeys)]
        projects.sort { $0.needs != $1.needs ? $0.needs : $0.name < $1.name }
        leaders.sort { ($0.title, $0.key) < ($1.title, $1.key) }
        nodes["filters"] = [
            "kind": "filter_bar",
            "facets": [
                ["id": "level", "label": "All agents", "style": "toggle", "options": [["value": "top", "label": "Top level"]]],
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
        // A worker an install left on its old build (MUX_REPLACED_WORKER), as plugins/dashboard words it.
        if ProcessInfo.processInfo.environment["MUX_REPLACED_WORKER"] != nil {
            nodes["notice:worker"] = [
                "kind": "notice", "kicker": "Restart the worker", "text": "It still runs the old build", "tone": "alarm",
            ]
            notices.append("notice:worker")
        }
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
                case "untrusted": "vendetta.toml waits for you to trust its folder"
                case "invalid": "vendetta.toml is invalid"
                case "missing": "vendetta.toml is missing; what it declared runs on"
                default: "\(pending) added to vendetta.toml wait\(pending == 1 ? "s" : "") for your approval"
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
