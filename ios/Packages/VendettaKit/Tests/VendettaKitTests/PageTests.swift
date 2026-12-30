import XCTest

@testable import VendettaKit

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
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": pinned([pin("log", "Log", "b1")])])
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t1"]?.pins, [PagePin(page: "log", title: "Log", blob: "b1")])
        XCTAssertEqual(saved.topics["t1"], state.topics["t1"])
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
        XCTAssertEqual(try name("file:///home/me/.local/state/vendetta/pages/2026-10-31-training-log.html"), "2026-10-31-training-log")
        XCTAssertEqual(try name("https://web.example/#/at/hub.example/view/mac~2026-10-31-training-log"), "mac~2026-10-31-training-log")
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

    func testAWebLinkIsToTheServerItNames() throws {
        let server = try XCTUnwrap(URL(string: "wss://desk.example:8743/v1"))
        func isTo(_ link: String) throws -> Bool { PageLink.isTo(server, try XCTUnwrap(URL(string: link))) }
        XCTAssertTrue(try isTo("https://desk.example:8743/?page=log"))
        XCTAssertTrue(try isTo("https://web.example/#/at/desk.example:8743/view/log"))
        XCTAssertFalse(try isTo("https://web.example/#/at/other.example:8743/view/log"))
        XCTAssertFalse(try isTo("https://web.example/#/at/desk.example/view/mac~log"), "another port is another address")
        XCTAssertFalse(try isTo("https://desk.example:8743/#/at/other.example:8743/view/log"))
        XCTAssertFalse(try isTo("https://desk.example/?page=log"))
        XCTAssertFalse(try isTo("http://desk.example:8743/?page=log"))
        XCTAssertFalse(try isTo("https://web.example/?page=log"))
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
        XCTAssertEqual(PageReply(state.replies(after: "200", in: "t1")), .reply(state.find("t1", id: "400")!))
        XCTAssertEqual(state.replies(after: "200", in: "t1").map(\.id), ["300", "350", "400"])
        XCTAssertEqual(state.replies(after: "missing", in: "t1"), [])
    }

    func testAlertsComeFromTheWire() throws {
        let alarm = wire(["id": "1", "topic": "t1", "from": "agent", "ts": 1_000_000, "text": "Start set 3", "alert": "alarm"])
        let message = try XCTUnwrap(Message(json: alarm))
        XCTAssertEqual(message.alert, .alarm)
        XCTAssertEqual(message.alert?.file, "alert-alarm")
        XCTAssertEqual(preview(alarm), "🔔 Start set 3")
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
            ]), [.connected, .resynced])
        var history = fields
        history["id"] = "11"
        history["history"] = true
        XCTAssertEqual(state.apply(["type": "message", "seq": 2, "message": wire(history)]), [])
        var live = fields
        live["id"] = "12"
        let effects = state.apply(messageEvent(3, live))
        guard case .incoming(let message)? = effects.first else { return XCTFail("\(effects)") }
        XCTAssertEqual(message.alert, .bell)
        XCTAssertEqual(effects, [.incoming(message), .alerted(message)])
        // The same alert again, as an edit or a repeat, is not new.
        XCTAssertEqual(state.apply(messageEvent(4, live)), [])
        XCTAssertEqual(state.apply(messageEvent(5, live, type: "edit")), [])
    }

    // MARK: page_view

    func testAPageViewRouteOpensAPagesFolderPageWithItsChat() throws {
        let on = try XCTUnwrap(UiOn(["navigate": ["page_view": ["page": "gym-log-3f9a1c", "topic": "t7"]]]))
        XCTAssertEqual(on, .navigate("page_view", ["page": "gym-log-3f9a1c", "topic": "t7"]))
        guard case .navigate(_, let fields) = on else { return XCTFail("not a route") }
        XCTAssertEqual(PageView(fields: fields), PageView(page: "gym-log-3f9a1c", topic: "t7"))
        // A preview's flag is no text, so the kit reads it.
        let preview = try XCTUnwrap(UiOn(["navigate": ["page_view": ["page": "preview-vendetta-gym-log", "preview": true]]]))
        guard case .navigate(_, let previewFields) = preview else { return XCTFail("not a route") }
        XCTAssertEqual(PageView(fields: previewFields), PageView(page: "preview-vendetta-gym-log", preview: true))
        // No page, or a name no page has, skips the node.
        XCTAssertNil(UiOn(["navigate": ["page_view": [:]]]))
        XCTAssertNil(UiOn(["navigate": ["page_view": ["page": "../escape"]]]))
    }

    func testPageRequestsOpenWatchAndUnwatchByNameOrBlob() {
        XCTAssertEqual(PageAction.open(page: "log").fields, ["type": "page", "action": "open", "args": ["page": "log"]])
        XCTAssertEqual(PageAction.open(page: "log", topic: "t1").fields, ["type": "page", "action": "open", "args": ["page": "log", "topic": "t1"]])
        XCTAssertEqual(PageAction.watch(blob: "b1").fields, ["type": "page", "action": "watch", "args": ["blob": "b1"]])
        XCTAssertEqual(PageAction.unwatch(page: "log").fields, ["type": "page", "action": "unwatch", "args": ["page": "log"]])
        XCTAssertEqual(PageView.Opened(["blob": "b2", "title": "Gym log", "topic": .null], name: "log"),
                       PageView.Opened(["blob": "b2", "title": "Gym log"], name: "log"))
        XCTAssertEqual(PageView.Opened(["blob": "b2", "topic": ""], name: "2026-10-31-gym-log")?.title, "Gym log")
        XCTAssertNil(PageView.Opened(["blob": "b2", "topic": ""], name: "log")?.topic, "an empty chat is none")
        XCTAssertNil(PageView.Opened(["title": "No blob"], name: "log"))
    }

    func testAnInstanceIsAPageAPluginPageOpensAndSaveAsAppAsksItsAgent() {
        let nodes: [String: JSON] = [
            "u:gym": ["kind": "row", "on": ["navigate": ["page_view": ["page": "gym-log-3f9a1c"]]]],
            "u:list": ["kind": "row", "actions": [["label": "Open", "on": ["navigate": ["page_view": ["page": "checklist-1"]]]]]],
        ]
        XCTAssertTrue(PageView.opens(nodes, page: "gym-log-3f9a1c"))
        XCTAssertTrue(PageView.opens(nodes, page: "checklist-1"))
        XCTAssertFalse(PageView.opens(nodes, page: "2026-10-31-training-log"))
        XCTAssertEqual(
            PageView.saveAsAppDraft(title: "Training log", page: "2026-10-31-training-log"),
            #"Save the page "Training log" (2026-10-31-training-log) as an app in my marketplace: run "vendetta apps add --from-page 2026-10-31-training-log", fill its agent notes, and check it."#)
    }
}

