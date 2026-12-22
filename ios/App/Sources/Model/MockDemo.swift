import Foundation
import VendettaKit

#if DEBUG

// MARK: Demo worlds, for the website's captures

/// `MUX_WORLD=FILE.json` shows a demo world in place of the test fixtures (written by
/// `website/media/capture/ios/worlds.py`): its `groups`, `topics`, and `messages` replace the
/// mock's, and its other keys set the mock's state: `teams`, `muted`, `tools`, `queues`, `pins`,
/// `plans`, `pages`, `page_state`, `blobs`, `videos`, `media`, `approvals`, `sessions`, `details`,
/// `overview`, `launch`. `rename` is pairs of text replaced in every frame the mock sends. `on` holds timed
/// steps, run at `connect` or on a button's `press:DATA`.
enum MockDemo {
    static let path = ProcessInfo.processInfo.environment["MUX_WORLD"]
    static let world: JSON? = {
        guard let path, let text = try? String(contentsOfFile: path, encoding: .utf8) else { return nil }
        guard let world = try? JSON.parse(text) else {
            FileHandle.standardError.write(Data("MOCK world: \(path) is not JSON\n".utf8))
            return nil
        }
        return world
    }()
    /// The messages' minute 0; `MUX_BASE` sets it, so a script knows their IDs.
    static let base = Double(ProcessInfo.processInfo.environment["MUX_BASE"] ?? "") ?? MockSocket.base
    /// Chats' states as the steps left them, and the messages steps cleared or showed.
    nonisolated(unsafe) static var states: [String: String] = [:]
    nonisolated(unsafe) static var cleared: Set<String> = []
    nonisolated(unsafe) static var shown: Set<String> = []

    /// Sets the mock's state from the world, before the app connects.
    static func apply() {
        guard let world else { return }
        func strings(_ value: JSON) -> [String] { (value.array ?? []).compactMap(\.string) }
        func objects(_ value: JSON) -> [String: JSON] { value.object ?? [:] }
        MockSocket.teams = objects(world["teams"]).mapValues(strings)
        MockSocket.joined = []
        MockSocket.teamChoices = [:]
        MockSocket.muted = Set(strings(world["muted"]))
        MockSocket.kept = []
        MockSocket.tools = objects(world["tools"])
        MockSocket.subagents = objects(world["subagents"])
        MockSocket.queues = objects(world["queues"]).mapValues { ($0.array ?? []).compactMap(\.object) }
        MockSocket.pins = objects(world["pins"]).mapValues { $0.array ?? [] }
        MockSocket.plans = objects(world["plans"]).mapValues { plan in
            MockSocket.progress(plan["id"].string ?? "", rev: 1, (plan["phases"].array ?? []).map { ($0["name"].string ?? "", $0["items"].array ?? []) })
        }
        MockSocket.pageState = objects(world["page_state"])
        MockSocket.videoFiles = objects(world["videos"]).compactMapValues(\.string)
        MockSocket.mediaRefs.merge(objects(world["media"])) { $1 }
        MockSocket.sessions = (world["sessions"].array ?? []).map { ($0["name"].string ?? "", $0["cwd"].string ?? "") }
        if let launch = world["launch"].object { MockSocket.launchOptions = .object(launch) }
        MockSocket.projectFiles = []
        MockSocket.approvalDecisions = [:]
        MockSocket.approvals = (world["approvals"].array ?? []).map { item in
            let key = item["key"].string ?? ""
            if let decision = item["decision"].string { MockSocket.approvalDecisions[key] = decision }
            return .init(key: key, number: item["n"].int ?? 0, minutes: item["min"].number ?? 0, approval: objects(item["approval"]))
        }
        MockSocket.projects = Dictionary(uniqueKeysWithValues: (world["groups"].array ?? []).map { ($0["id"].string ?? "", $0["name"].string ?? "") })
        MockSocket.details = objects(world["details"]).compactMapValues(\.string)
        MockSocket.todos = [:]
        MockSocket.started = [:]
        MockPlanner.shared.empty()
    }

