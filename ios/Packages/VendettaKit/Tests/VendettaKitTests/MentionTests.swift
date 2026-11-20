import XCTest

@testable import VendettaKit

final class MentionTests: XCTestCase {
    func testInsertingAndListingReferences() {
        KnownHarnesses.current = [WireHarness(id: "claude", name: "Claude", logo: nil, capabilities: [], efforts: [], launchable: true, running: true)]
        defer { KnownHarnesses.current = [] }
        let agent = Mention.agent(topic: "t1", name: "Refactor", project: "xdealer", provider: "claude")
        // An id no harness has is named as itself.
        XCTAssertEqual(Mention.agent(topic: "t2", name: "Port", project: "xdealer", provider: "pi").detail, "xdealer · pi")
        let task = Mention.task(PersonalTask(id: "task_1", hash: "h", title: "Check leads", projectIds: ["xdealer"]))
        XCTAssertEqual(agent.detail, "xdealer · Claude")
        XCTAssertTrue(agent.matches("REF"))
        XCTAssertTrue(task.matches("xdealer"))
        var text = agent.inserted(into: "ask @ref")
        XCTAssertEqual(text, "ask @Refactor ")
        text = task.inserted(into: text + "about @che")
        XCTAssertEqual(text, "ask @Refactor about @Check leads ")
        XCTAssertEqual(
            Mention.references(text, mentions: [agent, task, agent]),
            [["kind": "agent", "id": "t1"], ["kind": "task", "id": "task_1"]])
        XCTAssertEqual(Mention.references("ask nobody", mentions: [agent]), [], "a removed mention adds nothing")
    }
}
