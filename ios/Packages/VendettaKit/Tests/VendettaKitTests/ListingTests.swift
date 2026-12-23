import XCTest

@testable import VendettaKit

final class ListingTests: XCTestCase {
    /// A state with teams, an exited chat, a master, and chats with
    /// messages and creation times.
    func state() -> ChatState {
        func created(_ topic: JSON, _ ms: Double) -> JSON {
            guard case .object(var object) = topic else { return topic }
            object["created_ms"] = .number(ms)
            return .object(object)
        }
        var state = engineState(
            topics: [
                topic("m", "Master", "idle", group: "g1", master: true), topic("a", "Lead", "running", group: "g1", manager: true),
                topic("b", "Member", "idle", group: "g2", managers: ["a"]), topic("c", "Cart totals", "question", group: "g2"),
                created(topic("d", "Old", "exited", group: "g2"), 5), created(topic("e", "Quiet", "idle", group: "g1"), 9),
            ],
            groups: [["id": "g1", "name": "vendetta"], ["id": "g2", "name": "shop"]])
        state.topics["a"]?.tools = [ToolCall(name: "Bash")]
        state.upsert(contentsOf: [
            Message(id: "1", topic: "a", from: .agent, ts: 100, text: "one"),
            Message(id: "2", topic: "b", from: .agent, ts: 300, text: "two"),
            Message(id: "3", topic: "c", from: .agent, ts: 200, text: "three"),
            Message(id: "4", topic: "m", from: .agent, ts: 50, text: "four"),
        ])
        // As the server lists them: Quiet, the newest created, on top.
        state.list = .written(
            master: "m", [("g1", "vendetta", ["e", "a", " b"]), ("g2", "shop", ["c", "b", "d"])], bands: ["d": .exited],
            away: ["b": "a"], elsewhere: ["b"])
        return state
    }

    /// What screens ask of all the chats, from one pass over them.
    func testARollSaysWhoWorksWhereAndForWhom() {
        var state = self.state()
        state.topics["b"]?.shares = [WireShareTo(id: "p2", name: "Ben"), WireShareTo(id: "p1", name: "Ana")]
        state.topics["c"]?.shares = [WireShareTo(id: "p1", name: "Ana")]
        state.topics["c"]?.managers = ["b"]
        let roll = Listing(state).roll
        XCTAssertEqual(roll.members, ["a": ["b"], "b": ["c"]])
        XCTAssertEqual(roll.live, ["vendetta": 2, "shop": 2], "neither the Master nor an ended one")
        XCTAssertEqual(roll.projects, ["shop", "vendetta"])
        XCTAssertEqual(roll.own, ["shop", "vendetta"])
        XCTAssertEqual(roll.groups["shop"]?.id, "g2")
        XCTAssertEqual(roll.shares.mapValues { $0.map(\.name) }, ["shop": ["Ana", "Ben"]])
        XCTAssertEqual(roll.beneath(["a"]), ["b", "c"])
        XCTAssertEqual(roll.beneath(["c"]), [])
    }

    /// A listing is made for every topic event: once warm, making one asks the
    /// kit nothing however many chats there are, working with tools or not.
    func testListingsOverTopicEventsAskTheKitNothingOnceWarm() {
        var state = ChatState()
        var seq = 0
        func event(_ topic: JSON) {
            seq += 1
            _ = state.apply(["type": "topic", "seq": .number(Double(seq)), "topic": topic])
        }
        for index in 0..<60 { event(Bench.topic(index, state: index % 3 == 0 ? "running" : "idle", tools: index % 3 == 0 ? 2 : 0)) }
        _ = Listing(state)
        KitCalls.counting = true
        defer { KitCalls.counting = false }
        var asked = 0
        for round in 0..<30 {
            KitCalls.counting = false
            let index = round % 60
            event(Bench.topic(index, state: round % 2 == 0 ? "running" : "idle", tools: round % 2 == 0 ? 3 : 0))
            KitCalls.counting = true
            let before = KitCalls.count
            let listing = Listing(state)
            asked += KitCalls.count - before
            XCTAssertEqual(listing.topics.count, 60)
            XCTAssertTrue(listing.topics.values.allSatisfy { $0.tools.isEmpty && $0.currentTool == nil })
        }
        XCTAssertEqual(asked, 0, "a listing asked the kit")
    }