    // MARK: The snapshot

    private static func spec(_ id: String) -> JSON? { world?["topics"].array?.first { $0["id"].string == id } }

    /// A chat of the world: what the world says of it, over an idle chat's fields.
    static func topic(_ id: String) -> JSON? {
        guard let spec = Self.spec(id) else { return nil }
        var topic: [String: JSON] = [
            "provider": "claude", "state": "idle", "master": false, "read": "0", "created_ms": 0, "kept": false, "ephemeral": false,
            "reload_pending": false, "manager": .bool(MockSocket.teams[id] != nil), "muted": .bool(MockSocket.muted.contains(id)),
            "conversation": .string(MockSocket.conversationHash(id)),
        ]
        for (key, value) in resolve(spec).object ?? [:] { topic[key] = value }
        if let state = states[id] { topic["state"] = .string(state) }
        let managers = MockSocket.managers(of: id)
        if !managers.isEmpty { topic["managers"] = .array(managers.map(JSON.string)) }
        if topic["state"] == "running" { topic["tools"] = MockSocket.tools[id] }
        topic["subagents"] = MockSocket.subagents[id]
        if MockSocket.drawsPictures, spec["master"] != true { topic["avatar"] = ["image": .string(MockSocket.drawnId(id)), "generated": true] }
        if let pins = MockSocket.pins[id], !pins.isEmpty { topic["pins"] = .array(pins) }
        return .object(topic)
    }

    static func provider(_ id: String) -> String? { spec(id).map { $0["provider"].string ?? "claude" } }

    static func topics() -> [JSON] { (world?["topics"].array ?? []).compactMap { topic($0["id"].string ?? "") } }

    /// The world's messages but those `hidden` until a `show` step, and its approval cards.
    static func messages() -> [JSON] {
        (world?["messages"].array ?? []).filter { $0["hidden"] != true || shown.contains(id($0)) }.map(message)
            + MockSocket.approvals.map { MockSocket.approvalMessage($0, base: base) }
    }

    /// The ID of message `n` at minute `min`.
    private static func id(_ spec: JSON) -> String {
        String(UInt64(base + (spec["min"].number ?? 0) * 60_000) * 1000 + UInt64(spec["n"].number ?? 0))
    }

    /// A message as the world writes it: `n`, `min`, `topic`, `from`, `text`, and wire fields.
    static func message(_ spec: JSON) -> JSON {
        let id = Self.id(spec)
        var value: [String: JSON] = [
            "id": .string(id), "ts": .number(base + (spec["min"].number ?? 0) * 60_000), "kind": "text",
            "format": spec["from"] == "agent" ? "markdown" : "plain", "text": "",
        ]
        if spec["from"] == "owner", spec["origin"].isNull { value["outcome"] = "accepted" }
        for (key, item) in resolve(spec).object ?? [:] where !["n", "min", "hidden"].contains(key) { value[key] = item }
        if cleared.contains(id) {
            value["buttons"] = nil
            if var card = value["question"]?.object {
                card["resolved"] = true
                value["question"] = .object(card)
            }
        }
        return .object(value)
    }

    /// `ends_in` seconds become `ends_ms`, `ago_min` minutes `created_ms`, and `reply_ref` `{n, min}` that message's ID.
    static func resolve(_ value: JSON) -> JSON {
        let now = Date().timeIntervalSince1970
        switch value {
        case .array(let items): return .array(items.map(resolve))
        case .object(let object):
            var out: [String: JSON] = [:]
            for (key, item) in object {
                switch key {
                case "ends_in": out["ends_ms"] = .number(((now + (item.number ?? 0)) * 1000).rounded())
                case "ago_min": out["created_ms"] = .number(((now - (item.number ?? 0) * 60) * 1000).rounded())
                case "reply_ref": out["reply_to"] = .string(id(item))
                default: out[key] = resolve(item)
                }
            }
            return .object(out)
        default: return value
        }
    }

