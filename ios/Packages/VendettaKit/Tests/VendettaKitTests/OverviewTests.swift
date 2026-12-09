import XCTest

@testable import VendettaKit

final class OverviewTests: XCTestCase {
    func agent(_ state: String) -> JSON {
        [
            "id": "a", "title": "A", "provider": "codex", "project": "p", "state": .string(state), "detail": "",
            "updated_ms": 1, "conversation_key": "k", "kept": false, "muted": false, "ephemeral": false,
        ]
    }

    func testReadsAnAgentCardsAgent() throws {
        let asking = try agent("approval").decode(WireOverviewAgent.self)
        XCTAssertEqual(asking.state, .approval)
        XCTAssertNil(asking.peek)
        guard case .object(var working) = agent("running") else { return XCTFail("an object") }
        working["peek"] = [["owner": true, "response": false, "text": "Fix it", "ts_ms": 1]]
        XCTAssertEqual(
            try JSON.object(working).decode(WireOverviewAgent.self).peek, [WireOverviewMessage(owner: true, response: false, text: "Fix it", ts_ms: 1)])
    }

    func testReadsTimesBrieflyInTheGivenZone() throws {
        let utc = try XCTUnwrap(TimeZone(identifier: "UTC"))
        let now = Date(timeIntervalSince1970: 1_793_088_000)  // 2026-10-27T08:00:00Z
        let ms = { (seconds: TimeInterval) in Int64((now.timeIntervalSince1970 + seconds) * 1000) }
        XCTAssertEqual(Overview.ago(0, now: now), "")
        XCTAssertEqual(Overview.ago(ms(-300), now: now), "5m")
        XCTAssertEqual(Overview.ago(ms(-3 * 3600), now: now), "3h")
        XCTAssertEqual(Overview.when(ms(5400), now: now, zone: utc), "09:30 · in 1h")
        XCTAssertEqual(Overview.when(ms(86_400 + 5400), now: now, zone: utc), "tomorrow 09:30")
        XCTAssertEqual(Overview.when(ms(3 * 86_400 + 5400), now: now, zone: utc), "Fri 09:30")
        let far = Int64(4_070_943_000) * 1000  // 2099-01-01T09:30:00Z
        XCTAssertEqual(Overview.when(far, now: now, zone: utc), "1 Jan 2099 09:30")
        let task = WireOverviewTask(
            id: "t", title: "T", project: nil, due_ms: ms(6 * 3600), all_day: false, deadline: true, overdue: false)
        XCTAssertEqual(Overview.due(task, zone: utc, now: now), "14:00")
        let started = WireOverviewTask(
            id: "s", title: "S", project: nil, due_ms: ms(-5 * 86_400), all_day: true, deadline: false, overdue: false)
        XCTAssertEqual(Overview.due(started, zone: utc, now: now), "since 22 Oct")
        XCTAssertEqual(
            Overview.due(
                WireOverviewTask(id: "t", title: "T", project: nil, due_ms: nil, all_day: true, deadline: true, overdue: true),
                zone: utc), "overdue")
    }
}
