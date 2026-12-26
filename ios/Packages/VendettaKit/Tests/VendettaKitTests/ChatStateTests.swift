import XCTest

@testable import VendettaKit

func frame(_ text: String) -> JSON { try! JSON.parse(text) }

/// A wire message with the fields every message has.
/// A wire message's one-line preview, as the kit works it out.
func preview(_ json: JSON) -> String? { messagePreview(json: json.serialized()) }

func wire(_ fields: [String: JSON]) -> JSON {
    var object: [String: JSON] = ["ts": 0, "kind": "text", "text": "", "format": "plain"]
    for (key, value) in fields { object[key] = value }
    return .object(object)
}

func messageEvent(_ seq: Int, _ fields: [String: JSON], type: String = "message") -> JSON {
    ["type": .string(type), "seq": .number(Double(seq)), "message": wire(fields)]
}

func topic(
    _ id: String, _ title: String, _ state: String, group: String? = nil, master: Bool = false, manager: Bool = false,
    managers: [String] = [], muted: Bool = false
) -> JSON {
    var object: [String: JSON] = [
        "id": .string(id), "title": .string(title), "state": .string(state), "master": .bool(master),
        "manager": .bool(manager), "read": "0", "created_ms": 0, "muted": .bool(muted), "kept": false, "ephemeral": false, "reload_pending": false,
    ]
    if let group { object["group"] = .string(group) }
    if !managers.isEmpty { object["managers"] = .array(managers.map(JSON.string)) }
    return .object(object)
}

final class ChatStateTests: XCTestCase {
    func testKnownKeysListHeldContentNewestFirst() {
        var state = ChatState()
        var old = Message(id: "1", topic: "t", from: .agent, ts: 10, text: "old")
        old.same = ["a"]
        var new = Message(id: "2", topic: "u", from: .agent, ts: 20, text: "new")
        new.same = ["b", "c"]
        state.upsert(old)
        state.upsert(new)
        XCTAssertEqual(state.knownKeys(), ["u/b@20", "u/c@20", "t/a@10"])
        XCTAssertEqual(state.knownKeys(limit: 2), ["u/b@20", "u/c@20"])
    }

    func testKnownKeysNameHistoryByItsID() {
        var state = ChatState()
        for id in 1...3 {
            var message = Message(id: String(id), topic: "t", from: .agent, ts: Int64(id), text: "m")
            message.same = ["k\(id)"]
            message.history = id < 3
            state.upsert(message)
        }
        XCTAssertEqual(state.knownKeys(), ["t/k3@3", "t/#2", "t/#1"])
    }

    /// Known keys come out as sorting every held message newest first gave
    /// them, each chat's newest before the rest, ties and messages without keys included.
    func testKnownKeysAreThoseOfTheNewestMessages() {
        var state = ChatState()
        var seed: UInt64 = 3
        func next() -> Int {
            seed = seed &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int(seed >> 33)
        }
        for index in 0..<3000 {
            var message = Message(
                id: String(index + 1), topic: "t\(next() % 7)", from: .agent, ts: Int64(next() % 500), text: "m")
            message.same = next() % 4 == 0 ? nil : (0..<(1 + next() % 3)).map { "k\(index)-\($0)" }
            state.upsert(message)
        }
        // Each key with its chat: these chats have no fleet_key.
        func held(_ message: Message) -> [String] { (message.same ?? []).map { "\(message.topic!)/\($0)@\(message.ts)" } }
        let newest = Set(state.messages.values.compactMap { list in list.max { $0.ts < $1.ts }?.id })
        func first(_ left: Message, _ right: Message) -> Bool {
            let (one, other) = (newest.contains(left.id), newest.contains(right.id))
            return one == other ? left.ts > right.ts : one
        }
        func reference(limit: Int) -> [String] {
            var keys: [String] = []
            for message in state.messages.values.joined().sorted(by: first) {
                keys += held(message)
                if keys.count >= limit { break }
            }
            return Array(keys.prefix(limit))
        }
        let times = Dictionary(
            state.messages.values.joined().flatMap { message in held(message).map { ($0, message.ts) } },
            uniquingKeysWith: { $1 })
        for limit in [1, 10, 999, 1000, 100_000] {
            let keys = state.knownKeys(limit: limit), expected = reference(limit: limit)
            XCTAssertEqual(keys.count, expected.count)
            // Equal times may come in either order; the times themselves match, newest first.
            XCTAssertEqual(keys.map { times[$0]! }, expected.map { times[$0]! })
            if limit == 100_000 { XCTAssertEqual(Set(keys), Set(expected)) }
        }
    }

    /// The default chats as the server lists them: shop, then vendetta.
    static let list = KitChatList.written(master: "tm", [("g2", "shop", ["t3"]), ("g1", "vendetta", ["t1", "t2"])])

    func snapshot(
        epoch: String = "e1", seq: Int = 5, topics: [JSON]? = nil, messages: [JSON]? = nil, list: KitChatList = ChatStateTests.list
    ) -> JSON {
        [
            "type": "snapshot", "epoch": .string(epoch), "seq": .number(Double(seq)), "device": "d1",
            "features": ["personal_hub": true, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900],
            "groups": [["id": "g1", "name": "vendetta"], ["id": "g2", "name": "shop"]],
            "topics": .array(
                topics ?? [
                    topic("t1", "tests", "running", group: "g1"), topic("t2", "docs", "approval", group: "g1"),
                    topic("t3", "cart", "idle", group: "g2"), topic("tm", "Master", "idle", group: "g9", master: true),
                ]),
            "messages": .array(
                messages ?? [
                    wire(["id": "100", "topic": "t1", "from": "agent", "ts": 1000, "text": "**Hello** world", "format": "markdown"]),
                    wire(["id": "200", "topic": "t3", "from": "agent", "ts": 3000, "text": "cart done"]),
                ]),
            "root_read": "0", "queues": [], "list": list.json,
        ]
    }

    func loaded() -> ChatState {
        var state = ChatState()
        XCTAssertEqual(state.apply(snapshot()), [.connected, .resynced])
        return state
    }

    /// A reconnect with a cursor gets a `welcome` and the missed events, never
    /// a snapshot; it still says the connection came online, so lists pushed
    /// only as they change, such as project files, are asked for again.
    /// A toast answering a press that did nothing says so as a warning.
    func testARefusalsToastIsAWarning() {
        var state = loaded()
        XCTAssertEqual(state.apply(["type": "toast", "text": "Nothing was sent.", "warning": true]),
                       [.toast("Nothing was sent.", warning: true)])
        XCTAssertEqual(state.apply(["type": "toast", "text": "Allowed"]), [.toast("Allowed")])
    }

