import XCTest

@testable import MuxscopeKit

final class PlannerTests: XCTestCase {
    let athens = "Europe/Athens"

    func date(_ text: String) -> Date { HubTime.parse(text)! }

    func testTasksParseHubTimesAndSortOverdueFirst() throws {
        var state = ChatState()
        let effects = state.apply([
            "type": "tasks", "available": true, "timezone": .string(athens), "pending": 2,
            "tasks": [
                ["id": "a", "hash": "ha", "title": "Someday", "status": "open", "priority": "urgent"],
                [
                    "id": "b", "hash": "hb", "title": "Taxes", "details": "- receipts\n- forms", "priority": "high",
                    "deadline": ["date": "2026-10-24", "zone": .string(athens)],
                ],
                [
                    "id": "c", "hash": "hc", "title": "Call", "status": "in_progress",
                    "scheduled": ["instant": "2026-10-25T07:00:00Z", "zone": .string(athens), "local": "x"],
                    "snoozed_until": "2026-10-24T21:00:00.123456Z", "project_ids": ["xdealer"],
                ],
            ],
        ])
        guard case .tasks(let list) = effects.first else { return XCTFail("\(effects)") }
        XCTAssertEqual(list.pending, 2)
        XCTAssertEqual(list.timezone, athens)
        // The whole day of the 24th in Athens ends at 21:00 UTC.
        let evening = date("2026-10-24T20:59:00Z")
        XCTAssertEqual(list.ordered(at: evening).map(\.id), ["b", "c", "a"])
        let night = date("2026-10-24T21:00:00Z")
        let taxes = try XCTUnwrap(list.tasks.first { $0.id == "b" })
        XCTAssertEqual(taxes.details, "- receipts\n- forms")
        XCTAssertFalse(taxes.overdue(at: evening))
        XCTAssertTrue(taxes.overdue(at: night))
        let call = try XCTUnwrap(list.tasks.first { $0.id == "c" })
        XCTAssertEqual(call.status, .inProgress)
        XCTAssertEqual(call.project, "xdealer")
        XCTAssertTrue(call.snoozed(at: evening))
        XCTAssertFalse(call.snoozed(at: date("2026-10-24T21:00:01Z")))
        XCTAssertEqual(list.tasks.first { $0.id == "a" }?.priority, .urgent)
    }

    func testPushedTaskListsAdvanceTheEventCursor() {
        var state = ChatState()
        state.seq = 10
        let pushed: JSON = ["type": "tasks", "seq": 11, "available": true, "tasks": []]
        XCTAssertEqual(state.apply(pushed).count, 1)
        XCTAssertEqual(state.seq, 11)
        XCTAssertTrue(state.apply(pushed).isEmpty, "a replay is ignored")
        XCTAssertEqual(state.apply(["type": "tasks", "available": true, "tasks": []]).count, 1, "replies always apply")
    }

    func testUnavailableTasksAreNeverAnEmptyList() {
        var state = ChatState()
        let effects = state.apply(["type": "tasks", "available": false, "message": "Some personal tasks could not be read"])
        XCTAssertEqual(effects, [.tasks(TaskList(available: false, message: "Some personal tasks could not be read"))])
    }

