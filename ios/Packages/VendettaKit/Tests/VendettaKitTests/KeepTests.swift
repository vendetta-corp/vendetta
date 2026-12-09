import Foundation
import XCTest

@testable import VendettaKit

final class KeepTests: XCTestCase {
    let now = Date(timeIntervalSince1970: 1_793_000_000)
    var nowMs: Int64 { Int64(now.timeIntervalSince1970 * 1000) }
    let hour: Int64 = 3_600_000

    func topic(_ fields: [String: JSON] = [:]) -> JSON {
        var topic: [String: JSON] = [
            "id": "t1", "title": "coach", "state": "exited", "group": "g", "master": false, "manager": false, "read": "0",
            "created_ms": 0, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false,
        ]
        for (key, value) in fields { topic[key] = value }
        return .object(topic)
    }

    func entry(_ fields: [String: JSON] = [:]) -> WireHistoryEntry {
        var entry: [String: JSON] = [
            "id": "h1", "title": "coach", "provider": "claude", "project": "peak-coach", "state": "exited",
            "updated_ms": 0, "topic": "t1", "conversation_key": "k1", "kept": false, "muted": false, "ephemeral": false,
        ]
        for (key, value) in fields { entry[key] = value }
        return try! JSON.object(entry).decode(WireHistoryEntry.self)
    }

    func chat(_ fields: [String: JSON] = [:]) -> Topic { Topic(wire: try! topic(fields).decode(WireTopic.self)) }

