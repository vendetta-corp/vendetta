import AVFoundation
import Foundation
import VendettaKit
import UIKit

#if DEBUG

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
        // Each launch starts with no page marks drafted, as kept drafts outlive the mock's data.
        for key in UserDefaults.standard.dictionaryRepresentation().keys where key.hasPrefix("ui-marks:") {
            UserDefaults.standard.removeObject(forKey: key)
        }
        // The scenarios show Advanced, all of it, unless `-UITestSimple 1` (MUX_SIMPLE=1) tests Simple.
        model.simple = MockSharing.option("-UITestSimple", "MUX_SIMPLE") == "1"
        // `MUX_DRAFT=TEXT` starts the running chat with TEXT typed, for isim, whose keyboard covers the composer.
        if let draft = ProcessInfo.processInfo.environment["MUX_DRAFT"] { model.setDraft(draft, for: "t-running") }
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

/// Uploads in pieces, as the messaging plugin takes them: held by ID, each
/// piece at the offset held so far, complete once whole. `MUX_UPLOAD_DELAY`
/// (milliseconds) slows each piece's answer, `MUX_UPLOAD_CHUNK` sets the piece size.
final class MockUploads {
    struct Upload {
        var kind: String
        var mime: String
        var size: Int
        var name: String?
        var file: URL
        var received = 0
        var complete = false
    }

    var held: [String: Upload] = [:]
    /// Every frame, in order, for tests.
    var frames: [JSON] = []
    var chunk = Int(ProcessInfo.processInfo.environment["MUX_UPLOAD_CHUNK"] ?? "") ?? 4 * 1024 * 1024
    var delay = UInt64(ProcessInfo.processInfo.environment["MUX_UPLOAD_DELAY"] ?? "") ?? 0
    /// Refuses the next upload once whole, with this reason.
    var refuse: String?
    /// Forgets the next upload after this many bytes, as an evicted one.
    var forgetAt: Int?
    /// Drops the connection once an upload holds this many bytes.
    var dropAt: Int?
    /// The length a video's blob says.
    var durationMs = 4_000

    func complete(_ id: String) -> Bool { held[id]?.complete == true }

    func file(_ blob: String) -> URL? {
        guard blob.hasPrefix("m-up-") else { return nil }
        return held[String(blob.dropFirst(5))]?.file
    }

    func blob(_ id: String, _ attachment: JSON) -> JSON? {
        guard let upload = held[id], upload.complete else { return nil }
        var blob: [String: JSON] = [
            "id": .string("m-up-\(id)"), "mime": .string(upload.mime), "size": .number(Double(upload.size)),
        ]
        if let name = upload.name { blob["file_name"] = .string(name) }
        if upload.kind == "video" {
            blob["width"] = 640
            blob["height"] = 360
            blob["duration_ms"] = .number(Double(durationMs))
        }
        return .object(blob)
    }

    func handle(_ frame: JSON, _ socket: MockSocket) {
        frames.append(frame)
        let id = frame["upload"].string ?? ""
        switch frame["type"].string {
        case "upload_start":
            let size = Int(frame["size"].number ?? 0)
            if var upload = held[id], upload.size == size, upload.mime == frame["mime"].string {
                upload.complete = upload.complete && upload.received == size
                held[id] = upload
            } else {
                let file = FileManager.default.temporaryDirectory.appendingPathComponent("mock-upload-\(UUID().uuidString)")
                FileManager.default.createFile(atPath: file.path, contents: nil)
                held[id] = Upload(
                    kind: frame["kind"].string ?? "", mime: frame["mime"].string ?? "", size: size, name: frame["file_name"].string,
                    file: file)
            }
            answer(id, socket)
        case "upload_chunk":
            guard var upload = held[id] else {
                answer(id, socket, message: "This upload is no longer held. Start it again.")
                return
            }
            let data = Data(base64Encoded: frame["data"].string ?? "") ?? Data()
            if Int(frame["offset"].number ?? -1) == upload.received, data.count <= 4 * 1024 * 1024,
                let handle = try? FileHandle(forWritingTo: upload.file)
            {
                handle.seekToEndOfFile()
                handle.write(data)
                try? handle.close()
                upload.received += data.count
            }
            if let at = dropAt, upload.received >= at {
                dropAt = nil
                held[id] = upload
                socket.close()
                return
            }
            if let at = forgetAt, upload.received >= at {
                forgetAt = nil
                held[id] = nil
                answer(id, socket, message: "This upload is no longer held. Start it again.")
                return
            }
            if upload.received >= upload.size {
                if let reason = refuse {
                    refuse = nil
                    held[id] = nil
                    answer(id, socket, message: reason)
                    return
                }
                upload.complete = true
            }
            held[id] = upload
            answer(id, socket)
        case "upload_cancel":
            if let upload = held.removeValue(forKey: id) { try? FileManager.default.removeItem(at: upload.file) }
        default:
            break
        }
    }

