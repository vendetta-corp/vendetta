import Foundation
import VendettaKit

#if DEBUG

// MARK: History and the overview, as the worker prepares them

extension MockSocket {
    /// The newest prompt sent to each chat, which its peek shows.
    nonisolated(unsafe) static var prompts: [String: String] = [:]
    /// The harness each chat runs, the same wherever the mock names it.
    static func provider(_ topic: String) -> String {
        if let provider = MockDemo.provider(topic) { return provider }
        return switch topic {
        case "t-approval", "t-docs", "t-payments": "codex"
        case "t-question", "t-banner", "t-notes": "omp"
        default: "claude"
        }
    }

    /// Every conversation, as the server lists it: clean titles, live first, running leading.
    static func history(now: Double) -> [JSON] {
        if MockDemo.world != nil { return [] }
        let entries: [JSON] = [
            ["id": "h-1", "title": "Fix flaky tests", "provider": "claude", "project": "vendetta",
             "state": "running", "updated_ms": .number(now - 60_000), "topic": "t-running", "conversation_key": "conv-running", "kept": false, "ephemeral": false],
            ["id": "h-2", "title": "Refactor", "provider": "omp", "project": "vendetta",
             "state": "question", "updated_ms": .number(now - 300_000), "topic": "t-question", "conversation_key": "conv-refactor", "kept": false, "ephemeral": false],
            // An agent still starting: no activity yet.
            ["id": "h-5", "title": "Index rebuild", "provider": "claude", "project": "vendetta",
             "state": "starting", "updated_ms": 0, "topic": "t-starting", "conversation_key": "conv-starting", "kept": false, "ephemeral": false],
            ["id": "h-3", "title": "Personal coach", "provider": "claude", "project": "peak-coach", "state": "exited",
             "updated_ms": .number(now - 86_400_000), "conversation_key": "conv-coach", "kept": false, "ephemeral": false],
            // A conversation of a harness the server no longer lists.
            ["id": "h-4", "title": "Tesla news research", "provider": "pi", "project": "xdealer", "state": "exited",
             "updated_ms": .number(now - 3 * 86_400_000), "conversation_key": "conv-tesla", "kept": false, "ephemeral": false],
            // Release lead's team: the manager, and its member in another project.
            ["id": "h-9", "title": "Release lead", "provider": "claude", "project": "vendetta", "state": "idle",
             "updated_ms": .number(now - 180_000), "topic": "t-lead", "conversation_key": "conv-t-lead", "kept": false, "ephemeral": false],
            ["id": "h-11", "title": "Review the release checklist and notes", "provider": "claude", "project": "vendetta",
             "state": "idle", "updated_ms": .number(now - 200_000), "topic": "t-checklist", "conversation_key": "conv-t-checklist",
             "kept": false, "ephemeral": false],
            ["id": "h-10", "title": "Deploy", "provider": "codex", "project": "shop", "state": "approval",
             "updated_ms": .number(now - 240_000), "topic": "t-approval", "conversation_key": "conv-t-approval", "kept": false, "ephemeral": false],
            ["id": "h-6", "title": "Docs pass", "provider": "codex", "project": "vendetta", "state": "exited",
             "updated_ms": .number(now - 2 * 86_400_000), "topic": "t-docs", "conversation_key": "conv-docs", "kept": false, "ephemeral": false],
            ["id": "h-7", "title": "Grocery list", "provider": "claude", "project": "groceries", "state": "idle",
             "updated_ms": .number(now - 120_000), "topic": "t-grocery", "conversation_key": "conv-t-grocery", "kept": false, "ephemeral": false,
             "sandbox": sandboxes["t-grocery"]!],
            ["id": "h-8", "title": "Pantry check", "provider": "claude", "project": "groceries", "state": "exited",
             "updated_ms": .number(now - 10 * 3_600_000), "topic": "t-pantry", "conversation_key": "conv-t-pantry", "kept": false, "ephemeral": false,
             "sandbox": sandboxes["t-pantry"]!],
        ]
        return entries.filter { !MockSocket.deleted.contains($0["id"].string ?? "") }.map(withKeep).map(withMuted).map(withAvatar)
    }

    /// A history entry's picture, as the worker lists it: its chat's, else
    /// one drawn for the conversation.
    static func withAvatar(_ value: JSON) -> JSON {
        guard case .object(var fields) = value else { return value }
        if let topic = fields["topic"]?.string {
            fields["avatar"] = MockSocket.avatar(topic)
        } else if MockSocket.drawsPictures, let key = fields["conversation_key"]?.string {
            fields["avatar"] = ["image": .string(MockSocket.drawnId(key)), "generated": true]
        }
        return .object(fields)
    }

