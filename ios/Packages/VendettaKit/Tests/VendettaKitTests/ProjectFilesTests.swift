import XCTest

@testable import VendettaKit

final class ProjectFilesTests: XCTestCase {
    static let docs: JSON = ["id": "docs", "state": "awaiting_approval", "manager": "api", "provider": "omp"]
    let json: JSON = [
        "type": "project_files", "seq": 9,
        "files": [
            [
                "folder": "/src/shop", "project": "shop", "hash": "h1", "state": "trusted", "trusted": true,
                "agents": [
                    ["id": "lead", "name": "Lead", "state": "running", "conversation_key": "claude:1", "provider": "claude",
                     "manages": true],
                    ["id": "api", "name": "API", "state": "paused", "manager": "lead", "provider": "codex", "manages": true],
                    ["id": "web", "state": "failed", "reason": "crash_loop", "manager": "lead", "provider": "claude"],
                    docs,
                    ["id": "old", "state": "superseded", "provider": "claude"],
                ],
                "schedules": [["id": "nightly", "cron": "0 3 * * *", "agent": "lead", "provider": "claude"]],
                "pending": [
                    ["kind": "agent", "id": "docs", "agent": docs],
                    ["kind": "schedule", "id": "weekly", "schedule": ["id": "weekly", "provider": "codex", "reuse": true]],
                ],
            ],
            ["folder": "/src/blog", "project": "blog", "hash": "h2", "state": "untrusted", "trusted": false],
            ["folder": "/src/bad", "project": "bad", "state": "invalid", "trusted": true, "error": "line 3: unknown key `nmae`"],
            // A file the app can't read is left out; the rest stay.
            ["folder": "/src/new", "project": "new", "state": "trusted", "trusted": true, "agents": [["id": "x", "state": "dancing", "provider": "omp"]]],
        ],
    ]

    /// The event replaces the files.
    func testTheEventReplacesTheProjectFiles() {
        var state = ChatState()
        XCTAssertEqual(state.apply(json), [])
        let files = state.projectFiles
        XCTAssertEqual(files.files.map(\.project), ["shop", "blog", "bad"])
        let shop = files.files[0]
        XCTAssertEqual(shop.agents.map(\.id), ["lead", "api", "web", "docs", "old"])
        XCTAssertEqual(shop.agents[2].detail, "Failed · kept exiting")
        XCTAssertEqual(shop.agents[3].detail, "Awaiting approval")
        XCTAssertEqual(shop.agents[2].title, "web")
        XCTAssertEqual(shop.agents[1].manager, "lead")
        XCTAssertEqual(shop.agents.filter(\.startable).map(\.id), ["api", "web"])
        XCTAssertEqual(shop.pending.map(shop.label), ["Agent docs", "Schedule weekly"])
        XCTAssertEqual(shop.pending.map(\.key), ["agent:docs", "schedule:weekly"])
        XCTAssertEqual(files.files[2].error, "line 3: unknown key `nmae`")
        XCTAssertEqual(files.files[2].hash, "")
        XCTAssertEqual(files.files(in: "blog").map(\.state), [.untrusted])
        // A later list replaces it whole.
        _ = state.apply(["type": "project_files", "seq": 10, "files": []])
        XCTAssertEqual(state.projectFiles.files, [])
    }

    /// Trust and approval send back the hash the owner saw; a `changed` refusal is told apart.
    func testDecisionsCarryTheHashShown() {
        let shop = ProjectFiles(json: json).files[0]
        XCTAssertEqual(shop.trust(), ["folder": "/src/shop", "trusted": true, "hash": "h1"])
        XCTAssertEqual(shop.trust(false)["trusted"], false)
        XCTAssertEqual(
            shop.approve(shop.pending[1]), ["folder": "/src/shop", "kind": "schedule", "id": "weekly", "hash": "h1"])
        XCTAssertEqual(ProjectFile.start(folder: "/src/shop", id: "api"), ["folder": "/src/shop", "id": "api"])
        XCTAssertTrue(ProjectFile.changed("changed: /src/shop's vendetta.toml changed since it was shown; look at it again"))
        XCTAssertFalse(ProjectFile.changed("Not the owner"))
        XCTAssertFalse(ProjectFile.changed(nil))
    }