    /// A turn's end, a new chat, or one gone has History read again; a
    /// change that keeps every chat's state does not.
    func testHistoryMovesWithAChatsState() {
        var state = state()
        let before = Listing(state)
        XCTAssertFalse(Listing(state).historyMoved(since: before))
        state.topics["c"]?.title = "Renamed"
        XCTAssertFalse(Listing(state).historyMoved(since: before))
        state.topics["a"]?.state = .idle
        XCTAssertTrue(Listing(state).historyMoved(since: before))
        state = self.state()
        state.topics["f"] = Topic(id: "f", title: "New", state: .starting, group: "g1")
        XCTAssertTrue(Listing(state).historyMoved(since: before))
        state = self.state()
        state.topics["e"] = nil
        XCTAssertTrue(Listing(state).historyMoved(since: before))
    }

    /// A sharer who goes out of reach or comes back has it read again, with none of their chats here.
    func testHistoryMovesWithASharersReach() {
        func recipes(_ shared: WirePeerState) -> Listing {
            var state = state()
            state.groups["peer"] = ProjectGroup(id: "peer", name: "recipes", sharedBy: "Ana", sharedState: shared)
            return Listing(state)
        }
        XCTAssertTrue(recipes(.unreachable).historyMoved(since: recipes(.linked)))
        XCTAssertTrue(recipes(.linked).historyMoved(since: recipes(.unreachable)))
        XCTAssertFalse(recipes(.linked).historyMoved(since: recipes(.linked)))
    }

    /// A working agent's tool calls change its chat every few seconds: the
    /// listing holds it as it was, and anything else it shows does not.
    func testAListingHoldsAChatWhoseToolCallsAloneChanged() {
        var state = state()
        let listing = Listing(state)
        let id = state.topics.keys.sorted()[0]
        XCTAssertTrue(listing.holds([id], of: state))
        state.topics[id]?.tools = [ToolCall(name: "Bash", detail: "cargo test")]
        XCTAssertTrue(listing.holds([id], of: state))
        state.topics[id]?.title = "renamed"
        XCTAssertFalse(listing.holds([id], of: state))
        XCTAssertFalse(listing.holds(["gone"], of: state))
    }

    func testAListingsTreesAreEachAsAsked() {
        let state = self.state()
        let listing = Listing(state)
        let all = listing.tree(exited: true)
        XCTAssertEqual(listing.tree(exited: true), all)
        XCTAssertEqual(all, Listing(state).tree(exited: true))
        let title = all.sections.flatMap { $0.topics }.first!.title
        let found = listing.tree(filter: title)
        XCTAssertEqual(found, Listing(state).tree(filter: title))
        XCTAssertNotEqual(found, all)
        XCTAssertEqual(listing.tree(exited: false), Listing(state).tree(exited: false))
        XCTAssertEqual(listing.tree(exited: true), all)
        XCTAssertEqual(Listing(state), listing)
    }

    /// The chat lists show the listing's tree as they showed the state's, with
    /// the same chats in the same order, only without tool calls.
    func testTheListingsTreeIsTheStatesWithoutToolCalls() {
        let state = state()
        let listing = Listing(state)
        func stripped(_ tree: Tree) -> Tree {
            func strip(_ topic: Topic) -> Topic {
                var topic = topic
                topic.tools = []
                return topic
            }
            func stripped(_ row: TreeRow) -> TreeRow {
                TreeRow(topic: strip(row.topic), team: row.team.map(stripped), managedBy: row.managedBy, elsewhere: row.elsewhere, band: row.band)
            }
            return Tree(
                master: tree.master.map(strip),
                sections: tree.sections.map { section in
                    var section = section
                    section.rows = section.rows.map(stripped)
                    return section
                })
        }
        for (filter, exited, starting, project) in [
            ("", true, Set<String>(), String?.none), ("", false, [], nil), ("cart", true, [], nil), ("shop", false, [], nil),
            ("", false, ["d"], nil), ("", true, [], "vendetta"), ("", true, [], "shop"),
        ] {
            XCTAssertEqual(
                listing.tree(filter: filter, exited: exited, starting: starting, project: project),
                stripped(state.tree(filter: filter, exited: exited, starting: starting, project: project)),
                "\(filter) \(exited) \(starting) \(project ?? "-")")
        }
        // Projects go newest created first (Quiet, in vendetta), never by their newest message.
        XCTAssertEqual(listing.tree().sections.map(\.title), ["vendetta", "shop"])
        XCTAssertEqual(listing.projectName(state.topics["c"]!), "shop")
        XCTAssertEqual(listing.displayName("c"), "Cart totals")
        XCTAssertEqual(listing.displayName(nil), "Vendetta")
    }

