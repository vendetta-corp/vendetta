import Foundation
import VendettaKit

#if DEBUG

extension MockSocket {
    /// Rings the running timer by an edit once it is due, unless cancelled first.
    func ringLater() {
        guard Self.timerState == "running", let ends = Self.timerEnds else { return }
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: UInt64(max(0, ends / 1000 - Date().timeIntervalSince1970) * 1e9))
            guard Self.timerEnds == ends, Self.timerState == "running" else { return }
            Self.timerState = "done"
            self.event(["type": "edit", "message": Self.restTimer()])
        }
    }

    /// `MUX_LIVE_ALERT` (or a test): a live alert a moment after connecting,
    /// for the banner over other screens: `agent`, the coach's in its chat;
    /// `process`, a watcher's in the root chat, credited to its unit; `toast`,
    /// a toast instead.
    nonisolated(unsafe) static var liveAlert = ProcessInfo.processInfo.environment["MUX_LIVE_ALERT"]

    func alertLater() {
        guard let kind = Self.liveAlert else { return }
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: UInt64((Double(ProcessInfo.processInfo.environment["MUX_LIVE_ALERT_SECONDS"] ?? "") ?? 2) * 1e9))
            if kind == "toast" {
                self.push(["type": "toast", "text": "Copied the reply"])
                return
            }
            var message: [String: JSON] = [
                "id": .string(self.next()), "from": "agent", "ts": self.now(), "kind": "text", "format": "plain", "alert": "bell",
            ]
            if kind == "process" {
                message["topic"] = .null
                message["text"] = "P1P: bracket print finished, bed cooling."
                message["origin"] = ["kind": "process", "name": "bambu-watch-p1p"]
            } else {
                message["topic"] = "t-coach"
                message["text"] = "Rest is over: start set 5 of bench press."
            }
            self.event(["type": "message", "message": .object(message)])
        }
    }

    // MARK: A turn the mock plays, and Send now

    /// Chats where a send starts a turn this mock plays: Review the release checklist (Claude).
    static let turnChats: Set<String> = Set(["t-checklist"]).union(MockSocket.held)
    static let held: Set<String> = ProcessInfo.processInfo.environment["MUX_HOLD"].map { [$0] } ?? []
    /// Each chat's turn, counted, so a stopped turn's end does nothing.
    nonisolated(unsafe) static var turnRuns: [String: Int] = [:]
    /// Prompts sent mid-turn, which Claude and omp hold for the turn's end:
    /// waiting until it ends, or until Send now.
    nonisolated(unsafe) static var midTurn: [String: [JSON]] = [:]
    /// How long a played turn takes (`MUX_TURN_SECONDS` for isim).
    nonisolated(unsafe) static var turnSeconds = Double(ProcessInfo.processInfo.environment["MUX_TURN_SECONDS"] ?? "") ?? 4

    /// `MUX_MIDTURN=TEXT` starts Review the release checklist mid-turn with
    /// TEXT waiting for it, for isim, whose keyboard covers the composer's Send.
    static func startMidTurn() {
        guard let text = ProcessInfo.processInfo.environment["MUX_MIDTURN"] else { return }
        let ts = (Date().timeIntervalSince1970 * 1000).rounded()
        turnRuns["t-checklist"] = 1
        running.insert("t-checklist")
        midTurn["t-checklist"] = [[
            "id": "midturn-1", "topic": "t-checklist", "from": "owner", "ts": .number(ts), "kind": "text",
            "format": "plain", "text": .string(text), "receipt": "waiting", "cancellable": true,
        ]]
    }
    /// The `press` frames the app sent, for tests.
    nonisolated(unsafe) static var presses: [JSON] = []

    func topicChanged(_ topic: String) {
        if let changed = snapshot()["topics"].array?.first(where: { $0["id"].string == topic }) {
            event(["type": "topic", "topic": changed])
        }
    }

    /// Runs a turn: running, then a reply, then what waited for it as the next turn.
    func playTurn(_ topic: String, prompt: String) {
        let run = (Self.turnRuns[topic] ?? 0) + 1
        Self.turnRuns[topic] = run
        Self.interrupted.remove(topic)
        Self.running.insert(topic)
        topicChanged(topic)
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: UInt64(Self.turnSeconds * 1e9))
            guard Self.turnRuns[topic] == run else { return }
            Self.running.remove(topic)
            let first = prompt.split(whereSeparator: \.isNewline).first.map(String.init) ?? ""
            self.event(["type": "message", "message": [
                "id": .string(self.next()), "topic": .string(topic), "from": "agent", "ts": self.now(), "kind": "text",
                "format": "markdown", "text": .string("Here is my answer to **\(first)**."),
            ]])
            self.topicChanged(topic)
            self.runWaiting(topic)
        }
    }

    /// What waited for the turn goes now, read, as the next turn.
    func runWaiting(_ topic: String) {
        let waiting = Self.midTurn.removeValue(forKey: topic) ?? []
        guard !waiting.isEmpty else { return }
        for case .object(var owner) in waiting {
            event(["type": "outcome", "topic": .string(topic), "id": owner["id"] ?? .null, "outcome": "accepted"])
            owner["outcome"] = "accepted"
            owner["receipt"] = "read"
            owner["cancellable"] = nil
            event(["type": "edit", "message": .object(owner)])
        }
        playTurn(topic, prompt: waiting.compactMap { $0["text"].string }.joined(separator: "\n\n"))
    }

    /// Send now (`n:now` on a waiting prompt): the turn stops, and what waited for it goes next.
    func sendNow(_ frame: JSON) {
        let topic = frame["topic"].string ?? ""
        guard let id = frame["message"].string, Self.midTurn[topic]?.contains(where: { $0["id"] == .string(id) }) == true else {
            push(["type": "toast", "text": "That message is no longer waiting."])
            return
        }
        push(["type": "toast", "text": "Stopping the turn: your message goes next."])
        Self.turnRuns[topic, default: 0] += 1
        Self.running.remove(topic)
        topicChanged(topic)
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 300_000_000)
            self.runWaiting(topic)
        }
    }

    /// Cancel (`n:cancel` on a waiting prompt): taken back before the agent has it, never sent.
    func cancelWaiting(_ frame: JSON) {
        let topic = frame["topic"].string ?? ""
        let id = frame["message"].string ?? ""
        var taken: JSON?
        if let index = Self.midTurn[topic]?.firstIndex(where: { $0["id"] == .string(id) }) {
            taken = Self.midTurn[topic]?.remove(at: index)
            if Self.midTurn[topic]?.isEmpty == true { Self.midTurn[topic] = nil }
        } else if topic == "t-question", let index = Self.asked.held.firstIndex(where: { $0["id"] == .string(id) }) {
            taken = Self.asked.held.remove(at: index)
        }
        guard case .object(var owner)? = taken else {
            push(["type": "toast", "text": "It already went to the agent."])
            return
        }
        push(["type": "toast", "text": "Cancelled. It will not be sent."])
        owner["outcome"] = "accepted"
        owner["receipt"] = "cancelled"
        owner["cancellable"] = nil
        Self.cancelled.append(.object(owner))
        event(["type": "edit", "message": .object(owner)])
    }

    /// Prompts the owner took back, as the router keeps their receipts.
    nonisolated(unsafe) static var cancelled: [JSON] = []

    /// The coach answers a set: working, then its reply, then an alert when the rest is over.
    func coach(after text: String) {
        Task { @MainActor in
            Self.running.insert("t-coach")
            let progress = next()
            let started = now()
            event(["type": "topic", "topic": Self.topic("t-coach", "Training coach", "idle", group: "g-coach")])
            func working(_ responses: [String]) -> JSON {
                ["type": "edit", "message": [
                    "id": .string(progress), "topic": "t-coach", "from": "agent", "ts": started, "kind": "text",
                    "format": "progress", "text": "", "responses": .array(responses.map(JSON.string)),
                    "thinking": [0],
                ]]
            }
            try? await Task.sleep(nanoseconds: 600_000_000)
            event(working(["Comparing the set with last week's log"]))
            try? await Task.sleep(nanoseconds: 1_200_000_000)
            event(working(["Comparing the set with last week's log", "That's 2.5 kg more than last week at the same reps."]))
            try? await Task.sleep(nanoseconds: 1_200_000_000)
            Self.running.remove("t-coach")
            event(["type": "message", "message": [
                "id": .string(next()), "topic": "t-coach", "from": "agent", "ts": now(), "kind": "text", "format": "markdown",
                "text": .string("Logged: **\(text)**. Rest 90 seconds; I'll ping you when it's time."),
            ]])
            event(["type": "topic", "topic": Self.topic("t-coach", "Training coach", "idle", group: "g-coach")])
            try? await Task.sleep(nanoseconds: UInt64((Double(ProcessInfo.processInfo.environment["MUX_REST"] ?? "") ?? 4) * 1e9))
            event(["type": "message", "message": [
                "id": .string(next()), "topic": "t-coach", "from": "agent", "ts": now(), "kind": "text", "format": "plain",
                "text": "Rest is over: start your next set.", "alert": "alarm",
            ]])
        }
    }

    func now() -> JSON { .number((Date().timeIntervalSince1970 * 1000).rounded()) }

    /// A turn in `chat` streaming `count` updates as a working agent sends
    /// them: the turn's first response as a message, then each further one as
    /// a `progress` event on the revision before, each followed by the chat's
    /// topic event with a new tool call in flight. The update at `missing`
    /// never reaches the app, as an event lost on the way.
    @MainActor
    func streamTurn(in chat: String, updates count: Int, every interval: Double = 0.03, missing: Int? = nil) async {
        let progress = next()
        let started = now()
        guard let topic = snapshot()["topics"].array?.first(where: { $0["id"].string == chat }),
            case .object(var running) = topic
        else { return }
        running["state"] = "running"
        var responses: [JSON] = []
        // Revisions as the server makes them: clock-based, below 2^53, only compared.
        let clock = (Date().timeIntervalSince1970 * 1000).rounded() * 1000
        for step in 0..<count {
            let response = JSON.string("Step \(step): checking the **retry** helper against the lease timer once more.")
            responses.append(response)
            let rev = clock + Double(step * 7)
            let message: JSON = [
                "id": .string(progress), "topic": .string(chat), "from": "agent", "ts": started, "kind": "text",
                "format": "progress", "text": "", "responses": .array(responses),
                "same": .array((0...step).map { .string("\(progress)-\($0)") }), "rev": .number(rev),
            ]
            Self.copies[progress] = message
            if step == missing {
                seq += 1
            } else if step == 0 {
                event(["type": "message", "message": message])
            } else {
                event([
                    "type": "progress", "topic": .string(chat), "id": .string(progress), "base": .number(rev - 7),
                    "rev": .number(rev), "from": .number(Double(step)), "responses": [response],
                    "same": [.string("\(progress)-\(step)")], "edited": now(),
                ])
            }
            running["tools"] = [["name": "Bash", "detail": .string("cargo test step \(step)")]]
            event(["type": "topic", "topic": .object(running)])
            try? await Task.sleep(nanoseconds: UInt64(interval * 1e9))
        }
    }

    /// Starting agents and managers and changing teams, with the worker's
    /// refusals. A new agent's chat comes at once, before the answer, and
    /// shows its start as `MockStarts` plays it; a manager whose agent
    /// stopped is not told.
    func team(_ frame: JSON) {
        let args = frame["args"]
        let action = frame["action"].string ?? ""
        func refuse(_ message: String) {
            push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                  "message": .string(message)])
        }
        func answer(_ value: JSON) {
            let reply: JSON = ["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true, "value": value]
            push(reply)
        }
        func topics(_ ids: [String]) {
            let all = snapshot()["topics"].array ?? []
            for id in ids {
                if let topic = all.first(where: { $0["id"].string == id }) { event(["type": "topic", "topic": topic]) }
            }
        }
        func key(_ id: String) -> JSON { .string("conv-\(id)") }
        let members = (args["members"].array ?? []).compactMap(\.string)
        if members.contains("t-master") { return refuse("The Master never joins a team") }
        switch action {
        case "create":
            if Self.createsFailing > 0 {
                Self.createsFailing -= 1
                return refuse("vm is not linked to the coordinator")
            }
            // No project is a chat in Chats, as the worker starts it; a record by its id, on a place.
            let record = args["project_id"].string.flatMap { id in Self.records.first { $0.id == id } }
            if args["project_id"].string != nil && record == nil { return refuse("project_unknown: no project has that id") }
            if let record {
                let asked = args["place"].string ?? record.defaultPlace
                let named = asked == "auto" && Self.autoPlaces ? "gpu-box" : asked
                guard let place = record.places.first(where: { $0.place == named }) else {
                    return refuse("place_unknown: no place is named \(named)")
                }
                if place.refused != nil { return refuse(place.reason ?? "\(place.refused ?? "") on \(named)") }
            }
            let project = record?.name ?? args["project"].string ?? Kit.constants.chats
            let groups = ["vendetta": "g-mux", "shop": "g-shop", Kit.constants.chats: "g-master", "peak-coach": "g-coach"]
            let manager = args["manager"] == true
            Self.lastCreate = args
            if let effort = args["effort"].string,
                let provider = Self.launchOptions["providers"].array?.first(where: {
                    $0["provider"].string == (args["provider"].string ?? Self.launchOptions["default_provider"].string)
                }),
                !Self.efforts(provider["provider"].string ?? "").contains(.string(effort))
            {
                return refuse("\(provider["provider"].string ?? "") takes no effort \(effort)")
            }
            // Named for what it runs on, so a run shows the choices arrived.
            let ran = [args["model"].string, args["effort"].string].compactMap { $0 }
            let named = ran.isEmpty ? "New agent" : "New agent (\(ran.joined(separator: ", ")))"
            if !manager && !members.isEmpty { return refuse("Only a manager starts with a team") }
            if let lead = args["in_team"].string, Self.teams[lead] == nil { return refuse("A chosen chat has no agent conversation") }
            // A received shared project's group, for a Collaborator of its share.
            let group = args["group"].string ?? groups[project] ?? Self.newGroups[project] ?? "g-\(project)"
            let shared = args["group"].string != nil
            let id = "t-new-\(Int64(Date().timeIntervalSince1970 * 1000))"
            if args["ephemeral"] == true { Self.ephemeral.insert("conv-\(id)") }
            // As the worker: the place's placement rules, then the login named, else the default.
            let harness = args["provider"].string ?? Self.launchOptions["default_provider"].string ?? ""
            let launching = Self.launchOptions["providers"].array?.first { $0["provider"].string == harness }
            let place = args["place"].string ?? record?.defaultPlace ?? "host"
            let rules = Self.launchOptions["placement"][place][harness]
            // As the server names a place: by its worker's name, this one's for `host`.
            let at = place == "host" ? "arch" : place
            if let reason = rules["reason"].string { return refuse("harness_denied: \(harness) may not run on \(at): \(reason)") }
            let login = args["login"].isNull ? (rules["default_login"].isNull ? launching?["default_login"] : rules["default_login"]) : args["login"]
            if let login, let refused = rules["logins"].array?.first(where: {
                $0["provider"] == login["provider"] && $0["source"] == login["source"]
            }) {
                // As the server's refusal names it: "omp's own Claude login", "omp's coordinator Codex login".
                let label = ["claude": "Claude", "codex": "Codex", "google": "Google"][login["provider"].string ?? ""]
                let whose = login["source"].string == "coordinator" ? "coordinator" : "own"
                let what = label.map { "\(harness)'s \(whose) \($0) login" } ?? "\(harness)'s own login"
                return refuse("login_denied: \(what) may not be used on \(at): \(refused["reason"].string ?? "")")
            }
            if let login, login["provider"].string != "native" {
                Self.createdLogins[id] = [["provider": login["provider"], "source": login["source"]]]
            }
            if shared {
                MockSharing.shared.adopt(id, title: named, group: group)
            } else if groups[project] == nil && Self.newGroups[project] == nil {
                Self.newGroups[project] = group
                event(["type": "group", "group": ["id": .string(group), "name": .string(project)]])
            }
            Self.created.append((id, manager ? "\(project.capitalized) manager" : named, group))
            if manager {
                // Its members keep the managers they had.
                Self.teams[id] = []
                for member in members { Self.link(id, member) }
                if case .object(let choices) = args["team"] { Self.teamChoices[id] = choices }
            }
            // In a manager's team from its first frame, muted, as the worker places it.
            if let lead = args["in_team"].string {
                Self.link(lead, id)
                Self.muted.insert(id)
            }
            // As the server: the chat and its first message, then the answer, then the start.
            beginStart(id, manager: manager, args: args)
            topics([id] + members)
            if let first = Self.firstMessages[id] { event(["type": "message", "message": first]) }
            answer(["topic": .string(id)])
            playStart(id, Self.steps(Self.scenario, manager: manager))
        case "assign":
            let manager = args["manager"].string ?? ""
            if manager == "t-master" { return refuse("The Master is never a manager") }
            if members.contains(manager) { return refuse("An agent cannot manage itself") }
            // The worker refuses a cycle: a member may not be above its new manager.
            if members.contains(where: { Self.beneath(manager, $0) }) {
                return refuse("That would make an agent its own manager")
            }
            // A member keeps the managers it had.
            for member in members { Self.link(manager, member) }
            let told = !Self.stopped.contains(manager)
            var value: [String: JSON] = ["manager": key(manager), "members": .array(members.map(key)), "notified": .bool(told)]
            if !told { value["notice_error"] = "The agent is not running" }
            answer(.object(value))
            topics([manager] + members)
        case "release":
            let chats = (args["topics"].array ?? []).compactMap(\.string)
            let only = args["manager"].string
            var released: [String] = [], dismissed: [String] = [], changed: [String] = []
            // As the worker: a member leaves `manager`'s team, or without it
            // every team, a sub-manager keeping its own; a manager in no team
            // is dismissed, and only when no manager is named.
            for chat in chats {
                let leads = Self.managers(of: chat).filter { only == nil || $0 == only }
                if !leads.isEmpty {
                    for lead in leads { Self.teams[lead]?.removeAll { $0 == chat } }
                    released.append(chat)
                    changed += [chat] + leads
                } else if only == nil, let team = Self.teams.removeValue(forKey: chat) {
                    dismissed.append(chat)
                    changed += [chat] + team
                }
            }
            answer([
                "released": .array(released.map(key)), "dismissed": .array(dismissed.map(key)), "notified": true,
            ])
            topics(changed)
        case "managers":
            let chat = args["topic"].string ?? ""
            let wanted = (args["managers"].array ?? []).compactMap(\.string)
            if chat == "t-master" { return refuse("The Master never joins a team") }
            if wanted.contains("t-master") { return refuse("The Master is never a manager") }
            if wanted.contains(chat) { return refuse("An agent cannot manage itself") }
            let before = Self.managers(of: chat)
            let added = wanted.filter { !before.contains($0) }, removed = before.filter { !wanted.contains($0) }
            if added.contains(where: { Self.beneath($0, chat) }) {
                return refuse("That would make an agent its own manager")
            }
            for lead in removed { Self.teams[lead]?.removeAll { $0 == chat } }
            for lead in added { Self.link(lead, chat) }
            answer([
                "agent": key(chat), "managers": .array(Self.managers(of: chat).map(key)),
                "added": .array(added.map(key)), "removed": .array(removed.map(key)), "notified": true,
            ])
            topics([chat] + added + removed)
        default:
            break
        }
    }

    /// A manager's team model and effort, with the worker's refusals: a chat
    /// that manages no team, a provider not launchable, an effort it lacks,
    /// and, standing in for one the provider would not take, a typed model
    /// named "unknown-model". A pair with neither part clears the provider's.
    func teamChoice(_ frame: JSON) {
        let args = frame["args"]
        let topic = args["topic"].string ?? ""
        func refuse(_ message: String) {
            push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                  "message": .string(message)])
        }
        guard Self.teams[topic] != nil else { return refuse("That agent manages no team") }
        if frame["action"] == "set_team_choice" {
            let name = args["provider"].string ?? ""
            guard let provider = Self.launchOptions["providers"].array?.first(where: { $0["provider"].string == name }) else {
                return refuse("Unknown provider \(name)")
            }
            if let effort = args["effort"].string, !Self.efforts(provider["provider"].string ?? "").contains(.string(effort)) {
                return refuse("\(name) takes no effort \(effort)")
            }
            if let model = args["model"].string, model == "unknown-model" {
                return refuse("\(name) has no model \(model)")
            }
            var choice: [String: JSON] = [:]
            if let model = args["model"].string { choice["model"] = .string(model) }
            if let effort = args["effort"].string { choice["effort"] = .string(effort) }
            Self.teamChoices[topic, default: [:]][name] = choice.isEmpty ? nil : .object(choice)
        }
        let choices = JSON.object((Self.teamChoices[topic] ?? [:]))
        push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true,
              "value": ["choices": choices]])
    }

    /// Moves a chat's agent as its own `/model` and `/effort` do: no turn, only the topic says so.
    func switchChoice(_ topic: String, model: String?, effort: String?) {
        var choice = Self.agentChoices[topic] ?? (name: "Opus 5.5", effort: "xhigh")
        if let model { choice.name = model }
        if let effort { choice.effort = effort }
        Self.agentChoices[topic] = choice
        Self.choiceMs[topic] = max(now().number ?? 0, (Self.choiceMs[topic] ?? 0) + 1)
        if let changed = snapshot()["topics"].array?.first(where: { $0["id"].string == topic }) {
            event(["type": "topic", "topic": changed])
        }
    }

    /// A running agent's new model or effort, as the worker answers: a model
    /// typed as "unknown-model" stands in for one Claude refuses, and a chat
    /// that is not running has no agent to change.
    func agentChoice(_ frame: JSON) {
        let args = frame["args"]
        let topic = args["topic"].string ?? ""
        func answer(_ ok: Bool, _ payload: JSON) {
            push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": .bool(ok),
                  ok ? "value" : "message": payload])
        }
        let state = snapshot()["topics"].array?.first { $0["id"].string == topic }?["state"].string
        guard let state, state != "exited" else { return answer(false, "The agent isn't running.") }
        if state == "question" { return answer(false, "A pending question must be answered through its native dialog.") }
        if state == "approval" { return answer(false, "A provider approval requires human interaction in the agent terminal.") }
        if args["model"].string == "unknown-model" {
            return answer(false, "Claude didn't take the model unknown-model.")
        }
        // Its hooks take longer than the worker waits: not moved yet.
        if args["model"].string == "slow-switch" {
            return answer(true, ["model": "slow-switch", "queued": false, "saved": false, "switching": true])
        }
        // As the agent's records read once it moved: the model's name.
        var names: [String: String] = [:]
        for provider in Self.launchOptions["providers"].array ?? [] {
            for offered in provider["models"].array ?? [] {
                if let id = offered["id"].string, let name = offered["name"].string { names[id] = name }
            }
        }
        switchChoice(topic, model: args["model"].string.map { names[$0] ?? $0 }, effort: args["effort"].string)
        var value: [String: JSON] = ["queued": .bool(state == "running"), "saved": true]
        if let model = args["model"].string { value["model"] = .string(model) }
        if let effort = args["effort"].string { value["effort"] = .string(effort) }
        answer(true, .object(value))
    }
}

#endif