    /// A history entry muted as its chat is, as the worker lists it.
    static func withMuted(_ value: JSON) -> JSON {
        guard case .object(var fields) = value else { return value }
        fields["muted"] = .bool(fields["topic"]?.string.map(muted.contains) ?? false)
        return .object(fields)
    }

    /// Agents in the groceries sandbox: Grocery list's sandbox runs,
    /// Pantry check's stopped, so it is exited and a prompt to it is refused.
    static let sandboxes: [String: JSON] = [
        "t-grocery": ["name": "groceries", "state": "running"], "t-pantry": ["name": "groceries", "state": "stopped"],
        "t-crowded": ["name": "home-office", "state": "running"],
    ]
    /// Chats whose sandbox stopped under their running agent (`MUX_SANDBOX_DOWN=t-approval,t-question`).
    nonisolated(unsafe) static var stoppedSandboxes = Set(
        (ProcessInfo.processInfo.environment["MUX_SANDBOX_DOWN"] ?? "").split(separator: ",").map(String.init))
    static let sandboxStopped = "groceries is stopped. Start it, or resume the conversation, which starts it."
    nonisolated(unsafe) static var projects = [
        "g-mux": "vendetta", "g-shop": "shop", "g-master": "Chats", "g-coach": "peak-coach", "g-groceries": "groceries",
    ]
    /// The newest prompt and reply each chat was sent since launch, as the worker's peek follows the chat.
    nonisolated(unsafe) static var said: [String: (owner: JSON?, agent: JSON?)] = [:]

    /// Notes a message the mock sent, so the chat's peek shows it as the worker's would.
    static func note(_ message: JSON) {
        guard let topic = message["topic"].string, message["kind"] == "text", message["format"] != "progress",
            let text = message["text"].string, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else { return }
        let owner = message["from"] == "owner"
        guard owner || message["from"] == "agent" else { return }
        let line: JSON = ["owner": .bool(owner), "response": false, "text": .string(text), "ts_ms": message["ts"]]
        if owner { said[topic, default: (nil, nil)].owner = line } else { said[topic, default: (nil, nil)].agent = line }
    }

    /// What each chat last asked and was told, oldest first.
    static func peek(_ topic: String, now: Double) -> [JSON] {
        let shown = basePeek(topic, now: now)
        guard let noted = said[topic] else { return shown }
        let lines = [noted.owner ?? shown.last { $0["owner"] == true }, noted.agent ?? shown.last { $0["owner"] != true }]
        return lines.compactMap { $0 }.sorted { ($0["ts_ms"].number ?? 0) < ($1["ts_ms"].number ?? 0) }
    }

    private static func basePeek(_ topic: String, now: Double) -> [JSON] {
        if MockDemo.world != nil { return MockDemo.peek(topic) }
        func said(_ owner: Bool, _ text: String, _ minutes: Double, response: Bool = false) -> JSON {
            ["owner": .bool(owner), "response": .bool(response), "text": .string(text), "ts_ms": .number(now - minutes * 60_000)]
        }
        switch topic {
        case "t-coach":
            // As its chat history (MockWorld) ends: the set sent, then the running rest timer.
            return [
                ["owner": true, "response": false, "text": "Bench press: 60 kg × 8, 8, 7", "ts_ms": .number(base + 3 * 60_000)],
                ["owner": false, "response": false, "text": restTimer()["text"], "ts_ms": restTimer()["ts"]],
            ]
        case "t-running":
            return [
                said(true, prompts[topic] ?? "Run the suite and fix flakes", 8),
                said(false, "I'll reproduce the flake first by running the scheduler tests in a loop.", 7, response: true),
            ]
        case "t-question": return [said(false, "Which storage backend should the cache use?", 5)]
        case "t-approval": return [said(false, "Agent needs approval: git push origin main.", 4)]
        case "t-thinking":
            return [said(true, prompts[topic] ?? "Some cart totals are a cent off. Find out why.", 4),
                    said(false, "Checking how the totals are rounded.", 3, response: true)]
        case "t-master": return [said(false, "Good morning. Two agents need you.", 9)]
        default: return []
        }
    }

    static let colorOrder: [UInt32] = [0, 6, 3, 9, 1, 7, 4, 10, 2, 8, 5, 11]
    /// Colors the owner chose, by project.
    nonisolated(unsafe) static var projectColors: [String: UInt32] = [:]

    // MARK: The overview

