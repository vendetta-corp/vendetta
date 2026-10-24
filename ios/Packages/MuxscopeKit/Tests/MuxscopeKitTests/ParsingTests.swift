import XCTest

@testable import MuxscopeKit

final class ParsingTests: XCTestCase {
    func question(_ text: String, _ buttons: [[(String, String)]]) -> Message {
        Message(
            id: "1", topic: "t", from: .agent, ts: 0, text: text, format: .question,
            buttons: buttons.map { $0.map { Choice(text: $0.0, data: $0.1) } })
    }

    func testSingleChoiceQuestionMapsNumberedButtonsToLabels() throws {
        // Exactly as the router renders it.
        let message = question(
            "Question 1 of 1\nConfidential question sentinel\n\nChoose one option.\n\n1. Choice A sentinel (recommended)\nThe safe one\n\n2. Choice B sentinel\n",
            [
                [("1", "q:abc:0:pick-0:0")], [("2", "q:abc:0:pick-0:1")],
                [("Other / custom", "q:abc:0:custom-0"), ("Add / edit note", "q:abc:0:note-0")],
                [("Cancel", "q:abc:0:cancel-0")],
            ])
        let card = try XCTUnwrap(QuestionCard(message: message))
        XCTAssertEqual(card.step, 1)
        XCTAssertEqual(card.steps, 1)
        XCTAssertEqual(card.prompt, "Confidential question sentinel")
        XCTAssertEqual(card.options.map(\.label), ["Choice A sentinel", "Choice B sentinel"])
        XCTAssertEqual(card.options[0].detail, "The safe one")
        XCTAssertTrue(card.options[0].recommended)
        XCTAssertEqual(card.options[1].button.data, "q:abc:0:pick-0:1")
        XCTAssertEqual(card.actions.map(\.text), ["Other / custom", "Add / edit note", "Cancel"])
        XCTAssertFalse(card.multi)
        XCTAssertTrue(card.submitsOnPick)
    }

    func testMultiSelectAndHeaderLines() throws {
        let message = question(
            "Question 2 of 3\nScope\nWhich files?\n\nChoose any options, then Done (none is allowed).\n\n1. src (selected)\n\n2. docs\n\nCustom answer: tests\n",
            [
                [("1", "q:a:1:pick-4:0")], [("2", "q:a:1:pick-4:1")],
                [("Done", "q:a:1:done-4"), ("Back", "q:a:1:back-4")], [("Cancel", "q:a:1:cancel-4")],
            ])
        let card = try XCTUnwrap(QuestionCard(message: message))
        XCTAssertTrue(card.multi)
        XCTAssertEqual(card.prompt, "Scope\nWhich files?")
        XCTAssertTrue(card.options[0].selected)
        XCTAssertEqual(card.extras, ["Custom answer: tests"])
        XCTAssertFalse(card.submitsOnPick)
    }

    func testReviewPageAndNonQuestions() throws {
        let review = question(
            "Review answers\n1. Scope: src\n",
            [[("Back", "q:a:3:back-9"), ("Submit", "q:a:3:submit-9")], [("Cancel", "q:a:3:cancel-9")]])
        let card = try XCTUnwrap(QuestionCard(message: review))
        XCTAssertTrue(card.review)
        XCTAssertEqual(card.prompt, "1. Scope: src")
        XCTAssertEqual(card.actions.map(\.text), ["Back", "Submit", "Cancel"])
        XCTAssertNil(QuestionCard(message: question("Delete?", [[("Yes", "x:1:yes")]])))
        XCTAssertEqual(ChoiceRole(Choice(text: "Yes", data: "x:1:yes")), .destructive)
        XCTAssertEqual(ChoiceRole(Choice(text: "No", data: "x:1:no")), .cancel)
    }

    func testMarkdownBlocks() {
        let blocks = Markdown.blocks(
            """
            # Title
            Some **bold** text
            continues here.

            ```swift
            let x = 1
            ```
            > reasoning line
            > more
            - one
              wrapped
            - [x] done
            1. first

            | a | b |
            |---|:-:|
            | 1 | 2 |
            ---
            """)
        XCTAssertEqual(
            blocks,
            [
                .heading(level: 1, text: "Title"),
                .paragraph("Some **bold** text\ncontinues here."),
                .code(language: "swift", text: "let x = 1"),
                .quote("reasoning line\nmore"),
                .list([
                    .init(marker: "•", depth: 0, text: "one\nwrapped", checked: nil),
                    .init(marker: "", depth: 0, text: "done", checked: true),
                    .init(marker: "1.", depth: 0, text: "first", checked: nil),
                ]),
                .table(header: ["a", "b"], rows: [["1", "2"]]),
                .rule,
            ])
    }

    func testUnterminatedFenceStillRenders() {
        XCTAssertEqual(Markdown.blocks("```\ncode"), [.code(language: nil, text: "code")])
    }

    func testTaskListParsesRenderedProjection() {
        let list = TaskList.parse(
            "To-dos\n- Pay rent\n  Due Oct 25 · overdue · Priority: high · Home\n- Call\nSome project names are unavailable.")
        XCTAssertTrue(list.available)
        XCTAssertEqual(list.items.map(\.title), ["Pay rent", "Call"])
        XCTAssertEqual(list.items[0].due, "Oct 25")
        XCTAssertTrue(list.items[0].overdue)
        XCTAssertEqual(list.items[0].priority, "high")
        XCTAssertEqual(list.items[0].other, ["Home"])
        XCTAssertEqual(list.notes, ["Some project names are unavailable."])
        XCTAssertFalse(TaskList.parse("To-dos\nTasks unavailable: the source is incomplete or unreadable.").available)
        XCTAssertEqual(TaskList.parse("To-dos\nNo active tasks.").items, [])
    }

    func testPairingLinks() throws {
        let link = try XCTUnwrap(
            PairingLink("muxscope://pair?url=wss%3A%2F%2Farch.example.ts.net%3A8743%2Fv1&code=ABCDEFGHJKLMNPQRSTUV"))
        XCTAssertEqual(link.url.absoluteString, "wss://arch.example.ts.net:8743/v1")
        XCTAssertEqual(link.code, "ABCDEFGHJKLMNPQRSTUV")
        XCTAssertNil(PairingLink("muxscope://pair?url=ws%3A%2F%2Fplain&code=ABCDEFGHJKLMNPQRSTUV"))
        XCTAssertNil(PairingLink("https://example.com"))
        let manual = try XCTUnwrap(PairingLink(server: "arch.example.ts.net:8743", code: "abcde-fghjk-lmnpq-rstuv"))
        XCTAssertEqual(manual.url.absoluteString, "wss://arch.example.ts.net:8743/v1")
        XCTAssertEqual(manual.code, "ABCDEFGHJKLMNPQRSTUV")
    }

    func testBackoffGrowsCapsAndResets() {
        var backoff = Backoff()
        let delays = (0..<9).map { _ in backoff.next(jitter: 1) }
        XCTAssertEqual(delays, [0.5, 1, 2, 4, 8, 15, 30, 30, 30])
        backoff.reset()
        XCTAssertEqual(backoff.next(jitter: 1), 0.5)
    }
}
