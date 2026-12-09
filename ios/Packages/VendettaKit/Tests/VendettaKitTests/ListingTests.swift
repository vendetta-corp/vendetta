import XCTest

@testable import VendettaKit

final class ListingTests: XCTestCase {
    /// A state with teams, an exited chat, a master, and chats whose order
    /// depends on their newest message.
    func state() -> ChatState {
        var state = ChatState()
        state.groups = ["g1": ProjectGroup(id: "g1", name: "vendetta"), "g2": ProjectGroup(id: "g2", name: "shop")]
        state.topics = [
            "m": Topic(id: "m", title: "Master", state: .idle, group: "g1", master: true),
            "a": Topic(id: "a", title: "Lead", state: .running, group: "g1", manager: true, tools: [ToolCall(name: "Bash")]),
            "b": Topic(id: "b", title: "Member", state: .idle, group: "g2", managers: ["a"]),
            "c": Topic(id: "c", title: "Cart totals", state: .question, group: "g2"),
            "d": Topic(id: "d", title: "Old", state: .exited, group: "g2", createdMs: 5),
            "e": Topic(id: "e", title: "Quiet", state: .idle, group: "g1", createdMs: 9),
        ]
        state.upsert(contentsOf: [
            Message(id: "1", topic: "a", from: .agent, ts: 100, text: "one"),
            Message(id: "2", topic: "b", from: .agent, ts: 300, text: "two"),
            Message(id: "3", topic: "c", from: .agent, ts: 200, text: "three"),
            Message(id: "4", topic: "m", from: .agent, ts: 50, text: "four"),
        ])
        return state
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
                TreeRow(topic: strip(row.topic), team: row.team.map(stripped), managedBy: row.managedBy, elsewhere: row.elsewhere)
            }
            return Tree(
                master: tree.master.map(strip),
                sections: tree.sections.map { section in
                    TreeSection(
                        id: section.id, title: section.title,
                        rows: section.rows.map(stripped))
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
        // Member runs in shop under Lead in vendetta: it heads shop too, whose newest chat it is.
        XCTAssertEqual(listing.tree().sections.map(\.title), ["shop", "vendetta"])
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
        XCTAssertEqual(Listing(state).tree().sections.first?.rows.first?.id, "c")
    }

    func testAChatsSummaryIsWhatItsRowAndBarsShow() {
        var state = state()
        var summary = ChatSummary(state, topic: "c")
        XCTAssertEqual(summary.topic, state.topics["c"])
        XCTAssertEqual(summary.latest?.id, "3")
        XCTAssertEqual(summary.unread, state.unread("c"))
        XCTAssertEqual(summary.unread, 1)
        XCTAssertFalse(summary.queued)
        // Set beside the engine, as this state's chats are.
        state.topics["c"]?.read = 3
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
    }

    /// A folded team shows no members and says what it hides; searching
    /// shows every matching member whatever the fold.
    func testAFoldedTeamHidesItsMembersExceptWhileSearching() {
        let row = team([.running, .idle])
        var folded = FoldedTeams()
        XCTAssertEqual(row.lines(folded: folded, searching: false).map(\.id), ["lead", "lead/m0", "lead/m1"])
        folded.toggle("lead")
        XCTAssertEqual(row.lines(folded: folded, searching: false).map(\.id), ["lead"])
        XCTAssertEqual(row.lines(folded: folded, searching: true).map(\.id), ["lead", "lead/m0", "lead/m1"])
        XCTAssertNil(row.hidden(folded: false, searching: false))
        XCTAssertNil(row.hidden(folded: true, searching: true))
        XCTAssertEqual(row.hidden(folded: true, searching: false), HiddenTeam(count: 2, waiting: 0, attention: nil))
        XCTAssertNil(TreeRow(topic: Topic(id: "lead", title: "Lead", manager: true)).hidden(folded: true, searching: false))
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
        let lines = lead.lines(folded: folded, searching: false)
        XCTAssertEqual(lines.map(\.id), ["lead", "lead/sub", "lead/sub/deep", "lead/solo"])
        XCTAssertEqual(lines.map(\.depth), [0, 1, 2, 1])
        folded.toggle("sub")
        XCTAssertEqual(lead.lines(folded: folded, searching: false).map(\.id), ["lead", "lead/sub", "lead/solo"])
        XCTAssertEqual(sub.hidden(folded: true, searching: false), HiddenTeam(count: 1, waiting: 1, attention: .question))
        folded.toggle("lead")
        XCTAssertEqual(lead.lines(folded: folded, searching: false).map(\.id), ["lead"])
        XCTAssertEqual(lead.hidden(folded: true, searching: false), HiddenTeam(count: 3, waiting: 1, attention: .question))
        XCTAssertEqual(lead.lines(folded: folded, searching: true).map(\.depth), [0, 1, 2, 1])
        // A project's search keeps a deep match with the managers above it.
        let section = TreeSection(id: "p", title: "p", rows: [lead]).matching("deep")
        XCTAssertEqual(section.topics.map(\.id), ["lead", "sub", "deep"])
    }

    /// A hidden member waiting on the owner surfaces on its manager, the
    /// most urgent first.
    func testAFoldedTeamSurfacesMembersThatNeedTheOwner() {
        XCTAssertEqual(
            team([.idle, .question, .running]).hidden(folded: true, searching: false),
            HiddenTeam(count: 3, waiting: 1, attention: .question))
        XCTAssertEqual(
            team([.question, .approval, .exited]).hidden(folded: true, searching: false),
            HiddenTeam(count: 3, waiting: 2, attention: .approval))
    }

}