    /// Declared agents with no chat show in their project as placeholders,
    /// nested by their declared manager: beneath the lead's chat, found by its
    /// conversation key, and the approval-waiting one under its placeholder manager.
    func testAgentsWithoutAChatNestByTheirDeclaredManager() {
        let files = ProjectFiles(json: json)
        let lead = Topic(id: "t-lead", title: "Lead", state: .running, manager: true)
        XCTAssertEqual(files.files[0].schedules.map(\.id), ["nightly"])
        let solo = Topic(id: "t-solo", title: "Solo", state: .idle)
        let section = TreeSection(id: "shop", title: "shop", rows: [TreeRow(topic: lead), TreeRow(topic: solo)])
        var history = [HistoryEntry]()
        history.append(
            HistoryEntry(
                wire: WireHistoryEntry(
                    id: "h", title: "Lead", provider: "claude", project: "shop", state: .running, updated_ms: 0, topic: "t-lead",
                    conversation_key: "claude:1", muted: false, kept: false, ephemeral: false, deletes_ms: nil, sandbox: nil, declared: nil, shared: nil, avatar: nil)))
        let placed = files.placing(section, project: "shop", history: history)!
        XCTAssertEqual(placed.rows.map(\.id), ["t-lead", "t-solo"])
        let team = placed.rows[0].team
        XCTAssertEqual(team.map(\.topic.title), ["API", "web"])
        XCTAssertTrue(team.allSatisfy(\.topic.isPlaceholder))
        XCTAssertEqual(team.map(\.topic.managers), [["t-lead"], ["t-lead"]])
        XCTAssertEqual(team[0].topic.declared?.paused, true)
        XCTAssertEqual(team[0].topic.state, .exited)
        XCTAssertEqual(team[1].topic.declared?.failed, "crash_loop")
        XCTAssertTrue(team[0].topic.manager)
        XCTAssertEqual(team[0].team.map(\.topic.title), ["docs"])
        XCTAssertEqual(team[0].team[0].topic.managers, [team[0].topic.id])
        let lines = placed.rows[0].lines(folded: FoldedTeams(), searching: false)
        XCTAssertEqual(lines.map(\.depth), [0, 1, 2, 1])
        // A superseded agent runs on as an ordinary chat: no placeholder.
        XCTAssertFalse(placed.topics.contains { $0.title == "old" })
        // Another project is untouched, and a project with no file too.
        XCTAssertNil(files.placing(nil, project: "elsewhere"))
        XCTAssertEqual(files.placing(section, project: "elsewhere"), section)
    }

    /// A chat that carries its declaration stands for the agent; with no chat
    /// for the manager, its members head the section.
    func testAChatWithTheDeclarationReplacesItsPlaceholder() {
        let files = ProjectFiles(json: json)
        var api = Topic(id: "t-api", title: "API", state: .exited)
        api.declared = WireDeclared(folder: "/src/shop", id: "api", paused: true, idle_stopped: false, failed: nil)
        let placed = files.placing(TreeSection(id: "shop", title: "shop", rows: [TreeRow(topic: api)]), project: "shop")!
        // The lead has no chat here (none by key without history): a placeholder heads
        // its team, and docs, under the chat of api, sits beneath it.
        XCTAssertEqual(placed.rows.map(\.topic.title), ["API", "Lead"])
        XCTAssertEqual(placed.rows[0].team.map(\.topic.title), ["docs"])
        XCTAssertEqual(placed.rows[1].team.map(\.topic.title), ["web"])
        XCTAssertEqual(placed.topics.filter { $0.title == "API" }.count, 1)
    }

