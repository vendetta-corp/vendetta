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

    /// A tapped push's payload in the mock's words: `root` names the root chat, `fleet=KEY` its key.
    static func pushTap(_ topic: String, fleet: String?) -> PushTarget {
        PushTarget(
            topic: topic == "root" ? nil : topic,
            fleetKey: fleet.map { $0.hasPrefix("fleet=") ? String($0.dropFirst(6)) : $0 })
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
        // `MUX_DRAFT=TEXT` starts the running chat (or `MUX_DRAFT_CHAT`) with TEXT typed, for isim, whose keyboard covers the composer.
        let environment = ProcessInfo.processInfo.environment
        MockSocket.startMidTurn()
        // A voice call talks to the mock's ElevenLabs, with no microphone or speaker.
        model.voiceTransports = [ElevenLabsModule(make: { (MockElevenLabsLine(), MockCallAudio()) })]
        // `MUX_PINS=a,b` starts with those projects pinned.
        if let pins = environment["MUX_PINS"] { model.updatePins { $0.projects = pins.split(separator: ",").map(String.init) } }
        // `MUX_PUSH_TAP=TOPIC[,fleet=KEY]`: launched by tapping a push, before any chat is listed.
        if let tap = environment["MUX_PUSH_TAP"] {
            let parts = tap.split(separator: ",", maxSplits: 1).map(String.init)
            model.openPush(Self.pushTap(parts[0], fleet: parts.count > 1 ? parts[1] : nil))
        }
        if let draft = environment["MUX_DRAFT"] { model.setDraft(draft, for: environment["MUX_DRAFT_CHAT"] ?? "t-running") }
        return model
    }
}

/// A coordinator and one of its workers, for the fallback scenarios: the mock's one world served
/// at two endpoints, the paired server (the coordinator) and `wss://desk.mock.invalid/v1`.
///   MUX_FLEET=1             the coordinator names worker desk in welcome and snapshot
///   MUX_FLEET_UNLISTED=1    its welcome and snapshot list no workers, though its chats run on two
///   MUX_FLEET_ID_NAMES=1    desk, served directly, names vm's chats' worker by its id alone
///   MUX_FLEET_LATE_KEYS=1   back up, the coordinator names no chat's `fleet_key` until
///                           vendetta://mock-fleet/keys, when each chat is told again with it
///   vendetta://mock-fleet/down   it stops answering: its sockets close, new ones fail
///   vendetta://mock-fleet/up     it answers again
///   vendetta://mock-fleet/vm-down  it no longer hears worker vm: a `workers` event says so
///   vendetta://mock-fleet/vm-up    it hears vm again
///   MUX_FLEET_WORKER=1      the paired server is worker desk itself (`self_worker`): its list has
///                           no endpoints, and vm's chats are read-only there
///   MUX_FLEET_ICON_REFUSE=REASON  `workers set_icon` is refused (admin_only, coordinator_unreachable)
/// `workers set_icon` sets a worker's icon, and a `workers` event says so.
enum MockFleet {
    static let worker: JSON = ["id": "00112233aabbccdd", "name": "desk", "os": "linux", "url": "wss://desk.mock.invalid/v1", "state": "linked"]

    /// The paired server is worker desk, not the coordinator.
    nonisolated(unsafe) static var pairedWorker = ProcessInfo.processInfo.environment["MUX_FLEET_WORKER"] == "1"
    nonisolated(unsafe) static var on = ProcessInfo.processInfo.environment["MUX_FLEET"] == "1" || pairedWorker
    /// The owner's icons, by worker id.
    nonisolated(unsafe) static var icons: [String: String] = [:]
    /// Why `workers set_icon` is refused, if it is.
    nonisolated(unsafe) static var iconRefusal = ProcessInfo.processInfo.environment["MUX_FLEET_ICON_REFUSE"]
    nonisolated(unsafe) static var down = false
    /// The coordinator's sockets, to close when it goes down. Sockets connect off the main
    /// thread while tests take the coordinator down on it: the list is only touched under `lock`
    /// (a concurrent change crashed the test host, #245).
    nonisolated(unsafe) private static var coordinator: [Weak] = []
    private static let lock = NSLock()

    /// The coordinator's open sockets.
    private static var open: [MockSocket] { lock.withLock { coordinator.compactMap(\.socket) } }

    private struct Weak { weak var socket: MockSocket? }

    static func isWorker(_ url: URL) -> Bool { url.host?.hasPrefix("desk.") == true }

    /// A socket to `url`, or nil while the coordinator is down.
    static func admit(_ url: URL, _ socket: MockSocket) -> Bool {
        guard !isWorker(url) else {
            socket.worker = true
            return true
        }
        return lock.withLock {
            if down { return false }
            coordinator = coordinator.filter { $0.socket != nil } + [Weak(socket: socket)]
            return true
        }
    }

    /// The coordinator's other worker, which serves only once desk fails.
    static let other: JSON = ["id": "8899aabbccddeeff", "name": "vm", "os": "macos", "url": "wss://vm.mock.invalid/v1", "state": "linked"]
    /// Whether the coordinator hears vm.
    nonisolated(unsafe) static var vmLinked = true

    /// Every worker, as the coordinator lists them.
    static var workers: JSON {
        .array([worker, other].compactMap { worker in
            guard case .object(var object) = worker, let id = object["id"]?.string else { return nil }
            if id == other["id"].string { object["state"] = .string(vmLinked ? "linked" : "unreachable") }
            if let icon = icons[id] { object["icon"] = .string(icon) }
            // A worker's list names no endpoints.
            if pairedWorker { object["url"] = nil }
            return .object(object)
        })
    }

    /// The coordinator hears vm, or no longer does, and says so on its open sockets.
    static func setVmLinked(_ value: Bool) {
        vmLinked = value
        toldWorkers()
    }

    /// The workers list again, on every open socket, as a `workers` event.
    static func toldWorkers() { pushWorkers(workers) }

    /// `list` as a `workers` event on every open socket.
    static func pushWorkers(_ list: JSON) {
        for socket in open { socket.push(["type": "workers", "workers": list]) }
    }

    /// Answers `workers set_icon`; false for any other frame.
    static func handle(_ frame: JSON, _ socket: MockSocket) -> Bool {
        guard on, frame["type"] == "workers" else { return false }
        var reply: [String: JSON] = ["type": "workers_result", "request": frame["request"]]
        let args = frame["args"]
        let id = args["id"].string ?? ""
        let icon = args["icon"].string
        if frame["action"] != "set_icon" {
            reply["ok"] = false
            reply["message"] = "Unsupported workers action"
        } else if let reason = iconRefusal {
            reply["ok"] = false
            reply["reason"] = .string(reason)
            reply["message"] = reason == "admin_only" ? "Only the admin's devices can do this." : "the coordinator's link is down"
        } else if ![worker, other].contains(where: { $0["id"].string == id }) {
            reply["ok"] = false
            reply["message"] = "No such worker"
        } else if let icon, !workerIconValid(icon: icon) {
            reply["ok"] = false
            reply["message"] = "An icon is one of the built-in icons or one emoji"
        } else {
            icons[id] = icon
            reply["ok"] = true
            socket.push(.object(reply))
            toldWorkers()
            return true
        }
        socket.push(.object(reply))
        return true
    }

    /// The worker a chat's agent runs on, through the coordinator: desk's, but for a few on vm.
    static func worker(of topic: JSON) -> JSON {
        let id = topic["id"].string ?? ""
        let on = ["t-running", "t-coach", "t-waiting"].contains(id) ? other : worker
        return ["id": on["id"], "name": on["name"]]
    }

