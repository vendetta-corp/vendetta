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

    /// The value after `flag` among the launch arguments.
    static func argument(_ flag: String) -> String? {
        let arguments = ProcessInfo.processInfo.arguments
        guard let index = arguments.firstIndex(of: flag), index + 1 < arguments.count else { return nil }
        return arguments[index + 1]
    }

    @MainActor
    func makeModel() -> AppModel {
        // `-UITestKeepData NAME` keeps the chats and kept files across launches.
        let name = Self.argument("-UITestKeepData").map { "uitest-\($0)" } ?? "uitest-\(UUID().uuidString)"
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(name)
        let credentials = paired
            ? StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "mock-device")
            : nil
        let model = AppModel(
            factory: MockServer(), keychain: MemoryCredentialStore(credentials),
            persistence: StatePersistence(url: base.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: base.appendingPathComponent("blobs"), kept: base.appendingPathComponent("kept")))
        // The scenarios show Advanced, all of it, unless `-UITestSimple 1` (MUX_SIMPLE=1) tests Simple.
        model.simple = MockSharing.option("-UITestSimple", "MUX_SIMPLE") == "1"
        return model
    }
}

final class MockServer: SocketFactory, @unchecked Sendable {
    static let token = "mock-token"
    static let code = "ABCDEFGHJKLMNPQRSTUV"

    func connect(_ url: URL) async throws -> SocketConnection {
        let socket = MockSocket()
        MockSocket.live = socket
        return socket
    }
}

final class MockSocket: SocketConnection, @unchecked Sendable {
    /// Each streamed turn's message as it now is, by ID, for `get_message`.
    nonisolated(unsafe) static var copies: [String: JSON] = [:]
    /// The `get_message` requests the app sent, in order.
    nonisolated(unsafe) static var copyRequests: [String] = []
    /// The newest connection, for tests that have the mock's agents act.
    nonisolated(unsafe) static weak var live: MockSocket?
    /// As the worker does, a hello resuming this server's epoch gets a
    /// `welcome` instead of a snapshot (`MUX_RESUME=1` for isim).
    nonisolated(unsafe) static var resumes = ProcessInfo.processInfo.environment["MUX_RESUME"] == "1"
    nonisolated(unsafe) static var welcomes = 0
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
    /// Conversations the owner keeps from auto-delete, by conversation key: the coach is.
    nonisolated(unsafe) static var kept: Set<String> = ["conv-coach"]
    /// How long ago each stopped conversation stopped; auto-delete removes one 72 hours after.
    /// (Off whole days, so countdowns read the same a moment later.)
    static let stoppedAgo: [String: Double] = ["conv-coach": 20 * 3_600_000, "conv-tesla": 72.1 * 3_600_000, "conv-docs": 46 * 3_600_000]
    static let autoDeleteAfter = 72 * 3_600_000.0

    /// A chat's conversation key, as history lists it.
    static func conversationKey(_ topic: String) -> String { topic == "t-docs" ? "conv-docs" : "conv-\(topic)" }

