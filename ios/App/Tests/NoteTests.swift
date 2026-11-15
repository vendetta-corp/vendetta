import MuxscopeKit
import SwiftUI
import XCTest

@testable import Muxscope

/// Notes between the people of a shared chat against the mock's sharing world:
/// @ lists the chat's people first, a draft naming one is a note with the
/// warning, it goes as `notes add` and never as a prompt, and it shows as a note.
extension AppModelTests {
    func sharedModel() async throws -> AppModel {
        MockSharing.testing = true
        MockSharing.shared.world()
        MockSharing.notesSent = []
        addTeardownBlock { @MainActor in
            MockSharing.testing = false
            MockSharing.shared.world()
            MockSharing.notesSent = []
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced && model.state.topics["t-grocery"] != nil }
        return model
    }

    func testAtInASharedChatListsItsPeopleFirst() async throws {
        let model = try await sharedModel()
        XCTAssertTrue(model.isSharedChat("t-grocery"), "this person shares groceries with Ana")
        XCTAssertTrue(model.isSharedChat("ts1"), "Ana shares recipes")
        XCTAssertFalse(model.isSharedChat("t-running"))
        XCTAssertTrue(model.mentionChoices(topic: "t-grocery", term: "").allSatisfy { $0.kind != .person }, "none until asked")
        await model.refreshChatPeople("t-grocery")
        let choices = model.mentionChoices(topic: "t-grocery", term: "")
        XCTAssertEqual(choices.first?.kind, .person)
        XCTAssertEqual(choices.first?.name, "Ana")
        XCTAssertEqual(choices.first?.id, "ana")
        XCTAssertEqual(choices.dropFirst().first?.kind, .agent, "then what @ lists elsewhere")
        XCTAssertEqual(choices.filter { $0.kind == .person }.count, 1)
        await model.refreshChatPeople("ts1")
        XCTAssertEqual(model.mentionChoices(topic: "ts1", term: "").prefix(2).map(\.name), ["Ana", "Mira"])
        XCTAssertEqual(model.mentionChoices(topic: "ts1", term: "mi").first?.name, "Mira")
        // A chat no one else sees asks nothing and lists no one.
        await model.refreshChatPeople("t-running")
        XCTAssertNil(model.chatPeople["t-running"])
        XCTAssertTrue(model.mentionChoices(topic: "t-running", term: "").allSatisfy { $0.kind != .person })
    }

    func testADraftNamingAPersonIsANoteAndSaysOnlyPeopleSeeIt() async throws {
        let model = try await sharedModel()
        await model.refreshChatPeople("t-grocery")
        let note = try XCTUnwrap(model.noteDraft(topic: "t-grocery", text: "@Ana the oat milk is in", attachments: 0, replying: false))
        XCTAssertEqual(note.mentions, ["ana"])
        XCTAssertNil(note.blocked)
        XCTAssertEqual(Mention.noteWarning, "Only people see this; the agent won't.")
        XCTAssertNil(model.noteDraft(topic: "t-grocery", text: "Add oat milk", attachments: 0, replying: false), "a prompt")
        XCTAssertNil(model.noteDraft(topic: "t-grocery", text: "@Anastasia hi", attachments: 0, replying: false))
        XCTAssertNil(model.noteDraft(topic: "t-running", text: "@Ana hi", attachments: 0, replying: false), "not a shared chat")
        // A note carries no attachments or reply: it waits, saying why.
        XCTAssertNotNil(model.noteDraft(topic: "t-grocery", text: "@Ana look", attachments: 1, replying: false)?.blocked)
        XCTAssertNotNil(model.noteDraft(topic: "t-grocery", text: "@Ana look", attachments: 0, replying: true)?.blocked)
    }

    func testSendingANoteGoesAsNotesAddAndArrivesAsANote() async throws {
        let model = try await sharedModel()
        await model.refreshChatPeople("t-grocery")
        let prompt = MockSocket.prompts["t-grocery"]
        let text = "@Ana the oat milk is in"
        let note = try XCTUnwrap(model.noteDraft(topic: "t-grocery", text: text, attachments: 0, replying: false))
        let sent = await model.addNote(topic: "t-grocery", text: text, mentions: note.mentions)
        XCTAssertTrue(sent)
        XCTAssertEqual(MockSharing.notesSent, [["topic": "t-grocery", "text": .string(text), "mentions": ["ana"]]])
        XCTAssertEqual(MockSocket.prompts["t-grocery"], prompt, "nothing reached the agent")
        let arrived = await wait { model.state.messages["t-grocery"]?.contains { $0.note != nil } == true }
        XCTAssertTrue(arrived)
        let message = try XCTUnwrap(model.state.messages["t-grocery"]?.last { $0.note != nil })
        XCTAssertEqual(message.text, text)
        XCTAssertEqual(message.note?.heading, "You to Ana")
        XCTAssertFalse(message.isOwn, "not the owner's bubble")
        XCTAssertNil(message.delivery)
        XCTAssertFalse(message.offersSendAgain)
        XCTAssertFalse(message.mentionsMe)
        // Someone who no longer sees the chat: refused, with the worker's words.
        let refused = await model.addNote(topic: "t-grocery", text: "@Boris hi", mentions: ["boris"])
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.text, "Someone you named no longer sees this chat; nothing was sent.")
        XCTAssertEqual(model.toast?.isError, true)
    }

    func testANoteToMeShowsAsANoteCardWithItsHeading() async throws {
        let model = try await sharedModel()
        let note = try XCTUnwrap(model.state.messages["ts1"]?.first { $0.note != nil }, "the history note")
        XCTAssertEqual(note.note?.heading, "Ana to you")
        XCTAssertTrue(note.mentionsMe)
        XCTAssertFalse(note.isOwn)
        XCTAssertNil(note.delivery)
        XCTAssertNil(note.receipt)
        XCTAssertTrue(note.isHistory)
        // A note is a run of its own, apart from the owner's prompts around it.
        let prompt = try XCTUnwrap(model.state.messages["ts1"]?.first { $0.isOwn })
        XCTAssertFalse(ChatView.sameRun(prompt, note))
        // Drawn as the note card.
        let row = MessageRow(message: note, latest: false, running: false, reply: { _ in }, open: { _ in })
        let host = UIHostingController(rootView: row.environment(model))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 300))
        window.rootViewController = host
        window.makeKeyAndVisible()
        host.view.layoutIfNeeded()
        XCTAssertGreaterThan(host.view.sizeThatFits(CGSize(width: 390, height: 1000)).height, 20)
        XCTAssertEqual(MessageRow.card(note), .note)
        XCTAssertNotEqual(MessageRow.card(prompt), .note)
    }
}
