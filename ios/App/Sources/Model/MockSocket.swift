import Foundation
import VendettaKit

#if DEBUG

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
    /// Chats a snapshot sends nothing of but that it holds them, as for a device whose own copy is gone (`MUX_UNSENT=TOPIC`).
    nonisolated(unsafe) static var unsent = Set([ProcessInfo.processInfo.environment["MUX_UNSENT"]].compactMap { $0 })
    /// `older` pages wait in `olderWaiting` until sent (`MUX_HOLD_OLDER=1`: for good).
    nonisolated(unsafe) static var holdsOlder = ProcessInfo.processInfo.environment["MUX_HOLD_OLDER"] == "1"
    nonisolated(unsafe) static var olderWaiting: [() -> Void] = []
    nonisolated(unsafe) static var presences: [JSON] = []
    nonisolated(unsafe) static var liveTexts: [JSON] = []
    /// The newest connection, for tests that have the mock's agents act. Set as a connection
    /// opens, on its session's thread, and read on the main one: a weak reference loaded while
    /// it is stored frees its side table twice, so it is held behind a lock.
    /// Each test makes a server of its own, and an earlier one's app may still come back: a
    /// connection to a server made before the newest one's is not it.
    static var live: MockSocket? { connectionsLock.withLock { newest } }
    static func opened(_ socket: MockSocket, by server: MockServer) {
        connectionsLock.withLock {
            guard server.number >= newestServer else { return }
            (newest, newestServer) = (socket, server.number)
        }
    }
    private static let connectionsLock = NSLock()
    nonisolated(unsafe) private static weak var newest: MockSocket?
    nonisolated(unsafe) private static var newestServer = 0
    nonisolated(unsafe) private static var servers = 0
    /// The next server's number, in the order they are made.
    static func numbered() -> Int { connectionsLock.withLock { servers += 1; return servers } }
    /// As the worker does, a hello resuming this server's epoch gets a
    /// `welcome` instead of a snapshot (`MUX_RESUME=1` for isim).
    nonisolated(unsafe) static var resumes = ProcessInfo.processInfo.environment["MUX_RESUME"] == "1"
    nonisolated(unsafe) static var welcomes = 0
    /// Xcode runs every test in one process, and an earlier test's model stays connected: a
    /// test that counts the main thread's work moves this on, and connections opened before
    /// send nothing more.
    nonisolated(unsafe) static var generation = 0
    private let born = MockSocket.generation
    private let lock = NSLock()
    private var outbox: [String] = []
    private var waiter: CheckedContinuation<String, Error>?
    private var closed = false
    private var greeted = false
    /// Open, its snapshot or welcome sent: an event now reaches the app after it.
    var serves: Bool { lock.withLock { greeted && !closed } }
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
    /// How many of a chat's next info reads fail, as before a new agent is bound to it.
    nonisolated(unsafe) static var unbound: [String: Int] = [:]
    /// How many of a chat's next info reads are never answered, as one the connection drops under.
    nonisolated(unsafe) static var unanswered: [String: Int] = [:]
    /// `MUX_START_QUEUED=1`: a message waits behind a starting agent's first.
    nonisolated(unsafe) static var queues: [String: [[String: JSON]]] = ProcessInfo.processInfo.environment["MUX_START_QUEUED"] == nil
        ? runningQueue : runningQueue.merging(["t-starting": [["id": "s1", "text": "Then compare the sizes before and after"]]]) { $1 }
    private static let runningQueue: [String: [[String: JSON]]] = [
        "t-running": [
            ["id": "1", "text": "Then run the full suite on CI"],
            // Queued with a mention: the queue shows the text, the agent gets the block.
            ["id": "2", "text": .string("Update the changelog with the retry fix, then tell @Deploy"
                + "\n\nVendetta references:\n- @Deploy: Vendetta agent in project vendetta (codex), conversation_key conv-deploy")],
        ]
    ]
    nonisolated(unsafe) static var queueId = 2
    /// Messages added to a queue wait here, unanswered, until `answerQueued`; nil answers at once.
    nonisolated(unsafe) static var heldQueued: [JSON]?

    /// Answers the messages held in `heldQueued`: takes them, or refuses them with `refusal`.
    func answerQueued(refusal: String? = nil) {
        let held = Self.heldQueued ?? []
        Self.heldQueued = nil
        for frame in held {
            if let refusal {
                push(["type": "error", "code": "request", "request": "queue", "id": frame["request"], "message": .string(refusal)])
            } else {
                handle(frame)
            }
        }
    }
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
    /// It takes `live` frames, and each push token and `live` frame it had, by whether a worker did.
    nonisolated(unsafe) static var showsLive = false
    nonisolated(unsafe) static var tokens: [(worker: Bool, frame: JSON)] = []
    /// An older server: it refuses the `agents` actions named here.
    nonisolated(unsafe) static var unsupported: Set<String> = []
    /// Vendetta forgot what it took before now, as after a day or a new pairing: a send that went before may have arrived.
    nonisolated(unsafe) static var forgets = false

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
    /// Why a deleted agent's turn goes on without it, by chat or conversation key.
    nonisolated(unsafe) static var continues: [String: String] = [:]
    /// Chats whose agent runs an older build of its harness, until restarted.
    /// `MUX_STALE=t-lead,…` adds more chats with a pending update (for isim shots).
    static let staleBuilds: [String: JSON] = {
        var map: [String: JSON] = ["t-checklist": ["running": "2.1.330", "installed": "2.1.331"]]
        for id in (ProcessInfo.processInfo.environment["MUX_STALE"] ?? "").split(separator: ",") {
            map[String(id)] = ["running": "2.1.330", "installed": "2.1.331"]
        }
        return map
    }()
    /// Chats the message log has nothing of (`MUX_HISTORY_LACKS=t-docs,…`), `unsaved` or another word of
    /// `history`: they show none of their messages but the newest `MUX_HISTORY_KEEP` (0).
    nonisolated(unsafe) static var historyLacks: [String: String] = Dictionary(
        uniqueKeysWithValues: (ProcessInfo.processInfo.environment["MUX_HISTORY_LACKS"] ?? "")
            .split(separator: ",").map { (String($0), "unsaved") })
    /// Exited chats whose conversation can't continue (`MUX_ENDED=t-legacy,…`).
    nonisolated(unsafe) static var ended = Set((ProcessInfo.processInfo.environment["MUX_ENDED"] ?? "").split(separator: ",").map(String.init))
    /// Chats of declared agents whose start failed, `crash_loop` (`MUX_START_FAILED=t-store,…`).
    nonisolated(unsafe) static var startFailed = Set((ProcessInfo.processInfo.environment["MUX_START_FAILED"] ?? "").split(separator: ",").map(String.init))
    nonisolated(unsafe) static var historyKept = Int(ProcessInfo.processInfo.environment["MUX_HISTORY_KEEP"] ?? "") ?? 0
    /// Chats the restart action restarted: whether each was forced.
    nonisolated(unsafe) static var restarted: [String: Bool] = [:]
    /// Chats the restart action switched to headless (`true`) or a terminal (`false`).
    nonisolated(unsafe) static var restartedHeadless: [String: Bool] = [:]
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
    /// The chats deleted while their computer was off, each as its topic's `deletion`.
    nonisolated(unsafe) static var deletions: [String: JSON] = [:]
    /// The `read` frames the app sent, for tests.
    nonisolated(unsafe) static var reads: [JSON] = []
    /// The owner's pinned chats and projects, as the worker keeps them (`MUX_PINS`, `MUX_PINNED`).
    nonisolated(unsafe) static var pinned = Pins()
    /// Refuses every pin with this message, changing nothing, as a worker past its limits.
    nonisolated(unsafe) static var pinRefusal: String?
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
    /// (`MUX_HOLD=t-running` has that chat hold what is sent to it for the turn's end, for isim.)
    nonisolated(unsafe) static var running: Set<String> = MockSocket.held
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

    /// As the worker marks them (docs/protocol.md `team_member`): an idle manager's `team_member` is
    /// the agent beneath it, at any depth, that waits for a person, else one that works, which also
    /// makes it `team_working`.
    static func teamWorking(_ topics: [JSON]) -> [JSON] {
        var known: [String: JSON] = [:]
        for topic in topics { known[topic["id"].string ?? ""] = topic }
        func beneath(_ manager: String) -> [JSON] {
            var stack = teams[manager] ?? [], seen: Set<String> = [manager], found: [JSON] = []
            while let member = stack.popLast() {
                guard seen.insert(member).inserted else { continue }
                if let topic = known[member] { found.append(topic) }
                stack += teams[member] ?? []
            }
            return found.sorted { ($0["title"].string ?? "") < ($1["title"].string ?? "") }
        }
        return topics.map { topic in
            guard topic["state"] == "idle", let id = topic["id"].string, case .object(var marked) = topic else { return topic }
            let team = beneath(id)
            func first(_ state: String, _ words: String) -> (JSON, String)? {
                team.first { $0["state"].string == state }.map { ($0, words) }
            }
            let working = team.filter { ["running", "starting"].contains($0["state"].string ?? "") }
            let more = working.count - 1
            guard let (member, words) = first("approval", "needs your approval") ?? first("question", "has a question") ?? first("error", "stopped on an error")
                ?? working.first.map({ ($0, more > 0 ? "and \(more) more are working" : "is working") })
            else { return topic }
            if !working.isEmpty { marked["state"] = "team_working" }
            marked["team_member"] = ["topic": member["id"], "state": member["state"], "text": .string("\(member["title"].string ?? "") \(words)")]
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

    /// The global Manager updates setting, and the managers' own (by chat) that differ from it.
    nonisolated(unsafe) static var teamUpdates = false
    nonisolated(unsafe) static var teamUpdatesOwn: [String: Bool] = [:]
    /// Whether a manager's replies to team updates alert the owner: its own setting, else the global one.
    static func teamUpdatesOn(_ id: String) -> Bool { teamUpdatesOwn[id] ?? teamUpdates }

    /// Muted chats, as the worker keeps them: Release lead started Fix flaky
    /// tests, so it started muted.
    nonisolated(unsafe) static var muted: Set<String> = [
        "t-running", "t-checklist", "t-notes", "t-audit", "t-checkout", "t-banner", "t-payments", "t-tax",
    ]
    /// Chats snoozed until a time (ms) and chats settled, as the worker keeps them; `MUX_LIFECYCLE=1` starts some of each,
    /// settles those of `MUX_SETTLED=t-a,t-b` too, and gives some chats git totals.
    nonisolated(unsafe) static var snoozed: [String: Double] = ProcessInfo.processInfo.environment["MUX_LIFECYCLE"] == "1"
        ? ["t-pantry": MockSocket.base + 3 * 3_600_000, "t-legacy": MockSocket.base + 20 * 3_600_000] : [:]
    nonisolated(unsafe) static var settledChats: Set<String> = ProcessInfo.processInfo.environment["MUX_LIFECYCLE"] == "1"
        ? Set(["t-docs"] + (ProcessInfo.processInfo.environment["MUX_SETTLED"] ?? "").split(separator: ",").map(String.init)) : []
    /// A chat's git totals and pull request under `MUX_LIFECYCLE=1`.
    static let gitTotals: [String: JSON] = ProcessInfo.processInfo.environment["MUX_LIFECYCLE"] == "1"
        ? [
            "t-crowded": ["added": 212, "removed": 48], "t-coach": ["added": 14, "removed": 2], "t-media": ["added": 128, "removed": 31],
            "t-grocery": ["added": 0, "removed": 0, "pr": ["number": 41, "state": "open"]],
            "t-checklist": ["added": 0, "removed": 0, "pr": ["number": 38, "state": "merged"]],
        ] : [:]
    /// The projects new agents start in, most recently used first.
    nonisolated(unsafe) static var sessions: [(name: String, cwd: String)] = [
        ("vendetta", "/home/me/projects/vendetta"), ("shop", "/home/me/projects/shop"),
        ("peak-coach", "/home/me/projects/peak-coach"), ("dot", "/home/me/dot"),
        ("vendetta-wt", "/home/me/projects/vendetta-wt"), ("xdealer", "/home/me/work/xdealer"),
        ("blog", "/home/me/projects/blog"), ("hypr", "/home/me/.config/hypr"), ("notes", "/home/me/notes"),
        ("aquarium", "/home/me/projects/aquarium"),
    ]
    /// The server's own address, as its links name it: no client connects by it.
    static let webBase: JSON = "https://desk.tail1234.ts.net:8743/"
    /// The harnesses, as each snapshot and welcome lists them.
    static let harnesses: JSON = [
        ["id": "codex", "name": "Codex", "logo": logo("codex", dark: true), "capabilities": ["launch", "transcripts", "usage_limits"],
         "efforts": ["minimal", "low", "medium", "high", "xhigh"], "launchable": true, "running": true],
        ["id": "omp", "name": "OMP", "logo": logo("omp", dark: true),
         "capabilities": ["launch", "transcripts", "native_images", "native_interaction", "delivers_now", "changes_model_live", "session_profiles"],
         "efforts": ["off", "minimal", "low", "medium", "high", "xhigh", "max"], "launchable": true, "running": true],
        ["id": "claude", "name": "Claude", "logo": logo("claude", dark: false),
         "capabilities": ["launch", "transcripts", "transcript_cwd", "moves", "native_interaction", "delivers_now", "mod_bridge", "changes_model_live", "session_profiles", "usage_limits", "sandboxes", "headless"],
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
    nonisolated(unsafe) static var launchOptions: JSON = [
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
            ["provider": "codex", "models": [
                ["id": "gpt-5.5", "name": "GPT-5.5"],
                ["id": "gpt-5.5-mini", "name": "GPT-5.5 mini"],
            ], "team": ["effort": "medium"],
             "logins": [["provider": "codex", "source": "own", "label": "Codex · This worker"]],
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
                ["provider": "codex", "source": "coordinator", "label": "Codex · Coordinator"],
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
        "headless": [
            "host": ["claude": false],
        ],
        // Only Claude says what it starts with.
        "defaults": [
            "host": ["claude": [[
                "model": "claude-opus-5-5", "effort": "high", "efforts": ["claude-opus-5-5": "medium", "claude-fable-5-2": "high"],
            ]]],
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
    /// When each of those last changed, as the chat's topic says.
    nonisolated(unsafe) static var choiceMs: [String: Double] = [:]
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
        if let page = MockDemo.world?["pages"][blob], !page.isNull { return page }
        return switch blob {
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
                "model": "Sonnet 5.5", "started_ms": .number(MockSocket.base + 540_000),
                "activity": "Reading the totals module",
                "tools": [["name": "Grep", "detail": "roundTotal"], ["name": "Read", "detail": "src/cart/totals.ts"]],
            ],
            [
                "id": "a-tax", "description": "Check tax rules for the EU", "status": "waiting", "kind": "general-purpose",
                "model": "Opus 5.5", "started_ms": .number(MockSocket.base + 420_000),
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
        MockLiveDiffs.note(frame)
    }

    /// As the app plugin: `agents` `pin {topic, pinned}` and `projects` `pin {project, pinned, before?}`
    /// answer `{agents, projects}`, and every device gets the `pinned` event.
    func handlePin(_ frame: JSON) -> Bool {
        guard let type = frame["type"].string, type == "agents" || type == "projects", frame["action"] == "pin" else { return false }
        let args = frame["args"]
        let pinned = args["pinned"].bool == true
        var reply: [String: JSON] = ["type": .string("\(type)_result"), "request": frame["request"], "action": "pin"]
        if let refusal = Self.pinRefusal {
            reply["ok"] = false
            reply["message"] = .string(refusal)
            push(.object(reply))
            return true
        }
        if type == "agents", let topic = args["topic"].string {
            Self.pinned.set(agent: topic, pinned: pinned)
        } else if type == "projects", let project = args["project"].string, !project.isEmpty {
            Self.pinned.set(project: project, pinned: pinned, before: args["before"].string)
        } else {
            reply["ok"] = false
            reply["message"] = "pin needs a topic or a project"
            push(.object(reply))
            return true
        }
        // As the server: the list the pin changed comes before the reply.
        pushList()
        let value = Self.pinnedValue
        reply["ok"] = true
        reply["value"] = value
        push(.object(reply))
        var event = value.object ?? [:]
        event["type"] = "pinned"
        push(.object(event))
        return true
    }

    /// The pins as the snapshot and the `pinned` event carry them.
    static var pinnedValue: JSON {
        ["agents": .array(pinned.agents.map(JSON.string)), "projects": .array(pinned.projects.map(JSON.string))]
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
        if object["type"]?.string == "message", let message = object["message"] { Self.note(message) }
        // As the server: a chat made, changed, or gone may move the list.
        if ["topic", "topic_deleted", "group"].contains(object["type"]?.string ?? "") { pushList() }
        // The dashboard plugin rereads as the worker's events reach it.
        refreshUiSoon()
    }

    /// The sends a restart lost, after a snapshot or welcome.
    func pushLost() {
        if !Self.lost.isEmpty { push(["type": "lost", "sends": .array(Self.lost)]) }
    }

    func push(_ frame: JSON) {
        guard born == Self.generation else { return }
        let frame = MockLog.shared.fields(MockFleet.fields(frame, self))
        // The list a snapshot or welcome carries is the last sent: a `list` event follows only a change.
        let greets = ["snapshot", "welcome"].contains(frame["type"].string ?? "")
        if greets { MockList.sent = frame["list"] }
        if frame["type"] == "agents_result", ["stop", "interrupt"].contains(frame["action"].string ?? ""),
            let request = frame["request"].string, Self.answered[request] == nil
        {
            Self.answered[request] = frame
        }
        let text = MockDemo.renamed(frame.serialized())
        let waiting: CheckedContinuation<String, Error>? = lock.withLock {
            if greets { greeted = true }
            if let waiter {
                self.waiter = nil
                return waiter
            }
            outbox.append(text)
            return nil
        }
        waiting?.resume(returning: text)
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