    func testAChatCarriesItsKeepAndWhenAStoppedOneIsDeleted() throws {
        let going = chat(["deletes_ms": .number(Double(nowMs + 50 * hour))])
        XCTAssertFalse(going.kept)
        XCTAssertEqual(going.deletesMs, nowMs + 50 * hour)
        XCTAssertTrue(chat(["kept": true, "ephemeral": false]).kept)
        // Only a stopped chat that is not kept is ever deleted.
        XCTAssertNil(chat(["kept": true, "ephemeral": false, "deletes_ms": .number(Double(nowMs))]).deletesMs)
        XCTAssertNil(chat(["state": "idle", "deletes_ms": .number(Double(nowMs))]).deletesMs)
        // Through a topic event, and saved with the chat.
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["kept": true, "ephemeral": false])])
        XCTAssertEqual(state.topics["t1"]?.kept, true)
        _ = state.apply(["type": "topic", "seq": 2, "topic": topic(["deletes_ms": .number(Double(nowMs + hour))])])
        XCTAssertEqual(state.topics["t1"]?.kept, false)
        XCTAssertEqual(state.topics["t1"]?.deletesMs, nowMs + hour)
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t1"], state.topics["t1"])
        // A chat saved before keeping existed is not kept.
        let old = try JSONDecoder().decode(
            Topic.self, from: Data(#"{"id":"t","title":"a","state":"idle","master":false,"read":0,"createdMs":0}"#.utf8))
        XCTAssertFalse(old.kept)
        XCTAssertNil(old.deletesMs)
    }

    func testAHistoryEntryFollowsItsChatsNewerKeep() {
        let stale = HistoryEntry(wire: entry(["deletes_ms": .number(Double(nowMs + hour))]))
        XCTAssertEqual(stale.deletesMs, nowMs + hour)
        XCTAssertNil(HistoryEntry(wire: entry(["kept": true, "ephemeral": false, "deletes_ms": .number(Double(nowMs))])).deletesMs)
        XCTAssertNil(HistoryEntry(wire: entry(["state": "running", "deletes_ms": .number(Double(nowMs))])).deletesMs)
        let kept = stale.following(chat(["kept": true, "ephemeral": false]))
        XCTAssertTrue(kept.kept)
        XCTAssertNil(kept.deletesMs)
        let wasKept = HistoryEntry(wire: entry(["kept": true, "ephemeral": false]))
        let unkept = wasKept.following(chat(["deletes_ms": .number(Double(nowMs + 2 * hour))]))
        XCTAssertFalse(unkept.kept)
        XCTAssertEqual(unkept.deletesMs, nowMs + 2 * hour)
        XCTAssertNil(stale.following(chat(["state": "running"])).deletesMs)
        XCTAssertNil(stale.following(nil, resuming: true).deletesMs)
        XCTAssertEqual(stale.following(nil), stale)
    }

    /// An ephemeral chat counts down while idle, live or stopped; kept wins.
    func testAnEphemeralChatCountsDownWhileIdleLiveOrStopped() {
        let idle = chat(["state": "idle", "ephemeral": true, "deletes_ms": .number(Double(nowMs + hour))])
        XCTAssertTrue(idle.ephemeral)
        XCTAssertEqual(idle.deletesMs, nowMs + hour)
        XCTAssertNil(chat(["state": "running", "ephemeral": true]).deletesMs)
        XCTAssertFalse(chat(["ephemeral": true, "kept": true]).ephemeral)
        let listed = HistoryEntry(wire: entry(["state": "idle", "ephemeral": true, "deletes_ms": .number(Double(nowMs + hour))]))
        XCTAssertTrue(listed.ephemeral)
        XCTAssertEqual(listed.deletesMs, nowMs + hour)
        // Its chat's newer topic event wins: no longer ephemeral, nothing counts down.
        let plain = listed.following(chat(["state": "idle"]))
        XCTAssertFalse(plain.ephemeral)
        XCTAssertNil(plain.deletesMs)
        XCTAssertEqual(listed.following(idle).deletesMs, nowMs + hour)
        // The menu offers it beside keeping, never on the Master.
        let menu = ChatAction.menu(for: chat(["state": "idle"]), interrupt: false, pinned: false).flatMap { $0 }
        XCTAssertTrue(menu.contains(.ephemeral))
        XCTAssertTrue(ChatAction.menu(for: idle, interrupt: false, pinned: false).flatMap { $0 }.contains(.notEphemeral))
        XCTAssertFalse(ChatAction.menu(for: chat(["master": true]), interrupt: false, pinned: false).flatMap { $0 }.contains(.ephemeral))
    }

    func testAStaleStatusShowsWhileLiveAndIsNeverSaved() throws {
        let stale = chat(["state": "unknown", "stale_ms": .number(Double(nowMs - 3 * hour))])
        XCTAssertEqual(stale.staleMs, nowMs - 3 * hour)
        XCTAssertNil(chat(["state": "idle"]).staleMs)
        XCTAssertEqual(staleFor(stale.staleMs, now: now), "Status stale for 3h")
        XCTAssertNil(staleFor(nil, now: now))
        let saved = try JSONDecoder().decode(Topic.self, from: JSONEncoder().encode(stale))
        XCTAssertNil(saved.staleMs)
    }

    /// A Stop the agent ran on after: its chat carries when, the control counts, then offers Force stop.
    func testAStopThatRunsOnCountsThenOffersForceStop() throws {
        let since = nowMs - 7_000
        let stopping = chat(["state": "running", "stopping_ms": .number(Double(since))])
        XCTAssertEqual(stopping.stoppingMs, since)
        XCTAssertNil(chat(["state": "running"]).stoppingMs)
        // Through the engine's topic event too, and gone with the next one.
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["state": "running", "stopping_ms": .number(Double(since))])])
        XCTAssertEqual(state.topics["t1"]?.stoppingMs, since)
        let saved = try JSONDecoder().decode(Topic.self, from: JSONEncoder().encode(stopping))
        XCTAssertNil(saved.stoppingMs, "live state, never saved")
        let counting = stopControl(stopping, now: now)
        XCTAssertEqual(counting.phase, "stopping")
        XCTAssertEqual(counting.label, "Stopping 0:07")
        XCTAssertNil(counting.action)
        XCTAssertNotNil(counting.redrawInMs)
        let force = stopControl(stopping, now: now.addingTimeInterval(3))
        XCTAssertEqual(force.phase, "force_stop")
        XCTAssertEqual(force.label, "Force stop")
        XCTAssertEqual(force.action, "force_stop")
        XCTAssertTrue(force.destructive)
        _ = state.apply(["type": "topic", "seq": 2, "topic": topic(["state": "exited"])])
        XCTAssertNil(state.topics["t1"]?.stoppingMs)
        XCTAssertEqual(stopControl(state.topics["t1"], now: now).phase, "stop")
        XCTAssertEqual(stopControl(nil, now: now).action, "stop")
    }

    /// An agent on an older build: its chat carries both builds, worded with Restart beside it.
    func testAnOlderBuildIsCarriedAndWordedForRestart() throws {
        let build: JSON = ["running": "2.1.330", "installed": "2.1.331"]
        let stale = chat(["state": "idle", "stale_build": build])
        XCTAssertEqual(stale.staleBuild, WireStaleBuild(running: "2.1.330", installed: "2.1.331"))
        XCTAssertNil(chat(["state": "idle"]).staleBuild)
        // Through the engine's topic event too, and gone with the next one.
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["state": "idle", "stale_build": build])])
        XCTAssertEqual(state.topics["t1"]?.staleBuild?.running, "2.1.330")
        let saved = try JSONDecoder().decode(Topic.self, from: JSONEncoder().encode(stale))
        XCTAssertNil(saved.staleBuild, "live state, never saved")
        _ = state.apply(["type": "topic", "seq": 2, "topic": topic(["state": "idle"])])
        XCTAssertNil(state.topics["t1"]?.staleBuild)
        XCTAssertEqual(updateLabel(provider: "Claude", running: "2.1.330"), "Claude 2.1.330 · update available")
        XCTAssertEqual(updateLabel(provider: "Codex", running: nil), "Codex · update available")
        XCTAssertTrue(restartOffersForce(message: "busy: It is in a turn; nothing was restarted."))
        XCTAssertFalse(restartOffersForce(message: "Nothing was restarted."))
        XCTAssertFalse(forceRestartPrompt().isEmpty)
    }

    func testTheCountdownRoundsDownToDaysHoursOrMinutes() {
        XCTAssertNil(deletesIn(nil, now: now))
        XCTAssertEqual(deletesIn(nowMs + 72 * hour, now: now), "Deletes in 3d")
        XCTAssertEqual(deletesIn(nowMs + 71 * hour, now: now), "Deletes in 2d")
        XCTAssertEqual(deletesIn(nowMs + 24 * hour, now: now), "Deletes in 1d")
        XCTAssertEqual(deletesIn(nowMs + 24 * hour - 360_000, now: now), "Deletes in 23h")
        XCTAssertEqual(deletesIn(nowMs + hour, now: now), "Deletes in 1h")
        XCTAssertEqual(deletesIn(nowMs + 59 * 60_000, now: now), "Deletes in 59m")
        XCTAssertEqual(deletesIn(nowMs + 61_000, now: now), "Deletes in 1m")
        // Due, until the worker's next pass removes it.
        XCTAssertEqual(deletesIn(nowMs + 30_000, now: now), "Deletes soon")
        XCTAssertEqual(deletesIn(nowMs - hour, now: now), "Deletes soon")
    }

    func testKeepIsInEveryChatsMenuButTheMasters() {
        XCTAssertTrue(ChatAction.menu(for: chat(), interrupt: false, pinned: false).joined().contains(.keep))
        let kept = ChatAction.menu(for: chat(["kept": true, "ephemeral": false]), interrupt: false, pinned: false).joined()
        XCTAssertTrue(kept.contains(.unkeep))
        XCTAssertFalse(kept.contains(.keep))
        let master = Topic(id: "m", title: "Master", state: .idle, master: true)
        let actions = ChatAction.menu(for: master, interrupt: true, pinned: false).joined()
        XCTAssertFalse(actions.contains(.keep) || actions.contains(.unkeep))
        // Right after Mute, as on the web.
        let rest = ChatAction.menu(for: chat(), interrupt: false, pinned: false).last!
        XCTAssertEqual(rest.firstIndex(of: .keep), rest.firstIndex(of: .mute)! + 1)
    }
}
