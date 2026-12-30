import VendettaKit
import XCTest

@testable import Vendetta

/// An agent's background jobs on the mock (`MockJobs`): the strip's words for them, the list, and one
/// job read in full until it ends.
extension AppModelTests {
    private static let build: JSON = [
        "id": "b1", "kind": "command", "title": "Build the site", "started_ms": 1_000, "command": "make site \\\n  --quiet",
        "output": "Collecting pages\n", "output_truncated": true,
    ]
    private static let server: JSON = ["id": "b2", "kind": "server", "title": "Start the preview server", "command": "make serve", "output": ""]
    private static let helper: JSON = ["id": "s1", "kind": "subagent", "title": "Review the diff"]

    private func jobsModel(_ jobs: [String: [JSON]]) async -> AppModel {
        MockJobs.reset()
        MockJobs.testing = jobs
        addTeardownBlock { @MainActor in MockJobs.reset() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        return model
    }

    /// A server left running is a quiet entry on a chat whose agent is ready, which stays ready.
    func testBackgroundJobsAreSaidWhateverTheAgentDoes() async throws {
        let model = await jobsModel(["t-running": [Self.build, Self.server], "t-tax": [Self.server]])
        XCTAssertEqual(model.state.topics["t-running"]?.runningJobs, 2)
        XCTAssertNil(model.state.topics["t-running"]?.background)
        _ = await wait { model.feed("t-running").jobs != nil && model.feed("t-tax").jobs != nil }
        XCTAssertEqual(model.feed("t-running").jobs, "2 background jobs")
        XCTAssertEqual(model.feed("t-tax").jobs, "1 background job")
        XCTAssertNotEqual(model.feed("t-tax").topic?.state, .running)
        // Nothing is read until they are looked at.
        XCTAssertEqual(MockJobs.requests, [])
    }

    func testTheListAndAJobInFullUntilItEnds() async throws {
        let model = await jobsModel(["t-running": [Self.build, Self.server, Self.helper]])
        let list = JobsReader(topic: "t-running")
        // Asked twice at once, it is read once.
        async let first: Void = list.read(model)
        async let second: Void = list.read(model)
        _ = await (first, second)
        XCTAssertEqual(MockJobs.requests, [""])
        let jobs = try XCTUnwrap(list.list)
        XCTAssertNil(jobs.note)
        XCTAssertEqual(jobs.jobs.prefix(2).map(\.title), ["Build the site", "Start the preview server"])
        XCTAssertEqual(jobs.jobs.prefix(2).map(\.kind), ["Command", "Server"])
        XCTAssertEqual(jobs.jobs.first?.startedMs, 1_000)

        let open = JobsReader(topic: "t-running", job: jobs.jobs[0])
        await open.read(model)
        XCTAssertEqual(MockJobs.requests, ["", "b1"])
        let read = try XCTUnwrap(open.open)
        XCTAssertEqual(read.command, "make site \\\n  --quiet")
        XCTAssertEqual(read.output, "Collecting pages\n")
        XCTAssertTrue(read.outputCut)
        XCTAssertFalse(read.ended)

        // No longer listed is not ended.
        MockJobs.testing["t-running"] = [Self.server]
        await open.read(model)
        XCTAssertEqual(open.open?.ended, false)
        XCTAssertEqual(open.open?.note, "Vendetta can't tell whether this job still runs.")
        XCTAssertEqual(open.open?.output, read.output)

        MockJobs.testing["t-running"] = [["id": "b1", "output": "Done\n", "ended": true], Self.server]
        await open.read(model)
        XCTAssertEqual(open.open?.ended, true)
        XCTAssertEqual(open.open?.note, "This job ended.")
        XCTAssertEqual(open.open?.output, "Done\n")
        XCTAssertEqual(open.open?.command, read.command)
        // It asks no more.
        let asked = MockJobs.requests.count
        await open.follow(model)
        XCTAssertEqual(MockJobs.requests.count, asked)

        let quiet = JobsReader(topic: "t-running", job: jobs.jobs[1])
        await quiet.read(model)
        XCTAssertEqual(quiet.open?.note, "No output yet.")
    }

    /// The kit names a chat's agent whose harness isn't known, as in the other apps.
    func testAnUnknownHarnessIsItsAgent() async throws {
        let model = await jobsModel(["t-none": [Self.build]])
        MockJobs.untold = true
        let list = JobsReader(topic: "t-none")
        await list.read(model)
        XCTAssertEqual(list.list?.note, "Its agent doesn't say what they are.")
    }

    func testAHarnessOrAServerThatCantTellSaysSo() async throws {
        let model = await jobsModel(["t-running": [Self.build]])
        MockJobs.untold = true
        let list = JobsReader(topic: "t-running")
        await list.read(model)
        let name = model.harnessName(try XCTUnwrap(model.feed("t-running").topic?.provider))
        XCTAssertEqual(list.list?.note, "\(name) doesn't say what they are.")
        XCTAssertEqual(list.list?.jobs.map(\.title), ["Command"])
        XCTAssertEqual(list.list?.jobs.map(\.opens), [false])

        MockJobs.refused = true
        let older = JobsReader(topic: "t-running")
        await older.read(model)
        XCTAssertEqual(older.list, KitJobs(jobs: [], note: "Vendetta on its computer is too old to say what they are."))
    }
}
