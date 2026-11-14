import XCTest

@testable import MuxscopeKit

/// The app's agent card: what it shows, its team, and what it answers in place.
final class AgentCardTests: XCTestCase {
    func testColoursChangeOneProjectEach() {
        let quiet = WireOverview(
            as_of_ms: 0, attention: [], running: [], ready: [], ended: [], projects: [],
            schedules: WireOverviewSchedules(available: false, worker_running: false, paused: 0, next: [], problems: []),
            tasks: WireOverviewTasks(available: false, timezone: "", pending: 0, items: []), project_files: nil, colors: nil)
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
}