    func testWelcomeSaysConnectedWithoutResyncing() {
        var state = loaded()
        let welcome: JSON = [
            "type": "welcome", "epoch": "e", "seq": 4, "device": "d",
            "features": ["personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900],
            "list": Self.list.json,
        ]
        XCTAssertEqual(state.apply(welcome), [.connected])
        XCTAssertEqual(state.apply(["type": "welcome", "epoch": "e", "list": Self.list.json]), [.connected])
        XCTAssertEqual(state.tree().sections.map(\.title), ["shop", "vendetta"])
    }

    func testSnapshotBuildsTreeWithMasterFirstAndAttentionSorted() {
        let state = loaded()
        let tree = state.tree()
        XCTAssertEqual(tree.master?.id, "tm")
        XCTAssertEqual(tree.sections.map(\.title), ["shop", "vendetta"])
        XCTAssertEqual(tree.sections[1].topics.map(\.id), ["t1", "t2"])
        XCTAssertEqual(state.displayName("t1"), "tests")
        XCTAssertTrue(state.personalHub)
        XCTAssertEqual(state.tree(filter: "cart").sections.map(\.title), ["shop"])
    }

    func testExitedChatsCanBeLeftOut() {
        var state = loaded()
        // Read: an exited chat with unread replies stays listed until then.
        XCTAssertNotNil(state.markAllRead("t3"))
        XCTAssertNotNil(state.markAllRead("t1"))
        state.topics["t3"]?.state = .exited
        state.topics["t1"]?.state = .exited
        XCTAssertEqual(state.tree().sections.flatMap(\.topics).count, 3)
        let live = state.tree(exited: false)
        XCTAssertEqual(live.sections.map(\.title), ["shop", "vendetta"], "a project with only exited chats stays, as its header")
        XCTAssertEqual(live.sections[0].topics, [])
        XCTAssertEqual(live.sections[1].topics.map(\.id), ["t2"])
        XCTAssertEqual(live.master?.id, "tm")
    }

    func testAChatBeingResumedShowsAsStartingWhileTheServerListsItExited() {
        var state = loaded()
        state.topics["t1"]?.state = .exited
        let tree = state.tree(exited: false, starting: ["t1", "t2"])
        let vendetta = tree.sections.first { $0.title == "vendetta" }
        XCTAssertEqual(vendetta?.topics.map(\.id), ["t1", "t2"], "stable created order, no jumping on state")
        XCTAssertEqual(vendetta?.topics.map(\.state), [.starting, .approval], "only an exited chat starts")
        XCTAssertEqual(state.topics["t1"]?.state, .exited, "the chat itself is unchanged")
    }

    /// The team as the server lists it: lead in vendetta leading tests
    /// (vendetta) and cart (shop), cart atop shop too; docs runs alone.
    static let teamList = KitChatList.written(
        master: "tm", [("g2", "shop", ["t3"]), ("g1", "vendetta", ["lead", " t1", " t3", "t2"])], away: ["t3": "lead"],
        elsewhere: ["t3"])

    func team() -> ChatState {
        var state = ChatState()
        _ = state.apply(
            snapshot(
                topics: [
                    topic("lead", "lead", "idle", group: "g1", manager: true),
                    topic("t1", "tests", "running", group: "g1", managers: ["lead"]),
                    topic("t2", "docs", "approval", group: "g1"),
                    topic("t3", "cart", "question", group: "g2", managers: ["lead"]),
                    topic("tm", "Master", "idle", group: "g9", master: true),
                ],
                messages: [
                    wire(["id": "100", "topic": "t1", "from": "agent", "ts": 1000, "text": "one"]),
                    wire(["id": "200", "topic": "t3", "from": "agent", "ts": 3000, "text": "three"]),
                ], list: Self.teamList))
        return state
    }

    func testMembersNestUnderTheirManagerWhereverTheyRun() {
        let state = team()
        XCTAssertTrue(state.topics["lead"]?.manager == true)
        XCTAssertEqual(state.topics["t3"]?.managers, ["lead"])
        let tree = state.tree()
        XCTAssertEqual(tree.master?.id, "tm", "the Master stays the root")
        XCTAssertEqual(tree.sections.map(\.title), ["shop", "vendetta"])
        // cart's only manager runs in vendetta: it heads shop too, managed by lead.
        let shop = tree.sections[0]
        XCTAssertEqual(shop.rows.map(\.id), ["t3"])
        XCTAssertEqual(shop.rows[0].managedBy, "lead")
        XCTAssertFalse(shop.rows[0].elsewhere)
        let vendetta = tree.sections[1]
        XCTAssertEqual(vendetta.rows.map(\.id), ["lead", "t2"])
        XCTAssertEqual(vendetta.rows[0].members.map(\.id), ["t1", "t3"], "members stay in stable created order")
        XCTAssertEqual(vendetta.rows[0].team.map(\.elsewhere), [false, true], "cart beneath lead shows its own project")
        XCTAssertEqual(vendetta.rows.map(\.managedBy), [nil, nil])
        XCTAssertEqual(vendetta.topics.map(\.id), ["lead", "t1", "t3", "t2"], "each manager followed by its members, once")
        XCTAssertTrue(vendetta.rows[1].members.isEmpty)
    }

    func testMembersOfAManagerNotShownAreWhereTheyWouldBe() {
        var state = team()
        state.topics["lead"]?.state = .exited
        let live = state.tree(exited: false)
        XCTAssertEqual(live.sections.map(\.title), ["shop", "vendetta"])
        XCTAssertEqual(live.sections.flatMap(\.rows).flatMap(\.members), [])
        XCTAssertEqual(live.sections[1].rows.map(\.id), ["t1", "t2"])
        XCTAssertEqual(state.tree().sections.flatMap(\.rows).first { $0.id == "lead" }?.members.map(\.id), ["t1", "t3"])
        // A search keeps a matching row's team, and a row above a match.
        let found = team().tree(filter: "cart")
        XCTAssertEqual(found.written, ["# shop", "t3", "# vendetta", "lead", " t3"])
        let lead = team().tree(filter: "lead")
        XCTAssertEqual(lead.written, ["# vendetta", "lead", " t1", " t3"])
    }

    /// Hidden rows go; a shown row beneath one moves up beneath its nearest
    /// shown manager row, its project mark read again there, and a chat shows
    /// once among the moved rows; nothing moves past another.
    func testHiddenRowsGoAndTheirTeamsMoveUpInPlace() {
        var state = ChatState()
        state.groups = ["g1": ProjectGroup(id: "g1", name: "vendetta"), "g2": ProjectGroup(id: "g2", name: "shop")]
        func chat(_ id: String, _ state: AgentState, _ group: String) -> Topic { Topic(id: id, title: id, state: state, group: group) }
        state.topics = Dictionary(uniqueKeysWithValues: [
            chat("boss", .idle, "g1"), chat("gone", .exited, "g1"), chat("a", .idle, "g1"), chat("far", .idle, "g2"),
            chat("sub", .exited, "g2"), chat("deep", .idle, "g1"), chat("twin", .idle, "g1"), chat("late", .idle, "g1"),
        ].map { ($0.id, $0) })
        state.list = .written([
            ("g1", "vendetta", ["boss", " gone", "  a", "  far", "   sub", "    deep", "  twin", "twin", "late"]),
            ("g2", "shop", ["far"]),
        ], away: ["far": "boss"], elsewhere: ["far", "deep"])
        let live = state.tree(exited: false)
        // `far` is shown atop shop, so its moved row beneath boss goes with what hangs off it;
        // `twin` is shown at the top, so its moved row goes too.
        XCTAssertEqual(live.written, ["# vendetta", "boss", " a", "twin", "late", "# shop", "far"])
        // Without `far` atop shop, its moved row stays, and `deep` comes up beneath it, from vendetta.
        state.list.sections[1].rows = []
        let moved = state.tree(exited: false)
        XCTAssertEqual(moved.written, ["# vendetta", "boss", " a", " far", "  deep", "twin", "late", "# shop"])
        let far = moved.sections[0].rows[0].team[1]
        XCTAssertTrue(far.elsewhere, "far runs in shop, beneath boss in vendetta")
        XCTAssertTrue(far.team[0].elsewhere, "deep runs in vendetta, beneath far from shop")
        XCTAssertEqual(state.tree(exited: true).written.count, 11, "shown, nothing moves")
    }

    /// Mark as read covers the list's nesting, whatever a view hides: a chat
    /// and every row beneath each of its rows, a project's section, and all
    /// of them, the Master first and any chat in no row last.
    func testMarkAsReadCoversTheListsNesting() {
        var state = team()
        state.topics["lead"]?.state = .exited
        XCTAssertEqual(state.readCovers(chats: ["lead"]), ["lead", "t1", "t3"])
        XCTAssertEqual(state.readCovers(projects: ["shop"]), ["t3"])
        XCTAssertEqual(state.readCovers(chats: ["t2"], projects: ["vendetta"]), ["t2", "lead", "t1", "t3"])
        XCTAssertEqual(state.readCovers(chats: ["tm"]), ["tm"], "the Master only when named")
        state.topics["loose"] = Topic(id: "loose", title: "loose", state: .idle, group: "g1")
        XCTAssertEqual(state.readAll(), ["tm", "t3", "lead", "t1", "t2", "loose"])
    }

    /// Past the deepest level, the rest of a chain shows at that level.
    func testTeamsDeeperThanTheLimitShowAtTheLastLevel() {
        var topics: [String: Topic] = [:]
        let length = Tree.deepest + 4
        for level in 0...length {
            topics["c\(level)"] = Topic(
                id: "c\(level)", title: "Chain \(level)", state: .idle, group: "g1", manager: level < length,
                managers: level == 0 ? [] : ["c\(level - 1)"])
        }
        let rows = (0...length).map { String(repeating: " ", count: min($0, Tree.deepest)) + "c\($0)" }
        let tree = Tree(
            list: .written([("g1", "p", rows)]), topics: topics, groups: ["g1": ProjectGroup(id: "g1", name: "p")], filter: "",
            exited: true, starting: [], project: nil)
        let lines = tree.sections[0].rows[0].lines(folded: FoldedTeams())
        XCTAssertEqual(lines.count, length + 1, "nobody is lost")
        XCTAssertEqual(lines.map(\.depth).max(), Tree.deepest)
        XCTAssertEqual(lines.filter { $0.depth == Tree.deepest }.count, length + 1 - Tree.deepest)
    }

    func testAProjectShowsItsTeamsAndItsMembersOfOthers() {
        let state = team()
        let vendetta = state.tree(project: "vendetta")
        XCTAssertEqual(vendetta.sections.map(\.title), ["vendetta"])
        XCTAssertEqual(vendetta.sections[0].topics.map(\.id), ["lead", "t1", "t3", "t2"])
        // In shop, cart's manager is not shown, so cart is listed on its own.
        let shop = state.tree(project: "shop")
        XCTAssertEqual(shop.sections.map(\.title), ["shop"])
        XCTAssertEqual(shop.sections[0].rows.map(\.id), ["t3"])
        XCTAssertEqual(shop.sections[0].rows[0].members, [])
    }

    func testTopicEventsCarryTeamsAndSavedChatsKeepThem() throws {
        var state = team()
        _ = state.apply(["type": "topic", "seq": 9, "topic": topic("t3", "cart", "question", group: "g2")])
        XCTAssertEqual(state.topics["t3"]?.managers, [], "released")
        XCTAssertEqual(state.tree().sections.map(\.title), ["shop", "vendetta"])
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["lead"]?.manager, true)
        XCTAssertEqual(saved.topics["t1"]?.managers, ["lead"])
    }

