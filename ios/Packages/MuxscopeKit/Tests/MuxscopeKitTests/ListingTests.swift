import XCTest

@testable import MuxscopeKit

final class ListingTests: XCTestCase {
    /// A state with teams, an exited chat, a master, and chats whose order
    /// depends on their newest message.
    func state() -> ChatState {
        var state = ChatState()
        state.groups = ["g1": ProjectGroup(id: "g1", name: "muxscope"), "g2": ProjectGroup(id: "g2", name: "shop")]
        state.topics = [
            "m": Topic(id: "m", title: "Master", state: .idle, group: "g1", master: true),
            "a": Topic(id: "a", title: "Lead", state: .running, group: "g1", manager: true, tools: [ToolCall(name: "Bash")]),
            "b": Topic(id: "b", title: "Member", state: .idle, group: "g2", managedBy: "a"),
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
            return Tree(
                master: tree.master.map(strip),
                sections: tree.sections.map { section in
                    TreeSection(
                        id: section.id, title: section.title,
                        rows: section.rows.map { TreeRow(topic: strip($0.topic), members: $0.members.map(strip)) })
                })
        }
        for (filter, exited, starting, project) in [
            ("", true, Set<String>(), String?.none), ("", false, [], nil), ("cart", true, [], nil), ("shop", false, [], nil),
            ("", false, ["d"], nil), ("", true, [], "muxscope"), ("", true, [], "shop"),
        ] {
            XCTAssertEqual(
                listing.tree(filter: filter, exited: exited, starting: starting, project: project),
                stripped(state.tree(filter: filter, exited: exited, starting: starting, project: project)),
                "\(filter) \(exited) \(starting) \(project ?? "-")")
        }
        XCTAssertEqual(listing.tree().sections.map(\.title), ["muxscope", "shop"])
        XCTAssertEqual(listing.projectName(state.topics["c"]!), "shop")
        XCTAssertEqual(listing.displayName("c"), "Cart totals")
        XCTAssertEqual(listing.displayName(nil), "Muxscope")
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
