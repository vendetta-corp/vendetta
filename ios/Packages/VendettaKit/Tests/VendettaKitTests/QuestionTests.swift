import XCTest

@testable import VendettaKit

/// A question menu's page as the router sends it: its card, and its buttons
/// unless resolved.
func menu(
    _ id: String, step: Int?, steps: Int = 2, prompt: String, options: [String] = ["Yes", "No"],
    resolved: Bool = false, extras: [String] = [], ts: Int = 0
) -> JSON {
    let review = step == nil
    let card: [String: JSON] = [
        "step": step.map { .number(Double($0)) } ?? .null, "steps": review ? .null : .number(Double(steps)),
        "review": .bool(review), "prompt": .string(prompt), "multi": false, "freeform": false,
        "options": .array(options.enumerated().map { index, label in
            ["number": .number(Double(index + 1)), "label": .string(label), "recommended": false, "selected": false,
             "data": .string("q:n1:\(step ?? 0):pick-0:\(index)")]
        }),
        "actions": [["text": "Cancel", "data": "q:n1:0:cancel-0", "role": "cancel"]],
        "extras": .array(extras.map(JSON.string)), "submits_on_pick": false,
        "resolved": resolved ? true : .null,
    ]
    var fields: [String: JSON] = [
        "id": .string(id), "topic": "t1", "from": "agent", "ts": .number(Double(ts)), "format": "question",
        "text": .string("Question \(step ?? 0) of \(steps)\n\(prompt)"), "question": .object(card),
    ]
    if !resolved {
        fields["buttons"] = .array(options.indices.map { [["text": .string("\($0 + 1)"), "data": .string("q:n1:\(step ?? 0):pick-0:\($0)")]] }
            + [[["text": "Cancel", "data": "q:n1:0:cancel-0"]]])
    }
    return wire(fields)
}

func receipt(_ id: String, cancelled: Bool = false, items: [JSON], ts: Int = 0) -> JSON {
    wire([
        "id": .string(id), "topic": "t1", "from": "agent", "ts": .number(Double(ts)),
        "text": .string(cancelled ? "Question cancelled." : "Question answered.\n…"),
        "answered": ["cancelled": .bool(cancelled), "items": .array(items)],
    ])
}

final class QuestionTests: XCTestCase {
    func message(_ json: JSON) -> Message { Message(json: json)! }

    func testAQuestionsButtonsShowInASharedChatWhileAnApprovalsStayTheSharers() {
        let question = message(menu("1", step: 1, prompt: "Back date\nWhich day?"))
        let approval = message(wire([
            "id": "2", "topic": "t1", "from": "agent", "text": "Approval needed",
            "approval": ["tool": "Bash", "title": "Push"],
            "buttons": [[["text": "Allow once", "data": "a:1"], ["text": "Deny", "data": "a:2", "role": "cancel"]]],
        ]))
        let linked = WireSharedFrom(by: "Ana", state: .linked)
        XCTAssertTrue(question.showsButtons(shared: nil))
        XCTAssertTrue(approval.showsButtons(shared: nil))
        XCTAssertTrue(question.showsButtons(shared: linked))
        XCTAssertFalse(approval.showsButtons(shared: linked), "approvals stay the sharer's")
        XCTAssertFalse(question.showsButtons(shared: WireSharedFrom(by: "Ana", state: .unreachable)))
        var exited = question
        exited.question = exited.question.map {
            WireQuestion(
                step: $0.step, steps: $0.steps, review: $0.review, prompt: $0.prompt, multi: $0.multi,
                freeform: $0.freeform, options: $0.options, actions: $0.actions, extras: $0.extras,
                submits_on_pick: $0.submits_on_pick, resolved: $0.resolved,
                answerable: WireAnswerable(by: .message, reason: .exited))
        }
        XCTAssertFalse(exited.showsButtons(shared: nil))
    }

    func testResolvedMenusDecodeAsCardsThatTakeNoAnswers() throws {
        let live = message(menu("1", step: 1, prompt: "Back date\nWhich day?"))
        XCTAssertFalse(live.isResolvedQuestion)
        XCTAssertNotNil(QuestionCard(message: live))
        let resolved = message(menu("2", step: 1, prompt: "Back date\nWhich day?", resolved: true))
        XCTAssertEqual(resolved.question?.resolved, true)
        XCTAssertTrue(resolved.isResolvedQuestion)
        XCTAssertNil(QuestionCard(message: resolved), "a resolved menu has nothing to press")
        // A plain message with buttons, or a question without a card, is no menu.
        XCTAssertFalse(message(wire(["id": "3", "from": "agent", "format": "question", "text": "Pick one"])).isResolvedQuestion)
        // A card that lost its buttons takes no answers, whatever it says.
        var cleared = live
        cleared.buttons = []
        XCTAssertTrue(cleared.isResolvedQuestion)
    }

