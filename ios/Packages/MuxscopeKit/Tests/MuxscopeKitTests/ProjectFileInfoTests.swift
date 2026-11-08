import XCTest

@testable import MuxscopeKit

final class ProjectFileInfoTests: XCTestCase {
    func file(_ state: String, trusted: Bool, error: String? = nil, pending: Int = 0, folder: String = "/src/a", project: String = "a") -> ProjectFile {
        var json: [String: JSON] = ["folder": .string(folder), "project": .string(project), "state": .string(state), "trusted": .bool(trusted)]
        if let error { json["error"] = .string(error) }
        json["pending"] = .array((0..<pending).map { ["kind": "schedule", "id": .string("s\($0)")] })
        return ProjectFiles(json: ["files": [.object(json)]]).files[0]
    }

    /// Trust first, then a broken file, then approvals; a trusted or missing file needs nothing.
    func testNeedOrder() {
        XCTAssertEqual(file("untrusted", trusted: false).need, .trust)
        XCTAssertEqual(file("untrusted", trusted: false, error: "bad").need, .invalid)
        XCTAssertEqual(file("invalid", trusted: true, error: "bad").need, .invalid)
        XCTAssertEqual(file("trusted", trusted: true, pending: 2).need, .approval)
        XCTAssertNil(file("trusted", trusted: true).need)
        XCTAssertNil(file("missing", trusted: true).need)
        let files = ProjectFiles(files: [
            file("trusted", trusted: true, pending: 1, folder: "/a/1"), file("invalid", trusted: true, error: "x", folder: "/a/2"),
            file("untrusted", trusted: false, folder: "/a/3"), file("trusted", trusted: true, folder: "/b", project: "b"),
        ])
        XCTAssertEqual(files.need(project: "a"), .trust)
        XCTAssertNil(files.need(project: "b"))
        XCTAssertNil(files.need(project: "none"))
        XCTAssertEqual(FileNeed.trust.tag, "trust?")
        XCTAssertEqual(FileNeed.invalid.tag, "toml invalid")
        XCTAssertEqual(FileNeed.approval.tag, "approve?")
    }

    func testStateLine() {
        XCTAssertEqual(file("untrusted", trusted: false).stateLine, "Waiting for trust")
        XCTAssertEqual(file("untrusted", trusted: false, error: "x").stateLine, "Invalid")
        XCTAssertEqual(file("missing", trusted: true).stateLine, "Missing")
        XCTAssertEqual(file("trusted", trusted: true, pending: 2).stateLine, "Trusted · 2 awaiting approval")
    }

    /// Open while the file needs the owner, folded otherwise, until the owner toggles it; kept by folder.
    func testFoldsDefaultAndRemembered() {
        let waiting = file("untrusted", trusted: false, folder: "/w")
        let trusted = file("trusted", trusted: true, folder: "/t")
        var folds = FileFolds()
        XCTAssertFalse(folds.folded(waiting))
        XCTAssertTrue(folds.folded(trusted))
        folds.toggle(waiting)
        folds.toggle(trusted)
        XCTAssertTrue(folds.folded(waiting))
        XCTAssertFalse(folds.folded(trusted))
        let kept = FileFolds(folds.raw)
        XCTAssertEqual(kept, folds)
        XCTAssertEqual(kept.raw, "+/t\n-/w")
        // A choice wins over the file's need changing.
        XCTAssertFalse(kept.folded(file("trusted", trusted: true, folder: "/t")))
        XCTAssertEqual(FileFolds("junk\n-/x").choices, ["/x": true])
    }

    func testCronInWords() {
        XCTAssertEqual(CronWords.describe("30 10 * * *"), "Daily at 10:30")
        XCTAssertEqual(CronWords.describe("0 9 * * 1-5"), "Weekdays at 09:00")
        XCTAssertEqual(CronWords.describe("0 9 * * 1"), "Every Monday at 09:00")
        XCTAssertEqual(CronWords.describe("0 9 * * 1,3,7"), "Every Monday, Wednesday, Sunday at 09:00")
        XCTAssertEqual(CronWords.describe("0 8 1 * *"), "Monthly on day 1 at 08:00")
        XCTAssertEqual(CronWords.describe("*/15 * * * *"), "Every 15 minutes")
        XCTAssertEqual(CronWords.describe("0 * * * *"), "Hourly")
        XCTAssertEqual(CronWords.describe("5 * * * *"), "Hourly at :05")
        XCTAssertNil(CronWords.describe("0 9 1 1 *"))
        XCTAssertNil(CronWords.describe("0 9-17 * * *"))
        XCTAssertNil(CronWords.describe("0 9 * *"))
    }

    func testScheduleWhenAndTarget() {
        let athens = WireFileSchedule(id: "a", cron: "30 10 * * *", at: nil, timezone: "Europe/Athens", agent: "lead", provider: "claude", reuse: nil, cwd: nil)
        XCTAssertEqual(athens.when, "Daily at 10:30, Europe/Athens (30 10 * * *)")
        let utc = WireFileSchedule(id: "b", cron: "0 3 * * *", at: nil, timezone: nil, agent: nil, provider: "codex", reuse: true, cwd: "/src")
        XCTAssertEqual(utc.when, "Daily at 03:00, UTC (0 3 * * *)")
        XCTAssertEqual(utc.target, "codex, the same agent each run")
        let odd = WireFileSchedule(id: "c", cron: "0 9-17 * * *", at: nil, timezone: nil, agent: nil, provider: "omp", reuse: nil, cwd: nil)
        XCTAssertEqual(odd.when, "Cron 0 9-17 * * *, UTC")
        XCTAssertEqual(odd.target, "omp, a new agent each run")
        let once = WireFileSchedule(id: "d", cron: nil, at: "2026-12-01T09:00:00+02:00", timezone: nil, agent: nil, provider: "omp", reuse: nil, cwd: nil)
        XCTAssertEqual(once.when, "Once at 2026-12-01T09:00:00+02:00")
        let hand = WireFileSchedule(id: "e", cron: nil, at: nil, timezone: nil, agent: nil, provider: "omp", reuse: nil, cwd: nil)
        XCTAssertEqual(hand.when, "Run by hand or webhook only")
        let lead = ProjectFile(wire: WireProjectFile(
            folder: "/s", project: "s", hash: nil, state: .trusted, trusted: true, error: nil,
            agents: [WireDeclaredAgent(id: "lead", name: "Lead", state: .running, reason: nil, conversation_key: nil, manager: nil, provider: "claude", model: nil, effort: nil, manages: nil)],
            schedules: [athens], pending: nil))
        XCTAssertEqual(lead.target(athens), "Prompts agent Lead")
    }
}
