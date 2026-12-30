import Foundation
import XCTest

@testable import VendettaKit

/// An agent whose ended turn left background work running: running, said as
/// background work since the turn ended, never a turn's timer.
final class BackgroundWorkTests: XCTestCase {
    let minute: Int64 = 60_000
    let now = Date(timeIntervalSince1970: 1_800_000_000)
    var nowMs: Int64 { Int64(now.timeIntervalSince1970 * 1000) }

    func topic(_ fields: [String: JSON] = [:]) -> JSON {
        var topic: [String: JSON] = [
            "id": "t1", "title": "api", "state": "running", "group": "g", "master": false, "manager": false, "read": "0",
            "created_ms": 0, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false,
        ]
        for (key, value) in fields { topic[key] = value }
        return .object(topic)
    }

    func chat(_ fields: [String: JSON] = [:]) -> Topic { Topic(wire: try! topic(fields).decode(WireTopic.self)) }

    func testATopicCarriesItsJobsAndTurnEndOnlyWhileRunning() {
        let since = nowMs - 12 * minute
        let work: JSON = ["jobs": 2, "since_ms": .number(Double(since))]
        XCTAssertEqual(chat(["background": work]).background, WireTopicBackground(jobs: 2, since_ms: since))
        XCTAssertNil(chat().background)
        XCTAssertNil(chat(["state": "idle", "background": work]).background)
    }

    func testATopicEventCarriesItThroughTheKitAndASavedStateKeepsIt() throws {
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["background": ["jobs": 1, "since_ms": 5_000]])])
        XCTAssertEqual(state.topics["t1"]?.background, WireTopicBackground(jobs: 1, since_ms: 5_000))
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t1"]?.background, WireTopicBackground(jobs: 1, since_ms: 5_000))
    }

    func testATopicCarriesTheJobsItsAgentRunsWhateverItsState() throws {
        XCTAssertEqual(chat(["running_jobs": 3]).runningJobs, 3)
        XCTAssertEqual(chat(["state": "idle", "running_jobs": 1]).runningJobs, 1)
        XCTAssertEqual(chat().runningJobs, 0)
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["state": "idle", "running_jobs": 1])])
        XCTAssertEqual(state.topics["t1"]?.runningJobs, 1)
        XCTAssertNil(state.topics["t1"]?.background)
        XCTAssertEqual(jobsLabel(count: 1), "1 background job")
    }

    func testATopicCarriesItsTurnStartOnlyWhileItRunsATurn() throws {
        let started: JSON = .number(Double(nowMs - 15 * minute))
        XCTAssertEqual(chat(["turn_started_ms": started]).turnStartedMs, nowMs - 15 * minute)
        XCTAssertNil(chat(["state": "idle", "turn_started_ms": started]).turnStartedMs)
        XCTAssertNil(chat(["background": ["jobs": 1, "since_ms": 5_000], "turn_started_ms": started]).turnStartedMs)
        // Through the kit, and kept by a saved state: a resumed connection sends only what changed.
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["turn_started_ms": 4_000])])
        XCTAssertEqual(state.topics["t1"]?.turnStartedMs, 4_000)
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t1"]?.turnStartedMs, 4_000)
    }

    func testItSaysItsJobsAndTheTimeSinceItsTurnEnded() {
        XCTAssertEqual(
            Spans.background(WireTopicBackground(jobs: 2, since_ms: nowMs - 12 * minute), now: now),
            "Background · 2 jobs · 12m")
        XCTAssertEqual(
            Spans.background(WireTopicBackground(jobs: 1, since_ms: nowMs - 10_000), now: now),
            "Background · 1 job · just now")
        XCTAssertEqual(Spans.background(WireTopicBackground(jobs: 0, since_ms: 0), now: now), "Background")
    }

    /// The line's ticks fill the kit's words here: once a count of jobs was
    /// worded, no tick asks the kit anything.
    func testItsTicksAskTheKitNothing() {
        let work = WireTopicBackground(jobs: 3, since_ms: nowMs - 12 * minute)
        _ = Spans.background(work, now: now)
        KitCalls.counting = true
        defer { KitCalls.counting = false }
        let before = KitCalls.count
        for tick in 0..<240 {
            _ = Spans.background(work, now: now.addingTimeInterval(Double(tick) * 15))
        }
        XCTAssertEqual(KitCalls.count - before, 0)
        XCTAssertEqual(Spans.background(work, now: now.addingTimeInterval(3600)), "Background · 3 jobs · 1h")
    }
}
