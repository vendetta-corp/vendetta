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
        let api = WireDeclared(folder: "/src/shop", worker: nil, id: "api", paused: true, idle_stopped: false, failed: nil)
        XCTAssertEqual(ProjectFile.start(api), ["folder": "/src/shop", "id": "api"])
        // Another worker's file is decided on there.
        var theirs = shop
        theirs.worker = "lab"
        XCTAssertEqual(theirs.trust(), ["folder": "/src/shop", "at": "lab", "trusted": true, "hash": "h1"])
        XCTAssertEqual(theirs.start(shop.agents[1]), ["folder": "/src/shop", "at": "lab", "id": "api"])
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
        let lines = placed.rows[0].lines(folded: FoldedTeams())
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
        api.declared = WireDeclared(folder: "/src/shop", worker: nil, id: "api", paused: true, idle_stopped: false, failed: nil)
        let placed = files.placing(TreeSection(id: "shop", title: "shop", rows: [TreeRow(topic: api)]), project: "shop")!
        // The lead has no chat here (none by key without history): a placeholder heads
        // its team, and docs, under the chat of api, sits beneath it.
        XCTAssertEqual(placed.rows.map(\.topic.title), ["API", "Lead"])
        XCTAssertEqual(placed.rows[0].team.map(\.topic.title), ["docs"])
        XCTAssertEqual(placed.rows[1].team.map(\.topic.title), ["web"])
        XCTAssertEqual(placed.topics.filter { $0.title == "API" }.count, 1)
    }

    /// Two workers may each run a file in the same folder: a row, a chat, and
    /// what is asked about one name its worker beside the folder.
    func testOneFoldersFilesOnTwoWorkersAreToldApart() throws {
        func file(_ worker: String, _ name: String) -> JSON {
            ["folder": "/src/shop", "worker": .string(worker), "project": "shop", "hash": .string(worker), "state": "trusted", "trusted": true,
             "agents": [["id": "lead", "name": .string(name), "state": "paused", "provider": "claude"]]]
        }
        let files = ProjectFiles(json: ["files": [file("arch", "Arch lead"), file("lab", "Lab lead")]])
        XCTAssertEqual(Set(files.files.map(\.id)).count, 2)
        let rows = try XCTUnwrap(files.placing(nil, project: "shop")).rows.map(\.topic)
        XCTAssertEqual(Set(rows.map(\.id)).count, 2)
        XCTAssertEqual(rows.compactMap { files.agent($0.declared)?.name }, ["Arch lead", "Lab lead"])
        let lab = try XCTUnwrap(files.files.first { $0.declares(rows[1].declared) })
        XCTAssertEqual(lab.worker, "lab")
        XCTAssertEqual(lab.runsOn, "It runs on lab.\n\n")
        let start: JSON = ["folder": "/src/shop", "at": "lab", "id": "lead"]
        XCTAssertEqual(lab.start(lab.agents[0]), start)
        XCTAssertEqual(ProjectFile.start(try XCTUnwrap(rows[1].declared)), start)
        XCTAssertEqual(lab.trust(false), ["folder": "/src/shop", "at": "lab", "trusted": false, "hash": "lab"])
    }

    /// Replays fixtures/kit/declared.json's placing cases through `placing`,
    /// as the web does. Rows nest by depth, so a case whose rows start deeper
    /// than the top is the kit's alone.
    func testDeclaredAgentsArePlacedAsTheKitPlacesThem() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/declared.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        for c in fixture["cases"].array ?? [] {
            let name = c["name"].string ?? ""
            func topic(_ row: JSON) -> Topic {
                var topic = Topic(id: row["id"].string ?? "", title: row["id"].string ?? "", state: .idle)
                if let folder = row["folder"].string, let id = row["declared"].string {
                    topic.declared = WireDeclared(folder: folder, worker: row["worker"].string, id: id, paused: false, idle_stopped: false, failed: nil)
                }
                return topic
            }
            let rows = c["rows"].array ?? []
            guard (rows.first?["depth"].int ?? 0) == 0 else { continue }
            var at = 0
            func level(_ above: Int) -> [TreeRow] {
                var found: [TreeRow] = []
                while at < rows.count, rows[at]["depth"].int ?? 0 > above {
                    let row = rows[at]
                    at += 1
                    found.append(TreeRow(topic: topic(row), team: level(row["depth"].int ?? 0)))
                }
                return found
            }
            let section = TreeSection(id: "p", title: "p", rows: level(-1))
            let files = (c["files"].array ?? []).map { file -> JSON in
                let agents = (file["agents"].array ?? []).map { agent -> JSON in
                    guard case .object(var fields) = agent else { return agent }
                    fields["state"] = .string(fields["superseded"]?.bool == true ? "superseded" : "paused")
                    fields["superseded"] = nil
                    fields["provider"] = .string("claude")
                    return .object(fields)
                }
                return ["folder": file["folder"], "worker": file["worker"], "project": "p", "state": "trusted", "trusted": true, "agents": .array(agents)]
            }
            var keys: [String: JSON] = [:]
            if case .object(let found) = c["keys"] { keys = found }
            let history = keys.map { key, chat in
                HistoryEntry(
                    wire: WireHistoryEntry(
                        id: key, title: "", provider: "claude", project: "p", state: .running, updated_ms: 0, topic: chat.string,
                        conversation_key: key, muted: false, kept: false, ephemeral: false, deletes_ms: nil, sandbox: nil, declared: nil,
                        shared: nil, avatar: nil))
            }
            let placed = ProjectFiles(json: ["files": .array(files)]).placing(section, project: "p", history: history)
            let shape = TreeSection.flat(placed?.rows ?? []).map { row -> String in
                guard row.topic.isPlaceholder else { return "\(row.topic.id)@\(row.depth)" }
                let manager = row.topic.managers.first.map { "<" + ($0.split(separator: "#").last.map(String.init) ?? $0) } ?? ""
                return "+\(row.topic.declared?.id ?? "")@\(row.depth)\(manager)\(row.topic.manager ? "!" : "")"
            }
            // Elsewhere chats are the web's: iOS's section already holds the project's exited chats.
            if c["elsewhere"].array?.isEmpty == false { continue }
            XCTAssertEqual(shape, (c["placed"].array ?? []).compactMap(\.string), name)
        }
    }

    /// A declared agent is never renamed or moved between teams here; its stop
    /// is Pause, and Start shows while it is paused or failed.
    func testDeclaredAgentsMenusOfferOnlyWhatTheWorkerTakes() {
        let declared: JSON = ["folder": "/src/shop", "id": "api", "paused": false, "idle_stopped": false]
        var topic = engineTopic("a", "API", "idle", ["manager": true, "managers": ["lead"], "declared": declared])
        var actions = ChatAction.menu(for: topic, interrupt: false).flatMap { $0 }
        XCTAssertFalse(actions.contains(.rename))
        XCTAssertFalse(actions.contains(.removeFromManager))
        XCTAssertFalse(actions.contains(.stopManaging))
        XCTAssertFalse(actions.contains(.stop))
        XCTAssertFalse(actions.contains(.start))
        XCTAssertTrue(actions.contains(.pause))
        XCTAssertTrue(actions.contains(.teamChoices))
        XCTAssertTrue(actions.contains(.delete))
        topic = engineTopic(
            "a", "API", "exited",
            ["manager": true, "managers": ["lead"],
             "declared": ["folder": "/src/shop", "id": "api", "paused": false, "idle_stopped": false, "failed": "start_uncertain"]])
        actions = ChatAction.menu(for: topic, interrupt: false).flatMap { $0 }
        XCTAssertTrue(actions.contains(.start))
        XCTAssertFalse(actions.contains(.pause))
        XCTAssertEqual(topic.declared?.stateLabel, "Failed · its start was not confirmed")
        XCTAssertEqual(StopWording(topic).verb, "Pause")
        topic = engineTopic("a", "API", "exited", ["manager": true, "managers": ["lead"]])
        XCTAssertEqual(StopWording(topic).button, "Stop agent")
        XCTAssertTrue(ChatAction.menu(for: topic, interrupt: false).flatMap { $0 }.contains(.rename))
    }

    /// Why a declared agent is stopped is asked of the kit once for each state, running as declared among them.
    func testADeclaredAgentsStateIsAskedOnce() {
        func labels() -> [String?] {
            [(false, false, nil), (true, false, nil), (false, true, nil), (false, false, "crash_loop")].map { (paused: Bool, idle: Bool, failed: String?) in
                WireDeclared(folder: "/src/shop", worker: nil, id: "api", paused: paused, idle_stopped: idle, failed: failed).stateLabel
            }
        }
        let first = labels()
        XCTAssertEqual(Array(first.prefix(3)), [nil, "Paused", "Stopped while idle"])
        XCTAssertEqual(first[3]?.hasPrefix("Failed · "), true)
        KitCalls.counting = true
        defer { KitCalls.counting = false }
        let before = KitCalls.count
        XCTAssertEqual(labels(), first)
        XCTAssertEqual(KitCalls.count, before, KitCalls.since(before))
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
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": fields])
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t"]?.declared, topic.declared)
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
