import XCTest

@testable import MuxscopeKit

final class MentionTests: XCTestCase {
    func testTypingFindsOnlyTheWordAtTheEnd() {
        XCTAssertEqual(Mention.typing(in: "@"), "")
        XCTAssertEqual(Mention.typing(in: "ask @ref"), "ref")
        XCTAssertNil(Mention.typing(in: "mail me@host"), "not after a letter")
        XCTAssertNil(Mention.typing(in: "ask @ref now"), "the word is finished")
        XCTAssertNil(Mention.typing(in: "no mention"))
    }

    func testInsertingAndListingReferences() {
        let agent = Mention.agent(topic: "t1", name: "Refactor", project: "xdealer", provider: "claude")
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
