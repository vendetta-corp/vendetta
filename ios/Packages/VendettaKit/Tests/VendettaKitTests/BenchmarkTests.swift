import Foundation
import XCTest

@testable import VendettaKit

/// Wire-level fixtures at the sizes the owner's server reaches: about 150
/// chats in 20 projects, a snapshot with tens of messages each, and running
/// turns whose progress grows toward 8,000 characters.
enum Bench {
    static let words = [
        "deploy", "cache", "tests", "release", "notes", "checkout", "anchor", "build", "pipeline", "schema",
        "migration", "the", "and", "with", "fixes", "panel", "server", "client", "socket", "worker", "queue",
        "review", "branch", "merge", "commit", "Swift", "Rust", "React", "layout", "—", "→", "it's", "`code`", "**bold**",
    ]

    struct Words {
        var seed: UInt64 = 7
        mutating func next() -> Int {
            seed = seed &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int(seed >> 33)
        }
        mutating func sentence(_ count: Int) -> String {
            (0..<count).map { _ in Bench.words[next() % Bench.words.count] }.joined(separator: " ")
        }
    }

    static func topic(_ index: Int, state: String = "idle", tools: Int = 0) -> JSON {
        var topic: [String: JSON] = [
            "id": .string("t\(index)"), "title": .string("Agent \(index) on the checkout"), "state": .string(state),
            "group": .string("g\(index % 20)"), "master": .bool(index == 0), "manager": false, "read": "0",
            "created_ms": .number(1_700_000_000_000), "muted": false, "reload_pending": false,
            "ephemeral": false, "kept": false,
        ]
        if tools > 0 {
            topic["tools"] = .array((0..<tools).map { ["name": "Bash", "detail": .string("cargo test -p crate\($0)")] })
        }
        return .object(topic)
    }

    /// One wire message; agent messages alternate Markdown finals and progress turns.
    static func message(_ id: Int, topic: String, _ words: inout Words, history: Bool = false) -> JSON {
        let ts = Double(1_700_000_000_000 + id * 1000)
        var message: [String: JSON] = [
            "id": .string(String(id)), "topic": .string(topic), "ts": .number(ts), "kind": "text",
        ]
        switch id % 3 {
        case 0:
            message["from"] = "owner"
            message["format"] = "plain"
            message["text"] = .string(words.sentence(14))
            message["client_id"] = .string("c\(id)")
        case 1:
            message["from"] = "agent"
            message["format"] = "markdown"
            message["text"] = .string("## Done\n\n**\(words.sentence(4))** \(words.sentence(120))\n\n- \(words.sentence(8))\n- \(words.sentence(8))")
            message["anchor"] = .string("a\(id)")
        default:
            message["from"] = "agent"
            message["format"] = "progress"
            message["text"] = .string(words.sentence(6))
            message["responses"] = .array((0..<3).map { _ in .string(words.sentence(60)) })
            message["thinking"] = [0]
        }
        message["same"] = .array([.string("k\(id)")])
        if history { message["history"] = true }
        return .object(message)
    }

    /// A snapshot of `chats` chats with `messages` messages each, as text.
    static func snapshot(chats: Int = 150, messages: Int = 40, epoch: String = "e1", seq: Int = 1000) -> String {
        var words = Words()
        var list: [JSON] = []
        for c in 0..<chats {
            for m in 0..<messages { list.append(message(c * 10_000 + m + 1, topic: "t\(c)", &words)) }
        }
        let frame: JSON = [
            "type": "snapshot", "epoch": .string(epoch), "seq": .number(Double(seq)), "device": "d1",
            "features": ["personal_hub": true, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900],
            "groups": .array((0..<20).map { ["id": .string("g\($0)"), "name": .string("project-\($0)")] }),
            "topics": .array((0..<chats).map { topic($0, state: $0 % 7 == 0 ? "running" : "idle", tools: $0 % 7 == 0 ? 2 : 0) }),
            "messages": .array(list), "root_read": "0", "queues": [], "list": KitChatList.spread(chats: chats, master: "t0").json,
        ]
        return frame.serialized()
    }