/// Agents' timers: a countdown that rings by an edit, or is cancelled.
final class TimerTests: XCTestCase {
    func timer(_ id: String, _ state: String, ends: Int64, alert: String? = nil, history: Bool = false) -> [String: JSON] {
        var fields: [String: JSON] = [
            "id": .string(id), "topic": "t1", "from": "agent", "ts": 1_000_000, "text": "Rest before set 4",
            "timer": ["id": "a1", "ends_ms": .number(Double(ends)), "state": .string(state)],
        ]
        if let alert { fields["alert"] = .string(alert) }
        if history { fields["history"] = true }
        return fields
    }

    func testTimersComeFromTheWire() throws {
        let message = try XCTUnwrap(Message(json: wire(timer("1", "running", ends: 1_090_000))))
        XCTAssertEqual(message.timer, AgentTimer(id: "a1", endsMs: 1_090_000, state: .running))
        XCTAssertNil(message.alert)
        XCTAssertEqual(preview(wire(timer("1", "running", ends: 1_090_000))), "⏱ Rest before set 4")
        let done = try XCTUnwrap(Message(json: wire(timer("1", "done", ends: 1_090_000, alert: "chime"))))
        XCTAssertEqual(done.timer?.state, .done)
        XCTAssertEqual(preview(wire(timer("1", "done", ends: 1_090_000, alert: "chime"))), "🔔 Rest before set 4")
        // A timer without text still shows.
        var untitled = timer("2", "running", ends: 1_090_000)
        untitled["text"] = ""
        XCTAssertFalse(try XCTUnwrap(Message(json: wire(untitled))).isBlank)
    }