    /// `frame` as `socket` gets it: the coordinator's welcome and snapshot name its workers,
    /// and its chats the worker each runs on; desk's, served directly, names no worker, and
    /// only its own chats theirs, as a worker's own app, which knows no other worker's name, lists them.
    static func fields(_ frame: JSON, _ socket: MockSocket) -> JSON {
        guard on, case .object(var fields) = frame else { return frame }
        let direct = socket.worker
        switch frame["type"].string {
        case "welcome", "snapshot":
            if !direct && ProcessInfo.processInfo.environment["MUX_FLEET_UNLISTED"] != "1" { fields["workers"] = workers }
            if pairedWorker { fields["self_worker"] = worker["id"] }
            if let topics = fields["topics"]?.array { fields["topics"] = .array(topics.map { named($0, direct: direct) }) }
        case "topic":
            if let topic = fields["topic"] { fields["topic"] = named(topic, direct: direct) }
        default: break
        }
        return .object(fields)
    }

    private static func named(_ topic: JSON, direct: Bool) -> JSON {
        guard case .object(var object) = topic else { return topic }
        var on = worker(of: topic)
        if direct, ProcessInfo.processInfo.environment["MUX_FLEET_ID_NAMES"] == "1", case .object(var named) = on {
            named["name"] = named["id"]
            on = .object(named)
        }
        // Served directly, desk names its own chats by its own name, and no other worker's chat (it
        // knows no other worker's name), unless by its id.
        if !direct || on["id"] == worker["id"]
            || ProcessInfo.processInfo.environment["MUX_FLEET_ID_NAMES"] == "1"
        {
            object["worker"] = on
        }
        // The same chat on every endpoint: an endpoint switch keeps it open.
        if let id = topic["id"].string, direct || !keysHeld { object["fleet_key"] = .string("fleet-\(id)") }
        return .object(object)
    }

    /// Whether the coordinator, back up, names no `fleet_key` until its worker lists the chats again.
    nonisolated(unsafe) static var lateKeys = ProcessInfo.processInfo.environment["MUX_FLEET_LATE_KEYS"] == "1"
    /// The coordinator is back and names no `fleet_key` yet.
    nonisolated(unsafe) static var keysHeld = false

    /// Its worker lists the chats again: each is told again, with its `fleet_key`.
    static func releaseKeys() {
        keysHeld = false
        for socket in open {
            for topic in socket.snapshot()["topics"].array ?? [] { socket.event(["type": "topic", "topic": topic]) }
        }
    }

    static func setDown(_ value: Bool) {
        let closing: [MockSocket] = lock.withLock {
            if !value && down && lateKeys { keysHeld = true }
            down = value
            guard value else { return [] }
            defer { coordinator = [] }
            return coordinator.compactMap(\.socket)
        }
        for socket in closing { socket.close() }
    }
}

final class MockServer: SocketFactory, @unchecked Sendable {
    static let token = "mock-token"
    static let code = "ABCDEFGHJKLMNPQRSTUV"

    /// Media requests through this server's sockets, by blob. A test counts its own model's:
    /// models of earlier tests live on, and a player of theirs may still ask (#268).
    private let asksLock = NSLock()
    private var asks: [String: Int] = [:]
    func asked(_ blob: String) -> Int? { asksLock.withLock { asks[blob] } }
    fileprivate func ask(_ blob: String) { asksLock.withLock { asks[blob, default: 0] += 1 } }

    func connect(_ url: URL) async throws -> SocketConnection {
        let socket = MockSocket()
        socket.server = self
        guard MockFleet.admit(url, socket) else { throw SessionError(message: "Unavailable") }
        MockSocket.live = socket
        Task { @MainActor in MockArrivals.start() }
        return socket
    }
}

/// A busy chat, as the Master is (`MUX_ARRIVALS=TOPIC`): every `MUX_ARRIVALS_MS` (1500) a
/// message arrives in it, by turns the owner's from elsewhere (another device, a relay, an
/// agent's send) and the agent's reply.
@MainActor enum MockArrivals {
    static let topic = ProcessInfo.processInfo.environment["MUX_ARRIVALS"]
    static let every = Double(ProcessInfo.processInfo.environment["MUX_ARRIVALS_MS"] ?? "") ?? 1500
    static var started = false

