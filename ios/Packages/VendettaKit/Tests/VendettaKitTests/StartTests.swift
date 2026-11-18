import Foundation
import XCTest

@testable import VendettaKit

/// Replays fixtures/kit/fast_create.json: a new agent's chat from the moment
/// Create replies, and what its start shows.
final class StartTests: XCTestCase {
    func fixture() throws -> JSON {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/fast_create.json").standardized
        return try JSON.parse(String(contentsOf: url, encoding: .utf8))
    }

    func testEachScenarioLeavesTheChatAsTheServerSaysAndItsFirstMessageWithIt() throws {
        let scenarios = try fixture()["scenarios"].array ?? []
        XCTAssertFalse(scenarios.isEmpty)
        for scenario in scenarios {
            let name = scenario["name"].string ?? ""
            let created = try JSONDecoder().decode(WireCreatedAgent.self, from: Data(scenario["reply"]["value"].serialized().utf8))
            var state = ChatState()
            for frame in scenario["frames"].array ?? [] { _ = state.apply(frame) }
            let expect = scenario["expect"]
            let topic = try XCTUnwrap(state.topics[created.topic], name)
            XCTAssertEqual(topic.state.rawValue, expect["state"].string, name)
            if expect["start"].isNull {
                XCTAssertNil(topic.start, name)
                XCTAssertFalse(topic.starting, name)
            } else {
                let start = try JSONDecoder().decode(WireStart.self, from: Data(expect["start"].serialized().utf8))
                XCTAssertEqual(topic.start, start, name)
                XCTAssertTrue(topic.starting, name)
            }
            let first = expect["first"]
            guard !first.isNull else { continue }
            let message = try XCTUnwrap(state.messages[created.topic]?.first { $0.from == .owner }, name)
            XCTAssertEqual(message.receipt?.rawValue, first["receipt"].string, name)
            if let delivery = first["delivery"].string { XCTAssertEqual(message.delivery?.rawValue, delivery, name) }
        }
    }

    func testAFailedStartStaysListedWithExitedChatsHiddenAndCountsLive() throws {
        let failed = try XCTUnwrap(try fixture()["scenarios"].array?.first { $0["name"] == "failed" })
        var state = ChatState()
        for frame in failed["frames"].array ?? [] { _ = state.apply(frame) }
        XCTAssertEqual(state.topics["t7"]?.state, .exited)
        let tree = state.tree(exited: false)
        XCTAssertEqual(tree.sections.flatMap { $0.rows.map(\.id) }, ["t7"], "its Retry stays in reach")
        let section = try XCTUnwrap(state.tree(project: "vendetta").sections.first)
        XCTAssertEqual(section.liveAndEnded.live.map(\.topic.id), ["t7"])
        XCTAssertTrue(section.liveAndEnded.ended.isEmpty)
    }

    func testStartViewWordsEachPhaseAsTheKitDoes() throws {
        let views = try fixture()["views"].array ?? []
        XCTAssertFalse(views.isEmpty)
        for item in views {
            let start = try JSONDecoder().decode(WireStart.self, from: Data(item["start"].serialized().utf8))
            let now = Date(timeIntervalSince1970: (item["now_ms"].number ?? 0) / 1000)
            let topic = Topic(id: "t7", title: "Claude", state: .starting, start: start)
            let view = try XCTUnwrap(topic.startView(at: now))
            let expected = item["view"]
            XCTAssertEqual(view.phase, expected["phase"].string)
            XCTAssertEqual(view.title, expected["title"].string)
            XCTAssertEqual(view.detail, expected["detail"].string)
            XCTAssertEqual(view.tone.rawValue, expected["tone"].string)
            XCTAssertEqual(view.spinner, expected["spinner"].bool)
            XCTAssertEqual(view.retry, expected["retry"].bool)
            XCTAssertEqual(view.queues, expected["queues"].bool)
            XCTAssertEqual(view.failed, expected["phase"].string == "failed")
        }
        XCTAssertNil(Topic(id: "t", title: "Ready", state: .idle).startView())
    }

    func testAStartingChatIsNeitherStoppedInterruptedNorSentAVoiceNoteButCanBeDeleted() {
        let start = WireStart(phase: .launching, reason: nil, since_ms: 0, retry: nil, manager: nil)
        let starting = Topic(id: "t", title: "Claude", state: .starting, start: start)
        XCTAssertEqual(
            ChatAction.menu(for: starting, interrupt: true, pinned: false),
            [[.pin, .mute, .keep, .ephemeral, .terminal, .rename, .picture, .managers, .delete]])
        let failed = Topic(
            id: "t", title: "Claude", state: .exited,
            start: WireStart(phase: .failed, reason: "It exited.", since_ms: 0, retry: true, manager: nil))
        XCTAssertEqual(
            ChatAction.menu(for: failed, interrupt: false, pinned: false, open: true),
            [[.open], [.pin, .mute, .keep, .ephemeral, .terminal, .rename, .picture, .managers, .retry, .delete]])
        // Simple mode keeps Delete too.
        XCTAssertTrue(ChatAction.menu(for: starting, interrupt: false, pinned: false, simple: true).joined().contains(.delete))
        XCTAssertFalse(ChatAction.menu(for: starting, interrupt: false, pinned: false, simple: true).joined().contains(.stop))
    }
}