    func testTaskChangesNameTheirBaseAndSnoozeTouchesNothingElse() throws {
        let task = PersonalTask(
            id: "t", hash: "h1", title: "Taxes", deadline: .day("2026-10-30", zone: athens))
        let snooze = TaskChange.snooze(task, until: date("2026-10-31T07:00:00Z")).args
        XCTAssertEqual(snooze["id"], "t")
        XCTAssertEqual(snooze["expected_hash"], "h1")
        XCTAssertEqual(snooze["patch"], ["snoozed_until": "2026-10-31T07:00:00Z"])
        XCTAssertTrue(snooze["mutation_id"].string!.hasPrefix("app-"))
        XCTAssertNotEqual(TaskChange.status(task, .done).mutationId, TaskChange.status(task, .done).mutationId)
        XCTAssertEqual(TaskChange.status(task, .done).args["patch"], ["status": "done"])

        let created = TaskChange.details(
            nil, title: "  Call the bank tomorrow ", scheduled: nil,
            deadline: .moment(date("2026-11-01T10:00:00Z"), zone: athens), priority: .high
        ).args
        XCTAssertTrue(created["id"].isNull)
        XCTAssertTrue(created["expected_hash"].isNull)
        // Dates are explicit, so "tomorrow" in the title stays words.
        XCTAssertEqual(
            created["patch"],
            [
                "title": "Call the bank tomorrow", "scheduled": nil, "priority": "high",
                "deadline": ["instant": "2026-11-01T10:00:00Z", "zone": .string(athens)],
            ])
        let edit = TaskChange.details(task, title: "Taxes", scheduled: nil, deadline: task.deadline, priority: .normal).args
        XCTAssertEqual(edit["patch"]["deadline"], ["date": "2026-10-30", "zone": .string(athens)])
        XCTAssertTrue(edit["patch"]["priority"].isNull, "unchanged priority is not sent")
        XCTAssertTrue(edit["patch"]["project_ids"].isNull, "no project change is not sent")
        let filed = TaskChange.details(task, title: "Taxes", scheduled: nil, deadline: nil, projects: ["xdealer"]).args
        XCTAssertEqual(filed["patch"]["project_ids"], ["xdealer"])
        XCTAssertTrue(filed["patch"]["details"].isNull, "no notes change is not sent")
        let noted = TaskChange.details(task, title: "Taxes", notes: "- receipts\n- forms\n", scheduled: nil, deadline: nil).args
        XCTAssertEqual(noted["patch"]["details"], "- receipts\n- forms")
        var listed = task
        listed.details = "- receipts"
        let cleared = TaskChange.details(listed, title: "Taxes", notes: " ", scheduled: nil, deadline: nil).args
        XCTAssertEqual(cleared["patch"]["details"], "")
    }

    func testTasksGroupByProjectWithPersonalFirst() {
        let list = TaskList(available: true, tasks: [
            PersonalTask(id: "a", hash: "h", title: "Leads", projectIds: ["xdealer"]),
            PersonalTask(id: "b", hash: "h", title: "Milk"),
            PersonalTask(id: "c", hash: "h", title: "Ship", projectIds: ["muxscope"]),
            PersonalTask(id: "d", hash: "h", title: "Done", status: .done, projectIds: ["xdealer"]),
            PersonalTask(id: "e", hash: "h", title: "Ads", projectIds: ["xdealer"]),
        ])
        let groups = list.grouped(at: date("2026-10-25T09:00:00Z"))
        XCTAssertEqual(groups.map(\.project), [nil, "muxscope", "xdealer"])
        XCTAssertEqual(groups[2].tasks.map(\.id), ["e", "d", "a"])
        XCTAssertEqual(list.count(in: "xdealer"), 2, "done tasks don't count")
        XCTAssertEqual(list.count(in: "dot"), 0)
    }

    func testHubTimesParseFractionsAndDays() {
        XCTAssertEqual(HubTime.parse("2026-10-24T06:08:03.047733Z"), HubTime.parse("2026-10-24T06:08:03Z"))
        XCTAssertEqual(HubTime.parse("2026-10-24T09:08:03+03:00"), HubTime.parse("2026-10-24T06:08:03Z"))
        XCTAssertEqual(HubTime.stamp(date("2026-10-24T06:08:03.9Z")), "2026-10-24T06:08:03Z")
        XCTAssertEqual(HubTime.day(of: date("2026-10-24T22:30:00Z"), zone: athens), .day("2026-10-25", zone: athens))
        XCTAssertEqual(HubTime.day("2026-10-25", zone: athens).start, date("2026-10-24T21:00:00Z"))
    }

