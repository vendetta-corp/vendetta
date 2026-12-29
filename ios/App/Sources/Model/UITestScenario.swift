import Foundation
import VendettaKit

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
    func makeComputers() -> Computers {
        // `-UITestKeepData NAME` keeps the chats and kept files across launches.
        let name = Self.argument("-UITestKeepData").map { "uitest-\($0)" } ?? "uitest-\(UUID().uuidString)"
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(name)
        let credentials = paired
            ? StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "mock-device")
            : nil
        // Each launch starts with the default bar.
        if Self.argument("-UITestKeepData") == nil {
            UserDefaults.standard.removeObject(forKey: BarLayout.storageKey)
            UserDefaults.standard.removeObject(forKey: NavPage.storageKey)
            Computers.keys.forEach(UserDefaults.standard.removeObject)
            [AppModel.draftsKey, AppModel.draftAttachedKey, AppModel.newAgentDraftKey].forEach(UserDefaults.standard.removeObject)
        }
        let computers = Computers(factory: MockServer(), keychain: MemoryCredentialStore(credentials)) { .at(base, $0) }
        let model = computers.model
        // Each launch starts with no page marks drafted, as kept drafts outlive the mock's data.
        for key in UserDefaults.standard.dictionaryRepresentation().keys where key.hasPrefix("ui-marks:") {
            UserDefaults.standard.removeObject(forKey: key)
        }
        // `MUX_DRAFT=TEXT` starts the running chat (or `MUX_DRAFT_CHAT`) with TEXT typed, for isim, whose keyboard covers the composer.
        let environment = ProcessInfo.processInfo.environment
        // `MUX_TAB=more` or `tasks` starts on that tab.
        switch environment["MUX_TAB"] {
        case "more": model.tab = .more
        case "tasks": model.tab = .tasks
        default: break
        }
        MockSocket.startMidTurn()
        MockDemo.apply()
        // A voice call talks to the mock's ElevenLabs, with no microphone or speaker.
        model.voiceTransports = [ElevenLabsModule(make: { (MockElevenLabsLine(), MockCallAudio()) })]
        // `MUX_PINS=a,b` starts with those projects pinned.
        if let pins = environment["MUX_PINS"] { MockSocket.pinned = Pins(projects: pins.split(separator: ",").map(String.init)) }
        // `MUX_PINNED=t-a,t-b` starts with those chats pinned.
        if let pinned = environment["MUX_PINNED"] { MockSocket.pinned.agents = pinned.split(separator: ",").map(String.init) }
        // `MUX_PUSH_TAP=TOPIC[,fleet=KEY]`: launched by tapping a push, before any chat is listed.
        if let tap = environment["MUX_PUSH_TAP"] {
            let parts = tap.split(separator: ",", maxSplits: 1).map(String.init)
            model.openPush(Self.pushTap(parts[0], fleet: parts.count > 1 ? parts[1] : nil))
        }
        // `MUX_NEW_AGENT=PROJECT` starts on that project's New agent, `MUX_NEW_AGENT_DRAFT` (its `_` read as spaces) typed.
        if let project = environment["MUX_NEW_AGENT"] {
            let draft = environment["MUX_NEW_AGENT_DRAFT"]?.replacingOccurrences(of: "_", with: " ")
            Task { @MainActor in
                // Once online, as a person opens it: the form reads its projects as it opens.
                while !model.synced { try? await Task.sleep(for: .milliseconds(100)) }
                model.newAgentAsk = NewAgentAsk(project: project, draft: draft)
            }
        }
        if let draft = environment["MUX_DRAFT"] { model.setDraft(draft, for: environment["MUX_DRAFT_CHAT"] ?? "t-running") }
        return computers
    }
}

