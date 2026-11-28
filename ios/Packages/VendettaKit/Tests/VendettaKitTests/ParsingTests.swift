import XCTest

@testable import VendettaKit

final class ParsingTests: XCTestCase {
    func testQuestionCardsComeFromTheServer() throws {
        let message = try XCTUnwrap(
            Message(
                json: wire([
                    "id": "1", "topic": "t", "from": "agent", "format": "question", "text": "Question 1 of 1",
                    "buttons": [[["text": "1", "data": "q:a:0:pick-0:0"]]],
                    "question": [
                        "step": 1, "steps": 1, "review": false, "prompt": "Pick one", "multi": false, "freeform": false,
                        "options": [
                            [
                                "number": 1, "label": "A", "detail": "The safe one", "recommended": true, "selected": false,
                                "data": "q:a:0:pick-0:0",
                            ]
                        ],
                        "actions": [["text": "Cancel", "data": "q:a:0:cancel-0", "role": "cancel"]], "extras": [],
                        "submits_on_pick": true,
                    ],
                ])))
        let card = try XCTUnwrap(QuestionCard(message: message))
        XCTAssertEqual(card.options[0].button, Choice(text: "1", data: "q:a:0:pick-0:0"))
        XCTAssertEqual(card.options[0].detail, "The safe one")
        XCTAssertEqual(ChoiceRole(card.actions[0]), .cancel)
        XCTAssertTrue(card.submitsOnPick)
        var cleared = message
        cleared.buttons = []
        XCTAssertNil(QuestionCard(message: cleared), "answered menus show as text")
        XCTAssertEqual(ChoiceRole(Choice(text: "Yes", data: "x:1:yes")), .normal, "roles come from the server")
    }

    func testAnInterruptedTurnIsMarkedOnTheMessageForEveryDevice() throws {
        let marked = try XCTUnwrap(
            Message(json: wire(["id": "1", "topic": "t", "from": "agent", "text": "Working on it", "interrupted": true])))
        XCTAssertEqual(marked.interrupted, true)
        let plain = try XCTUnwrap(Message(json: wire(["id": "2", "topic": "t", "from": "agent", "text": "Done"])))
        XCTAssertNil(plain.interrupted)
        // A turn split into its responses is marked once, after the last.
        var turn = marked
        turn.responses = ["one", "two"]
        XCTAssertEqual(drawn([turn]).shown.map { $0.interrupted == true }, [false, true, false])
    }

    func testTheInterruptedMarkGoesUnderTheLastShownMessageAtOrBeforeIt() throws {
        let prompt = try XCTUnwrap(Message(json: wire(["id": "1", "topic": "t", "from": "owner", "ts": 1, "text": "Run it"])))
        let reply = try XCTUnwrap(Message(json: wire(["id": "2", "topic": "t", "from": "agent", "ts": 2, "text": "Running"])))
        var markedReply = reply
        markedReply.interrupted = true
        XCTAssertEqual(drawn([prompt, markedReply]).interrupted, ["2"])
        XCTAssertEqual(drawn([prompt, reply]).interrupted, [])
    }

    func testImagesSentInARowShareOneAlbum() {
        func photo(_ id: String, from: Sender = .agent) -> Message {
            Message(
                id: id, topic: "t", from: from, ts: Int64(id)!, kind: .image, text: "",
                blobs: [Blob(id: "b\(id)", mime: "image/png", size: 1)])
        }
        let text = Message(id: "4", topic: "t", from: .agent, ts: 4, text: "Here")
        let grouped = drawn([photo("1"), photo("2"), photo("3", from: .owner), text, photo("5"), photo("6")]).shown
        XCTAssertEqual(grouped.map(\.id), ["1", "3", "4", "5"])
        XCTAssertEqual(grouped[0].blobs.map(\.id), ["b1", "b2"])
        XCTAssertEqual(grouped[0].kind, .album)
        XCTAssertEqual(grouped[0].ts, 2)
        XCTAssertEqual(grouped[1].blobs.map(\.id), ["b3"])
        XCTAssertEqual(grouped[3].blobs.map(\.id), ["b5", "b6"])
    }

    func testProgressResponsesBecomeSeparateMessages() {
        var progress = Message(
            id: "9", topic: "t", from: .agent, ts: 0, text: "", format: .progress)
        progress.responses = ["First look", "Then a fix\n\nwith detail"]
        let turn = drawn([progress])
        XCTAssertEqual(turn.shown.map(\.id), ["9~0", "9~1"])
        XCTAssertEqual(turn.shown.map(\.text), ["First look", "Then a fix\n\nwith detail"])
        XCTAssertEqual(turn.shown[0].format, .markdown)
        XCTAssertEqual(turn.status?.id, "9")
        XCTAssertEqual(progress.preview, "Then a fix")
        var plain = progress
        plain.responses = nil
        plain.text = "No responses"
        XCTAssertEqual(drawn([plain]).shown.map(\.id), ["9"])
    }