    func testSchedulesHideHubRemindersAndKeepRecoveryHonest() throws {
        let status = SchedulerStatus(json: [
            "running": true,
            "schedules": [
                [
                    "schedule": ["id": "personal-hub-1", "hub": ["kind": "reminder"], "at": "2026-10-02T08:24:26Z"],
                    "recovery_needed": false,
                ],
                [
                    "schedule": [
                        "id": "daily", "cron": "0 9 * * *", "timezone": .string(athens), "enabled": true,
                        "provider": "claude", "session_id": nil, "cwd": "/w", "tmux_session": "w", "prompt": "Check",
                    ],
                    "recovery_needed": true,
                    "last_outcome": ["status": "uncertain", "at_ms": 1_792_821_601_826, "occurrence": "minute:1"],
                ],
                [
                    "schedule": [
                        "id": "launch", "at": "2026-10-19T14:01:45Z", "enabled": false, "provider": "omp",
                        "session_id": "s1", "cwd": "/p", "tmux_session": "p", "prompt": "Go",
                    ],
                    "last_claimed_at": "2026-10-19T14:01:45Z",
                ],
            ],
        ])
        XCTAssertTrue(status.running)
        XCTAssertEqual(status.schedules.map(\.id), ["daily", "launch"])
        let daily = status.schedules[0]
        XCTAssertTrue(daily.recoveryNeeded)
        XCTAssertEqual(daily.lastOutcome?.status, .uncertain)
        XCTAssertTrue(daily.lastOutcome!.status.troubled)
        XCTAssertNil(daily.nextRun(after: date("2026-10-24T00:00:00Z")), "blocked until acknowledged")
        XCTAssertEqual(
            daily.config,
            [
                "id": "daily", "cron": "0 9 * * *", "timezone": .string(athens), "new": true, "provider": "claude",
                "cwd": "/w", "tmux_session": "w", "prompt": "Check",
            ])
        let launch = status.schedules[1]
        XCTAssertTrue(launch.consumed)
        XCTAssertFalse(launch.isNew)
        XCTAssertEqual(launch.config["session_id"], "s1")
        XCTAssertEqual(launch.config["at"], "2026-10-19T14:01:45Z")
        XCTAssertTrue(launch.config["new"].isNull)
    }

    func testRunsAreNewestFirstAndUnfinishedOnesStayUnknown() {
        let runs = ScheduleRun.list([
            "history": [
                ["id": "daily", "occurrence": "minute:1", "status": "succeeded", "started_ms": 1000, "finished_ms": 2000,
                 "receipt": ["tmux_session": "w"], "topic": "t7"],
                ["id": "daily", "occurrence": "manual:3", "status": "uncertain", "started_ms": 3000],
            ]
        ])
        XCTAssertEqual(runs.map(\.occurrence), ["manual:3", "minute:1"])
        XCTAssertNil(runs[0].finished)
        XCTAssertTrue(runs[0].manual)
        XCTAssertEqual(runs[0].status.label, "Outcome unknown")
        XCTAssertEqual(runs[1].tmuxSession, "w")
        XCTAssertEqual(runs[1].topic, "t7")
        XCTAssertNil(runs[0].topic)
    }

    func testCronMatchesTheSchedulerRules() throws {
        let utc = TimeZone(identifier: "UTC")!
        let zone = TimeZone(identifier: athens)!
        XCTAssertNil(Cron("0 9 * *"))
        XCTAssertNil(Cron("0 24 * * *"))
        XCTAssertNil(Cron("MON * * * *"))
        XCTAssertNil(Cron("*/0 * * * *"))
        XCTAssertEqual(Cron("0 9 * * *")?.next(after: date("2026-10-24T09:00:00Z"), in: utc), date("2026-10-25T09:00:00Z"))
        // 09:00 in Athens is 06:00 UTC in summer time.
        XCTAssertEqual(Cron("0 9 * * *")?.next(after: date("2026-10-24T00:00:00Z"), in: zone), date("2026-10-24T06:00:00Z"))
        // Daylight saving ends on 25 October: 09:00 is then 07:00 UTC.
        XCTAssertEqual(Cron("0 9 * * *")?.next(after: date("2026-10-24T07:00:00Z"), in: zone), date("2026-10-25T07:00:00Z"))
        // Both day fields restricted: the 1st or any Friday (2026-10-30).
        XCTAssertEqual(Cron("0 0 1 * 5")?.next(after: date("2026-10-24T00:00:00Z"), in: utc), date("2026-10-30T00:00:00Z"))
        // A leading * keeps the day field unrestricted: only Fridays.
        XCTAssertEqual(Cron("0 0 */1 * 5")?.next(after: date("2026-10-24T00:00:00Z"), in: utc), date("2026-10-30T00:00:00Z"))
        XCTAssertEqual(Cron("30 8 * * 7")?.next(after: date("2026-10-24T00:00:00Z"), in: utc), date("2026-10-25T08:30:00Z"))
        XCTAssertEqual(Cron("0 0 29 2 *")?.next(after: date("2026-10-24T00:00:00Z"), in: utc), date("2028-02-29T00:00:00Z"))
        XCTAssertEqual(Cron.describe("0 9 * * *"), "Every day at 09:00")
        XCTAssertEqual(Cron.describe("15 7 * * 1-5"), "Weekdays at 07:15")
        XCTAssertEqual(Cron.describe("5 * * * *"), "Every hour at :05")
        XCTAssertEqual(Cron.describe("*/15 * * * *"), "Every 15 minutes")
        XCTAssertNil(Cron.describe("0 9 1-7 * 1"))
    }

