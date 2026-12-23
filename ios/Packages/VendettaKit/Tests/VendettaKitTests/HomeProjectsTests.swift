import XCTest

@testable import VendettaKit

/// Home lists the server's sections, with each group's sandbox status.
final class HomeProjectsTests: XCTestCase {
    let chats = Kit.constants.chats

    /// A sandbox project with agents keeps its sandbox's label, its group's live state first.
    func testAProjectWithAgentsKeepsItsSandboxLabel() {
        let groups = ["g-shop": ProjectGroup(id: "g-shop", name: "shop", sandbox: WireAgentSandbox(name: "shop", state: .stopped, host: nil, reason: nil))]
        let home = Tree(master: nil, sections: [TreeSection(id: "g-shop", title: "shop", rows: []), TreeSection(id: "g-dot", title: "dot", rows: [])])
            .withStatuses(groups: groups)
        XCTAssertEqual(home.sections.map(\.sandbox?.state), [.stopped, nil])
    }

    /// Home with only an empty Chats still says nothing is there yet.
    func testOnlyAnEmptyChatsListsNothing() {
        XCTAssertTrue(Tree(master: nil, sections: [TreeSection(id: "chats", title: chats, rows: [])]).listsNothing)
        let busy = Tree(master: nil, sections: [TreeSection(id: "chats", title: chats, topics: [Topic(id: "t", title: "T", state: .idle)])])
        XCTAssertFalse(busy.listsNothing)
    }

    /// Hiding exited agents keeps every section where the server put it, a
    /// project whose chats all exited as its header alone; a search keeps the
    /// order, finding a chat by title or its project's name, and an empty
    /// project by its name.
    func testHidingAndSearchKeepEverySectionInPlace() {
        var state = ChatState()
        state.groups = [
            "g-v": ProjectGroup(id: "g-v", name: "vendetta"), "g-shop": ProjectGroup(id: "g-shop", name: "shop"),
            "g-pin": ProjectGroup(id: "g-pin", name: "pinned"),
        ]
        state.topics = [
            "v1": Topic(id: "v1", title: "Old work", state: .exited, group: "g-v", createdMs: 90),
            "v2": Topic(id: "v2", title: "Older", state: .exited, group: "g-v", createdMs: 80),
            "s1": Topic(id: "s1", title: "Cart", state: .idle, group: "g-shop", createdMs: 50),
            "p1": Topic(id: "p1", title: "Pinned one", state: .running, group: "g-pin", createdMs: 10),
        ]
        state.list = .written([
            ("chats", chats, []), ("g-pin", "pinned", ["p1"]), ("g-v", "vendetta", ["v2", "v1"]), ("g-shop", "shop", ["s1"]),
            ("project:notes", "notes", []),
        ], bands: ["v1": .exited, "v2": .exited])
        let listing = Listing(state)
        let order = [chats, "pinned", "vendetta", "shop", "notes"]
        XCTAssertEqual(listing.tree(exited: false).sections.map(\.title), order)
        XCTAssertEqual(listing.tree(exited: false).sections.first { $0.title == "vendetta" }?.rows, [])
        XCTAssertEqual(listing.tree(exited: true).sections.first { $0.title == "vendetta" }?.topics.map(\.id), ["v2", "v1"])
        XCTAssertEqual(listing.tree(filter: "o", exited: true).sections.map(\.title), ["pinned", "vendetta", "shop", "notes"])
        XCTAssertEqual(listing.tree(filter: "ve", exited: false).sections.map(\.title), ["vendetta"])
    }
}