    /// The state a phone holds after weeks of use: `chats` chats with `held`
    /// messages each.
    static func heldState(chats: Int = 150, held: Int = 200) -> ChatState {
        var state = ChatState()
        _ = state.apply(try! JSON.parse(snapshot(chats: chats, messages: held)))
        return state
    }

    /// A running turn's progress after `responses` responses, as an `edit`.
    static func progressEdit(id: Int, topic: String, responses: Int, seq: Int) -> String {
        var words = Words(seed: UInt64(responses))
        let parts = (0..<responses).map { _ in JSON.string(words.sentence(55)) }
        let frame: JSON = [
            "type": "edit", "seq": .number(Double(seq)),
            "message": [
                "id": .string(String(id)), "topic": .string(topic), "from": "agent", "ts": .number(1_800_000_000_000),
                "kind": "text", "format": "progress", "text": "Working", "responses": .array(parts),
                "thinking": [0], "same": .array((0..<responses).map { .string("p\(id)-\($0)") }),
                "plan": [
                    "title": "Plan", "done": 1, "total": 3,
                    "phases": [["name": "Work", "items": [["text": "Read", "status": "done"], ["text": "Fix", "status": "in_progress"]]]],
                ],
            ],
        ]
        return frame.serialized()
    }

    static func topicEvent(_ index: Int, tools: Int, seq: Int) -> String {
        JSON.object(["type": "topic", "seq": .number(Double(seq)), "topic": topic(index, state: "running", tools: tools)]).serialized()
    }

    /// The best of `runs` timings of `body`, in milliseconds, printed with `label`.
    @discardableResult
    static func time(_ label: String, runs: Int = 5, setup: () -> Void = {}, _ body: () -> Void) -> Double {
        setup()
        body()
        let clock = ContinuousClock()
        var best = Duration.seconds(1000)
        for _ in 0..<runs {
            setup()
            let start = clock.now
            body()
            best = min(best, clock.now - start)
        }
        let ms = Double(best.components.attoseconds) / 1e15 + Double(best.components.seconds) * 1000
        print(String(format: "benchmark %@: %.3f ms", label, ms))
        return ms
    }
}

/// Times the kit's hot paths. Set VENDETTA_BENCHMARK=1 and build with
/// `-c release -Xswiftc -enable-testing` for numbers that mean something.
final class BenchmarkTests: XCTestCase {
    override func setUpWithError() throws {
        guard ProcessInfo.processInfo.environment["VENDETTA_BENCHMARK"] != nil else {
            throw XCTSkip("set VENDETTA_BENCHMARK=1 to time the kit")
        }
    }

    func testBenchmarkSnapshot() throws {
        let text = Bench.snapshot()
        print("benchmark snapshot: \(text.utf8.count / 1024) KiB, 150 chats x 40 messages")
        var frame = JSON.null
        Bench.time("snapshot parse (JSON.parse)") { frame = try! JSON.parse(text) }
        Bench.time("snapshot apply, empty state", runs: 3) {
            var state = ChatState()
            _ = state.apply(frame)
        }
        let held = Bench.heldState()
        print("benchmark held: \(held.messages.values.reduce(0) { $0 + $1.count }) messages")
        let again = try! JSON.parse(Bench.snapshot(epoch: "e2"))
        Bench.time("snapshot apply, reconnect over held state", runs: 3) {
            var state = held
            _ = state.apply(again)
        }
        Bench.time("knownKeys over held state") { _ = held.knownKeys() }
        // Where a snapshot's apply goes.
        var wires: [WireMessage] = []
        Bench.time("  snapshot apply: decode messages", runs: 3) { wires = ChatState.each(frame["messages"], WireMessage.self) }
        var models: [Message] = []
        Bench.time("  snapshot apply: Message(json:)", runs: 3) { models = (frame["messages"].array ?? []).compactMap(Message.init(json:)) }
        Bench.time("  snapshot apply: upsert into an empty state", runs: 3) {
            var state = ChatState()
            state.upsert(contentsOf: models)
        }
        Bench.time("  snapshot apply: decode topics", runs: 3) { _ = ChatState.each(frame["topics"], WireTopic.self) }
        let message = frame["messages"][1]
        Bench.time("Message(json:) x1000") {
            for _ in 0..<1000 { _ = Message(json: message) }
        }
        let data = Data(message.serialized().utf8)
        Bench.time("WireMessage from Data x1000") {
            for _ in 0..<1000 { _ = try! JSONDecoder().decode(WireMessage.self, from: data) }
        }
    }