    /// A chat, history entry, overview agent, or board window, kept or not as
    /// the owner chose, and when stopped and not kept, when auto-delete removes
    /// it; never the Master.
    static func withKeep(_ value: JSON) -> JSON {
        guard case .object(var fields) = value else { return value }
        let key = fields["conversation_key"]?.string ?? fields["id"]?.string.map(conversationKey) ?? ""
        let isKept = kept.contains(key)
        fields["kept"] = .bool(isKept)
        let exited = fields["state"] == "exited" || fields["exited"] == true
        if exited, !isKept, fields["master"] != true, !key.isEmpty {
            let now = (Date().timeIntervalSince1970 * 1000).rounded()
            fields["deletes_ms"] = .number(now - (stoppedAgo[key] ?? 3_600_000) + autoDeleteAfter)
        } else {
            fields["deletes_ms"] = nil
        }
        return .object(fields)
    }
    /// Chats whose running turn the interrupt action ended, shown ready.
    /// (`MUX_INTERRUPTED=t-running` starts with that chat's turn interrupted, for isim.)
    nonisolated(unsafe) static var interrupted: Set<String> =
        ProcessInfo.processInfo.environment["MUX_INTERRUPTED"].map { [$0] } ?? []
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
    /// Each manager's team, by chat, as the worker keeps it: Release lead runs
    /// Fix flaky tests here and Deploy in shop.
    nonisolated(unsafe) static var teams: [String: [String]] = [
        "t-lead": ["t-running", "t-approval", "t-checklist"],
        // A manager with a long name, as the owner's, whose team is muted.
        "t-boss": ["t-notes", "t-audit"],
        // Three levels in shop: Storefront lead > Checkout lead > its two.
        "t-store": ["t-checkout", "t-banner"],
        "t-checkout": ["t-payments", "t-tax"],
    ]
    /// Muted chats, as the worker keeps them: Release lead started Fix flaky
    /// tests, so it started muted.
    nonisolated(unsafe) static var muted: Set<String> = [
        "t-running", "t-checklist", "t-notes", "t-audit", "t-checkout", "t-banner", "t-payments", "t-tax",
    ]
    /// The projects new agents start in, most recently used first.
    static let sessions: [(name: String, cwd: String)] = [
        ("muxscope", "/home/me/projects/muxscope"), ("shop", "/home/me/projects/shop"),
        ("peak-coach", "/home/me/projects/peak-coach"), ("dot", "/home/me/dot"),
        ("muxscope-wt", "/home/me/projects/muxscope-wt"), ("xdealer", "/home/me/work/xdealer"),
        ("blog", "/home/me/projects/blog"), ("hypr", "/home/me/.config/hypr"), ("notes", "/home/me/notes"),
        ("aquarium", "/home/me/projects/aquarium"),
    ]
    /// What new agents can run with, as `agents options` lists it.
    static let launchOptions: JSON = [
        "default_provider": "claude",
        "providers": [
            ["provider": "claude", "models": ["opus", "sonnet", "haiku"], "efforts": ["low", "medium", "high", "xhigh", "max"],
             "team": ["model": "sonnet", "effort": "high"]],
            ["provider": "codex", "models": [], "efforts": ["minimal", "low", "medium", "high", "xhigh"], "team": ["effort": "medium"]],
            ["provider": "omp", "models": [], "efforts": ["off", "minimal", "low", "medium", "high", "xhigh", "max"], "team": [:]],
            ["provider": "opencode", "models": [], "efforts": [], "team": [:]],
        ],
    ]
    /// What each manager's agents run with, by chat and provider, as the
    /// worker keeps it: Release lead runs Claude agents on opus.
    nonisolated(unsafe) static var teamChoices: [String: [String: JSON]] = ["t-lead": ["claude": ["model": "opus"]]]
    /// The last create action's arguments.
    nonisolated(unsafe) static var lastCreate: JSON?
    /// Agents the create action started: their chat, title, and project's group.
    nonisolated(unsafe) static var created: [(id: String, title: String, group: String)] = []
    /// Groups of projects that had no chats before an agent started there, by project.
    nonisolated(unsafe) static var newGroups: [String: String] = [:]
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
        // One server's state, shared by every connection: frames are handled
        // one at a time on the main thread, as the tests read that state.
        await MainActor.run { self.handle(frame) }
    }

    private func handle(_ frame: JSON) {
        if MockSharing.shared.handle(frame, self) { return }
        if MockProviders.shared.handle(frame, self) { return }
        switch frame["type"].string {
        case "hello":
            if Self.resumes, frame["token"].string == MockServer.token, frame["epoch"] == "mock",
                let cursor = frame["cursor"].string.flatMap(UInt64.init)
            {
                seq = max(seq, cursor)
                Self.welcomes += 1
                push([
                    "type": "welcome", "epoch": "mock", "seq": .number(Double(seq)), "device": "mock-device",
                    "features": snapshot()["features"],
                ])
                return
            }
            if frame["token"].string == MockServer.token {
                push(snapshot())
                ringLater()
                MockSharing.shared.scheduleLaunchEvents(self)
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
            if let chat = topic.string, Self.machines[chat]?["state"] == "stopped" {
                // Refused before anything reached the machine.
                push(["type": "send_failed", "client_id": client, "reason": "machine_stopped", "message": .string(Self.machineStopped)])
                return
            }
            if let refused = MockSharing.shared.refusal(topic.string) {
                // The sharer's worker refused it: nothing reached the agent.
                push(["type": "send_failed", "client_id": client, "reason": .string(refused.reason), "message": .string(refused.message)])
                return
            }
            if let chat = topic.string, let text = frame["text"].string, !text.isEmpty { Self.prompts[chat] = text }
            // A marked send: kept for tests to read; a failed transcription
            // refuses it whole, before it is taken.
            let marked = frame["marks"].array != nil
            if marked {
                Self.markedSends.append(frame)
                if Self.failsMarks || ProcessInfo.processInfo.environment["MUX_TRANSCRIBE_FAIL"] != nil,
                    (frame["attachments"].array ?? []).contains(where: { $0["kind"] == "voice" })
                {
                    push(["type": "send_failed", "client_id": client, "message": "A spoken note couldn't be transcribed. Nothing was sent."])
                    return
                }
            }
            // The agent turns a marked send down after it was taken, as after a restart.
            let rejecting = marked && (Self.rejectsMarks || ProcessInfo.processInfo.environment["MUX_REJECT_MARKS"] != nil)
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
            if let target = frame["reply_to"].string { message["reply_to"] = .string(target) }
            if let marks = frame["marks"].array {
                // As the server keeps it: the marks and the media they are on, never the pictures.
                var spoken: [JSON] = []
                for (index, clip) in (frame["attachments"].array ?? []).enumerated() where clip["kind"] == "voice" {
                    let blob = "b\(id)v\(index)"
                    Self.voiceData[blob] = Data(base64Encoded: clip["data"].string ?? "")
                    var entry: [String: JSON] = ["blob": ["id": .string(blob), "mime": "audio/mp4", "size": 1000, "duration": clip["duration"]]]
                    if let mark = clip["marks"].array?.first { entry["mark"] = mark }
                    spoken.append(.object(entry))
                }
                if !spoken.isEmpty {
                    message["spoken"] = .array(spoken)
                }
                if !spoken.isEmpty, !rejecting {
                    // One edit, once the agent has it, brings every transcript.
                    var heard = message
                    heard["spoken"] = .array(spoken.map { entry in
                        guard case .object(var value) = entry else { return entry }
                        value["transcript"] = .string(value["mark"] == nil ? "Looks good otherwise, thanks." : "Make this part slower.")
                        return .object(value)
                    })
                    heard["outcome"] = "accepted"
                    Task { @MainActor in
                        try? await Task.sleep(nanoseconds: 2_000_000_000)
                        self.event(["type": "edit", "message": .object(heard)])
                    }
                }
                message["kind"] = "text"
                message["blobs"] = nil
                var marked: [JSON] = []
                for mark in marks {
                    guard let blob = mark["blob"].string, let ref = Self.mediaRefs[blob], !marked.contains(ref) else { continue }
                    marked.append(ref)
                }
                message["marks"] = .array(marks)
                message["marked"] = .array(marked)
                Self.keepMarked(frame)
            }
            // As the worker tracks a prompt: waiting, then read, or dropped when
            // its text says so. Photos and slash commands are untracked.
            let words = frame["text"].string ?? ""
            // Marked sends get no receipt, as photos don't.
            let prompt = !marked && !words.hasPrefix("/") && (message["kind"] == "text" || message["kind"] == "voice")
            // As the router: an agent awaiting approval takes no prompt.
            let awaitingApproval = prompt && topic == "t-approval"
            let tracked = prompt && !awaitingApproval
            if tracked { message["receipt"] = "waiting" }
            event(["type": "message", "message": .object(message)])
            if awaitingApproval {
                // Refused, then why, as the server says it: two outcomes.
                let reason = message["kind"] == "voice"
                    ? Self.approvalVoiceRefusal : "The agent is waiting on an approval. Nothing was sent; send it again once it is answered."
                refuse(topic, id, reason)
                return
            }
            event(["type": "delivered", "id": .string(id)])
            if rejecting {
                refuse(topic, id, "The agent restarted before it read this.\nNothing was sent.")
            } else {
                event(["type": "outcome", "topic": topic, "id": .string(id), "outcome": "accepted"])
            }
            if message["kind"] == "voice" {
                // Like the server: the confirmed transcription lands on the voice note.
                message["transcript"] = "Please check why the scheduler retries twice"
                message["same"] = ["owner:Please check why the scheduler retries twice"]
                message["outcome"] = "accepted"
                event(["type": "edit", "message": .object(message)])
            }
            if tracked {
                var settled = message
                settled["outcome"] = "accepted"
                settled["receipt"] = words.lowercased().contains("drop") ? "dropped" : "read"
                Task { @MainActor in
                    try? await Task.sleep(nanoseconds: 1_500_000_000)
                    self.event(["type": "edit", "message": .object(settled)])
                }
            }
            if topic == "t-question", let prompt = Self.asked.prompt, frame["reply_to"].string == prompt.id {
                Self.asked.record(message: .object(message))
                answerText(frame["text"].string ?? "", to: prompt)
                return
            }
            if topic == "t-coach" {
                coach(after: frame["text"].string ?? "")
                return
            }
            if let chat = topic.string, ["/mute", "/unmute"].contains(frame["text"].string ?? "") {
                // As the router: the chat's topic event, then a notice.
                let muted = frame["text"] == "/mute"
                if muted { Self.muted.insert(chat) } else { Self.muted.remove(chat) }
                if let changed = snapshot()["topics"].array?.first(where: { $0["id"].string == chat }) {
                    event(["type": "topic", "topic": changed])
                }
                event(["type": "message", "message": [
                    "id": .string(next()), "topic": topic, "from": "agent", "ts": now(), "kind": "text", "format": "plain",
                    "text": .string(muted ? "Muted: this agent notifies no one but for its alerts." : "Unmuted."),
                ]])
                return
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
            press(frame["data"].string ?? "", on: frame["message"].string ?? "")
        case "media":
            // Videos stream from MUX_MEDIA, an http server with the test videos.
            let blob = frame["blob"].string ?? ""
            let request = frame["request"]
            Self.mediaAsks[blob, default: 0] += 1
            if blob == "m-vid-gone" {
                push(["type": "media_result", "request": request, "ok": false, "gone": true, "message": "This video is no longer kept"])
            } else if let base = Self.mediaURL ?? ProcessInfo.processInfo.environment["MUX_MEDIA"], let file = Self.videoFiles[blob] {
                Self.mediaRequests += 1
                push([
                    "type": "media_result", "request": request, "ok": true,
                    "url": .string(Self.mediaURL ?? (base.hasPrefix("file:") ? "\(base)/\(file)" : "\(base)/\(file)?grant=\(Self.mediaRequests)")),
                    "expires_ms": .number(Date().timeIntervalSince1970 * 1000 + 3_600_000),
                ])
            } else {
                push(["type": "media_result", "request": request, "ok": false, "message": "No such video"])
            }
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
        case "fetch" where Self.voiceData[frame["blob"].string ?? ""] != nil:
            let blob = frame["blob"].string ?? ""
            push(["type": "blob", "blob": .string(blob), "mime": "audio/mp4", "data": .string(Self.voiceData[blob]!.base64EncodedString())])
        case "fetch":
            let blob = frame["blob"].string ?? ""
            if let picture = Self.pictureData[blob] {
                push(["type": "blob", "blob": .string(blob), "mime": "image/jpeg", "data": .string(picture.base64EncodedString())])
                return
            }
            // The media chat's photos: smaller, each its own, so marks on them read.
            if blob.hasPrefix("m-img") {
                push(["type": "blob", "blob": .string(blob), "mime": "image/png", "data": .string(Self.mediaPhoto(blob).base64EncodedString())])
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
            if let refused = MockSharing.shared.agentsRefusal(frame) {
                push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                      "reason": .string(refused.reason), "message": .string(refused.message)])
                return
            }
            // Whole milliseconds, as the server sends them.
            let now = (Date().timeIntervalSince1970 * 1000).rounded()
            let value: JSON
            var renamed: JSON?
            switch frame["action"].string {
            case "history":
                value = ["entries": .array(Self.history(now: now))]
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
            case "create", "assign", "release":
                team(frame)
                return
            case "team_choices", "set_team_choice":
                teamChoice(frame)
                return
            case "projects":
                // As the worker ranks them: most recently used first. A fresh Muxscope with
                // nothing in tmux (`-UITestNoProjects` or MUX_NO_PROJECTS) lists none.
                let fresh = ProcessInfo.processInfo.arguments.contains("-UITestNoProjects")
                    || ProcessInfo.processInfo.environment["MUX_NO_PROJECTS"] != nil
                value = ["sessions": .array(fresh ? [] : Self.sessions.map { ["name": .string($0.name), "cwd": .string($0.cwd)] })]
            case "options":
                value = Self.launchOptions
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
                    command("mute", "Stop this agent notifying you, but for its alerts", nil, "muxscope"),
                    command("unmute", "Let this agent notify you again", nil, "muxscope"),
                ]]
            case "stop":
                // As the server: the agent exits and its chat says so; nothing is added to it.
                let topic = frame["args"]["topic"].string ?? ""
                Self.stopped.insert(topic)
                value = [:]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "interrupt":
                // As the server: only a running turn ends, and the chat then shows the agent
                // ready; nothing is added to it, and its newest message is marked.
                let topic = frame["args"]["topic"].string ?? ""
                guard snapshot()["topics"].array?.first(where: { $0["id"].string == topic })?["state"] == "running" else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "The agent isn't working on a turn. Nothing was interrupted."])
                    return
                }
                Self.running.remove(topic)
                Self.interrupted.insert(topic)
                // The chat's newest message is marked for every device.
                if let marked = snapshot()["messages"].array?.first(where: { $0["topic"].string == topic && $0["interrupted"] == true }) {
                    event(["type": "edit", "message": marked])
                }
                value = [:]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "overview":
                value = overview()
            case "project_files":
                value = ["files": .array(Self.projectFiles)]
            case "trust_project", "approve_project_item", "start_declared":
                // As the worker: trust and approval take the hash shown, refused with `changed` otherwise.
                if let message = Self.decide(frame["action"].string ?? "", frame["args"]) {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": .string(message)])
                    return
                }
                value = [:]
                push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true, "value": value])
                event(["type": "project_files", "files": .array(Self.projectFiles)])
                return
            case "canvas":
                Self.take(sizes: frame["args"]["sizes"])
                Self.canvasReads += 1
                Self.exitedSent["canvas"] = frame["args"]["exited"] == true
                value = canvas(exited: frame["args"]["exited"] == true)
            case "canvas_move":
                // As the worker: saves where live windows were dropped, in whole cells.
                guard let moves = frame["args"]["moves"].array, !moves.isEmpty,
                    moves.allSatisfy({ $0["key"].string != nil && $0["x"].number != nil && $0["y"].number != nil })
                else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "canvas_move needs moves, each with a key and whole-cell x and y"])
                    return
                }
                let windows = canvasWindows(exited: frame["args"]["exited"] == true)
                let live = Set((windows + Self.notes(windows)).compactMap { $0["key"].string })
                Self.take(sizes: frame["args"]["sizes"])
                Self.exitedSent["canvas_move"] = frame["args"]["exited"] == true
                for move in moves where live.contains(move["key"].string ?? "") {
                    Self.placed[move["key"].string ?? ""] = (move["x"].int ?? 0, move["y"].int ?? 0)
                }
                Self.canvasMoves += 1
                value = [:]
            case "canvas_color":
                // As the worker: a live project takes another of the 12 colors.
                let project = frame["args"]["project"].string ?? ""
                guard let color = frame["args"]["color"].int, (0...11).contains(color) else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "canvas_color needs a project and a color from 0 to 11"])
                    return
                }
                if canvasWindows().contains(where: { $0["project"].string == project && $0["exited"] != true }) {
                    Self.projectColors[project] = UInt32(color)
                }
                value = [:]
            case "canvas_tidy":
                Self.exitedSent["canvas_tidy"] = frame["args"]["exited"] == true
                tidy(canvasWindows())
                value = [:]
            case "screens":
                guard let list = frame["args"]["topics"].array, list.count <= 24 else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "screens takes at most 24 topics"])
                    return
                }
                value = screens(list)
            case "mute":
                // As the server: the chat's topic event follows the answer.
                let topic = frame["args"]["topic"].string ?? ""
                let muted = frame["args"]["muted"].bool == true
                if muted { Self.muted.insert(topic) } else { Self.muted.remove(topic) }
                value = ["conversation_key": .string("conv-\(topic)"), "muted": .bool(muted)]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "keep":
                // As the server: by chat or by conversation key; a chat's topic event follows the answer.
                let topic = frame["args"]["topic"].string
                let key = topic.map(Self.conversationKey) ?? frame["args"]["conversation_key"].string ?? ""
                let kept = frame["args"]["kept"].bool == true
                if topic == "t-master" {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "The Master is never deleted automatically"])
                    return
                }
                if kept { Self.kept.insert(key) } else { Self.kept.remove(key) }
                value = ["conversation_key": .string(key), "kept": .bool(kept)]
                if let topic { renamed = snapshot()["topics"].array?.first { $0["id"].string == topic } }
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
        case "get_message":
            // As the server: the message as it is now, to this connection alone and without `seq`.
            let id = frame["id"].string ?? ""
            Self.copyRequests.append(id)
            var copy: [String: JSON] = ["type": "message_copy", "topic": frame["topic"], "id": .string(id)]
            if let message = Self.copies[id] { copy["message"] = message }
            push(.object(copy))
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
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: UInt64(max(0, ends / 1000 - Date().timeIntervalSince1970) * 1e9))
            guard Self.timerEnds == ends, Self.timerState == "running" else { return }
            Self.timerState = "done"
            self.event(["type": "edit", "message": Self.restTimer()])
        }
    }

    /// The coach answers a set: working, then its reply, then an alert when the rest is over.
    private func coach(after text: String) {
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

    private func now() -> JSON { .number((Date().timeIntervalSince1970 * 1000).rounded()) }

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
                    "same": [.string("\(progress)-\(step)")], "plan_unchanged": true, "edited": now(),
                ])
            }
            running["tools"] = [["name": "Bash", "detail": .string("cargo test step \(step)")]]
            event(["type": "topic", "topic": .object(running)])
            try? await Task.sleep(nanoseconds: UInt64(interval * 1e9))
        }
    }

    /// Starting agents and managers and changing teams, with the worker's
    /// refusals. A new agent's chat appears a moment later (MUX_SLOW seconds
    /// if set), before the answer, as a manager's does once it took its brief;
    /// a request saying "nobrief" leaves it unbriefed, and a manager whose
    /// agent stopped is not told.
    private func team(_ frame: JSON) {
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
            let project = args["project"].string ?? ""
            let groups = ["muxscope": "g-mux", "shop": "g-shop", "muxscope-master": "g-master", "peak-coach": "g-coach"]
            let manager = args["manager"] == true
            Self.lastCreate = args
            if let effort = args["effort"].string,
                let provider = Self.launchOptions["providers"].array?.first(where: {
                    $0["provider"].string == (args["provider"].string ?? Self.launchOptions["default_provider"].string)
                }),
                !(provider["efforts"].array ?? []).contains(.string(effort))
            {
                return refuse("\(provider["provider"].string ?? "") takes no effort \(effort)")
            }
            // Named for what it runs on, so a run shows the choices arrived.
            let ran = [args["model"].string, args["effort"].string].compactMap { $0 }
            let named = ran.isEmpty ? "New agent" : "New agent (\(ran.joined(separator: ", ")))"
            if !manager && !members.isEmpty { return refuse("Only a manager starts with a team") }
            // A received shared project's group, for a Collaborator of its share.
            let group = args["group"].string ?? groups[project] ?? Self.newGroups[project] ?? "g-\(project)"
            let shared = args["group"].string != nil
            let id = "t-new-\(Int64(Date().timeIntervalSince1970 * 1000))"
            let briefed = !(args["task"].string ?? "").contains("nobrief")
            let delay = Double(ProcessInfo.processInfo.environment["MUX_SLOW"] ?? "") ?? 1.5
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: UInt64(delay * 1_000_000_000))
                if shared {
                    MockSharing.shared.adopt(id, title: named, group: group)
                } else if groups[project] == nil && Self.newGroups[project] == nil {
                    Self.newGroups[project] = group
                    self.event(["type": "group", "group": ["id": .string(group), "name": .string(project)]])
                }
                Self.created.append((id, manager ? "\(project.capitalized) manager" : named, group))
                if manager {
                    for (lead, team) in Self.teams { Self.teams[lead] = team.filter { !members.contains($0) } }
                    Self.teams[id] = members
                    if case .object(let choices) = args["team"] { Self.teamChoices[id] = choices }
                }
                topics([id] + members)
                var value: [String: JSON] = ["conversation_key": key(id), "briefed": .bool(manager && briefed)]
                if manager && !briefed { value["brief_error"] = "The agent did not take input within 30 seconds" }
                // A first message goes once the agent takes input, as the worker sends it.
                if !manager, args["prompt"].string?.isEmpty == false { value["prompted"] = true }
                answer(.object(value))
            }
        case "assign":
            let manager = args["manager"].string ?? ""
            if manager == "t-master" { return refuse("The Master is never a manager") }
            if members.contains(manager) { return refuse("An agent cannot manage itself") }
            // The worker refuses a cycle: a member may not be above its new manager.
            var above = manager
            var seen: Set<String> = []
            while let lead = Self.teams.first(where: { $0.value.contains(above) })?.key, seen.insert(lead).inserted {
                if members.contains(lead) { return refuse("That would make a team that manages itself") }
                above = lead
            }
            let before = Self.teams.filter { $0.value.contains(where: members.contains) }.map(\.key)
            for (lead, team) in Self.teams { Self.teams[lead] = team.filter { !members.contains($0) } }
            Self.teams[manager, default: []] += members
            let told = !Self.stopped.contains(manager)
            var value: [String: JSON] = ["manager": key(manager), "members": .array(members.map(key)), "notified": .bool(told)]
            if !told { value["notice_error"] = "The agent is not running" }
            answer(.object(value))
            topics([manager] + before + members)
        case "release":
            let chats = (args["topics"].array ?? []).compactMap(\.string)
            var released: [String] = [], dismissed: [String] = [], changed: [String] = []
            // As the worker: a member leaves its team, a sub-manager keeping its
            // own; a manager in no team is dismissed.
            for chat in chats {
                if let lead = Self.teams.first(where: { $0.value.contains(chat) })?.key {
                    Self.teams[lead]?.removeAll { $0 == chat }
                    released.append(chat)
                    changed += [chat, lead]
                } else if let team = Self.teams.removeValue(forKey: chat) {
                    dismissed.append(chat)
                    changed += [chat] + team
                }
            }
            answer([
                "released": .array(released.map(key)), "dismissed": .array(dismissed.map(key)), "notified": true,
            ])
            topics(changed)
        default:
            break
        }
    }

    /// A manager's team model and effort, with the worker's refusals: a chat
    /// that manages no team, a provider not launchable, an effort it lacks,
    /// and, standing in for one the provider would not take, a typed model
    /// named "unknown-model". A pair with neither part clears the provider's.
    private func teamChoice(_ frame: JSON) {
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
            if let effort = args["effort"].string, !(provider["efforts"].array ?? []).contains(.string(effort)) {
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

    private func next() -> String {
        nextId += 1
        return String(UInt64(Date().timeIntervalSince1970 * 1000) * 1000 + nextId % 1000)
    }

    /// A chat's topic as the snapshot has it now, for its topic event.
    func topicJSON(_ id: String) -> JSON? {
        snapshot()["topics"].array?.first { $0["id"].string == id }
    }

    /// A new live message in a chat, as the router sends it.
    func emitMessage(topic: String, from: String, text: String, extra: [String: JSON] = [:]) {
        let ts = (Date().timeIntervalSince1970 * 1000).rounded()
        var message: [String: JSON] = [
            "id": .string(next()), "topic": .string(topic), "from": .string(from), "ts": .number(ts), "kind": "text",
            "format": "plain", "text": .string(text),
        ]
        for (key, value) in extra { message[key] = value }
        event(["type": "message", "message": .object(message)])
    }

    /// What the router says of a voice note for an agent awaiting approval.
    static let approvalVoiceRefusal =
        "The agent is waiting on an approval. The voice prompt was not submitted; Retry once it is answered."

    /// A refusal as the server sends it: the outcome alone, then with why.
    func refuse(_ topic: JSON, _ id: String, _ reason: String) {
        event(["type": "outcome", "topic": topic, "id": .string(id), "outcome": "rejected"])
        event(["type": "outcome", "topic": topic, "id": .string(id), "outcome": "rejected", "reason": .string(reason)])
    }

    func event(_ frame: JSON) {
        guard case .object(var object) = frame else { return }
        seq += 1
        object["seq"] = .number(Double(seq))
        push(.object(object))
    }

    func push(_ frame: JSON) {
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

    /// The media chat's videos, by blob, as files under MUX_MEDIA.
    static let videoFiles = [
        "m-vid-intro": "h264.mp4", "m-vid-portrait": "portrait.mov",
        "m-aud-soft": "tiny.wav", "m-aud-two": "tiny.mp3", "m-aud-long": "tiny.m4a",
        "m-sub-narration": "intro.narration.vtt", "m-sub-onscreen": "intro.onscreen.vtt",
    ]
    nonisolated(unsafe) static var mediaRequests = 0
    /// `media` requests by blob, for tests.
    nonisolated(unsafe) static var mediaAsks: [String: Int] = [:]
    /// The one video tests serve for every video, in place of MUX_MEDIA.
    nonisolated(unsafe) static var mediaURL: String?
    /// Marked sends as they came, and switches tests use to refuse them.
    nonisolated(unsafe) static var markedSends: [JSON] = []
    nonisolated(unsafe) static var rejectsMarks = false
    nonisolated(unsafe) static var failsMarks = false
    /// Spoken notes by blob: those sent, and a seeded one read from MUX_AUDIO.
    nonisolated(unsafe) static var voiceData: [String: Data] = {
        guard let path = ProcessInfo.processInfo.environment["MUX_AUDIO"], let data = FileManager.default.contents(atPath: path) else {
            return [:]
        }
        return ["b-spoken-1": data]
    }()
    static let mediaRefs: [String: JSON] = [
        // The intro comes with its narration and on-screen text tracks.
        "m-vid-intro": [
            "id": "m-vid-intro", "mime": "video/mp4", "size": 2_455_647, "width": 1280, "height": 720, "duration_ms": 6000, "file_name": "intro.mp4",
            "subtitles": [
                ["id": "m-sub-narration", "file_name": "intro.narration.srt", "role": "narration", "label": "Narration", "cues": 3],
                ["id": "m-sub-onscreen", "file_name": "intro.onscreen.vtt", "role": "onscreen", "label": "On-screen text", "language": "en", "cues": 3],
            ],
        ],
        "m-vid-portrait": ["id": "m-vid-portrait", "mime": "video/quicktime", "size": 1_642_491, "width": 720, "height": 1280, "duration_ms": 4000, "file_name": "portrait.mov"],
        "m-vid-gone": ["id": "m-vid-gone", "mime": "video/mp4", "size": 900_000, "width": 1280, "height": 720, "duration_ms": 9000, "file_name": "draft.mp4"],
        // An agent's audio files: samples for the cut, one no longer kept.
        "m-aud-soft": ["id": "m-aud-soft", "mime": "audio/wav", "size": 4044, "duration_ms": 250, "file_name": "whoosh-1.wav"],
        "m-aud-two": ["id": "m-aud-two", "mime": "audio/mpeg", "size": 864, "duration_ms": 250, "file_name": "whoosh-2.mp3"],
        "m-aud-long": ["id": "m-aud-long", "mime": "audio/mp4", "size": 1732, "duration_ms": 250, "file_name": "whoosh-3-with-a-long-tail.m4a"],
        "m-aud-gone": ["id": "m-aud-gone", "mime": "audio/flac", "size": 0, "duration_ms": 900, "file_name": "whoosh-old.flac"],
        "m-img-hero": ["id": "m-img-hero", "mime": "image/png", "size": 100, "width": 1500, "height": 1000, "file_name": "hero.png"],
        "m-img-frame": ["id": "m-img-frame", "mime": "image/png", "size": 100, "width": 1500, "height": 1000, "file_name": "frame.png"],
        "m-img-plot": ["id": "m-img-plot", "mime": "image/png", "size": 100, "width": 1500, "height": 1000, "file_name": "plot.png"],
    ]

    static func mediaPhoto(_ blob: String) -> Data {
        let size = CGSize(width: 1500, height: 1000)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        return UIGraphicsImageRenderer(size: size, format: format).pngData { context in
            let colors: [String: UIColor] = ["m-img-hero": .systemTeal, "m-img-frame": .systemIndigo, "m-img-plot": .darkGray]
            (colors[blob] ?? .systemGray).setFill()
            context.fill(CGRect(origin: .zero, size: size))
            UIColor.white.setFill()
            switch blob {
            case "m-img-plot":
                for index in 0..<10 {
                    let height = CGFloat(120 + (index * 73) % 600)
                    context.fill(CGRect(x: 150 + CGFloat(index) * 120, y: 900 - height, width: 80, height: height))
                }
            default:
                context.fill(CGRect(x: 120, y: 120, width: 700, height: 110))
                context.cgContext.fillEllipse(in: CGRect(x: 850, y: 350, width: 450, height: 450))
            }
        }
    }

    /// Keeps a marked send's pictures where a test can look at them, and says what came.
    static func keepMarked(_ frame: JSON) {
        let folder = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("marked", isDirectory: true)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let pictures = frame["attachments"].array ?? []
        for (index, picture) in pictures.enumerated() {
            if let data = Data(base64Encoded: picture["data"].string ?? "") {
                try? data.write(to: folder.appendingPathComponent("\(frame["client_id"].string ?? "c")-\(index).jpg"))
            }
        }
        let numbers = pictures.map { ($0["marks"].array ?? []).compactMap(\.number).map { Int($0) } }
        FileHandle.standardError.write(Data("MOCK marks: \(frame["marks"].array?.count ?? 0) marks, pictures \(numbers), reply_to \(frame["reply_to"].string ?? "-"), folder \(folder.path)\n".utf8))
        FileHandle.standardError.write(Data("MOCK marks json: \(frame["marks"])\n".utf8))
    }

    static func topic(_ id: String, _ title: String, _ state: String, group: String, master: Bool = false) -> JSON {
        var topic: [String: JSON] = [
            "id": .string(id), "title": .string(names[id] ?? title), "state": .string(stopped.contains(id) ? "exited" : state),
            "group": .string(group),
            "master": .bool(master), "manager": .bool(teams[id] != nil), "read": "0", "created_ms": 0,
            "muted": .bool(muted.contains(id)), "kept": false, "reload_pending": false,
        ]
        if let manager = teams.first(where: { $0.value.contains(id) })?.key { topic["managed_by"] = .string(manager) }
        if interrupted.contains(id), topic["state"] == "running" { topic["state"] = "idle" }
        topic["avatar"] = pictures[id]
        if running.contains(id) { topic["state"] = "running" }
        if topic["state"] == "running" { topic["tools"] = tools[id] }
        // Cart totals and Deploy reload for the admin's new tools once idle.
        if ["t-thinking", "t-approval"].contains(id), ["running", "question", "approval"].contains(topic["state"]?.string ?? "") {
            topic["reload_pending"] = true
        }
        if let pins = pins[id], !pins.isEmpty { topic["pins"] = .array(pins) }
        topic["machine"] = machines[id]
        topic["declared"] = declaredChats[id].map { ["folder": .string(Self.shopFolder), "id": .string($0), "paused": false] }
        for (key, value) in MockSharing.shared.fields(id, group: group) { topic[key] = value }
        return withKeep(.object(topic))
    }

    /// The anchor of Fix flaky tests' findings, the reply Release lead links.
    static let findingsAnchor = "f1d1f1d1f1d1f1d1"

    /// A reference link to a conversation, or to one reply in it.
    static func link(_ conversation: String, reply: String? = nil) -> String {
        "muxscope://conversation/\(SHA256Hex.of(conversation).prefix(32))" + (reply.map { "/reply/\($0)" } ?? "")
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
        let groups: [JSON] = [
            ["id": "g-mux", "name": "muxscope"], ["id": "g-shop", "name": "shop"],
            ["id": "g-master", "name": "muxscope-master"], ["id": "g-coach", "name": "peak-coach"],
            ["id": "g-groceries", "name": "groceries"], ["id": "g-legacy", "name": "legacy"],
        ] + Self.newGroups.sorted { $0.key < $1.key }.map { ["id": .string($0.value), "name": .string($0.key)] }
        var topics: [JSON] = []
        topics.append(Self.topic("t-master", "Master", "idle", group: "g-master", master: true))
        topics.append(Self.topic("t-running", "Fix flaky tests", "running", group: "g-mux"))
        topics.append(Self.topic("t-question", "Refactor", Self.asked.page == nil ? "running" : "question", group: "g-mux"))
        topics.append(Self.topic("t-starting", "Index rebuild", "starting", group: "g-mux"))
        topics.append(Self.topic("t-docs", "Docs pass", "exited", group: "g-mux"))
        topics.append(Self.topic("t-approval", "Deploy", "approval", group: "g-shop"))
        // Thinking after a call: the call stays, done.
        topics.append(Self.topic("t-thinking", "Cart totals", "running", group: "g-shop"))
        topics.append(Self.topic("t-coach", "Training coach", "idle", group: "g-coach"))
        topics.append(Self.topic("t-media", "Site intro", "idle", group: "g-shop"))
        topics.append(Self.topic("t-lead", "Release lead", "idle", group: "g-mux"))
        // A member with a long name, as History shows it.
        topics.append(Self.topic("t-checklist", "Review the release checklist and notes", "idle", group: "g-mux"))
        topics.append(Self.topic("t-boss", "Review team agents and await requests", "running", group: "g-mux"))
        topics.append(Self.topic("t-notes", "Wire the release notes into the docs site", "running", group: "g-mux"))
        topics.append(Self.topic("t-audit", "Audit the voice limit across every client", "idle", group: "g-mux"))
        topics.append(Self.topic("t-store", "Storefront lead", "idle", group: "g-shop"))
        topics.append(Self.topic("t-checkout", "Checkout lead", "running", group: "g-shop"))
        topics.append(Self.topic("t-banner", "Holiday banner", "idle", group: "g-shop"))
        topics.append(Self.topic("t-payments", "Payment retries", "running", group: "g-shop"))
        topics.append(Self.topic("t-tax", "Tax rules", "idle", group: "g-shop"))
        topics.append(Self.topic("t-grocery", "Grocery list", "idle", group: "g-groceries"))
        topics.append(Self.topic("t-pantry", "Pantry check", "exited", group: "g-groceries"))
        // A project whose only conversation ended.
        topics.append(Self.topic("t-legacy", "Old migration", "exited", group: "g-legacy"))
        for agent in Self.created {
            var topic = Self.topic(agent.id, agent.title, "idle", group: agent.group)
            if case .object(var object) = topic {
                object["created_ms"] = .number(Double(agent.id.split(separator: "-").last ?? "") ?? 0)
                topic = .object(object)
            }
            topics.append(topic)
        }
        let plan: JSON = [
            "title": "Todo", "done": 1, "total": 3,
            "phases": [["name": "Fix", "items": [
                ["text": "Reproduce", "status": "done"], ["text": "Fix race", "status": "active"], ["text": "Verify", "status": "pending"],
            ]]],
        ]
        let chart: JSON = ["id": "b-chart", "mime": "image/png", "size": 100, "width": 3000, "height": 2000]
        let findings = "## Findings\nThe `retry` helper races.\n\n```rust\nfn retry() -> Result<()> {\n    Ok(())\n}\n```\n- one\n- two"
        var messages: [JSON] = []
        messages.append(message(1, "t-master", "agent", 1, "Good morning. Two agents need you.", ["format": "markdown"]))

        messages.append(message(2, "t-running", "owner", 2, "Run the suite and fix flakes"))
        messages.append(message(3, "t-running", "agent", 3, findings, ["format": "markdown", "anchor": .string(Self.findingsAnchor)]))
        let responses: JSON = [
            "I'll reproduce the flake first by running the scheduler tests in a loop.",
            "**Tracing the race**\n\nThe retry helper re-arms the lease timer before the previous attempt released it, so a slow run overlaps the next. Holding the timer until the attempt settles should close the window.",
            "It fails about one run in five: the **retry** helper races the lease timer. Fixing that now.",
        ]
        messages.append(message(
            4, "t-running", "agent", 4, "", ["format": "progress", "responses": responses, "thinking": [1], "plan": plan]))
        // A voice note from the owner, then the question it led to.
        messages.append(message(
            18, "t-question", "owner", 4.5, "",
            ["kind": "voice", "transcript": "Wire the cache into the reads, whichever backend keeps it simple",
             "blobs": [["id": "b-voice-refactor", "mime": "audio/mp4", "size": 24000, "duration": 6]], "outcome": "accepted"]))
        // Its question, as the router keeps it: the first page, then whatever answering it brought.
        if Self.asked.messages.isEmpty {
            Self.asked.messages = [Self.refactorMenu(
                id: String(UInt64(base + 5 * 60_000) * 1000 + 5), ts: base + 5 * 60_000, page: 0)]
        }
        messages += Self.asked.messages
        // A prompt the worker refused while Deploy waited on its approval, with why.
        messages.append(message(
            90, "t-approval", "owner", 5.5, "Push the release tag too",
            ["outcome": "rejected", "reason": "The agent is waiting on an approval. Nothing was sent; send it again once it is answered."]))
        messages.append(message(6, "t-approval", "agent", 6, "Agent needs approval. Review and approve only in its provider terminal; messaging cannot approve or bypass it."))
        messages.append(message(7, "t-running", "agent", 3.5, "", ["kind": "image", "blobs": [chart]]))
        // Videos and photos an agent sent, an album mixing both, and the owner's marks on it.
        let refs = Self.mediaRefs
        messages.append(message(
            39, "t-media", "agent", 0.5, "An earlier cut, from before the restart.",
            ["format": "markdown", "history": true, "blobs": [refs["m-vid-gone"]!]]))
        messages.append(message(30, "t-media", "owner", 1, "Make a short intro video and a hero image for the landing page", ["outcome": "accepted"]))
        messages.append(message(31, "t-media", "agent", 1.5, "Here is the new **intro**.", ["format": "markdown"]))
        messages.append(message(32, "t-media", "agent", 1.6, "", ["kind": "video", "blobs": [refs["m-vid-intro"]!]]))
        messages.append(message(33, "t-media", "agent", 2, "And the hero image, a portrait cut, and a still:", ["format": "markdown"]))
        messages.append(message(
            34, "t-media", "agent", 2.1, "", ["kind": "album", "blobs": [refs["m-img-hero"]!, refs["m-vid-portrait"]!, refs["m-img-frame"]!]]))
        let album = String(UInt64(base + 2.1 * 60_000) * 1000 + 34)
        let marks: [JSON] = [
            ["number": 1, "blob": "m-img-hero", "note": "The headline is too close to the edge",
             "rect": ["x": .number(0.06), "y": .number(0.09), "w": .number(0.51), "h": .number(0.17)]],
            ["number": 2, "blob": "m-vid-portrait", "note": "This logo should fade in, not pop", "at_ms": 1000,
             "stroke": ["width": .number(0.04), "points": [[.number(0.2), .number(0.3)], [.number(0.5), .number(0.35)], [.number(0.7), .number(0.5)]]]],
            ["number": 3, "blob": "m-vid-portrait", "note": "Slow this part down", "start_ms": 2000, "end_ms": 3200],
        ]
        messages.append(message(
            35, "t-media", "owner", 3, "Close. Fix these and send it again.",
            ["reply_to": .string(album), "marks": .array(marks), "marked": [refs["m-img-hero"]!, refs["m-vid-portrait"]!],
             "outcome": "accepted", "history": true]))
        messages.append(message(36, "t-media", "agent", 3.5, "Fixed all three. Here is the plot of the timings:", ["format": "markdown"]))
        messages.append(message(37, "t-media", "agent", 3.6, "", ["kind": "image", "blobs": [refs["m-img-plot"]!]]))
        // A live marked reply: a box and a highlight on the plot, and a frame of the intro.
        let plot = String(UInt64(base + 3.6 * 60_000) * 1000 + 37)
        let liveMarks: [JSON] = [
            ["number": 1, "blob": "m-vid-intro", "note": "Hold this frame longer", "at_ms": 2500],
            ["number": 2, "blob": "m-img-plot", "note": "This bar looks wrong",
             "rect": ["x": .number(0.38), "y": .number(0.3), "w": .number(0.12), "h": .number(0.62)]],
            ["number": 3, "blob": "m-img-plot", "note": "Label the axis",
             "stroke": ["width": .number(0.03), "points": [[.number(0.08), .number(0.95)], [.number(0.5), .number(0.94)], [.number(0.92), .number(0.95)]]]],
        ]
        messages.append(message(
            38, "t-media", "owner", 4, "Nearly there.",
            ["reply_to": .string(plot), "marks": .array(liveMarks), "marked": [refs["m-vid-intro"]!, refs["m-img-plot"]!],
             "outcome": "accepted", "client_id": "c-live-marks",
             "spoken": [["mark": 1, "blob": ["id": "b-spoken-1", "mime": "audio/mp4", "size": 18000, "duration": 3],
                         "transcript": "Hold it until the logo has settled."]]]))
        // A reply with audio samples, one each message after its text, then the reply read aloud.
        messages.append(message(39, "t-media", "agent", 4.5, "Four whooshes for the cut at 0:04:", ["format": "markdown"]))
        for (index, (blob, label)) in [("m-aud-soft", "soft"), ("m-aud-two", ""), ("m-aud-long", "the long one"), ("m-aud-gone", "")].enumerated() {
            messages.append(message(40 + index, "t-media", "agent", 4.51 + Double(index) / 100, label, ["kind": "audio", "blobs": [refs[blob]!]]))
        }
        messages.append(message(
            44, "t-media", "agent", 4.6, "",
            ["kind": "speech", "blobs": [["id": "b-spoken-1", "mime": "audio/mp4", "size": 18000, "duration": 3]]]))
        // The owner's suggestions on the intro's narration and on-screen text.
        let intro = String(UInt64(base + 1.6 * 60_000) * 1000 + 32)
        let cueMarks: [JSON] = [
            ["number": 1, "blob": "m-vid-intro", "track": "m-sub-narration", "cue": 1, "cue_edit": "change", "start_ms": 0, "end_ms": 2000,
             "suggest": "Most of them never drove one.", "note": ""],
            ["number": 2, "blob": "m-vid-intro", "track": "m-sub-narration", "cue": 3, "cue_edit": "remove", "start_ms": 4200, "end_ms": 6000,
             "note": "too much"],
            ["number": 3, "blob": "m-vid-intro", "track": "m-sub-narration", "cue": 3, "cue_edit": "add", "at_ms": 5200, "suggest": "Link in bio.", "note": ""],
            ["number": 4, "blob": "m-vid-intro", "track": "m-sub-onscreen", "cue": 1, "cue_edit": "change", "start_ms": 0, "end_ms": 1500,
             "suggest": "40% OFF", "note": ""],
            ["number": 5, "blob": "m-vid-intro", "track": "m-sub-narration", "cue": 2, "start_ms": 2000, "end_ms": 4200,
             "note": "different footage under this line"],
        ]
        messages.append(message(
            45, "t-media", "owner", 4.8, "Tighten the script",
            ["reply_to": .string(intro), "marks": .array(cueMarks), "marked": [refs["m-vid-intro"]!], "outcome": "accepted"]))
        // Prompts as the worker tracked them: read, dropped (Escape in its
        // terminal), and one still waiting behind the running turn.
        messages.append(message(
            16, "t-thinking", "owner", 6, "Some cart totals are a cent off. Find out why.",
            ["outcome": "accepted", "receipt": "read"]))
        messages.append(message(
            22, "t-thinking", "owner", 6.2, "Check the tax rounding too",
            ["outcome": "accepted", "receipt": "dropped"]))
        messages.append(message(
            23, "t-thinking", "owner", 6.3, "Then add a test for three items at 3.335",
            ["outcome": "accepted", "receipt": "waiting"]))
        messages.append(message(
            17, "t-thinking", "agent", 6.5, "",
            ["format": "progress",
             "responses": [
                 "Checking how the totals are rounded.",
                 "**Weighing the rounding**\n\nEach line price is rounded before the lines are summed, so three items at 3.335 come to 10.02 rather than 10.01. Rounding once, at the end, would match the receipts.",
             ],
             "thinking": [1]]))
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
        // The manager's relay links the reply it sums up, a chat only history
        // names, and a reply this device no longer holds.
        let findingsLink = Self.link("conv-running", reply: Self.findingsAnchor)
        let docsLink = Self.link("conv-docs")
        let goneLink = Self.link("conv-running", reply: "00000000000000aa")
        // Prompts the owner did not send: the relay's team update to the manager,
        // the manager's brief to its member, a schedule's run, and a dictation.
        let update = [
            "**Fix flaky tests** finished a turn: the retry helper re-arms the lease timer before the last attempt released it; see [its findings](\(findingsLink)).",
            "**Deploy** asks for approval to push the release.",
            "**Docs pass** ended after starting the refactor ([its chat](\(docsLink))).",
            "Nothing else changed since the last update. Reply here to tell either of them what to do next, or leave them be.",
        ].joined(separator: "\n\n")
        messages.append(message(
            22, "t-lead", "owner", 2.2, update,
            ["format": "markdown", "origin": ["kind": "worker", "name": "Team update"],
             "refs": [["link": .string(findingsLink), "topic": "t-running", "anchor": .string(Self.findingsAnchor)], ["link": .string(docsLink)]]]))
        messages.append(message(
            23, "t-running", "owner", 1.5, "Find why the scheduler tests flake and fix it. Report back to me when it's green.",
            ["format": "markdown", "origin": ["kind": "agent", "name": "Release lead", "topic": "t-lead"]]))
        messages.append(message(
            24, "t-coach", "owner", -1, "Plan today's session from the log.",
            ["format": "markdown", "origin": ["kind": "schedule", "name": "morning-training"]]))
        messages.append(message(
            25, nil, "owner", 7.5, "What needs me this morning?",
            ["format": "markdown", "origin": ["kind": "dictation"]]))
        messages.append(message(
            21, "t-lead", "agent", 2.5,
            "**Fix flaky tests** is on the retry race: [its findings](\(findingsLink)). **Deploy** waits for your approval to push the release.\n\n[Docs pass](\(docsLink)) started the refactor; [the first try](\(goneLink)) is gone.",
            ["format": "markdown", "anchor": "1ead1ead1ead1ead",
             "refs": [
                ["link": .string(findingsLink), "topic": "t-running", "anchor": .string(Self.findingsAnchor)],
                ["link": .string(docsLink)],
                ["link": .string(goneLink), "topic": "t-running", "anchor": "00000000000000aa"],
             ]]))
        messages.append(message(8, nil, "agent", 8, "Muxscope is connected."))
        // Docs pass ended after starting Refactor.
        messages.append(message(19, "t-docs", "owner", -2_880, "Go through the docs and fix anything out of date."))
        messages.append(message(25, "t-grocery", "owner", 7.5, "Add oat milk and eggs to the list."))
        messages.append(message(26, "t-grocery", "agent", 8, "Added **oat milk** and **eggs**. The list has 12 items.", ["format": "markdown"]))
        messages.append(message(27, "t-pantry", "owner", -600, "What is running low in the pantry?"))
        messages.append(message(28, "t-pantry", "agent", -598, "Rice, olive oil, and coffee are running low."))
        messages.append(message(
            20, "t-docs", "agent", -2_870,
            "The docs are current except the cache section, which needs code first, so I started **Refactor** to wire the cache.",
            ["format": "markdown"]))
        messages.append(message(95, "t-boss", "agent", 4, "The Video manager pushed its fixes; two members are still working."))
        for (index, text) in ["Linked the notes page.", "Built the docs.", "Fixed two anchors.", "Waiting on the changelog."].enumerated() {
            messages.append(message(96 + index, "t-notes", "agent", 3.5 + Double(index) * 0.1, text))
        }
        // A muted member's unread messages: its row counts them, its project's total does not.
        for (index, text) in ["Checked the changelog.", "Release notes drafted.", "Two links in the notes are dead."].enumerated() {
            messages.append(message(90 + index, "t-checklist", "agent", 3 + Double(index) * 0.2, text))
        }
        var snapshot: [String: JSON] = ["type": "snapshot", "epoch": "mock", "device": "mock-device"]
        snapshot["features"] = [
            "personal_hub": true, "narration": .bool(ProcessInfo.processInfo.environment["MUX_NARRATION"] != nil),
            "narration_rewrite": false,
            // `-UITestVoiceLimit 8`: voice notes stop and send after 8 seconds.
            "voice_max_seconds": .number(Double(UITestScenario.argument("-UITestVoiceLimit").flatMap(Int.init) ?? 900)),
            // MUX_NO_TRANSCRIPTION or `-UITestNoTranscription`: Muxscope transcribes nothing, so the app offers no voice.
            "transcription": .bool(
                ProcessInfo.processInfo.environment["MUX_NO_TRANSCRIPTION"] == nil
                    && !ProcessInfo.processInfo.arguments.contains("-UITestNoTranscription")),
        ]
        snapshot["queues"] = .array(MockSocket.queues.map { topic, items in
            ["topic": .string(topic), "items": .array(items.map(JSON.object)), "paused": false]
        })
        snapshot["seq"] = .number(Double(seq))
        if MockProviders.on, case .object(var features) = snapshot["features"] {
            features["providers"] = 1
            snapshot["features"] = .object(features)
        }
        if MockSharing.on, case .object(var features) = snapshot["features"] {
            features["admin"] = .bool(MockSharing.shared.admin)
            snapshot["features"] = .object(features)
        }
        let sharing = MockSharing.shared
        snapshot["groups"] = .array(groups.map { group in
            guard case .object(var object) = group, let machine = sharing.groupMachine(group["id"].string ?? "") else { return group }
            object["machine"] = machine
            return .object(object)
        } + sharing.groups)
        snapshot["topics"] = .array(topics + sharing.topics { Self.topic($0, $1, $2, group: $3) })
        var all = messages + sharing.messages(message)
        // As the plugin: an interrupted turn's chat keeps the mark on its newest message.
        for topic in Self.interrupted {
            let newest = all.indices.filter { all[$0]["topic"].string == topic }
                .max { (all[$0]["ts"].number ?? 0) < (all[$1]["ts"].number ?? 0) }
            if let index = newest, case .object(var marked) = all[index] {
                marked["interrupted"] = true
                all[index] = .object(marked)
            }
        }
        snapshot["messages"] = .array(all)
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
        // On demand, prompting the same agent each run: Fix flaky tests, since a webhook run replaced a deleted one.
        ["schedule": ["id": "flake-watch", "enabled": true, "reuse": true, "provider": "claude", "cwd": "/home/me/muxscope",
                      "tmux_session": "muxscope", "prompt": "Rerun the flaky suite and say what changed"],
         "recovery_needed": false,
         "conversation": ["provider": "claude", "session_id": "s-running", "conversation_key": "conv-running",
                          "since_ms": .number((Date().timeIntervalSince1970 - 7200) * 1000)],
         "last_outcome": ["status": "submitted", "at_ms": .number((Date().timeIntervalSince1970 - 3600) * 1000), "occurrence": "manual:4"]],
        // Kept in step with shop's muxscope.toml: read-only but for pause and run now.
        ["schedule": ["id": "file-5a1c0ffee123-nightly-review", "cron": "0 3 * * *", "timezone": "Europe/Athens", "enabled": true,
                      "new": true, "provider": "claude", "cwd": "/home/me/projects/shop", "tmux_session": "shop",
                      "prompt": "Review yesterday's merges.",
                      "source": ["kind": "file", "folder": "/home/me/projects/shop", "id": "nightly-review", "agent": "lead"]],
         "recovery_needed": false],
        ["schedule": ["id": "file-5a1c0ffee123-restock", "cron": "0 9 * * 1", "enabled": false, "reuse": true,
                      "provider": "codex", "cwd": "/home/me/projects/shop/backend", "tmux_session": "shop",
                      "prompt": "Check for outdated dependencies.",
                      "source": ["kind": "file", "folder": "/home/me/projects/shop", "id": "restock"]],
         "recovery_needed": false],
    ]
    private var history: [JSON] = [
        ["id": "flake-watch", "occurrence": "webhook:ci-failed:run-7", "status": "submitted",
         "started_ms": .number((Date().timeIntervalSince1970 - 7200) * 1000), "finished_ms": .number((Date().timeIntervalSince1970 - 7190) * 1000),
         "receipt": ["tmux_session": "muxscope", "replaced": ["session_id": "s-old", "reason": "deleted"]], "topic": "t-running"],
        ["id": "flake-watch", "occurrence": "manual:4", "status": "submitted",
         "started_ms": .number((Date().timeIntervalSince1970 - 3600) * 1000), "finished_ms": .number((Date().timeIntervalSince1970 - 3590) * 1000),
         "receipt": ["tmux_session": "muxscope"], "topic": "t-running"],
    ]

    /// Why a create or update is refused, as the scheduler checks it: exactly
    /// one timing and one target, and the same agent only with providers that resume.
    private func invalid(_ config: [String: JSON]) -> String? {
        let timings = [config["cron"]?.string != nil, config["at"]?.string != nil, config["on_demand"] == true]
        let targets = [config["new"] == true, config["reuse"] == true, config["session_id"]?.string != nil]
        if timings.filter({ $0 }).count != 1 { return "Give exactly one of cron, at, or on_demand" }
        if targets.filter({ $0 }).count != 1 { return "Give exactly one of new, reuse, or session_id" }
        if config["reuse"] == true, !["claude", "codex", "omp"].contains(config["provider"]?.string ?? "") {
            return "reuse works with omp, codex, and claude"
        }
        return nil
    }

    /// A schedule's prompt, by id, as its note on the canvas shows it.
    func prompt(_ id: String) -> String? {
        lock.withLock { schedules.first { $0["schedule"]?["id"].string == id }?["schedule"]?["prompt"].string }
    }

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
            let readOnly = index.map { schedules[$0]["schedule"]?["source"] != nil } == true
            switch action {
            case "list":
                // With the scheduler's next run and cron in words.
                value = ["running": true, "schedules": .array(schedules.map { record in
                    var record = record
                    let enabled = record["schedule"]?["enabled"] == true && record["recovery_needed"] != true
                    // On demand has no time of its own.
                    let timed = record["schedule"]?["cron"].string != nil || record["schedule"]?["at"].string != nil
                    record["next_run"] = enabled && timed ? .string(HubTime.stamp(Date().addingTimeInterval(3 * 3600))) : .null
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
                    if let problem = invalid(config) {
                        error = problem
                        break
                    }
                    // As the scheduler stores it: on demand has neither cron nor at.
                    config["on_demand"] = nil
                    config["enabled"] = true
                    schedules.append(["schedule": .object(config), "recovery_needed": false])
                }
            case "update" where readOnly, "delete" where readOnly:
                error = "read_only: its project's muxscope.toml keeps it; edit the file"
            case "update":
                if let index, case .object(var config) = args {
                    if let problem = invalid(config) {
                        error = problem
                        break
                    }
                    let old = schedules[index]["schedule"] ?? .null
                    config["on_demand"] = nil
                    config["enabled"] = old["enabled"].bool.map(JSON.bool) ?? true
                    // Another provider, folder, or target forgets the reused agent.
                    if config["reuse"] != true || config["provider"] != old["provider"] || config["cwd"] != old["cwd"] {
                        schedules[index]["conversation"] = nil
                    }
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
                // A reusing schedule keeps the agent its run started, even an uncertain one.
                if schedules[index]["schedule"]?["reuse"] == true, schedules[index]["conversation"] == nil {
                    schedules[index]["conversation"] = [
                        "provider": schedules[index]["schedule"]?["provider"] ?? "claude", "session_id": "s-running",
                        "conversation_key": "conv-running", "since_ms": at,
                    ]
                }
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

// MARK: The canvas, its screens, and the overview, as the worker prepares them

extension MockSocket {
    /// Where windows are, by key, as the worker keeps them.
    nonisolated(unsafe) static var placed: [String: (x: Int, y: Int)] = [:]
    /// How many `canvas_move` requests arrived, for tests.
    nonisolated(unsafe) static var canvasMoves = 0
    /// The heights the app draws windows at, by key, as its latest `sizes` said; the rest are 24.
    nonisolated(unsafe) static var heights: [String: Int] = [:]
    /// The latest `sizes` that arrived, and how many canvas reads did, for tests.
    nonisolated(unsafe) static var sizesSent: [JSON] = []
    nonisolated(unsafe) static var canvasReads = 0
    /// Whether the latest `canvas`, `canvas_move`, and `canvas_tidy` asked for every ended agent, for tests.
    nonisolated(unsafe) static var exitedSent: [String: Bool] = [:]

    /// Takes a request's `sizes`, kept to 8–400 rows.
    static func take(sizes: JSON) {
        let list = sizes.array ?? []
        sizesSent = list
        heights = Dictionary(
            list.compactMap { size in size["key"].string.map { ($0, min(400, max(8, size["h"].int ?? 24))) } },
            uniquingKeysWith: { _, last in last })
    }

    static func height(_ key: String) -> Int { heights[key] ?? window.h }
    /// The newest prompt sent to each chat, which its screen shows.
    nonisolated(unsafe) static var prompts: [String: String] = [:]
    static let screensSince = Date()
    static let providers = [
        "t-master": "claude", "t-running": "claude", "t-question": "omp", "t-starting": "omp", "t-approval": "omp",
        "t-thinking": "codex", "t-coach": "claude", "t-lead": "claude", "t-grocery": "claude", "t-pantry": "claude",
    ]
    /// Which window, or schedule's note, started which, by key: the weekly
    /// report started Docs pass, which ended after starting Refactor.
    static let parents = [
        "conv-t-running": "conv-t-master", "conv-t-approval": "conv-t-master", "conv-t-coach": "conv-t-master",
        "conv-t-thinking": "conv-t-approval", "proc-b1-48211-7731": "conv-t-running",
        "conv-t-question": "conv-docs", "conv-docs": "note:weekly-report:muxscope",
    ]
    /// What ended conversations without a chat last said, as their windows show it.
    static let endedPeeks: [String: [(owner: Bool, text: String, hours: Double)]] = [
        "conv-coach": [
            (true, "Plan this week's sessions.", 27),
            (false, "Three sessions: Monday, Wednesday, and Friday. The plan is pinned to the coach's chat.", 26),
        ],
        "conv-tesla": [(false, "Deliveries rose 6% on the quarter; the summary is in the research notes.", 72)],
    ]

    /// Every conversation, as the server lists it: clean titles, live first, running leading.
    static func history(now: Double) -> [JSON] {
        let entries: [JSON] = [
            ["id": "h-1", "title": "Fix flaky tests", "provider": "claude", "project": "muxscope",
             "state": "running", "updated_ms": .number(now - 60_000), "topic": "t-running", "conversation_key": "conv-running", "kept": false],
            ["id": "h-2", "title": "Refactor", "provider": "omp", "project": "muxscope",
             "state": "question", "updated_ms": .number(now - 300_000), "topic": "t-question", "conversation_key": "conv-refactor", "kept": false],
            // An agent still starting: no activity yet.
            ["id": "h-5", "title": "Index rebuild", "provider": "claude", "project": "muxscope",
             "state": "starting", "updated_ms": 0, "topic": "t-starting", "conversation_key": "conv-starting", "kept": false],
            ["id": "h-3", "title": "Personal coach", "provider": "claude", "project": "peak-coach", "state": "exited",
             "updated_ms": .number(now - 86_400_000), "conversation_key": "conv-coach", "kept": false],
            ["id": "h-4", "title": "Tesla news research", "provider": "claude", "project": "xdealer", "state": "exited",
             "updated_ms": .number(now - 3 * 86_400_000), "conversation_key": "conv-tesla", "kept": false],
            // Release lead's team: the manager, and its member in another project.
            ["id": "h-9", "title": "Release lead", "provider": "claude", "project": "muxscope", "state": "idle",
             "updated_ms": .number(now - 180_000), "topic": "t-lead", "conversation_key": "conv-t-lead", "kept": false],
            ["id": "h-11", "title": "Review the release checklist and notes", "provider": "claude", "project": "muxscope",
             "state": "idle", "updated_ms": .number(now - 200_000), "topic": "t-checklist", "conversation_key": "conv-t-checklist",
             "kept": false],
            ["id": "h-10", "title": "Deploy", "provider": "omp", "project": "shop", "state": "approval",
             "updated_ms": .number(now - 240_000), "topic": "t-approval", "conversation_key": "conv-t-approval", "kept": false],
            ["id": "h-6", "title": "Docs pass", "provider": "claude", "project": "muxscope", "state": "exited",
             "updated_ms": .number(now - 2 * 86_400_000), "topic": "t-docs", "conversation_key": "conv-docs", "kept": false],
            ["id": "h-7", "title": "Grocery list", "provider": "claude", "project": "groceries", "state": "idle",
             "updated_ms": .number(now - 120_000), "topic": "t-grocery", "conversation_key": "conv-t-grocery", "kept": false,
             "machine": machines["t-grocery"]!],
            ["id": "h-8", "title": "Pantry check", "provider": "claude", "project": "groceries", "state": "exited",
             "updated_ms": .number(now - 10 * 3_600_000), "topic": "t-pantry", "conversation_key": "conv-t-pantry", "kept": false,
             "machine": machines["t-pantry"]!],
        ]
        return entries.filter { !MockSocket.deleted.contains($0["id"].string ?? "") }.map(withKeep)
    }

    /// Ended conversations on the board: every one that started a window on
    /// it, and those that started them, so each chain is whole; with `all`,
    /// every one in history too.
    static func endedWindows(_ live: [JSON], all: Bool, now: Double) -> [JSON] {
        let entries = history(now: now).filter { $0["state"] == "exited" }
        let shown = Set(live.compactMap { $0["key"].string })
        var wanted: [String] = []
        var up = live.compactMap { $0["parent"].string }
        while !up.isEmpty {
            var next: [String] = []
            for key in up where !shown.contains(key) && !wanted.contains(key) && entries.contains(where: { $0["conversation_key"].string == key }) {
                wanted.append(key)
                if let parent = parents[key] { next.append(parent) }
            }
            up = next
        }
        if all { for key in entries.compactMap({ $0["conversation_key"].string }) where !wanted.contains(key) { wanted.append(key) } }
        return entries.filter { wanted.contains($0["conversation_key"].string ?? "") }.map { entry in
            let key = entry["conversation_key"].string ?? ""
            var window: [String: JSON] = [
                "key": .string(key), "title": entry["title"], "provider": entry["provider"], "project": entry["project"],
                "state": "exited", "detail": "", "updated_ms": entry["updated_ms"], "conversation_key": .string(key), "kept": false,
                "terminal": false, "exited": true,
            ]
            if let topic = entry["topic"].string { window["topic"] = .string(topic) }
            if let parent = parents[key] { window["parent"] = .string(parent) }
            window["machine"] = entry["machine"].isNull ? nil : entry["machine"]
            if let peek = endedPeeks[key] {
                window["peek"] = .array(peek.map { said in
                    ["owner": .bool(said.owner), "response": false, "text": .string(said.text),
                     "ts_ms": .number(now - said.hours * 3_600_000)]
                })
            }
            return .object(window)
        }
    }
    /// Notes are 80 columns by 6 rows.
    static let noteRows = 6
    /// Agents in the groceries project machine: Grocery list's machine runs,
    /// Pantry check's stopped, so it is exited and a prompt to it is refused.
    static let machines: [String: JSON] = [
        "t-grocery": ["name": "groceries", "state": "running"], "t-pantry": ["name": "groceries", "state": "stopped"],
    ]
    static let machineStopped = "groceries is stopped. Start it, or resume the conversation, which starts it."
    /// Running outside tmux: no screen, so its window shows what it last said.
    static let outsideTmux: Set<String> = ["t-coach"]
    static let projects = [
        "g-mux": "muxscope", "g-shop": "shop", "g-master": "muxscope-master", "g-coach": "peak-coach", "g-groceries": "groceries",
    ]
    static let masterProject = "muxscope-master"
    static let window = (w: 80, h: 24)
    static let gap = (x: 4, y: 3)
    static let frameGap = (x: 16, y: 10)

    /// What each chat last asked and was told, oldest first.
    static func peek(_ topic: String, now: Double) -> [JSON] {
        func said(_ owner: Bool, _ text: String, _ minutes: Double, response: Bool = false) -> JSON {
            ["owner": .bool(owner), "response": .bool(response), "text": .string(text), "ts_ms": .number(now - minutes * 60_000)]
        }
        switch topic {
        case "t-coach":
            return [
                said(true, "Bench press: 60 kg × 8, 8, 7", 7),
                said(false, "Logged 3 sets. The last one slowed down, so rest the full 90 seconds before set 4.", 6),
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

    /// Every live agent, from the chats the snapshot lists, and one process
    /// without a chat yet; the ended ones that started them, and with
    /// `exited`, every recent ended one.
    func canvasWindows(exited: Bool = false) -> [JSON] {
        let now = (Date().timeIntervalSince1970 * 1000).rounded()
        // The three-level team stays off the board, whose tests place the rest.
        let offBoard: Set<String> = ["t-store", "t-checkout", "t-banner", "t-payments", "t-tax"]
        let topics = (snapshot()["topics"].array ?? []).filter { $0["state"] != "exited" && !offBoard.contains($0["id"].string ?? "") }
        var windows: [JSON] = topics.map { topic in
            let id = topic["id"].string ?? ""
            let master = topic["master"] == true
            let key = "conv-\(id)"
            var window: [String: JSON] = [
                "key": .string(key), "title": master ? "Master" : topic["title"],
                "provider": .string(Self.providers[id] ?? "claude"),
                "project": .string(Self.projects[topic["group"].string ?? ""] ?? ""), "state": topic["state"],
                "detail": .string(topic["state"] == "question" ? "Which storage backend should the cache use?" : ""),
                "updated_ms": .number(now - 60_000), "topic": .string(id), "conversation_key": .string(key), "kept": false,
                "terminal": .bool(!Self.outsideTmux.contains(id)),
            ]
            let peek = Self.peek(id, now: now)
            if !peek.isEmpty { window["peek"] = .array(peek) }
            if let parent = Self.parents[key] { window["parent"] = .string(parent) }
            window["machine"] = Self.machines[id]
            return .object(window)
        }
        // A process before its provider names a conversation: no chat, so no screen to read.
        windows.append([
            "key": "proc-b1-48211-7731", "title": "aider", "provider": "aider", "project": "dot", "state": "running",
            "detail": "", "updated_ms": .number(now - 240_000), "conversation_key": "", "kept": false, "terminal": true,
            "parent": .string(Self.parents["proc-b1-48211-7731"] ?? ""),
        ])
        return (windows + Self.endedWindows(windows, all: exited, now: now)).map(Self.withKeep)
    }

    /// A note for each schedule that started a window on the board, in that
    /// window's project; the window's parent is its key.
    static func notes(_ windows: [JSON]) -> [JSON] {
        var keys: [String] = []
        for key in windows.compactMap({ $0["parent"].string }) where key.hasPrefix("note:") && !keys.contains(key) { keys.append(key) }
        return keys.map { key in
            let parts = key.split(separator: ":").map(String.init)
            let id = parts.count > 1 ? parts[1] : "", project = parts.count > 2 ? parts[2] : ""
            let prompt = MockPlanner.shared.prompt(id).map { String($0.split(separator: "\n").first ?? "") }
            return [
                "key": .string(key), "kind": "schedule", "id": .string(id), "title": .string(id),
                "detail": .string(prompt ?? "This schedule was removed."), "project": .string(project),
                "rows": .number(Double(noteRows)), "note": true,
            ]
        }
    }

    /// The colors projects get, first come first served, as the worker gives them.
    static let colorOrder: [UInt32] = [0, 6, 3, 9, 1, 7, 4, 10, 2, 8, 5, 11]
    /// Colors the owner chose, by project.
    nonisolated(unsafe) static var projectColors: [String: UInt32] = [:]

    /// A frame around a project's windows, as the server draws it, in its color and under its parent.
    func frame(_ project: String, _ windows: [JSON], color: UInt32, parent: String?) -> JSON {
        let states = windows.map { $0["state"].string ?? "" }
        let urgency = states.map { ["question", "approval"].contains($0) ? 0 : ["running", "starting"].contains($0) ? 1 : $0 == "idle" ? 2 : 3 }
        let left = windows.map { $0["x"].int ?? 0 }.min() ?? 0
        let top = windows.map { $0["y"].int ?? 0 }.min() ?? 0
        let right = windows.map { ($0["x"].int ?? 0) + ($0["w"].int ?? 0) }.max() ?? 0
        let bottom = windows.map { ($0["y"].int ?? 0) + ($0["h"].int ?? 0) }.max() ?? 0
        var value: [String: JSON] = [
            "project": .string(project), "state": .string(["attention", "running", "ready", "unknown"][urgency.min() ?? 3]),
            "color": .number(Double(color)),
            "x": .number(Double(left - 2)), "y": .number(Double(top - 3)),
            "w": .number(Double(right - left + 4)), "h": .number(Double(bottom - top + 4)),
        ]
        if let parent { value["parent"] = .string(parent) }
        return .object(value)
    }

    /// Projects in the tree's order: the Master's first, then by name.
    func projectOrder(_ windows: [JSON]) -> [String] {
        Set(windows.compactMap { $0["project"].string }).sorted { a, b in
            a == Self.masterProject || (b != Self.masterProject && a < b)
        }
    }

    /// Tidy forgets the owner's drags, so the board is its tree again.
    func tidy(_ windows: [JSON]) {
        Self.placed = [:]
    }

    /// A project's windows as a tree, relative to its frame's content: each
    /// window above those it launched there, centered over them, 4 columns and
    /// 3 rows apart. Returns their places and the content's size.
    func arrange(_ members: [JSON]) -> (places: [String: (x: Int, y: Int)], w: Int, h: Int) {
        let keys = Set(members.compactMap { $0["key"].string })
        let byTitle = { (a: JSON, b: JSON) in
            (a["title"] == "Master" ? 0 : 1, a["title"].string ?? "") < (b["title"] == "Master" ? 0 : 1, b["title"].string ?? "")
        }
        func children(_ key: String) -> [JSON] { members.filter { $0["parent"].string == key }.sorted(by: byTitle) }
        func width(_ window: JSON) -> Int {
            let below = children(window["key"].string ?? "")
            return max(Self.window.w, below.map(width).reduce(0, +) + Self.gap.x * max(0, below.count - 1))
        }
        var places: [String: (x: Int, y: Int)] = [:]
        var height = 0
        func place(_ window: JSON, left: Int, top: Int) {
            let span = width(window)
            let tall = window["rows"].int ?? Self.height(window["key"].string ?? "")
            places[window["key"].string ?? ""] = (left + (span - Self.window.w) / 2, top)
            height = max(height, top + tall)
            let below = children(window["key"].string ?? "")
            let row = below.map(width).reduce(0, +) + Self.gap.x * max(0, below.count - 1)
            var x = left + (span - row) / 2
            for child in below {
                place(child, left: x, top: top + tall + Self.gap.y)
                x += width(child) + Self.gap.x
            }
        }
        let roots = members.filter { !keys.contains($0["parent"].string ?? "") }.sorted(by: byTitle)
        var x = 0
        for root in roots {
            place(root, left: x, top: 0)
            x += width(root) + Self.gap.x
        }
        return (places, max(0, x - Self.gap.x), height)
    }

    /// The board as the worker lays it out: the Master's project on top,
    /// centered over the other projects in one row beneath it, 16 columns
    /// apart and 10 rows down; the owner's drags where they were dropped.
    func canvas(exited: Bool = false) -> JSON {
        let live = canvasWindows(exited: exited)
        // A frame holds its notes too.
        let windows = live + Self.notes(live)
        let projects = projectOrder(windows)
        let master = projects.first == Self.masterProject ? Self.masterProject : nil
        let trees = Dictionary(uniqueKeysWithValues: projects.map { project in
            (project, arrange(windows.filter { $0["project"].string == project }))
        })
        let row = projects.filter { $0 != master }
        let rowWidth = row.map { trees[$0]!.w + 4 }.reduce(0, +) + Self.frameGap.x * max(0, row.count - 1)
        let masterWidth = master.map { trees[$0]!.w + 4 } ?? 0
        let middle = max(rowWidth, masterWidth) / 2
        var origins: [String: (x: Int, y: Int)] = [:]
        if let master { origins[master] = (middle - masterWidth / 2, 0) }
        let rowTop = master.map { trees[$0]!.h + 4 + Self.frameGap.y } ?? 0
        var x = middle - rowWidth / 2
        for project in row {
            origins[project] = (x, rowTop)
            x += trees[project]!.w + 4 + Self.frameGap.x
        }
        let shown: [JSON] = windows.map { window in
            guard case .object(var object) = window, let project = window["project"].string,
                let origin = origins[project], let key = window["key"].string
            else { return window }
            let place = Self.placed[key] ?? trees[project].flatMap { tree in
                tree.places[key].map { (origin.x + 2 + $0.x, origin.y + 3 + $0.y) }
            } ?? (origin.x + 2, origin.y + 3)
            object["x"] = .number(Double(place.x))
            object["y"] = .number(Double(place.y))
            object["w"] = .number(Double(Self.window.w))
            object["h"] = .number(Double(window["rows"].int ?? Self.height(key)))
            return .object(object)
        }
        let cleared = clear(shown, projects: projects)
        return [
            "as_of_ms": .number((Date().timeIntervalSince1970 * 1000).rounded()),
            "windows": .array(cleared.filter { $0["note"] != true }),
            "notes": .array(cleared.filter { $0["note"] == true }.map { note in
                guard case .object(var fields) = note else { return note }
                fields["note"] = nil
                fields["rows"] = nil
                return .object(fields)
            }),
            "frames": .array(projects.enumerated().map { index, project in
                frame(
                    project, cleared.filter { $0["project"].string == project },
                    color: Self.projectColors[project] ?? Self.colorOrder[index % Self.colorOrder.count],
                    parent: project == master ? nil : master)
            }),
        ]
    }

    /// No two windows of a project closer than 4 columns and 3 rows, and no two
    /// frames closer than 4 columns and 2 rows: one that would moves down
    /// just far enough to clear those placed before it.
    func clear(_ windows: [JSON], projects: [String]) -> [JSON] {
        func rect(_ w: JSON) -> (x: Int, y: Int, w: Int, h: Int) {
            (w["x"].int ?? 0, w["y"].int ?? 0, w["w"].int ?? 0, w["h"].int ?? 0)
        }
        func moved(_ w: JSON, down: Int) -> JSON {
            guard case .object(var object) = w else { return w }
            object["y"] = .number(Double((w["y"].int ?? 0) + down))
            return .object(object)
        }
        var placed: [JSON] = []
        for project in projects {
            var own: [JSON] = []
            for var window in windows.filter({ $0["project"].string == project }) {
                // Clear the windows of its project placed before it.
                while let other = own.first(where: { o in
                    let (a, b) = (rect(window), rect(o))
                    return a.x < b.x + b.w + Self.gap.x && b.x < a.x + a.w + Self.gap.x
                        && a.y < b.y + b.h + Self.gap.y && b.y < a.y + a.h + Self.gap.y
                }) {
                    window = moved(window, down: rect(other).y + rect(other).h + Self.gap.y - rect(window).y)
                }
                own.append(window)
            }
            // Then the frame clears the frames placed before it, moving whole.
            let frameOf = { (members: [JSON]) -> (x: Int, y: Int, w: Int, h: Int) in
                let f = self.frame(project, members, color: 0, parent: nil)
                return (f["x"].int ?? 0, f["y"].int ?? 0, f["w"].int ?? 0, f["h"].int ?? 0)
            }
            let others = Set(placed.compactMap { $0["project"].string })
            while let other = others.map({ p in frameOf(placed.filter { $0["project"].string == p }) }).first(where: { b in
                let a = frameOf(own)
                return a.x < b.x + b.w + 4 && b.x < a.x + a.w + 4 && a.y < b.y + b.h + 2 && b.y < a.y + a.h + 2
            }) {
                let down = other.y + other.h + 2 - frameOf(own).y
                own = own.map { moved($0, down: down) }
            }
            placed += own
        }
        return placed
    }

    // MARK: Screens

    static func run(_ t: String, _ style: [String: JSON] = [:]) -> JSON {
        var value = style
        value["t"] = .string(t)
        return .object(value)
    }

    static func wrap(_ text: String, _ width: Int) -> [String] {
        var lines: [String] = []
        var line = ""
        for word in text.split(separator: " ") {
            if !line.isEmpty && line.count + 1 + word.count > width {
                lines.append(line)
                line = String(word)
            } else {
                line = line.isEmpty ? String(word) : line + " " + word
            }
        }
        lines.append(line)
        return lines
    }

    static let spinner = ["·", "✢", "✳", "✶", "✻", "✽"]
    static let steps = [
        ("Read", "ios/Packages/MuxscopeKit/Sources/MuxscopeKit/Canvas.swift"), ("Edit", "ios/App/Sources/Views/CanvasViews.swift"),
        ("Bash", "swift test --package-path ios/Packages/MuxscopeKit"), ("Grep", "ChatActions in ios/App"),
        ("Read", "docs/app-protocol.md"), ("Edit", "ios/App/Sources/Model/AppModel.swift"),
    ]

    static func reply(_ topic: String) -> String {
        switch topic {
        case "t-master": "Good morning. Two agents need you: Refactor asks which cache backend to use, and Deploy waits for approval to push."
        case "t-running": "It fails about one run in five: the retry helper races the lease timer. Fixing that now."
        case "t-question": "The cache needs a backend before I can wire the reads through it."
        case "t-approval": "The release is tagged and the changelog is updated. Pushing it needs your approval."
        case "t-thinking": "Totals are summed from rounded line prices, so a cart can drift by a cent."
        default: "Ready when you are."
        }
    }

    static func claudeScreen(_ topic: String, _ state: String, cols: Int, tick: Int) -> [[JSON]] {
        let claude: JSON = "#d77757"
        var lines: [[JSON]] = []
        let prompt = prompts[topic] ?? (topic == "t-master" ? "What needs me this morning?" : "Run the suite and fix flakes")
        lines.append([run("> ", ["fg": "8", "b": true]), run(String(prompt.prefix(cols - 4)), ["fg": "8"])])
        lines.append([])
        for (i, text) in wrap(reply(topic), cols - 4).prefix(4).enumerated() { lines.append([run(i > 0 ? "  " : "⏺ "), run(text)]) }
        lines.append([])
        lines.append([run("⏺ ", ["fg": "2"]), run("Bash", ["b": true]), run("(swift test)")])
        lines.append([run("  ⎿  ", ["d": true]), run("122 passed", ["fg": "2"]), run(", 0 failed", ["d": true])])
        lines.append([])
        lines.append([run("⏺ ", ["fg": "2"]), run("Update", ["b": true]), run("(Sources/Scheduler/Retry.swift)")])
        lines.append([run("  ⎿  Updated Sources/Scheduler/Retry.swift with 2 additions and 1 removal", ["d": true])])
        let pad = { (text: String) in text.padding(toLength: max(text.count, cols - 12), withPad: " ", startingAt: 0) }
        lines.append([run("      41 ", ["d": true]), run(pad("-  lease.arm(after: attempt.start)"), ["bg": "#5a1f27"])])
        lines.append([run("      41 ", ["d": true]), run(pad("+  await attempt.settled()"), ["bg": "#1d4a2c"])])
        lines.append([run("      42 ", ["d": true]), run(pad("+  lease.arm(after: attempt.end)"), ["bg": "#1d4a2c"])])
        if state == "running" {
            let done = tick / 4
            for i in max(0, done - 3)..<done {
                let (name, arg) = steps[i % steps.count]
                lines.append([])
                lines.append([run("⏺ ", ["fg": "2"]), run(name, ["b": true]), run("(\(arg))")])
            }
        }
        lines.append([])
        if state == "running" || state == "starting" {
            lines.append([
                run("\(spinner[tick % spinner.count]) ", ["fg": claude]),
                run(state == "starting" ? "Starting… " : "Pondering… ", ["fg": claude, "b": true]),
                run("(\(tick)s · ↑ \(String(format: "%.1f", 1.2 + Double(tick) / 10))k tokens · esc to interrupt)", ["d": true]),
            ])
            lines.append([])
        }
        let inner = cols - 2
        lines.append([run("╭" + String(repeating: "─", count: inner) + "╮", ["fg": "8"])])
        lines.append([run("│ ", ["fg": "8"]), run(">", ["b": true]), run(String(repeating: " ", count: inner - 2)), run("│", ["fg": "8"])])
        lines.append([run("╰" + String(repeating: "─", count: inner) + "╯", ["fg": "8"])])
        lines.append([run("  ⏵⏵ accept edits on", ["fg": "13"]), run(" (shift+tab to cycle)", ["d": true])])
        return lines
    }

    static func codexScreen(_ topic: String, _ state: String, cols: Int, tick: Int) -> [[JSON]] {
        var lines: [[JSON]] = []
        let prompt = prompts[topic] ?? "Some cart totals are a cent off. Find out why."
        lines.append([run("› ", ["fg": "6", "b": true]), run(String(prompt.prefix(cols - 4)), ["b": true])])
        lines.append([])
        for (i, text) in wrap(reply(topic), cols - 4).prefix(3).enumerated() { lines.append([run(i > 0 ? "  " : "• ", ["d": true]), run(text)]) }
        lines.append([])
        lines.append([run("• ", ["fg": "2"]), run("Ran", ["b": true]), run(" rg -n 'round' src/cart")])
        lines.append([run("  └ ", ["d": true]), run("3 files changed, "), run("41 insertions(+)", ["fg": "2"]), run(", "), run("12 deletions(-)", ["fg": "1"])])
        lines.append([])
        if state == "running" {
            lines.append([run(["◦", "•"][tick % 2] + " "), run("Working", ["b": true]), run(" (\(tick)s • esc to interrupt)", ["d": true])])
            lines.append([])
        }
        lines.append([run("› ", ["b": true]), run("Ask Codex to do anything", ["d": true])])
        lines.append([])
        lines.append([run("  gpt-5.5-codex high · 68% context left · ~/projects/shop", ["d": true])])
        return lines
    }

    static func ompScreen(_ topic: String, _ title: String, _ state: String, cols: Int, tick: Int) -> [[JSON]] {
        var lines: [[JSON]] = []
        lines.append([run(" omp ", ["fg": "5", "v": true, "b": true]), run(" \(title) · Sonnet 5", ["fg": "5"])])
        lines.append([])
        lines.append([run("you ", ["fg": "4", "b": true]), run(String((prompts[topic] ?? "Wire the cache into the reads").prefix(cols - 6)))])
        lines.append([])
        for text in wrap(reply(topic), cols - 2).prefix(4) { lines.append([run(text)]) }
        lines.append([])
        switch state {
        case "approval":
            lines.append([run(" ⚠ Approval required ", ["fg": "3", "b": true])])
            lines.append([run("   bash: ", ["d": true]), run("git push origin main", ["fg": "#e8a87c"])])
            lines.append([])
            lines.append([run("   "), run(" Allow once ", ["v": true]), run("  Always  ", ["d": true]), run("  Deny  ", ["fg": "1"])])
        case "question":
            lines.append([run("  Question 1 of 1", ["fg": "6", "b": true])])
            lines.append([run("  Which storage backend should the cache use?", ["b": true])])
            lines.append([run("  › 1. SQLite ", ["fg": "6", "b": true]), run("(recommended)", ["fg": "6", "i": true])])
            lines.append([run("    2. In-memory")])
            lines.append([run("  Press enter to confirm or esc to cancel", ["d": true])])
        case "starting":
            lines.append([run("\(spinner[tick % spinner.count]) Restoring the conversation…", ["fg": "5", "i": true])])
        default: break
        }
        lines.append([])
        lines.append([run(String(repeating: "─", count: cols), ["d": true])])
        lines.append([run("❯ ", ["fg": "5", "b": true])])
        let status = " \(state) "
        lines.append([
            run(status, ["v": true, "fg": state == "approval" ? "3" : "8"]),
            run(" ctx 18% · $1.23 ".leftPadded(to: cols - status.count), ["d": true]),
        ])
        return lines
    }

    /// The screen a chat's terminal shows now: running agents tick each second and add a step every few.
    func screen(_ topic: JSON) -> (cols: Int, rows: Int, lines: [[JSON]]) {
        let id = topic["id"].string ?? ""
        let state = topic["state"].string ?? "unknown"
        let master = topic["master"] == true
        let cols = master ? 100 : id == "t-running" ? 132 : 80
        let rows = id == "t-running" ? 40 : master ? 30 : 24
        let tick = Int(Date().timeIntervalSince(Self.screensSince))
        var lines: [[JSON]]
        switch Self.providers[id] {
        case "codex": lines = Self.codexScreen(id, state, cols: cols, tick: tick)
        case "omp": lines = Self.ompScreen(id, topic["title"].string ?? "", state, cols: cols, tick: tick)
        default: lines = Self.claudeScreen(id, state, cols: cols, tick: tick)
        }
        lines = Array(lines.suffix(rows))
        while lines.count < rows { lines.insert([], at: 0) }
        return (cols, rows, lines)
    }

    /// `screens`: each chat's screen, without lines while its hash is unchanged.
    func screens(_ list: [JSON]) -> JSON {
        let topics = snapshot()["topics"].array ?? []
        return ["screens": .array(list.map { entry -> JSON in
            let id = entry["topic"]
            guard let topic = topics.first(where: { $0["id"] == id }), topic["state"] != "exited" else {
                return ["topic": id, "unavailable": "not_live"]
            }
            if Self.outsideTmux.contains(id.string ?? "") { return ["topic": id, "unavailable": "no_terminal"] }
            let screen = screen(topic)
            let lines = JSON.array(screen.lines.map { .array($0) })
            let hash = String(SHA256Hex.of(Data(lines.serialized().utf8)).prefix(16))
            if entry["hash"].string == hash { return ["topic": id, "hash": .string(hash)] }
            return [
                "topic": id, "hash": .string(hash), "cols": .number(Double(screen.cols)), "rows": .number(Double(screen.rows)),
                "lines": lines,
            ]
        })]
    }

    // MARK: The overview

    func overview() -> JSON {
        let now = (Date().timeIntervalSince1970 * 1000).rounded()
        let topics = (snapshot()["topics"].array ?? []).filter { $0["state"] != "exited" }
        func agent(_ topic: JSON) -> JSON {
            let id = topic["id"].string ?? ""
            var value: [String: JSON] = [
                "id": .string("h-\(id)"), "title": topic["master"] == true ? "Master" : topic["title"],
                "provider": .string(Self.providers[id] ?? "claude"),
                "project": .string(Self.projects[topic["group"].string ?? ""] ?? ""), "state": topic["state"],
                "detail": .string(topic["state"] == "question" ? "Which storage backend should the cache use?" : ""),
                "updated_ms": .number(now - 60_000), "topic": .string(id), "conversation_key": .string("conv-\(id)"), "kept": false,
            ]
            let peek = Self.peek(id, now: now)
            if !peek.isEmpty { value["peek"] = .array(peek) }
            value["machine"] = Self.machines[id]
            return Self.withKeep(.object(value))
        }
        let attention = topics.filter { ["question", "approval"].contains($0["state"].string ?? "") }.map(agent)
        let running = topics.filter { ["running", "starting"].contains($0["state"].string ?? "") }.map(agent)
        let ready = topics.filter { $0["state"] == "idle" }.map(agent)
        let ended: [JSON] = [
            ["id": "h-3", "title": "Personal coach", "provider": "claude", "project": "peak-coach", "state": "exited",
             "detail": "", "updated_ms": .number(now - 3 * 3_600_000), "conversation_key": "conv-coach", "kept": false],
            ["id": "h-6", "title": "Docs pass", "provider": "claude", "project": "muxscope", "state": "exited", "detail": "",
             "updated_ms": .number(now - 5 * 3_600_000), "topic": "t-docs", "conversation_key": "conv-docs", "kept": false],
            ["id": "h-8", "title": "Pantry check", "provider": "claude", "project": "groceries", "state": "exited", "detail": "",
             "updated_ms": .number(now - 10 * 3_600_000), "topic": "t-pantry", "conversation_key": "conv-t-pantry", "kept": false,
             "machine": Self.machines["t-pantry"]!],
        ].filter { !MockSocket.deleted.contains($0["id"].string ?? "") }.map(Self.withKeep)
        var projects: [JSON] = []
        for name in Set(topics.compactMap { Self.projects[$0["group"].string ?? ""] }).sorted() {
            let members = topics.filter { Self.projects[$0["group"].string ?? ""] == name }.map { $0["state"].string ?? "" }
            projects.append([
                "name": .string(name),
                "attention": .number(Double(members.filter { $0 == "question" || $0 == "approval" }.count)),
                "running": .number(Double(members.filter { $0 == "running" || $0 == "starting" }.count)),
                "ready": .number(Double(members.filter { $0 == "idle" }.count)),
            ])
        }
        return [
            "as_of_ms": .number(now), "attention": .array(attention), "running": .array(running), "ready": .array(ready),
            "ended": .array(ended), "projects": .array(projects),
            "project_files": .array(Self.projectFiles.filter { $0["state"] != "trusted" || !($0["pending"].array ?? []).isEmpty }.map {
                ["folder": $0["folder"], "project": $0["project"], "hash": $0["hash"], "state": $0["state"], "trusted": $0["trusted"],
                 "error": $0["error"], "pending": $0["pending"]]
            }),
            "schedules": [
                "available": true, "worker_running": true, "paused": 0,
                "next": [["id": "daily-health", "provider": "claude", "project": "dot", "prompt": "Daily cluster health check",
                          "reminder": false, "next_ms": .number(now + 3 * 3_600_000)],
                         ["id": "file-5a1c0ffee123-nightly-review", "provider": "claude", "project": "shop",
                          "prompt": "Review yesterday's merges.", "reminder": false, "file": true,
                          "next_ms": .number(now + 9 * 3_600_000)]],
                "problems": [["id": "weekly-report", "provider": "omp", "project": "muxscope",
                              "prompt": "Summarize last week's commits", "reminder": false, "problem": "recovery",
                              "at_ms": .number(now - 90_000_000)]],
            ],
            "tasks": [
                "available": true, "timezone": "Europe/Athens", "pending": 1,
                "items": [
                    ["id": "task-passport", "title": "Renew passport", "due_ms": .number(now - 2 * 86_400_000), "all_day": false,
                     "deadline": true, "overdue": true],
                    ["id": "task-standup", "title": "Write standup notes", "project": "muxscope", "due_ms": .number(now + 3_600_000),
                     "all_day": false, "deadline": false, "overdue": false],
                ],
            ],
        ]
    }
}

extension String {
    /// Spaces before it up to `width`.
    fileprivate func leftPadded(to width: Int) -> String {
        count >= width ? self : String(repeating: " ", count: width - count) + self
    }
}

// MARK: Refactor's question, as the router asks it

extension MockSocket {
    /// Refactor's question as the router keeps it: the page shown, the answer
    /// so far, the reply prompt waiting for typed text, and every message
    /// answering it brought, oldest first.
    struct Asked {
        /// 0 and 1 are the questions, 2 the review; nil once answered or cancelled.
        var page: Int? = 0
        var backend: Int?
        var custom: String?
        var metrics: Set<Int> = []
        var notes: [Int: String] = [:]
        var prompt: (id: String, page: Int, note: Bool)?
        var messages: [JSON] = []

        mutating func record(message: JSON) {
            if let index = messages.firstIndex(where: { $0["id"] == message["id"] }) {
                messages[index] = message
            } else {
                messages.append(message)
            }
        }
    }

    nonisolated(unsafe) static var asked = Asked()

    /// Two questions, the second picking any, each with its header.
    static let questions: [(header: String, question: String, options: [(label: String, detail: String?)], multi: Bool)] = [
        ("Backend", "Which storage backend should the cache use?", [("SQLite", "Durable and simple"), ("In-memory", nil)], false),
        ("Metrics", "Which numbers should the cache report?", [("Hit rate", nil), ("Evictions", nil), ("Size on disk", nil)], true),
    ]

    /// What was picked for a question, by label.
    static func picked(_ page: Int) -> [String] {
        let options = questions[page].options.map(\.label)
        return page == 0 ? asked.backend.map { [options[$0]] } ?? [] : asked.metrics.sorted().map { options[$0] }
    }

    /// Each question with its answer, as the review page and the receipt list them.
    static func answers() -> String {
        var text = ""
        for (index, item) in questions.enumerated() {
            text += "\nQuestion \(index + 1)\n\(item.header)\n\(item.question)\n"
            for choice in picked(index) { text += "Choice: \(choice)\n" }
            let custom = index == 0 ? asked.custom : nil
            if picked(index).isEmpty && custom == nil { text += "No choices selected.\n" }
            if let custom { text += "\nCustom answer: \(custom)\n" }
            if let note = asked.notes[index] { text += "\nNote: \(note)\n" }
        }
        return text
    }

    /// A page of the question as a menu message, with its card and buttons.
    static func refactorMenu(id: String, ts: Double, page: Int) -> JSON {
        let token = { (action: String, option: Int?) -> JSON in
            .string("q:abc:\(page == 2 ? "review" : String(page)):\(action)-0" + (option.map { ":\($0)" } ?? ""))
        }
        let button = { (text: String, action: String, role: String?) -> JSON in
            var value: [String: JSON] = ["text": .string(text), "data": token(action, nil)]
            if let role { value["role"] = .string(role) }
            return .object(value)
        }
        let cancel = button("Cancel", "cancel", "cancel")
        var value: [String: JSON] = [
            "id": .string(id), "topic": "t-question", "from": "agent", "ts": .number(ts), "kind": "text",
            "format": "question",
        ]
        guard page < questions.count else {
            let answers = answers()
            value["text"] = .string("Review answers\n" + answers)
            value["question"] = [
                "review": true, "prompt": .string(answers.trimmingCharacters(in: .whitespacesAndNewlines)),
                "multi": false, "freeform": false, "options": [], "actions": [button("Back", "back", nil), button("Submit", "submit", nil), cancel],
                "extras": [], "submits_on_pick": false,
            ]
            value["buttons"] = [[button("Back", "back", nil), button("Submit", "submit", nil)], [cancel]]
            return .object(value)
        }
        let item = questions[page]
        let chosen = Set(picked(page))
        var text = "Question \(page + 1) of \(questions.count)\n\(item.header)\n\(item.question)\n\n"
            + (item.multi ? "Choose any options, then Done (none is allowed).\n" : "Choose one option.\n")
        var options: [JSON] = []
        var rows: [JSON] = []
        for (index, option) in item.options.enumerated() {
            text += "\n\(index + 1). \(option.label)\(page == 0 && index == 0 ? " (recommended)" : "")\n"
            if let detail = option.detail { text += detail + "\n" }
            var entry: [String: JSON] = [
                "number": .number(Double(index + 1)), "label": .string(option.label), "recommended": .bool(page == 0 && index == 0),
                "selected": .bool(chosen.contains(option.label)), "data": token("pick", index),
            ]
            if let detail = option.detail { entry["detail"] = .string(detail) }
            options.append(.object(entry))
            rows.append([["text": .string("\(index + 1)"), "data": token("pick", index)]])
        }
        var extras: [String] = []
        if page == 0, let custom = asked.custom { extras.append("Custom answer: \(custom)") }
        if let note = asked.notes[page] { extras.append("Note: \(note)") }
        var actions = [button("Add / edit note", "note", nil)]
        if page == 0 { actions.insert(button("Other / custom", "custom", nil), at: 0) }
        if item.multi { actions.append(button("Done", "done", nil)) }
        if page > 0 { actions.append(button("Back", "back", nil)) }
        rows.append(.array(actions))
        rows.append([cancel])
        actions.append(cancel)
        value["text"] = .string(text + extras.map { "\n" + $0 + "\n" }.joined())
        value["question"] = [
            "step": .number(Double(page + 1)), "steps": .number(Double(questions.count)), "review": false,
            "prompt": .string("\(item.header)\n\(item.question)"), "multi": .bool(item.multi), "freeform": false,
            "options": .array(options), "actions": .array(actions), "extras": .array(extras.map(JSON.string)),
            "submits_on_pick": false,
        ]
        value["buttons"] = .array(rows)
        return .object(value)
    }

    /// A press on the question, as the router takes it: a stale button is
    /// refused; a pick moves on, a tick toggles, and submitting or cancelling
    /// resolves every menu it showed and sends the answer's receipt.
    fileprivate func press(_ data: String, on menu: String) {
        let parts = data.split(separator: ":").map(String.init)
        guard let page = Self.asked.page, parts.count >= 4, parts[0] == "q",
            parts[2] == (page == 2 ? "review" : String(page)),
            Self.asked.messages.last(where: { $0["format"] == "question" })?["id"].string == menu
        else {
            push(["type": "toast", "text": "Question view changed. Use the latest question buttons."])
            return
        }
        let action = parts[3].split(separator: "-").first.map(String.init) ?? ""
        let option = parts.count > 4 ? Int(parts[4]) : nil
        switch action {
        case "pick" where page == 0:
            Self.asked.backend = option
            Self.asked.custom = nil
            show(page: 1)
        case "pick":
            guard let option else { return }
            let on = !Self.asked.metrics.contains(option)
            if on { Self.asked.metrics.insert(option) } else { Self.asked.metrics.remove(option) }
            push(["type": "toast", "text": .string("Option \(option + 1) \(on ? "selected" : "removed")")])
        case "done": show(page: 2)
        case "back": show(page: page - 1)
        case "custom", "note":
            push(["type": "toast", "text": "Reply to the new question prompt."])
            let id = next()
            Self.asked.prompt = (id, page, action == "note")
            let prompt: JSON = [
                "id": .string(id), "topic": "t-question", "from": "agent", "ts": now(), "kind": "text", "format": "plain",
                "text": .string(action == "note"
                    ? "Reply to this message with a note (up to 16 KiB). The note accompanies your answer; it does not select an option."
                    : "Reply to this message with your custom answer (up to 16 KiB)."),
                "reply_prompt": true,
            ]
            Self.asked.record(message: prompt)
            event(["type": "message", "message": prompt])
        case "submit": finish(cancelled: false)
        case "cancel": finish(cancelled: true)
        default:
            push(["type": "toast", "text": "Question view changed. Use the latest question buttons."])
        }
    }

    /// Typed text for the prompt: a custom answer moves on, a note shows the page again.
    fileprivate func answerText(_ text: String, to prompt: (id: String, page: Int, note: Bool)) {
        Self.asked.prompt = nil
        if prompt.note {
            Self.asked.notes[prompt.page] = text
            show(page: prompt.page)
        } else {
            Self.asked.custom = text
            Self.asked.backend = nil
            show(page: prompt.page + 1)
        }
    }

    private func show(page: Int) {
        Self.asked.page = page
        Self.asked.prompt = nil
        push(["type": "toast", "text": "Question updated."])
        let menu = Self.refactorMenu(id: next(), ts: (Date().timeIntervalSince1970 * 1000).rounded(), page: page)
        Self.asked.record(message: menu)
        event(["type": "message", "message": menu])
    }

    private func finish(cancelled: Bool) {
        push(["type": "toast", "text": cancelled ? "Question cancelled." : "Answer submitted."])
        // Every menu it showed takes no more answers.
        for (index, menu) in Self.asked.messages.enumerated() {
            guard case .object(var value) = menu, value["buttons"] != nil, case .object(var card)? = value["question"] else { continue }
            value["buttons"] = nil
            card["resolved"] = true
            value["question"] = .object(card)
            Self.asked.messages[index] = .object(value)
            event(["type": "buttons_cleared", "topic": "t-question", "id": value["id"] ?? .null])
        }
        let items: [JSON] = Self.questions.enumerated().map { index, item in
            var entry: [String: JSON] = ["header": .string(item.header), "question": .string(item.question)]
            guard !cancelled else { return .object(entry) }
            let choices = Self.picked(index)
            if !choices.isEmpty { entry["choices"] = .array(choices.map(JSON.string)) }
            if index == 0, let custom = Self.asked.custom { entry["custom"] = .string(custom) }
            if let note = Self.asked.notes[index] { entry["note"] = .string(note) }
            return .object(entry)
        }
        let receipt: JSON = [
            "id": .string(next()), "topic": "t-question", "from": "agent", "ts": now(), "kind": "text", "format": "plain",
            "text": .string(cancelled ? "Question cancelled." : "Question answered.\n" + Self.answers()),
            "answered": ["cancelled": .bool(cancelled), "items": .array(items)],
        ]
        Self.asked.page = nil
        Self.asked.prompt = nil
        Self.asked.record(message: receipt)
        event(["type": "message", "message": receipt])
        event(["type": "topic", "topic": Self.topic("t-question", "Refactor", "running", group: "g-mux")])
    }
}

// MARK: Project files

extension MockSocket {
    static let shopFolder = "/home/me/projects/shop"

    /// Chats of agents shop's muxscope.toml declares, by their id in it.
    static let declaredChats: [String: String] = ["t-store": "lead"]

    /// Every project file, as `project_files` lists them: shop's trusted, its
    /// lead's team with one paused, one failed, and one awaiting approval;
    /// blog's waiting for trust, with a schedule in Athens and one in UTC; xdealer's invalid.
    static let reviews: JSON = [
        "id": "reviews", "name": "Review moderation", "state": "awaiting_approval", "manager": "lead", "provider": "claude",
        "model": "sonnet", "effort": "low",
    ]

    nonisolated(unsafe) static var projectFiles: [JSON] = [
        [
            "folder": .string(shopFolder), "project": "shop", "hash": "shop-1", "state": "trusted", "trusted": true,
            "agents": [
                ["id": "lead", "name": "Storefront lead", "state": "running", "conversation_key": "conv-t-store",
                 "provider": "claude", "model": "opus", "effort": "medium", "manages": true],
                ["id": "search", "name": "Search index", "state": "paused", "manager": "lead", "provider": "codex"],
                ["id": "images", "name": "Image resizer", "state": "failed", "reason": "crash_loop", "manager": "lead",
                 "provider": "claude"],
                reviews,
            ],
            "schedules": [
                ["id": "nightly-review", "cron": "0 3 * * *", "timezone": "Europe/Athens", "agent": "lead", "provider": "claude"],
                ["id": "restock", "cron": "0 9 * * 1", "provider": "codex", "reuse": true, "cwd": "/home/me/projects/shop/backend"],
            ],
            "pending": [
                ["kind": "agent", "id": "reviews", "agent": reviews],
                ["kind": "schedule", "id": "weekly-digest",
                 "schedule": ["id": "weekly-digest", "cron": "0 8 * * 1", "timezone": "Europe/Athens", "provider": "claude"]],
            ],
        ],
        [
            "folder": "/home/me/projects/blog", "project": "blog", "hash": "blog-1", "state": "untrusted", "trusted": false,
            "agents": [
                ["id": "writer", "name": "Writer", "state": "untrusted", "provider": "claude", "model": "opus",
                 "effort": "high", "manages": true],
                ["id": "editor", "name": "Editor", "state": "untrusted", "manager": "writer", "provider": "codex"],
            ],
            "schedules": [
                ["id": "weekly-post", "cron": "0 10 * * 5", "timezone": "Europe/Athens", "agent": "writer", "provider": "claude"],
                // No timezone: it runs in UTC.
                ["id": "drafts-cleanup", "cron": "30 6 * * *", "provider": "codex", "cwd": "/home/me/projects/blog/drafts"],
            ],
        ],
        [
            "folder": "/home/me/work/xdealer", "project": "xdealer", "hash": "xdealer-1", "state": "invalid", "trusted": true,
            "error": "agents.sync: unknown key `nmae`",
        ],
        // An untrusted folder whose file doesn't check: nobody can trust it until it does.
        [
            "folder": "/home/me/notes", "project": "notes", "hash": "notes-1", "state": "untrusted", "trusted": false,
            "error": "schedules.daily: give cron, at, or neither, not both",
        ],
    ]

    /// Carries out a trust, approval, or start as the worker would; the refusal's text otherwise.
    static func decide(_ action: String, _ args: JSON) -> String? {
        guard let index = projectFiles.firstIndex(where: { $0["folder"] == args["folder"] }),
            case .object(var file) = projectFiles[index]
        else { return "No project file in \(args["folder"].string ?? "that folder")" }
        let folder = args["folder"].string ?? ""
        if action != "start_declared" && args["hash"] != file["hash"] {
            return "changed: \(folder)'s muxscope.toml changed since it was shown; look at it again"
        }
        if action == "approve_project_item" && file["state"] == "invalid" || action == "trust_project" && args["trusted"] == true
            && file["error"]?.string != nil
        {
            return "\(folder)'s muxscope.toml doesn't check: \(file["error"]?.string ?? "")"
        }
        var agents = file["agents"]?.array ?? []
        func set(_ id: String, _ state: String) {
            for i in agents.indices where agents[i]["id"].string == id {
                if case .object(var agent) = agents[i] {
                    agent["state"] = .string(state)
                    agent["reason"] = nil
                    agents[i] = .object(agent)
                }
            }
        }
        switch action {
        case "trust_project":
            let trusted = args["trusted"] == true
            file["state"] = trusted ? "trusted" : "untrusted"
            file["trusted"] = .bool(trusted)
            for agent in agents { set(agent["id"].string ?? "", trusted ? "starting" : "untrusted") }
        case "approve_project_item":
            file["pending"] = .array((file["pending"]?.array ?? []).filter { $0["kind"] != args["kind"] || $0["id"] != args["id"] })
            if args["kind"] == "agent" { set(args["id"].string ?? "", "starting") }
        default:
            guard let agent = agents.first(where: { $0["id"] == args["id"] }),
                ["paused", "failed"].contains(agent["state"].string ?? "")
            else { return "Only a paused or failed declared agent starts" }
            set(args["id"].string ?? "", "starting")
        }
        file["agents"] = agents.isEmpty ? nil : .array(agents)
        projectFiles[index] = .object(file)
        return nil
    }
}
