import AVFoundation
import Foundation
import MuxscopeKit
import UIKit

/// Launch with `-UITestScenario paired|unpaired` to run against an in-process
/// server that speaks the real protocol. Never active in normal launches.
struct UITestScenario {
    var paired: Bool

    static var current: UITestScenario? {
        let arguments = ProcessInfo.processInfo.arguments
        guard let index = arguments.firstIndex(of: "-UITestScenario"), index + 1 < arguments.count else { return nil }
        return UITestScenario(paired: arguments[index + 1] == "paired")
    }

    @MainActor
    func makeModel() -> AppModel {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent("uitest-\(UUID().uuidString)")
        let credentials = paired
            ? StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "mock-device")
            : nil
        return AppModel(
            factory: MockServer(), keychain: MemoryCredentialStore(credentials),
            persistence: StatePersistence(url: base.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: base.appendingPathComponent("blobs")))
    }
}

final class MockServer: SocketFactory, @unchecked Sendable {
    static let token = "mock-token"
    static let code = "ABCDEFGHJKLMNPQRSTUV"

    func connect(_ url: URL) async throws -> SocketConnection { MockSocket() }
}

final class MockSocket: SocketConnection, @unchecked Sendable {
    private let lock = NSLock()
    private var outbox: [String] = []
    private var waiter: CheckedContinuation<String, Error>?
    private var closed = false
    private var seq: UInt64 = 10
    private var nextId: UInt64 = 2_000_000
    nonisolated(unsafe) static var queues: [String: [[String: JSON]]] = [
        "t-running": [
            ["id": "1", "text": "Then run the full suite on CI"],
            ["id": "2", "text": "Update the changelog with the retry fix"],
        ]
    ]
    nonisolated(unsafe) static var queueId = 2
    /// Names given with the agents rename action, by chat.
    nonisolated(unsafe) static var names: [String: String] = [:]
    /// Chats whose agent the stop action ended.
    nonisolated(unsafe) static var stopped: Set<String> = []
    /// Chats whose running turn the interrupt action ended, shown ready.
    nonisolated(unsafe) static var interrupted: Set<String> = []
    /// Chat pictures as the avatar action set them, and uploaded images by blob ID.
    nonisolated(unsafe) static var pictures: [String: JSON] = [:]
    nonisolated(unsafe) static var pictureData: [String: Data] = [:]
    /// History entries deleted in this run.
    nonisolated(unsafe) static var deleted: Set<String> = []
    /// Pages pinned to each chat, in pin order, as the server keeps them.
    nonisolated(unsafe) static var pins: [String: [JSON]] = [
        "t-running": [page("page-retry")],
        "t-coach": [page("page-training"), page("page-rest")],
    ]
    /// Each page's saved value, by page name.
    nonisolated(unsafe) static var pageState: [String: JSON] = [
        "2026-10-31-training-log": ["sets": [["exercise": "Bench press", "kg": 60, "reps": 8]]]
    ]
    /// Chats whose agent is working on a page's message, shown running.
    nonisolated(unsafe) static var running: Set<String> = []
    /// The coach's running timer: how long it runs from the first snapshot
    /// (MUX_TIMER seconds), when it ends, and whether it rang or was cancelled.
    nonisolated(unsafe) static var timerSeconds = Double(ProcessInfo.processInfo.environment["MUX_TIMER"] ?? "") ?? 150
    nonisolated(unsafe) static var timerEnds: Double?
    nonisolated(unsafe) static var timerState = "running"

    /// The running timer's message as it now is: an edit rings or cancels it.
    static func restTimer() -> JSON {
        let ends = timerEnds ?? base
        var value: [String: JSON] = [
            "id": .string(String(UInt64(base + 9 * 60_000) * 1000 + 15)), "topic": "t-coach", "from": "agent",
            "ts": .number(base + 9 * 60_000), "kind": "text", "format": "plain", "text": "Rest before the last set",
            "timer": ["id": "timer-rest", "ends_ms": .number(ends), "state": .string(timerState)],
        ]
        if timerState == "done" { value["alert"] = "alarm" }
        if timerState != "running" { value["edited"] = .number((Date().timeIntervalSince1970 * 1000).rounded()) }
        return .object(value)
    }

    /// The mock's pages by blob: their name, title, and content.
    static func page(_ blob: String) -> JSON {
        switch blob {
        case "page-training": ["page": "2026-10-31-training-log", "title": "Training log", "blob": .string(blob)]
        case "page-rest": ["page": "2026-10-31-rest-timer", "title": "Rest timer", "blob": .string(blob)]
        default: ["page": "2026-10-30-retry-race", "title": "Retry race", "blob": .string(blob)]
        }
    }

    /// Tool calls in flight in running chats, oldest first; with none open, the turn's newest, done.
    nonisolated(unsafe) static var tools: [String: JSON] = [
        "t-running": [
            ["name": "Read", "detail": "crates/scheduler/src/retry.rs"],
            ["name": "Bash", "detail": "cargo test -p scheduler retry -- --test-threads=1"],
        ],
        "t-thinking": [["name": "Read", "detail": "src/cart/totals.ts", "done": true]],
    ]

