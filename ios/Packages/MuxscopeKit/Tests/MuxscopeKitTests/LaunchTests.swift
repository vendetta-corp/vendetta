import XCTest

@testable import MuxscopeKit

final class LaunchTests: XCTestCase {
    let start = Date(timeIntervalSince1970: 1_000_000)

    func chat(_ id: String, _ project: String, after seconds: TimeInterval, manager: Bool = false) -> Launches.Chat {
        Launches.Chat(id: id, project: project, created: start.addingTimeInterval(seconds), manager: manager)
    }

    func testAStartedAgentsChatOpensOnceItAppears() {
        var launches = Launches()
        let existing = [chat("old", "shop", after: -3600), chat("busy", "shop", after: 2)]
        let id = launches.start(
            project: "shop", provider: "claude", manager: false, at: start, chats: ["old", "busy"], opens: 3, shown: false)
        // Not listed until the worker took it.
        XCTAssertTrue(launches.starting(in: "shop").isEmpty)
        launches.show(id)
        XCTAssertEqual(launches.starting(in: "shop").map(\.id), [id])
        // Chats that were there, and one in another project, are not its own.
        XCTAssertNil(launches.arrive(existing + [chat("elsewhere", "dot", after: 5)], opens: 3))
        XCTAssertEqual(launches.starting(in: "shop").count, 1)
        // Its chat: opened, and no longer starting.
        XCTAssertEqual(launches.arrive(existing + [chat("new", "shop", after: 8)], opens: 3), "new")
        XCTAssertTrue(launches.starting(in: "shop").isEmpty)
        XCTAssertEqual(launches.all.first?.chat, "new")
        // Once only.
        XCTAssertNil(launches.arrive(existing + [chat("new", "shop", after: 8)], opens: 3))
    }

    func testAChatOpenedMeanwhileLeavesTheNewOneInTheList() {
        var launches = Launches()
        launches.start(project: "shop", provider: nil, manager: false, at: start, chats: [], opens: 3, shown: true)
        XCTAssertNil(launches.arrive([chat("new", "shop", after: 8)], opens: 4))
        XCTAssertTrue(launches.waiting.isEmpty, "it arrived all the same")
    }

    func testEachChatGoesToOneLaunchAManagersToTheManager() {
        var launches = Launches()
        let agent = launches.start(project: "shop", provider: nil, manager: false, at: start, chats: [], opens: 0, shown: true)
        let manager = launches.start(
            project: "shop", provider: nil, manager: true, at: start.addingTimeInterval(1), chats: [], opens: 0, shown: true)
        // The manager's chat comes first: it is the manager's, and opens.
        XCTAssertEqual(launches.arrive([chat("lead", "shop", after: 4, manager: true)], opens: 0), "lead")
        XCTAssertEqual(launches.all.first { $0.id == manager }?.chat, "lead")
        XCTAssertEqual(launches.starting(in: "shop").map(\.id), [agent])
        // The agent's chat is not the manager's again, and opens only if nothing else did since.
        XCTAssertNil(launches.arrive([chat("lead", "shop", after: 4, manager: true), chat("a", "shop", after: 6)], opens: 1))
        XCTAssertEqual(launches.all.first { $0.id == agent }?.chat, "a")
        // Two at once: both arrive, the first opens.
        var both = Launches()
        both.start(project: "shop", provider: nil, manager: false, at: start, chats: [], opens: 0, shown: true)
        both.start(project: "shop", provider: nil, manager: false, at: start, chats: [], opens: 0, shown: true)
        XCTAssertEqual(both.arrive([chat("y", "shop", after: 9), chat("x", "shop", after: 5)], opens: 0), "x")
        XCTAssertEqual(both.all.map(\.chat), ["x", "y"])
    }

    func testAChatMadeLongBeforeTheLaunchIsNotItsOwn() {
        var launches = Launches()
        let id = launches.start(project: "shop", provider: nil, manager: false, at: start, chats: [], opens: 0, shown: true)
        // As a conversation brought back under its old chat.
        XCTAssertNil(launches.arrive([chat("revived", "shop", after: -86_400)], opens: 0))
        // The server's clock a little behind the phone's still counts.
        XCTAssertEqual(launches.arrive([chat("new", "shop", after: -10)], opens: 0), "new")
        launches.remove(id)
        XCTAssertTrue(launches.isEmpty)
    }

    func testChatsMatchByTheirProjectsName() {
        var state = ChatState()
        _ = state.apply([
            "type": "snapshot", "epoch": "e1", "seq": 1, "device": "d1", "root_read": "0", "queues": [], "messages": [],
            "groups": [["id": "g1", "name": "shop"]],
            "topics": [topic("t1", "cart", "idle", group: "g1", manager: true), topic("t2", "loose", "idle")],
        ])
        XCTAssertEqual(state.launchChats, [Launches.Chat(id: "t1", project: "shop", created: Date(timeIntervalSince1970: 0), manager: true)])
    }
}
