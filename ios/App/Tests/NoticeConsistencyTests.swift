import MuxscopeKit
import XCTest

@testable import Muxscope

/// The home screen's bar counts what the Overview and the status Live Activity
/// count, and a read or an answer removes the notifications it makes stale.
final class NoticeConsistencyTests: XCTestCase {
    func testTheHomeBarCountsTheOverviewsLanesOnceTheServerSendsThem() {
        // A chat whose name still says running, and muted members the chats show idle.
        let states: [AgentState] = [.running, .idle, .idle, .starting]
        let lanes = HomeStatus.Lanes(asking: 1, approvals: 1, working: 3)
        XCTAssertEqual(
            HomeStatus.counts(lanes: lanes, states: states, due: 2),
            HomeStatus.Counts(asking: 1, approvals: 1, running: 3, due: 2))
        // Before the first lanes frame, starting agents work, as the Overview counts them.
        XCTAssertEqual(
            HomeStatus.counts(lanes: nil, states: states, due: 0),
            HomeStatus.Counts(asking: 0, approvals: 0, running: 2, due: 0))
    }

    func testClearsRemoveAChatsNoticesUpToItsReadAndAnAnsweredQuestions() {
        let reply: [AnyHashable: Any] = ["topic": "t1", "message": "100"]
        let later: [AnyHashable: Any] = ["topic": "t1", "message": "200"]
        let other: [AnyHashable: Any] = ["topic": "t2", "message": "100"]
        let root: [AnyHashable: Any] = ["message": "100"]
        let read = DeliveredNotices.Clear(topic: "t1", upto: 150)
        XCTAssertTrue(DeliveredNotices.matches(reply, read))
        XCTAssertFalse(DeliveredNotices.matches(later, read))
        XCTAssertFalse(DeliveredNotices.matches(other, read))
        XCTAssertFalse(DeliveredNotices.matches(root, read))
        XCTAssertTrue(DeliveredNotices.matches(root, .init(topic: nil, upto: 150)))
        let answered = DeliveredNotices.Clear(topic: "t1", message: "200")
        XCTAssertTrue(DeliveredNotices.matches(later, answered))
        XCTAssertFalse(DeliveredNotices.matches(reply, answered))
        XCTAssertEqual(
            DeliveredNotices.parse([["topic": "t1", "upto": "150"], ["topic": "t1", "message": "200"]]),
            [read, answered])
    }
}