    func testTeamActionsInAChatsMenu() {
        let state = team()
        func actions(_ id: String) -> [ChatAction] {
            ChatAction.menu(for: state.topics[id]!, interrupt: false).flatMap { $0 }
        }
        XCTAssertTrue(actions("t1").contains(.removeFromManager))
        XCTAssertFalse(actions("t1").contains(.stopManaging))
        XCTAssertFalse(actions("t1").contains(.teamChoices))
        XCTAssertTrue(actions("lead").contains(.stopManaging))
        XCTAssertFalse(actions("lead").contains(.removeFromManager))
        let team: [ChatAction] = [.removeFromManager, .teamChoices, .stopManaging]
        XCTAssertFalse(actions("t2").contains(where: team.contains))
        XCTAssertFalse(actions("tm").contains(where: team.contains))
        // A manager's team model and effort sit with its team, before Stop managing.
        XCTAssertEqual(actions("lead").suffix(5), [.teamChoices, .stopManaging, .restart, .stop, .delete])
    }

    /// A sub-manager leaves its manager's team keeping its own; releasing
    /// it, as Stop managing would, only takes it out, so that waits until it
    /// heads no team. Nobody manages a manager above it.
    func testASubManagersMenuAndCycles() {
        var state = ChatState()
        _ = state.apply(
            snapshot(
                topics: [
                    topic("lead", "lead", "idle", group: "g1", manager: true, managers: ["t2"]),
                    topic("t1", "tests", "running", group: "g1", managers: ["lead"]),
                    topic("t2", "docs", "approval", group: "g1", manager: true),
                    topic("tm", "Master", "idle", group: "g9", master: true),
                ], messages: [], list: Self.teamList))
        let actions = ChatAction.menu(for: state.topics["lead"]!, interrupt: false).flatMap { $0 }
        XCTAssertTrue(actions.contains(.removeFromManager))
        XCTAssertTrue(actions.contains(.teamChoices))
        XCTAssertFalse(actions.contains(.stopManaging))
        XCTAssertTrue(state.under("t1", "t2"), "two levels down")
        XCTAssertTrue(state.under("lead", "t2"))
        XCTAssertFalse(state.under("t2", "lead"))
        XCTAssertFalse(state.under("t2", "t2"))
        state.topics["t2"]?.managers = ["t1"]
        XCTAssertFalse(state.under("t2", "tm"), "a loop ends the walk")
    }

    func testEventsAdvanceSequenceAndIgnoreReplays() {
        var state = loaded()
        let event = messageEvent(6, ["id": "300", "topic": "t1", "from": "agent", "ts": 4000, "text": "next"])
        XCTAssertEqual(state.apply(event).count, 1)
        XCTAssertEqual(state.seq, 6)
        XCTAssertEqual(state.messages["t1"]?.map(\.id), ["100", "300"])
        XCTAssertEqual(state.apply(event), [])
        XCTAssertEqual(state.messages["t1"]?.count, 2)
    }

    func testHistoryMatchesLiveMessagesByTheServersKeysOnly() {
        var state = loaded()
        let history = messageEvent(
            6, ["id": "500", "topic": "t1", "from": "agent", "ts": 500, "text": "cart done", "history": true, "same": ["k1"]])
        XCTAssertEqual(state.apply(history), [])
        XCTAssertEqual(state.unread("t1"), 1)
        XCTAssertTrue(state.find("t1", id: "500")?.isHistory == true)
        // Equal text without a shared key is a different message.
        _ = state.apply(messageEvent(7, ["id": "600", "topic": "t1", "from": "agent", "ts": 600, "text": "cart done"]))
        XCTAssertNotNil(state.find("t1", id: "500"))
        _ = state.apply(
            messageEvent(8, ["id": "700", "topic": "t1", "from": "agent", "ts": 700, "text": "cart done!", "same": ["k0", "k1"]]))
        XCTAssertNil(state.find("t1", id: "500"))
        _ = state.apply(
            messageEvent(9, ["id": "800", "topic": "t1", "from": "agent", "ts": 800, "text": "again", "history": true, "same": ["k0"]]))
        XCTAssertNil(state.find("t1", id: "800"))
    }

