import Foundation
import XCTest

@testable import VendettaKit

/// People, sandbox projects, and shares (docs/app-protocol.md, "People" to "Shares").
final class SharingTests: XCTestCase {
    let groceries: JSON = ["name": "groceries", "state": "running"]

    func topic(_ fields: [String: JSON] = [:]) -> JSON {
        var topic: [String: JSON] = [
            "id": "t1", "title": "Grocery list", "state": "idle", "group": "g", "master": false, "manager": false,
            "read": "0", "created_ms": 0, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false,
        ]
        for (key, value) in fields { topic[key] = value }
        return .object(topic)
    }

    func chat(_ fields: [String: JSON] = [:]) -> Topic { Topic(wire: try! topic(fields).decode(WireTopic.self)) }

    func shared(_ state: String = "linked") -> JSON { ["by": "Georgi", "state": .string(state)] }

    // MARK: Chats and groups

    func testAReceivedChatCarriesItsSharerAndIsSaved() throws {
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["sandbox": groceries, "shared": shared()])])
        let chat = try XCTUnwrap(state.topics["t1"])
        XCTAssertEqual(chat.shared, WireSharedFrom(by: "Georgi", state: .linked))
        XCTAssertEqual(chat.shared?.label, "Shared by Georgi")
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.topics["t1"]?.shared, chat.shared)
        // A chat saved before sharing is this person's own.
        let old = try JSONDecoder().decode(
            Topic.self, from: Data(#"{"id":"t","title":"a","state":"idle","master":false,"read":0,"createdMs":0}"#.utf8))
        XCTAssertNil(old.shared)
        XCTAssertEqual(old.shares, [])
    }

    func testAGivenChatListsWhoSeesIt() {
        let one = chat(["sandbox": groceries, "shares": [["id": "s1", "name": "Ana"]]])
        XCTAssertEqual(sharedWith(one.shares), "Shared with Ana")
        let shares = ["Ana", "Ben", "Ana", "Cleo", "Dan", "Eve"].enumerated().map { WireShareTo(id: "s\($0.offset)", name: $0.element) }
        XCTAssertNil(sharedWith([]))
        XCTAssertEqual(sharedWith(Array(shares.prefix(2))), "Shared with Ana and Ben")
        XCTAssertEqual(sharedWith(Array(shares.prefix(4))), "Shared with Ana, Ben, and Cleo")
        XCTAssertEqual(sharedWith(shares), "Shared with Ana, Ben, and 3 others")
    }

    func testAGroupCarriesItsSharerAndSandbox() throws {
        var state = ChatState()
        _ = state.apply([
            "type": "snapshot", "epoch": "e", "seq": 1,
            "groups": [["id": "g1", "name": "garden", "shared_by": "Ana", "sandbox": groceries], ["id": "g2", "name": "home"]],
            "topics": [], "messages": [],
        ])
        XCTAssertEqual(state.groups["g1"]?.sharedBy, "Ana")
        XCTAssertEqual(state.groups["g1"]?.sandbox?.name, "groceries")
        XCTAssertNil(state.groups["g2"]?.sharedBy)
        _ = state.apply(["type": "group", "seq": 2, "group": ["id": "g2", "name": "home", "sandbox": groceries]])
        XCTAssertEqual(state.groups["g2"]?.sandbox?.state, .running)
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.groups, state.groups)
    }

    func testOnlyTheOwnersSandboxProjectsAreShareable() {
        XCTAssertTrue(ProjectGroup(id: "g", name: "groceries", sandbox: WireAgentSandbox(name: "groceries", state: .running)).shareable)
        XCTAssertFalse(ProjectGroup(id: "g", name: "shop").shareable, "a host project")
        XCTAssertFalse(
            ProjectGroup(id: "g", name: "garden", sharedBy: "Ana", sandbox: WireAgentSandbox(name: "garden", state: .running)).shareable,
            "another person's")
    }

    func testASharedChatDrivesInFullButLeavesTheSharersActions() {
        let own = chat(["sandbox": groceries]).access
        XCTAssertTrue(own.own && own.drives && own.manages)
        XCTAssertNil(own.composerNote)

        let shared = chat(["sandbox": groceries, "shared": shared()]).access
        XCTAssertTrue(shared.drives)
        XCTAssertFalse(shared.manages)
        XCTAssertNil(shared.composerNote)

        // An unreachable sharer takes no input.
        let down = chat(["sandbox": groceries, "shared": self.shared("unreachable")]).access
        XCTAssertFalse(down.drives)
        XCTAssertEqual(down.composerNote, "Georgi's Vendetta is not reachable. What shows is the last it sent.")
        XCTAssertEqual(
            WireSharedFrom(by: "Georgi", state: .unreachable).accessibilityLabel,
            "Shared by Georgi, Georgi's Vendetta is not reachable")
    }

    func testASharedChatsMenuLeavesOutTheSharersActions() {
        let running = chat(["sandbox": groceries, "state": "running", "shared": shared()])
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: true, pinned: false),
            [[.interrupt], [.voiceNote, .pin, .mute, .terminal]])
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: false, pinned: true, open: true),
            [[.open, .voiceNote], [.unpin, .mute, .terminal]])
        let down = chat(["sandbox": groceries, "state": "running", "shared": shared("unreachable")])
        XCTAssertEqual(ChatAction.menu(for: down, interrupt: true, pinned: false), [[.pin, .mute, .terminal]])
    }

    func testARemovedSharedChatSaysSoAndAnOwnOneDoesNot() {
        var state = ChatState()
        _ = state.apply(["type": "group", "seq": 1, "group": ["id": "g", "name": "groceries", "shared_by": "Georgi"]])
        _ = state.apply(["type": "topic", "seq": 2, "topic": topic(["shared": shared()])])
        _ = state.apply(["type": "topic", "seq": 3, "topic": topic(["id": "t2", "title": "Mine"])])
        XCTAssertEqual(
            state.apply(["type": "topic_deleted", "seq": 4, "topic": "t1"]), [.unshared(topic: "t1", project: "groceries", by: "Georgi")])
        XCTAssertNil(state.topics["t1"])
        XCTAssertEqual(state.apply(["type": "topic_deleted", "seq": 5, "topic": "t2"]), [])
    }

    // MARK: Events

    func testTheAdminFeatureFollowsTheServer() {
        var state = ChatState()
        func features(_ admin: JSON) -> JSON {
            ["personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900, "admin": admin]
        }
        _ = state.apply(["type": "welcome", "epoch": "e", "seq": 0, "device": "d", "features": features(true)])
        XCTAssertTrue(state.admin)
        _ = state.apply(["type": "welcome", "epoch": "e", "seq": 0, "device": "d", "features": features(false)])
        XCTAssertFalse(state.admin)
        _ = state.apply(["type": "welcome", "epoch": "e", "seq": 0, "device": "d", "features": features(nil)])
        XCTAssertFalse(state.admin, "an older server has no admin")
    }

    func testSharingEventsComeOutWholeAndAreNeverReplayed() throws {
        var state = ChatState()
        let effects = state.apply([
            "type": "shares", "seq": 5,
            "given": [["id": "s1", "project": "groceries", "person": "ana", "name": "Ana", "created_ms": 1]],
            "received": [["id": "s2", "project": "garden", "group": "g9", "by": "Ana", "person": "ana", "state": "linked"]],
        ])
        guard case .shares(let shares) = try XCTUnwrap(effects.first) else { return XCTFail("no shares") }
        XCTAssertEqual(shares.given.map(\.id), ["s1"])
        XCTAssertEqual(shares.received(group: "g9")?.id, "s2")
        XCTAssertNil(shares.received(group: nil))
        XCTAssertEqual(shares.given(project: "groceries").map(\.id), ["s1"])
        // Kept apart from the chats: applying it changes nothing they show.
        XCTAssertEqual(state, { var fresh = ChatState(); fresh.seq = 5; return fresh }())
        // A replayed copy brings nothing.
        XCTAssertEqual(state.apply(["type": "shares", "seq": 5, "given": [], "received": []]), [])
        let batch = state.apply([
            "type": "events", "seq": 7,
            "events": [
                ["type": "shares", "seq": 6, "given": [], "received": []],
                [
                    "type": "people", "seq": 7,
                    "people": [
                        ["name": "georgi", "display_name": "Georgi", "admin": true, "me": true, "state": "linked"],
                        ["name": "ana", "display_name": "Ana", "admin": false, "me": false, "state": "linked"],
                        ["name": "eve", "display_name": "Eve", "admin": false, "me": false, "state": "unreachable"],
                    ],
                ],
            ],
        ])
        XCTAssertEqual(batch.first, .shares(.none))
        guard case .people(let people) = try XCTUnwrap(batch.last) else { return XCTFail("no people") }
        XCTAssertEqual(people.me?.name, "georgi")
        XCTAssertEqual(people.others.map(\.name), ["ana", "eve"], "nobody shares with themselves")
        XCTAssertEqual(people.displayName("ana"), "Ana")
    }

    func testSharingResultsSettleTheirRequestWithTheRefusal() {
        var state = ChatState()
        let effects = state.apply([
            "type": "projects_result", "request": "r1", "action": "create", "ok": false, "reason": "not_git",
            "message": "~/notes is not a git repository",
        ])
        XCTAssertEqual(
            effects,
            [.result(RequestResult(request: "r1", ok: false, message: "~/notes is not a git repository", refusal: .notGit))])
        let done = state.apply(["type": "people_result", "request": "r2", "action": "add", "ok": true, "value": ["job": "j1"]])
        guard case .result(let result) = done.first else { return XCTFail("no result") }
        XCTAssertEqual(startedJob(result.value), "j1")
        XCTAssertEqual(startedJob(["job": ["id": "j2"]]), "j2")
        let uncertain = state.apply(["type": "shares_result", "request": "r3", "ok": false, "uncertain": true, "message": "Lost"])
        XCTAssertEqual(uncertain, [.result(RequestResult(request: "r3", ok: false, message: "Lost", uncertain: true))])
    }

    // MARK: Jobs

    func job(_ step: String, _ state: String, error: JSON = nil) -> JSON {
        [
            "id": "j1", "kind": "project_create", "person": "georgi", "target": "groceries", "step": .string(step),
            "steps": ["config", "image", "create", "ready"],
            "labels": ["Write the configuration", "Build the image", "Create the sandbox", "Ready"],
            "state": .string(state), "error": error,
            "started_ms": 10,
        ]
    }

    func testAJobsStepsShowDoneRunningFailedAndWaiting() throws {
        let running = try job("image", "running").decode(WireJob.self)
        XCTAssertEqual(running.progress.map(\.status), [.done, .running, .waiting, .waiting])
        XCTAssertEqual(running.progress.map(\.title), ["Write the configuration", "Build the image", "Create the sandbox", "Ready"])
        XCTAssertEqual(running.kindTitle, "Creating groceries")
        XCTAssertEqual(Jobs([running]).title(running), "Creating groceries")
        let failed = try job("create", "failed", error: "podman: no space left").decode(WireJob.self)
        XCTAssertEqual(failed.progress.map(\.status), [.done, .done, .failed, .waiting])
        let done = try job("ready", "done").decode(WireJob.self)
        XCTAssertEqual(done.progress.map(\.status), [.done, .done, .done, .done])
    }

    /// As the worker gives an `people_add` just started on the admin's own host.
    func testAJobWithNoInstanceOrStepIsStartingWithEveryStepWaiting() throws {
        var state = ChatState()
        let events = state.apply([
            "type": "jobs", "seq": 1,
            "jobs": [
                [
                    "id": "j1", "kind": "people_add", "person": nil, "target": "mira", "step": nil,
                    "steps": ["record", "units"], "state": "running", "started_ms": 10,
                ],
                // As the plugin sends it: both left out.
                ["id": "j2", "kind": "people_add", "target": "ana", "steps": ["record"], "state": "running", "started_ms": 5],
            ],
        ])
        guard case .jobs(let jobs) = events.first else { return XCTFail("no jobs event: \(events)") }
        XCTAssertEqual(jobs.all.map(\.id), ["j1", "j2"])
        let job = try XCTUnwrap(jobs["j1"])
        XCTAssertNil(job.person)
        XCTAssertNil(job.step)
        XCTAssertEqual(job.progress.map(\.status), [.waiting, .waiting])
        XCTAssertEqual(jobs.latest(.peopleAdd, target: "mira")?.id, "j1")
    }

    func testJobsAreAskedForAndTheirListSettlesTheRequest() {
        XCTAssertEqual(SharingRequest.jobs.fields, ["type": "jobs", "action": "list"])
        var state = ChatState()
        let done = state.apply(["type": "jobs_result", "request": "r1", "action": "list", "ok": true, "value": ["jobs": []]])
        guard case .result(let result) = done.first else { return XCTFail("not settled: \(done)") }
        XCTAssertTrue(result.ok)
    }

    func testJobsListNewestFirstAndFindTheirTarget() {
        var state = ChatState()
        var older = job("ready", "done")
        if case .object(var object) = older {
            object["id"] = "j0"
            object["started_ms"] = 1
            older = .object(object)
        }
        guard case .jobs(let jobs) = state.apply(["type": "jobs", "seq": 1, "jobs": [older, job("image", "running")]]).first
        else { return XCTFail("no jobs") }
        XCTAssertEqual(jobs.all.map(\.id), ["j1", "j0"])
        XCTAssertEqual(jobs.latest(.projectCreate, target: "groceries")?.id, "j1")
        XCTAssertEqual(jobs.running.map(\.id), ["j1"])
        XCTAssertEqual(jobs["j0"]?.state, .done)
    }

    /// A job started for a switch carries its title, which its row shows in
    /// place of what its kind does.
    func testAJobsTitleTakesThePlaceOfItsKindsWords() throws {
        var titled = job("image", "running")
        if case .object(var object) = titled {
            object["id"] = "j2"
            object["kind"] = "people_update"
            object["target"] = "ana"
            object["title"] = "Turning Claude on for Ana"
            titled = .object(object)
        }
        let jobs = Jobs(json: ["jobs": [titled, job("ready", "done")]])
        let switched = try XCTUnwrap(jobs.all.first { $0.kind == .peopleUpdate })
        XCTAssertEqual(jobs.title(switched), "Turning Claude on for Ana")
        XCTAssertEqual(switched.kindTitle, "Updating ana")
        let plain = try XCTUnwrap(jobs.all.first { $0.kind == .projectCreate })
        XCTAssertEqual(jobs.title(plain), "Creating groceries")
    }

    // MARK: People

    func testNamesAreCheckedAsTheWorkerChecksThem() {
        XCTAssertNil(displayNameProblem("Ana María"))
        XCTAssertEqual(displayNameProblem("  "), "Give a name.")
        XCTAssertEqual(displayNameProblem(String(repeating: "a", count: 41)), "At most 40 characters.")
        XCTAssertEqual(displayNameProblem("Ana \"the\" Great"), "No quotes or line breaks.")
        XCTAssertEqual(displayNameProblem("Ana\nB"), "No quotes or line breaks.")
        XCTAssertNil(personNameProblem("ana-2"))
        XCTAssertEqual(personNameProblem("Ana"), "Start with a lowercase letter.")
        XCTAssertEqual(personNameProblem("ana b"), "Lowercase letters, digits, dashes, and underscores.")
        XCTAssertEqual(personNameProblem(""), "Give a name.")
    }

    /// A sandbox project's plan lists its conversations, a running one as
    /// stopping, in the worker's order, as the remove sheet shows them.
    func testASandboxProjectsRemovalPlanListsItsConversations() {
        let lines = [
            "The container vendetta-groceries (running): every agent in it ends",
            "Its conversation Shopping list, which runs: it stops, then goes with its chats and topics",
            "Its conversation Meal plan, with its chats and topics",
            "Your checkout /home/nora/projects/groceries stays",
        ]
        let plan = RemovalPlan(["plan": "groceries:0:0123456789abcdef", "lines": .array(lines.map(JSON.string))])
        XCTAssertEqual(plan?.lines, lines)
        XCTAssertEqual(plan?.plan, "groceries:0:0123456789abcdef")
    }

    func testARemovalPlanKeepsItsLines() {
        let plan = RemovalPlan(["plan": "p-1", "lines": ["User ana and /home/ana", "2 paired devices"]])
        XCTAssertEqual(plan, RemovalPlan(plan: "p-1", lines: ["User ana and /home/ana", "2 paired devices"]))
        XCTAssertNil(RemovalPlan(["lines": []]))
    }

    // MARK: Sandbox projects

    func testSandboxProjectsListAndOfferWhatTheirStateAllows() {
        let projects = WireSandboxProject.list([
            "projects": [
                [
                    "name": "groceries", "state": "running", "repo": "~/projects/groceries", "origin": "existing",
                    "image_current": false, "memory": "4g", "agents": 2, "unfetched": ["fix-cart"],
                    "shares": [["id": "s1", "name": "Ana"]],
                ],
                [
                    "name": "garden", "state": "stopped", "repo": "~/projects/garden", "origin": "clone",
                    "image_current": true, "memory": "4g", "agents": 0,
                ],
            ]
        ])
        XCTAssertEqual(projects.map(\.name), ["groceries", "garden"])
        XCTAssertTrue(projects[0].canStop && !projects[0].canStart && projects[0].canFetch)
        XCTAssertTrue(projects[1].canStart && !projects[1].canStop)
        XCTAssertEqual(projects[0].unfetched, ["fix-cart"])
        XCTAssertEqual(projects[0].originLabel, "Existing folder")
        XCTAssertEqual(projects[1].originLabel, "Cloned")
    }

    func testSandboxProjectsKeepOneWithNoMemoryLimitOrAttached() {
        // As the worker sends them: an absent project with no limit has memory null.
        let projects = WireSandboxProject.list([
            "projects": [
                [
                    "name": "notes", "state": "absent", "repo": "~/projects/notes", "origin": "new",
                    "image_current": false, "memory": nil, "agents": 0, "runtime": "podman",
                ],
                [
                    "name": "lab", "state": "running", "repo": "~/projects/lab", "origin": "attached",
                    "image_current": true, "memory": "8g", "agents": 1,
                ],
            ]
        ])
        XCTAssertEqual(projects.map(\.name), ["notes", "lab"])
        XCTAssertNil(projects[0].memory)
        XCTAssertEqual(projects[1].origin, .attached)
    }

    func testANewProjectNamesItselfFromItsSource() {
        XCTAssertEqual(ProjectSource.cloneName("https://git.example.com/me/groceries.git"), "groceries")
        XCTAssertEqual(ProjectSource.cloneName("git@github.com:me/garden.git/"), "garden")
        XCTAssertEqual(ProjectSource.cloneName("file:///srv/repos/notes"), "notes")
        XCTAssertEqual(ProjectSource.existing("/home/me/projects/shop").name, "shop")
        XCTAssertEqual(ProjectSource.existing("/home/me/projects/MyApp").name, "myapp")
        XCTAssertEqual(ProjectSource.clone("https://x/y/Shop-List.git", name: nil).name, "shop-list")
        XCTAssertEqual(ProjectSource.clone("https://x/y/z.git", name: "zed").name, "zed")
        XCTAssertEqual(ProjectSource.new("Test626").name, "test626")
        XCTAssertNil(ProjectSource.new("!!!").name)
        // Sent as typed: the worker folds it.
        XCTAssertEqual(ProjectSource.new("Test626").json, ["new": "Test626"])
        XCTAssertEqual(ProjectSource.new("pantry").json, ["new": "pantry"])
        XCTAssertEqual(ProjectSource.clone("u", name: nil).json, ["clone": "u"])
    }

    // MARK: Requests

    func testRequestsCarryTheWiresFields() {
        XCTAssertEqual(SharingRequest.people.fields, ["type": "people", "action": "list"])
        XCTAssertEqual(
            SharingRequest.addPerson(name: "ana", displayName: "Ana").fields,
            ["type": "people", "action": "add", "args": ["name": "ana", "display_name": "Ana"]])
        XCTAssertEqual(SharingRequest.update(name: nil).fields, ["type": "people", "action": "update"])
        XCTAssertEqual(
            SharingRequest.createProject(person: "ana", from: .existing("~/projects/notes"), makeGit: true).fields,
            [
                "type": "projects", "action": "create",
                "args": ["person": "ana", "from": ["existing": "~/projects/notes"], "make_git": true],
            ])
        XCTAssertEqual(
            SharingRequest.createProject(person: nil, from: .new("pantry"), makeGit: false).fields,
            ["type": "projects", "action": "create", "args": ["from": ["new": "pantry"]]])
        XCTAssertEqual(
            SharingRequest.sandbox("start", person: nil, name: "garden").fields,
            ["type": "projects", "action": "start", "args": ["name": "garden"]])
        XCTAssertEqual(
            SharingRequest.removeProject(person: nil, plan: "p").fields,
            ["type": "projects", "action": "remove", "args": ["plan": "p"]])
        XCTAssertEqual(
            SharingRequest.share(project: "groceries", person: "ben").fields,
            ["type": "shares", "action": "share", "args": ["project": "groceries", "person": "ben"]])
        XCTAssertEqual(SharingRequest.unshare(id: "s1").fields, ["type": "shares", "action": "unshare", "args": ["id": "s1"]])
        XCTAssertEqual(SharingRequest.leave(id: "s2").fields, ["type": "shares", "action": "leave", "args": ["id": "s2"]])
    }

    /// docs/dev/plans/sharing.md, On the app wire.
    func testPeopleAndSharingRequestsCarryTheContractsFields() {
        XCTAssertEqual(SharingRequest.overview.fields, ["type": "people", "action": "overview"])
        XCTAssertEqual(SharingRequest.connect(name: "ana").fields, ["type": "people", "action": "connect", "args": ["name": "ana"]])
        XCTAssertEqual(
            SharingRequest.master(name: "ana", on: false).fields, ["type": "people", "action": "master", "args": ["name": "ana", "on": false]])
        XCTAssertEqual(
            SharingRequest.sharingSet(to: "project:ana/pinebox", what: "mcp:gateway", on: true).fields,
            ["type": "sharing", "action": "set", "args": ["to": "project:ana/pinebox", "what": "mcp:gateway", "on": true]])
        XCTAssertEqual(
            SharingRequest.sharingSources(kind: "vault", to: "everyone").fields,
            ["type": "sharing", "action": "sources", "args": ["kind": "vault", "to": "everyone"]])
        XCTAssertEqual(
            SharingRequest.sharingSearch(query: "npm", to: "person:ana").fields,
            ["type": "sharing", "action": "search", "args": ["query": "npm", "to": "person:ana"]])
        XCTAssertTrue(RequestRetry.isRead(SharingRequest.overview.fields))
        XCTAssertTrue(RequestRetry.isRead(SharingRequest.sharingSources(kind: "skill", to: "everyone").fields))
        XCTAssertFalse(RequestRetry.isRead(SharingRequest.sharingSet(to: "everyone", what: "git", on: true).fields))
        XCTAssertEqual(
            SharingRequest.sharingLogin(to: "person:ana", source: .coordinator).fields,
            ["type": "sharing", "action": "login", "args": ["to": "person:ana", "login": "coordinator"]])
        XCTAssertEqual(
            SharingRequest.sharingLogin(to: "host", source: nil).fields,
            ["type": "sharing", "action": "login", "args": ["to": "host", "login": "default"]])
        XCTAssertFalse(RequestRetry.isRead(SharingRequest.sharingLogin(to: "host", source: .own).fields))
    }

    /// Claude items carry their login's source; the host's agents and my own projects have
    /// an `always` Claude item; a `login` answer reads as `SharingLoginResult`.
    func testClaudeItemsCarryTheirLoginSource() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/people_overview.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        let overview = try fixture["overview"].decode(WirePeopleOverview.self)
        let ana = try XCTUnwrap(overview.people.first { $0.name == "ana" }?.sharing?.first { $0.kind == .claude })
        XCTAssertEqual(ana.what, "claude@own")
        XCTAssertEqual(ana.login, WireSharingLogin(uses: .own, here: .own, default: .coordinator, choose: true))
        XCTAssertNil(ana.always)
        let host = try XCTUnwrap(overview.host?.sharing.first { $0.kind == .claude })
        XCTAssertEqual(host.always, true)
        XCTAssertEqual(host.login?.here, .own)
        let mine = try XCTUnwrap(overview.projects?["vendetta"]?.first)
        XCTAssertEqual(mine.kind, .claude)
        XCTAssertEqual(mine.always, true)
        XCTAssertNil(mine.login?.here)
        XCTAssertEqual(mine.login?.uses, .coordinator)
        let answer: JSON = ["entry": ["to": "person:ana", "what": "claude@coordinator"], "login": "coordinator"]
        let result = try answer.decode(WireSharingLoginResult.self)
        XCTAssertEqual(result.entry.what, "claude@coordinator")
    }

    /// The app plugin pushes `people_overview` whole and answers `sharing` with `sharing_result`.
    func testTheOverviewIsPushedWholeAndSharingResultsSettleTheirRequest() throws {
        var state = ChatState()
        let pushed = state.apply(["type": "people_overview", "seq": 3, "value": ["me": ["name": "georgi"]]])
        XCTAssertEqual(pushed, [.peopleOverview(["me": ["name": "georgi"]])])
        XCTAssertEqual(state.apply(["type": "people_overview", "seq": 3, "value": [:]]), [], "a replayed copy brings nothing")
        let set = state.apply(["type": "sharing_result", "request": "r1", "action": "set", "ok": true, "value": ["on": true]])
        guard case .result(let result) = try XCTUnwrap(set.first) else { return XCTFail("no result") }
        XCTAssertEqual(result.request, "r1")
        XCTAssertEqual(result.value["on"], true)
    }

    /// The worker's own cases (crates/protocol), which the web kit runs too.
    func testTypedProjectNamesFoldAsTheWorkerFoldsThem() throws {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().appendingPathComponent("../../../../../fixtures/sandbox-names.json").standardized
        let cases = try JSONDecoder().decode([NameCase].self, from: Data(contentsOf: url))
        XCTAssertGreaterThan(cases.count, 10)
        for item in cases {
            XCTAssertEqual(ProjectSource.sandboxName(item.typed), item.name, item.typed)
        }
    }

    /// A tool call with a blank summary has none, so its line never reads " , done".
    func testABlankToolSummaryIsNone() {
        XCTAssertNil(ToolCall(wire: WireToolCall(name: "AskUserQuestion", detail: " ", done: true)).detail)
        XCTAssertNil(ToolCall(wire: WireToolCall(name: "AskUserQuestion", detail: "", done: true)).detail)
        XCTAssertEqual(ToolCall(wire: WireToolCall(name: "Bash", detail: " ls ", done: nil)).detail, "ls")
    }

    /// Add Person refuses, as typed, a name or display name someone has.
    func testANewPersonsNameSomeoneHasIsRefused() {
        let taken = ["test", "Test", "nora", "Nora"]
        for name in ["test", "TEST", "Nora", " nora ", "Test"] {
            XCTAssertTrue(personNameTaken(name, taken: taken), name)
        }
        for free in ["", "ana", "Norah"] {
            XCTAssertFalse(personNameTaken(free, taken: taken), free)
        }
        XCTAssertEqual(personNameTakenProblem, "Someone is already called that.")
    }

    /// The sandbox panel says Starting… or Stopping… until the listed state
    /// shows it, and never shows an ended link's error as the state.
    func testTheSandboxPanelSaysWhatItAskedForUntilItSettles() {
        func sandbox(_ state: WireSandboxProjectState, error: String? = nil) -> WireSandboxProject {
            WireSandboxProject(
                name: "shop", state: state, repo: "/r", origin: .new, image_current: true, memory: "4g", agents: 0,
                unfetched: nil, shares: nil, error: error, host: nil)
        }
        let closed = "The sandbox's event channel closed"
        // Stop: the link ends first (unreachable), then the list says stopped.
        XCTAssertEqual(sandbox(.unreachable, error: closed).shownState(.stopping), "Stopping…")
        XCTAssertNil(sandbox(.unreachable, error: closed).shownError(.stopping))
        XCTAssertEqual(sandbox(.running).shownState(.stopping), "Stopping…")
        XCTAssertEqual(sandbox(.stopped).shownState(.stopping), "Stopped")
        // Start: stopped until the worker relinks it.
        XCTAssertEqual(sandbox(.stopped).shownState(.starting), "Starting…")
        XCTAssertEqual(sandbox(.running).shownState(.starting), "Running")
        // With nothing asked: the listed state; an ended link's error is not shown.
        XCTAssertEqual(sandbox(.unreachable, error: closed).shownState(nil), "Not reachable")
        XCTAssertNil(sandbox(.unreachable, error: closed).shownError(nil))
        XCTAssertEqual(sandbox(.unavailable, error: "podman: permission denied").shownError(nil), "podman: permission denied")
        XCTAssertEqual(sandbox(.unavailable).shownState(nil), "Unavailable")
    }
}

