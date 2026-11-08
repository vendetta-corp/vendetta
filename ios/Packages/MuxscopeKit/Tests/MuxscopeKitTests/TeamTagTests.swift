import XCTest

@testable import MuxscopeKit

final class TeamTagTests: XCTestCase {
    let groups = ["g1": ProjectGroup(id: "g1", name: "muxscope"), "g2": ProjectGroup(id: "g2", name: "shop")]
    let topics: [String: Topic] = [
        "m": Topic(id: "m", title: "Master", state: .idle, group: "g1", master: true),
        "lead": Topic(id: "lead", title: "Review team agents", state: .running, group: "g1", manager: true),
        "near": Topic(id: "near", title: "Near", state: .idle, group: "g1", managedBy: "lead"),
        "far": Topic(id: "far", title: "Far", state: .idle, group: "g2", managedBy: "lead"),
        "lost": Topic(id: "lost", title: "Lost", state: .idle, group: "g2", managedBy: "gone"),
        "solo": Topic(id: "solo", title: "Solo", state: .idle, group: "g2"),
    ]

    /// A manager carries its tag everywhere, a team header with its members
    /// beneath included; the Master and an agent outside every team carry none.
    func testManagersAlwaysCarryTheirTag() {
        XCTAssertEqual(TeamTag.of(topics["lead"]!, in: topics), .manager)
        XCTAssertEqual(TeamTag.of(topics["lead"]!, in: topics, nested: true), .manager)
        XCTAssertNil(TeamTag.of(topics["m"]!, in: topics))
        XCTAssertNil(TeamTag.of(topics["solo"]!, in: topics))
        XCTAssertEqual(TeamTag.manager.text, "Manager")
        XCTAssertEqual(TeamTag.manager.spoken, "Manager")
    }

    /// A member names its manager except beneath it, and never a manager the
    /// app does not know.
    func testMembersNameTheirManagerUnlessBeneathIt() {
        XCTAssertEqual(TeamTag.of(topics["near"]!, in: topics), .member("Review team agents"))
        XCTAssertNil(TeamTag.of(topics["near"]!, in: topics, nested: true))
        XCTAssertNil(TeamTag.of(topics["lost"]!, in: topics))
        XCTAssertEqual(TeamTag.of(id: "far", in: topics), .member("Review team agents"))
        XCTAssertNil(TeamTag.of(id: nil, in: topics))
        XCTAssertEqual(TeamTag.member("Lead").text, "↳ Lead")
        XCTAssertEqual(TeamTag.member("Lead").spoken, "Managed by Lead")
    }

    /// A manager in another's team carries both tags away from its manager,
    /// and only `Manager` beneath it.
    func testASubManagerCarriesBothTags() {
        var topics = topics
        topics["near"]?.manager = true
        XCTAssertEqual(TeamTag.tags(of: topics["near"]!, in: topics), [.manager, .member("Review team agents")])
        XCTAssertEqual(TeamTag.tags(of: topics["near"]!, in: topics, nested: true), [.manager])
        XCTAssertEqual(TeamTag.of(topics["near"]!, in: topics), .manager)
        XCTAssertEqual(TeamTag.tags(of: topics["m"]!, in: topics), [])
    }

    /// The tag shows the manager's current name: a rename shows at once.
    func testTheTagFollowsTheManagersName() {
        var renamed = topics
        renamed["lead"]?.title = "Shop lead"
        XCTAssertEqual(TeamTag.of(renamed["far"]!, in: renamed), .member("Shop lead"))
    }

    /// Long names shorten to 24 characters, the last an ellipsis; VoiceOver
    /// reads them whole.
    func testLongManagerNamesShorten() {
        let long = "Review team agents and await requests"
        XCTAssertEqual(TeamTag.shortened(long), "Review team agents and…")
        XCTAssertLessThanOrEqual(TeamTag.shortened(long).count, TeamTag.limit)
        XCTAssertEqual(TeamTag.shortened("Exactly twenty-four char"), "Exactly twenty-four char")
        XCTAssertEqual(TeamTag.member(long).spoken, "Managed by \(long)")
        XCTAssertTrue(TeamTag.member(long).text.hasSuffix("…"))
    }

    /// The chat list draws members beneath their manager untagged; one shown
    /// at the top of a project because its manager is in another carries the
    /// manager's name.
    func testTheListTagsOnlyMembersAwayFromTheirManager() {
        func tags(_ tree: Tree) -> [String: TeamTag] {
            var tags: [String: TeamTag] = [:]
            for row in tree.sections.flatMap(\.rows) {
                tags[row.topic.id] = TeamTag.of(row.topic, in: topics)
                for member in row.members { tags[member.id] = TeamTag.of(member, in: topics, nested: true) }
            }
            return tags
        }
        let all = Tree(topics: topics, groups: groups, activity: { _ in 0 }, filter: "", exited: true, starting: [], project: nil)
        XCTAssertEqual(tags(all), ["lead": .manager])
        // The shop alone: its member's manager runs in muxscope, so it heads its row.
        let shop = Tree(topics: topics, groups: groups, activity: { _ in 0 }, filter: "", exited: true, starting: [], project: "shop")
        XCTAssertEqual(shop.sections.flatMap(\.rows).map(\.topic.id).sorted(), ["far", "lost", "solo"])
        XCTAssertEqual(tags(shop), ["far": .member("Review team agents")])
    }
}