    func testVoiceTranscriptsDecodePreviewAndSearch() {
        var state = loaded()
        let voice: [String: JSON] = [
            "id": "300", "topic": "t1", "from": "owner", "ts": 4000, "kind": "voice",
            "blobs": [["id": "b1", "mime": "audio/mp4", "size": 3]],
        ]
        _ = state.apply(messageEvent(6, voice))
        XCTAssertEqual(state.preview("t1", id: "300"), "Voice message")
        var edited = voice
        edited["transcript"] = "Fix the cache"
        _ = state.apply(messageEvent(7, edited, type: "edit"))
        XCTAssertEqual(state.find("t1", id: "300")?.transcript, "Fix the cache")
        XCTAssertEqual(state.preview("t1", id: "300"), "🎤 Fix the cache")
        XCTAssertEqual(state.search("cache").map(\.message.id), ["300"])
    }

    func testBlankMessagesAreDroppedAndBlankEditsRemove() {
        var state = loaded()
        XCTAssertEqual(state.apply(messageEvent(6, ["id": "300", "topic": "t1", "from": "agent", "ts": 4000, "format": "markdown"])), [])
        XCTAssertEqual(state.messages["t1"]?.map(\.id), ["100"])
        XCTAssertEqual(state.unread("t1"), 1)
        _ = state.apply(messageEvent(7, ["id": "100", "topic": "t1", "from": "agent", "ts": 1000, "text": " "], type: "edit"))
        XCTAssertNil(state.messages["t1"])
        XCTAssertNil(state.latest("t1"))
    }