    func testInBetweenResponsesFoldAroundFinals() {
        var progress = Message(id: "2", topic: "t", from: .agent, ts: 2, text: "", format: .progress)
        progress.responses = ["First look", "Then a fix"]
        let live = Message(id: "5", topic: "t", from: .agent, ts: 5, text: "Reading", format: .progress)
        let messages = [
            Message(id: "1", topic: "t", from: .owner, ts: 1, text: "Fix it"), progress,
            Message(id: "3", topic: "t", from: .agent, ts: 3, text: "Fixed", format: .markdown),
            Message(id: "4", topic: "t", from: .agent, ts: 4, text: "Exited", format: .styled),
            live,
        ]
        let folded = RowsOptions(rows: 1000, showThinking: true, showToolCalls: true, foldResponses: true)
        let shown = drawn(messages, folded).shown
        XCTAssertEqual(shown.map(\.isFinal), [false, false, false, true, false, false])
        let rows = drawn(messages, folded).rows
        XCTAssertEqual(rows.map(\.id), ["1", "responses-2~0", "3", "4", "responses-5"])
        XCTAssertEqual(rows[1].messages.map(\.text), ["First look", "Then a fix"])
        var thinking = live
        thinking.text = "Reading the **logs**\n\n> Checking `cache` keys\n>\n"
        XCTAssertEqual(thinking.latestLine, "Checking cache keys")
    }

    func testPairingLinks() throws {
        let link = try XCTUnwrap(
            PairingLink("vendetta://pair?url=wss%3A%2F%2Farch.example.ts.net%3A8743%2Fv1&code=ABCDEFGHJKLMNPQRSTUV"))
        XCTAssertEqual(link.url.absoluteString, "wss://arch.example.ts.net:8743/v1")
        XCTAssertEqual(link.code, "ABCDEFGHJKLMNPQRSTUV")
        XCTAssertNil(PairingLink("vendetta://pair?url=ws%3A%2F%2Fplain&code=ABCDEFGHJKLMNPQRSTUV"))
        XCTAssertNil(PairingLink("https://example.com"))
        let manual = try XCTUnwrap(PairingLink(server: "arch.example.ts.net:8743", code: "abcde-fghjk-lmnpq-rstuv"))
        XCTAssertEqual(manual.url.absoluteString, "wss://arch.example.ts.net:8743/v1")
        XCTAssertEqual(manual.code, "ABCDEFGHJKLMNPQRSTUV")
    }

    func testPlainWebSocketsOnlyToLoopbackAndOnlyWhenADebugAppAllowsIt() throws {
        defer { PairingLink.loopbackPlainText = false }
        let code = "ABCDEFGHJKLMNPQRSTUV"
        PairingLink.loopbackPlainText = false
        XCTAssertNil(PairingLink(server: "ws://127.0.0.1:8851/v1", code: code))
        PairingLink.loopbackPlainText = true
        for server in ["ws://127.0.0.1:8851/v1", "ws://[::1]:8851", "ws://localhost:8851", "ws://LOCALHOST:8851"] {
            XCTAssertNotNil(PairingLink(server: server, code: code), server)
        }
        XCTAssertEqual(PairingLink(server: "ws://127.0.0.1:8851", code: code)?.url.absoluteString, "ws://127.0.0.1:8851/v1")
        for server in ["ws://arch.example.ts.net:8743", "ws://127.0.0.2:8851", "ws://192.168.1.5", "http://127.0.0.1:8851"] {
            XCTAssertNil(PairingLink(server: server, code: code), server)
        }
        XCTAssertNotNil(PairingLink("vendetta://pair?url=ws%3A%2F%2F127.0.0.1%3A8851%2Fv1&code=\(code)"))
        XCTAssertEqual(PairingLink(server: "arch.example.ts.net", code: code)?.url.scheme, "wss")
    }

    func testAPairingCodeAloneNeedsAServerFromSomewhere() throws {
        let last = URL(string: "wss://vendetta-ana.example.ts.net/v1")
        let pasted = "vendetta://pair?url=wss%3A%2F%2Fvendetta.example.ts.net%2Fv1&code=ABCDEFGHJKLMNPQRSTUV"
        XCTAssertEqual(
            PairingLink.entered(code: pasted, server: "", last: last)?.url.absoluteString,
            "wss://vendetta.example.ts.net/v1")
        XCTAssertEqual(
            PairingLink.entered(code: "abcde-fghjk-lmnpq-rstuv", server: "", last: last)?.url, last)
        XCTAssertEqual(
            PairingLink.entered(code: "abcde-fghjk-lmnpq-rstuv", server: "other.ts.net", last: last)?.url.absoluteString,
            "wss://other.ts.net/v1")
        XCTAssertNil(PairingLink.entered(code: "abcde-fghjk-lmnpq-rstuv", server: "", last: nil))
        XCTAssertNil(PairingLink.entered(code: "short", server: "", last: last))
    }

    func testBackoffGrowsCapsAndResets() {
        var backoff = Backoff()
        let delays = (0..<9).map { _ in backoff.next(jitter: 1) }
        XCTAssertEqual(delays, [0.5, 1, 2, 4, 8, 15, 30, 30, 30])
        backoff.reset()
        XCTAssertEqual(backoff.next(jitter: 1), 0.5)
    }
}