    /// A declared agent is never renamed or moved between teams here; its stop
    /// is Pause, and Start shows while it is paused or failed.
    func testDeclaredAgentsMenusOfferOnlyWhatTheWorkerTakes() {
        var topic = Topic(id: "a", title: "API", state: .idle, manager: true, managers: ["lead"])
        topic.declared = WireDeclared(folder: "/src/shop", id: "api", paused: false, idle_stopped: false, failed: nil)
        var actions = ChatAction.menu(for: topic, interrupt: false, pinned: false).flatMap { $0 }
        XCTAssertFalse(actions.contains(.rename))
        XCTAssertFalse(actions.contains(.removeFromManager))
        XCTAssertFalse(actions.contains(.stopManaging))
        XCTAssertFalse(actions.contains(.stop))
        XCTAssertFalse(actions.contains(.start))
        XCTAssertTrue(actions.contains(.pause))
        XCTAssertTrue(actions.contains(.teamChoices))
        XCTAssertTrue(actions.contains(.delete))
        topic.state = .exited
        topic.declared = WireDeclared(folder: "/src/shop", id: "api", paused: false, idle_stopped: false, failed: "start_uncertain")
        actions = ChatAction.menu(for: topic, interrupt: false, pinned: false).flatMap { $0 }
        XCTAssertTrue(actions.contains(.start))
        XCTAssertFalse(actions.contains(.pause))
        XCTAssertEqual(topic.declared?.stateLabel, "Failed · start uncertain")
        XCTAssertEqual(StopWording(topic).verb, "Pause")
        topic.declared = nil
        XCTAssertEqual(StopWording(topic).button, "Stop Agent")
        XCTAssertTrue(ChatAction.menu(for: topic, interrupt: false, pinned: false).flatMap { $0 }.contains(.rename))
    }

    /// The topic's declaration comes from the wire and survives saving.
    func testATopicKeepsItsDeclaration() throws {
        let fields: JSON = [
            "id": "t", "title": "API", "state": "idle", "master": false, "manager": false, "read": "0", "created_ms": 0,
            "muted": true, "kept": false, "ephemeral": false, "reload_pending": false, "declared": ["folder": "/src/shop", "id": "api", "paused": false, "idle_stopped": false],
        ]
        let wire = try fields.decode(WireTopic.self)
        let topic = Topic(wire: wire)
        XCTAssertEqual(topic.declared?.id, "api")
        XCTAssertNil(topic.declared?.stateLabel)
        let saved = try JSONDecoder().decode(Topic.self, from: JSONEncoder().encode(topic))
        XCTAssertEqual(saved.declared, topic.declared)
    }

    /// A file's schedule is read-only, with the file it comes from.
    func testFileSchedulesAreReadOnly() {
        let record: JSON = [
            "schedule": [
                "id": "file-0123456789ab-nightly", "cron": "0 3 * * *", "prompt": "Review", "enabled": true,
                "source": ["kind": "file", "folder": "/src/shop", "id": "nightly", "agent": "lead"],
            ]
        ]
        let schedule = Schedule(record: record)!
        XCTAssertTrue(schedule.readOnly)
        XCTAssertEqual(schedule.file, ScheduleSource(folder: "/src/shop", id: "nightly", agent: "lead"))
        XCTAssertEqual(schedule.title, "nightly")
        let mine = Schedule(record: ["schedule": ["id": "mine", "prompt": "x"]])!
        XCTAssertFalse(mine.readOnly)
        XCTAssertEqual(mine.title, "mine")
    }
}

