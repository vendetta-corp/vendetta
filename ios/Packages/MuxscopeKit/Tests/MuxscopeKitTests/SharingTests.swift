import Foundation
import XCTest

@testable import MuxscopeKit

/// People, container projects, and shares (docs/app-protocol.md, "People" to "Claude login").
final class SharingTests: XCTestCase {
    let groceries: JSON = ["name": "groceries", "state": "running"]

    func topic(_ fields: [String: JSON] = [:]) -> JSON {
        var topic: [String: JSON] = [
            "id": "t1", "title": "Grocery list", "state": "idle", "group": "g", "master": false, "manager": false,
            "read": "0", "created_ms": 0, "muted": false, "kept": false,
        ]
        for (key, value) in fields { topic[key] = value }
        return .object(topic)
    }

    func chat(_ fields: [String: JSON] = [:]) -> Topic { Topic(wire: try! topic(fields).decode(WireTopic.self)) }

    func shared(_ role: String, _ state: String = "linked", kind: String = "project") -> JSON {
        ["by": "Georgi", "role": .string(role), "kind": .string(kind), "state": .string(state)]
    }

    // MARK: Chats and groups

    func testAReceivedChatCarriesItsSharerAndIsSaved() throws {
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["machine": groceries, "shared": shared("viewer")])])
        let chat = try XCTUnwrap(state.topics["t1"])
        XCTAssertEqual(chat.shared, WireSharedFrom(by: "Georgi", role: .viewer, kind: .project, state: .linked))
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
        let one = chat(["machine": groceries, "shares": [["id": "s1", "name": "Ana", "role": "viewer", "kind": "chat"]]])
        XCTAssertEqual(sharedWith(one.shares), "Shared with Ana")
        let shares = ["Ana", "Ben", "Ana", "Cleo", "Dan", "Eve"].enumerated().map {
            WireShareTo(id: "s\($0.offset)", name: $0.element, role: .viewer, kind: .chat)
        }
        XCTAssertNil(sharedWith([]))
        XCTAssertEqual(sharedWith(Array(shares.prefix(2))), "Shared with Ana and Ben")
        XCTAssertEqual(sharedWith(Array(shares.prefix(4))), "Shared with Ana, Ben, and Cleo")
        XCTAssertEqual(sharedWith(shares), "Shared with Ana, Ben, and 3 others")
    }

    func testAGroupCarriesItsSharerAndMachine() throws {
        var state = ChatState()
        _ = state.apply([
            "type": "snapshot", "epoch": "e", "seq": 1,
            "groups": [["id": "g1", "name": "garden · Ana", "shared_by": "Ana", "machine": groceries], ["id": "g2", "name": "home"]],
            "topics": [], "messages": [],
        ])
        XCTAssertEqual(state.groups["g1"]?.sharedBy, "Ana")
        XCTAssertEqual(state.groups["g1"]?.machine?.name, "groceries")
        XCTAssertNil(state.groups["g2"]?.sharedBy)
        _ = state.apply(["type": "group", "seq": 2, "group": ["id": "g2", "name": "home", "machine": groceries]])
        XCTAssertEqual(state.groups["g2"]?.machine?.state, .running)
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.groups, state.groups)
    }

    func testEachRoleDrivesOnlyWhatTheTableAllows() {
        let own = chat(["machine": groceries]).access
        XCTAssertTrue(own.own && own.drives && own.manages && own.mutes)
        XCTAssertNil(own.composerNote)

        let viewer = chat(["machine": groceries, "shared": shared("viewer")]).access
        XCTAssertFalse(viewer.drives)
        XCTAssertFalse(viewer.manages)
        XCTAssertTrue(viewer.mutes)
        XCTAssertEqual(viewer.composerNote, "Georgi shares this chat with you to view. Only they and Collaborators can prompt it.")

        let collaborator = chat(["machine": groceries, "shared": shared("collaborator")]).access
        XCTAssertTrue(collaborator.drives)
        XCTAssertFalse(collaborator.manages)
        XCTAssertNil(collaborator.composerNote)

        // An unreachable sharer takes no input, whatever the role.
        let down = chat(["machine": groceries, "shared": shared("collaborator", "unreachable")]).access
        XCTAssertFalse(down.drives)
        XCTAssertEqual(down.composerNote, "Georgi's Muxscope is not reachable. What shows is the last it sent.")
        XCTAssertEqual(
            WireSharedFrom(by: "Georgi", role: .viewer, kind: .chat, state: .unreachable).accessibilityLabel,
            "Shared by Georgi, Viewer, Georgi's Muxscope is not reachable")
    }

    func testOnlyTheOwnersContainerChatsAreShareable() {
        XCTAssertTrue(chat(["machine": groceries]).shareable)
        XCTAssertFalse(chat().shareable, "a host chat")
        XCTAssertFalse(chat(["machine": groceries, "shared": shared("collaborator")]).shareable, "another person's")
        XCTAssertFalse(chat(["machine": groceries, "master": true]).shareable)
    }

    func testASharedChatsMenuOffersOnlyWhatItsRoleAllowsThenLeave() {
        let viewer = chat(["machine": groceries, "state": "running", "shared": shared("viewer")])
        XCTAssertEqual(
            ChatAction.menu(for: viewer, interrupt: true, pinned: false),
            [[.pin, .mute, .status, .terminal], [.leave]])
        XCTAssertEqual(ChatAction.menu(for: viewer, interrupt: false, pinned: true, open: true), [[.open], [.unpin, .mute, .status, .terminal], [.leave]])
        let collaborator = chat(["machine": groceries, "state": "running", "shared": shared("collaborator")])
        XCTAssertEqual(
            ChatAction.menu(for: collaborator, interrupt: true, pinned: false),
            [[.interrupt], [.voiceNote, .pin, .mute, .status, .terminal], [.leave]])
        let down = chat(["machine": groceries, "state": "running", "shared": shared("collaborator", "unreachable")])
        XCTAssertEqual(ChatAction.menu(for: down, interrupt: true, pinned: false), [[.pin, .mute, .status, .terminal], [.leave]])
        XCTAssertTrue(ChatAction.leave.destructive)
        // The owner's container chat can be shared; a host chat cannot.
        XCTAssertTrue(ChatAction.menu(for: chat(["machine": groceries]), interrupt: false, pinned: false).joined().contains(.share))
        XCTAssertFalse(ChatAction.menu(for: chat(), interrupt: false, pinned: false).joined().contains(.share))
    }

    func testARemovedSharedChatSaysSoAndAnOwnOneDoesNot() {
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["shared": shared("viewer", kind: "chat")])])
        _ = state.apply(["type": "topic", "seq": 2, "topic": topic(["id": "t2", "title": "Mine"])])
        XCTAssertEqual(
            state.apply(["type": "topic_deleted", "seq": 3, "topic": "t1"]), [.unshared(title: "Grocery list", by: "Georgi")])
        XCTAssertNil(state.topics["t1"])
        XCTAssertEqual(state.apply(["type": "topic_deleted", "seq": 4, "topic": "t2"]), [])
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

    func testSharingEventsReplaceWhatIsHeldAndAreNeverReplayed() {
        var state = ChatState()
        _ = state.apply([
            "type": "shares", "seq": 5,
            "given": [[
                "id": "s1", "kind": "chat", "project": "groceries", "topic": "t1", "conversation_key": "k", "person": "ana",
                "name": "Ana", "role": "viewer", "created_ms": 1,
            ]],
            "received": [[
                "id": "s2", "kind": "project", "project": "garden", "group": "g9", "by": "Ana", "role": "collaborator",
                "state": "linked",
            ]],
        ])
        XCTAssertEqual(state.shares?.given.map(\.id), ["s1"])
        XCTAssertEqual(state.shares?.received(topic: "t5", group: "g9")?.id, "s2")
        XCTAssertEqual(state.shares?.given(topic: "t1", project: "groceries").map(\.id), ["s1"])
        // A replayed copy changes nothing.
        _ = state.apply(["type": "shares", "seq": 5, "given": [], "received": []])
        XCTAssertEqual(state.shares?.given.count, 1)
        _ = state.apply([
            "type": "events", "seq": 7,
            "events": [
                ["type": "shares", "seq": 6, "given": [], "received": []],
                [
                    "type": "people", "seq": 7,
                    "people": [
                        ["name": "georgi", "display_name": "Georgi", "admin": true, "me": true, "state": "linked"],
                        ["name": "ana", "display_name": "Ana", "admin": false, "me": false, "state": "linked"],
                        ["name": "eve", "display_name": "Eve", "admin": false, "me": false, "state": "squatted"],
                    ],
                ],
            ],
        ])
        XCTAssertEqual(state.shares, WireShares.none)
        XCTAssertEqual(state.people?.me?.name, "georgi")
        XCTAssertEqual(state.people?.others.map(\.name), ["ana"], "nobody shares with themselves or a squatted name")
        XCTAssertEqual(state.people?.displayName("ana"), "Ana")
        XCTAssertEqual(state.apply(["type": "claude_login", "seq": 8]), [.claudeLoginChanged])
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
        XCTAssertEqual(
            state.apply(["type": "claude_login_result", "request": "r4", "ok": true, "value": ["targets": []]]).count, 1)
    }

    // MARK: Jobs

    func job(_ step: String, _ state: String, error: JSON = nil) -> JSON {
        [
            "id": "j1", "kind": "project_create", "instance": "georgi", "target": "groceries", "step": .string(step),
            "steps": ["config", "image", "create", "ready"], "state": .string(state), "error": error,
            "started_ms": 10,
        ]
    }

    func testAJobsStepsShowDoneRunningFailedAndWaiting() throws {
        let running = try job("image", "running").decode(WireJob.self)
        XCTAssertEqual(running.progress.map(\.status), [.done, .running, .waiting, .waiting])
        XCTAssertEqual(running.progress.map(\.title), ["Write the configuration", "Build the image", "Create the machine", "Ready"])
        XCTAssertEqual(running.title, "Creating groceries")
        let failed = try job("create", "failed", error: "podman: no space left").decode(WireJob.self)
        XCTAssertEqual(failed.progress.map(\.status), [.done, .done, .failed, .waiting])
        let done = try job("ready", "done").decode(WireJob.self)
        XCTAssertEqual(done.progress.map(\.status), [.done, .done, .done, .done])
        XCTAssertEqual(WireJob.stepTitle("some_new_step"), "Some new step")
    }

    func testJobsListNewestFirstAndFindTheirTarget() {
        var state = ChatState()
        var older = job("ready", "done")
        if case .object(var object) = older {
            object["id"] = "j0"
            object["started_ms"] = 1
            older = .object(object)
        }
        _ = state.apply(["type": "jobs", "seq": 1, "jobs": [older, job("image", "running")]])
        XCTAssertEqual(state.jobs.all.map(\.id), ["j1", "j0"])
        XCTAssertEqual(state.jobs.latest(.projectCreate, target: "groceries")?.id, "j1")
        XCTAssertEqual(state.jobs.running.map(\.id), ["j1"])
        XCTAssertEqual(state.jobs["j0"]?.state, .done)
    }

    // MARK: People and instances

    func testInstancesSayWhetherTheyAreUpAndCurrent() throws {
        let value: JSON = [
            "instances": [
                [
                    "name": "ana", "display_name": "Ana", "uid": 1001, "port": 8744, "web_url": "https://desk:8744",
                    "state": "ready", "worker_running": true, "endpoint_up": true, "current": true, "link": "linked",
                    "projects": [["name": "garden", "machine": ["name": "garden", "state": "stopped"]], ["name": "notes"]],
                ],
                [
                    "name": "ben", "display_name": "Ben", "port": 8745, "web_url": "https://desk:8745",
                    "state": "incomplete: service", "worker_running": false, "endpoint_up": false, "current": false,
                    "link": "unreachable", "projects": [],
                ],
            ]
        ]
        let instances = WireInstance.list(value)
        XCTAssertEqual(instances.map(\.status), ["Up · Current", "Worker down · Update available · incomplete: service"])
        XCTAssertEqual(instances[0].projects[0].machine?.state, .stopped)
        XCTAssertNil(instances[0].projects[1].machine)
    }

    func testNamesAreCheckedAsTheWorkerChecksThem() {
        XCTAssertNil(displayNameProblem("Ana María"))
        XCTAssertEqual(displayNameProblem("  "), "Give a name.")
        XCTAssertEqual(displayNameProblem(String(repeating: "a", count: 41)), "At most 40 characters.")
        XCTAssertEqual(displayNameProblem("Ana \"the\" Great"), "No quotes or line breaks.")
        XCTAssertEqual(displayNameProblem("Ana\nB"), "No quotes or line breaks.")
        XCTAssertNil(instanceNameProblem("ana-2"))
        XCTAssertEqual(instanceNameProblem("Ana"), "Start with a lowercase letter.")
        XCTAssertEqual(instanceNameProblem("ana b"), "Lowercase letters, digits, - and _ only.")
        XCTAssertEqual(instanceNameProblem(""), "Give a name.")
    }

    func testARemovalPlanKeepsItsLines() {
        let plan = RemovalPlan(["plan": "p-1", "lines": ["User ana and /home/ana", "2 paired devices"]])
        XCTAssertEqual(plan, RemovalPlan(plan: "p-1", lines: ["User ana and /home/ana", "2 paired devices"]))
        XCTAssertNil(RemovalPlan(["lines": []]))
        XCTAssertEqual(
            removalWarning("Ana"),
            "Ana's home goes: their conversations, chats, paired devices, and their container projects with their clones.")
    }

    // MARK: Container projects

    func testContainerProjectsListAndOfferWhatTheirStateAllows() {
        let projects = WireContainerProject.list([
            "projects": [
                [
                    "name": "groceries", "state": "running", "repo": "~/projects/groceries", "origin": "existing",
                    "image_current": false, "memory": "4g", "agents": 2, "unfetched": ["fix-cart"],
                    "shares": [["id": "s1", "name": "Ana", "role": "viewer", "kind": "project"]],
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
        XCTAssertEqual(projects[0].originLabel, "From ~/projects/groceries")
    }

    func testANewProjectNamesItselfFromItsSource() {
        XCTAssertEqual(ProjectSource.cloneName("https://git.example.com/me/groceries.git"), "groceries")
        XCTAssertEqual(ProjectSource.cloneName("git@github.com:me/garden.git/"), "garden")
        XCTAssertEqual(ProjectSource.cloneName("file:///srv/repos/notes"), "notes")
        XCTAssertEqual(ProjectSource.existing("/home/me/projects/shop").name, "shop")
        XCTAssertEqual(ProjectSource.clone("https://x/y/z.git", name: "zed").name, "zed")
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
            SharingRequest.createProject(instance: "ana", from: .existing("~/projects/notes"), makeGit: true).fields,
            [
                "type": "projects", "action": "create",
                "args": ["instance": "ana", "from": ["existing": "~/projects/notes"], "make_git": true],
            ])
        XCTAssertEqual(
            SharingRequest.createProject(instance: nil, from: .new("pantry"), makeGit: false).fields,
            ["type": "projects", "action": "create", "args": ["from": ["new": "pantry"]]])
        XCTAssertEqual(
            SharingRequest.machine("start", instance: nil, name: "garden").fields,
            ["type": "projects", "action": "start", "args": ["name": "garden"]])
        XCTAssertEqual(
            SharingRequest.removeProject(instance: nil, plan: "p", force: true).fields,
            ["type": "projects", "action": "remove", "args": ["plan": "p", "force": true]])
        XCTAssertEqual(
            SharingRequest.shareChat(topic: "t1", person: "ana", role: .viewer).fields,
            ["type": "shares", "action": "share", "args": ["kind": "chat", "topic": "t1", "person": "ana", "role": "viewer"]])
        XCTAssertEqual(
            SharingRequest.shareProject(project: "groceries", person: "ben", role: .collaborator).fields,
            [
                "type": "shares", "action": "share",
                "args": ["kind": "project", "project": "groceries", "person": "ben", "role": "collaborator"],
            ])
        XCTAssertEqual(
            SharingRequest.setRole(id: "s1", role: .collaborator).fields,
            ["type": "shares", "action": "set_role", "args": ["id": "s1", "role": "collaborator"]])
        XCTAssertEqual(SharingRequest.leave(id: "s2").fields, ["type": "shares", "action": "leave", "args": ["id": "s2"]])
        XCTAssertEqual(SharingRequest.claudeLogin.fields, ["type": "claude_login"])
    }

    // MARK: Claude login

    func testTheClaudeLoginReadsTheProxysStatus() throws {
        let now = Date(timeIntervalSince1970: 1_794_169_600)
        let login = try XCTUnwrap(
            ClaudeLogin([
                "source": ["present": true, "expires_ms": 1_794_181_600_000, "refreshed_ms": 1_794_162_400_000, "refresh": "ok"],
                "targets": [
                    [
                        "id": "machine:groceries", "kind": "machine", "instance": nil, "machine": "groceries", "state": "active",
                        "last_used_ms": 1_794_169_539_000, "requests": 42, "input_tokens": 120_000, "output_tokens": 8000,
                        "error": nil,
                    ],
                    [
                        "id": "machine:ana/garden", "kind": "machine", "instance": "ana", "machine": "garden", "state": "error",
                        "requests": 0, "input_tokens": 0, "output_tokens": 0, "error": "socket missing",
                    ],
                    ["id": "instance:ben", "kind": "instance", "instance": "ben", "state": "waiting"],
                ],
            ]))
        XCTAssertEqual(login.sourceLine(now: now), "Expires in 3h 20m · refreshed 2h ago")
        let people = People([WirePerson(name: "ana", display_name: "Ana", admin: false, me: false, state: .linked)])
        XCTAssertEqual(login.targets.map { $0.title(people) }, ["groceries", "Ana · garden", "ben"])
        XCTAssertEqual(login.targets.map(\.stateLabel), ["Active", "Error", "Waiting"])
        XCTAssertEqual(login.targets[0].usage, "42 requests · 120k in · 8k out")
        XCTAssertNil(login.targets[1].usage)
        XCTAssertTrue(login.targets[1].trouble)
        XCTAssertEqual(login.targets[1].error, "socket missing")

        let failed = try XCTUnwrap(ClaudeLogin(["source": ["present": true, "expires_ms": 1, "refresh": "failed"], "targets": []]))
        XCTAssertEqual(failed.sourceLine(now: now), "Expired · refresh failed: run /login in your own Claude")
        let off = try XCTUnwrap(ClaudeLogin(["source": nil, "targets": [], "plugin": "unavailable"]))
        XCTAssertEqual(off.sourceLine(now: now), "The Claude proxy is not running.")
        let out = try XCTUnwrap(ClaudeLogin(["source": ["present": false], "targets": []]))
        XCTAssertEqual(out.sourceLine(now: now), "Not logged in. Run /login in your own Claude.")
    }

    func testTheClaudeLoginAlsoReadsTheFirstShape() throws {
        let login = try XCTUnwrap(
            ClaudeLogin([
                "enabled": true, "present": true, "expires_ms": 0,
                "targets": [["target": "ana/garden", "state": "failing", "detail": "401 from Claude"], ["target": "ben", "state": "own"]],
            ]))
        XCTAssertEqual(login.targets.map(\.instance), ["ana", "ben"])
        XCTAssertEqual(login.targets.map(\.machine), ["garden", nil])
        XCTAssertEqual(login.targets.map(\.stateLabel), ["Failing", "Own login"])
        XCTAssertEqual(login.targets[0].error, "401 from Claude")
    }
}
