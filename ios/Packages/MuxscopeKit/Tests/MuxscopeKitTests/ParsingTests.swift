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

    func testToolCallLinesBecomeToolBlocks() {
        XCTAssertEqual(
            Markdown.blocks("Checking\n\n⏺ Bash(cargo test (all))\n\n⏺ TodoWrite\n⏺ not a tool line"),
            [
                .paragraph("Checking"), .tool(name: "Bash", detail: "cargo test (all)"), .tool(name: "TodoWrite", detail: nil),
                .paragraph("⏺ not a tool line"),
            ])
    }

    func testImagesSentInARowShareOneAlbum() {
        func photo(_ id: String, from: Sender = .agent) -> Message {
            Message(
                id: id, topic: "t", from: from, ts: Int64(id)!, kind: .image, text: "",
                blobs: [Blob(id: "b\(id)", mime: "image/png", size: 1)])
        }
        let text = Message(id: "4", topic: "t", from: .agent, ts: 4, text: "Here")
        let grouped = Message.groupingImages([photo("1"), photo("2"), photo("3", from: .owner), text, photo("5"), photo("6")])
        XCTAssertEqual(grouped.map(\.id), ["1", "3", "4", "5"])
        XCTAssertEqual(grouped[0].blobs.map(\.id), ["b1", "b2"])
        XCTAssertEqual(grouped[0].kind, .album)
        XCTAssertEqual(grouped[0].ts, 2)
        XCTAssertEqual(grouped[1].blobs.map(\.id), ["b3"])
        XCTAssertEqual(grouped[3].blobs.map(\.id), ["b5", "b6"])
    }

    func testProgressResponsesBecomeSeparateMessages() {
        let progress = Message(
            id: "9", topic: "t", from: .agent, ts: 0, text: "\u{2029}First look\n\n\u{2029}Then a fix\n\nwith detail",
            format: .progress, footer: Styled(text: "Todo", bold: []))
        let shown = progress.displayed
        XCTAssertEqual(shown.map(\.id), ["9~1", "9~2", "9"])
        XCTAssertEqual(shown.map(\.text), ["First look", "Then a fix\n\nwith detail", ""])
        XCTAssertEqual(shown[0].format, .markdown)
        XCTAssertNil(shown[0].footer)
        XCTAssertEqual(shown[2].footer?.text, "Todo")
        XCTAssertTrue(shown[2].isStatus)
        XCTAssertFalse(shown[0].isStatus)
        var plain = progress
        plain.text = "No markers"
        XCTAssertEqual(plain.displayed, [plain])
    }

    func testSpeakableTextIsTheResponseAlone() {
        let markdown = """
            ## Done

            The **retry** helper raced the [lease timer](https://example.com/x). See https://example.com/log
            > thinking aloud
            ```rust
            fn main() {}
            ```
            | a | b |
            |---|---|
            | 1 | 2 |
            - Fixed `retry_policy`
            - Added a test

            ⏺ Bash(cargo test)
            """
        XCTAssertEqual(
            Speakable.text(markdown),
            "Done. The retry helper raced the lease timer. See link. Fixed retry_policy. Added a test.")
    }

    func testMessageLinksAreFoundOnceInOrder() {
        let message = Message(
            id: "1", topic: "t", from: .agent, ts: 0,
            text: "See [the page](https://ipa.example.dev/a.html) and https://ipa.example.dev/a.html, or https://x.dev/b. Not file:///tmp/c.html")
        XCTAssertEqual(message.links.map(\.absoluteString), ["https://ipa.example.dev/a.html", "https://x.dev/b"])
    }

    func testUnterminatedFenceStillRenders() {
        XCTAssertEqual(Markdown.blocks("```\ncode"), [.code(language: nil, text: "code")])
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
