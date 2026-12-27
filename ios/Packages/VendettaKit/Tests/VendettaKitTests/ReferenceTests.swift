import XCTest

@testable import VendettaKit

final class MuteTests: XCTestCase {
    func state() -> ChatState {
        var state = ChatState()
        _ = state.apply(
            [
                "type": "snapshot", "epoch": "e1", "seq": 5, "device": "d1",
                "groups": [["id": "g1", "name": "vendetta"]],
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

    func testMutedChatsCountNoMessagesUnread() {
        var state = state()
        XCTAssertEqual(state.topics["t1"]?.muted, true)
        XCTAssertEqual(state.topics["lead"]?.muted, false)
        XCTAssertEqual(state.unread("t1"), 0, "a muted chat counts only an approval, alert or timer")
        XCTAssertEqual(state.totalUnread, 1)
        // Unmuted, its unread counts again.
        _ = state.apply(["type": "topic", "seq": 6, "topic": topic("t1", "tests", "running", group: "g1", managers: ["lead"])])
        XCTAssertEqual(state.topics["t1"]?.muted, false)
        XCTAssertEqual(state.totalUnread, 3)
    }

    func testMuteIsKeptAcrossSaving() throws {
        let held = state()
        XCTAssertEqual(held.topics["t1"]?.muted, true)
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(held))
        XCTAssertEqual(saved.topics["t1"]?.muted, true)
    }

    func testAChatsMenuMutesOrUnmutesIt() {
        let state = state()
        XCTAssertTrue(ChatAction.menu(for: state.topics["t1"]!, interrupt: false).joined().contains(.unmute))
        XCTAssertFalse(ChatAction.menu(for: state.topics["t1"]!, interrupt: false).joined().contains(.mute))
        XCTAssertTrue(ChatAction.menu(for: state.topics["lead"]!, interrupt: false).joined().contains(.mute))
        XCTAssertTrue(ChatAction.menu(for: state.topics["tm"]!, interrupt: false).joined().contains(.mute))
    }
}

final class ReferenceTests: XCTestCase {
    let conversation = "0123456789abcdef0123456789abcdef"
    let otherConversation = "fedcba9876543210fedcba9876543210"

    func testLinksNameAChatOrOneReply() {
        XCTAssertEqual(Reference(link: "vendetta://conversation/\(conversation)"), Reference.named(hash: conversation))
        let reply = Reference(link: "vendetta://conversation/\(conversation.uppercased())/reply/00FF00FF00FF00FF")
        XCTAssertEqual(reply?.hash, conversation)
        XCTAssertEqual(reply?.anchor, "00ff00ff00ff00ff")
        XCTAssertEqual(reply?.link, "vendetta://conversation/\(conversation)/reply/00ff00ff00ff00ff")
        // Read by link, as Progress items draw them: the same reference, and none for another link, each time.
        for _ in 0..<2 {
            XCTAssertEqual(Reference.of(link: "vendetta://conversation/\(conversation)"), Reference.named(hash: conversation))
            XCTAssertNil(Reference.of(link: "https://example.com"))
        }
        for bad in [
            "vendetta://conversation/abc", "vendetta://topic/\(conversation)", "https://conversation/\(conversation)",
            "vendetta://conversation/\(conversation)/reply", "vendetta://conversation/\(conversation)/reply/xyz",
            "vendetta://conversation/\(conversation)/answer/00ff", "vendetta://conversation/\(conversation)/reply/00ff/more",
        ] {
            XCTAssertNil(Reference(link: bad), bad)
        }
    }

    func testMessagesCarryTheirAnchorAndReferences() {
        let json = wire([
            "id": "1", "topic": "t", "from": "agent", "format": "markdown",
            "text": .string("[Done](vendetta://conversation/\(conversation))"),
            "anchor": "00ff00ff00ff00ff",
            "refs": [["link": .string("vendetta://conversation/\(conversation)"), "topic": "t2"]],
        ])
        let message = Message(json: json)
        XCTAssertEqual(message?.anchor, "00ff00ff00ff00ff")
        // Lists preview a link by its label.
        XCTAssertEqual(preview(json), "Done")
        XCTAssertEqual(message?.refs, [WireRef(link: "vendetta://conversation/\(conversation)", topic: "t2", anchor: nil)])
    }

    func testAReferenceOpensTheChatItsLinksNameAndTheNewestReplyWithItsAnchor() {
        var state = ChatState()
        _ = state.apply(
            [
                "type": "snapshot", "epoch": "e1", "seq": 5, "device": "d1", "groups": [],
                "topics": [topic("a", "a", "idle"), topic("b", "b", "idle"), topic("lead", "lead", "idle")],
                "messages": [
                    wire(["id": "1", "topic": "a", "from": "agent", "ts": 1, "format": "markdown", "text": "old", "anchor": "00000000000000aa"]),
                    wire(["id": "2", "topic": "a", "from": "agent", "ts": 2, "format": "markdown", "text": "new", "anchor": "00000000000000aa"]),
                    wire(["id": "3", "topic": "a", "from": "agent", "ts": 3, "format": "markdown", "text": "other", "anchor": "00000000000000bb"]),
                    wire([
                        "id": "4", "topic": "lead", "from": "agent", "ts": 4, "text": "see",
                        "refs": [["link": .string("vendetta://conversation/\(conversation)/reply/00000000000000aa"), "topic": "a", "anchor": "00000000000000aa"]],
                    ]),
                ],
                "root_read": "0", "queues": [],
            ])
        let reference = Reference(link: "vendetta://conversation/\(conversation)/reply/00000000000000AA")!
        // The tapped message's own refs first, then any other message's.
        XCTAssertEqual(state.topic(for: reference), "a")
        XCTAssertEqual(
            state.topic(for: reference, linkedFrom: [WireRef(link: "vendetta://conversation/\(conversation)", topic: "b", anchor: nil)]),
            "b")
        // A ref naming a chat the app lacks, or another conversation, names none.
        XCTAssertNil(state.topic(for: Reference.named(hash: otherConversation)!))
        XCTAssertEqual(
            state.topic(for: reference, linkedFrom: [WireRef(link: "vendetta://conversation/\(conversation)", topic: "gone", anchor: nil)]),
            "a")
        XCTAssertEqual(state.reply(anchored: "00000000000000AA", in: "a"), "2", "the newest of several")
        XCTAssertEqual(state.reply(anchored: "00000000000000bb", in: "a"), "3")
        XCTAssertNil(state.reply(anchored: "cc", in: "a"))
        XCTAssertNil(state.reply(anchored: "aa", in: "b"))
    }
}
