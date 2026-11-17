import Foundation
import XCTest

@testable import VendettaKit

/// Replays fixtures/app/progress-plan.json, which the server builds: the Progress types decode as the spec writes
/// them, and the chat state keeps each chat's strip, cards, updates, and the
/// owner's item replies.
final class ProgressFixturesTests: XCTestCase {
    static let directory = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().appendingPathComponent("../../../../../fixtures/app").standardized

    /// The fixture whole, or its `plan` for "plan.json".
    func fixture(_ name: String) throws -> JSON {
        let whole = try JSON.parse(
            String(contentsOf: Self.directory.appendingPathComponent("progress-plan.json"), encoding: .utf8))
        return name == "plan.json" ? whole["plan"] : whole
    }

    func decode<T: Decodable>(_ type: T.Type, _ json: JSON) throws -> T {
        try JSONDecoder().decode(type, from: Data(json.serialized().utf8))
    }

    func testPlanDecodes() throws {
        let plan = try fixture("plan.json")
        let progress = try decode(WireProgress.self, plan["progress"])
        XCTAssertEqual(progress.id, "p-7f3a")
        XCTAssertEqual(progress.rev, 2)
        XCTAssertEqual(progress.summary.done, 1)
        XCTAssertEqual(progress.summary.total, 5)
        XCTAssertEqual(progress.summary.now?.text, "Tests for expired tokens")
        XCTAssertEqual(progress.summary.next?.text, "Update the auth docs")
        XCTAssertEqual(progress.summary.last_done?.id, "1")
        let items = progress.phases.flatMap(\.items)
        XCTAssertEqual(items.map(\.id), ["1", "2", "3", "4", "5"])
        XCTAssertEqual(items.map(\.status), [.done, .active, .pending, .pending, .pending])
        // A reply's link carries its chat and anchor; a change its page.
        XCTAssertEqual(items[0].link?.topic, "t-login")
        XCTAssertEqual(items[0].link?.anchor, "fb7a19ec09d7f2c1")
        XCTAssertEqual(items[0].change, "vendetta://page/diff/change-ab12cd34")
        XCTAssertNil(items[3].link)
        XCTAssertNil(items[3].change)

        let done = try decode(WireProgress.self, plan["all_done"]["progress"])
        XCTAssertEqual(done.summary.done, done.summary.total)
        XCTAssertNil(done.summary.now)
        XCTAssertNil(done.summary.next)
        XCTAssertNotNil(done.summary.last_done)
    }

    func testFramesReplay() throws {
        let frames = try fixture("frames.json")
        var state = ChatState()
        var seq = 10.0
        _ = state.apply([
            "type": "snapshot", "epoch": "e", "seq": .number(seq), "groups": [],
            "topics": [[
                "id": "t-lead", "title": "Release lead", "state": "running", "group": "g", "master": false, "manager": false,
                "read": "0", "created_ms": 0, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false,
            ]],
            "messages": [], "root_read": "0", "queues": [], "progress": frames["snapshot_progress"],
        ])
        let held = try decode(WireProgress.self, frames["snapshot_progress"][0]["progress"])
        XCTAssertEqual(state.progress["t-lead"], held, "the snapshot's progress")
        // The steps run from a chat with no plan yet: a new snapshot replaces every chat's.
        seq += 1
        _ = state.apply([
            "type": "snapshot", "epoch": "e", "seq": .number(seq), "groups": [], "topics": [], "messages": [],
            "root_read": "0", "queues": [], "progress": [],
        ])
        XCTAssertNil(state.progress["t-lead"], "a snapshot without it")

        func apply(_ frame: JSON) {
            seq += 1
            guard case .object(var object) = frame else { return }
            if object["seq"] == nil { object["seq"] = .number(seq) }
            _ = state.apply(.object(object))
        }

        for (index, step) in (frames["steps"].array ?? []).enumerated() {
            let note = "step \(index): \(step["note"].string ?? "")"
            for frame in step["frames"].array ?? [] { apply(frame) }
            for frame in step["frames"].array ?? [] where frame["type"] == "message" || frame["type"] == "edit" {
                let wire = frame["message"]
                let message = try XCTUnwrap(state.find("t-lead", id: wire["id"].string ?? ""), note)
                switch wire["format"].string {
                case "progress_card":
                    XCTAssertEqual(message.format, .progressCard, note)
                    XCTAssertEqual(message.progress, try decode(WireProgress.self, wire["progress"]), note)
                case "progress_update":
                    XCTAssertEqual(message.format, .progressUpdate, note)
                    XCTAssertEqual(message.progressUpdate, try decode(WireProgressUpdate.self, wire["progress_update"]), note)
                default:
                    if !wire["progress_item"].isNull {
                        XCTAssertEqual(message.progressItem, try decode(WireProgressItemRef.self, wire["progress_item"]), note)
                    }
                }
            }
            // What the collapsed strip shows after the step.
            if case .object(let strip) = step["strip"] {
                let progress = try XCTUnwrap(state.progress["t-lead"], note)
                XCTAssertEqual(Double(progress.summary.done), strip["done"]?.number, note)
                XCTAssertEqual(Double(progress.summary.total), strip["total"]?.number, note)
                XCTAssertEqual(progress.summary.now?.text, strip["now"]?.string, note)
                XCTAssertEqual(progress.summary.next?.text, strip["next"]?.string, note)
                if let last = strip["last_done"]?.string { XCTAssertEqual(progress.summary.last_done?.text, last, note) }
            }
            if step["frames"][0]["type"] == "agent_progress", step["frames"][0]["progress"].isNull {
                XCTAssertNil(state.progress["t-lead"], "\(note): the strip goes")
            }
        }
    }

    /// A plan's older revision, arriving late, changes nothing; a new plan replaces it whatever its rev.
    func testOlderRevisionIgnored() throws {
        let frames = try fixture("frames.json")
        let steps = frames["steps"].array ?? []
        var state = ChatState()
        _ = state.apply([
            "type": "snapshot", "epoch": "e", "seq": 10, "groups": [], "topics": [], "messages": [], "root_read": "0",
            "queues": [], "progress": frames["snapshot_progress"],
        ])
        let created = steps[0]["frames"][0]
        var stale = created
        if case .object(var object) = stale { object["seq"] = 11; stale = .object(object) }
        _ = state.apply(stale)
        XCTAssertEqual(state.progress["t-lead"]?.rev, 2, "rev 1 after rev 2 changes nothing")

        guard case .object(var replaced) = created, case .object(var plan) = replaced["progress"] else { return XCTFail() }
        plan["id"] = "p-new"
        replaced["progress"] = .object(plan)
        replaced["seq"] = 12
        _ = state.apply(.object(replaced))
        XCTAssertEqual(state.progress["t-lead"]?.id, "p-new", "a new plan replaces the held one")
        XCTAssertEqual(state.progress["t-lead"]?.rev, 1)
    }
}
