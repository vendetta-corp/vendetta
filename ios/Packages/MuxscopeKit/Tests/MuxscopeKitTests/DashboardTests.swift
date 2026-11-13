import XCTest

@testable import MuxscopeKit

/// The dashboard as the app reads it: the kit's lanes from the decoded
/// overview, what a card shows, its team, and what it answers in place.
final class DashboardTests: XCTestCase {
    func fixture() throws -> JSON {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/dashboard.json").standardized
        return try JSON.parse(String(contentsOf: url, encoding: .utf8))
    }

    func strings(_ value: JSON) -> [String] { (value.array ?? []).compactMap(\.string) }

    /// The decoded overview, encoded again, gives the kit's lanes for every case.
    func testLanesFromTheDecodedOverviewMatchTheFixture() throws {
        let fixture = try fixture()
        let overview = try fixture["overview"].decode(WireOverview.self)
        for item in fixture["cases"].array ?? [] {
            let name = item["name"].string ?? ""
            let filter = try item["filter"].decode(DashboardFilter.self)
            let dashboard = Dashboard.read(overview, filter: filter)
            XCTAssertEqual(dashboard.lanes.map(\.id), DashboardLane.allCases, name)
            for lane in DashboardLane.allCases {
                XCTAssertEqual(dashboard.cards(lane).map(\.key), strings(item["lanes"][lane.rawValue]), "\(name): \(lane)")
                for card in dashboard.cards(lane) {
                    let agent = try XCTUnwrap(overview.agent(card), name)
                    XCTAssertEqual(agent.conversation_key.isEmpty ? agent.id : agent.conversation_key, card.key, name)
                }
            }
            XCTAssertEqual(dashboard.projects, strings(item["projects"]), name)
            XCTAssertEqual(dashboard.providers, strings(item["providers"]), name)
            XCTAssertEqual(dashboard.managers, strings(item["managers"]), name)
        }
    }

    func testAnUnreadableReplyLeavesEveryLaneEmpty() {
        let dashboard = Dashboard.parse("nonsense")
        XCTAssertEqual(dashboard.lanes.map(\.id), DashboardLane.allCases)
        XCTAssertTrue(dashboard.lanes.allSatisfy(\.cards.isEmpty))
        XCTAssertEqual(dashboard.opening, .working)
    }

    func testVerdictAndColours() throws {
        let overview = try fixture()["overview"].decode(WireOverview.self)
        XCTAssertEqual(overview.verdict, "2 agents need you · 3 working")
        let quiet = WireOverview(
            as_of_ms: 0, attention: [], running: [], ready: overview.ready, ended: [], projects: [], schedules: overview.schedules,
            tasks: overview.tasks, project_files: nil, colors: nil)
        XCTAssertEqual(quiet.verdict, "all quiet")
        let recolored = quiet.recolored("atlas-web", to: 4).recolored("atlas-web", person: "ana", to: 7).recolored("atlas-web", to: 5)
        XCTAssertEqual(recolored.color("atlas-web"), 5)
        XCTAssertEqual(recolored.projectColors, ["atlas-web": 5, "atlas-web@ana": 7])
    }

    func agent(_ state: WireTopicState, detail: String = "", peek: [WireOverviewMessage]? = nil) -> WireOverviewAgent {
        WireOverviewAgent(
            id: "h", title: "T", provider: "claude", project: "p", state: state, detail: detail, updated_ms: 0, topic: nil,
            conversation_key: "c", kept: false, ephemeral: false, deletes_ms: nil, machine: nil, declared: nil, shared: nil, peek: peek,
            todo: nil, schedule: nil)
    }

    func testACardsLineIsTheLastReplyWhenReadyAndMonoForACall() {
        let peek = [
            WireOverviewMessage(owner: true, response: false, text: "Go", ts_ms: 1),
            WireOverviewMessage(owner: false, response: false, text: "Done: 3 files", ts_ms: 2),
            WireOverviewMessage(owner: true, response: false, text: "Thanks", ts_ms: 3),
        ]
        XCTAssertEqual(agent(.idle, detail: "waiting", peek: peek).cardLine, "Done: 3 files")
        XCTAssertEqual(agent(.idle, detail: "waiting").cardLine, "waiting")
        XCTAssertEqual(agent(.running, detail: "Thinking", peek: peek).cardLine, "Thinking")
        XCTAssertTrue(agent(.running, detail: "Bash(cargo test -p kit)").cardLineIsCall)
        XCTAssertTrue(agent(.running, detail: "⏺ Edit(src/a.rs)").cardLineIsCall)
        XCTAssertTrue(agent(.running, detail: "mcp__gateway__search(query)").cardLineIsCall)
        XCTAssertFalse(agent(.running, detail: "Reading the cache (slowly)").cardLineIsCall)
        XCTAssertFalse(agent(.question, detail: "Bash(x)").cardLineIsCall)
    }