    /// The overview's peek of a chat: its newest prompt and reply.
    static func peek(_ topic: String) -> [JSON] {
        let texts = messages().filter { $0["topic"].string == topic && $0["text"].string?.isEmpty == false }
        return [texts.last { $0["from"] == "owner" }, texts.last { $0["from"] == "agent" }].compactMap { $0 }.map {
            ["owner": .bool($0["from"] == "owner"), "response": false, "text": $0["text"], "ts_ms": $0["ts"]]
        }
    }

    /// The overview with the world's ended chats, schedules, and tasks in place of the fixtures'.
    static func overview(_ value: JSON) -> JSON {
        guard let world, case .object(var overview) = value else { return value }
        overview["ended"] = []
        overview["schedules"] = ["available": true, "worker_running": true, "paused": 0, "next": [], "problems": []]
        overview["tasks"] = ["available": true, "timezone": "Europe/Athens", "pending": 0, "items": []]
        for (key, item) in resolve(world["overview"]).object ?? [:] { overview[key] = item }
        return .object(overview)
    }

    // MARK: Frames

    /// Text the world renames, in every frame the mock sends.
    static func renamed(_ text: String) -> String {
        (world?["rename"].array ?? []).reduce(text) { text, pair in
            text.replacingOccurrences(of: pair[0].string ?? "", with: pair[1].string ?? "")
        }
    }

    /// A blob the world serves from a file beside it.
    static func blob(_ id: String) -> JSON? {
        guard let path, let entry = world?["blobs"][id], let name = entry["file"].string,
            let data = FileManager.default.contents(atPath: URL(fileURLWithPath: path).deletingLastPathComponent().appendingPathComponent(name).path)
        else { return nil }
        return ["type": "blob", "blob": .string(id), "mime": entry["mime"], "data": .string(data.base64EncodedString())]
    }

    /// Answers a fetch of the world's blob, or a press the world has steps for; an approval's
    /// button still ends its card.
    static func handle(_ frame: JSON, _ socket: MockSocket) -> Bool {
        if frame["type"] == "fetch", let blob = Self.blob(frame["blob"].string ?? "") {
            socket.push(blob)
            return true
        }
        let data = frame["data"].string ?? ""
        return frame["type"] == "press" && run("press:\(data)", on: socket) && !data.hasPrefix("a:")
    }

    /// Runs the steps the world lists under `name`, each `after` its seconds.
    @discardableResult
    static func run(_ name: String, on socket: MockSocket) -> Bool {
        guard let steps = world?["on"][name].array else { return false }
        for step in steps {
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: UInt64((step["after"].number ?? 0) * 1e9))
                perform(step, on: MockSocket.live ?? socket)
            }
        }
        return true
    }

    /// One step: the question `cleared`, a hidden message to `show`, a new `message`, chats' new `tools` and `state`.
    private static func perform(_ step: JSON, on socket: MockSocket) {
        func current(_ ref: JSON) -> [String: JSON]? { messages().first { $0["id"].string == id(ref) }?.object }
        if step["cleared"].object != nil {
            cleared.insert(id(step["cleared"]))
            if let message = current(step["cleared"]) {
                socket.event(["type": "edit", "message": .object(message)])
                socket.event(["type": "buttons_cleared", "topic": message["topic"] ?? .null, "id": message["id"] ?? .null])
            }
        }
        if step["show"].object != nil {
            shown.insert(id(step["show"]))
            if var message = current(step["show"]) {
                message["ts"] = socket.now()
                socket.event(["type": "message", "message": .object(message)])
            }
        }
        if step["message"].object != nil, case .object(var message) = Self.message(step["message"]) {
            message["id"] = .string(socket.next())
            message["ts"] = socket.now()
            socket.event(["type": "message", "message": .object(message)])
        }
        let tools = step["tools"].object ?? [:], changed = step["state"].object ?? [:]
        MockSocket.tools.merge(tools) { $1 }
        states.merge(changed.compactMapValues(\.string)) { $1 }
        for chat in Set(tools.keys).union(changed.keys) {
            if let topic = Self.topic(chat) { socket.event(["type": "topic", "topic": topic]) }
        }
    }
}

#endif