/// A coordinator and one of its workers, for the fallback scenarios: the mock's one world served
/// at two endpoints, the paired server (the coordinator) and `wss://desk.mock.invalid/v1`.
///   MUX_FLEET=1             the coordinator names worker desk in welcome and snapshot
///   MUX_FLEET_UNLISTED=1    its welcome and snapshot list no workers, though its chats run on two
///   MUX_FLEET_ID_NAMES=1    desk names vm's chats' worker by its id alone
///   MUX_FLEET_LATE_KEYS=1   back up, the coordinator names no chat's `fleet_key` until
///                           vendetta://mock-fleet/keys, when each chat is told again with it
///   vendetta://mock-fleet/down   it stops answering: its sockets close, new ones fail
///   vendetta://mock-fleet/up     it answers again
///   vendetta://mock-fleet/vm-down  it no longer hears worker vm: a `workers` event says so
///   vendetta://mock-fleet/vm-up    it hears vm again
///   MUX_FLEET_WORKER=1      the paired server is worker desk itself (`self_worker`): its list has
///                           no endpoints
enum MockFleet {
    static let worker: JSON = ["id": "00112233aabbccdd", "name": "desk", "os": "linux", "url": "wss://desk.mock.invalid/v1", "state": "linked"]

    /// The paired server is worker desk, not the coordinator.
    nonisolated(unsafe) static var pairedWorker = ProcessInfo.processInfo.environment["MUX_FLEET_WORKER"] == "1"
    nonisolated(unsafe) static var on = ProcessInfo.processInfo.environment["MUX_FLEET"] == "1" || pairedWorker
    /// The owner's icons, by worker id.
    nonisolated(unsafe) static var icons: [String: String] = [:]
    nonisolated(unsafe) static var down = false
    /// desk takes this device's token no more.
    nonisolated(unsafe) static var refuses = false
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
            // Not an earlier test's: dropped with these, it would come back during the next one.
            if on { coordinator = coordinator.filter { $0.socket != nil } + [Weak(socket: socket)] }
            return true
        }
    }

    /// The coordinator's other worker.
    static let other: JSON = ["id": "8899aabbccddeeff", "name": "vm", "os": "macos", "url": "wss://vm.mock.invalid/v1", "state": "linked"]
    /// Whether the coordinator hears vm (`MUX_VM_DOWN=1` starts without it).
    nonisolated(unsafe) static var vmLinked = ProcessInfo.processInfo.environment["MUX_VM_DOWN"] == nil

    /// Every worker, as the coordinator lists them, or as desk's app (`own`) does.
    static func workers(own: Bool = pairedWorker) -> JSON {
        .array([worker, other].compactMap { worker in
            guard case .object(var object) = worker, let id = object["id"]?.string else { return nil }
            if id == other["id"].string { object["state"] = .string(vmLinked ? "linked" : "unreachable") }
            if let icon = icons[id] { object["icon"] = .string(icon) }
            // A worker's list names no endpoints, and none linked while the coordinator is down.
            if own { object["url"] = nil }
            if own, down { object["state"] = "unreachable" }
            return .object(object)
        })
    }

    /// The coordinator hears vm, or no longer does, and says so on its open sockets.
    static func setVmLinked(_ value: Bool) {
        vmLinked = value
        toldWorkers()
    }

    /// The workers list again, on every open socket, as a `workers` event.
    static func toldWorkers() { pushWorkers(workers()) }

    /// `list` as a `workers` event on every open socket.
    static func pushWorkers(_ list: JSON) {
        for socket in open { socket.push(["type": "workers", "workers": list]) }
    }

    /// The worker a chat's agent runs on, through the coordinator: desk's, but for a few on vm.
    static func worker(of topic: JSON) -> JSON {
        let id = topic["id"].string ?? ""
        let on = ["t-running", "t-coach", "t-waiting"].contains(id) ? other : worker
        return ["id": on["id"], "name": on["name"]]
    }

    /// `frame` as `socket` gets it: the coordinator's welcome and snapshot name its workers,
    /// and its chats the worker each runs on; desk's own names them unlinked, and
    /// only its own chats theirs, as a worker's own app, which knows no other worker's name, lists them.
    static func fields(_ frame: JSON, _ socket: MockSocket) -> JSON {
        guard on, case .object(var fields) = frame else { return frame }
        let direct = socket.worker
        switch frame["type"].string {
        case "welcome", "snapshot":
            if ProcessInfo.processInfo.environment["MUX_FLEET_UNLISTED"] != "1" { fields["workers"] = workers(own: direct || pairedWorker) }
            if direct || pairedWorker { (fields["self_worker"], fields["coordinator_web"]) = (worker["id"], "https://web.example") }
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
        if direct || pairedWorker, ProcessInfo.processInfo.environment["MUX_FLEET_ID_NAMES"] == "1", case .object(var named) = on {
            named["name"] = named["id"]
            on = .object(named)
        }
        // Desk names its own chats by its own name, and no other worker's chat (it
        // knows no other worker's name), unless by its id.
        if !direct || on["id"] == worker["id"]
            || ProcessInfo.processInfo.environment["MUX_FLEET_ID_NAMES"] == "1"
        {
            object["worker"] = on
        }
        // The same chat on every endpoint: a push finds it by this.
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

    /// Higher than that of every server made before it.
    let number = MockSocket.numbered()

    /// Media requests through this server's sockets, by blob. A test counts its own model's:
    /// models of earlier tests live on, and a player of theirs may still ask (#268).
    private let asksLock = NSLock()
    private var asks: [String: Int] = [:]
    private var optionsAsks = 0
    func asked(_ blob: String) -> Int? { asksLock.withLock { asks[blob] } }
    func ask(_ blob: String) { asksLock.withLock { asks[blob, default: 0] += 1 } }
    /// How many `agents options` requests went through this server's sockets.
    var launchOptionsRequests: Int { asksLock.withLock { optionsAsks } }
    func countLaunchOptions() { asksLock.withLock { optionsAsks += 1 } }

    /// This server's newest connection while it serves, so its own model's. `MockSocket.live` is that
    /// of the newest server which has had one.
    private let liveLock = NSLock()
    private weak var newest: MockSocket?
    var live: MockSocket? {
        guard let socket = liveLock.withLock({ newest }), socket.serves else { return nil }
        return socket
    }

    func connect(_ url: URL) async throws -> SocketConnection {
        let socket = MockSocket()
        socket.server = self
        guard MockFleet.admit(url, socket) else { throw SessionError(message: "Unavailable") }
        MockSocket.opened(socket, by: self)
        liveLock.withLock { newest = socket }
        Task { @MainActor in
            MockArrivals.start()
            MockPerf.start()
        }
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
        let asked = Date()
        Task { @MainActor in
            // As `delay` is by then: a test holds the answers, and lets them go with 0.
            while Date().timeIntervalSince(asked) * 1_000 < Double(self.delay) { try? await Task.sleep(nanoseconds: 10_000_000) }
            socket.push(.object(status))
        }
    }
}


#endif

#if DEBUG
/// The harnesses' logos as the worker draws them: 96×96 PNGs of the provider
/// crates' SVGs, base64, by harness (`-dark` for the dark variant).
enum MockLogos {
    static let png: [String: String] = [
        "claude":
            "iVBORw0KGgoAAAANSUhEUgAAAGAAAABgCAYAAADimHc4AAAABmJLR0QA/wD/AP+gvaeTAAATbklEQVR4nO1dCXRb5ZX+7v+8ySRAWrZS6AyLJSUhhbAFSmiBgQHKUs6ALCWQsi+TDpAUIiswgIcCsZQAhWZKC6VloCSWXQ5l6ExoKVtCoEAgQIFYdpIypWwJcRYTO7b1/jvnygte3nt6T5a8NHzn6NjWvz2/+/773/0BX+JL7Myg4VqoaX5okmka54JQopjXE+v1HUBq8sL6T7ATY1gIsCYWOkKxeglAyYCmdiK+2F9Tt7QQ6669MbJ/e7H56eTq+g7srARoiJ49XpHvdQYqbLowgDMC8eSyfK3JoZCROpCuI1A1wJuY6c5A+cR7qbpaY5ShqNALEJX/lMEVjl2AKIC8EGDt9bP2ajQ6fkfAUd3T70eEu1Nt78nuS2CUQRVy8lRVOALwBdn6MXBC47zQYflYM606r0Tvzf8CBPpRvtYYMwQAc8B1V8OYM9Tlnqs+oYhIX2HTXMKG+hF2KgIA77vuyRxZf8OMvYey2L6te50pLMd+CWzETkUAw3jFQ+/STs3/OpTlGOpUp3YCGrEzESCwYGkDGB+4HsA8+4O5IV/OCxJ/Pcv8DdjJWJA8dn/w0HvPtlJjVu5L4WvO7ZTCziaGaoWE0jgfQJmb/sw8l4EHqEs/8Ajex0G1SXeW63XIEU2xyFTuI11p1luC8bo6jPYdMHFBUvjuAg9Dgk1Vke96XYczd572cuiyPleNOBWNzNLMK5n55z0fAiUbo+F/wahnQbJI67a4WCTc9mfwdV7XeH/OObtZmDr6zImc2E9jtLIGxA8DGHQ2MeE/350b+gpGOwEqfrKsncBXdZsd3ODEpnnhw72sscNX6vT0y9KeCdAQjdzERFUOXfYpKjHuwWgngMAfr1vOgGujGxv4oZf5ldaOBFCk3vUyX0M0PIeIb83eky9oqqo8y8vc/a4LwwiDi+Rp2u6mLzMqm6Ln2ypVA0GsHAnAzKvdztUQjVxKhLvc9tfAPhgLBKhIPPo3ZpLzwA2KmdLXu51bK3YiQHvL5t3eczOPPM1E/DMPlmJWXLxsWMTQhmjkSII+g4iaNXgzgd/3+ya/5MXMu0unuai1VF0Kxj9k68vAlU3R8xcJ4bL1JY297W4Zgd458v77O7PN0Tg/Ms3UXEte7gvhzxXx7Nc35B2wZn7YT8TLQFTNwL0EegRQKxrb1vy+aX5oT7fz7H93fRsD81x2L2NK3+Cqp7IXQd2wn7Wx0MGs+UkCyl1eW/fk+F8MAa4I8N4NF3xNaTwFYA+L5pO1pjfWVEW+5XbRYE2yHsByN30ZuHRNLPKP2foRO7Kg1dmcRiarJ0QThze0KaUfQaEJUJTuuBbAAfY9aD8Ffj4Vi8x1uzBpLXOaLrqWGIybsnViKNuDUBl6tZMCR+R7CMAkeMdVFQvqXZ0tttfmqhfRX1z0KgbzXamq8G/XVYVEKXKEf2H9m2A86GZ5Bl/YEA05+xaI97dpMVs7y962G9YUDQuL867REhYH4klR0FBwApDWXqyI30tDvfreDeFDsi5u6H8HsMXFnAaRIX0twdXVCox9bZpThy56xFL0bYzOOIUJ/+Fi/f7rMb2cLtOetfWcCSDhIx7n9RsmXk7FImGnThUL6jeC+DZ3U/IMCW2xalnTsVYcOcWWo4A3rb5vmhc+CKSTQlx36/fO+LEuKjo3X5EWrgggsTsMLPE49zgw1zZWhe9edcUVxbYXsL1lMQA3LM5graotG9LtduwHCjSI/791/axdtMLjDEyAN3QCXDnpjl9/jDzBtRi6q6/1cgK97nUBBuaMn7Dt2YZoZF87OxEAV6ImA+dZOdYJyl5jJv3mwEO3THXI2TPF1T/Qby6qCsTrX0Qe4ZoA+1Y/2errMI8nQIxPHm31PJ2I3xCea9XqjyeTAL3qYiKCQYN4tibY7gDuNPoRoKkqch0IjqzRemH+jb+m9sfIMzyZIkSJ8seTc8B0CsBetb+9mfRTYt4dyJIoY9nVrpQzZjorFQsPCDthux3wYeDOpZ/1/JGqCk1nsBffRO9QzTsuyc1JVABbUCBR+4xWncIKnvC6nph3x0/YunygcuWP1y13OR9BY8BZQDYSEPc+/V3auqrNwQu43TRwXjDx3y0oAHI2xk1c8PimQDx5DoALGWj1OPwYxfxWV+DWF2DWYi3NarMB4btit+nzzR42ytnqHjGVtRKN1dlpbzkJ/2DSHcl3UCAM2RoqyoihtLCEP3scuiuApalY+OGPqs/K2F+CifoUCA+4Gcymrs5GADDekh+Nre/dxIBjyIr1eFoaSNT9FwqIvJijRR3fYZYcS8B9ng9oxqyWtvI/9cj4RrpEDtltWccRnZaR5bvOEEu3oGb1VkNsxmkgymrKsMCaHbr4chQYefMHiLbpjydna6KTAHiNPphiavWaOEIOXvTIBjDXuBnERGd0//pVq2bD0OeD9WPelS20mQYq7TToUR+eLoqOz+i4nYGrcyDyQ8pXdK1uM9cDbHVj+4CfVq0tZ+nyXXcM5XoHzcp0WTBR68pONarzAxrmVx5Hmn4pQo7HoRtdmoY7lNJTtfbm73UCER711ySzRnTnCwV1SQYX1K0s79CHMXiRS9NzD9za5Uu0Vv+D/OFDrduGFJ86anPERGxkzb/M0e4+PGD6fiBROyQHi0DM8R0wJivoyUw4BExBED1bzObPDorXbx0RAgiarj69VJePvxmg6HCERXrEK/54UiQ511Lcu9WhkuLtmMRkTGHwFAJPYaJJBHzDZsg2Yr6vIlE3v2edYSVADzKmBIbI1xMxOsCk6Fj/glrbcHrRVVq273IEDH00tDqi62ZDnES2ll47aIVAd8jmyBBA8Jfqi8o6WttuA2HucIfHDALhkUBN8vs9f4rmvLb93SCzcbTWmEbE07qtp3nZtQrqkIr40ndHlAB9DWSAEp9sRqkaIVyowJtNomnEkJstmn1Wt2ouEG9aMFHbG8Aw4gQQSFJGWzHdwkTzRnw3FB4X9vUl9yOAbL1Ua8OZZOg0m2qDNtVGZXzeXChL4EA0xipP1kwPOhxiYxOE/5MwHNb0Qml52aMHVD+0YxAB1lWFvtFJxsPE/B2LKcT/2dz1oWYi3cxQm8G6mVltJkIzAZs1UbMi3myCNxd3lmwxxhnb+i7mVoRLQ4nj4yKMXcgBuwJML5imWj7pziVCAEv0EiAVi1SD+ZYCXEx7t3FN5N8tAH8KqI9A+AisPyRNHwP6b53AJ33rRjTEwrcR40aMfnwC8OsgtYpMXlVUrF478I6ln7odXDQMCWyl3Zrtnl/QnHulYM5wfJW5kFRVuAOMT4loA2vea3ScUP0gO/01TVhFmlcpFK9yE7fqhH7/YioafgCEy4Z8mX834I8J9KIGVjLpF4Nlk1fnu95EP7m2vFNf01qiDrVK9d8JoEF4B8wriLCSdPGKwU+3hLTmF5abXEJIFPPh2uC9lFbjAB4vHwZNYMI4AOMJGEegXRksf5cSsBt3ZULmnuc7vGgH4VW54VBYWaR55UA7zXCgIFxWJBk2y0p1kTmOmH1pSmdSVA1QJhCKGD6TKPOd6v5Oay4nRbsT827MKAdBHDsHo3D4EER/JK0/0SA5/DdCqY8NOYOKeJuxfUfLAT/+rZuwySFh9B1z3UhVRe4HuOAuwSEeyJsY2CQ1iQDK/CSmTSB8BuLPTKhNRUwbe8wOY4IAqetm7MHF5k3ENHsUWkxzxTKjiK48+PbaD0YtAT6YG/K1lhhzAY7JGYO/P2xl4h8Ga+rEJzJ6CMAApaLhmSTZ9A4hhvlfmKsBEtfnt0EQ7T/nTEcvIOLz/DV1j/X+jRFEal7keCi+c4TE3k8V1D/18OfU/BlB0vo7IBzPGXOMfd2hIWKLJpo6sab2/REjgCTEpVnVEHCuqwGE34G5FJCY1HyCN2jwyRPj9YOCyiR0UmkcLwSR4OJ8Oo+IOe5P1MWGnQBvx2ZOKNPpKiaa022icIQY+EAUI6aVGnplIWz0sgYTTg3UJF9z6peJLdV0DDOOY9B0UGbXluS0JtGV/pra+7vXLzwkGnrchK2zCbgZNlFsg8BIGrrkmo4SNox05ysFPh+amenUYKJ2ldsBklnJVPYtgppO4G8DONpFSZ4WJtxbzHphj9JXcAKkopXngDLZ8W5jgz5iYHYwnnyiK8Cr8wUGH2FjIpccXQkQzgdaiNW5/sTSp3MNODDHjT8SGscBNJ0gP3sfthYQLdbUfqcENfcdVzACSLUTVrhTSlK6HMIE+lVx+47rRAMV51Bj25rH7G4wgeZpYDcC2ybv5YAOAl3sj9d6TceylO7WVs2YpJkPh0nL+uYpFJQAqRtDX0enuhmESz3EZL5PrK7o+/Q1xipvZbYOqiXg9xXx5OmNVZE/ASxbP59gEN0aqKm1zEfLNyiv8nys8kpikii4XVwO00y82CzjGydX13/e82VTLPzPmjOVdK38w58UG+qw5s/GN4+fsLV1oLbMhNuJUeVCi27LYji8yx9PXl+IrJi8E0CspwT9oISMexnGii+T8MW+X0qJGk3p1TYx/1oRTq+oSf5B5HZoPagKl1YdeyhdIp49CQy2BTMdRcTznZK0JTPU9OmLC1n8e8gRCA2xcIgIb3u4+WmRg0t8vqkDb75UvtVkLrVLuCDmhXLz5Xc22epQbw8ueLy5nQwhgGORViId9/smhkCDk/56+wAzi9rUU24y/4edAFIrLVUVXkqMuuxh5L14U2lMEyXEylm/b9ve8W6lxwL06rYtu/eeCYospCrGBmEZ36xZspmQrb4EndTYuuYq4fXEuKRbqrLCiWmo54Za1TevBBAeXVRCkv7TL8fLAZ3y1Kd9elrFwuQbVh0aopGzgUyUnBU+14pn9a35w1ZiLYmDvwsVvomS6uQo1zNhoWjl/kTyV6z4JIddM7XT1C/3ZOSMKAEaYpVXaZbSNe5sJRIJRoxD5am346VN88IHUVdlQrsz6fKeWMreeS12AGciLrrQ5bvVQlDbQ1RqA2lWD4gAIezQ1IbI7nZlGQ7Qip9vjIYnjigBSNMNLg/v7ZIlHygPTvcnkmuczNBa4Tf2ZgZ6IBBP1g76lvUgAlCXZ6sXktWerVBgpnR+VUR8D5i0cElTOxnHAvyszbXsx4TlUjkMI8aCCFnKQ2bwDJHxzWA8eU+2KILWUvVzAJZ1/Ynxznjf9kFl7btqddKgMsVEetD7aKhISyh8lsg+rmmMzTxQfpPzo2Xz7iJQSLyqFfYg4mea5oWsAtgKSwAxDWSRr7eCcLk/njzFX7Nkfbb5UtHwv0mWpFWb5B4TqYiUSBjYVlxcZGWaAOv+O0AQuL3+Q4BE3HTCOLD5YFf1XUDOGn88KQfzLTYsbFet1LKhlKvMiQCSNcjgmVYSAwNPokhPDtQkf+FGeZH8MTiVhmS6xs6XyjAtWQBlotQGw+8L3gfCCresqHsuDsSTt3aHSFqdXT4NeqwhGpa62MPHgqRgNTOfRkzXKvDZpoEpaZ8eH4wnz+562tzVoCOdCbKxq/GzxDFLkciSANr44hDu1726WuuugDPRfh3ANQ3Xh/qVZpNIZlIkXjOr+M5iIjycqor8ADli2B0yYpoeP2HrHzOuQGusU76iwyuqH7VN1k5Fw3+1Mk8TGQc5sb7GWHges/OLfAh4viKePGngLhZlzAT9gkHnZXOyeMGwx+KP+8qWRQ43v11pVDrdfHlLkp1voC1tOAbFVqzTwvJe88KKeiD2+4p4XaVYYa3qWUgREi9FC0eEAMIviekau3Ziitopaj0wjQ7LA1gknWyZ7VRfb2posdJ2eGVFmfEA++O1izToBMs3g2h252IdCQKkqsKHgpBxw9ngiYpE7U+yzcNMng7ggcj4f4my1QwaR4bqlYoGz1H7kjY6pg4q2kqYYjdmRAkgvmAAj9lVpWXgr+kO7aogEpGld0w0Y9fvpEyXmXe4qO5yYmM0bJu0LZ4tfyJ5JhMJ3093XRtu82q+LjgBxLNVqs1fOyThtYDp3Ml310sGjhtY7wB2T4Buk8is7uQRexDiVqzoi2ZwsKY2rqAOI+KZFWUTJcTGEwoe+ie1ekBk90qSHcz8vWAiucqt+Aqz07LoErtkQT0IxJNvNUTDMXnNYRZWJLtlhtNc3fpKTvUqCroDmuaHjnWo1WMS8QXBRN1zbucrNjscbDCDteBsCCSS9wCcrdZEQZPJC0YAySzXOpP/a+UX1gy+qG+InhtoUkc4vPDBdV5WXxaS1nyZBGg5dPNe5mw0EGD79rKjbENRGFcH43VyLngDa9sdoDwcwn0hiYEEJXYfu8Pzq5LVj7FGAK2UzUvV6MZAIvnTHF9TNc2u3SQz5zdz++O1woYW2y2dbt9esGjtwp0BmsQu1O+mEJAIxGvlUPOMdbHQQbbF+TKFwHPbAT0o8fmiYv4e1MCoz9S4HmsECCysXbHDLJEUIynN8ryk6FfEk55tJT1IMx0De+iWjROc+HhWiI+ai/VpUq6Mie+VjwYd508kHSWgoWLE8wPcIlVVuRggG6sjbwjE6wriNC80xkxhDIKy3wHkXQQdLRgzBGC2tvV3tQ2N/48kxgwBlMpUbcdQDHGjEWOGAAfXJJ+2lFIAUxEexRjFmCEAyasAWJ/SN2RErKgALukJVxyLGDNSUA84FDKaDlSzwaqhojzwTL6LZ3yJL/ElMIz4f0zGtUktBVoHAAAAAElFTkSuQmCC",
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