extension SharingTests {
    /// Recreate is asked only once the person confirmed it, its stopping included.
    func testRecreateAlwaysSaysToStopFirst() {
        XCTAssertEqual(
            SharingRequest.recreate(person: nil, name: "shop").fields,
            ["type": "projects", "action": "recreate", "args": ["name": "shop", "stop": true]])
        XCTAssertEqual(
            SharingRequest.recreate(person: "ana", name: "shop").fields["args"],
            ["name": "shop", "stop": true, "person": "ana"])
    }
}

extension SharingTests {
    /// An added person's first code comes with their job; without one, a code is asked for.
    func testAnAddedPersonsJobCarriesTheirConnectCard() throws {
        let added: JSON = [
            "id": "j1", "kind": "people_add", "target": "mira", "steps": ["ready"], "step": "ready", "state": "done",
            "started_ms": 1,
            "connect": ["url": "https://w/", "code": "ABCD", "qr": "https://w/#pair=ABCD", "expires_ms": 9, "invite": "Open https://w/ and enter ABCD."],
        ]
        let job = try added.decode(WireJob.self)
        XCTAssertEqual(job.connect?.code, "ABCD")
        let plain: JSON = ["id": "j2", "kind": "people_add", "target": "ana", "steps": [], "state": "done", "started_ms": 1]
        let without = try plain.decode(WireJob.self)
        XCTAssertNil(without.connect)
    }
}

