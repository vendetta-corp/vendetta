import XCTest

@testable import MuxscopeKit

final class MuteTests: XCTestCase {
    func state() -> ChatState {
        var state = ChatState()
        _ = state.apply(
            [
                "type": "snapshot", "epoch": "e1", "seq": 5, "device": "d1",
                "groups": [["id": "g1", "name": "muxscope"]],
                "topics": [
                    topic("lead", "lead", "idle", group: "g1", manager: true),
                    topic("t1", "tests", "running", group: "g1", managers: ["lead"], muted: true),
                    topic("tm", "Master", "idle", group: "g9", master: true),
                ],
                "messages": [
                    wire(["id": "100", "topic": "t1", "from": "agent", "ts": 1000, "text": "one"]),
                    wire(["id": "101", "topic": "t1", "from": "agent", "ts": 1001, "text": "two"]),
                    wire(["id": "200", "topic": "lead", "from": "agent", "ts": 2000, "text": "three"]),
                ],
                "root_read": "0", "queues": [],
            ])
        return state
    }

    func testMutedChatsCountUnreadInTheListButNotTowardTheBadge() {
        var state = state()
        XCTAssertEqual(state.topics["t1"]?.muted, true)
        XCTAssertEqual(state.topics["lead"]?.muted, false)
        XCTAssertEqual(state.unread("t1"), 2)
        XCTAssertEqual(state.totalUnread, 1)
        // Unmuted, its unread counts again.
        _ = state.apply(["type": "topic", "seq": 6, "topic": topic("t1", "tests", "running", group: "g1", managers: ["lead"])])
        XCTAssertEqual(state.topics["t1"]?.muted, false)
        XCTAssertEqual(state.totalUnread, 3)
    }

    func testMuteIsKeptAcrossSavingAndAChatSavedWithoutItIsNotMuted() throws {
        let topic = state().topics["t1"]!
        let saved = try JSONDecoder().decode(Topic.self, from: JSONEncoder().encode(topic))
        XCTAssertTrue(saved.muted)
        let old = try JSONDecoder().decode(
            Topic.self, from: Data(#"{"id":"x","title":"x","state":"idle","master":false,"read":0,"createdMs":0}"#.utf8))
        XCTAssertFalse(old.muted)
    }

    func testAChatsMenuMutesOrUnmutesIt() {
        let state = state()
        XCTAssertTrue(ChatAction.menu(for: state.topics["t1"]!, interrupt: false, pinned: false).joined().contains(.unmute))
        XCTAssertFalse(ChatAction.menu(for: state.topics["t1"]!, interrupt: false, pinned: false).joined().contains(.mute))
        XCTAssertTrue(ChatAction.menu(for: state.topics["lead"]!, interrupt: false, pinned: false).joined().contains(.mute))
        XCTAssertTrue(ChatAction.menu(for: state.topics["tm"]!, interrupt: false, pinned: false).joined().contains(.mute))
    }
}

final class ReferenceTests: XCTestCase {
    let conversation = "0123456789abcdef0123456789abcdef"
    let otherConversation = "fedcba9876543210fedcba9876543210"

    func testLinksNameAChatOrOneReply() {
        XCTAssertEqual(Reference(link: "muxscope://conversation/\(conversation)"), Reference(hash: conversation))
        let reply = Reference(link: "muxscope://conversation/\(conversation.uppercased())/reply/00FF00FF00FF00FF")
        XCTAssertEqual(reply?.hash, conversation)
        XCTAssertEqual(reply?.anchor, "00ff00ff00ff00ff")
        XCTAssertEqual(reply?.link, "muxscope://conversation/\(conversation)/reply/00ff00ff00ff00ff")
        for bad in [
            "muxscope://conversation/abc", "muxscope://topic/\(conversation)", "https://conversation/\(conversation)",
            "muxscope://conversation/\(conversation)/reply", "muxscope://conversation/\(conversation)/reply/xyz",
            "muxscope://conversation/\(conversation)/answer/00ff", "muxscope://conversation/\(conversation)/reply/00ff/more",
        ] {
            XCTAssertNil(Reference(link: bad), bad)
        }
    }

    func testMessagesCarryTheirAnchorAndReferences() {
        let message = Message(
            json: wire([
                "id": "1", "topic": "t", "from": "agent", "format": "markdown",
                "text": .string("[Done](muxscope://conversation/\(conversation))"),
                "anchor": "00ff00ff00ff00ff",
                "refs": [["link": .string("muxscope://conversation/\(conversation)"), "topic": "t2"]],
            ]))
        XCTAssertEqual(message?.anchor, "00ff00ff00ff00ff")
        // Lists preview a link by its label.
        XCTAssertEqual(message?.preview, "Done")
        XCTAssertEqual(SearchHit(topic: "t", message: message!).snippet(""), "Done")
        XCTAssertEqual(message?.refs, [WireRef(link: "muxscope://conversation/\(conversation)", topic: "t2", anchor: nil)])
    }

    func testAReferenceOpensTheChatItsLinksNameAndTheNewestReplyWithItsAnchor() {
        var state = ChatState()
        _ = state.apply(
            [
                "type": "snapshot", "epoch": "e1", "seq": 5, "device": "d1", "groups": [],
                "topics": [topic("a", "a", "idle"), topic("b", "b", "idle"), topic("lead", "lead", "idle")],
                "messages": [
                    wire(["id": "1", "topic": "a", "from": "agent", "ts": 1, "format": "markdown", "text": "old", "anchor": "aa"]),
                    wire(["id": "2", "topic": "a", "from": "agent", "ts": 2, "format": "markdown", "text": "new", "anchor": "aa"]),
                    wire(["id": "3", "topic": "a", "from": "agent", "ts": 3, "format": "markdown", "text": "other", "anchor": "bb"]),
                    wire([
                        "id": "4", "topic": "lead", "from": "agent", "ts": 4, "text": "see",
                        "refs": [["link": .string("muxscope://conversation/\(conversation)/reply/aa"), "topic": "a", "anchor": "aa"]],
                    ]),
                ],
                "root_read": "0", "queues": [],
            ])
        let reference = Reference(link: "muxscope://conversation/\(conversation)/reply/AA")!
        // The tapped message's own refs first, then any other message's.
        XCTAssertEqual(state.topic(for: reference), "a")
        XCTAssertEqual(
            state.topic(for: reference, linkedFrom: [WireRef(link: "muxscope://conversation/\(conversation)", topic: "b", anchor: nil)]),
            "b")
        // A ref naming a chat the app lacks, or another conversation, names none.
        XCTAssertNil(state.topic(for: Reference(hash: otherConversation)!))
        XCTAssertEqual(
            state.topic(for: reference, linkedFrom: [WireRef(link: "muxscope://conversation/\(conversation)", topic: "gone", anchor: nil)]),
            "a")
        XCTAssertEqual(state.reply(anchored: "AA", in: "a")?.id, "2", "the newest of several")
        XCTAssertEqual(state.reply(anchored: "bb", in: "a")?.id, "3")
        XCTAssertNil(state.reply(anchored: "cc", in: "a"))
        XCTAssertNil(state.reply(anchored: "aa", in: "b"))
    }
}