    func testTeamBadges() {
        let topics: [String: Topic] = [
            "lead": Topic(id: "lead", title: "Release lead", manager: true),
            "a": Topic(id: "a", title: "A", managers: ["lead", "boss"]),
            "b": Topic(id: "b", title: "B", managers: ["lead"]),
            "boss": Topic(id: "boss", title: "Boss", manager: true),
            "solo": Topic(id: "solo", title: "Solo"),
        ]
        XCTAssertEqual(TeamBadge.of("lead", in: topics), .manages(2))
        XCTAssertEqual(TeamBadge.of("lead", in: topics)?.text, "Manages 2")
        XCTAssertEqual(TeamBadge.of("a", in: topics), .member(of: "Release lead"))
        XCTAssertEqual(TeamBadge.of("a", in: topics)?.text, "↳ Release lead")
        XCTAssertEqual(TeamBadge.of("boss", in: topics), .manages(1))
        XCTAssertNil(TeamBadge.of("solo", in: topics))
        XCTAssertNil(TeamBadge.of(nil, in: topics))
        XCTAssertNil(TeamBadge.of("gone", in: topics))
    }

    func message(_ json: JSON) -> Message { Message(json: json)! }

    func testANeedsYouCardAnswersOneChoiceAndApprovalsInPlace() {
        // One question with one choice: its options, the recommended first.
        var one = menu("1", step: 1, steps: 1, prompt: "Backend\nWhich?", options: ["Redis", "SQLite"])
        if case .object(var fields) = one, case .object(var card) = fields["question"], case .array(var options) = card["options"],
            case .object(var second) = options[1]
        {
            second["recommended"] = true
            options[1] = .object(second)
            card["options"] = .array(options)
            fields["question"] = .object(card)
            one = .object(fields)
        }
        guard case .options(let asked, let prompt, let options)? = CardAnswer.of([message(one)]) else {
            return XCTFail("one question answers in place")
        }
        XCTAssertEqual(asked.id, "1")
        XCTAssertEqual(prompt, "Backend\nWhich?")
        XCTAssertEqual(options.map(\.label), ["SQLite", "Redis"])
        XCTAssertEqual(options[0].button.data, "q:n1:1:pick-0:1")
        // Several steps open the chat.
        XCTAssertNil(CardAnswer.of([message(menu("2", step: 1, steps: 2, prompt: "Two"))]))
        // A resolved one takes no answer.
        XCTAssertNil(CardAnswer.of([message(menu("3", step: 1, steps: 1, prompt: "Old", resolved: true))]))
        // A permission dialog: Allow and Deny.
        let dialog = message(wire([
            "id": "4", "topic": "t1", "from": "agent", "ts": 5, "text": "Approval needed\nBash(git push)",
            "buttons": [[["text": "Allow", "data": "a:tok:allow"], ["text": "Deny", "data": "a:tok:deny"]]],
        ]))
        guard case .approval(let shown, let allow, let deny)? = CardAnswer.of([message(one), dialog]) else {
            return XCTFail("the newest menu, a permission dialog, answers in place")
        }
        XCTAssertEqual(shown.id, "4")
        XCTAssertEqual(allow.data, "a:tok:allow")
        XCTAssertEqual(deny.data, "a:tok:deny")
        // Other buttons are no answer.
        let other = message(wire([
            "id": "5", "topic": "t1", "from": "agent", "ts": 6, "text": "Pick",
            "buttons": [[["text": "Retry", "data": "r:1"]]],
        ]))
        XCTAssertNil(CardAnswer.of([other]))
        XCTAssertNil(CardAnswer.of([]))
    }

    func testFilterChipsRemoveOnePartEachAndTeamsFollowTheChats() throws {
        let filter = DashboardFilter(projects: ["a", "b"], providers: ["omp"], query: " cache ", managers: ["lead"])
        XCTAssertEqual(filter.chips, [.project("a"), .project("b"), .provider("omp"), .team("lead"), .search("cache")])
        XCTAssertEqual(filter.removing(.project("a")).projects, ["b"])
        XCTAssertEqual(filter.removing(.team("lead")).managers, [])
        XCTAssertEqual(filter.removing(.search("cache")).query, "")
        XCTAssertTrue(DashboardFilter().isEmpty)
        XCTAssertEqual(filter.toggling(team: "boss").managers, ["lead", "boss"])
        XCTAssertEqual(filter.toggling(team: "lead").managers, [])
        let topics: [String: Topic] = [
            "lead": Topic(id: "lead", title: "Lead", manager: true), "a": Topic(id: "a", title: "A", managers: ["lead"]),
            "solo": Topic(id: "solo", title: "Solo"),
        ]
        XCTAssertEqual(filter.following(topics).teams, ["a": ["lead"]])
        XCTAssertEqual(DashboardFilter().following(topics).teams, ["a": ["lead"]], "the team menu's managers come from them too")
        // Kept per device: the picks, not the search or the teams.
        let kept = try JSONDecoder().decode(DashboardFilter.self, from: JSONEncoder().encode(filter.following(topics).kept))
        XCTAssertEqual(kept, DashboardFilter(projects: ["a", "b"], providers: ["omp"], managers: ["lead"]))
    }
}