extension SharingTests {
    /// A recorded project with no sandbox is finished, not started; its home tag says so.
    func testAProjectNeverFinishedIsFinishedNotStarted() {
        XCTAssertEqual(
            SharingRequest.finish(person: "qa2", name: "qa2-proj").fields,
            ["type": "projects", "action": "finish", "args": ["name": "qa2-proj", "person": "qa2"]])
        let absent = WireSandboxProject(
            name: "half", state: .absent, repo: "/home/x/projects/half", origin: .new, image_current: false, memory: "4g",
            agents: 0, unfetched: nil, shares: nil, error: nil, host: nil)
        XCTAssertFalse(absent.canStart)
        XCTAssertEqual(ProjectStatus.failed.label, "not finished")
        XCTAssertEqual(ProjectStatus.running.label, "running")
    }
}

extension SharingTests {
    /// A removal plan says what would be lost apart from what goes, and whether the folder is the person's to keep.
    func testARemovalPlanCarriesWhatWouldBeLost() throws {
        let lost = "1 commit in /p isn't pushed anywhere and will be lost"
        let plan = try XCTUnwrap(RemovalPlan([
            "plan": "shop:1:ab", "lines": ["The container shop", .string(lost)], "warnings": [.string(lost)], "folder": "/p",
            "folder_optional": true, "delete_folder": true,
        ]))
        XCTAssertEqual(plan.warnings, [lost])
        XCTAssertEqual(plan.plainLines, ["The container shop"])
        XCTAssertEqual(plan.folder, "/p")
        XCTAssertTrue(plan.folderOptional && plan.deleteFolder)
        XCTAssertEqual(
            SharingRequest.removeProjectPlan(person: nil, name: "shop", deleteFolder: true).fields,
            ["type": "projects", "action": "remove_plan", "args": ["name": "shop", "delete_folder": true]])
        XCTAssertEqual(
            SharingRequest.removeProjectPlan(person: nil, name: "shop", deleteFolder: false).fields,
            ["type": "projects", "action": "remove_plan", "args": ["name": "shop"]])
        XCTAssertEqual(
            SharingRequest.removeProject(person: "ana", plan: "p").fields,
            ["type": "projects", "action": "remove", "args": ["plan": "p", "person": "ana"]])
    }
}

