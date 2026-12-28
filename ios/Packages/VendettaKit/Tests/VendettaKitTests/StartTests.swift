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
        // As the server lists it: an exited start keeps its row.
        state.list = .written([("g1", "vendetta", ["t7"])], bands: ["t7": .exited])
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

    /// Where a start goes: a run made for it by its own kind, one going by its worker's, a sandbox on its host.
    func testAStartSaysWhereItGoes() {
        let acme = WireRunKind(kind: "acme", name: "Acme run", glyph: "A", svg: "<svg/>", png: "")
        let workers = [WireWorkerAddress(id: "w1", name: "acme-login", os: "linux", icon: nil, run: acme, url: nil, state: .linked, needs_update: nil)]
        func goes(_ place: String?, run: WireRunKind? = nil) -> [String?] {
            let start = WireStart(phase: .launching, reason: nil, since_ms: 0, step: nil, steps: nil, place: place, run: run, retry: nil, manager: nil)
            let to = start.goes(among: workers)
            return [to.host, to.sandbox, to.run?.kind]
        }
        XCTAssertEqual(goes(nil, run: acme), ["Acme run", nil, "acme"])
        XCTAssertEqual(goes("acme-new", run: acme), ["acme-new", nil, "acme"])
        XCTAssertEqual(goes("acme-login"), ["acme-login", nil, "acme"])
        XCTAssertEqual(goes("vm/shop"), ["vm", "shop", nil])
        XCTAssertEqual(goes(nil), [nil, nil, nil])
    }

    func testAStartingChatIsNeitherStoppedInterruptedNorSentAVoiceNoteButCanBeDeleted() {
        let starting = engineTopic("t", "Claude", "starting", ["start": ["phase": "launching", "since_ms": 0]])
        XCTAssertEqual(
            ChatAction.menu(for: starting, interrupt: true),
            [[.pin, .mute, .keep, .ephemeral, .usage, .terminal, .rename, .picture, .snooze, .settle, .managers, .delete]])
        let failed = engineTopic(
            "t", "Claude", "exited", ["start": ["phase": "failed", "reason": "It exited.", "since_ms": 0, "retry": true]])
        XCTAssertEqual(
            ChatAction.menu(for: failed, interrupt: false, open: true),
            [[.open], [.pin, .mute, .keep, .ephemeral, .usage, .terminal, .rename, .picture, .snooze, .settle, .managers, .retry, .delete]])
    }
}