    func testTopicStateRenameAndDeletion() {
        var state = loaded()
        _ = state.apply(["type": "topic", "seq": 6, "topic": topic("t1", "tests", "question", group: "g1")])
        XCTAssertEqual(state.topics["t1"]?.state, .question)
        _ = state.apply(frame(#"{"type":"topic_deleted","seq":7,"topic":"t1"}"#))
        XCTAssertNil(state.topics["t1"])
        XCTAssertNil(state.messages["t1"])
    }

    func testOutgoingLifecycleFromSendingToAccepted() {
        var state = loaded()
        state.addOutgoing(clientId: "c1", topic: "t1", text: "hi", now: Date(timeIntervalSince1970: 5))
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .sending)
        _ = state.apply(frame(#"{"type":"sent","client_id":"c1","id":"400"}"#))
        XCTAssertEqual(state.messages["t1"]?.last?.id, "400")
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .queued)
        let echo: [String: JSON] = ["id": "400", "topic": "t1", "from": "owner", "ts": 5000, "text": "hi", "client_id": "c1"]
        _ = state.apply(messageEvent(6, echo))
        _ = state.apply(frame(#"{"type":"delivered","seq":7,"id":"400"}"#))
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .delivered)
        _ = state.apply(frame(#"{"type":"outcome","seq":8,"topic":"t1","id":"400","outcome":"accepted"}"#))
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .accepted)
        // A late replay of the owner echo never downgrades delivery.
        state.upsert(Message(json: wire(echo))!)
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .accepted)
        XCTAssertEqual(state.messages["t1"]?.filter { $0.from == .owner }.count, 1)
    }

    func testABatchMergesAsItsMessagesOneByOneDo() {
        // Enough messages for the batch to look up IDs and live content by hash.
        var held = ChatState()
        held.addOutgoing(clientId: "c1", topic: "t1", text: "mine", now: Date(timeIntervalSince1970: 1))
        for id in stride(from: 100, through: 400, by: 100) {
            var message = Message(id: String(id), topic: "t1", from: .agent, ts: Int64(id), text: "live \(id)")
            message.same = ["live-\(id)"]
            held.upsert(message)
        }
        func message(_ id: Int, history: Bool = false, same: [String]? = nil, text: String = "text") -> Message {
            var message = Message(id: String(id), topic: id % 2 == 0 ? "t1" : "t2", from: .agent, ts: Int64(id), text: text)
            message.history = history ? true : nil
            message.same = same
            return message
        }
        var batch: [Message] = []
        for id in stride(from: 1010, to: 1400, by: 25) { batch.append(message(id, history: true, same: ["h-\(id)"])) }
        // History repeating live messages, a live message retiring a history copy,
        // an edit, a blank edit, an older message, and the owner's echo.
        batch.append(message(500, history: true, same: ["live-200"]))
        batch.append(message(600, same: ["h-1060"]))
        batch.append(message(300, text: "edited"))
        batch.append(message(400, text: ""))
        batch.append(message(10))
        var echo = Message(id: "700", topic: "t1", from: .owner, ts: 700, text: "mine")
        echo.clientId = "c1"
        batch.append(echo)
        batch.append(message(500, history: true, same: ["live-200"]))
        XCTAssertGreaterThanOrEqual(batch.count, 16)
        var together = held
        together.upsert(contentsOf: batch)
        var alone = held
        for message in batch { alone.upsert(message) }
        XCTAssertEqual(together.messages, alone.messages)
        XCTAssertNil(together.find("t1", id: "1060"))
        XCTAssertNil(together.find("t1", id: "400"))
        XCTAssertNil(together.find("t1", id: "500"))
        XCTAssertEqual(together.find("t1", id: "300")?.text, "edited")
        XCTAssertEqual(together.messages["t1"]?.filter { $0.clientId == "c1" }.map(\.id), ["700"])
        let ids = together.messages["t1"]?.map(\.numericId) ?? []
        XCTAssertEqual(ids, ids.sorted())
    }

    func testTopicsCarryTheirPicture() {
        var state = loaded()
        var emoji = topic("t1", "tests", "running", group: "g1")
        if case .object(var fields) = emoji {
            fields["avatar"] = ["emoji": "🦊"]
            emoji = .object(fields)
        }
        _ = state.apply(["type": "topic", "seq": 6, "topic": emoji])
        XCTAssertEqual(state.topics["t1"]?.picture, .emoji("🦊"))
        var image = topic("t1", "tests", "running", group: "g1")
        if case .object(var fields) = image {
            fields["avatar"] = ["image": "avatar-ab"]
            image = .object(fields)
        }
        _ = state.apply(["type": "topic", "seq": 7, "topic": image])
        XCTAssertEqual(state.topics["t1"]?.picture, .image("avatar-ab"))
        _ = state.apply(["type": "topic", "seq": 8, "topic": topic("t1", "tests", "running", group: "g1")])
        XCTAssertNil(state.topics["t1"]?.picture)
    }

    /// A picture Vendetta drew reads apart from one the owner set: rows draw
    /// it, but a manager keeps its team glyph and only the owner's is removable.
    func testDrawnPicturesKeepTheirPlace() {
        var state = loaded()
        func with(_ avatar: JSON, manager: Bool = false, seq: Int) {
            var json = topic("t1", "tests", "running", group: "g1")
            if case .object(var fields) = json {
                fields["avatar"] = avatar
                fields["manager"] = .bool(manager)
                json = .object(fields)
            }
            _ = state.apply(["type": "topic", "seq": .number(Double(seq)), "topic": json])
        }
        with(["image": "gen-ab", "generated": true], seq: 6)
        let drawn = state.topics["t1"]
        XCTAssertEqual(drawn?.picture, .generated("gen-ab"))
        XCTAssertEqual(drawn?.picture?.handSet, false)
        XCTAssertEqual(drawn?.picture?.imageId, "gen-ab")

        with(["image": "gen-ab", "generated": true], manager: true, seq: 7)
        XCTAssertEqual(state.topics["t1"]?.picture, .generated("gen-ab"), "a manager keeps its drawn picture")

        with(["image": "avatar-ab"], manager: true, seq: 8)
        XCTAssertEqual(state.topics["t1"]?.picture, .image("avatar-ab"), "the owner's picture wins")
        XCTAssertEqual(state.topics["t1"]?.picture?.handSet, true)
    }

    func testTopicsCarryTheToolCallsInFlight() {
        func running(_ tools: JSON?, state: String = "running") -> JSON {
            var value = topic("t1", "tests", state, group: "g1")
            if case .object(var fields) = value, let tools {
                fields["tools"] = tools
                value = .object(fields)
            }
            return value
        }
        var state = ChatState()
        _ = state.apply(snapshot(topics: [running([["name": "Read", "detail": "src/lib.rs"]])]))
        XCTAssertEqual(state.topics["t1"]?.tools, [ToolCall(name: "Read", detail: "src/lib.rs")])
        _ = state.apply([
            "type": "topic", "seq": 6,
            "topic": running([["name": "Read", "detail": "src/lib.rs"], ["name": "Bash", "detail": "cargo test"], ["name": "Grep", "detail": ""]]),
        ])
        XCTAssertEqual(
            state.topics["t1"]?.tools,
            [ToolCall(name: "Read", detail: "src/lib.rs"), ToolCall(name: "Bash", detail: "cargo test"), ToolCall(name: "Grep")],
            "oldest first; an empty detail is none")
        let current = state.topics["t1"]?.currentTool
        XCTAssertEqual(current?.call, ToolCall(name: "Grep"), "the newest is current")
        XCTAssertEqual(current?.others, 2)
        _ = state.apply(["type": "topic", "seq": 7, "topic": running([["name": "Bash", "detail": "cargo test"]])])
        XCTAssertEqual(state.topics["t1"]?.currentTool?.call, ToolCall(name: "Bash", detail: "cargo test"))
        XCTAssertEqual(state.topics["t1"]?.currentTool?.others, 0)
        _ = state.apply(["type": "topic", "seq": 8, "topic": running([])])
        XCTAssertEqual(state.topics["t1"]?.tools, [])
        XCTAssertNil(state.topics["t1"]?.currentTool)
        _ = state.apply(["type": "topic", "seq": 9, "topic": running([["name": "Bash"]])])
        _ = state.apply(["type": "topic", "seq": 10, "topic": running(nil)])
        XCTAssertEqual(state.topics["t1"]?.tools, [], "absent means none in flight")
        var idle = Topic(id: "t2", title: "docs", state: .idle, tools: [ToolCall(name: "Bash")])
        XCTAssertNil(idle.currentTool, "only a running agent has a current tool")
        idle.state = .running
        XCTAssertEqual(idle.currentTool?.call, ToolCall(name: "Bash"))
    }

    func testWithNoCallOpenTheTurnsNewestStaysDone() {
        func running(_ tools: JSON) -> JSON {
            guard case .object(var fields) = topic("t1", "tests", "running", group: "g1") else { return .null }
            fields["tools"] = tools
            return .object(fields)
        }
        var state = ChatState()
        _ = state.apply(snapshot(topics: [running([["name": "Read", "detail": "src/lib.rs", "done": true]])]))
        XCTAssertEqual(state.topics["t1"]?.tools, [ToolCall(name: "Read", detail: "src/lib.rs", done: true)])
        let current = state.topics["t1"]?.currentTool
        XCTAssertEqual(current?.call, ToolCall(name: "Read", detail: "src/lib.rs", done: true), "the last call stays")
        XCTAssertEqual(current?.others, 0)
        // Only a wire true is done.
        _ = state.apply(["type": "topic", "seq": 6, "topic": running([["name": "Bash", "done": false], ["name": "Grep", "done": .null]])])
        XCTAssertEqual(state.topics["t1"]?.tools, [ToolCall(name: "Bash"), ToolCall(name: "Grep")])
        // A done call beside open ones is never current and never counted.
        _ = state.apply(["type": "topic", "seq": 7, "topic": running([["name": "Bash"], ["name": "Read", "done": true]])])
        XCTAssertEqual(state.topics["t1"]?.currentTool?.call, ToolCall(name: "Bash"))
        XCTAssertEqual(state.topics["t1"]?.currentTool?.others, 0)
    }

    /// A resumed connection sends only what changed after the saved cursor, so
    /// a saved state keeps the tool calls in flight with everything else.
    func testASavedStateKeepsToolCallsInFlight() throws {
        var state = loaded()
        guard case .object(var fields) = topic("t1", "tests", "running", group: "g1") else { return XCTFail() }
        fields["tools"] = [["name": "Bash", "detail": "cargo test"]]
        _ = state.apply(["type": "topic", "seq": 6, "topic": .object(fields)])
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t1"]?.tools, [ToolCall(name: "Bash", detail: "cargo test")])
        XCTAssertEqual(saved.topics["t1"]?.currentTool?.call, ToolCall(name: "Bash", detail: "cargo test"))
        XCTAssertEqual(saved, state, "everything is kept")
    }

    func testAgentInfoDecodesAndFormats() throws {
        KnownHarnesses.current = harnesses(["claude": "Claude", "opencode": "OpenCode"])
        defer { KnownHarnesses.current = [] }
        let info = try frame(#"""
            {"provider":"claude","supported":true,"as_of_ms":1000,
             "model":{"id":"claude-opus-5-5","name":"Opus 5.5","provider":null,"effort":"xhigh","detail":"thinking summarized"},
             "context":{"used":713695,"window":1000000},
             "session":{"input":12000,"output":340000,"cache_read":51000000,"cache_write":900000,"reasoning":120000,"cost_usd":null,"responses":3848},
             "limits":[{"name":"5-hour","scope":null,"used_percent":5.0,"window_minutes":300,"resets_at_ms":8040000,"as_of_ms":900}],
             "plan":"max 20x","credits":null}
            """#).decode(AgentInfo.self)
        XCTAssertEqual(info.model?.name, "Opus 5.5")
        XCTAssertEqual(info.providerName, "Claude")
        XCTAssertEqual(info.context?.fraction ?? 0, 0.713695, accuracy: 0.000001)
        XCTAssertEqual(info.session?.cacheRead, 51_000_000)
        XCTAssertEqual(info.limits?.first?.usedPercent, 5)
        XCTAssertEqual(AgentInfo.tokens(950), "950")
        XCTAssertEqual(AgentInfo.tokens(12_340), "12.3k")
        XCTAssertEqual(AgentInfo.tokens(713_695), "713k")
        XCTAssertEqual(AgentInfo.tokens(1_000_000), "1M")
        XCTAssertEqual(AgentInfo.tokens(4_500_000), "4.5M")
        let now = Date(timeIntervalSince1970: 0)
        XCTAssertEqual(AgentInfo.countdown(to: 8_040_000, from: now), "2h 14m")
        XCTAssertEqual(AgentInfo.countdown(to: 3 * 86_400_000 + 4 * 3_600_000, from: now), "3d 4h")
        XCTAssertEqual(AgentInfo.countdown(to: 30_000, from: now), "now")
        XCTAssertEqual(AgentInfo.planName("max 20x"), "Max 20x")
        let bare = try frame(#"{"provider":"opencode","supported":false}"#).decode(AgentInfo.self)
        XCTAssertNil(bare.model)
        XCTAssertEqual(bare.providerName, "OpenCode")
        let vendor = try frame(#"{"provider":"claude","model":{"id":"m","name":"M","provider":"anthropic"}}"#).decode(AgentInfo.self)
        XCTAssertEqual(vendor.providerName, "Claude")
        let unknown = try frame(#"{"provider":"zeta"}"#).decode(AgentInfo.self)
        XCTAssertEqual(unknown.providerName, "zeta")
        XCTAssertEqual(unknown.modelProviderName, "zeta")
        let served = try frame(#"{"provider":"opencode","model":{"id":"m","name":"M","provider":"anthropic","provider_name":"Claude"}}"#).decode(AgentInfo.self)
        XCTAssertEqual(served.providerName, "OpenCode")
        XCTAssertEqual(served.modelProviderName, "Claude")
    }

    private func harnesses(_ names: KeyValuePairs<String, String>) -> [WireHarness] {
        names.map { WireHarness(id: $0.key, name: $0.value, logo: nil, capabilities: [], efforts: [], launchable: true, running: true) }
    }

    /// Days follow the reader's calendar across a clock change: in Athens, 00:30
    /// in summer time starts a day though today's offset would put it before
    /// midnight, and the 25-hour day of the change is one day.
    func testRowsStartDaysByTheReadersCalendarAcrossAClockChange() throws {
        let athens = try XCTUnwrap(TimeZone(identifier: "Europe/Athens"))
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = athens
        func ms(_ day: Int, _ hour: Int, _ minute: Int) -> Double {
            let date = calendar.date(from: DateComponents(year: 2026, month: 10, day: day, hour: hour, minute: minute))!
            return (date.timeIntervalSince1970 * 1000).rounded()
        }
        var state = ChatState()
        _ = state.apply(snapshot(messages: []))
        let times = [ms(24, 23, 0), ms(25, 0, 30), ms(25, 23, 30), ms(26, 0, 30)]
        for (index, ts) in times.enumerated() {
            _ = state.apply(messageEvent(index + 6, [
                "id": .string(String(100 + index)), "topic": "t1", "from": "owner", "ts": .number(ts), "text": "Hi",
            ]))
        }
        let options = RowsOptions(rows: 100, showThinking: true, showToolCalls: true, zone: athens.identifier)
        XCTAssertEqual(state.rows("t1", options).days, [true, true, false, true])
        XCTAssertEqual(state.rows("t1", options).looks["101"]?.first, true)
    }

    /// Where the clock jumps at midnight, as Santiago's does in September, that
    /// day starts at 01:00 and every later day at midnight again, worked out
    /// forward from older messages or back from newer ones.
    func testDaysStartAtMidnightAgainAfterAClockChangeAtMidnight() throws {
        let santiago = try XCTUnwrap(TimeZone(identifier: "America/Santiago"))
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = santiago
        func ms(_ day: Int, _ hour: Int, _ minute: Int) -> Double {
            let date = calendar.date(from: DateComponents(year: 2026, month: 9, day: day, hour: hour, minute: minute))!
            return (date.timeIntervalSince1970 * 1000).rounded()
        }
        let options = RowsOptions(rows: 100, showThinking: true, showToolCalls: true, zone: santiago.identifier)
        func days(_ batches: [[Double]]) -> [Bool] {
            var state = ChatState()
            _ = state.apply(snapshot(messages: []))
            var seq = 5
            for batch in batches {
                for ts in batch {
                    seq += 1
                    _ = state.apply(messageEvent(seq, [
                        "id": .string(String(seq)), "topic": "t1", "from": "owner", "ts": .number(ts), "text": "Hi",
                    ]))
                }
                _ = state.rows("t1", options)
            }
            return state.rows("t1", options).days
        }
        // Forward: from Saturday the 5th across the jump into Sunday the 6th, to Monday.
        XCTAssertEqual(days([[ms(5, 23, 30)], [ms(6, 1, 30), ms(7, 0, 30)]]), [true, true, true])
        // Back: a day after the jump first, then older days across it.
        XCTAssertEqual(days([[ms(9, 0, 30)], [ms(1, 12, 0), ms(6, 1, 30), ms(7, 0, 30)]]), [true, true, true, true])
    }

    func testThinkingResponsesAreMarkedAndNeverSpokenOrPreviewed() {
        var state = loaded()
        _ = state.apply(messageEvent(6, [
            "id": "300", "topic": "t1", "from": "agent", "ts": 4000, "format": "progress",
            "responses": ["First reply", "Weighing the options", "Second reply"], "thinking": [1],
        ]))
        let progress = state.find("t1", id: "300")!
        XCTAssertEqual(progress.thinking, [1])
        let turn = state.rows("t1", RowsOptions(rows: 1000, showThinking: true, showToolCalls: true, running: true))
        let rows = turn.shown.filter { $0.id.hasPrefix("300~") }
        XCTAssertEqual(rows.map { $0.isThinking == true }, [false, true, false])
        XCTAssertEqual(rows.map(\.mayBeSpoken), [true, false, true])
        XCTAssertEqual(rows.map(\.isStatus), [false, false, false])
        XCTAssertEqual(turn.status?.id, "300")
        XCTAssertEqual(state.spokenText(rows[1]), "")
        XCTAssertFalse(state.spokenText(progress).contains("Weighing"))
        XCTAssertEqual(state.preview("t1", id: "300"), "Second reply")
        XCTAssertEqual(state.quote("t1", id: "300")?.text, "Second reply")
        XCTAssertEqual(state.quote("t1", id: "300")?.from, "Agent")
        let thoughtWire = wire([
            "id": "200", "topic": "t1", "from": "agent", "ts": 2, "format": "progress",
            "responses": ["Only thinking"], "thinking": [0], "history": true,
        ])
        let thought = Message(json: thoughtWire)!
        XCTAssertEqual(preview(thoughtWire), "Thinking…")
        XCTAssertEqual(drawn([thought], topic: "t1").shown.first?.isThinking, true)
    }

    func testTurnThatOnlyThoughtReadsThinkingOnlyWhileRunning() {
        var state = loaded()
        _ = state.apply(messageEvent(6, [
            "id": "300", "topic": "t1", "from": "agent", "ts": 4000, "format": "progress",
            "responses": ["Only thinking"], "thinking": [0],
        ]))
        XCTAssertEqual(state.rowPreview("t1", state: .running), "Thinking…")
        // Interrupted before a word: the row says the agent's state.
        XCTAssertEqual(state.rowPreview("t1", state: .idle), "Ready")
        XCTAssertEqual(state.rowPreview("t1", state: .exited), "Ended")
        _ = state.apply(messageEvent(7, [
            "id": "300", "topic": "t1", "from": "agent", "ts": 4000, "format": "progress",
            "responses": ["Weighing the options", "Second reply"], "thinking": [0], "rev": 1,
        ], type: "edit"))
        XCTAssertEqual(state.rowPreview("t1", state: .idle), "Second reply")
        XCTAssertNil(state.rowPreview("t9", state: .idle))
    }

    func testEchoBeforeSentReplacesThePlaceholder() {
        var state = loaded()
        state.addOutgoing(clientId: "c2", topic: "t1", text: "fast")
        _ = state.apply(messageEvent(6, ["id": "500", "topic": "t1", "from": "owner", "ts": 5000, "text": "fast", "client_id": "c2"]))
        _ = state.apply(frame(#"{"type":"sent","client_id":"c2","id":"500"}"#))
        XCTAssertEqual(state.messages["t1"]?.filter { $0.clientId == "c2" }.map(\.id), ["500"])
    }

    func testFailuresAreKeptForManualResend() {
        var state = loaded()
        state.addOutgoing(clientId: "c3", topic: "t1", text: "x")
        let effects = state.apply(frame(#"{"type":"send_failed","client_id":"c3","message":"Unknown topic"}"#))
        XCTAssertEqual(effects, [.sendFailed(clientId: "c3", message: "Unknown topic")])
        // A send to a starting chat says so, for the app to queue it instead.
        state.addOutgoing(clientId: "c4", topic: "t1", text: "y")
        let starting = state.apply(
            frame(#"{"type":"send_failed","client_id":"c4","reason":"starting","message":"The agent is still starting"}"#))
        XCTAssertEqual(starting, [.sendFailed(clientId: "c4", message: "The agent is still starting", reason: "starting")])
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .failed)
        state.discard(clientId: "c3")
        XCTAssertNil(state.messages["t1"]?.first { $0.clientId == "c3" })
    }

    /// A task's agent replies and exits: its chat stays in the list with
    /// exited agents hidden, and on the badge, until that reply is read.
    func testAnExitedTasksUnreadReplyStaysListedAndCountsUntilRead() {
        var state = loaded()
        _ = state.apply(snapshot(topics: [
            topic("t1", "tests", "exited", group: "g1"), topic("t2", "docs", "approval", group: "g1"),
            topic("t3", "cart", "idle", group: "g2"), topic("tm", "Master", "idle", group: "g9", master: true),
        ]))
        let listed = { (state: ChatState) in state.tree(exited: false).sections.flatMap(\.topics).map(\.id).sorted() }
        XCTAssertEqual(state.unread("t1"), 1)
        XCTAssertEqual(state.totalUnread, 2)
        XCTAssertEqual(listed(state), ["t1", "t2", "t3"])
        XCTAssertEqual(Listing(state).tree(exited: false).sections.flatMap(\.topics).map(\.id).sorted(), ["t1", "t2", "t3"])
        XCTAssertEqual(state.markAllRead("t1"), 100)
        XCTAssertEqual(state.totalUnread, 1)
        XCTAssertEqual(listed(state), ["t2", "t3"])
        XCTAssertEqual(Listing(state).tree(exited: false).sections.flatMap(\.topics).map(\.id).sorted(), ["t2", "t3"])
    }

    func testReadMarkersAndUnreadCounts() {
        var state = loaded()
        XCTAssertEqual(state.unread("t1"), 1)
        XCTAssertEqual(state.totalUnread, 2)
        XCTAssertEqual(state.markAllRead("t1"), 100)
        XCTAssertNil(state.markAllRead("t1"))
        XCTAssertEqual(state.unread("t1"), 0)
        _ = state.apply(frame(#"{"type":"read","seq":6,"topic":"t3","upto":"200"}"#))
        XCTAssertEqual(state.totalUnread, 0)
        // A resync never moves a read marker backwards.
        _ = state.apply(snapshot())
        XCTAssertEqual(state.totalUnread, 0)
    }

    func testAMessageTheAppCannotReadLeavesTheRestOfTheSnapshot() {
        var state = ChatState()
        _ = state.apply(
            snapshot(messages: [
                wire(["id": "1", "topic": "t1", "from": "agent", "text": "kept"]),
                wire(["id": "2", "topic": "t1", "from": "agent", "kind": "hologram", "text": "unknown kind"]),
            ]))
        XCTAssertEqual(state.messages["t1"]?.map(\.id), ["1"])
        XCTAssertEqual(state.topics.count, 4)
    }

    func testResyncMergesHistoryAndDropsDeletedTopics() {
        var state = loaded()
        _ = state.apply(
            snapshot(
                epoch: "e2", seq: 1, topics: [topic("t1", "tests", "idle", group: "g1")],
                messages: [wire(["id": "900", "topic": "t1", "from": "agent", "ts": 9000, "text": "after restart"])]))
        XCTAssertEqual(state.epoch, "e2")
        XCTAssertEqual(state.seq, 1)
        XCTAssertEqual(state.messages["t1"]?.map(\.id), ["100", "900"])
        XCTAssertNil(state.messages["t3"])
        XCTAssertNil(state.topics["t2"])
    }

    func testEditsReplaceAndButtonsClear() {
        var state = loaded()
        let buttons: JSON = [[["text": "Yes", "data": "x:1:yes", "role": "destructive"], ["text": "No", "data": "x:1:no", "role": "cancel"]]]
        _ = state.apply(messageEvent(6, ["id": "600", "topic": "t1", "from": "agent", "ts": 1, "text": "Delete?", "buttons": buttons]))
        XCTAssertEqual(state.find("t1", id: "600").map { ChoiceRole($0.buttons[0][0]) }, .destructive)
        _ = state.apply(frame(#"{"type":"buttons_cleared","seq":7,"topic":"t1","id":"600"}"#))
        XCTAssertTrue(state.find("t1", id: "600")!.buttons.isEmpty)
        _ = state.apply(messageEvent(8, ["id": "600", "topic": "t1", "from": "agent", "ts": 1, "text": "Deleted", "edited": 2], type: "edit"))
        XCTAssertEqual(state.find("t1", id: "600")?.text, "Deleted")
    }

    func testSearchFindsMessagesAcrossTopics() {
        let state = loaded()
        XCTAssertEqual(state.search("HELLO").map(\.topic), ["t1"])
        XCTAssertEqual(state.search("h"), [])
    }

    /// Search's snippet, through the engine: plain text, and a late match cut with "…".
    func testASearchSnippetIsPlainAndShowsALateMatch() throws {
        let late = String(repeating: "word ", count: 30) + "the needle is here " + String(repeating: "tail ", count: 40)
        var state = ChatState()
        _ = state.apply(
            snapshot(messages: [
                wire(["id": "100", "topic": "t1", "from": "agent", "ts": 1000, "text": "## Plan\n\n**Release notes** need `git push`", "format": "markdown"]),
                wire(["id": "200", "topic": "t3", "from": "agent", "ts": 3000, "text": .string(late)]),
            ]))
        XCTAssertEqual(try XCTUnwrap(state.search("release").first).snippet, "Plan Release notes need git push")
        let cut = try XCTUnwrap(state.search("needle").first).snippet
        XCTAssertTrue(cut.hasPrefix("…"), cut)
        XCTAssertTrue(cut.contains("the needle is here"), cut)
        XCTAssertLessThanOrEqual(cut.count, 141)
    }

    func testStatePersistsAsJSONAndStartsOverFromAnotherFormat() throws {
        var state = loaded()
        state.addOutgoing(clientId: "c9", topic: nil, text: "root")
        let data = try JSONEncoder().encode(state)
        XCTAssertEqual(try JSONDecoder().decode(ChatState.self, from: data), state)
        var saved = try JSON.parse(String(decoding: data, as: UTF8.self))
        if case .object(var object) = saved {
            object["version"] = 1
            saved = .object(object)
        }
        XCTAssertThrowsError(try saved.decode(ChatState.self))
    }

    func testPairedAndRefusedFrames() {
        var state = ChatState()
        XCTAssertEqual(
            state.apply(frame(#"{"type":"paired","device":"d","token":"tok"}"#)),
            [.paired(device: "d", token: "tok")])
        XCTAssertEqual(
            state.apply(frame(#"{"type":"error","code":"unauthorized","message":"revoked"}"#)),
            [.rejected(code: "unauthorized", message: "revoked")])
        XCTAssertEqual(
            state.apply(frame(#"{"type":"error","code":"request","request":"tasks","message":"no"}"#)),
            [.requestFailed(request: "tasks", message: "no")])
    }

    func testNarrationArrivesInPiecesThenItsResult() {
        var state = ChatState()
        XCTAssertEqual(
            state.apply(
                frame(#"{"type":"narration_part","request":"r","index":0,"mime":"audio/mpeg","data":"AQI=","length":95.5}"#)),
            [.narrationPart(request: "r", index: 0, data: Data([1, 2]), length: 95.5)])
        XCTAssertEqual(
            state.apply(frame(#"{"type":"narration_part","request":"r","index":1,"mime":"audio/mpeg","data":"AQI="}"#)),
            [.narrationPart(request: "r", index: 1, data: Data([1, 2]), length: nil)])
        XCTAssertEqual(state.apply(frame(#"{"type":"narration_part","request":"r","index":1}"#)), [])
        let done = state.apply(frame(#"{"type":"narration_result","request":"r","ok":true,"parts":1}"#))
        guard case .result(let result) = done.first else { return XCTFail("\(done)") }
        XCTAssertTrue(result.ok)
        XCTAssertEqual(result.request, "r")
    }

    func testBlobsDecodeForImagesAndAlbums() {
        let imageWire = wire([
            "id": "1", "topic": "t1", "from": "agent", "ts": 1, "kind": "image",
            "blobs": [["id": "b1", "mime": "image/png", "size": 10, "width": 40, "height": 20]],
        ])
        let image = Message(json: imageWire)!
        XCTAssertEqual(image.blobs.first?.aspectRatio, 2)
        XCTAssertEqual(preview(imageWire), "Photo")
        let album = Message(
            json: wire([
                "id": "2", "topic": "t1", "from": "owner", "ts": 1, "kind": "album",
                "blobs": [["id": "a", "mime": "image/jpeg", "size": 1], ["id": "b", "mime": "image/jpeg", "size": 1]],
            ]))!
        XCTAssertEqual(album.blobs.map(\.id), ["a", "b"])
        XCTAssertEqual(album.delivery, .queued)
    }
}

/// Replays the server-generated frame sequences in fixtures/app and checks the
/// state they must leave, the same check the web kit runs.
final class FixtureTests: XCTestCase {
    static let directory = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().appendingPathComponent("../../../../../fixtures/app").standardized

    func projection(_ state: ChatState) -> JSON {
        let topics: [JSON] = state.topics.values.sorted { $0.id < $1.id }.map {
            ["id": .string($0.id), "title": .string($0.title), "state": .string($0.state.rawValue), "read": .number(Double($0.read))]
        }
        var messages: [String: JSON] = [:]
        for (key, list) in state.messages {
            messages[key] = .array(
                list.map { message in
                    var object: [String: JSON] = [
                        "id": .string(message.id), "from": .string(message.from.rawValue), "text": .string(message.text),
                        "history": .bool(message.isHistory),
                    ]
                    if message.from == .owner, let delivery = message.delivery { object["delivery"] = .string(delivery.rawValue) }
                    if let receipt = message.receipt { object["receipt"] = .string(receipt.rawValue) }
                    return .object(object)
                })
        }
        let queues = state.queues.mapValues { JSON.array($0.items.map { .string($0.id) }) }
        let unread = Dictionary(uniqueKeysWithValues: state.topics.keys.map { ($0, JSON.number(Double(state.unread($0)))) })
        return ["topics": .array(topics), "messages": .object(messages), "queues": .object(queues), "unread": .object(unread)]
    }

    func testServerFixtures() throws {
        let files = try FileManager.default.contentsOfDirectory(at: Self.directory, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "json" }
        XCTAssertFalse(files.isEmpty, "no fixtures in \(Self.directory.path)")
        for file in files {
            let fixture = try JSON.parse(String(contentsOf: file, encoding: .utf8))
            var state = ChatState()
            var requests: [JSON] = []
            for frame in fixture["frames"].array ?? [] {
                for case .getMessage(let topic, let id) in state.apply(frame) {
                    requests.append(["topic": topic.map(JSON.string) ?? .null, "id": .string(id)])
                }
            }
            let name = "\(file.lastPathComponent): \(fixture["description"].string ?? "")"
            XCTAssertEqual(projection(state), fixture["expect"], name)
            // The get_message requests sent, in order, and chosen messages' revisions and responses.
            XCTAssertEqual(JSON.array(requests), fixture["requests"].array.map(JSON.array) ?? [], name)
            // Chosen messages' question card, as the chat engine hands it over.
            if case .object(let chats) = fixture["questions"] {
                for (chat, ids) in chats {
                    guard case .object(let ids) = ids else { continue }
                    for (id, expected) in ids {
                        let card = try JSONDecoder().decode(WireQuestion.self, from: Data(expected.serialized().utf8))
                        XCTAssertEqual(state.find(chat, id: id)?.question, card, "\(name) \(chat)/\(id) question")
                    }
                }
            }
            // Chosen messages' approval card, as the chat engine hands it over.
            if case .object(let chats) = fixture["approvals"] {
                for (chat, ids) in chats {
                    guard case .object(let ids) = ids else { continue }
                    for (id, expected) in ids {
                        let card = try JSONDecoder().decode(WireApproval.self, from: Data(expected.serialized().utf8))
                        XCTAssertEqual(state.find(chat, id: id)?.approval, card, "\(name) \(chat)/\(id) approval")
                    }
                }
            }
            if case .object(let chats) = fixture["progress"] {
                for (chat, ids) in chats {
                    guard case .object(let ids) = ids else { continue }
                    for (id, expected) in ids {
                        let message = state.find(chat, id: id)
                        XCTAssertEqual(message.map { Double($0.revision) }, expected["rev"].number, "\(name) \(chat)/\(id) rev")
                        XCTAssertEqual(message?.responses.map { JSON.array($0.map(JSON.string)) }, expected["responses"], "\(name) \(chat)/\(id) responses")
                    }
                }
            }
        }
    }
}

/// The spoken reply is `speech`; `audio` is an agent's audio file.
final class SpeechAndAudioKindTests: XCTestCase {
    var state = ChatState()

    func messages(_ fixture: String) throws -> [Message] {
        let file = FixtureTests.directory.appendingPathComponent(fixture)
        let json = try JSON.parse(String(contentsOf: file, encoding: .utf8))
        state = ChatState()
        for frame in json["frames"].array ?? [] { _ = state.apply(frame) }
        return state.messages.values.flatMap { $0 }
    }

    func testTheFixturesSpeechIsTheSpokenReplyAndItsAudioAFile() throws {
        let all = try messages("media.json")
        let speech = try XCTUnwrap(all.first { $0.kind == .speech })
        XCTAssertEqual(state.preview(speech.topic, id: speech.id), "Spoken reply")
        XCTAssertFalse(speech.blobs.first?.isAudioFile ?? true, "fetched with blob, as before")
        let audio = try XCTUnwrap(all.first { $0.kind == .audio })
        XCTAssertEqual(audio.text, "soft")
        let blob = try XCTUnwrap(audio.blobs.first)
        XCTAssertEqual(blob.fileName, "whoosh-1.wav")
        XCTAssertTrue(blob.isAudioFile)
        XCTAssertTrue(blob.isMarkable)
        XCTAssertFalse(blob.isMedia, "never in the gallery")
        XCTAssertEqual(state.preview(audio.topic, id: audio.id), "whoosh-1.wav")
        XCTAssertNotNil(blob.durationMs)
    }
}

/// The App tests carry copies of the fixtures they read, so they run from a
/// copy of ios/ alone; the copies must stay the repository's.
final class AppTestFixtureTests: XCTestCase {
    static let copies = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().appendingPathComponent("../../../../App/Tests/Fixtures").standardized
    static let repository = FixtureTests.directory.deletingLastPathComponent()

    func testTheAppTestsCopiesAreTheRepositorysFixtures() throws {
        let walk = try XCTUnwrap(FileManager.default.enumerator(at: Self.copies, includingPropertiesForKeys: [.isRegularFileKey]))
        var checked = 0
        for case let copy as URL in walk where (try? copy.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true {
            let path = String(copy.standardized.path.dropFirst(Self.copies.path.count + 1))
            let original = Self.repository.appendingPathComponent(path)
            XCTAssertEqual(try? Data(contentsOf: copy), try? Data(contentsOf: original), "ios/App/Tests/Fixtures/\(path) differs from fixtures/\(path)")
            checked += 1
        }
        XCTAssertEqual(checked, 8, "the copies the App tests read")
    }
}