    func send(_ text: String) async throws {
        guard let frame = try? JSON.parse(text) else { return }
        switch frame["type"].string {
        case "hello":
            if frame["token"].string == MockServer.token {
                push(snapshot())
                ringLater()
            } else {
                push(["type": "error", "code": "unauthorized", "message": "This device is not paired"])
            }
        case "pair":
            if PairingLink.normalize(frame["code"].string ?? "") == MockServer.code {
                push(["type": "paired", "device": "mock-device", "token": .string(MockServer.token)])
                push(snapshot())
            } else {
                push(["type": "error", "code": "pairing", "message": "Invalid pairing code"])
            }
        case "send":
            let id = next()
            let topic = frame["topic"]
            let client = frame["client_id"]
            push(["type": "sent", "client_id": client, "id": .string(id)])
            var message: [String: JSON] = [
                "id": .string(id), "topic": topic, "from": "owner", "ts": now(), "client_id": client,
                "text": frame["text"].isNull ? "" : frame["text"], "format": "plain", "kind": "text",
            ]
            if let attachments = frame["attachments"].array, !attachments.isEmpty {
                let blobs: [JSON] = attachments.enumerated().map { index, attachment in
                    ["id": .string("b\(id)x\(index)"), "mime": attachment["mime"], "size": 1, "duration": attachment["duration"]]
                }
                let kind = attachments.first?["kind"].string
                message["kind"] = attachments.count > 1 ? "album" : kind == "voice" ? "voice" : kind == "photo" ? "image" : "document"
                message["blobs"] = .array(blobs)
            }
            if let blob = frame["page"].string { message["page"] = Self.page(blob)["title"] }
            event(["type": "message", "message": .object(message)])
            event(["type": "delivered", "id": .string(id)])
            event(["type": "outcome", "topic": topic, "id": .string(id), "outcome": "accepted"])
            if topic == "t-coach" {
                coach(after: frame["text"].string ?? "")
                return
            }
            if message["kind"] == "voice" {
                // Like the server: the confirmed transcription lands on the voice note.
                message["transcript"] = "Please check why the scheduler retries twice"
                message["same"] = ["owner:Please check why the scheduler retries twice"]
                message["outcome"] = "accepted"
                event(["type": "edit", "message": .object(message)])
            }
            let text = frame["text"].string ?? "voice"
            // Router commands answer with notices, like the real server.
            let reply: (text: String, format: String) =
                switch text {
                case "/status": ("Agent is running.", "plain")
                case "/read":
                    ("Terminal snapshot (untrusted; read-only, not a completed assistant reply):\n$ swift test\nBuilding for debugging...\n[12/12] Testing SchedulerTests\nTest Suite 'All tests' passed.", "plain")
                default: ("Got it: **\(text)**", "markdown")
                }
            event(["type": "message", "message": [
                "id": .string(next()), "topic": topic, "from": "agent", "ts": now(), "kind": "text",
                "format": .string(reply.format), "text": .string(reply.text),
            ]])
        case "press":
            let topic = frame["topic"]
            push(["type": "toast", "text": "Answer sent"])
            event(["type": "edit", "message": [
                "id": frame["message"], "topic": topic, "from": "agent", "ts": now(), "kind": "text",
                "format": "plain", "text": "Question answered", "edited": now(),
            ]])
            event(["type": "topic", "topic": Self.topic("t-question", "Refactor", "running", group: "g-mux")])
        case "fetch" where (frame["blob"].string ?? "").hasPrefix("page-training"):
            push(["type": "blob", "blob": frame["blob"], "mime": "text/html", "data": .string(Data(Self.trainingPage.utf8).base64EncodedString())])
        case "fetch" where (frame["blob"].string ?? "").hasPrefix("page-rest"):
            push(["type": "blob", "blob": frame["blob"], "mime": "text/html", "data": .string(Data(Self.restPage.utf8).base64EncodedString())])
        case "fetch" where (frame["blob"].string ?? "").hasPrefix("page"):
            // A small interactive page, like the muxscope-pages skill writes.
            let html = """
                <!doctype html><html><head><meta name="viewport" content="width=device-width,initial-scale=1">
                <style>:root{--bg:#fff;--fg:#1c1c1e;--card:#f4f4f6;--accent:#0a84ff}
                @media (prefers-color-scheme:dark){:root{--bg:#000;--fg:#f2f2f7;--card:#1c1c1e}}
                body{margin:0;padding:16px;background:var(--bg);color:var(--fg);font:16px -apple-system,system-ui}
                .tabs button{min-height:44px;padding:0 14px;border:0;border-radius:10px;margin-right:6px;background:var(--card);color:var(--fg)}
                .tabs button.on{background:var(--accent);color:#fff}.card{background:var(--card);border-radius:14px;padding:14px;margin-top:12px}</style></head>
                <body><h2 style="margin:0">Retry race</h2><p style="opacity:.6;margin:4px 0 0">Why the scheduler retries twice</p>
                <div class="tabs" style="margin-top:12px"><button class="on">Before</button><button>After</button></div>
                <div class="card"><svg viewBox="0 0 300 90" width="100%"><rect x="10" y="20" width="110" height="44" rx="8" fill="#0a84ff"/>
                <text x="65" y="47" fill="#fff" text-anchor="middle" font-size="14">Worker</text><rect x="180" y="20" width="110" height="44" rx="8" fill="#ff9f0a"/>
                <text x="235" y="47" fill="#fff" text-anchor="middle" font-size="14">Lease</text><line x1="120" y1="42" x2="180" y2="42" stroke="currentColor" stroke-width="2"/></svg></div>
                <button style="margin-top:12px;min-height:44px;border:0;border-radius:10px;padding:0 16px;background:var(--accent);color:#fff">Reply: ship the fix</button>
                </body></html>
                """
            push(["type": "blob", "blob": frame["blob"], "mime": "text/html", "data": .string(Data(html.utf8).base64EncodedString())])
        case "fetch":
            let blob = frame["blob"].string ?? ""
            if let picture = Self.pictureData[blob] {
                push(["type": "blob", "blob": .string(blob), "mime": "image/jpeg", "data": .string(picture.base64EncodedString())])
                return
            }
            // Larger than the screen, like a phone photo, with a marker to judge the fit.
            let size = CGSize(width: 3000, height: 2000)
            let format = UIGraphicsImageRendererFormat()
            format.scale = 1
            let png = UIGraphicsImageRenderer(size: size, format: format).pngData { context in
                UIColor.systemTeal.setFill()
                context.fill(CGRect(origin: .zero, size: size))
                UIColor.white.setFill()
                context.cgContext.fillEllipse(in: CGRect(x: 1000, y: 500, width: 1000, height: 1000))
            }
            push(["type": "blob", "blob": .string(blob), "mime": "image/png", "data": .string(png.base64EncodedString())])
        case "page":
            // As the server: pins answer with the chat's topic event; state lives beside the page.
            let args = frame["args"]
            let info = Self.page(args["blob"].string ?? "")
            let name = info["page"].string ?? ""
            var reply: [String: JSON] = ["type": "page_result", "request": frame["request"], "ok": true]
            var changed: String?
            switch frame["action"].string {
            case "pin":
                let topic = args["topic"].string ?? ""
                if Self.pins[topic, default: []].count >= 10 {
                    reply = ["type": "page_result", "request": frame["request"], "ok": false, "message": "A chat holds at most ten pins"]
                } else if !Self.pins[topic, default: []].contains(where: { $0["page"].string == name }) {
                    Self.pins[topic, default: []].append(info)
                    changed = topic
                }
            case "unpin":
                let topic = args["topic"].string ?? ""
                Self.pins[topic]?.removeAll { $0["page"] == args["page"] }
                changed = topic
            case "load":
                reply["data"] = Self.pageState[name] ?? .null
            case "save":
                Self.pageState[name] = args["data"]
            default:
                reply = ["type": "page_result", "request": frame["request"], "ok": false, "message": "Unknown page action"]
            }
            push(.object(reply))
            if let changed { event(["type": "topic", "topic": snapshot()["topics"].array?.first { $0["id"].string == changed } ?? .null]) }
        case "timer":
            // As the server: a cancel answers, then the timer's edit says so.
            if frame["id"].string == "timer-rest", Self.timerState == "running" {
                Self.timerState = "cancelled"
                push(["type": "timer_result", "request": frame["request"], "ok": true])
                event(["type": "edit", "message": Self.restTimer()])
            } else {
                push(["type": "timer_result", "request": frame["request"], "ok": false, "message": "That timer has already ended"])
            }
        case "tasks":
            push(MockPlanner.shared.tasks())
        case "task":
            push(MockPlanner.shared.task(frame))
        case "schedule":
            push(MockPlanner.shared.schedule(frame))
        case "agents":
            // Whole milliseconds, as the server sends them.
            let now = (Date().timeIntervalSince1970 * 1000).rounded()
            let value: JSON
            var renamed: JSON?
            switch frame["action"].string {
            case "history":
                // As the server lists it: clean titles, live first, running leading.
                let entries: [JSON] = [
                    ["id": "h-1", "title": "Fix flaky tests", "provider": "claude", "project": "muxscope",
                     "state": "running", "updated_ms": .number(now - 60_000), "topic": "t-running", "conversation_key": "conv-running"],
                    ["id": "h-2", "title": "Refactor", "provider": "omp", "project": "muxscope",
                     "state": "question", "updated_ms": .number(now - 300_000), "topic": "t-question", "conversation_key": "conv-refactor"],
                    // An agent still starting: no activity yet.
                    ["id": "h-5", "title": "Index rebuild", "provider": "claude", "project": "muxscope",
                     "state": "starting", "updated_ms": 0, "topic": "t-starting", "conversation_key": "conv-starting"],
                    ["id": "h-3", "title": "Personal coach", "provider": "claude", "project": "peak-coach", "state": "exited",
                     "updated_ms": .number(now - 86_400_000), "conversation_key": "conv-coach"],
                    ["id": "h-4", "title": "Tesla news research", "provider": "claude", "project": "xdealer", "state": "exited",
                     "updated_ms": .number(now - 3 * 86_400_000), "conversation_key": "conv-tesla"],
                    ["id": "h-6", "title": "Docs pass", "provider": "claude", "project": "muxscope", "state": "exited",
                     "updated_ms": .number(now - 2 * 86_400_000), "topic": "t-docs", "conversation_key": "conv-docs"],
                ]
                value = ["entries": .array(entries.filter { !MockSocket.deleted.contains($0["id"].string ?? "") })]
            case "delete_plan":
                // As the server: only exited conversations, each with its topics and chats.
                let id = frame["args"]["id"].string ?? ""
                let titles = ["h-3": "Personal coach", "h-4": "Tesla news research", "h-6": "Docs pass"]
                guard let title = titles[id], !MockSocket.deleted.contains(id) else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "This agent is still running; stop it, or delete it from its chat"])
                    return
                }
                let topics: JSON = id == "h-6"
                    ? [["platform": "telegram", "name": .string(title)], ["platform": "app", "name": .string(title)]] : []
                value = ["plan": .string("plan-\(id)"), "title": .string(title), "topics": topics]
            case "delete":
                let id = String((frame["args"]["plan"].string ?? "").dropFirst("plan-".count))
                MockSocket.deleted.insert(id)
                if id == "h-6" { event(["type": "topic_deleted", "topic": "t-docs"]) }
                value = [:]
            case "projects":
                value = ["sessions": [
                    ["name": "dot", "cwd": "/home/me/dot"],
                    ["name": "muxscope", "cwd": "/home/me/projects/muxscope"],
                    ["name": "peak-coach", "cwd": "/home/me/projects/peak-coach"],
                    ["name": "shop", "cwd": "/home/me/projects/shop"],
                ]]
            case "info":
                // As a Claude agent's records read: model, context, session, and limits.
                let soon = (now + 8_040_000)
                value = [
                    "provider": "claude", "supported": true, "as_of_ms": .number(now - 60_000),
                    "model": ["id": "claude-opus-5-5", "name": "Opus 5.5", "effort": "xhigh", "detail": "thinking summarized"],
                    "context": ["used": 713_695, "window": 1_000_000],
                    "session": ["input": 12_000, "output": 340_000, "cache_read": 51_000_000, "cache_write": 900_000,
                                "reasoning": 120_000, "responses": 3848],
                    "limits": [
                        ["name": "5-hour", "used_percent": 42, "window_minutes": 300, "resets_at_ms": .number(soon),
                         "as_of_ms": .number(now - 300_000)],
                        ["name": "Weekly", "scope": "Opus", "used_percent": 88, "window_minutes": 10080,
                         "resets_at_ms": .number(now + 3 * 86_400_000), "as_of_ms": .number(now - 300_000)],
                    ],
                    "plan": "max 20x",
                ]
            case "avatar":
                // As the server: the chat's picture follows the answer as its topic event.
                let topic = frame["args"]["topic"].string ?? ""
                if let emoji = frame["args"]["emoji"].string {
                    Self.pictures[topic] = ["emoji": .string(emoji)]
                } else if let image = frame["args"]["image"].string, let data = Data(base64Encoded: image) {
                    let id = "avatar-" + SHA256Hex.of(data)
                    Self.pictureData[id] = data
                    Self.pictures[topic] = ["image": .string(id)]
                } else {
                    Self.pictures[topic] = nil
                }
                value = [:]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "commands":
                // As a Claude agent's live list, with Muxscope's own.
                func command(_ name: String, _ description: String, _ hint: String? = nil, _ source: String = "builtin") -> JSON {
                    ["name": .string(name), "description": .string(description), "hint": hint.map(JSON.string) ?? .null,
                     "source": .string(source)]
                }
                value = ["live": true, "commands": [
                    command("add-dir", "Add a new working directory", "<path>"),
                    command("compact", "Free up context by summarizing the conversation so far",
                            "<optional custom summarization instructions>"),
                    command("context", "Visualize current context usage as a colored grid"),
                    command("init", "Initialize a new CLAUDE.md file with codebase documentation"),
                    command("pr-comments", "Get comments from a GitHub pull request"),
                    command("rename", "Rename the current conversation", "[name]"),
                    command("review", "Review a pull request"),
                    command("security-review", "Complete a security review of the pending changes on the current branch"),
                    command("frontend-design", "Create distinctive, production-grade frontend interfaces", nil, "skill"),
                    command("marketing-skills:copywriting", "Write or improve marketing copy for any page", nil, "plugin"),
                    command("gateway:search", "Search the homelab gateway's tools", "<query>", "mcp"),
                    command("queue", "Queue a prompt to send after this turn", "<prompt>", "muxscope"),
                    command("transcribe", "Transcribe the voice note you reply to", nil, "muxscope"),
                ]]
            case "stop":
                // As the server: the agent exits and its chat says so; nothing is added to it.
                let topic = frame["args"]["topic"].string ?? ""
                Self.stopped.insert(topic)
                value = [:]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "interrupt":
                // As the server: only a running turn ends, and the chat then shows the agent
                // ready; nothing is added to it.
                let topic = frame["args"]["topic"].string ?? ""
                guard snapshot()["topics"].array?.first(where: { $0["id"].string == topic })?["state"] == "running" else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "The agent isn't working on a turn. Nothing was interrupted."])
                    return
                }
                Self.running.remove(topic)
                Self.interrupted.insert(topic)
                value = [:]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "rename":
                // As the server: the chat's new title follows the answer as its topic event.
                let topic = frame["args"]["topic"].string ?? ""
                let name = frame["args"]["name"].string ?? ""
                Self.names[topic] = name.isEmpty ? nil : name
                value = ["conversation_key": .string("conv-\(topic)"), "name": .string(name)]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            default:
                value = ["ok": true]
            }
            push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true, "value": value])
            if let renamed { event(["type": "topic", "topic": renamed]) }
        case "narrate":
            // MUX_NARRATION names MP3s, separated by colons, for the mock voice
            // service to return as pieces, a second apart, each estimating the
            // whole a little long until the last, as the server does.
            let request = frame["request"]
            let pieces = (ProcessInfo.processInfo.environment["MUX_NARRATION"] ?? "").split(separator: ":")
                .compactMap { FileManager.default.contents(atPath: String($0)) }
            guard !pieces.isEmpty else {
                push(["type": "narration_result", "request": request, "ok": false, "message": "No voice service"])
                return
            }
            let total = pieces.compactMap { try? AVAudioPlayer(data: $0).duration }.reduce(0, +)
            Task {
                for (index, piece) in pieces.enumerated() {
                    try? await Task.sleep(nanoseconds: 1_000_000_000)
                    self.push([
                        "type": "narration_part", "request": request, "index": .number(Double(index)),
                        "mime": "audio/mpeg", "data": .string(piece.base64EncodedString()),
                        "length": .number(index == pieces.count - 1 ? total : total + 2),
                    ])
                }
                self.push(["type": "narration_result", "request": request, "ok": true, "parts": .number(Double(pieces.count))])
            }
        case "queue":
            let topic = frame["topic"].string ?? ""
            var items = MockSocket.queues[topic] ?? []
            switch frame["action"].string {
            case "add":
                MockSocket.queueId += 1
                items.append(["id": .string(String(MockSocket.queueId)), "text": frame["text"]])
            case "remove": items.removeAll { $0["id"] == frame["id"] }
            case "edit":
                if let index = items.firstIndex(where: { $0["id"] == frame["id"] }) {
                    items[index] = ["id": frame["id"], "text": frame["text"]]
                }
            case "move":
                if let index = items.firstIndex(where: { $0["id"] == frame["id"] }) {
                    let item = items.remove(at: index)
                    items.insert(item, at: min(frame["index"].int ?? 0, items.count))
                }
            case "clear": items = []
            default: break
            }
            MockSocket.queues[topic] = items
            push(["type": "queue_result", "request": frame["request"], "ok": true])
            event(["type": "queue", "topic": .string(topic), "items": .array(items.map(JSON.object)), "paused": false])
        case "ping":
            push(["type": "pong"])
        default:
            break
        }
    }

    static let pageStyle = """
        <meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
        <style>:root{--bg:#fff;--fg:#1c1c1e;--card:#f2f2f7;--line:#d1d1d6;--accent:#0a84ff;--soft:#6e6e73}
        @media (prefers-color-scheme:dark){:root{--bg:#000;--fg:#f2f2f7;--card:#1c1c1e;--line:#38383a;--soft:#98989f}}
        body{margin:0;padding:16px;background:var(--bg);color:var(--fg);font:16px -apple-system,system-ui}
        h2{margin:0}.sub{color:var(--soft);margin:4px 0 0}.card{background:var(--card);border-radius:14px;padding:14px;margin-top:14px}
        label{display:block;font-size:13px;color:var(--soft);margin-bottom:10px}
        input,select{display:block;width:100%;box-sizing:border-box;margin-top:4px;min-height:44px;font:17px -apple-system,system-ui;
        border:1px solid var(--line);border-radius:10px;padding:0 10px;background:var(--bg);color:var(--fg)}
        .row{display:flex;gap:10px}.row label{flex:1}
        button{min-height:44px;border:0;border-radius:12px;padding:0 16px;font:600 16px -apple-system,system-ui;background:var(--card);color:var(--fg)}
        button.primary{background:var(--accent);color:#fff;width:100%;margin-top:14px}
        ol{padding-left:20px}li{padding:4px 0}#status{min-height:20px;color:var(--soft);font-size:14px}</style>
        """

    /// A page that keeps its sets with `muxscope.state` and sends them with `muxscope.send`.
    static let trainingPage = """
        <!doctype html><html><head><title>Training log</title>\(pageStyle)</head><body>
        <h2>Push day</h2><p class="sub">Log each set, then send it to your coach.</p>
        <div class="card">
        <label>Exercise<select id="exercise"><option>Bench press</option><option>Overhead press</option><option>Dips</option></select></label>
        <div class="row"><label>Weight (kg)<input id="kg" type="number" inputmode="decimal" value="60"></label>
        <label>Reps<input id="reps" type="number" inputmode="numeric" value="8"></label></div>
        <button id="add">Add set</button></div>
        <ol id="sets"></ol><p id="status"></p>
        <button id="send" class="primary">Send to coach</button>
        <script>
        const sets = [];
        const $ = (id) => document.getElementById(id);
        const say = (text) => { $('status').textContent = text; };
        function render() {
          $('sets').innerHTML = '';
          for (const set of sets) {
            const item = document.createElement('li');
            item.textContent = `${set.exercise}: ${set.kg} kg × ${set.reps}`;
            $('sets').append(item);
          }
        }
        muxscope.state.load().then((saved) => {
          if (saved && Array.isArray(saved.sets)) { sets.push(...saved.sets); render(); }
        }, (error) => say(error.message));
        $('add').onclick = async () => {
          sets.push({ exercise: $('exercise').value, kg: Number($('kg').value), reps: Number($('reps').value) });
          render();
          try { await muxscope.state.save({ sets }); say('Saved'); } catch (error) { say(error.message); }
        };
        $('send').onclick = async () => {
          if (!sets.length) return say('Add a set first');
          const text = sets.map((set) => `${set.exercise} ${set.kg} kg × ${set.reps}`).join('; ');
          try { await muxscope.send(text); say('Sent to your coach'); } catch (error) { say(error.message); }
        };
        </script></body></html>
        """

    /// A rest timer that tells the coach when the next set starts, through the older reply handler.
    static let restPage = """
        <!doctype html><html><head><title>Rest timer</title>\(pageStyle)
        <style>.time{font:700 64px -apple-system,system-ui;text-align:center;margin:24px 0;font-variant-numeric:tabular-nums}</style>
        </head><body><h2>Rest timer</h2><p class="sub">90 seconds between sets.</p>
        <div class="card"><div class="time" id="time">1:30</div>
        <button id="start" class="primary">Start rest</button>
        <button id="done" class="primary" style="background:#30d158">Starting my next set</button></div>
        <script>
        let left = 90, timer;
        const show = () => { document.getElementById('time').textContent = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')}`; };
        document.getElementById('start').onclick = () => {
          clearInterval(timer); left = 90; show();
          timer = setInterval(() => { left = Math.max(0, left - 1); show(); }, 1000);
        };
        document.getElementById('done').onclick = () => {
          webkit.messageHandlers.muxscope.postMessage({ reply: 'Starting my next set now' });
        };
        </script></body></html>
        """

    /// Rings the running timer by an edit once it is due, unless cancelled first.
    private func ringLater() {
        guard Self.timerState == "running", let ends = Self.timerEnds else { return }
        Task {
            try? await Task.sleep(nanoseconds: UInt64(max(0, ends / 1000 - Date().timeIntervalSince1970) * 1e9))
            guard Self.timerEnds == ends, Self.timerState == "running" else { return }
            Self.timerState = "done"
            self.event(["type": "edit", "message": Self.restTimer()])
        }
    }

    /// The coach answers a set: working, then its reply, then an alert when the rest is over.
    private func coach(after text: String) {
        Task {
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

    private func now() -> JSON { .number((Date().timeIntervalSince1970 * 1000).rounded()) }

    private func next() -> String {
        nextId += 1
        return String(UInt64(Date().timeIntervalSince1970 * 1000) * 1000 + nextId % 1000)
    }

    private func event(_ frame: JSON) {
        guard case .object(var object) = frame else { return }
        seq += 1
        object["seq"] = .number(Double(seq))
        push(.object(object))
    }

    private func push(_ frame: JSON) {
        let waiting: CheckedContinuation<String, Error>? = lock.withLock {
            if let waiter {
                self.waiter = nil
                return waiter
            }
            outbox.append(frame.serialized())
            return nil
        }
        waiting?.resume(returning: frame.serialized())
    }

    func receive() async throws -> String {
        try await withCheckedThrowingContinuation { continuation in
            let ready: Result<String, Error>? = lock.withLock {
                if closed { return .failure(SessionError(message: "closed")) }
                if !outbox.isEmpty { return .success(outbox.removeFirst()) }
                waiter = continuation
                return nil
            }
            if let ready { continuation.resume(with: ready) }
        }
    }

    func close() {
        let waiting: CheckedContinuation<String, Error>? = lock.withLock {
            closed = true
            defer { waiter = nil }
            return waiter
        }
        waiting?.resume(throwing: SessionError(message: "closed"))
    }

    static func topic(_ id: String, _ title: String, _ state: String, group: String, master: Bool = false) -> JSON {
        var topic: [String: JSON] = [
            "id": .string(id), "title": .string(names[id] ?? title), "state": .string(stopped.contains(id) ? "exited" : state),
            "group": .string(group),
            "master": .bool(master), "read": "0", "created_ms": 0,
        ]
        if interrupted.contains(id), topic["state"] == "running" { topic["state"] = "idle" }
        topic["avatar"] = pictures[id]
        if running.contains(id) { topic["state"] = "running" }
        if topic["state"] == "running" { topic["tools"] = tools[id] }
        if let pins = pins[id], !pins.isEmpty { topic["pins"] = .array(pins) }
        return .object(topic)
    }

    /// Fixed for the app's run, so every snapshot names the same messages.
    static let base = (Date().timeIntervalSince1970 * 1000).rounded() - 600_000

    private func snapshot() -> JSON {
        let base = Self.base
        func message(_ id: Int, _ topic: String?, _ from: String, _ minutes: Double, _ text: String, _ extra: [String: JSON] = [:]) -> JSON {
            var value: [String: JSON] = [
                "id": .string(String(UInt64(base + minutes * 60_000) * 1000 + UInt64(id))),
                "topic": topic.map(JSON.string) ?? .null, "from": .string(from),
                "ts": .number(base + minutes * 60_000), "kind": "text", "format": "plain", "text": .string(text),
            ]
            for (key, item) in extra { value[key] = item }
            return .object(value)
        }
        let question = "Question 1 of 1\nWhich storage backend should the cache use?\n\nChoose one option.\n\n1. SQLite (recommended)\nDurable and simple\n\n2. In-memory\n"
        let card: JSON = [
            "step": 1, "steps": 1, "review": false, "prompt": "Which storage backend should the cache use?",
            "multi": false, "freeform": false,
            "options": [
                ["number": 1, "label": "SQLite", "detail": "Durable and simple", "recommended": true, "selected": false, "data": "q:abc:0:pick-0:0"],
                ["number": 2, "label": "In-memory", "recommended": false, "selected": false, "data": "q:abc:0:pick-0:1"],
            ],
            "actions": [["text": "Other / custom", "data": "q:abc:0:custom-0"], ["text": "Cancel", "data": "q:abc:0:cancel-0", "role": "cancel"]],
            "extras": [], "submits_on_pick": true,
        ]
        let groups: [JSON] = [
            ["id": "g-mux", "name": "muxscope"], ["id": "g-shop", "name": "shop"],
            ["id": "g-master", "name": "muxscope-master"], ["id": "g-coach", "name": "peak-coach"],
        ]
        var topics: [JSON] = []
        topics.append(Self.topic("t-master", "Master", "idle", group: "g-master", master: true))
        topics.append(Self.topic("t-running", "Fix flaky tests", "running", group: "g-mux"))
        topics.append(Self.topic("t-question", "Refactor", "question", group: "g-mux"))
        topics.append(Self.topic("t-starting", "Index rebuild", "starting", group: "g-mux"))
        topics.append(Self.topic("t-docs", "Docs pass", "exited", group: "g-mux"))
        topics.append(Self.topic("t-approval", "Deploy", "approval", group: "g-shop"))
        // Thinking after a call: the call stays, done.
        topics.append(Self.topic("t-thinking", "Cart totals", "running", group: "g-shop"))
        topics.append(Self.topic("t-coach", "Training coach", "idle", group: "g-coach"))
        let plan: JSON = [
            "title": "Todo", "done": 1, "total": 3,
            "phases": [["name": "Fix", "items": [
                ["text": "Reproduce", "status": "done"], ["text": "Fix race", "status": "active"], ["text": "Verify", "status": "pending"],
            ]]],
        ]
        var buttons: [JSON] = []
        buttons.append([["text": "1", "data": "q:abc:0:pick-0:0"]])
        buttons.append([["text": "2", "data": "q:abc:0:pick-0:1"]])
        buttons.append([["text": "Other / custom", "data": "q:abc:0:custom-0"]])
        buttons.append([["text": "Cancel", "data": "q:abc:0:cancel-0"]])
        let chart: JSON = ["id": "b-chart", "mime": "image/png", "size": 100, "width": 3000, "height": 2000]
        let findings = "## Findings\nThe `retry` helper races.\n\n```rust\nfn retry() -> Result<()> {\n    Ok(())\n}\n```\n- one\n- two"
        var messages: [JSON] = []
        messages.append(message(1, "t-master", "agent", 1, "Good morning. Two agents need you.", ["format": "markdown"]))
        messages.append(message(2, "t-running", "owner", 2, "Run the suite and fix flakes"))
        messages.append(message(3, "t-running", "agent", 3, findings, ["format": "markdown"]))
        let responses: JSON = [
            "I'll reproduce the flake first by running the scheduler tests in a loop.",
            "**Tracing the race**\n\nThe retry helper re-arms the lease timer before the previous attempt released it, so a slow run overlaps the next. Holding the timer until the attempt settles should close the window.",
            "It fails about one run in five: the **retry** helper races the lease timer. Fixing that now.",
        ]
        messages.append(message(
            4, "t-running", "agent", 4, "", ["format": "progress", "responses": responses, "thinking": [1], "plan": plan]))
        messages.append(message(5, "t-question", "agent", 5, question, ["format": "question", "buttons": .array(buttons), "question": card]))
        messages.append(message(6, "t-approval", "agent", 6, "Agent needs approval. Review and approve only in its provider terminal; messaging cannot approve or bypass it."))
        messages.append(message(7, "t-running", "agent", 7, "", ["kind": "image", "blobs": [chart]]))
        messages.append(message(16, "t-thinking", "owner", 6, "Some cart totals are a cent off. Find out why."))
        messages.append(message(
            17, "t-thinking", "agent", 6.5, "", ["format": "progress", "responses": ["Checking how the totals are rounded."]]))
        // The coach's page, a set sent from it, the reply, and the alert that ended the rest.
        let training: JSON = ["id": "page-training", "mime": "text/html", "size": 4000, "file_name": "2026-10-31-training-log.html"]
        messages.append(message(
            9, "t-coach", "agent", 1,
            "Today is push day. Log each set on the page and send it to me when you finish an exercise.\n\nOn your desktop: https://desk.tail1234.ts.net:8743/?page=2026-10-31-training-log",
            ["format": "markdown", "blobs": [training]]))
        messages.append(message(
            10, "t-coach", "owner", 3, "Bench press: 60 kg × 8, 8, 7", ["page": "Training log", "outcome": "accepted"]))
        messages.append(message(
            11, "t-coach", "agent", 4, "Logged **3 sets**. The last one slowed down, so rest the full 90 seconds before set 4.",
            ["format": "markdown"]))
        messages.append(message(12, "t-coach", "agent", 5.5, "Rest is over: start set 4 of bench press.", ["alert": "alarm"]))
        // Timers: one cancelled, one that rang, and one counting down.
        messages.append(message(
            13, "t-coach", "agent", 6, "Plank, 60 seconds",
            ["timer": ["id": "timer-plank", "ends_ms": .number(base + 7 * 60_000), "state": "cancelled"]]))
        messages.append(message(
            14, "t-coach", "agent", 7, "Rest before set 5",
            ["timer": ["id": "timer-set5", "ends_ms": .number(base + 8.5 * 60_000), "state": "done"], "alert": "chime"]))
        if Self.timerEnds == nil { Self.timerEnds = ((Date().timeIntervalSince1970 + Self.timerSeconds) * 1000).rounded() }
        messages.append(Self.restTimer())
        messages.append(message(8, nil, "agent", 8, "Muxscope is connected."))
        var snapshot: [String: JSON] = ["type": "snapshot", "epoch": "mock", "device": "mock-device"]
        snapshot["features"] = [
            "personal_hub": true, "narration": .bool(ProcessInfo.processInfo.environment["MUX_NARRATION"] != nil),
            "narration_rewrite": false,
        ]
        snapshot["queues"] = .array(MockSocket.queues.map { topic, items in
            ["topic": .string(topic), "items": .array(items.map(JSON.object)), "paused": false]
        })
        snapshot["seq"] = .number(Double(seq))
        snapshot["groups"] = .array(groups)
        snapshot["topics"] = .array(topics)
        snapshot["messages"] = .array(messages)
        snapshot["root_read"] = "0"
        return .object(snapshot)
    }
}

/// The personal hub and scheduler behind the mock server, with the real
/// rules that matter to the app: edits name the current hash, snoozes change
/// nothing else, and a manual run's outcome is uncertain and needs acknowledging.
final class MockPlanner: @unchecked Sendable {
    static let shared = MockPlanner()
    private let lock = NSLock()
    private var revision = 0
    private var items: [[String: JSON]] = {
        let day = 86_400.0
        let stamp = { (offset: Double) in JSON.string(HubTime.stamp(Date().addingTimeInterval(offset))) }
        return [
            ["id": "task-passport", "title": "Renew passport", "status": "open", "priority": "high",
             "deadline": ["instant": stamp(-2 * day), "zone": "Europe/Athens"]],
            ["id": "task-trip", "title": "Plan the team trip", "details": "- Flights for 13–17 Mar\n- Hotel near the venue\n- Book the museum tour", "status": "in_progress", "priority": "normal",
             "scheduled": ["instant": stamp(2 * day), "zone": "Europe/Athens"]],
            ["id": "task-dentist", "title": "Call the dentist", "status": "open", "priority": "normal"],
            ["id": "task-standup", "title": "Write standup notes", "status": "open", "priority": "normal", "project_ids": ["muxscope"],
             "scheduled": ["instant": stamp(3600), "zone": "Europe/Athens"]],
            ["id": "task-invoice", "title": "Send the October invoice", "status": "open", "priority": "high", "project_ids": ["muxscope"],
             "deadline": ["instant": stamp(3 * 3600), "zone": "Europe/Athens"]],
        ]
    }()
    private var schedules: [[String: JSON]] = [
        ["schedule": ["id": "daily-health", "cron": "0 9 * * *", "timezone": "Europe/Athens", "enabled": true, "new": true,
                      "provider": "claude", "cwd": "/home/me/dot", "tmux_session": "dot", "prompt": "Daily cluster health check"],
         "recovery_needed": false,
         "last_outcome": ["status": "succeeded", "at_ms": .number((Date().timeIntervalSince1970 - 50_000) * 1000), "occurrence": "minute:1"]],
        ["schedule": ["id": "weekly-report", "cron": "30 8 * * 1", "enabled": true, "provider": "omp", "session_id": "01a0e7bf",
                      "cwd": "/home/me/muxscope", "tmux_session": "muxscope", "prompt": "Summarize last week's commits"],
         "recovery_needed": true,
         "last_outcome": ["status": "uncertain", "at_ms": .number((Date().timeIntervalSince1970 - 90_000) * 1000), "occurrence": "minute:2"]],
    ]
    private var history: [JSON] = []

    private func hash(_ task: [String: JSON]) -> String { "h\(task["id"]?.string ?? "")-\(task["revision"]?.int ?? 0)" }

    func tasks() -> JSON {
        lock.withLock {
            let active = items.filter { ["open", "in_progress", "blocked"].contains($0["status"]?.string ?? "") }
                .map { task -> JSON in
                    var task = task
                    task["hash"] = .string(hash(task))
                    return .object(task)
                }
            return ["type": "tasks", "available": true, "timezone": "Europe/Athens", "pending": 1, "tasks": .array(active)]
        }
    }

    func task(_ frame: JSON) -> JSON {
        lock.withLock {
            let args = frame["args"]
            let reply = { (ok: Bool, value: JSON, message: String?) -> JSON in
                ["type": "task_result", "request": frame["request"], "action": "mutate", "ok": .bool(ok), "value": value,
                 "message": message.map(JSON.string) ?? .null, "uncertain": false]
            }
            guard case .object(let patch) = args["patch"] else { return reply(false, .null, "Task change needs a patch") }
            if patch["snoozed_until"] != nil && patch.count > 1 {
                return reply(false, .null, "Snoozing changes nothing else, never the deadline")
            }
            var index = items.count
            if let id = args["id"].string {
                guard let found = items.firstIndex(where: { $0["id"]?.string == id }) else {
                    return reply(false, .null, "Task ID missing or duplicated")
                }
                guard args["expected_hash"].string == hash(items[found]) else {
                    return reply(false, .null, "expected_hash does not match current task")
                }
                index = found
            } else {
                revision += 1
                items.append(["id": .string("task-\(revision)"), "status": "open", "priority": "normal"])
            }
            for (key, value) in patch { items[index][key] = value }
            items[index]["revision"] = .number(Double((items[index]["revision"]?.int ?? 0) + 1))
            return reply(true, ["hash": .string(hash(items[index]))], nil)
        }
    }

    func schedule(_ frame: JSON) -> JSON {
        lock.withLock {
            let args = frame["args"]
            let action = frame["action"].string ?? ""
            var value: JSON = [:]
            var error: String?
            let index = schedules.firstIndex { $0["schedule"]?["id"].string == args["id"].string }
            switch action {
            case "list":
                // With the scheduler's next run and cron in words.
                value = ["running": true, "schedules": .array(schedules.map { record in
                    var record = record
                    let enabled = record["schedule"]?["enabled"] == true && record["recovery_needed"] != true
                    record["next_run"] = enabled ? .string(HubTime.stamp(Date().addingTimeInterval(3 * 3600))) : .null
                    record["description"] = record["schedule"]?["cron"] == "0 9 * * *" ? "Every day at 09:00" : .null
                    return .object(record)
                })]
            case "preview":
                if (args["cron"].string ?? "").split(separator: " ").count != 5 {
                    error = "Use five numeric fields: minute hour day month weekday"
                } else {
                    value = ["next_run": .string(HubTime.stamp(Date().addingTimeInterval(3600))), "description": .null]
                }
            case "history":
                value = ["history": .array(history.filter { $0["id"] == args["id"] })]
            case "create":
                if index != nil {
                    error = "Schedule ID already exists"
                } else if case .object(var config) = args {
                    config["enabled"] = true
                    schedules.append(["schedule": .object(config), "recovery_needed": false])
                }
            case "update":
                if let index, case .object(var config) = args {
                    config["enabled"] = schedules[index]["schedule"]?["enabled"] ?? true
                    schedules[index]["schedule"] = .object(config)
                } else {
                    error = "Unknown schedule"
                }
            case "enable", "disable":
                guard let index, case .object(var config) = schedules[index]["schedule"] else {
                    error = "Unknown schedule"
                    break
                }
                if action == "enable" && schedules[index]["recovery_needed"] == true && args["acknowledge_uncertain"] != true {
                    error = "Recovery is needed; acknowledge after reconciling"
                    break
                }
                if action == "enable" { schedules[index]["recovery_needed"] = false }
                config["enabled"] = .bool(action == "enable")
                schedules[index]["schedule"] = .object(config)
            case "run":
                guard let index else {
                    error = "Unknown schedule"
                    break
                }
                let at = JSON.number(Date().timeIntervalSince1970 * 1000)
                // Like a lost dispatch: the prompt may or may not have arrived.
                schedules[index]["recovery_needed"] = true
                schedules[index]["last_outcome"] = ["status": "uncertain", "at_ms": at, "occurrence": "manual:1"]
                history.append(["id": args["id"], "occurrence": "manual:1", "status": "uncertain", "started_ms": at,
                                "error": "The agent did not confirm the prompt"])
                value = ["outcomes": []]
            case "delete":
                if let index { schedules.remove(at: index) } else { error = "Unknown schedule" }
            default:
                error = "Unsupported schedule action"
            }
            return ["type": "schedule_result", "request": frame["request"], "action": .string(action),
                    "ok": .bool(error == nil), "value": value, "message": error.map(JSON.string) ?? .null, "uncertain": false]
        }
    }
}
