import XCTest

@testable import MuxscopeKit

/// Pinned pages, the page API's requests, what a page's viewer shows after a
/// send, and agents' alerts.
final class PageTests: XCTestCase {
    func pinned(_ pins: [JSON]) -> JSON {
        guard case .object(var object) = topic("t1", "coach", "idle", group: "g1") else { return .null }
        object["pins"] = .array(pins)
        return .object(object)
    }

    func pin(_ page: String, _ title: String, _ blob: String) -> JSON {
        ["page": .string(page), "title": .string(title), "blob": .string(blob)]
    }

    func testTopicsCarryTheirPinsInPinOrder() {
        var state = ChatState()
        _ = state.apply([
            "type": "snapshot", "epoch": "e1", "seq": 1, "groups": [], "messages": [], "root_read": "0", "queues": [],
            "topics": [pinned([pin("training-log", "Training log", "b1"), pin("rest-timer", "Rest timer", "b2")])],
        ])
        XCTAssertEqual(
            state.topics["t1"]?.pins,
            [PagePin(page: "training-log", title: "Training log", blob: "b1"), PagePin(page: "rest-timer", title: "Rest timer", blob: "b2")])
        // A rewritten page keeps its pin under a new blob; unpinning drops it.
        _ = state.apply(["type": "topic", "seq": 2, "topic": pinned([pin("training-log", "Training log", "b3")])])
        XCTAssertEqual(state.topics["t1"]?.pins.map(\.blob), ["b3"])
        _ = state.apply(["type": "topic", "seq": 3, "topic": topic("t1", "coach", "idle", group: "g1")])
        XCTAssertEqual(state.topics["t1"]?.pins, [])
    }

    func testSavedChatsKeepTheirPins() throws {
        let topic = Topic(id: "t1", title: "coach", pins: [PagePin(page: "log", title: "Log", blob: "b1")])
        let saved = try JSONEncoder().encode(topic)
        XCTAssertEqual(try JSONDecoder().decode(Topic.self, from: saved), topic)
        // Chats saved before pins existed have none.
        let older = #"{"id":"t1","title":"coach","state":"idle","master":false,"read":4,"createdMs":0}"#
        let decoded = try JSONDecoder().decode(Topic.self, from: Data(older.utf8))
        XCTAssertEqual(decoded.pins, [])
        XCTAssertEqual(decoded.read, 4)
    }

    func testAPinMatchesItsBlobOrLaterVersionsOfItsFile() {
        let topic = Topic(id: "t1", title: "coach", pins: [PagePin(page: "2026-10-31-log", title: "Log", blob: "b2")])
        XCTAssertEqual(topic.pin(for: Blob(id: "b2", mime: "text/html", size: 1))?.page, "2026-10-31-log")
        let older = Blob(id: "b1", mime: "text/html", size: 1, fileName: "2026-10-31-log.html")
        XCTAssertEqual(older.pageName, "2026-10-31-log")
        XCTAssertEqual(topic.pin(for: older)?.blob, "b2")
        XCTAssertNil(topic.pin(for: Blob(id: "b9", mime: "text/html", size: 1, fileName: "other.html")))
        XCTAssertNil(Blob(id: "p", mime: "image/png", size: 1, fileName: "log.html").pageName)
    }

    func testPageLinksNameTheirPage() throws {
        func name(_ link: String) throws -> String? { PageLink.name(try XCTUnwrap(URL(string: link))) }
        XCTAssertEqual(try name("https://desk.tail1234.ts.net:8743/?page=2026-10-31-training-log"), "2026-10-31-training-log")
        XCTAssertEqual(try name("http://127.0.0.1:8743?page=log.html"), "log")
        XCTAssertEqual(try name("file:///home/me/.local/state/muxscope/pages/2026-10-31-training-log.html"), "2026-10-31-training-log")
        XCTAssertNil(try name("https://example.com/articles?page=2"), "other paths are ordinary links")
        XCTAssertNil(try name("https://desk:8743/?page="))
        XCTAssertNil(try name("file:///home/me/notes.md"))
        XCTAssertNil(try name("mailto:me@example.com"))
        let blobs = [
            Blob(id: "img", mime: "image/png", size: 1, fileName: "training-log.html"),
            Blob(id: "b1", mime: "text/html", size: 1, fileName: "training-log.html"),
        ]
        XCTAssertEqual(PageLink.page(try XCTUnwrap(URL(string: "https://desk:8743/?page=training-log")), in: blobs)?.id, "b1")
        XCTAssertNil(PageLink.page(try XCTUnwrap(URL(string: "https://desk:8743/?page=other")), in: blobs))
    }

    func testPageActionsBuildTheirRequests() {
        XCTAssertEqual(
            JSON.object(PageAction.pin(topic: "t1", blob: "b1").fields),
            ["type": "page", "action": "pin", "args": ["topic": "t1", "blob": "b1"]])
        XCTAssertEqual(
            JSON.object(PageAction.unpin(topic: "t1", page: "log").fields),
            ["type": "page", "action": "unpin", "args": ["topic": "t1", "page": "log"]])
        XCTAssertEqual(JSON.object(PageAction.load(blob: "b1").fields), ["type": "page", "action": "load", "args": ["blob": "b1"]])
        XCTAssertEqual(
            JSON.object(PageAction.save(blob: "b1", data: ["sets": [8, 8]]).fields),
            ["type": "page", "action": "save", "args": ["blob": "b1", "data": ["sets": [8, 8]]]])
    }