    static func start() {
        guard let topic, !started else { return }
        started = true
        Task { @MainActor in
            var count = 0
            while true {
                try? await Task.sleep(nanoseconds: UInt64(every * 1e6))
                guard let socket = MockSocket.live else { continue }
                count += 1
                let owner = count % 2 == 1
                socket.event([
                    "type": "message",
                    "message": [
                        "id": .string(socket.next()), "topic": .string(topic), "from": owner ? "owner" : "agent",
                        "ts": socket.now(), "kind": "text", "format": "plain",
                        "text": .string(owner ? "Note \(count) from elsewhere" : "Update \(count)"),
                    ],
                ])
            }
        }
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
    /// A read's answer as the server tags it when the request names an `etag`:
    /// `{etag, value}`, or `{etag, unchanged: true}` when it is the one held.
    static func tagged(_ args: JSON, _ value: JSON) -> JSON {
        guard let held = args["etag"].string else { return value }
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in value.serialized().utf8 { hash = (hash ^ UInt64(byte)) &* 0x100_0000_01b3 }
        let etag = String(hash, radix: 16)
        return etag == held ? ["etag": .string(etag), "unchanged": true] : ["etag": .string(etag), "value": value]
    }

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
    /// The newest connection, for tests that have the mock's agents act. Set as a connection
    /// opens, on its session's thread, and read on the main one: a weak reference loaded while
    /// it is stored frees its side table twice, so it is held behind a lock.
    static var live: MockSocket? {
        get { connectionsLock.withLock { newest } }
        set { connectionsLock.withLock { newest = newValue } }
    }
    private static let connectionsLock = NSLock()
    nonisolated(unsafe) private static weak var newest: MockSocket?
    /// As the worker does, a hello resuming this server's epoch gets a
    /// `welcome` instead of a snapshot (`MUX_RESUME=1` for isim).
    nonisolated(unsafe) static var resumes = ProcessInfo.processInfo.environment["MUX_RESUME"] == "1"
    nonisolated(unsafe) static var welcomes = 0
    private let lock = NSLock()
    private var outbox: [String] = []
    private var waiter: CheckedContinuation<String, Error>?
    private var closed = false
    /// A connection to a worker directly (MockFleet), not the paired server.
    var worker = false
    /// The server that made it, which counts its media requests.
    weak var server: MockServer?
    var seq: UInt64 = 10
    private var nextId: UInt64 = 2_000_000
    /// How many sockets were made before this one: a newer one's model is the one in use.
    nonisolated(unsafe) private static var made = 0
    let generation: Int = MockSocket.connectionsLock.withLock {
        MockSocket.made += 1
        return MockSocket.made
    }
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
    /// The sends this server took, by client ID, with the message each made, as
    /// the plugin's ledger keeps them: one sent again is answered with its first
    /// `sent` and runs nothing. A refused one is not kept.
    nonisolated(unsafe) static var taken: [String: String] = [:]
    /// Stops' and interrupts' first answers, by request ID: one sent again gets that answer.
    nonisolated(unsafe) static var answered: [String: JSON] = [:]
    /// Every send frame, and every stop and interrupt, in order, and the requests of those that ran.
    nonisolated(unsafe) static var sends: [JSON] = []
    nonisolated(unsafe) static var stopsAndInterrupts: [JSON] = []
    nonisolated(unsafe) static var ran: [String] = []
    /// How a connection drops before its answer: `unheard` before the server
    /// reads the command, `taken` once it ran.
    enum Cut: String { case unheard, taken }
    /// The cuts the next sends meet, in turn (`MUX_CUT_SENDS=unheard,unheard`).
    nonisolated(unsafe) static var cutSends: [Cut] =
        (ProcessInfo.processInfo.environment["MUX_CUT_SENDS"] ?? "").split(separator: ",").compactMap { Cut(rawValue: String($0)) }
    /// The cuts the next stops and interrupts meet, in turn.
    nonisolated(unsafe) static var cutRequests: [Cut] = []
    /// Sends a restart lost, `{client_id, id, topic}`, told to the device after
    /// each snapshot or welcome until each arrives again.
    nonisolated(unsafe) static var lost: [JSON] = []
    /// Sends are taken but never passed on, as to an agent busy elsewhere.
    nonisolated(unsafe) static var holdsDelivery = false
    /// Names given with the agents rename action, by chat.
    nonisolated(unsafe) static var names: [String: String] = [:]
    /// Chats whose agent the stop action ended.
    nonisolated(unsafe) static var stopped: Set<String> = []
    /// Payment retries' agent runs on after a Stop: when the Stop reached it, until Force stop ends it.
    nonisolated(unsafe) static var stoppingSince: [String: Double] = [:]
    /// The chat whose agent ignores Stop, as one stuck in a tool does.
    static let stubborn = "t-payments"
    /// Chats whose agent runs an older build of its harness, until restarted.
    static let staleBuilds: [String: JSON] = ["t-checklist": ["running": "2.1.330", "installed": "2.1.331"]]
    /// Chats whose history read failed (`MUX_HISTORY_FAILED=t-docs,…`), `failed`
    /// or `retrying`, until a Retry reads it: they show none of their messages
    /// but the newest `MUX_HISTORY_KEEP` (0) meanwhile.
    nonisolated(unsafe) static var historyFailed: [String: String] = Dictionary(
        uniqueKeysWithValues: (ProcessInfo.processInfo.environment["MUX_HISTORY_FAILED"] ?? "")
            .split(separator: ",").map { (String($0), "failed") })
    /// Exited chats whose conversation can't continue (`MUX_ENDED=t-legacy,…`).
    nonisolated(unsafe) static var ended = Set((ProcessInfo.processInfo.environment["MUX_ENDED"] ?? "").split(separator: ",").map(String.init))
    nonisolated(unsafe) static var historyKept = Int(ProcessInfo.processInfo.environment["MUX_HISTORY_KEEP"] ?? "") ?? 0
    /// A Retry's read fails again (`MUX_HISTORY_RETRY=fail`).
    nonisolated(unsafe) static var historyRetryFails = ProcessInfo.processInfo.environment["MUX_HISTORY_RETRY"] == "fail"
    /// How long a Retry's read takes, in nanoseconds (`MUX_HISTORY_RETRY_MS`, 1500).
    nonisolated(unsafe) static var historyRetryTakes = UInt64(ProcessInfo.processInfo.environment["MUX_HISTORY_RETRY_MS"] ?? "").map { $0 * 1_000_000 } ?? 1_500_000_000
    /// The chats each `retry_history` named, in turn.
    nonisolated(unsafe) static var historyRetries: [String] = []
    /// Chats the restart action restarted: whether each was forced.
    nonisolated(unsafe) static var restarted: [String: Bool] = [:]
    /// How many times the app read `history`.
    nonisolated(unsafe) static var historyReads = 0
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
    /// Chats whose agent never answers on its own: a test sends its frames.
    nonisolated(unsafe) static var scriptedAgents: Set<String> = []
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

    /// As the worker marks them (docs/protocol.md `team_working`): an idle
    /// manager with an agent beneath it, at any depth, working, asking, or
    /// starting is `team_working`.
    static func teamWorking(_ topics: [JSON]) -> [JSON] {
        var states: [String: String] = [:]
        for topic in topics { states[topic["id"].string ?? ""] = topic["state"].string }
        func works(_ manager: String) -> Bool {
            var stack = teams[manager] ?? [], seen: Set<String> = [manager]
            while let member = stack.popLast() {
                guard seen.insert(member).inserted else { continue }
                if ["running", "question", "approval", "starting"].contains(states[member] ?? "") { return true }
                stack += teams[member] ?? []
            }
            return false
        }
        return topics.map { topic in
            guard topic["state"] == "idle", let id = topic["id"].string, works(id), case .object(var marked) = topic else { return topic }
            marked["state"] = "team_working"
            return .object(marked)
        }
    }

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
        ("aquarium", "/home/me/projects/aquarium"),
    ]
    /// The harnesses, as each snapshot and welcome lists them.
    static let harnesses: JSON = [
        ["id": "codex", "name": "Codex", "logo": logo("codex", dark: true), "capabilities": ["launch", "transcripts", "usage_limits"],
         "efforts": ["minimal", "low", "medium", "high", "xhigh"], "launchable": true, "running": true],
        ["id": "omp", "name": "OMP", "logo": logo("omp", dark: true),
         "capabilities": ["launch", "transcripts", "native_images", "native_interaction", "delivers_now", "changes_model_live", "session_profiles"],
         "efforts": ["off", "minimal", "low", "medium", "high", "xhigh", "max"], "launchable": true, "running": true],
        ["id": "claude", "name": "Claude", "logo": logo("claude", dark: false),
         "capabilities": ["launch", "transcripts", "native_interaction", "delivers_now", "mod_bridge", "changes_model_live", "session_profiles", "usage_limits", "sandboxes"],
         "efforts": ["low", "medium", "high", "xhigh", "max"], "launchable": true, "running": true],
        ["id": "opencode", "name": "OpenCode", "logo": logo("opencode", dark: true), "capabilities": ["launch", "native_images", "native_interaction"],
         "efforts": [], "launchable": true, "running": true],
        ["id": "agy", "name": "Antigravity", "capabilities": [], "efforts": [], "launchable": false, "running": true],
    ]
    /// A harness's logo blobs, as the server names them by content.
    static func logo(_ id: String, dark: Bool) -> JSON {
        var logo: [String: JSON] = ["svg": .string("logo-svg-\(id)"), "png": .string("logo-png-\(id)")]
        if dark {
            logo["svg_dark"] = .string("logo-svg-\(id)-dark")
            logo["png_dark"] = .string("logo-png-\(id)-dark")
        }
        return .object(logo)
    }
    /// How many logos devices fetched.
    nonisolated(unsafe) static var logoFetches = 0
    /// A harness's efforts; none for an id no harness has.
    static func efforts(_ provider: String) -> [JSON] {
        harnesses.array?.first { $0["id"].string == provider }?["efforts"].array ?? []
    }
    /// What new agents can run with, as `agents options` lists it: each
    /// harness's logins, and placement rules: gpu-box keeps Codex off and
    /// omp off this worker's Claude login; the fleet's mac keeps Claude off.
    static let launchOptions: JSON = [
        "default_provider": "claude",
        "ephemeral_after_ms": 1_800_000,
        "providers": [
            ["provider": "claude", "models": [
                ["id": "claude-opus-5-5", "name": "Opus 5.5", "login": "claude"],
                ["id": "claude-fable-5-2", "name": "Fable 5.2", "login": "claude"],
                ["id": "claude-sonnet-5-5", "name": "Sonnet 5.5", "login": "claude"],
                ["id": "claude-haiku-5-5", "name": "Haiku 5.5", "login": "claude"],
                ["id": "claude-fable-5-2[1m]", "name": "Fable 5.2 (1M context)", "login": "claude"],
            ], "team": ["model": "sonnet", "effort": "high"],
             "logins": [
                ["provider": "claude", "source": "own", "label": "Claude · This worker"],
                ["provider": "claude", "source": "coordinator", "label": "Claude · Coordinator"],
             ],
             "default_login": ["provider": "claude", "source": "own"]],
            ["provider": "codex", "models": [], "team": ["effort": "medium"],
             "logins": [["provider": "codex", "source": "own", "label": "ChatGPT · This worker"]],
             "default_login": ["provider": "codex", "source": "own"]],
            ["provider": "omp", "models": [
                ["id": "anthropic/claude-opus-5-5", "name": "Opus 5.5", "login": "claude"],
                ["id": "anthropic/claude-sonnet-5-5", "name": "Sonnet 5.5", "login": "claude"],
                ["id": "openai-codex/gpt-5.5", "name": "GPT-5.5", "login": "codex"],
                ["id": "ollama/qwen3-coder", "name": "Qwen3 Coder", "login": "native"],
            ], "team": [:],
             "logins": [
                ["provider": "claude", "source": "own", "label": "Claude · This worker"],
                ["provider": "claude", "source": "coordinator", "label": "Claude · Coordinator"],
                ["provider": "codex", "source": "coordinator", "label": "ChatGPT · Coordinator"],
                ["provider": "native", "source": "own", "label": "omp's own login"],
             ],
             "default_login": ["provider": "claude", "source": "own"]],
            ["provider": "opencode", "models": [], "team": [:],
             "logins": [["provider": "native", "source": "own", "label": "opencode's own login"]],
             "default_login": ["provider": "native", "source": "own"]],
        ],
        "placement": [
            "gpu-box": [
                "codex": ["reason": "Codex stays off the GPU box"],
                "omp": [
                    "logins": [["provider": "claude", "source": "own", "reason": "The GPU box takes Claude only from the coordinator"]],
                    "default_login": ["provider": "claude", "source": "coordinator"],
                ],
            ],
            "mac": ["claude": ["reason": "Claude stays off the Mac"]],
        ],
    ]
    /// Where each agent the create action started takes its logins.
    nonisolated(unsafe) static var createdLogins: [String: JSON] = [:]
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
        default:
            // An app's page of the mock's apps, else the chats' own last page.
            if let name = MockApps.name(ofBlob: blob), let page = MockApps.pages[name] {
                ["page": .string(name), "title": .string(page.title), "blob": .string(blob)]
            } else {
                ["page": "2026-10-30-retry-race", "title": "Retry race", "blob": .string(blob)]
            }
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