    func testRequestResultsCarryUncertainty() {
        var state = ChatState()
        XCTAssertEqual(
            state.apply(["type": "schedule_result", "request": "r1", "ok": false, "uncertain": true, "message": "lost"]),
            [.result(RequestResult(request: "r1", ok: false, message: "lost", uncertain: true))])
        XCTAssertEqual(
            state.apply(["type": "task_result", "request": "r2", "ok": true, "value": ["hash": "h2"]]),
            [.result(RequestResult(request: "r2", ok: true, value: ["hash": "h2"]))])
        XCTAssertEqual(
            state.apply(["type": "error", "code": "request", "request": "schedule", "id": "r3", "message": "busy"]),
            [.result(RequestResult(request: "r3", ok: false, message: "busy"))])
    }

    func testQueuesFollowEventsAndRestartsKeepUnsentItemsForTheOwner() {
        var state = ChatState()
        _ = state.apply(["type": "snapshot", "epoch": "e1", "seq": 1, "queues": [
            ["topic": "t", "items": [["id": "1", "text": "first"], ["id": "2", "text": "second"]], "paused": false],
        ]])
        XCTAssertEqual(state.queues["t"]?.items.map(\.text), ["first", "second"])
        _ = state.apply(["type": "queue", "seq": 2, "topic": "t", "items": [["id": "2", "text": "second"]], "sending": "1", "paused": false])
        XCTAssertEqual(state.queues["t"]?.sending, "1")
        XCTAssertEqual(state.queues["t"]?.items.map(\.id), ["2"])
        // The same server resyncing keeps nothing aside.
        _ = state.apply(["type": "snapshot", "epoch": "e1", "seq": 3, "queues": []])
        XCTAssertTrue(state.droppedQueues.isEmpty)
        _ = state.apply(["type": "snapshot", "epoch": "e1", "seq": 4, "queues": [
            ["topic": "t", "items": [["id": "2", "text": "second"]], "paused": false],
        ]])
        // A restarted server lost the queue; only unsent items are kept aside.
        _ = state.apply(["type": "snapshot", "epoch": "e2", "seq": 1, "queues": []])
        XCTAssertNil(state.queues["t"])
        XCTAssertEqual(state.droppedQueues["t"]?.map(\.text), ["second"])
        _ = state.apply(["type": "queue", "seq": 2, "topic": "t", "items": [], "paused": false])
        XCTAssertNil(state.queues["t"])
    }

    func testStateSavedByAnOlderVersionStillLoads() throws {
        let old = #"{"epoch":"e","seq":5,"groups":{},"topics":{},"messages":{"":[]},"rootRead":2,"personalHub":true}"#
        let state = try JSONDecoder().decode(ChatState.self, from: Data(old.utf8))
        XCTAssertEqual(state.seq, 5)
        XCTAssertTrue(state.personalHub)
        XCTAssertTrue(state.queues.isEmpty)
    }