    /// One running turn streams: an edit per update, a topic event per tool
    /// call, each applied in place as AppModel.handle applies it. Each run
    /// starts from the held state, its engine already its own: the engine
    /// keeps the last seq it applied and skips frames at or below it.
    func testBenchmarkStreaming() throws {
        let held = Bench.heldState()
        var state = held
        func fresh() {
            state = held
            _ = state.own()
        }
        var seq = 2000
        let id = 7 * 10_000 + 199
        func handle(_ text: String) {
            guard let frame = try? JSON.parse(text) else { return }
            _ = state.applying(frame, text: text)
        }
        for responses in [1, 10, 30] {
            let edits = (0..<50).map { _ -> String in
                seq += 1
                return Bench.progressEdit(id: id, topic: "t7", responses: responses, seq: seq)
            }
            let size = edits[0].utf8.count
            Bench.time("streaming edit, \(responses) responses (\(size) B): parse+apply, 50 edits", runs: 3, setup: fresh) {
                for edit in edits { handle(edit) }
            }
            XCTAssertEqual(state.find("t7", id: String(id))?.responses?.count, responses)
            // Per edit, not per batch.
            var parse = 0.0, apply = 0.0
            let clock = ContinuousClock()
            fresh()
            for edit in edits {
                let a = clock.now
                let frame = try! JSON.parse(edit)
                let b = clock.now
                _ = state.applying(frame, text: edit)
                let c = clock.now
                parse += Double((b - a).components.attoseconds) / 1e15
                apply += Double((c - b).components.attoseconds) / 1e15
            }
            print(String(format: "benchmark   split per edit: parse %.3f, apply %.3f ms", parse / 50, apply / 50))
        }
        let topics = (0..<50).map { i -> String in
            seq += 1
            return Bench.topicEvent(7, tools: 1 + i % 3, seq: seq)
        }
        Bench.time("topic event (tools), 50 events", runs: 3, setup: fresh) {
            for event in topics { handle(event) }
        }
        XCTAssertEqual(state.topics["t7"]?.tools.count, 2)
    }