    /// Subagents working for a chat's agent, whatever its state: one in a
    /// call, one waiting on a dialog, one that started minutes ago.
    nonisolated(unsafe) static var subagents: [String: JSON] = [
        "t-thinking": [
            [
                "id": "a-totals", "description": "Find where cart totals round", "status": "running", "kind": "Explore",
                "model": "claude-sonnet-5-5", "started_ms": .number(MockSocket.base + 540_000),
                "activity": "Reading the totals module",
                "tools": [["name": "Grep", "detail": "roundTotal"], ["name": "Read", "detail": "src/cart/totals.ts"]],
            ],
            [
                "id": "a-tax", "description": "Check tax rules for the EU", "status": "waiting", "kind": "general-purpose",
                "model": "claude-opus-5-5", "started_ms": .number(MockSocket.base + 420_000),
                "tools": [["name": "Bash", "detail": "bun test tax"]],
            ],
            [
                "id": "a-review", "description": "Review the checkout diff", "status": "running", "kind": "Plan",
                "started_ms": .number(MockSocket.base + 120_000),
                "tools": [["name": "Read", "detail": "src/checkout/pay.ts", "done": true]],
            ],
        ]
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
        if MockHosts.handle(frame, self) { return }
        if MockFleet.handle(frame, self) { return }
        if MockSharing.shared.handle(frame, self) { return }
        if handleDiffUi(frame) { return }
        if handleForgesUi(frame) { return }
        if handleUi(frame) { return }
        if handleCommand(frame) { return }
        if handleVoiceCall(frame) { return }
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
                pushLost()
                return
            }
            if frame["token"].string == MockServer.token {
                push(snapshot())
                push(uiFrame())
                push(lanesFrame())
                pushLost()
                ringLater()
                alertLater()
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
            Self.sends.append(frame)
            let client = frame["client_id"]
            if !Self.cutSends.isEmpty {
                let cut = Self.cutSends.removeFirst()
                close()
                // Unheard, it runs nothing; taken, it runs and its answers go nowhere.
                if cut == .unheard { return }
            }
            if let first = client.string.flatMap({ Self.taken[$0] }) {
                push(["type": "sent", "client_id": client, "id": .string(first)])
                return
            }
            Self.lost.removeAll { $0["client_id"] == client }
            let id = next()
            let topic = frame["topic"]
            if let missing = (frame["attachments"].array ?? []).first(where: { $0["upload"].string.map { !Self.uploads.complete($0) } ?? false }) {
                push(["type": "send_failed", "client_id": client, "message": .string("The upload \(missing["upload"].string ?? "") isn't complete.")])
                return
            }
            if let chat = topic.string, Self.sandboxes[chat]?["state"] == "stopped" {
                // Refused before anything reached the sandbox.
                push(["type": "send_failed", "client_id": client, "reason": "sandbox_stopped", "message": .string(Self.sandboxStopped)])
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
            if let client = client.string { Self.taken[client] = id }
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
            // As the router: a plain message while the question waits is held
            // until it ends; a reply to its live menu answers it.
            let held = tracked && topic == "t-question" && Self.asked.page != nil && frame["reply_to"].isNull
            // Mid-turn, Claude and omp hold a prompt for the turn's end: waiting until then, or Send now.
            let chat = topic.string ?? ""
            let midTurn = tracked && Self.turnChats.contains(chat) && Self.running.contains(chat) && frame["reply_to"].isNull
            // Held behind the question, or by Claude mid-turn: the owner may still take it back.
            if held || midTurn { message["cancellable"] = true }
            event(["type": "message", "message": .object(message)])
            if Self.holdsDelivery { return }
            if awaitingApproval {
                // Refused, then why, as the server says it: two outcomes.
                let reason = message["kind"] == "voice"
                    ? Self.approvalVoiceRefusal : "The agent is waiting on an approval. Nothing was sent; send it again once it is answered."
                refuse(topic, id, reason)
                return
            }
            event(["type": "delivered", "id": .string(id)])
            if held {
                Self.asked.held.append(.object(message))
                return
            }
            if midTurn {
                Self.midTurn[chat, default: []].append(.object(message))
                return
            }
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
            if topic == "t-question", let menu = frame["reply_to"].string, menu == Self.liveMenu {
                if answerText(frame["text"].string ?? "", menu: menu) {
                    Self.asked.record(message: .object(message))
                } else {
                    push(["type": "toast", "text": "Question view changed. Use the latest question buttons."])
                }
                return
            }
            if topic == "t-dialog", let menu = frame["reply_to"].string {
                if !replyDialog(frame["text"].string ?? "", menu: menu) {
                    push(["type": "toast", "text": "Question view changed. Use the latest question buttons."])
                }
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
            // A test plays this chat's agent itself.
            if let chat = topic.string, Self.scriptedAgents.contains(chat) { return }
            if Self.turnChats.contains(chat), !words.hasPrefix("/") {
                playTurn(chat, prompt: words)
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
            Self.presses.append(frame)
            if frame["data"] == "n:now" {
                sendNow(frame)
            } else if frame["data"] == "n:cancel" {
                cancelWaiting(frame)
            } else if pressDialog(frame["data"].string ?? "") {
            } else if pressApproval(frame["data"].string ?? "") || pressSecret(frame["data"].string ?? "", vault: frame["vault"].string, value: frame["value"].string) {
            } else if !pressExtra(frame["data"].string ?? "", on: frame["message"].string ?? "") {
                press(frame["data"].string ?? "", on: frame["message"].string ?? "")
            }
        case "media":
            // Videos stream from MUX_MEDIA, an http server with the test videos.
            let blob = frame["blob"].string ?? ""
            let request = frame["request"]
            server?.ask(blob)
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
        case "fetch" where (frame["blob"].string ?? "").hasPrefix("logo-png-"):
            let blob = frame["blob"].string ?? ""
            Self.logoFetches += 1
            if let data = MockLogos.png[String(blob.dropFirst("logo-png-".count))] {
                push(["type": "blob", "blob": .string(blob), "mime": "image/png", "data": .string(data)])
            } else {
                push(["type": "error", "id": frame["request"], "message": "No such blob"])
            }
        case "fetch" where MockApps.name(ofBlob: frame["blob"].string ?? "") != nil:
            push(MockApps.fetch(frame["blob"].string ?? "") ?? .null)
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
            if Self.picturesWithheld, blob.hasPrefix("gen-") {
                push(["type": "error", "code": "request", "request": "fetch", "id": frame["request"], "message": "The attachment is no longer available"])
                return
            }
            if let picture = Self.pictureData[blob] {
                push(["type": "blob", "blob": .string(blob), "mime": "image/jpeg", "data": .string(picture.base64EncodedString())])
                return
            }
            if let picture = Self.drawnData[blob] {
                push(["type": "blob", "blob": .string(blob), "mime": "image/png", "data": .string(picture.base64EncodedString())])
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
        case "page" where ["home_pin", "home_unpin"].contains(frame["action"].string ?? ""):
            // As the server: the answer, then every device's `home` event with the whole list.
            let (reply, changed) = MockApps.changeHome(frame)
            push(reply)
            if changed { event(["type": "home", "pins": MockApps.homeList]) }
        case "page" where ["open", "watch", "unwatch"].contains(frame["action"].string ?? ""):
            // open, watch, and unwatch (MockApps).
            push(MockApps.page(frame) ?? ["type": "page_result", "request": frame["request"], "ok": false, "message": "That page is no longer available"])
        case "page":
            // As the server: pins answer with the chat's topic event; state lives beside the page.
            let args = frame["args"]
            let info = Self.page(args["blob"].string ?? "")
            // The apps' pages (MockApps) by their own blobs; the chats' pages by theirs.
            let name = MockApps.name(ofBlob: args["blob"].string ?? "") ?? info["page"].string ?? ""
            if MockApps.name(ofBlob: args["blob"].string ?? "") != nil { MockApps.seed() }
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
            // A pinned page's glance, or the chat it is pinned in, reaches its Home Screen pin.
            if ["save", "pin", "unpin"].contains(frame["action"].string ?? ""), MockApps.home.contains(name) {
                event(["type": "home", "pins": MockApps.homeList])
            }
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
            // A stop or an interrupt runs once by its request, as the plugin's ledger keeps it.
            if ["stop", "interrupt"].contains(frame["action"].string ?? "") {
                Self.stopsAndInterrupts.append(frame)
                if let request = frame["request"].string, let first = Self.answered[request] {
                    push(first)
                    return
                }
                if !Self.cutRequests.isEmpty {
                    let cut = Self.cutRequests.removeFirst()
                    close()
                    if cut == .unheard { return }
                }
                Self.ran.append(frame["request"].string ?? "")
            }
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
                Self.historyReads += 1
                value = Self.tagged(frame["args"], ["entries": .array(Self.history(now: now))])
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
                // MUX_PROJECTS_FAIL=N refuses the first N reads.
                Self.projectReads += 1
                if Self.projectReads <= Self.projectsFailing {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "Vendetta couldn't read the projects."])
                    return
                }
                // Every record, most recently used first. A fresh Vendetta with no
                // project yet (`-UITestNoProjects` or MUX_NO_PROJECTS) lists only Chats.
                let fresh = ProcessInfo.processInfo.arguments.contains("-UITestNoProjects")
                    || ProcessInfo.processInfo.environment["MUX_NO_PROJECTS"] != nil
                let all = Self.projectChoices["projects"].array ?? []
                value = Self.tagged(frame["args"], ["projects": .array(fresh ? Array(all.prefix(1)) : all)])
            case "project_set":
                let set = projectSet(frame["args"])
                guard set.ok else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": .string(set.message ?? "Refused")])
                    return
                }
                if let renamed = set.renamed {
                    Self.projectColors[renamed.to] = Self.projectColors[renamed.from]
                    if let group = (snapshot()["groups"].array ?? []).first(where: { $0["name"].string == renamed.from }),
                        let id = group["id"].string
                    {
                        Self.groupNames[id] = renamed.to
                    }
                }
                if let color = frame["args"]["color"].int,
                    let name = Self.records.first(where: { $0.id == frame["args"]["id"].string })?.name
                {
                    Self.projectColors[name] = UInt32(color)
                }
                push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true, "value": [:]])
                event(["type": "projects"])
                for group in snapshot()["groups"].array ?? [] where set.renamed.map({ group["name"].string == $0.to }) == true {
                    event(["type": "group", "group": group])
                }
                return
            case "options":
                value = Self.launchOptions
            case "info":
                // As a Claude agent's records read: model, context, session, and limits.
                let soon = (now + 8_040_000)
                let choice = Self.agentChoices[frame["args"]["topic"].string ?? ""] ?? (name: "Opus 5.5", effort: "xhigh")
                var info: [String: JSON] = [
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
                if let logins = Self.createdLogins[frame["args"]["topic"].string ?? ""] { info["logins"] = logins }
                value = .object(info)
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
                    Self.ownerRemoved.insert(topic)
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
                // The stubborn one runs on, stopping, until Force stop.
                let topic = frame["args"]["topic"].string ?? ""
                if topic == Self.stubborn, !Self.stopped.contains(topic) {
                    // MUX_STOPPING_LEAD_MS stamps the Stop that much later, so a slow isim run still sees it stopping.
                    let lead = Double(ProcessInfo.processInfo.environment["MUX_STOPPING_LEAD_MS"] ?? "") ?? 0
                    if Self.stoppingSince[topic] == nil { Self.stoppingSince[topic] = (Date().timeIntervalSince1970 * 1000 + lead).rounded() }
                    value = ["stopping": true]
                } else {
                    Self.stopped.insert(topic)
                    value = [:]
                }
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "force_stop":
                // As the server: only the process a Stop reached is ended, and the chat then shows it exited.
                let topic = frame["args"]["topic"].string ?? ""
                guard Self.stoppingSince.removeValue(forKey: topic) != nil else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "This chat's agent isn't the one Stop reached. Nothing was force stopped."])
                    return
                }
                Self.stopped.insert(topic)
                value = [:]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "restart":
                // As the server: refused as busy while it works or asks, unless forced; restarted, it
                // runs the newest build, so its chat no longer says it runs an older one.
                let topic = frame["args"]["topic"].string ?? ""
                let state = snapshot()["topics"].array?.first(where: { $0["id"].string == topic })?["state"].string ?? "exited"
                let force = frame["args"]["force"] == true
                let refusal: String? =
                    if state == "exited" { "It is no longer running. Nothing was restarted." }
                    else if !force && ["running", "question", "approval"].contains(state) {
                        "busy: It is working or waiting on a question. Nothing was restarted."
                    }
                    else { nil }
                if let refusal {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": .string(refusal)])
                    return
                }
                Self.restarted[topic] = force
                value = ["resending": 0]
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
            let before = frame["before"].string == "" ? UInt64.max : UInt64(frame["before"].string ?? "") ?? 0
            let limit = frame["limit"].int ?? 50
            let held = (Self.olderHeld[frame["topic"].string ?? ""] ?? []).filter {
                (UInt64($0["id"].string ?? "") ?? 0) < before
            }
            push([
                "type": "older_result", "request": frame["request"], "topic": frame["topic"], "before": frame["before"],
                "messages": .array(Array(held.suffix(limit))), "more": .bool(held.count > limit),
            ])
        case "retry_history":
            // As the server: `retrying` at once, then the messages and no `history`, or `failed` again.
            let topic = frame["topic"].string ?? ""
            Self.historyRetries.append(topic)
            guard Self.historyFailed[topic] == "failed" else { break }
            Self.historyFailed[topic] = "retrying"
            if let changed = topicJSON(topic) { event(["type": "topic", "topic": changed]) }
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: Self.historyRetryTakes)
                guard Self.historyFailed[topic] == "retrying" else { return }
                if Self.historyRetryFails {
                    Self.historyFailed[topic] = "failed"
                } else {
                    Self.historyFailed[topic] = nil
                    for message in self.snapshot()["messages"].array ?? [] where message["topic"].string == topic {
                        self.event(["type": "message", "message": message])
                    }
                }
                if let changed = self.topicJSON(topic) { self.event(["type": "topic", "topic": changed]) }
            }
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

    /// `MUX_LIVE_ALERT` (or a test): a live alert a moment after connecting,
    /// for the banner over other screens: `agent`, the coach's in its chat;
    /// `process`, a watcher's in the root chat, credited to its unit; `toast`,
    /// a toast instead.
    nonisolated(unsafe) static var liveAlert = ProcessInfo.processInfo.environment["MUX_LIVE_ALERT"]

    private func alertLater() {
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
    static let turnChats: Set<String> = ["t-checklist"]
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

    private func topicChanged(_ topic: String) {
        if let changed = snapshot()["topics"].array?.first(where: { $0["id"].string == topic }) {
            event(["type": "topic", "topic": changed])
        }
    }

    /// Runs a turn: running, then a reply, then what waited for it as the next turn.
    private func playTurn(_ topic: String, prompt: String) {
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
    private func runWaiting(_ topic: String) {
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
    private func sendNow(_ frame: JSON) {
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
    private func cancelWaiting(_ frame: JSON) {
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
            // No project is a chat in Chats, as the worker starts it; a record by its id, on a place.
            let record = args["project_id"].string.flatMap { id in Self.records.first { $0.id == id } }
            if args["project_id"].string != nil && record == nil { return refuse("project_unknown: no project has that id") }
            if let record {
                let named = args["place"].string ?? record.defaultPlace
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
                // As the server's refusal names it: "omp's own Claude login", "omp's coordinator ChatGPT login".
                let label = ["claude": "Claude", "codex": "ChatGPT", "google": "Google"][login["provider"].string ?? ""]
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
        // As the agent's records read once it moved: the model's name.
        var names: [String: String] = [:]
        for provider in Self.launchOptions["providers"].array ?? [] {
            for offered in provider["models"].array ?? [] {
                if let id = offered["id"].string, let name = offered["name"].string { names[id] = name }
            }
        }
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

    /// The sends a restart lost, after a snapshot or welcome.
    func pushLost() {
        if !Self.lost.isEmpty { push(["type": "lost", "sends": .array(Self.lost)]) }
    }

    func push(_ frame: JSON) {
        let frame = MockFleet.fields(frame, self)
        if frame["type"] == "agents_result", ["stop", "interrupt"].contains(frame["action"].string ?? ""),
            let request = frame["request"].string, Self.answered[request] == nil
        {
            Self.answered[request] = frame
        }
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

#if DEBUG
/// The harnesses' logos as the worker draws them: 96×96 PNGs of the provider
/// crates' SVGs, base64, by harness (`-dark` for the dark variant).
enum MockLogos {
    static let png: [String: String] = [
        "claude":
            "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",
        "codex":
            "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",
        "codex-dark":
            "iVBORw0KGgoAAAANSUhEUgAAAGAAAABgCAYAAADimHc4AAAABmJLR0QA/wD/AP+gvaeTAAANs0lEQVR4nO1dabRWZRV+NpgDYeKAQ5ZoaTnPmlOmplmJ2mASDmWpmZpTpqSlIU4hy2ktpxzSLA0JK2ulSaYMtjQnUC+KI0iRiqIiIHgFntbm7uv6OJ53OsP3fYDPv3u/c973PWe/wx6evY+gzUBydQD7ANgBwEYAPgNgzYZLFgJ4GcAUAC8AGAtgjIjMaOGwl2yQ7EPyVJL/JrmA6dB7HiJ5LMmPtfp5lhiQ7EfyKpKzWR1mW5trtfr52hYkVyR5Fsk5rA9vkzyT5Eqtft62AsltSD7H5uEJkhu3+rnbAiQPJ/kOm49ZJA9DG0Ka1RHJIQDOSrjldQAPAJgAYLr9vRyAVQCsA2AbANsBiN3rCeBUEbkUy5oASP4CwOCIS98CcAuAG0Xk0Yh2dfw7ARgI4FAAq0X0cQaAKwBsBuDTAPoCWNF+6wTwBoCJADpEZB6WdJA8JVJzGUzyoyX6WYXkOXb4hrAw4pr3SHaQvIHkPiR7YkkDyd3sQXy4m+THK+xzPZJjWD3+R/ISVZ2xJIDkGiT/E5iFg0n2qKFvXQ1Psx7MI3mxWeztC5K/Drz8Y2voU0h+h+Q01o+3SP4Qbazr+1wKJ9fQ507mymg2biHZG+0Ekvd6Bvz7ivtal+RvIw/WLPR8mkzyWZKPkJwacWbl4SmSn0U7gOTWnoFOrspZRnIlkj9L9CO9S/JOkkeT3JLk8jnt9iS5IcmjdLIkuEteIbkFWg1zhLnw7Yr6OMiEGYs37MBfraCn9hRbHTFC2ACtAsnNSc50DO5hM5zKrq7RCS9+LskLqlh1aqOQPN+0IB8mNc0lriokyS+RvNn0ZB8OL9FPX5K/Ijk/4eXfTvJTNSkYUwJ931Z1v3n7b+yypFmnyVYuyY9YP28mvPjHSe5Zz5MvNiHuD4xjIGrSs48k+TLTMKJAX1+15RyL11Qvb5bLQLcZko8GzoNVquxwfZL3sBhOSehnY9NUYtFJ8jKSq1b2sPFjXTOgDJxTVUfqjJrB4tgl0n1wib3QWNxFchO0ECR39xidM0u7LGxZpxx+eegX4Td6LqG9Z0juhzaBTRwXTi/T8HEJFqbP/+I11UlelOB/OTXPgEpczeMsSqZ7+MFF22poc3WP+j2pkPqtRlPkyx9Lcn+zLPOwIKKvfwT60CV+re65JV7SRiTvcLSvtsVWRdu29s/zjH/71Ma2ijDxVTU8tOGeLUoIYIynnwdJfq6kATU4woBaYPZMISGT/KRnwp6Z0lCviP14VDaIUlIAo3PuU2PnW0VeRoOReKSpgylQZeNHJJcr0KdOljzcm9LI0MAAR6iBlHNflStgTBk+j0XifDp6DJ4kuVdiv8p1ysMbsQ1sFnDH3uaaGRUL4OaUB8+EI4cHzq4pia7rkWoDRfbf39POOjENuA4p2oxyah+tFAC7ts3BAdfxNOMlqTW/qzkHY6FcpiHaT8QEKGYLebSY7gF4DZ5WCIBdL3NgwCc117yYvXPOiO8nulWmmnYoHh+ZC/uGHuY6z83HRbyMpgqA5PYRDrGRIf+8+XSGWrAmFqp6b+1oz2W0ftM3iOUsaJGHjhjmQkkBjI0VAMm1LeC/oEqPqEXBfFtwFvqir1ErPrMiXa6UA0L+DBeOiHyAWgVAcgWSgyKIV4+UCZKbpTyR8dCJe6JNYnWpuLBHEdUz2o9fpwBIHkjy+YSXUtaG0Jd5QqIDssPucWFzX4fjHTfdnjDoygXArhBnyE3hw31lXAzm47myIFMiu12tkNdHDzvRNQ8rD/egNViNpBJoxwPY23HNMwD6Wz5Zh+MaXfaqPl/duFfHQvPOROR4ANsC+CeK4wUReTf3FzUQPJLbuUkrYFzCbJplOv8KGZVSGXGvBnxXg0p6UvdP3Aq7cb2v0V08N/ZtIwHMt8C8c0waFSN5eSCoo3u1a1XFPKcqAz+1iRCLAb4Gv+Z6cSnx1ZoFMNqldzva28SiZT78iaTmBxSCOiNJ3hTp1jgkFPzOQ/6e1VwBTFYSVso4Mu3uFwjszzPeUBm1dQ+SLwYEoKtlS1cDezluWphCHa9YALONdtiduVIYkdSW9/1EBftY2ZyAIf7oBz285pgq7sGrRwA3FHgPoT6GMYwHSO5YsP0edv74cEn2Pp3h0zztVs4sc0ACfzcLmm+mQrgxZfIpRGShiJwE4CrPZSdkDTIVwEsAZjpuKDQblhC86ph8+k7U/aLMi9MLqK0qBFcETGMpFyzWmYho+uYTjhuSIkIVQprQhxb7UE7/+QDysiFXBjBUMyZV/49tVETmA1Ct503HJf0bD+TuQ1YtzjzsrQdMZN+drjGl2BPNhIjMEZGfA9gUgMvtsiGAv5D8eywJTER0dZ3pmVzfywrgDsfFqoUcnjCjZjg6nFQ00N0MiMhkETnIVrxrN9CAygSS341s9loATzt+G7CYjWUnuItY9Wzsi1OSU4QVuk/OffdnrrsJ9WtBDzqu62lsQCX75uHd2LRaa8eFL76/AvQEBzDc0Y4WTTo6pkMRGWGFlsY4LtHs9FEW+Niw8Va0CURkgYhcA0ALfOSp0Hoo7xbZnHp1Zzl+WxSgaTS0blShOS7WmOq6MT2KyOMiol7Ig21bcnU+0SiJedkkLReIVeDSiZmHXpFtvOPRiLZeTAAi0uE5C5T6fXPKHi4if7DDTQt0zHHMpNMAPGsH3dKKux3/V/ahZF0NenK/57hBD6grUsx1EZkrIueZuvc7xwpbK1MTbtGtWHrwmOP/mryx/mICEBE9tX3lXI4BoMkQSS9IRKaJiGpTyo15CMsWJnt+W8dVTkyrTIXoHr1rLCfwDslzy1RPaehvebNoZ8ZoQZl7O8sQFRracRGD85kbJDf18N0b1dMvpAwk00dvcwUrccqF/5b0Uh7gIRq3gwC+7LvpGwxDXda/KVNuhuQGllLKqijqxnEdFWqziQJwBfX7+276OuMxx+K0K5YMbEwICHuEL93JQpK/jGS5NUUAlmmfnrhhrK9UTLX9veiW0SMiuN4t7JVy7pueMNZmCWBnzxjcTI1EdlgW95bk46xK8tKAW2MR+UoD7Mblpye2fZ1tla0QgBb9yMOsUBgvJV00ijuZCnblDIeC6z4o4WubFF9QDQJQjTEPD+vvPTyRsA9kwRjOBfB8RN89zW5QLeTkvKyaEERkkoh8xQhYSsSKhQaZBojI7iLicrXXDuMu7euzkF0C6BtwMGlYbZDH0dSIPmbcqW2hLzMZIvI38538K3CpujzOBrCJOQZbDeUDueylO0N0Dhd6Z7iTlycmcivXU72i0VB7w8NfjdWQmroFmcHpOptmdMcDXCvAtV2wMXxn3MmTLJgdmp3dUFbaeMsu7xNRXV1Lv4zu9h7mQPfSXUXkYBHRraddoGFJFyN6uLq9nXeaZuHC2iXShbKYTvKYLAPPcr6GBOpMa32iI2K5S81cAVbOZrpntaqX2NvADp4H36qChLksJpgh1i1EX71RNesvTIhVN1UAZpMo7dGFkTGDVQm6cGCFKaNZTKmrClYTBaBFXV3oDM7+hoZedzRyWYGkaU0bKoPHU5OmcxjNymyoTQC2enXl+3B+yqBdxZlcyRB1lA14zb4LU7gKlrG/8zj9lQnAXN7KlA5xQ+N9ZSTPcDSkW0qhEKKlhF4U4SzrLFsFy9KbfBW+KhGAckkj4iczkwtLkdzO0+DVBd9LTEroXWWqYCXkdY0rIwArf3NthA00P4VZlx2ALps8zHWpowVSQu+z82ZsmSpYltl4oiffOYvLA+3ptuLCM5Gf25pfqnoiydM8jV+JNgG7apemeG+nhoJIVpCvDOaWrsZly1nLhOVBZ8Dn0UKwaxv4a8JL0TFfH8NVDfjxQ9BQ6o6Vff8l0FHprSgVVmFxWGJ9B00C2Tahjx8UfPnDy5RWc2kuvrLED1daoDSszh4ViJhl8ZJmKaZG6axyegomemO8ZWCRp1DQvFYKOrvqWTyW8ELm2OrtVdBwiz3M1cg8pI5PsWQHpV+K8OHFlCWe0G8/q9QVC7VTbtUiejVNOG1/vNkzzftegGUChjSNTvNiVkGo6h3hEc2bjbtW0Ler+N7sKr/4VLR+dKhMPY319uMiZwO7NK9BiQyHl636VeltwMoRuFColl2lMNZcjBC69+GRZjlunPeC2GVAbWpaxx8j6ns2Yp6V2qnqsyjqSn+hitoZtcJcCWoNpqLTjKAnLQYwNVGVbMSfi/qkPM+lNoIL+uXu9oExvlKMoKrQkZfmVMHzaJ1s38Fb+mypHOYDP6ZkafvaK9pGPMdhAafarWhnGJNtaIDpXAbP12Fn2AQ6LRC1e7Vd02xdBayHBWK6RTGuyk9EmbPNF7ulrQp/vc92hLkM9rQCSxMiaY4LI66ZaYGiPiXGpsVVT4q0dDWHban4oPPyxpHRgLR+TK2b2TwXwCuWxqPpUfqBz4simpxlidD6WcTxlmYbGoOmnepnzY8EEONAvFhEfoKa0XbJcCSV8nhhwthmWCroUwBeM4FqvQalraynNEUA6jaP/Q6wks/OtuTCZRPs8l6m8IqqwrzGj1Is02DXF+tU528W1M+lFMsPkXELD6lRvaWttDOK0OeXGZD8hH2ltajbwlWW+YrYjzN8CCwSxBqW7PFYwQ8403z5x6dyS5cZLQiRsFi0Ut0101BVTDXSNB1K8xeUSfc2gNctW2YigEcA3KdZ+60eeyP+Dw32I3QCtYZBAAAAAElFTkSuQmCC",
        "omp":
            "iVBORw0KGgoAAAANSUhEUgAAAGAAAABgCAYAAADimHc4AAAABmJLR0QA/wD/AP+gvaeTAAADJUlEQVR4nO3cO2gUQRwG8G829/Byd4mmMBKCoAZfpLEQQRsFIYWFhXaSLmolJmAlKZJYiIWoIBZqaSdYiAbs1E5sjQTJpYqQIGLCbl57yY3sJUbNa2/3bu9/mft+sORCZrLD/7ub212YAYiIiIiIiIiIiIiIiIhMpvwaZDKZTgA9SqlUdYZkBq31PIBnjuOMlBVANpsdB3CgoqOrHznbtju2a2CV8E9Y/PAO+TUoJYAN9qUVzrVbSMdDDcoo6TiKtWht9J1MNhUL2qExBjw5G0dzUuHrzwJufMijnt07E8exFgszixpX3rmYXwrWP/AnoCmpisX3tGXCpW6StvRKDbyaNCWC16PBr0EymRz493cnD8zlgbgFPB9ZxoSjUc8mZjX2JBVe5Zbxeaqw4e+u6w6WexVU3xUuk23bqtwpyLuepRC01nN+bUoJ4A5DCFd8pdSQX7uKf4tms9nbAPoBbHXnPK61vug4zhcIKHFKfWrb9vUqDCfcfYCP7YrvOeg92ojgvDtSFAH4PjPic6VoA6AAGIAwBiCMAQhjAMIYgDAGIIwBCGMAwhiAMAYgjAEIYwDCGIAwBiCMAQhjAMIYgDAGIIwBCGMAwhiAMAYgjAEIYwDCAq+Q2YkWbrWeV1o/BnCkxC7XgFQ3FIYTS26Pejg9HdXYjA9A97WnXO2+BLA7YNcUNC7lreR3ADcjGp75U1BeuYdDFH+NVvoUImR8AFCF2PolVpeHF4vH7OqCutFfBVx4vYjej5stOFSRzhLmB7BObkbj/USheIxNrywV+DRZKB4vRgMucayAugug1jAAYQxAWN0FoKA3vLZWV8r9+VlNxt8HrHe8xULvidjaa0/X/gZc7Sygo7n670fjA9CIzQN/V7DHLKD/5P+7jOxtVLh7OrFF/+K+P5ExfgpKZCe/ARgL218p/QYRMv4ToAawtNCnulSDHgTUUejS1kZ773wF/TaR+XE/yvEZH4Bn14Mpb9evbtQg46egWscAhDEAYQxAGAMQxgAMDMC75POTi+C8O1LF7wO8zZh8tjr2dpN9VOnzEhERERERERERERERERFq0G8GDLZMAiqwxgAAAABJRU5ErkJggg==",
        "omp-dark":
            "iVBORw0KGgoAAAANSUhEUgAAAGAAAABgCAYAAADimHc4AAAABmJLR0QA/wD/AP+gvaeTAAAC+0lEQVR4nO3cPWgTcRjH8d+TphcrtoqDdRDBUnyjgw4iiptCByexu0vVTVtwkg6+DE6Kgou6OLiIixTtXJx0cxFqaXTxpcXBvpnkLiWPXFKLrbbXS3P3pHe/DxxJy/2TP/dN7rgjCUBERERERERERERERESUZBK0guu6PSLSD6AtniklRlFVn+RyuQ8bCuB53icA+xo6tfTIO47TvdEA2tAppYzjOGtu40xdjzo3BR0fhbrzSDt152vbYnaqrvHZ0CO8AvT5FaA0C9l9COi7h1QbHgKmPgJbOoALT4HWcIfK8O8Ad6668X068y308MSZ+V67Lc1Ci7XtEu07oL0TcuoS9PNb4Mg5pJ2cHoC+fwnpOgF0dIYfH7QCD8L2B+HiBueQZoWgFQIDiMhtRqhLQURuIW7lcvm653kFf9e1ypL3z65hxFt9Xn8vj+KaT33nAWtQ1aGAyxZdi5c2KIoA67xmxOtKEQagEBjAGAMYYwBjDGCMAYwxgDEGMMYAxhjAGAMYYwBjDGCMAYwxgDEGMMYAxhjAGAMYYwBjDGCMAYwxgDEGMMYAxgI/nh7WOj/O/thxnMuISela5xlRfQjgQIhhRQhGnAWvX+5PT0c1t/Bf0NhkdHBPm6feCwA7Qg5tg+J8OZP7CuBqRNNL/i6oLN7+Ojb+EhU9jgglPgCksuxdPl8G+kbc6vJrofa/sZ8VnB12MfCm/L8HiHQvkfwAK+RnFKNfKtVlYrp2uHo3Wakuz8YWi8QodQGaDQMYYwBjqQsg0H/uZxbPhv7cxinx5wErHd6ZwcDR7NJ9X+/eFlzsqaB7e/yvx8QHUGSLQGXp72wGGDrWumydXVsFd046q4zXSL8nnfhdkNM+OQ5got7xIvoKEUr8O0BuYKE0KL3SojcBOQhd3/Uv/5Uv0NfOth93I51fGi7GNbPE74KaHQMYYwBjDGCMAYwxQAID+D/0uiYRyUfwvJtSw88Dgn7q2N/42Wz2gYi4jX5uIiIiIiIiIiIiIiIiIkKT+Q2rnAX+6zpaPwAAAABJRU5ErkJggg==",
        "opencode":
            "iVBORw0KGgoAAAANSUhEUgAAAGAAAABgCAYAAADimHc4AAAABmJLR0QA/wD/AP+gvaeTAAABcElEQVR4nO3bsWnFMBRAUSmKPYYNqTKP67RJVvAqSZ110hgMrjXEb4RQCBnAv4mvMffUD15x4TVCMdxhGIa3GOPHPbP601p7zzl/hh0PewP6XwaAGQBmAJgBYAaAGQBmAJgBYAaAGQBmAJgBYAaAGQBmAJgBYAaAPQI7t9baSzihGONXCOH56gFuOefvcELjON6O3ukJghkAZgCYAWAGgBkAZgCYAWAGgBkAZgCYAWAGgBkAZgCYAWAGgB3+ItZ1Xb8sy+7vQcI0TX0p5doBUkq/O1/DCaWUtqMDeIJgBoAZAGYAmAFgBoAZAGYAmAFgBoAZAGYAmAFgBoAZAGYAmAFgBoAZAGYAmAFgBoAZAGYAmAFgBoAZAGYAmAFgBoAZAGYAmAFgBoAZAGYA2OGf9Gqt/bquWzihWmt/+QCllKd5no9ee1qeIJgBYAaAGQBmAJgBYAaAGQBmAJgBYAaAGQBmAJgBYAaAGQBmAJgBAusHx14sqpgoCLAAAAAASUVORK5CYII=",
        "opencode-dark":
            "iVBORw0KGgoAAAANSUhEUgAAAGAAAABgCAYAAADimHc4AAAABmJLR0QA/wD/AP+gvaeTAAABbUlEQVR4nO3bsWnEMBxG8X+M7Np4hGucXbxC2iRLeJGkvnXSewqV1xiZcE1aXxM9cbxfLfgMD9QYvcQDcs4fEfH1yFn9+Zym6TtOdGcH9L8MADMAzAAwA8AMADMAzAAwA8AMADMAzAAwA8AMADMAzAAwA8AMAEvA5tZ13Vs06DiOa0S8PnuA2ziOP9GgnPOt9qZXEMwAMAPADAAzAMwAMAPADAAzAMwAMAPADAAzAMwAMAPADAAzAKz6H7F934dlWU5fDxLu39b3/XMHKKXcN9+jQaWUrXYAryCYAWAGgBkAZgCYAWAGgBkAZgCYAWAGgBkAZgCYAWAGgBkAZgCYAWAGgBkAZgCYAWAGgBkAZgCYAWAGgBkAZgCYAWAGgBkAZgCYAWAGgBkAVv2RXkppmOd5iwallIbqm9UHU7qs61p7tlleQTADwAwAMwDMADADwAwAMwDMADADwAwAMwDMADADwAwAMwDMADADBOsXwQEiSI7hR/UAAAAASUVORK5CYII=",
    ]
}
#endif