    func testAgendaPlacesTasksOnTheirLocalDaysAndHours() {
        let list = TaskList(available: true, tasks: [
            PersonalTask(id: "a", hash: "h", title: "Call", scheduled: .moment(date("2026-10-26T07:30:00Z"), zone: athens)),
            PersonalTask(id: "b", hash: "h", title: "Taxes", deadline: .day("2026-10-26", zone: athens)),
            // 23:30 UTC on the 25th is already the 26th in Athens.
            PersonalTask(id: "c", hash: "h", title: "Early", scheduled: .moment(date("2026-10-25T23:30:00Z"), zone: athens),
                         deadline: .moment(date("2026-10-27T15:00:00Z"), zone: athens)),
            PersonalTask(id: "d", hash: "h", title: "Someday"),
        ], timezone: athens)
        let day = date("2026-10-26T10:00:00Z")
        let before = date("2026-10-20T10:00:00Z")
        let agenda = list.agenda(on: day, now: before)
        XCTAssertEqual(agenda.map(\.id), ["b-deadline", "c-start", "a-start"])
        XCTAssertNil(agenda[0].time)
        XCTAssertEqual(list.load(from: date("2026-10-25T12:00:00Z"), days: 3, now: before), [0, 3, 1])
        // Two days later, the unfinished starts of the 26th show on today instead.
        let later = date("2026-10-28T09:00:00Z")
        let today = list.agenda(on: later, now: later)
        XCTAssertEqual(today.map(\.id), ["a-start", "c-start"])
        XCTAssertEqual(today[0].carriedFrom?.start, date("2026-10-26T07:30:00Z"))
        XCTAssertNil(today[0].time)
        XCTAssertFalse(list.agenda(on: day, now: later).contains { $0.kind == .start }, "no longer on the past day")
    }

    func testHistoryListsLiveFirstThenExitedNewestFirst() {
        let entries = HistoryEntry.list([
            "entries": [
                ["id": "h1", "title": "✳ Personal coach", "provider": "claude", "project": "coach", "exited": true, "updated_ms": 3000, "topic": "t9", "conversation_key": "muxscope:conversation:v1/6:claude/3:abc"],
                ["id": "h2", "title": "Refactor", "provider": "omp", "project": "mux", "exited": false, "state": "idle", "updated_ms": 5000],
                ["id": "h3", "title": "", "provider": "codex", "project": "mux", "exited": false, "state": "running", "updated_ms": 1000],
                ["id": "h4", "title": "Old", "provider": "omp", "tmux_session": "shop", "exited": true, "updated_ms": 1000],
            ]
        ])
        XCTAssertEqual(entries.map(\.id), ["h3", "h2", "h1", "h4"])
        XCTAssertEqual(entries[2].title, "Personal coach", "terminal markers dropped")
        XCTAssertEqual(entries[2].state, .exited)
        XCTAssertEqual(entries[2].topic, "t9")
        XCTAssertEqual(entries[2].conversationKey, "muxscope:conversation:v1/6:claude/3:abc")
        XCTAssertEqual(entries[3].conversationKey, "")
        XCTAssertEqual(entries[0].title, "Codex")
        XCTAssertEqual(entries[3].project, "shop")
        XCTAssertTrue(entries[2].matches("coach"))
        XCTAssertFalse(entries[2].matches("shop"))
    }

    func testProjectsAreUniqueAndSorted() {
        let projects = ProjectSession.list([
            "sessions": [
                ["tmux_session_name": "zeta", "cwd": "/z"], ["tmux_session_name": "alpha", "cwd": "/a"],
                ["tmux_session_name": "alpha", "cwd": "/a2"], ["tmux_session_name": "", "cwd": "/x"],
            ]
        ])
        XCTAssertEqual(projects, [ProjectSession(name: "alpha", cwd: "/a"), ProjectSession(name: "zeta", cwd: "/z")])
    }

    func testPinsPutPinnedProjectsAndChatsFirstInPinOrder() {
        let topic = { (id: String) in Topic(id: id, name: id) }
        let tree = Tree(master: nil, sections: [
            TreeSection(id: "g1", title: "alpha", topics: [topic("a1"), topic("a2"), topic("a3")]),
            TreeSection(id: "g2", title: "beta", topics: [topic("b1")]),
            TreeSection(id: "g3", title: "gamma", topics: [topic("c1")]),
        ])
        var pins = Pins()
        pins.toggle(project: "gamma")
        pins.toggle(project: "beta")
        pins.toggle(chat: "a3")
        pins.toggle(chat: "a2")
        let arranged = pins.arrange(tree)
        XCTAssertEqual(arranged.sections.map(\.title), ["gamma", "beta", "alpha"])
        XCTAssertEqual(arranged.sections[2].topics.map(\.id), ["a3", "a2", "a1"])
        pins.toggle(project: "gamma")
        XCTAssertEqual(pins.arrange(tree).sections.map(\.title), ["beta", "alpha", "gamma"])
    }
}