    private func answer(_ id: String, _ socket: MockSocket, message: String? = nil) {
        var status: [String: JSON] = ["type": "upload_status", "upload": .string(id), "chunk": .number(Double(chunk))]
        if let upload = held[id] {
            status["received"] = .number(Double(upload.received))
            status["size"] = .number(Double(upload.size))
            if upload.complete { status["complete"] = true }
        } else {
            status["received"] = 0
            status["size"] = 0
        }
        if let message { status["message"] = .string(message) }
        let delay = delay
        Task { @MainActor in
            if delay > 0 { try? await Task.sleep(nanoseconds: delay * 1_000_000) }
            socket.push(.object(status))
        }
    }
}

final class MockSocket: SocketConnection, @unchecked Sendable {
    /// Each streamed turn's message as it now is, by ID, for `get_message`.
    nonisolated(unsafe) static var copies: [String: JSON] = [:]
    /// The `get_message` requests the app sent, in order.
    nonisolated(unsafe) static var copyRequests: [String] = []
    /// Older messages of a chat the server holds past its snapshot's, oldest
    /// first, which `older` reads; a snapshot lists their chats as `older`.
    nonisolated(unsafe) static var olderHeld: [String: [JSON]] = [:]
    /// A chat's messages as the snapshot sends them in place of the world's.
    nonisolated(unsafe) static var windowed: [String: [JSON]] = [:]
    nonisolated(unsafe) static var olderRequests: [JSON] = []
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
    var seq: UInt64 = 10
    private var nextId: UInt64 = 2_000_000
    nonisolated(unsafe) static var queues: [String: [[String: JSON]]] = [
        "t-running": [
            ["id": "1", "text": "Then run the full suite on CI"],
            // Queued with a mention: the queue shows the text, the agent gets the block.
            ["id": "2", "text": .string("Update the changelog with the retry fix, then tell @Deploy"
                + "\n\nVendetta references:\n- @Deploy: Vendetta agent in project vendetta (codex), conversation_key conv-deploy")],
        ]
    ]
    nonisolated(unsafe) static var queueId = 2
    /// The owner's uploads, as the server holds them.
    nonisolated(unsafe) static var uploads = MockUploads()
    /// Names given with the agents rename action, by chat.
    nonisolated(unsafe) static var names: [String: String] = [:]
    /// Chats whose agent the stop action ended.
    nonisolated(unsafe) static var stopped: Set<String> = []
    /// Conversations the owner keeps from auto-delete, by conversation key: the coach is.
    nonisolated(unsafe) static var kept: Set<String> = ["conv-coach"]
    /// How long ago each stopped conversation stopped; auto-delete removes one 72 hours after.
    /// (Off whole days, so countdowns read the same a moment later.)
    /// Ephemeral conversations, by conversation key: they go once idle for
    /// half an hour. (`MUX_EPHEMERAL=t-media,…` starts with those chats ephemeral.)
    nonisolated(unsafe) static var ephemeral: Set<String> = Set(
        (ProcessInfo.processInfo.environment["MUX_EPHEMERAL"] ?? "").split(separator: ",").map { conversationKey(String($0)) })
    static let ephemeralAfter = 30 * 60_000.0
    static let stoppedAgo: [String: Double] = ["conv-coach": 20 * 3_600_000, "conv-tesla": 72.1 * 3_600_000, "conv-docs": 46 * 3_600_000]
    static let autoDeleteAfter = 72 * 3_600_000.0

