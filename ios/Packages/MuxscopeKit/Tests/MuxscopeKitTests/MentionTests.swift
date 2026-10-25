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

    func testInsertingAndExpandingReferences() {
        let agent = Mention.agent(
            topic: "t1", name: "Refactor", project: "xdealer", provider: "claude",
            conversationKey: "muxscope:conversation:v1/6:claude/3:abc")
        let task = Mention.task(PersonalTask(id: "task_1", hash: "h", title: "Check leads", projectIds: ["xdealer"]))
        XCTAssertEqual(agent.detail, "xdealer · Claude")
        XCTAssertTrue(agent.matches("REF"))
        XCTAssertTrue(task.matches("xdealer"))
        var text = agent.inserted(into: "ask @ref")
        XCTAssertEqual(text, "ask @Refactor ")
        text = task.inserted(into: text + "about @che")
        XCTAssertEqual(text, "ask @Refactor about @Check leads ")
        XCTAssertEqual(
            Mention.expand(text, mentions: [agent, task, agent]),
            text + "\n\nMuxscope references:\n"
                + "- @Refactor: Muxscope agent in project xdealer (claude), conversation_key muxscope:conversation:v1/6:claude/3:abc\n"
                + "- @Check leads: personal hub task task_1 in project xdealer")
        XCTAssertEqual(Mention.expand("ask nobody", mentions: [agent]), "ask nobody", "a removed mention adds nothing")
    }
}