    /// What each live agent of the overview is doing, asks, or waits on.
    nonisolated(unsafe) static var details: [String: String] = [
        "t-running": "Bash(cargo test -p scheduler -- --test-threads 1)", "t-thinking": "Thinking",
        "t-question": "Which storage backend should the cache use?", "t-approval": "git push origin main",
        "t-starting": "Starting", "t-boss": "Read(docs/team.md)", "t-notes": "Edit(docs/release-notes.md)",
        "t-checkout": "Bash(bun test checkout)", "t-payments": "Waiting for the retry run",
    ]
    /// How far each live agent is through its turn's todo list.
    nonisolated(unsafe) static var todos: [String: (done: Int, total: Int)] = ["t-running": (1, 3), "t-notes": (2, 5), "t-checkout": (4, 4)]
    /// Live agents a schedule started.
    nonisolated(unsafe) static var started: [String: String] = ["t-starting": "nightly-index", "t-payments": "daily-retries"]

    /// Every project's colour: the one the owner chose, else one in turn by name.
    static func colors(_ names: [String]) -> [JSON] {
        var colors = projectColors
        for (index, name) in Set(names).sorted().enumerated() where colors[name] == nil {
            colors[name] = colorOrder[index % colorOrder.count]
        }
        return colors.sorted { $0.key < $1.key }.map { key, color in
            let parts = key.split(separator: "@", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
            var kept: [String: JSON] = ["project": .string(parts[0]), "color": .number(Double(color))]
            if parts.count == 2 { kept["person"] = .string(parts[1]) }
            return .object(kept)
        }
    }

    /// A lane's order: the newest reply first, then the newest activity.
    static func sortByLastReply(_ list: [JSON]) -> [JSON] {
        func rank(_ agent: JSON) -> Double {
            let state = agent["state"].string ?? ""
            let reply = agent["last_reply_ms"].number
            let updated = agent["updated_ms"].number ?? 0
            switch state {
            case "question", "approval": return max(reply ?? 0, updated)
            case "exited": return reply ?? updated
            case "running", "starting", "team_working": return reply ?? 0
            default: return reply ?? ((agent["peek"].array?.isEmpty == false) ? 0 : updated)
            }
        }
        return list.sorted { a, b in
            let ra = rank(a), rb = rank(b)
            if ra != rb { return ra > rb }
            let ua = a["updated_ms"].number ?? 0, ub = b["updated_ms"].number ?? 0
            if ua != ub { return ua > ub }
            let ka = a["conversation_key"].string ?? a["id"].string ?? ""
            let kb = b["conversation_key"].string ?? b["id"].string ?? ""
            return ka < kb
        }
    }

    func overview() -> JSON {
        let now = (Date().timeIntervalSince1970 * 1000).rounded()
        let all = snapshot()["topics"].array ?? []
        let topics = all.filter { $0["state"] != "exited" }
        func project(_ topic: JSON) -> String {
            let group = topic["group"].string ?? ""
            return Self.projects[group] ?? (group.hasPrefix("g-x-") ? String(group.dropFirst(4)) : "")
        }
        func replyMsFromPeek(state: String, peek: [JSON]) -> Double? {
            if let ts = peek.last(where: { $0["owner"] != true && $0["response"] != true && !($0["text"].string ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })?["ts_ms"].number, ts > 0 {
                return ts
            }
            if ["running", "starting", "team_working"].contains(state) { return nil }
            return peek.last(where: { $0["owner"] != true && !($0["text"].string ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })?["ts_ms"].number
        }
        func agent(_ topic: JSON) -> JSON {
            let id = topic["id"].string ?? ""
            let state = topic["state"].string ?? ""
            let extra = Self.extra(id)
            var value: [String: JSON] = [
                "id": .string("h-\(id)"), "title": topic["master"] == true ? "Master" : topic["title"],
                "provider": .string(extra?.provider ?? Self.provider(id)),
                "project": .string(project(topic)), "state": topic["state"],
                "detail": .string(extra.map { Self.extraDetail($0, state: state) } ?? Self.details[id] ?? ""),
                "updated_ms": .number(now - (extra.map { Double($0.index % 50) * 47_000 } ?? 60_000)), "topic": .string(id),
                "conversation_key": .string("conv-\(id)"), "kept": false, "ephemeral": false,
            ]
            if Self.muted.contains(id) { value["muted"] = true }
            if topic["state"] == "idle" && id == "t-coach" { value["detail"] = "" }
            let peek = Self.peek(id, now: now) + (extra.map { Self.extraPeek($0, state: state, now: now) } ?? [])
            if !peek.isEmpty { value["peek"] = .array(peek) }
            if let replyMs = replyMsFromPeek(state: state, peek: peek) { value["last_reply_ms"] = .number(replyMs) }
            let running = ["running", "starting"].contains(state)
            if running, let todo = Self.todos[id] ?? extra.flatMap({ $0.index % 3 == 0 ? nil : (($0.index / 3) % 6, 5) }) {
                value["todo"] = ["done": .number(Double(min(todo.done, todo.total))), "total": .number(Double(todo.total))]
            }
            if running, let schedule = Self.started[id] ?? extra.flatMap({ $0.index % 7 == 2 ? "nightly-\($0.project)" : nil }) {
                value["schedule"] = .string(schedule)
            }
            value["sandbox"] = Self.sandboxes[id]
            return Self.withKeep(.object(value))
        }
        let attention = Self.sortByLastReply(topics.filter { ["question", "approval"].contains($0["state"].string ?? "") }.map(agent))
        let running = Self.sortByLastReply(topics.filter { ["running", "starting", "team_working"].contains($0["state"].string ?? "") }.map(agent))
        let ready = Self.sortByLastReply(topics.filter { ["idle", "limited", "unknown"].contains($0["state"].string ?? "") }.map(agent))
        let endedExtras: [JSON] = all.filter { $0["state"] == "exited" && Self.extra($0["id"].string ?? "") != nil }.map { topic in
            let id = topic["id"].string ?? ""
            var endedEntry: [String: JSON] = [
                "id": .string("h-\(id)"), "title": topic["title"], "provider": .string(Self.extra(id)?.provider ?? "claude"),
                "project": .string(project(topic)), "state": "exited", "detail": "",
                "updated_ms": .number(now - Double((Self.extra(id)?.index ?? 0) % 20 + 1) * 1_800_000), "topic": .string(id),
                "conversation_key": .string("conv-\(id)"), "kept": false, "ephemeral": false,
            ]
            if Self.muted.contains(id) { endedEntry["muted"] = true }
            return .object(endedEntry)
        }
        let baseEnded: [JSON] = [
            ["id": "h-3", "title": "Personal coach", "provider": "claude", "project": "peak-coach", "state": "exited",
             "detail": "", "updated_ms": .number(now - 3 * 3_600_000), "conversation_key": "conv-coach", "kept": false, "ephemeral": false],
            ["id": "h-6", "title": "Docs pass", "provider": "codex", "project": "vendetta", "state": "exited", "detail": "",
             "updated_ms": .number(now - 5 * 3_600_000), "topic": "t-docs", "conversation_key": "conv-docs", "kept": false, "ephemeral": false],
            ["id": "h-8", "title": "Pantry check", "provider": "claude", "project": "groceries", "state": "exited", "detail": "",
             "updated_ms": .number(now - 10 * 3_600_000), "topic": "t-pantry", "conversation_key": "conv-t-pantry", "kept": false, "ephemeral": false,
             "sandbox": Self.sandboxes["t-pantry"]!],
        ].filter { !MockSocket.deleted.contains($0["id"].string ?? "") }.map(Self.withKeep).map(Self.withMuted)
        let ended = Self.sortByLastReply(baseEnded + endedExtras)
        let names = Set(topics.map(project).filter { !$0.isEmpty })
        return MockDemo.overview([
            "as_of_ms": .number(now), "attention": .array(attention), "running": .array(running), "ready": .array(ready),
            "ended": .array(ended),
            "colors": .array(Self.colors(Array(names) + ["peak-coach", "groceries", "dot"])),
            "project_files": .array(Self.projectFiles.filter { $0["state"] != "trusted" || !($0["pending"].array ?? []).isEmpty }.map {
                ["folder": $0["folder"], "project": $0["project"], "hash": $0["hash"], "state": $0["state"], "trusted": $0["trusted"],
                 "error": $0["error"], "pending": $0["pending"]]
            }),
            "schedules": [
                "available": true, "worker_running": true, "paused": 0,
                "next": [["id": "daily-health", "provider": "claude", "project": "dot", "prompt": "Daily cluster health check",
                          "reminder": false, "next_ms": .number(now + 3 * 3_600_000)],
                         ["id": "file-5a1c0ffee123-nightly-review", "name": "nightly-review", "provider": "claude", "project": "shop",
                          "prompt": "Review yesterday's merges.", "reminder": false, "file": true,
                          "next_ms": .number(now + 9 * 3_600_000)]],
                "problems": [["id": "weekly-report", "provider": "pi", "project": "vendetta",
                              "prompt": "Summarize last week's commits", "reminder": false, "status": "recovery",
                              "at_ms": .number(now - 90_000_000)]],
            ],
            "tasks": [
                "available": true, "timezone": "Europe/Athens", "pending": 1,
                "items": [
                    ["id": "task-passport", "title": "Renew passport", "due_ms": .number(now - 2 * 86_400_000), "all_day": false,
                     "deadline": true, "overdue": true],
                    ["id": "task-standup", "title": "Write standup notes", "project": "vendetta", "due_ms": .number(now + 3_600_000),
                     "all_day": false, "deadline": false, "overdue": false],
                ],
            ],
        ])
    }
}

#endif