    func testTheCountdownReadsMinutesThenHours() {
        let timer = AgentTimer(id: "a", endsMs: 100_000, state: .running)
        let ends = timer.ends
        XCTAssertEqual(timer.remaining(at: ends.addingTimeInterval(-90)), 90)
        XCTAssertEqual(timer.remaining(at: ends.addingTimeInterval(-0.2)), 1, "rounds up until due")
        XCTAssertEqual(timer.remaining(at: ends.addingTimeInterval(5)), 0)
        XCTAssertEqual(AgentTimer.clock(90), "1:30")
        XCTAssertEqual(AgentTimer.clock(5), "0:05")
        XCTAssertEqual(AgentTimer.clock(3599), "59:59")
        XCTAssertEqual(AgentTimer.clock(3600), "1:00:00")
        XCTAssertEqual(AgentTimer.clock(36_061), "10:01:01")
        XCTAssertEqual(AgentTimer.widest(90), "0:00")
        XCTAssertEqual(AgentTimer.widest(600), "00:00")
        XCTAssertEqual(AgentTimer.widest(7200), "0:00:00")
        let start = ends.addingTimeInterval(-100)
        XCTAssertEqual(timer.elapsed(at: start, since: start), 0)
        XCTAssertEqual(timer.elapsed(at: ends.addingTimeInterval(-25), since: start), 0.75, accuracy: 0.0001)
        XCTAssertEqual(timer.elapsed(at: ends.addingTimeInterval(9), since: start), 1)
    }

    func testATimerRingsWhenAnEditFirstBringsItsAlert() throws {
        var state = ChatState()
        let ends: Int64 = 1_090_000
        // Set: a quiet new message, no alert.
        let running = timer("100", "running", ends: ends)
        let effects = state.apply(messageEvent(1, running))
        XCTAssertEqual(effects.count, 1)
        guard case .incoming = effects.first else { return XCTFail("\(effects)") }
        // Due: the edit that brings the alert rings, measured from the end.
        let edit = state.apply(messageEvent(2, timer("100", "done", ends: ends, alert: "alarm"), type: "edit"))
        guard case .alerted(let rung)? = edit.first else { return XCTFail("\(edit)") }
        let due = Date(timeIntervalSince1970: TimeInterval(ends) / 1000)
        XCTAssertEqual(rung.liveAlert(at: due.addingTimeInterval(30)), .alarm)
        XCTAssertNil(rung.liveAlert(at: due.addingTimeInterval(61)))
        XCTAssertEqual(state.find("t1", id: "100")?.timer?.state, .done)
        // Edited again, it is still the same alert.
        XCTAssertEqual(state.apply(messageEvent(3, timer("100", "done", ends: ends, alert: "alarm"), type: "edit")), [])
        // Cancelled, nothing sounds.
        _ = state.apply(messageEvent(4, timer("200", "running", ends: ends)))
        XCTAssertEqual(state.apply(messageEvent(5, timer("200", "cancelled", ends: ends), type: "edit")), [])
        XCTAssertEqual(state.find("t1", id: "200")?.timer?.state, .cancelled)
    }

    func testRungTimersInSnapshotsHistoryOrCatchUpStayQuietOrSoundAsNew() throws {
        var state = ChatState()
        let ends: Int64 = 1_090_000
        XCTAssertEqual(
            state.apply([
                "type": "snapshot", "epoch": "e1", "seq": 1, "groups": [], "topics": [topic("t1", "coach", "idle")],
                "messages": [wire(timer("100", "done", ends: ends, alert: "bell"))], "root_read": "0", "queues": [],
            ]), [.connected, .resynced])
        XCTAssertEqual(state.apply(["type": "message", "seq": 2, "message": wire(timer("101", "done", ends: ends, alert: "bell", history: true))]), [])
        // A catch-up batch keeps a new timer's first place with its last content.
        let batch = state.apply(["type": "events", "seq": 4, "events": [messageEvent(3, timer("102", "done", ends: ends, alert: "bell"))]])
        XCTAssertEqual(batch.count, 2)
        guard case .alerted(let rung)? = batch.last else { return XCTFail("\(batch)") }
        XCTAssertEqual(rung.id, "102")
    }

