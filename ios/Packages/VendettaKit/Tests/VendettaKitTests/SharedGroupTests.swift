import XCTest

@testable import VendettaKit

/// A project another person shares follows whether their Vendetta answers, as its group says,
/// whether or not any chat ran there yet.
final class SharedGroupTests: XCTestCase {
    private func group(_ text: String) throws -> ProjectGroup {
        ProjectGroup(wire: try JSONDecoder().decode(WireGroup.self, from: Data(text.utf8)))
    }

    /// Shared before any chat: + starts an agent at the sharer's while they answer, and the mark says so.
    func testAReceivedProjectStartsAgentsWhileItsSharerAnswers() throws {
        let linked = try group(#"{"id":"g1","name":"atlas","shared_by":"Georgi","shared_state":"linked"}"#)
        XCTAssertTrue(linked.startsAgents)
        XCTAssertEqual(linked.shared, WireSharedFrom(by: "Georgi", state: .linked))
        let away = try group(#"{"id":"g1","name":"atlas","shared_by":"Georgi","shared_state":"unreachable"}"#)
        XCTAssertFalse(away.startsAgents)
        XCTAssertEqual(away.shared?.state, .unreachable)
    }

    /// One's own project always starts agents and carries no mark; a shared one whose state is unknown takes none.
    func testOwnProjectsAlwaysStartAndAnUnknownShareNever() throws {
        let own = try group(#"{"id":"g2","name":"vendetta"}"#)
        XCTAssertTrue(own.startsAgents)
        XCTAssertNil(own.shared)
        let unknown = ProjectGroup(id: "g3", name: "trip", sharedBy: "Boris")
        XCTAssertFalse(unknown.startsAgents)
        XCTAssertEqual(unknown.shared?.state, .unreachable)
    }

    /// One's own project and another person's of the same name are two sections, each found by its own title.
    func testAProjectAndASharedOneOfItsNameAreApart() {
        let topics = [
            "a": Topic(id: "a", title: "Oven", state: .idle, group: "own"), "b": Topic(id: "b", title: "Bread", state: .idle, group: "peer"),
        ]
        let groups = [
            "own": ProjectGroup(id: "own", name: "recipes"),
            "peer": ProjectGroup(id: "peer", name: "recipes", sharedBy: "Ana", sharedState: .linked),
        ]
        let list = KitChatList.written([("own", "recipes", ["a"]), ("peer", "recipes", ["b"])])
        func tree(_ project: String?) -> Tree {
            Tree(list: list, topics: topics, groups: groups, filter: "", exited: true, starting: [], project: project)
        }
        XCTAssertEqual(tree(nil).sections.map(\.title), ["recipes", "recipes · Ana"])
        XCTAssertEqual(tree(nil).sections.map(\.name), ["recipes", "recipes"])
        XCTAssertEqual(tree("recipes").sections.flatMap(\.topics).map(\.id), ["a"])
        XCTAssertEqual(tree("recipes · Ana").sections.flatMap(\.topics).map(\.id), ["b"])
    }
}
