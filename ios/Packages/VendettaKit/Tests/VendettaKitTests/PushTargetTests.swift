import XCTest

@testable import VendettaKit

final class PushTargetTests: XCTestCase {
    private let topics = [
        Topic(id: "t-worker-7", title: "Fix", state: .idle, fleetKey: "k-fix"),
        Topic(id: "t-worker-9", title: "Coach", state: .idle, fleetKey: "k-coach"),
        Topic(id: "t-solo", title: "Solo", state: .idle),
    ]

    func testTheFleetKeyFindsTheChatWhateverItsIdHere() {
        // The coordinator pushed with its own id; this device is on a worker.
        let push = PushTarget(["topic": "t-coord-3", "fleet_key": "k-coach", "message": "1"])
        XCTAssertEqual(push.resolve(topics), .open("t-worker-9"))
        // Its id here names another chat: the key wins.
        XCTAssertEqual(PushTarget(topic: "t-worker-7", fleetKey: "k-coach").resolve(topics), .open("t-worker-9"))
    }

    func testAnIdOpensItsChatWhenNoKeySaysOtherwise() {
        XCTAssertEqual(PushTarget(topic: "t-worker-7", fleetKey: nil).resolve(topics), .open("t-worker-7"))
        XCTAssertEqual(PushTarget(topic: "t-solo", fleetKey: "k-solo").resolve(topics), .open("t-solo"))
    }

    func testAChatNotListedYetWaits() {
        XCTAssertEqual(PushTarget(topic: "t-new", fleetKey: "k-new").resolve(topics), .wait)
        XCTAssertEqual(PushTarget(topic: "t-new", fleetKey: nil).resolve(topics), .wait)
        // Same id, another conversation.
        XCTAssertEqual(PushTarget(topic: "t-worker-7", fleetKey: "k-new").resolve(topics), .wait)
    }

    func testARootPushOpensTheRootChat() {
        XCTAssertEqual(PushTarget(["aps": ["alert": ["title": "Master"]], "message": "2"]).resolve(topics), .open(nil))
    }
}