    /// A reply streaming or a tool call starting leaves the listing as it
    /// was; a new message that reorders the chats, a new state, or a rename changes it.
    func testTheListingChangesOnlyWithWhatTheListsShow() {
        var state = state()
        let listing = Listing(state)
        state.topics["a"]?.tools = [ToolCall(name: "Read"), ToolCall(name: "Bash", detail: "make")]
        var edited = state.messages["a"]![0]
        edited.text = "one, and more"
        state.upsert(edited)
        XCTAssertEqual(Listing(state), listing)
        var renamed = state
        renamed.topics["c"]?.title = "Cart"
        XCTAssertNotEqual(Listing(renamed), listing)
        var stateChanged = state
        stateChanged.topics["c"]?.state = .idle
        XCTAssertNotEqual(Listing(stateChanged), listing)
        state.upsert(Message(id: "5", topic: "c", from: .agent, ts: 400, text: "five"))
        XCTAssertNotEqual(Listing(state), listing)
        // A new message moves no row: the newest created chat stays on top.
        XCTAssertEqual(Listing(state).tree().sections.first?.rows.first?.id, "e")
    }

    /// A manager's folded routine updates leave when it was last active as it was, for the list,
    /// its row and whatever else says it.
    func testRoutineTeamUpdatesLeaveWhenAManagerWasLastActive() {
        let update: JSON = ["origin": ["kind": "worker", "name": "Team update"]]
        func message(_ id: String, _ from: String, _ ts: Double, _ text: String, _ extra: JSON = [:]) -> JSON {
            guard case .object(var object) = extra else { return .null }
            object.merge([
                "id": .string(id), "topic": "a", "from": .string(from), "ts": .number(ts), "kind": "text", "text": .string(text),
                "format": from == "owner" ? "plain" : "markdown",
            ]) { $1 }
            return .object(object)
        }
        var state = engineState(topics: [topic("a", "Lead", "idle", group: "g1", manager: true)], groups: [["id": "g1", "name": "vendetta"]])
        func says(_ ms: Int64, _ note: String) {
            XCTAssertEqual(state.activity(state.topics["a"]!), ms, note)
            XCTAssertEqual(ChatSummary(state, topic: "a").active, ms, note)
            XCTAssertEqual(Listing(state).lastActive(state.topics["a"]!), ms, note)
        }
        var seq = 100.0
        func arrive(_ message: JSON) {
            seq += 1
            _ = state.apply(["type": "message", "seq": .number(seq), "message": message])
        }
        arrive(message("1", "agent", 1000, "The changelog is drafted."))
        says(1000, "its own words")
        arrive(message("2", "owner", 5000, "Vendetta team update", update))
        arrive(message("3", "agent", 6000, "Nothing to relay.", ["quiet": true, "routine": true]))
        XCTAssertEqual(state.messages["a"]?.count, 3)
        says(1000, "a folded update")
        arrive(message("4", "agent", 9000, "The draft needs you."))
        says(9000, "a flagged reply")
    }

    func testAChatsSummaryIsWhatItsRowAndBarsShow() {
        var state = state()
        var summary = ChatSummary(state, topic: "c")
        XCTAssertEqual(summary.topic, state.topics["c"])
        XCTAssertEqual(summary.latest?.id, "3")
        XCTAssertEqual(summary.unread, state.unread("c"))
        XCTAssertEqual(summary.unread, 1)
        XCTAssertFalse(summary.queued)
        state.markRead("c", upto: 3)
        summary = ChatSummary(state, topic: "c")
        XCTAssertEqual(summary.unread, 0)
        state.droppedQueues["c"] = [MessageQueue.Item(id: "q", text: "later")]
        summary = ChatSummary(state, topic: "c")
        XCTAssertTrue(summary.queued)
        XCTAssertEqual(summary.dropped?.count, 1)
        let root = ChatSummary(state, topic: nil)
        XCTAssertNil(root.topic)
        XCTAssertNil(root.latest)
        XCTAssertFalse(root.queued)
        let gone = ChatSummary(state, topic: "zz")
        XCTAssertNil(gone.topic)
        XCTAssertEqual(gone.unread, 0)
    }
}

