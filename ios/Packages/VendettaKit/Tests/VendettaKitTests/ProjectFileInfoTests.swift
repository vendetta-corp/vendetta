import XCTest

@testable import VendettaKit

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
        XCTAssertEqual(file("untrusted", trusted: false, error: "x").stateLine, "Untrusted, invalid")
        XCTAssertEqual(file("invalid", trusted: true, error: "x").stateLine, "Invalid")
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

    /// The web client's words (web/src/kit/projectFiles.test.ts).
    func testCronInWords() {
        let cases = [
            ("30 10 * * *", "Daily at 10:30"), ("0 9 * * 1", "Mondays at 09:00"), ("0 9 * * 1-5", "Weekdays at 09:00"),
            ("0 9 * * 0,6", "Weekends at 09:00"), ("0 9 * * 1,4", "Mondays and Thursdays at 09:00"),
            ("0 9 * * 1,3,5", "Mondays, Wednesdays and Fridays at 09:00"), ("0 9 * * 0-6", "Daily at 09:00"),
            ("15 8 * * 7", "Sundays at 08:15"), ("*/15 * * * *", "Every 15 minutes"), ("*/1 * * * *", "Every minute"),
            ("* * * * *", "Every minute"), ("0 * * * *", "Hourly"), ("5 * * * *", "Hourly at :05"),
            ("0 */6 * * *", "Every 6 hours at :00"), ("0 3 1 * *", "Monthly on the 1st at 03:00"),
            ("0 3 22 * *", "Monthly on the 22nd at 03:00"), ("0 3 11 * *", "Monthly on the 11th at 03:00"),
            ("0 12 25 12 *", "Yearly on December 25 at 12:00"), ("0 9-17 * * *", "On cron"), ("0 9 * *", "On cron"),
            ("0 9 * * 5-1", "On cron"), ("0 9 1 * 1", "On cron"),
        ]
        for (cron, words) in cases { XCTAssertEqual(CronWords.describe(cron), words, cron) }
    }

    func testScheduleWhenAndTarget() {
        KnownHarnesses.current = ["claude": "Claude", "codex": "Codex", "omp": "OMP"].sorted { $0.key < $1.key }.map {
            WireHarness(id: $0.key, name: $0.value, logo: nil, capabilities: ["launch", "transcripts"], efforts: [], launchable: true, running: true)
        }
        defer { KnownHarnesses.current = [] }
        func schedule(cron: String? = nil, at: String? = nil, timezone: String? = nil, agent: String? = nil, provider: String = "codex", reuse: Bool? = nil) -> WireFileSchedule {
            WireFileSchedule(id: "a", cron: cron, at: at, timezone: timezone, agent: agent, provider: provider, reuse: reuse, cwd: nil)
        }
        XCTAssertEqual(schedule(cron: "30 10 * * *", timezone: "Europe/Athens").when, "Daily at 10:30, Europe/Athens (30 10 * * *)")
        XCTAssertEqual(schedule(cron: "0 9 * * 1").when, "Mondays at 09:00, UTC (no timezone given) (0 9 * * 1)")
        XCTAssertEqual(schedule(at: "2026-12-01T09:00:00+02:00").when, "Once at 2026-12-01T09:00:00+02:00")
        XCTAssertEqual(schedule().when, "On demand: run now and webhooks only")
        XCTAssertEqual(schedule(agent: "lead", provider: "claude").target, "Prompts declared agent lead, while it runs")
        XCTAssertEqual(schedule(reuse: true).target, "Codex, the same conversation each run")
        XCTAssertEqual(schedule(provider: "omp").target, "A new OMP agent each run")
        XCTAssertEqual(schedule(provider: "claude").target, "A new Claude agent each run")
        XCTAssertEqual(schedule(provider: "zeta").target, "A new zeta agent each run")
    }
}