    func testButtonsClearedResolvesTheMenuTheChatHolds() throws {
        var state = ChatState()
        _ = state.apply([
            "type": "snapshot", "epoch": "e1", "seq": 1, "device": "d1", "groups": [], "root_read": "0", "queues": [],
            "topics": [topic("t1", "tests", "question")],
            "messages": [menu("10", step: 1, prompt: "Which backend?"),
                         wire(["id": "11", "topic": "t1", "from": "agent", "text": "Deploy?",
                               "buttons": [[["text": "Yes", "data": "y"]]]])],
        ])
        XCTAssertNotNil(QuestionCard(message: try XCTUnwrap(state.find("t1", id: "10"))))
        _ = state.apply(["type": "buttons_cleared", "seq": 2, "topic": "t1", "id": "10"])
        let menu = try XCTUnwrap(state.find("t1", id: "10"))
        XCTAssertTrue(menu.buttons.isEmpty)
        XCTAssertEqual(menu.question?.resolved, true)
        XCTAssertEqual(menu.question?.prompt, "Which backend?", "the card stays")
        XCTAssertNil(QuestionCard(message: menu))
        // Other buttons just go.
        _ = state.apply(["type": "buttons_cleared", "seq": 3, "topic": "t1", "id": "11"])
        let other = try XCTUnwrap(state.find("t1", id: "11"))
        XCTAssertTrue(other.buttons.isEmpty)
        XCTAssertNil(other.question)
        XCTAssertFalse(other.isResolvedQuestion)
    }

    func testAnswerReceiptsCarryEachQuestionAndItsAnswer() throws {
        let answer = message(receipt("20", items: [
            ["header": "Back date", "question": "Which day?", "custom": "Yesterday ", "note": "  "],
            ["header": "Time", "question": "How long?", "choices": ["~60 min"], "note": "felt slow"],
            ["question": "Extras?", "choices": []],
        ]))
        let answered = try XCTUnwrap(answer.answered)
        XCTAssertFalse(answered.cancelled)
        let items = AnsweredQuestion.list(answered)
        XCTAssertEqual(items.count, 3)
        XCTAssertEqual(items[0].header, "Back date")
        XCTAssertEqual(items[0].custom, "Yesterday")
        XCTAssertNil(items[0].note, "a blank note is no note")
        XCTAssertEqual(items[1].choices, ["~60 min"])
        XCTAssertEqual(items[1].note, "felt slow")
        XCTAssertNil(items[2].header)
        XCTAssertTrue(items[2].isEmpty)
        XCTAssertEqual(items[1].spoken, "Time. How long? Picked ~60 min. Note: felt slow.")
        XCTAssertEqual(items[2].spoken, "Extras? Nothing picked.")
        // Saved and loaded again, the receipt keeps its answer.
        let saved = try JSONDecoder().decode(Message.self, from: JSONEncoder().encode(answer))
        XCTAssertEqual(saved.answered, answered)
        let cancelled = try XCTUnwrap(message(receipt("21", cancelled: true, items: [["question": "Which day?"]])).answered)
        XCTAssertTrue(cancelled.cancelled)
        XCTAssertTrue(AnsweredQuestion.list(cancelled)[0].isEmpty)
    }