    /// A chat's conversation key, as history lists it.
    static func conversationKey(_ topic: String) -> String { topic == "t-docs" ? "conv-docs" : "conv-\(topic)" }

    /// A chat, history entry, or overview agent, kept or not as
    /// the owner chose, and when stopped and not kept, when auto-delete removes
    /// it; never the Master.
    static func withKeep(_ value: JSON) -> JSON {
        guard case .object(var fields) = value else { return value }
        let key = fields["conversation_key"]?.string ?? fields["id"]?.string.map(conversationKey) ?? ""
        let isKept = kept.contains(key)
        fields["kept"] = .bool(isKept)
        let isEphemeral = ephemeral.contains(key) && !isKept
        fields["ephemeral"] = .bool(isEphemeral)
        let exited = fields["state"] == "exited" || fields["exited"] == true
        let idle = !["running", "question", "approval", "starting"].contains(fields["state"]?.string ?? "")
        if isEphemeral, idle {
            let now = (Date().timeIntervalSince1970 * 1000).rounded()
            fields["deletes_ms"] = .number((now / 60_000).rounded(.down) * 60_000 + ephemeralAfter)
        } else if exited, !isKept, fields["master"] != true, !key.isEmpty {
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
    /// Chats deleted in this run.
    nonisolated(unsafe) static var deletedTopics: Set<String> = []
    /// The `read` frames the app sent, for tests.
    nonisolated(unsafe) static var reads: [JSON] = []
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
        // A manager with a long name, as the owner's, whose team is muted; the
        // release checklist is in both its team and Release lead's.
        "t-boss": ["t-notes", "t-audit", "t-checklist"],
        // Three levels in shop: Storefront lead > Checkout lead > its two.
        "t-store": ["t-checkout", "t-banner"],
        "t-checkout": ["t-payments", "t-tax"],
    ]
    /// When each manager took each member, "manager>member", oldest first:
    /// a member's managers are listed in this order, unlisted ones first.
    nonisolated(unsafe) static var joined: [String] = ["t-lead>t-checklist", "t-boss>t-checklist"]

    /// A chat's managers, oldest first, as the worker lists them.
    static func managers(of id: String) -> [String] {
        teams.filter { $0.value.contains(id) }.map(\.key)
            .sorted { (joined.firstIndex(of: "\($0)>\(id)") ?? -1, $0) < (joined.firstIndex(of: "\($1)>\(id)") ?? -1, $1) }
    }

    /// Whether `manager` is `member` or beneath it at any depth: making
    /// `member` its manager would make a cycle.
    static func beneath(_ manager: String, _ member: String) -> Bool {
        var stack = [manager], seen: Set<String> = []
        while let current = stack.popLast() {
            if current == member { return true }
            if seen.insert(current).inserted { stack += managers(of: current) }
        }
        return false
    }

    /// Adds `manager` to `member`'s managers.
    static func link(_ manager: String, _ member: String) {
        guard teams[manager]?.contains(member) != true else { return }
        teams[manager, default: []].append(member)
        joined.removeAll { $0 == "\(manager)>\(member)" }
        joined.append("\(manager)>\(member)")
    }

    /// Muted chats, as the worker keeps them: Release lead started Fix flaky
    /// tests, so it started muted.
    nonisolated(unsafe) static var muted: Set<String> = [
        "t-running", "t-checklist", "t-notes", "t-audit", "t-checkout", "t-banner", "t-payments", "t-tax",
    ]
    /// The projects new agents start in, most recently used first.
    static let sessions: [(name: String, cwd: String)] = [
        ("vendetta", "/home/me/projects/vendetta"), ("shop", "/home/me/projects/shop"),
        ("peak-coach", "/home/me/projects/peak-coach"), ("dot", "/home/me/dot"),
        ("vendetta-wt", "/home/me/projects/vendetta-wt"), ("xdealer", "/home/me/work/xdealer"),
        ("blog", "/home/me/projects/blog"), ("hypr", "/home/me/.config/hypr"), ("notes", "/home/me/notes"),
        ("aquarium", "/home/me/projects/aquarium"), ("conversations", "/home/me/projects/conversations"),
    ]
    /// The harnesses, as each snapshot and welcome lists them.
    static let harnesses: JSON = [
        ["id": "codex", "name": "Codex", "capabilities": ["launch", "transcripts", "usage_limits"],
         "efforts": ["minimal", "low", "medium", "high", "xhigh"], "launchable": true, "running": true],
        ["id": "omp", "name": "OMP", "capabilities": ["launch", "transcripts", "native_images", "native_interaction", "changes_model_live", "session_profiles"],
         "efforts": ["off", "minimal", "low", "medium", "high", "xhigh", "max"], "launchable": true, "running": true],
        ["id": "claude", "name": "Claude",
         "capabilities": ["launch", "transcripts", "native_interaction", "mod_bridge", "changes_model_live", "session_profiles", "usage_limits", "machines"],
         "efforts": ["low", "medium", "high", "xhigh", "max"], "launchable": true, "running": true],
        ["id": "opencode", "name": "OpenCode", "capabilities": ["launch", "native_images", "native_interaction"], "efforts": [],
         "launchable": true, "running": true],
        ["id": "gemini", "name": "Gemini", "capabilities": [], "efforts": [], "launchable": false, "running": true],
        ["id": "aider", "name": "Aider", "capabilities": [], "efforts": [], "launchable": false, "running": true],
    ]
    /// A harness's efforts; none for an id no harness has.
    static func efforts(_ provider: String) -> [JSON] {
        harnesses.array?.first { $0["id"].string == provider }?["efforts"].array ?? []
    }
    /// What new agents can run with, as `agents options` lists it.
    static let launchOptions: JSON = [
        "default_provider": "claude",
        "ephemeral_after_ms": 1_800_000,
        "providers": [
            ["provider": "claude", "models": ["opus", "sonnet", "haiku"], "team": ["model": "sonnet", "effort": "high"]],
            ["provider": "codex", "models": [], "team": ["effort": "medium"]],
            ["provider": "omp", "models": [], "team": [:]],
            ["provider": "opencode", "models": [], "team": [:]],
        ],
    ]
    /// What each manager's agents run with, by chat and provider, as the
    /// worker keeps it: Release lead runs Claude agents on opus.
    nonisolated(unsafe) static var teamChoices: [String: [String: JSON]] = ["t-lead": ["claude": ["model": "opus"]]]
    /// The model and effort each chat's agent runs on, as its records read once
    /// `set_choice` moved it; others read Opus 5.5 at xhigh.
    nonisolated(unsafe) static var agentChoices: [String: (name: String, effort: String)] = [:]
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

    /// The server's `lanes` frame: the Overview's counts, a starting agent
    /// working, as the mock's Overview counts it.
    func lanesFrame() -> JSON {
        let states = (snapshot()["topics"].array ?? []).compactMap { $0["state"].string }
        return [
            "type": "lanes",
            "asking": .number(Double(states.filter { $0 == "question" }.count)),
            "approvals": .number(Double(states.filter { $0 == "approval" }.count)),
            "working": .number(Double(states.filter { $0 == "running" || $0 == "starting" }.count)),
        ]
    }

    private func handle(_ frame: JSON) {
        if MockSharing.shared.handle(frame, self) { return }
        if handleDiffUi(frame) { return }
        if handleForgesUi(frame) { return }
        if handleUi(frame) { return }
        switch frame["type"].string {
        case "hello":
            if Self.resumes, frame["token"].string == MockServer.token, frame["epoch"] == "mock",
                let cursor = frame["cursor"].string.flatMap(UInt64.init)
            {
                seq = max(seq, cursor)
                Self.welcomes += 1
                push([
                    "type": "welcome", "epoch": "mock", "seq": .number(Double(seq)), "device": "mock-device",
                    "features": snapshot()["features"], "harnesses": Self.harnesses,
                ])
                push(uiFrame())
                push(lanesFrame())
                return
            }
            if frame["token"].string == MockServer.token {
                push(snapshot())
                push(uiFrame())
                push(lanesFrame())
                ringLater()
                MockSharing.shared.scheduleLaunchEvents(self)
            } else {
                push(["type": "error", "code": "unauthorized", "message": "This device is not paired"])
            }
        case "pair":
            if PairingLink.normalize(frame["code"].string ?? "") == MockServer.code {
                push(["type": "paired", "device": "mock-device", "token": .string(MockServer.token)])
                push(snapshot())
                push(uiFrame())
            } else {
                push(["type": "error", "code": "pairing", "message": "Invalid pairing code"])
            }
        case "upload_start", "upload_chunk", "upload_cancel":
            Self.uploads.handle(frame, self)
        case "send" where frame["page_marks"].array != nil:
            takePageMarks(frame)
        case "send":
            let id = next()
            let topic = frame["topic"]
            let client = frame["client_id"]
            if let missing = (frame["attachments"].array ?? []).first(where: { $0["upload"].string.map { !Self.uploads.complete($0) } ?? false }) {
                push(["type": "send_failed", "client_id": client, "message": .string("The upload \(missing["upload"].string ?? "") isn't complete.")])
                return
            }
            if let chat = topic.string, Self.machines[chat]?["state"] == "stopped" {
                // Refused before anything reached the machine.
                push(["type": "send_failed", "client_id": client, "reason": "machine_stopped", "message": .string(Self.machineStopped)])
                return
            }
            if refusesWhileStarting(frame) { return }
            if let refused = MockSharing.shared.refusal(topic.string) {
                // The sharer's worker refused it: nothing reached the agent.
                push(["type": "send_failed", "client_id": client, "reason": .string(refused.reason), "message": .string(refused.message)])
                return
            }
            // A reply to a Progress item names one the chat's plan still holds.
            var progressItem: JSON?
            if !frame["progress_item"].isNull {
                switch Self.progressReply(frame, topic: topic.string) {
                case .success(let item): progressItem = item
                case .failure(let gone):
                    push(["type": "send_failed", "client_id": client, "message": .string(gone.message)])
                    return
                }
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
            // As the server keeps it: the photos the text names in a references block.
            if let text = frame["text"].string {
                message["text"] = .string(Mention.photoOutgoing(
                    text, mentions: frame["mentions"], attachments: frame["attachments"].array?.count ?? 0))
            }
            if let attachments = frame["attachments"].array, !attachments.isEmpty {
                let blobs: [JSON] = attachments.enumerated().map { index, attachment in
                    if let upload = attachment["upload"].string, let blob = Self.uploads.blob(upload, attachment) { return blob }
                    return ["id": .string("b\(id)x\(index)"), "mime": attachment["mime"], "size": 1, "duration": attachment["duration"]]
                }
                let kind = attachments.first?["kind"].string
                message["kind"] = attachments.count > 1
                    ? "album" : kind == "voice" ? "voice" : kind == "photo" ? "image" : kind == "video" ? "video" : "document"
                message["blobs"] = .array(blobs)
            }
            if let blob = frame["page"].string { message["page"] = Self.page(blob)["title"] }
            if let target = frame["reply_to"].string { message["reply_to"] = .string(target) }
            if let progressItem { message["progress_item"] = progressItem }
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
                case "/read" where topic.string.flatMap(Self.startingTerminal) != nil:
                    (topic.string.flatMap(Self.startingTerminal) ?? "", "plain")
                case "/read":
                    ("Terminal snapshot (untrusted; read-only, not a completed assistant reply):\n$ swift test\nBuilding for debugging...\n[12/12] Testing SchedulerTests\nTest Suite 'All tests' passed.", "plain")
                default: ("Got it: **\(text)**", "markdown")
                }
            event(["type": "message", "message": [
                "id": .string(next()), "topic": topic, "from": "agent", "ts": now(), "kind": "text",
                "format": .string(reply.format), "text": .string(reply.text),
            ]])
        case "press":
            if pressApproval(frame["data"].string ?? "") || pressSecret(frame["data"].string ?? "", vault: frame["vault"].string) {
            } else if !pressExtra(frame["data"].string ?? "", on: frame["message"].string ?? "") {
                press(frame["data"].string ?? "", on: frame["message"].string ?? "")
            }
        case "media":
            // Videos stream from MUX_MEDIA, an http server with the test videos.
            let blob = frame["blob"].string ?? ""
            let request = frame["request"]
            Self.mediaAsks[blob, default: 0] += 1
            if blob == "m-vid-gone" {
                push(["type": "media_result", "request": request, "ok": false, "gone": true, "message": "This video is no longer kept"])
            } else if let file = Self.uploads.file(blob) {
                // An upload the owner sent, from where the mock kept it.
                push([
                    "type": "media_result", "request": request, "ok": true, "url": .string(file.absoluteString),
                    "expires_ms": .number(Date().timeIntervalSince1970 * 1000 + 3_600_000),
                ])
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
            // A small interactive page, like the vendetta-pages skill writes.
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
            case "delete":
                // As the server: by chat or by conversation key, refused as the worker refuses.
                let entries = Self.history(now: now)
                let topic = frame["args"]["topic"].string
                let key = topic.map(Self.conversationKey) ?? frame["args"]["conversation_key"].string ?? ""
                let entry = entries.first { $0["conversation_key"].string == key || (topic != nil && $0["topic"].string == topic) }
                let chat = topic ?? entry?["topic"].string
                let state = chat.flatMap { id in snapshot()["topics"].array?.first { $0["id"].string == id } }?["state"].string
                    ?? entry?["state"].string
                let refusal: String? =
                    if chat == "t-master" { "The Master is never deleted; stop it instead" }
                    else if entry == nil && (chat.map { id in snapshot()["topics"].array?.contains { $0["id"].string == id } != true } ?? true) {
                        "Unknown agent \(key)"
                    }
                    else if Self.kept.contains(key) { "It is kept; stop keeping it first" }
                    else if chat.map({ !(Self.teams[$0] ?? []).isEmpty }) == true {
                        "It manages a team that still has members; delete or release them first"
                    }
                    else if chat.map({ Self.starts[$0] == nil }) != false,
                        ["running", "question", "approval", "starting"].contains(state ?? "")
                    {
                        "It is working, asking, or waiting on an approval; wait for it, or interrupt it first"
                    }
                    else { nil }
                if let refusal {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": .string("\(refusal). Nothing was deleted.")])
                    return
                }
                if let id = entry?["id"].string { MockSocket.deleted.insert(id) }
                if let chat {
                    Self.deletedTopics.insert(chat)
                    Self.endStart(chat)
                    for (manager, members) in Self.teams { Self.teams[manager] = members.filter { $0 != chat } }
                    event(["type": "topic_deleted", "topic": .string(chat)])
                }
                value = ["conversation_key": .string(key)]
            case "create", "assign", "release", "managers":
                team(frame)
                return
            case "retry":
                retryStart(frame)
                return
            case "team_choices", "set_team_choice":
                teamChoice(frame)
                return
            case "set_choice":
                agentChoice(frame)
                return
            case "projects":
                // As the worker ranks them: most recently used first. A fresh Vendetta with
                // nothing in tmux (`-UITestNoProjects` or MUX_NO_PROJECTS) lists none.
                let fresh = ProcessInfo.processInfo.arguments.contains("-UITestNoProjects")
                    || ProcessInfo.processInfo.environment["MUX_NO_PROJECTS"] != nil
                value = ["sessions": .array(fresh ? [] : Self.sessions.map { ["name": .string($0.name), "cwd": .string($0.cwd)] })]
            case "options":
                value = Self.launchOptions
            case "info":
                // As a Claude agent's records read: model, context, session, and limits.
                let soon = (now + 8_040_000)
                let choice = Self.agentChoices[frame["args"]["topic"].string ?? ""] ?? (name: "Opus 5.5", effort: "xhigh")
                value = [
                    "provider": "claude", "supported": true, "as_of_ms": .number(now - 60_000),
                    "model": ["id": "claude-opus-5-5", "name": .string(choice.name), "effort": .string(choice.effort),
                              "detail": "thinking summarized"],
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
                // As a Claude agent's live list, with Vendetta's own.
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
                    command("queue", "Queue a prompt to send after this turn", "<prompt>", "vendetta"),
                    command("transcribe", "Transcribe the voice note you reply to", nil, "vendetta"),
                    command("mute", "Stop this agent notifying you, but for its alerts", nil, "vendetta"),
                    command("unmute", "Let this agent notify you again", nil, "vendetta"),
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
            case "project_colors":
                value = ["colors": overview()["colors"]]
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
            case "canvas_color":
                // As the worker: any project, live or not, takes another of the 12 colors.
                let project = frame["args"]["project"].string ?? ""
                guard let color = frame["args"]["color"].int, (0...11).contains(color) else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "canvas_color needs a project and a color from 0 to 11"])
                    return
                }
                // A shared project's apart from the owner's own of that name, as `project@person`.
                let person = frame["args"]["person"].string
                if !project.isEmpty { Self.projectColors[person.map { "\(project)@\($0)" } ?? project] = UInt32(color) }
                value = [:]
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
                // Keeping and ephemeral exclude each other.
                if kept { Self.ephemeral.remove(key) }
                value = ["conversation_key": .string(key), "kept": .bool(kept), "ephemeral": false]
                if let topic { renamed = snapshot()["topics"].array?.first { $0["id"].string == topic } }
            case "ephemeral":
                // As the server: by chat or by conversation key; a chat's topic event follows the answer.
                let topic = frame["args"]["topic"].string
                let key = topic.map(Self.conversationKey) ?? frame["args"]["conversation_key"].string ?? ""
                let ephemeral = frame["args"]["ephemeral"].bool == true
                if topic == "t-master" {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "The Master is never deleted automatically"])
                    return
                }
                if ephemeral {
                    Self.ephemeral.insert(key)
                    Self.kept.remove(key)
                } else {
                    Self.ephemeral.remove(key)
                }
                value = ["conversation_key": .string(key), "ephemeral": .bool(ephemeral)]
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
        case "older":
            // As the server: up to `limit` held messages ordered before `before`, oldest first.
            Self.olderRequests.append(frame)
            let before = UInt64(frame["before"].string ?? "") ?? 0
            let limit = frame["limit"].int ?? 50
            let held = (Self.olderHeld[frame["topic"].string ?? ""] ?? []).filter {
                (UInt64($0["id"].string ?? "") ?? 0) < before
            }
            push([
                "type": "older_result", "request": frame["request"], "topic": frame["topic"], "before": frame["before"],
                "messages": .array(Array(held.suffix(limit))), "more": .bool(held.count > limit),
            ])
        case "ping":
            push(["type": "pong"])
        case "read":
            Self.reads.append(frame)
        default:
            break
        }
    }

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
            let groups = ["vendetta": "g-mux", "shop": "g-shop", "vendetta-master": "g-master", "peak-coach": "g-coach"]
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
            // A received shared project's group, for a Collaborator of its share.
            let group = args["group"].string ?? groups[project] ?? Self.newGroups[project] ?? "g-\(project)"
            let shared = args["group"].string != nil
            let id = "t-new-\(Int64(Date().timeIntervalSince1970 * 1000))"
            if args["ephemeral"] == true { Self.ephemeral.insert("conv-\(id)") }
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

    /// A running agent's new model or effort, as the worker answers: a model
    /// typed as "unknown-model" stands in for one Claude refuses, and a chat
    /// that is not running has no agent to change.
    private func agentChoice(_ frame: JSON) {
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
        let names = ["opus": "Opus 5.5", "sonnet": "Sonnet 5.5", "haiku": "Haiku 5.5"]
        var choice = Self.agentChoices[topic] ?? (name: "Opus 5.5", effort: "xhigh")
        if let model = args["model"].string { choice.name = names[model] ?? model }
        if let effort = args["effort"].string { choice.effort = effort }
        Self.agentChoices[topic] = choice
        var value: [String: JSON] = ["queued": .bool(state == "running"), "saved": true]
        if let model = args["model"].string { value["model"] = .string(model) }
        if let effort = args["effort"].string { value["effort"] = .string(effort) }
        answer(true, .object(value))
    }

    func next() -> String {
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
        // The dashboard plugin rereads as the worker's events reach it.
        refreshUiSoon()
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
}

#endif