    func testPageResultsCarryTheirData() {
        var state = ChatState()
        XCTAssertEqual(
            state.apply(["type": "page_result", "request": "r1", "ok": true, "data": ["sets": [8]]]),
            [.result(RequestResult(request: "r1", ok: true, value: ["sets": [8]]))])
        // Nothing saved yet, or a pin, answers without data.
        XCTAssertEqual(
            state.apply(["type": "page_result", "request": "r2", "ok": true]),
            [.result(RequestResult(request: "r2", ok: true, value: .null))])
        XCTAssertEqual(
            state.apply(["type": "page_result", "request": "r3", "ok": false, "message": "Too large"]),
            [.result(RequestResult(request: "r3", ok: false, message: "Too large"))])
    }

    func testMessagesSentFromAPageKeepItsTitle() throws {
        var state = ChatState()
        state.addOutgoing(clientId: "c1", topic: "t1", text: "3x8 at 60", page: "Training log")
        XCTAssertEqual(state.sent(clientId: "c1", in: "t1")?.page, "Training log")
        _ = state.apply(messageEvent(1, ["id": "500", "topic": "t1", "from": "owner", "client_id": "c1", "text": "3x8 at 60", "page": "Training log"]))
        let sent = try XCTUnwrap(state.sent(clientId: "c1", in: "t1"))
        XCTAssertEqual(sent.id, "500")
        XCTAssertEqual(sent.page, "Training log")
        XCTAssertEqual(state.messages["t1"]?.count, 1)
    }

    func testAPagesViewerFollowsTheReplyToWhatItSent() {
        var state = ChatState()
        state.upsert(Message(id: "100", topic: "t1", from: .agent, ts: 1, text: "earlier", format: .markdown))
        state.upsert(Message(id: "200", topic: "t1", from: .owner, ts: 2, text: "logged", clientId: "c1"))
        XCTAssertEqual(PageReply(state.replies(after: "200", in: "t1")), .waiting)

        var thinking = Message(id: "300", topic: "t1", from: .agent, ts: 3, text: "", format: .progress)
        thinking.responses = ["Reading the log"]
        thinking.thinking = [0]
        state.upsert(thinking)
        XCTAssertEqual(PageReply(state.replies(after: "200", in: "t1")), .working(nil), "thinking stays the agent's own")

        var working = thinking
        working.responses = ["Reading the log", "Nice work.\n**Next:** rest 90 s"]
        state.upsert(working)
        XCTAssertEqual(PageReply(state.replies(after: "200", in: "t1")), .working("Next: rest 90 s"))

        var alert = Message(id: "350", topic: "t1", from: .agent, ts: 3, text: "Rest is over")
        alert.alert = .alarm
        state.upsert(alert)
        XCTAssertEqual(PageReply(state.replies(after: "200", in: "t1")), .working("Next: rest 90 s"), "alerts are not the reply")

        let final = Message(id: "400", topic: "t1", from: .agent, ts: 4, text: "Logged **3x8**.", format: .markdown)
        state.upsert(final)
        XCTAssertEqual(PageReply(state.replies(after: "200", in: "t1")), .reply(final))
        XCTAssertEqual(state.replies(after: "200", in: "t1").map(\.id), ["300", "350", "400"])
        XCTAssertEqual(state.replies(after: "missing", in: "t1"), [])
    }

    func testAlertsComeFromTheWire() throws {
        let message = try XCTUnwrap(
            Message(json: wire(["id": "1", "topic": "t1", "from": "agent", "ts": 1_000_000, "text": "Start set 3", "alert": "alarm"])))
        XCTAssertEqual(message.alert, .alarm)
        XCTAssertEqual(message.alert?.file, "alert-alarm")
        XCTAssertEqual(message.preview, "🔔 Start set 3")
        XCTAssertNil(try XCTUnwrap(Message(json: wire(["id": "2", "from": "agent", "text": "plain"]))).alert)
    }

    func testAnAlertSoundsOnlyWithinAMinuteOfItsTime() {
        var alert = Message(id: "1", topic: "t1", from: .agent, ts: 1_000_000, text: "Back to work")
        alert.alert = .chime
        let sent = alert.date
        XCTAssertEqual(alert.liveAlert(at: sent), .chime)
        XCTAssertEqual(alert.liveAlert(at: sent.addingTimeInterval(60)), .chime)
        XCTAssertNil(alert.liveAlert(at: sent.addingTimeInterval(61)), "a late catch-up stays silent")
        var history = alert
        history.history = true
        XCTAssertNil(history.liveAlert(at: sent))
        var owner = alert
        owner.from = .owner
        XCTAssertNil(owner.liveAlert(at: sent))
    }

    func testOnlyLiveAlertEventsArrive() {
        var state = ChatState()
        let fields: [String: JSON] = ["id": "10", "topic": "t1", "from": "agent", "text": "Rest is over", "alert": "bell"]
        // A snapshot or transcript history never arrives as new.
        XCTAssertEqual(
            state.apply([
                "type": "snapshot", "epoch": "e1", "seq": 1, "groups": [], "topics": [topic("t1", "coach", "idle")],
                "messages": [wire(fields)], "root_read": "0", "queues": [],
            ]), [.resynced])
        var history = fields
        history["id"] = "11"
        history["history"] = true
        XCTAssertEqual(state.apply(["type": "messages", "seq": 2, "messages": [wire(history)]]), [])
        var live = fields
        live["id"] = "12"
        let effects = state.apply(messageEvent(3, live))
        guard case .incoming(let message)? = effects.first else { return XCTFail("\(effects)") }
        XCTAssertEqual(message.alert, .bell)
        // The same alert again, as an edit or a repeat, is not new.
        XCTAssertEqual(state.apply(messageEvent(4, live)), [])
        XCTAssertEqual(state.apply(messageEvent(5, live, type: "edit")), [])
    }
}