private struct NameCase: Decodable {
    let typed: String
    let name: String?
}

extension SharingTests {
    /// A sandbox being made again on a new image reads Updating, offers nothing,
    /// and shows no error; so does one whose recreate runs, whatever the list read.
    func testAnUpdatingSandboxOffersNothingUntilItRuns() throws {
        let value: JSON = [
            "projects": [
                [
                    "name": "shop", "state": "updating", "repo": "/r", "origin": "new", "image_current": false,
                    "memory": "4g", "agents": 1, "error": "podman container: timed out", "host": "lab",
                ],
                ["name": "pantry", "state": "absent", "repo": "/p", "origin": "new", "image_current": false, "memory": "4g", "agents": 0],
            ],
            "hosts": [["name": "lab", "tags": ["gpu"]], ["name": "studio"]],
        ]
        let projects = WireSandboxProject.list(value)
        let shop = try XCTUnwrap(projects.first)
        XCTAssertEqual(shop.state, .updating)
        XCTAssertEqual(shop.state.label, "Updating")
        XCTAssertEqual(shop.shownState(nil), "Updating")
        XCTAssertNil(shop.shownError(nil))
        XCTAssertFalse(shop.canStart || shop.canStop || shop.canFetch)
        XCTAssertTrue(shop.updating(jobs: Jobs(), person: nil))
        XCTAssertEqual(shop.hostLabel, "lab")
        XCTAssertNil(projects[1].hostLabel)
        XCTAssertEqual(WireSandboxHost.list(value), [.init(name: "lab", tags: ["gpu"]), .init(name: "studio", tags: nil)])
        XCTAssertEqual(WireSandboxHost.list(["projects": []]), [])
        // A recreate of pantry running: updating, never "not finished", for its own person only.
        let pantry = projects[1]
        let recreate = WireJob(
            id: "j1", kind: .sandboxRecreate, person: nil, target: "pantry", step: "recreate", steps: ["recreate"], labels: nil,
            step_label: nil, state: .running, error: nil, started_ms: 1, ended_ms: nil, title: nil, connect: nil)
        XCTAssertTrue(pantry.updating(jobs: Jobs([recreate]), person: nil))
        XCTAssertFalse(pantry.updating(jobs: Jobs([recreate]), person: "ana"))
        XCTAssertEqual(ProjectStatus(project: pantry, jobs: Jobs([recreate])), .updating)
        XCTAssertEqual(ProjectStatus(project: pantry, jobs: Jobs()), .failed)
        XCTAssertEqual(ProjectStatus(project: shop, jobs: Jobs()), .updating)
        XCTAssertEqual(ProjectStatus.updating.label, "updating")
    }

    /// A new sandbox project goes to an SSH host only when one is picked.
    func testANewProjectGoesToTheHostPicked() {
        XCTAssertEqual(
            SharingRequest.createProject(person: nil, from: .new("pantry"), makeGit: false, host: "lab").fields,
            ["type": "projects", "action": "create", "args": ["from": ["new": "pantry"], "host": "lab"]])
        XCTAssertEqual(
            SharingRequest.createProject(person: nil, from: .new("pantry"), makeGit: false, host: nil).fields["args"],
            ["from": ["new": "pantry"]])
    }

    /// An update of every sandbox rereads the sandbox projects as it starts and ends.
    func testASandboxesUpdateRereadsTheProjects() {
        func update(_ state: WireJobState) -> WireJob {
            WireJob(
                id: "u1", kind: .sandboxesUpdate, person: nil, target: "all", step: nil, steps: ["image", "sandboxes", "cleanup"],
                labels: nil, step_label: nil, state: state, error: nil, started_ms: 1, ended_ms: nil, title: nil, connect: nil)
        }
        XCTAssertEqual(Jobs([update(.done)]).changedProjects(since: Jobs([update(.running)])), [nil])
        XCTAssertEqual(Jobs().title(update(.running)), "Updating the sandboxes")
    }
}
