import XCTest

@testable import MuxscopeKit

/// A request refused as busy ran nothing: reads are asked again, changes never.
final class RequestRetryTests: XCTestCase {
    func testABusyRefusalSettlesItsRequestAsBusy() {
        var state = ChatState()
        let busy = state.apply([
            "type": "error", "code": "busy", "request": "jobs", "id": "r1",
            "message": "Too many requests at once; try again shortly",
        ])
        guard case .result(let result) = busy.first else { return XCTFail("not settled: \(busy)") }
        XCTAssertEqual(result.request, "r1")
        XCTAssertFalse(result.ok)
        XCTAssertTrue(result.busy)
        XCTAssertFalse(result.uncertain)
        let refused = state.apply(["type": "error", "code": "request", "request": "jobs", "id": "r2", "message": "No"])
        guard case .result(let other) = refused.first else { return XCTFail("not settled: \(refused)") }
        XCTAssertFalse(other.busy)
    }

    func testReadsAreAskedAgainAndChangesNeverAre() {
        for (kind, action) in [
            ("people", "list"), ("shares", "list"), ("jobs", "list"), ("projects", "list"), ("agents", "options"),
            ("agents", "history"), ("agents", "projects"), ("schedule", "list"), ("claude_login", ""),
        ] {
            XCTAssertTrue(RequestRetry.isRead(kind: kind, action: action), "\(kind) \(action)")
        }
        for (kind, action) in [
            ("agents", "create"), ("agents", "delete"), ("projects", "create"), ("people", "add"), ("shares", "share"),
            ("schedule", "run"), ("task", "mutate"), ("page", "save"), ("narrate", ""),
        ] {
            XCTAssertFalse(RequestRetry.isRead(kind: kind, action: action), "\(kind) \(action)")
        }
        XCTAssertTrue(RequestRetry.isRead(SharingRequest.jobs.fields))
        XCTAssertTrue(RequestRetry.isRead(SharingRequest.claudeLogin.fields))
        XCTAssertFalse(RequestRetry.isRead(SharingRequest.addPerson(name: "mira", displayName: nil).fields))
    }

    func testThePausesAddUpToAboutTenSeconds() {
        XCTAssertEqual(RequestRetry.busyPauses.reduce(0, +), 10)
        XCTAssertEqual(RequestRetry.busyPauses, RequestRetry.busyPauses.sorted())
    }
}

/// A machine changing state reads the container projects again.
final class MachinesEventTests: XCTestCase {
    func testAMachinesEventAsksForTheProjectsAgain() {
        var state = ChatState()
        XCTAssertEqual(state.apply(["type": "machines", "seq": 1]), [.machinesChanged])
    }
}