    func testCancellingNamesTheTimer() {
        XCTAssertEqual(JSON.object(TimerAction.cancel(id: "a1").fields), ["type": "timer", "action": "cancel", "id": "a1"])
        var state = ChatState()
        XCTAssertEqual(
            state.apply(["type": "timer_result", "request": "r1", "ok": true]), [.result(RequestResult(request: "r1", ok: true))])
        XCTAssertEqual(
            state.apply(["type": "timer_result", "request": "r2", "ok": false, "message": "Already rang"]),
            [.result(RequestResult(request: "r2", ok: false, message: "Already rang"))])
    }

    func testAPagesViewerLooksPastTimers() {
        var set = Message(id: "2", topic: "t1", from: .agent, ts: 2, text: "Rest 90 s")
        set.timer = AgentTimer(id: "a", endsMs: 92_000, state: .running)
        let reply = Message(id: "1", topic: "t1", from: .agent, ts: 1, text: "Logged.", format: .markdown)
        XCTAssertEqual(PageReply([reply, set]), .reply(reply))
    }

}

/// Replays fixtures/kit/page_links.json: what the kit reads, and the two
/// readers kept here because they run per chat row (a page's title from its
/// name, a page's pin) read the same.
final class PageLinkFixtureTests: XCTestCase {
    func testPagesReadAsTheKitReadsThem() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/page_links.json").standardized
        let cases = try JSON.parse(String(contentsOf: url, encoding: .utf8)).array ?? []
        XCTAssertFalse(cases.isEmpty)
        for c in cases {
            let input = c["in"], out = c["out"], why = c["why"].string ?? ""
            switch c["read"].string {
            case "link":
                XCTAssertEqual(URL(string: input.string ?? "").flatMap(PageLink.name), out.string, why)
            case "title" where (input["html"].string ?? "").isEmpty:
                XCTAssertEqual(PageLink.title(input["file_name"].string ?? ""), out.string, why)
            case "opened":
                let opened = PageView.Opened(input["value"], name: input["name"].string ?? "")
                XCTAssertEqual(opened?.blob, out["blob"].string, why)
                XCTAssertEqual(opened?.title, out["title"].string, why)
                XCTAssertEqual(opened?.topic, out["topic"].string, why)
                XCTAssertEqual(opened?.note, out["note"].string, why)
            case "pin":
                let pins = (input["pins"].array ?? []).map { PagePin(page: $0["page"].string ?? "", title: "", blob: $0["blob"].string ?? "") }
                let file = input["file_name"].string ?? ""
                let blob = Blob(id: input["blob"].string ?? "", mime: "text/html", size: 1, fileName: file.isEmpty ? nil : file)
                let topic = Topic(id: "t", title: "t", pins: pins)
                XCTAssertEqual(topic.pin(for: blob).flatMap { pin in pins.firstIndex(of: pin) }, out.int, why)
            default: continue
            }
        }
    }
}

/// A conversation link's hash is the same wherever its conversation is seen from.
final class ConversationLinkFixtureTests: XCTestCase {
    func testEveryPlaceHashesAConversationAlike() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/conversation_links.json").standardized
        let links = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        let seen = links["seen"].array ?? []
        XCTAssertFalse(seen.isEmpty)
        for place in seen {
            XCTAssertEqual(conversationHash(key: place["key"].string ?? ""), links["hash"].string, place["at"].string ?? "")
        }
        for key in links["others"].array ?? [] {
            XCTAssertNotEqual(conversationHash(key: key.string ?? ""), links["hash"].string, key.string ?? "")
        }
    }
}