final class ProjectFileSummaryTests: XCTestCase {
    /// Trust lists exactly what starts and runs; approval, the item's own.
    func testTrustAndApprovalSayWhatStarts() throws {
        let api: JSON = ["id": "api", "state": "untrusted", "provider": "codex", "manager": "lead"]
        let fields: JSON = [
            "folder": "/src/shop", "project": "shop", "hash": "h", "state": "untrusted",
            "agents": [
                ["id": "lead", "name": "Lead", "state": "untrusted", "provider": "claude", "model": "opus", "effort": "medium",
                 "manages": true],
                api,
                ["id": "old", "state": "superseded", "provider": "omp"],
            ],
            "schedules": [
                ["id": "nightly", "cron": "0 3 * * *", "timezone": "Europe/Athens", "agent": "lead", "provider": "claude"],
                ["id": "deps", "cron": "0 9 * * 1", "provider": "codex", "reuse": true, "cwd": "/src/shop/backend"],
                ["id": "hook", "provider": "claude", "cwd": "/src/shop"],
            ],
            "pending": [
                ["kind": "agent", "id": "docs", "agent": ["id": "docs", "name": "Docs", "state": "awaiting_approval", "provider": "omp",
                                                          "manager": "api"]],
                ["kind": "schedule", "id": "once", "schedule": ["id": "once", "at": "2026-12-01T09:00:00+02:00", "provider": "claude"]],
                ["kind": "agent", "id": "api", "agent": api],
            ],
        ]
        let file = ProjectFile(wire: try fields.decode(WireProjectFile.self))
        XCTAssertEqual(file.trustSummary, [
            "Agent Lead: claude · opus · medium · manages a team",
            "Agent api: codex · in Lead's team",
            "Schedule nightly: cron 0 3 * * * (Europe/Athens) · prompts lead",
            "Schedule deps: cron 0 9 * * 1 · same agent each run · codex · in /src/shop/backend",
            "Schedule hook: run by hand or webhook · new agent each run · claude · in /src/shop",
        ])
        XCTAssertEqual(file.summary(file.pending[0]), "Agent Docs: omp · in api's team")
        XCTAssertEqual(file.summary(file.pending[1]), "Schedule once: once at 2026-12-01T09:00:00+02:00 · new agent each run · claude")
        XCTAssertEqual(file.runLine(file.pending[2]), "codex · in Lead's team")
    }
}

final class ProjectFileTrustTests: XCTestCase {
    func file(_ fields: JSON) throws -> ProjectFile {
        ProjectFile(wire: try fields.decode(WireProjectFile.self))
    }

    /// Trust only for an untrusted folder whose file checks; Untrust only for a
    /// trusted folder, an invalid file's included; never both.
    func testTrustAndUntrustFollowTheFoldersTrust() throws {
        let fresh = try file(["folder": "/a", "project": "a", "hash": "h", "state": "untrusted", "trusted": false])
        XCTAssertTrue(fresh.canTrust)
        XCTAssertFalse(fresh.canUntrust)
        // An untrusted file that doesn't check: shown with its error, not trusted until fixed.
        let broken = try file([
            "folder": "/b", "project": "b", "hash": "h", "state": "untrusted", "trusted": false, "error": "line 2: bad",
        ])
        XCTAssertFalse(broken.canTrust)
        XCTAssertFalse(broken.canUntrust)
        XCTAssertEqual(broken.note, "It doesn't check, so it can't be trusted yet. Fix the file first.")
        // Invalid always means a trusted folder.
        let invalid = try file([
            "folder": "/c", "project": "c", "hash": "h", "state": "invalid", "trusted": true, "error": "line 3: bad",
        ])
        XCTAssertFalse(invalid.canTrust)
        XCTAssertTrue(invalid.canUntrust)
        XCTAssertEqual(invalid.note, "It doesn't check, so nothing changed from it. What it declared runs on as it was.")
        let missing = try file(["folder": "/d", "project": "d", "state": "missing", "trusted": true])
        XCTAssertTrue(missing.canUntrust)
        XCTAssertFalse(missing.canTrust)
        // `trusted` left out reads as false.
        let bare = try file(["folder": "/e", "project": "e", "hash": "h", "state": "untrusted"])
        XCTAssertFalse(bare.trusted)
        XCTAssertTrue(bare.canTrust)
    }
}