final class FoldedTeamTests: XCTestCase {
    func team(_ states: [AgentState]) -> TreeRow {
        TreeRow(
            topic: Topic(id: "lead", title: "Lead", state: .idle, manager: true),
            members: states.enumerated().map { Topic(id: "m\($0.offset)", title: "Member", state: $0.element, managers: ["lead"]) })
    }

    /// Teams start unfolded; folding is kept per manager, one per line.
    func testFoldedTeamsAreKeptPerManager() {
        var folds = FoldedTeams()
        XCTAssertFalse(folds.contains("lead"))
        folds.toggle("lead")
        folds.toggle("other")
        XCTAssertEqual(FoldedTeams(folds.raw), folds)
        XCTAssertEqual(folds.raw, "lead\nother")
        folds.toggle("lead")
        XCTAssertFalse(folds.contains("lead"))
        XCTAssertTrue(FoldedTeams(folds.raw).contains("other"))
        XCTAssertEqual(FoldedTeams("").managers, [])
        // A search opens them all, and a dragged manager's folds until the drop.
        XCTAssertEqual(folds.shown(searching: "fix", dragged: "x"), FoldedTeams())
        XCTAssertEqual(folds.shown(searching: " "), folds)
        XCTAssertEqual(FoldedTeams("a").shown(dragged: "x"), FoldedTeams("a\nx"))
    }

    /// A folded team shows no members and says what it hides.
    func testAFoldedTeamHidesItsMembers() {
        let row = team([.running, .idle])
        var folded = FoldedTeams()
        XCTAssertEqual(row.lines(folded: folded).map(\.id), ["lead", "lead/m0", "lead/m1"])
        folded.toggle("lead")
        XCTAssertEqual(row.lines(folded: folded).map(\.id), ["lead"])
        XCTAssertEqual(words(row, folded: false).summary, "2 members")
        XCTAssertEqual(words(row, folded: true).summary, "2 members hidden")
    }

    /// Lead > (Sub > Deep, Solo): each line knows its depth; folding a
    /// sub-manager hides its team alone, folding the top hides everyone, and
    /// what it hides counts everyone beneath.
    func testFoldingAManagerHidesItsWholeSubtree() {
        let deep = TreeRow(topic: Topic(id: "deep", title: "Deep", state: .question, managers: ["sub"]))
        let sub = TreeRow(topic: Topic(id: "sub", title: "Sub", state: .idle, manager: true, managers: ["lead"]), team: [deep])
        let solo = TreeRow(topic: Topic(id: "solo", title: "Solo", state: .running, managers: ["lead"]))
        let lead = TreeRow(topic: Topic(id: "lead", title: "Lead", state: .idle, manager: true), team: [sub, solo])
        var folded = FoldedTeams()
        let lines = lead.lines(folded: folded)
        XCTAssertEqual(lines.map(\.id), ["lead", "lead/sub", "lead/sub/deep", "lead/solo"])
        XCTAssertEqual(lines.map(\.depth), [0, 1, 2, 1])
        folded.toggle("sub")
        XCTAssertEqual(lead.lines(folded: folded).map(\.id), ["lead", "lead/sub", "lead/solo"])
        XCTAssertEqual(words(sub, folded: true).summary, "1 member hidden, 1 needs you")
        folded.toggle("lead")
        XCTAssertEqual(lead.lines(folded: folded).map(\.id), ["lead"])
        XCTAssertEqual(words(lead, folded: true).summary, "3 members hidden, 1 needs you")
        // A project's search keeps a deep match with the managers above it.
        let section = TreeSection(id: "p", title: "p", rows: [lead]).matching("deep")
        XCTAssertEqual(section.topics.map(\.id), ["lead", "sub", "deep"])
        // Its strips are worded for what it shows.
        XCTAssertEqual(section.teams["lead"]?(folded: true).summary, "2 members hidden, 1 needs you")
        XCTAssertEqual(section.teams["sub"]?(folded: false).summary, "1 member")
    }

    /// A hidden member waiting on the owner surfaces on its manager, the
    /// most urgent first.
    func testAFoldedTeamSurfacesMembersThatNeedTheOwner() {
        let words = words(team([.question, .approval, .exited]), folded: true)
        XCTAssertEqual(words.summary, "3 members hidden, 2 need you")
        XCTAssertEqual(words.counts.map(\.state), [.approval, .question, .exited])
    }


    /// A team's strip as its section words it, in one crossing.
    private func words(_ row: TreeRow, folded: Bool) -> TeamFoldWords {
        TeamFoldWords.of([[row]])[0][row.id]!(folded: folded)
    }
}