    func testAQuestionsPagesFoldIntoOneThreadWithItsEnding() throws {
        let messages = [
            wire(["id": "1", "topic": "t1", "from": "owner", "text": "Log my training"]),
            menu("2", step: 1, prompt: "Back date\nWhich day?", resolved: true),
            // Other / custom: the router's prompt, and the owner's reply to it.
            wire(["id": "3", "topic": "t1", "from": "agent", "text": "Reply to this message with your custom answer.",
                  "reply_prompt": true]),
            wire(["id": "4", "topic": "t1", "from": "owner", "text": "Yesterday", "reply_to": "3"]),
            menu("5", step: 1, prompt: "Back date\nWhich day?", resolved: true, extras: ["Custom answer: Yesterday"]),
            menu("6", step: 2, prompt: "Time\nHow long?", options: ["~60 min", "~90 min"], resolved: true),
            menu("7", step: nil, prompt: "Question 1\nBack date\nCustom answer: Yesterday", resolved: true),
            receipt("8", items: [["header": "Back date", "question": "Which day?", "custom": "Yesterday"]]),
            wire(["id": "9", "topic": "t1", "from": "agent", "text": "Logged.", "format": "markdown"]),
        ].map(message)
        let (shown, threads) = (drawn(messages, topic: "t1").shown, drawn(messages, topic: "t1").threads)
        // One card for the whole exchange: the answer, in the receipt's place.
        XCTAssertEqual(shown.map(\.id), ["1", "8", "9"])
        let thread = try XCTUnwrap(threads["8"])
        XCTAssertEqual(thread.menus.map(\.id), ["2", "5", "6", "7"])
        XCTAssertEqual(thread.replies.map(\.id), ["3", "4"])
        XCTAssertEqual(thread.receipt?.id, "8")
        XCTAssertEqual(thread.ending, .answered)
        // Each question once, as last shown, without the review page.
        XCTAssertEqual(thread.questions.map(\.prompt), ["Back date\nWhich day?", "Time\nHow long?"])
        XCTAssertEqual(thread.questions.first?.extras, ["Custom answer: Yesterday"])
        XCTAssertEqual(thread.titles, ["Back date", "Time"])
        // Nothing to fold leaves the chat as it was.
        let plain = Array(messages.prefix(1))
        XCTAssertEqual(drawn(plain, topic: "t1").shown.map(\.id), plain.map(\.id))
        XCTAssertTrue(drawn(plain, topic: "t1").threads.isEmpty)
    }

    func testThreadsEndAtAnythingElseAndKnowHowTheyEnded() throws {
        let messages = [
            // Cancelled: its receipt says so.
            menu("1", step: 1, steps: 1, prompt: "Which backend?", resolved: true),
            receipt("2", cancelled: true, items: [["question": "Which backend?"]]),
            // Closed in the terminal, then another question: no receipt of its own.
            menu("3", step: 1, steps: 1, prompt: "Ship it?", resolved: true),
            wire(["id": "4", "topic": "t1", "from": "agent", "text": "Working on it."]),
            menu("5", step: 1, steps: 1, prompt: "Which region?", resolved: true),
            // A prompt the owner never got to answer stays in the chat.
            wire(["id": "6", "topic": "t1", "from": "agent", "text": "Reply with a note.", "reply_prompt": true]),
            // A menu still taking answers is a menu.
            menu("7", step: 1, steps: 1, prompt: "Which region?"),
            receipt("8", items: [["question": "Which region?", "choices": ["eu"]]]),
        ].map(message)
        let (shown, threads) = (drawn(messages, topic: "t1").shown, drawn(messages, topic: "t1").threads)
        XCTAssertEqual(shown.map(\.id), ["2", "3", "4", "5", "6", "7", "8"])
        XCTAssertEqual(threads["2"]?.ending, .cancelled)
        XCTAssertEqual(threads["2"]?.menus.map(\.id), ["1"])
        XCTAssertNil(threads["3"]?.receipt, "something else came between")
        XCTAssertEqual(threads["3"]?.ending, .resolved, "the next question's receipt is not its own")
        XCTAssertEqual(threads["5"]?.ending, .resolved)
        XCTAssertEqual(threads["5"]?.replies, [])
        XCTAssertNil(threads["7"])
        XCTAssertNil(threads["8"], "a receipt after a live menu is its own")
        XCTAssertEqual(threads["3"]?.titles, ["Ship it?"])
    }

    func testAPageReplyIsNotAQuestionOnceItIsResolved() {
        let reply = message(receipt("2", items: [["question": "Which backend?", "choices": ["SQLite"]]]))
        let resolved = message(menu("1", step: 1, steps: 1, prompt: "Which backend?", resolved: true))
        XCTAssertEqual(PageReply([resolved]), .waiting)
        XCTAssertEqual(PageReply([resolved, reply]), .reply(reply))
        let live = message(menu("3", step: 1, steps: 1, prompt: "Which backend?"))
        XCTAssertEqual(PageReply([live]), .question(live))
    }
}
