import XCTest

@testable import VendettaKit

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
            PersonalTask(id: "c", hash: "h", title: "Ship", projectIds: ["vendetta"]),
            PersonalTask(id: "d", hash: "h", title: "Done", status: .done, projectIds: ["xdealer"]),
            PersonalTask(id: "e", hash: "h", title: "Ads", projectIds: ["xdealer"]),
        ])
        let groups = list.sections(byProject: true, at: date("2026-10-25T09:00:00Z"))
        XCTAssertEqual(groups.map(\.project), [nil, "vendetta", "xdealer"])
        XCTAssertEqual(groups.map(\.title), ["Personal", "vendetta", "xdealer"])
        XCTAssertEqual(groups[2].tasks.map(\.id), ["e", "d", "a"])
        XCTAssertEqual(list.count(in: "xdealer"), 2, "done tasks don't count")
        XCTAssertEqual(list.count(in: "dot"), 0)
    }

    /// The calendar's weeks start on Monday, in the hub's zone and whatever the phone's region.
    func testTheHubsWeekStartsOnMonday() {
        let calendar = TaskList(available: true, timezone: athens).calendar
        // Sunday 25 October 2026 ends the week of the 19th, the day the clocks go back.
        for (day, monday) in [("2026-10-25T09:00:00Z", "2026-10-18T21:00:00Z"), ("2026-10-25T22:30:00Z", "2026-10-25T22:00:00Z")] {
            XCTAssertEqual(calendar.dateInterval(of: .weekOfYear, for: date(day))?.start, date(monday), day)
        }
    }

    /// Today ends with the day in the hub's zone, and the sections are read again then.
    func testTasksDueTodayLeadUntilTheHubsDayEnds() {
        let list = TaskList(available: true, tasks: [
            PersonalTask(id: "late", hash: "h", title: "Late", deadline: .moment(date("2026-10-24T08:00:00Z"), zone: athens), projectIds: ["shop"]),
            PersonalTask(id: "today", hash: "h", title: "Today's", deadline: .day("2026-10-24", zone: athens), projectIds: ["shop"]),
            PersonalTask(id: "next", hash: "h", title: "Next", deadline: .day("2026-10-26", zone: athens), projectIds: ["shop"]),
        ], timezone: athens)
        let noon = date("2026-10-24T09:00:00Z")
        XCTAssertEqual(list.sections(byProject: true, at: noon).map(\.title), ["Overdue", "Today", "shop"])
        XCTAssertEqual(list.sections(byProject: true, at: noon).map(\.overdue), [true, false, false])
        XCTAssertEqual(list.sections(byProject: false, at: noon).map(\.title), ["Overdue", "Today", "Upcoming"])
        XCTAssertEqual(list.nextBoundary(after: noon), date("2026-10-24T21:00:00Z"))
        XCTAssertNil(TaskList(available: true).nextBoundary(after: noon))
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
        XCTAssertFalse(daily.isOn, "paused until its last run is checked, so not counted as on")
        XCTAssertEqual(daily.lastOutcome?.status, .uncertain)
        XCTAssertTrue(daily.lastOutcome!.status.troubled)
        XCTAssertNil(daily.nextRun, "blocked until acknowledged")
        XCTAssertEqual(
            daily.config,
            [
                "id": "daily", "cron": "0 9 * * *", "timezone": .string(athens), "new": true, "provider": "claude",
                "cwd": "/w", "tmux_session": "w", "prompt": "Check",
            ])
        let launch = status.schedules[1]
        XCTAssertTrue(launch.consumed)
        XCTAssertEqual(launch.target, .session)
        XCTAssertFalse(launch.onDemand)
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
        XCTAssertEqual(ScheduleRun.missing(["history": []]), [])
        XCTAssertEqual(ScheduleRun.missing(["history": [], "missing": ["mini did not answer"]]), ["mini did not answer"])
        XCTAssertNil(runs[0].finished)
        XCTAssertTrue(runs[0].manual)
        XCTAssertEqual(runs[0].status.label, "Outcome unknown")
        XCTAssertEqual(runs[1].tmuxSession, "w")
        XCTAssertEqual(runs[1].topic, "t7")
        XCTAssertNil(runs[0].topic)
    }

    func testAReusingOnDemandScheduleShowsItsAgentAndSavesAsItCame() {
        let status = SchedulerStatus(json: [
            "running": true,
            "schedules": [
                [
                    "schedule": [
                        "id": "standup", "on_demand": true, "reuse": true, "provider": "claude", "enabled": true,
                        "cwd": "/w", "tmux_session": "w", "prompt": "Summarize",
                    ],
                    "conversation": [
                        "provider": "claude", "session_id": "s9", "conversation_key": "conv-9", "since_ms": 1_000_000,
                    ],
                ],
                ["schedule": ["id": "fresh", "cron": "0 9 * * *", "reuse": true, "provider": "omp", "cwd": "/w", "tmux_session": "w", "prompt": "p"]],
            ],
        ])
        let standup = status.schedules[1]
        XCTAssertEqual(standup.id, "standup")
        XCTAssertTrue(standup.onDemand)
        XCTAssertEqual(standup.target, .reuse)
        XCTAssertEqual(standup.conversation?.conversationKey, "conv-9")
        XCTAssertEqual(standup.conversation?.sessionId, "s9")
        XCTAssertEqual(standup.conversation?.since, Date(timeIntervalSince1970: 1000))
        XCTAssertEqual(
            standup.config,
            ["id": "standup", "on_demand": true, "reuse": true, "provider": "claude", "cwd": "/w", "tmux_session": "w", "prompt": "Summarize"])
        // Before its first run, a reusing schedule has no agent yet.
        XCTAssertEqual(status.schedules[0].target, .reuse)
        XCTAssertFalse(status.schedules[0].onDemand)
        XCTAssertNil(status.schedules[0].conversation)
        XCTAssertNil(status.schedules[0].config["on_demand"].bool)
        KnownHarnesses.current = ["claude": "Claude", "codex": "Codex", "omp": "OMP"].sorted { $0.key < $1.key }.map {
            WireHarness(id: $0.key, name: $0.value, logo: nil, capabilities: ["launch", "transcripts"], efforts: [], launchable: true, running: true)
        }
        defer { KnownHarnesses.current = [] }
        XCTAssertEqual(ScheduleTarget.reuse.providers, ["claude", "codex", "omp"])
        XCTAssertEqual(ScheduleTarget.reuse.label, "Same agent each time")
    }

    func testARunSaysWhatTriggeredItAndWhichAgentItReplaced() {
        let runs = ScheduleRun.list([
            "history": [
                ["id": "standup", "occurrence": "webhook:deploy:run-1", "status": "submitted", "started_ms": 1000,
                 "receipt": ["replaced": ["session_id": "s1", "reason": "deleted"]]],
                ["id": "standup", "occurrence": "manual:2", "status": "submitted", "started_ms": 2000,
                 "receipt": ["replaced": ["session_id": "s2", "reason": "missing"]]],
            ]
        ])
        XCTAssertEqual(runs[1].trigger, "webhook deploy")
        XCTAssertFalse(runs[1].manual)
        XCTAssertEqual(runs[1].replaced?.sessionId, "s1")
        XCTAssertEqual(runs[1].replacedReason, "was deleted")
        XCTAssertNil(runs[0].trigger)
        XCTAssertTrue(runs[0].manual)
        XCTAssertEqual(runs[0].replacedReason, "was gone from its harness")
    }

    func testSchedulesAndPreviewsCarryTheSchedulersTiming() {
        let status = SchedulerStatus(json: [
            "running": true,
            "schedules": [
                [
                    "schedule": ["id": "daily", "cron": "0 9 * * *", "enabled": true, "cwd": "/w", "tmux_session": "w", "prompt": "p"],
                    "next_run": "2026-10-25T07:00:00Z", "description": "Every day at 09:00",
                ]
            ],
        ])
        XCTAssertEqual(status.schedules[0].nextRun, date("2026-10-25T07:00:00Z"))
        XCTAssertEqual(status.schedules[0].description, "Every day at 09:00")
        let preview = TimingPreview(json: ["next_run": "2026-10-26T06:30:00Z", "description": "Weekdays at 08:30"])
        XCTAssertEqual(preview.next, date("2026-10-26T06:30:00Z"))
        XCTAssertEqual(preview.description, "Weekdays at 08:30")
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

    func queueSnapshot(_ epoch: String, _ seq: Int, _ queues: [JSON]) -> JSON {
        [
            "type": "snapshot", "epoch": .string(epoch), "seq": .number(Double(seq)), "device": "d",
            "features": ["personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900], "groups": [],
            "topics": [], "messages": [], "root_read": "0", "queues": .array(queues),
        ]
    }

    func testQueuesFollowEventsAndRestartsKeepUnsentItemsForTheOwner() {
        var state = ChatState()
        _ = state.apply(queueSnapshot("e1", 1, [
            ["topic": "t", "items": [["id": "1", "text": "first"], ["id": "2", "text": "second"]], "paused": false],
        ]))
        XCTAssertEqual(state.queues["t"]?.items.map(\.text), ["first", "second"])
        _ = state.apply(["type": "queue", "seq": 2, "topic": "t", "items": [["id": "2", "text": "second"]], "sending": "1", "paused": false])
        XCTAssertEqual(state.queues["t"]?.sending, "1")
        XCTAssertEqual(state.queues["t"]?.items.map(\.id), ["2"])
        // The same server resyncing keeps nothing aside.
        _ = state.apply(queueSnapshot("e1", 3, []))
        XCTAssertTrue(state.droppedQueues.isEmpty)
        _ = state.apply(queueSnapshot("e1", 4, [
            ["topic": "t", "items": [["id": "2", "text": "second"]], "paused": false],
        ]))
        // A restarted server lost the queue; only unsent items are kept aside.
        _ = state.apply(queueSnapshot("e2", 1, []))
        XCTAssertNil(state.queues["t"])
        XCTAssertEqual(state.droppedQueues["t"]?.map(\.text), ["second"])
        _ = state.apply(["type": "queue", "seq": 2, "topic": "t", "items": [], "paused": false])
        XCTAssertNil(state.queues["t"])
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

    func testHistoryAndProjectsKeepTheServersOrder() {
        let entries = HistoryEntry.list([
            "entries": [
                ["id": "h3", "title": "Codex", "provider": "codex", "project": "mux", "state": "running", "updated_ms": 1000, "conversation_key": "", "kept": false, "muted": false, "ephemeral": false],
                [
                    "id": "h1", "title": "Personal coach", "provider": "claude", "project": "coach", "state": "exited", "updated_ms": 3000,
                    "topic": "t9", "conversation_key": "vendetta:conversation:v1/6:claude/3:abc", "kept": false, "muted": false, "ephemeral": false,
                ],
            ]
        ])
        XCTAssertEqual(entries.map(\.id), ["h3", "h1"])
        XCTAssertEqual(entries[1].state, .exited)
        XCTAssertTrue(entries[1].exited)
        XCTAssertEqual(entries[1].topic, "t9")
        XCTAssertEqual(entries[1].conversationKey, "vendetta:conversation:v1/6:claude/3:abc")
        XCTAssertTrue(entries[1].matches("coach"))
        XCTAssertFalse(entries[1].matches("shop"))
    }

    func testADeletionNamesTheChatOrConversationAndReadsAsAsked() {
        let entries = HistoryEntry.list([
            "entries": [
                ["id": "h1", "title": "Coach", "provider": "claude", "project": "coach", "state": "exited", "updated_ms": 1,
                 "conversation_key": "k", "kept": false, "muted": false, "ephemeral": false],
                ["id": "h2", "title": "Docs", "provider": "claude", "project": "coach", "state": "exited", "updated_ms": 1,
                 "topic": "t-docs", "conversation_key": "", "kept": false, "muted": false, "ephemeral": false],
            ]
        ])
        let coach = AgentDeletion(entry: entries[0])
        XCTAssertEqual(coach.args, ["conversation_key": "k"])
        XCTAssertEqual(AgentDeletion(entry: entries[1]).args, ["topic": "t-docs"], "an entry with no key goes by its chat")
        let chat = AgentDeletion.chat("t-lead", title: "Release lead")
        XCTAssertEqual(chat.args, ["topic": "t-lead"])
        XCTAssertEqual(AgentDeletion.question([chat]), "Delete Release lead?")
        XCTAssertEqual(AgentDeletion.question([chat, coach]), "Delete 2 chats?")
        XCTAssertTrue(AgentDeletion.message([chat]).hasPrefix("This deletes the chat and its history"))
        XCTAssertTrue(AgentDeletion.message([chat, coach]).hasPrefix("This deletes the chats and their history"))
        let gone = [chat.deleted(), coach.deleted()]
        func said(_ deleted: [DeletedChat], _ stayed: [StayedChat] = []) -> [String] {
            let toast = AgentDeletion.outcome(deleted: deleted, stayed: stayed)
            return [toast.text, toast.tone]
        }
        XCTAssertEqual(said([gone[0]]), ["Deleted Release lead", "done"])
        XCTAssertEqual(said(gone), ["Deleted 2 chats", "done"])
        let refused = "It is kept; stop keeping it first. Nothing was deleted."
        XCTAssertEqual(said([], [chat.stayed(refused)]), [refused, "error"])
        XCTAssertEqual(said([gone[0]], [coach.stayed(refused)]),
            ["Deleted 1 of 2. \(coach.title) was not deleted: It is kept; stop keeping it first.", "error"])
        XCTAssertEqual(said([], [chat.stayed("Late.", uncertain: true), coach.stayed("Late.", uncertain: true)]),
            ["Release lead and \(coach.title): Late.", "error"])
        let goesOn = chat.deleted(continues: "Its turn may go on.")
        XCTAssertEqual(said([goesOn]), ["Deleted Release lead. Its turn may go on.", "warning"])
        XCTAssertEqual(said([goesOn, gone[1]]), ["Deleted 2 chats. Release lead: Its turn may go on.", "warning"])
    }
}