    /// One turn streaming 30 responses, as 29 full edits and as 29 progress
    /// deltas: bytes on the wire, and the time to parse and apply them as
    /// AppModel.handle does, over the held state.
    func testBenchmarkProgressDeltas() throws {
        var state = Bench.heldState()
        let id = 7 * 10_000 + 199
        var words = Bench.Words(seed: 3)
        let parts = (0..<30).map { _ in words.sentence(55) }
        func message(_ count: Int) -> JSON {
            [
                "id": .string(String(id)), "topic": "t7", "from": "agent", "ts": .number(1_800_000_000_000), "kind": "text",
                "format": "progress", "text": "", "responses": .array(parts.prefix(count).map(JSON.string)),
                "same": .array((0..<count).map { .string("p\($0)") }), "rev": .number(Double(count)),
            ]
        }
        var seq = 5000
        let edits = (2...30).map { count -> String in
            seq += 1
            return JSON.object(["type": "edit", "seq": .number(Double(seq)), "message": message(count)]).serialized()
        }
        let deltas = (2...30).map { count -> String in
            seq += 1
            let event: JSON = [
                "type": "progress", "seq": .number(Double(seq)), "topic": "t7", "id": .string(String(id)),
                "base": .number(Double(count - 1)), "rev": .number(Double(count)), "from": .number(Double(count - 1)),
                "responses": [.string(parts[count - 1])], "same": [.string("p\(count - 1)")], "plan_unchanged": true,
                "edited": .number(Double(1_800_000_000_000 + count)),
            ]
            return event.serialized()
        }
        print("benchmark 30-response turn bytes: full edits \(edits.reduce(0) { $0 + $1.utf8.count } / 1024) KiB, deltas \(deltas.reduce(0) { $0 + $1.utf8.count } / 1024) KiB")
        func handle(_ text: String) {
            _ = state.applying(try! JSON.parse(text), text: text)
        }
        // The turn starts from its first response, at revision 1; 29 updates
        // follow. Each run starts from the held state with that message, its
        // engine already its own.
        let start = JSON.object(["type": "message", "seq": 1, "message": message(1)])
        var held = state
        held.upsert(Message(json: start["message"])!)
        func begin() {
            state = held
            _ = state.own()
        }
        Bench.time("30-response turn as full edits, parse+apply", runs: 5, setup: begin) {
            for edit in edits { handle(edit) }
        }
        XCTAssertEqual(state.find("t7", id: String(id))?.responses?.count, 30)
        Bench.time("30-response turn as progress deltas, parse+apply", runs: 5, setup: begin) {
            for delta in deltas { handle(delta) }
        }
        XCTAssertEqual(state.find("t7", id: String(id))?.responses, parts)
        XCTAssertTrue(state.awaitingCopies == 0)
    }

    func testBenchmarkLists() throws {
        var state = Bench.heldState()
        Bench.time("totalUnread, nothing read") { _ = state.totalUnread }
        // As on a phone in use: all but every tenth chat read to its end.
        for (id, list) in state.messages where (Int(id.dropFirst()) ?? 0) % 10 != 0 {
            state.markAllRead(id)
        }
        Bench.time("tree()") { _ = state.tree() }
        Bench.time("tree() x3 (one home redraw)") {
            _ = state.tree()
            _ = state.tree()
            _ = state.tree()
        }
        Bench.time("totalUnread") { _ = state.totalUnread }
        Bench.time("unread+latest for 150 rows") {
            for topic in state.topics.values {
                _ = state.unread(topic.id)
                _ = state.rowPreview(topic.id, state: topic.state)
            }
        }
        let tree = state.tree()
        Bench.time("Tree == Tree (animation value)") { _ = tree == state.tree() }
        // What AppModel adds to each change: the listing, rebuilt and compared,
        // and each chat's summary where its chat changed.
        let listing = Listing(state)
        Bench.time("Listing(state) and compare") { _ = Listing(state) == listing }
        Bench.time("Listing.tree() x3 (one home redraw), a new listing") {
            let fresh = Listing(state)
            for _ in 0..<3 { _ = fresh.tree(exited: true) }
        }
        Bench.time("Listing.tree() x3 (one home redraw), the same listing") {
            for _ in 0..<3 { _ = listing.tree(exited: true) }
        }
        Bench.time("Listing.holds, one chat's tools changed") { _ = listing.holds(["t7"], of: state) }
        Bench.time("ChatSummary for one chat") { _ = ChatSummary(state, topic: "t3") }
        Bench.time("old != new messages, one chat edited") {
            var other = state
            other.messages["t3"]![5].text = "changed"
            _ = other.messages != state.messages
        }
        Bench.time("state == copy with one edit") {
            var other = state
            other.topics["t3"]?.title = "x"
            _ = other == state
        }
    }

    func testBenchmarkMarkdown() throws {
        var words = Bench.Words()
        let reply = (0..<8).map { _ in "## \(words.sentence(3))\n\n\(words.sentence(80))\n\n- \(words.sentence(9))\n- \(words.sentence(9))\n\n```swift\nlet x = 1\n```" }
            .joined(separator: "\n\n")
        print("benchmark reply: \(reply.utf8.count) B")
        Bench.time("Markdown.blocks, long reply") { _ = Markdown.blocks(reply) }
    }
}
