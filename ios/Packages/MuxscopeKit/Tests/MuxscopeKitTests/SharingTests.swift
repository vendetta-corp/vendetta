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

    func shared(_ state: String = "linked") -> JSON { ["by": "Georgi", "state": .string(state)] }

    // MARK: Chats and groups

    func testAReceivedChatCarriesItsSharerAndIsSaved() throws {
        var state = ChatState()
        _ = state.apply(["type": "topic", "seq": 1, "topic": topic(["machine": groceries, "shared": shared()])])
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
        let one = chat(["machine": groceries, "shares": [["id": "s1", "name": "Ana"]]])
        XCTAssertEqual(sharedWith(one.shares), "Shared with Ana")
        let shares = ["Ana", "Ben", "Ana", "Cleo", "Dan", "Eve"].enumerated().map { WireShareTo(id: "s\($0.offset)", name: $0.element) }
        XCTAssertNil(sharedWith([]))
        XCTAssertEqual(sharedWith(Array(shares.prefix(2))), "Shared with Ana and Ben")
        XCTAssertEqual(sharedWith(Array(shares.prefix(4))), "Shared with Ana, Ben, and Cleo")
        XCTAssertEqual(sharedWith(shares), "Shared with Ana, Ben, and 3 others")
    }

    func testAGroupCarriesItsSharerAndMachine() throws {
        var state = ChatState()
        _ = state.apply([
            "type": "snapshot", "epoch": "e", "seq": 1,
            "groups": [["id": "g1", "name": "garden", "shared_by": "Ana", "machine": groceries], ["id": "g2", "name": "home"]],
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

    func testOnlyTheOwnersContainerProjectsAreShareable() {
        XCTAssertTrue(ProjectGroup(id: "g", name: "groceries", machine: WireAgentMachine(name: "groceries", state: .running)).shareable)
        XCTAssertFalse(ProjectGroup(id: "g", name: "shop").shareable, "a host project")
        XCTAssertFalse(
            ProjectGroup(id: "g", name: "garden", sharedBy: "Ana", machine: WireAgentMachine(name: "garden", state: .running)).shareable,
            "another person's")
    }

    func testASharedChatDrivesInFullButLeavesTheSharersActions() {
        let own = chat(["machine": groceries]).access
        XCTAssertTrue(own.own && own.drives && own.manages)
        XCTAssertNil(own.composerNote)

        let shared = chat(["machine": groceries, "shared": shared()]).access
        XCTAssertTrue(shared.drives)
        XCTAssertFalse(shared.manages)
        XCTAssertNil(shared.composerNote)

        // An unreachable sharer takes no input.
        let down = chat(["machine": groceries, "shared": self.shared("unreachable")]).access
        XCTAssertFalse(down.drives)
        XCTAssertEqual(down.composerNote, "Georgi's Muxscope is not reachable. What shows is the last it sent.")
        XCTAssertEqual(
            WireSharedFrom(by: "Georgi", state: .unreachable).accessibilityLabel,
            "Shared by Georgi, Georgi's Muxscope is not reachable")
    }

    func testASharedChatsMenuLeavesOutTheSharersActions() {
        let running = chat(["machine": groceries, "state": "running", "shared": shared()])
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: true, pinned: false),
            [[.interrupt], [.voiceNote, .pin, .mute, .status, .terminal]])
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: false, pinned: true, open: true),
            [[.open, .voiceNote], [.unpin, .mute, .status, .terminal]])
        let down = chat(["machine": groceries, "state": "running", "shared": shared("unreachable")])
        XCTAssertEqual(ChatAction.menu(for: down, interrupt: true, pinned: false), [[.pin, .mute, .status, .terminal]])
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
            "received": [["id": "s2", "project": "garden", "group": "g9", "by": "Ana", "state": "linked"]],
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
                        ["name": "eve", "display_name": "Eve", "admin": false, "me": false, "state": "squatted"],
                    ],
                ],
            ],
        ])
        XCTAssertEqual(batch.first, .shares(.none))
        guard case .people(let people) = try XCTUnwrap(batch.last) else { return XCTFail("no people") }
        XCTAssertEqual(people.me?.name, "georgi")
        XCTAssertEqual(people.others.map(\.name), ["ana"], "nobody shares with themselves or a squatted name")
        XCTAssertEqual(people.displayName("ana"), "Ana")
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

    /// As the worker gives an `instance_add` just started on the admin's own machine.
    func testAJobWithNoInstanceOrStepIsStartingWithEveryStepWaiting() throws {
        var state = ChatState()
        let events = state.apply([
            "type": "jobs", "seq": 1,
            "jobs": [
                [
                    "id": "j1", "kind": "instance_add", "instance": nil, "target": "mira", "step": nil,
                    "steps": ["user", "home"], "state": "running", "started_ms": 10,
                ],
                // As the plugin sends it: both left out.
                ["id": "j2", "kind": "instance_add", "target": "ana", "steps": ["user"], "state": "running", "started_ms": 5],
            ],
        ])
        guard case .jobs(let jobs) = events.first else { return XCTFail("no jobs event: \(events)") }
        XCTAssertEqual(jobs.all.map(\.id), ["j1", "j2"])
        let job = try XCTUnwrap(jobs["j1"])
        XCTAssertNil(job.instance)
        XCTAssertNil(job.step)
        XCTAssertEqual(job.stepText, "Starting")
        XCTAssertEqual(job.progress.map(\.status), [.waiting, .waiting])
        XCTAssertEqual(jobs.latest(.instanceAdd, target: "mira")?.id, "j1")
    }

    func testJobsAreAskedForAndTheirListSettlesTheRequest() {
        XCTAssertEqual(SharingRequest.jobs.fields, ["type": "jobs", "action": "list"])
        var state = ChatState()
        let done = state.apply(["type": "jobs_result", "request": "r1", "action": "list", "ok": true, "value": ["jobs": []]])
        guard case .result(let result) = done.first else { return XCTFail("not settled: \(done)") }
        XCTAssertTrue(result.ok)
    }

    /// Every step the worker names (src/admin, src/machines/container.rs) has its own title.
    func testEveryWorkerStepHasATitleForItsJob() {
        let jobs: [(WireJobKind, [String])] = [
            (.projectCreate, ["config", "image", "clone", "claude", "create", "restart", "ready"]),
            (.projectRemove, ["shares", "container", "forget"]),
            (.machineRecreate, ["recreate"]),
            (.instanceAdd, ["record", "user", "groups", "home", "subids", "linger", "copy", "setup", "worker", "serve", "ready"]),
            (.instanceUpdate, ["copy", "setup", "restart", "installed"]),
            (.instanceRemove, ["removing", "serve", "linger", "processes", "mounts", "files", "subids", "user", "home", "forget"]),
        ]
        for (kind, steps) in jobs {
            for step in steps {
                let title = WireJob.stepTitle(step, kind: kind)
                let fallback = step.prefix(1).uppercased() + step.dropFirst()
                // "Ready" and "Installed" are their own words already.
                if !["ready", "installed"].contains(step) {
                    XCTAssertNotEqual(title, fallback, "\(kind) \(step) falls back to its name")
                }
            }
        }
        XCTAssertEqual(WireJob.stepTitle("restart", kind: .projectCreate), "Start it after a reboot")
        XCTAssertEqual(WireJob.stepTitle("restart", kind: .instanceUpdate), "Restart their worker")
        XCTAssertEqual(WireJob.stepTitle("user", kind: .instanceAdd), "Create the user")
        XCTAssertEqual(WireJob.stepTitle("forget", kind: .projectRemove), "Forget the project")
        // A person's removal says what goes, never an add step.
        for step in ["serve", "linger", "subids", "user", "home"] {
            XCTAssertNotEqual(WireJob.stepTitle(step, kind: .instanceRemove), WireJob.stepTitle(step, kind: .instanceAdd), step)
        }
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

    // MARK: People and instances

    func testInstancesSayWhetherTheyAreUpAndCurrent() throws {
        let value: JSON = [
            "instances": [
                [
                    "name": "ana", "display_name": "Ana", "uid": 1001, "port": 8744, "web_url": "https://desk:8744",
                    "state": "ready", "worker_running": true, "endpoint_up": true, "current": true, "link": "linked",
                    "projects": [["name": "garden", "machine": ["name": "garden", "state": "stopped"]], ["name": "notes"]],
                    "capabilities": [],
                ],
                [
                    "name": "ben", "display_name": "Ben", "port": 8745, "web_url": "https://desk:8745",
                    "state": "incomplete: service", "worker_running": false, "endpoint_up": false, "current": false,
                    "link": "unreachable", "projects": [], "capabilities": [],
                    "address": [
                        "state": "waiting", "service": "svc:muxscope-ben", "web_url": "https://desk:8745/",
                        "port_web_url": "https://desk:8745/", "service_web_url": nil,
                        "note": "muxscope-ben.t.ts.net is waiting for approval.", "policy": "P",
                    ],
                ],
            ]
        ]
        let instances = WireInstance.list(value)
        XCTAssertNil(instances[0].address)
        XCTAssertEqual(instances[1].address?.shown, "Waiting for approval. muxscope-ben.t.ts.net is waiting for approval.")
        XCTAssertEqual(instances[1].address?.service, "svc:muxscope-ben")
        XCTAssertEqual(instances[1].address?.policy, "P")
        XCTAssertEqual(instances.map(\.status), ["Up · Current", "Worker down · Update available · incomplete: service"])
        XCTAssertEqual(instances[0].projects[0].machine?.state, .stopped)
        XCTAssertNil(instances[0].projects[1].machine)
    }

    // MARK: Capabilities

    func instance(_ capabilities: [JSON]) -> JSON {
        [
            "instances": [
                [
                    "name": "ana", "display_name": "Ana", "uid": 1001, "port": 8744, "web_url": "https://desk:8744",
                    "state": "ready", "worker_running": true, "endpoint_up": true, "current": true, "link": "linked",
                    "projects": [], "capabilities": .array(capabilities),
                ]
            ]
        ]
    }

    /// Each capability reads its switch, its label, and its quiet hint; one a
    /// newer worker gives is skipped, never the person with it.
    func testCapabilitiesReadInOrderAndUnknownOnesAreSkipped() throws {
        let instances = WireInstance.list(instance([
            ["name": "claude", "on": true, "applied": true, "available": true],
            ["name": "printer", "on": true, "applied": true, "available": true],
            ["name": "git", "on": false, "applied": false, "available": true],
            ["name": "voice", "on": true, "applied": true, "available": false],
        ]))
        let capabilities = try XCTUnwrap(instances.first).capabilities
        XCTAssertEqual(capabilities.map(\.name), [.claude, .git, .voice])
        XCTAssertEqual(capabilities.map(\.name.label), ["Claude", "Git", "Voice"])
        XCTAssertEqual(capabilities.map(\.on), [true, false, true])
        XCTAssertEqual(capabilities.map(\.hint), [nil, "Pending update", "Not set up on your side"])
    }

    func testShareSendsTheCapabilityAndTheSwitch() {
        XCTAssertEqual(
            SharingRequest.shareCapability(name: "ana", capability: .voice, on: false).fields,
            ["type": "people", "action": "share", "args": ["name": "ana", "capability": "voice", "on": false]])
        XCTAssertEqual(
            CapabilityShare(instance: "ana", capability: .claude, on: true).request.fields["args"],
            ["name": "ana", "capability": "claude", "on": true])
        XCTAssertFalse(RequestRetry.isRead(SharingRequest.shareCapability(name: "ana", capability: .git, on: true).fields))
        XCTAssertEqual(CapabilityShare(instance: "ana", capability: .voice, on: false).title("Ana"), "Turning Voice off for Ana")
    }

    func shareJob(_ id: String, _ state: WireJobState) -> WireJob {
        WireJob(
            id: id, kind: .instanceUpdate, instance: nil, target: "ana", step: state == .running ? "copy" : "installed",
            steps: ["copy", "setup", "restart", "installed"], state: state, error: nil, started_ms: 1, ended_ms: nil, pairing: nil)
    }

    /// The switch shows what was asked while the request is out and its job
    /// runs; once the job ends, the registry as `instances` says, never a guess.
    func testASwitchFollowsItsJobThenTheRegistry() {
        let voice = WireInstanceCapability(name: .voice, on: true, applied: true, available: true)
        let off = CapabilityShare(instance: "ana", capability: .voice, on: false)
        var switches = CapabilitySwitches()
        XCTAssertEqual(switches.shown(voice, instance: "ana", jobs: Jobs()), .init(on: true, busy: false))

        switches.asked(off)
        XCTAssertEqual(switches.shown(voice, instance: "ana", jobs: Jobs()), .init(on: false, busy: true))
        // Another person's voice is untouched.
        XCTAssertEqual(switches.shown(voice, instance: "ben", jobs: Jobs()), .init(on: true, busy: false))

        switches.began(off, job: "j1")
        XCTAssertEqual(switches.started["j1"], off)
        // Not yet in the jobs list, then running: still the value asked for.
        XCTAssertEqual(switches.shown(voice, instance: "ana", jobs: Jobs()), .init(on: false, busy: true))
        let running = Jobs([shareJob("j1", .running)])
        XCTAssertEqual(switches.shown(voice, instance: "ana", jobs: running), .init(on: false, busy: true))
        switches.reread(jobs: running)
        XCTAssertNotNil(switches.pending[.init("ana", .voice)])

        // Ended, before `instances` is read again: the registry as last read.
        let failed = Jobs([shareJob("j1", .failed)])
        XCTAssertEqual(switches.shown(voice, instance: "ana", jobs: failed), .init(on: true, busy: true))
        switches.reread(jobs: failed)
        XCTAssertEqual(switches.shown(voice, instance: "ana", jobs: failed), .init(on: true, busy: false))
        let turnedOff = WireInstanceCapability(name: .voice, on: false, applied: true, available: true)
        XCTAssertEqual(switches.shown(turnedOff, instance: "ana", jobs: failed), .init(on: false, busy: false))
    }

    /// A refusal leaves the switch as the registry says and is shown until the next switch.
    func testARefusalLeavesTheSwitchAsTheRegistrySays() {
        let git = WireInstanceCapability(name: .git, on: true, applied: true, available: true)
        let off = CapabilityShare(instance: "ana", capability: .git, on: false)
        var switches = CapabilitySwitches()
        switches.asked(off)
        switches.refused(off, "Run `muxscope instance update` in a terminal once: sudo asks for a password.")
        XCTAssertEqual(switches.shown(git, instance: "ana", jobs: Jobs()), .init(on: true, busy: false))
        XCTAssertEqual(switches.refusals["ana"], "Run `muxscope instance update` in a terminal once: sudo asks for a password.")
        switches.asked(off)
        XCTAssertNil(switches.refusals["ana"])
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

    /// A container project's plan lists its conversations, a running one as
    /// stopping, in the worker's order, as the remove sheet shows them.
    func testAContainerProjectsRemovalPlanListsItsConversations() {
        let lines = [
            "The container muxscope-groceries (running): every agent in it ends",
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

    // MARK: Container projects

    func testContainerProjectsListAndOfferWhatTheirStateAllows() {
        let projects = WireContainerProject.list([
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
            SharingRequest.removeProject(instance: nil, plan: "p").fields,
            ["type": "projects", "action": "remove", "args": ["plan": "p"]])
        XCTAssertEqual(
            SharingRequest.share(project: "groceries", person: "ben").fields,
            ["type": "shares", "action": "share", "args": ["project": "groceries", "person": "ben"]])
        XCTAssertEqual(SharingRequest.unshare(id: "s1").fields, ["type": "shares", "action": "unshare", "args": ["id": "s1"]])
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

    /// The worker's own cases (crates/protocol), which the web kit runs too.
    func testTypedProjectNamesFoldAsTheWorkerFoldsThem() throws {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().appendingPathComponent("../../../../../fixtures/machine-names.json").standardized
        let cases = try JSONDecoder().decode([NameCase].self, from: Data(contentsOf: url))
        XCTAssertGreaterThan(cases.count, 10)
        for item in cases {
            XCTAssertEqual(ProjectSource.machineName(item.typed), item.name, item.typed)
        }
    }

    /// A tool call with a blank summary has none, so its line never reads " , done".
    func testABlankToolSummaryIsNone() {
        XCTAssertNil(ToolCall(wire: WireToolCall(name: "AskUserQuestion", detail: " ", done: true)).detail)
        XCTAssertNil(ToolCall(wire: WireToolCall(name: "AskUserQuestion", detail: "", done: true)).detail)
        XCTAssertEqual(ToolCall(wire: WireToolCall(name: "Bash", detail: " ls ", done: nil)).detail, "ls")
    }

    /// Add Person refuses, as typed, a Linux or display name someone has.
    func testANewPersonsNameSomeoneHasIsRefused() {
        let people = [WirePerson(name: "test", display_name: "Test", admin: false, me: false, state: .linked)]
        let instances = [
            WireInstance(
                name: "nora", display_name: "Nora", uid: 1001, port: 8744, web_url: "https://h:8744", state: "ready",
                worker_running: true, endpoint_up: true, current: true, link: .linked, projects: [], address: nil,
                capabilities: [])
        ]
        for taken in ["test", "TEST", "Nora", " nora ", "Test"] {
            XCTAssertTrue(personNameTaken(taken, people: people, instances: instances), taken)
        }
        for free in ["", "ana", "Norah"] {
            XCTAssertFalse(personNameTaken(free, people: people, instances: instances), free)
        }
        XCTAssertEqual(personNameTakenProblem, "Someone is already called that.")
    }

    /// The machine panel says Starting… or Stopping… until the listed state
    /// shows it, and never shows an ended link's error as the state.
    func testTheMachinePanelSaysWhatItAskedForUntilItSettles() {
        func machine(_ state: WireContainerState, error: String? = nil) -> WireContainerProject {
            WireContainerProject(
                name: "shop", state: state, repo: "/r", origin: .new, image_current: true, memory: "4g", agents: 0,
                unfetched: nil, shares: nil, error: error)
        }
        let closed = "The machine's event channel closed"
        // Stop: the link ends first (unreachable), then the list says stopped.
        XCTAssertEqual(machine(.unreachable, error: closed).shownState(.stopping), "Stopping…")
        XCTAssertNil(machine(.unreachable, error: closed).shownError(.stopping))
        XCTAssertEqual(machine(.running).shownState(.stopping), "Stopping…")
        XCTAssertEqual(machine(.stopped).shownState(.stopping), "Stopped")
        // Start: stopped until the worker relinks it.
        XCTAssertEqual(machine(.stopped).shownState(.starting), "Starting…")
        XCTAssertEqual(machine(.running).shownState(.starting), "Running")
        // With nothing asked: the listed state; an ended link's error is not shown.
        XCTAssertEqual(machine(.unreachable, error: closed).shownState(nil), "Not reachable")
        XCTAssertNil(machine(.unreachable, error: closed).shownError(nil))
        XCTAssertEqual(machine(.unavailable, error: "podman: permission denied").shownError(nil), "podman: permission denied")
        XCTAssertEqual(machine(.unavailable).shownState(nil), "Unavailable")
    }
}

extension SharingTests {
    /// Recreate is asked only once the person confirmed it, its stopping included.
    func testRecreateAlwaysSaysToStopFirst() {
        XCTAssertEqual(
            SharingRequest.recreate(instance: nil, name: "shop").fields,
            ["type": "projects", "action": "recreate", "args": ["name": "shop", "stop": true]])
        XCTAssertEqual(
            SharingRequest.recreate(instance: "ana", name: "shop").fields["args"],
            ["name": "shop", "stop": true, "instance": "ana"])
    }
}

extension SharingTests {
    /// An added person's first code comes with their job; without one, a code is asked for.
    func testAnAddedPersonsJobCarriesTheirPairing() throws {
        let added: JSON = [
            "id": "j1", "kind": "instance_add", "target": "mira", "steps": ["ready"], "step": "ready", "state": "done",
            "started_ms": 1,
            "pairing": ["code": "ABCD", "qr": "https://w/#pair=ABCD", "web_url": "https://w/", "expires_ms": 9],
        ]
        let job = try added.decode(WireJob.self)
        XCTAssertEqual(job.pairing, WirePairing(code: "ABCD", qr: "https://w/#pair=ABCD", web_url: "https://w/", expires_ms: 9))
        let plain: JSON = ["id": "j2", "kind": "instance_add", "target": "ana", "steps": [], "state": "done", "started_ms": 1]
        let without = try plain.decode(WireJob.self)
        XCTAssertNil(without.pairing)
    }
}

extension SharingTests {
    /// A recorded project with no machine is finished, not started; its home tag says so.
    func testAProjectNeverFinishedIsFinishedNotStarted() {
        XCTAssertEqual(
            SharingRequest.finish(instance: "qa2", name: "qa2-proj").fields,
            ["type": "projects", "action": "finish", "args": ["name": "qa2-proj", "instance": "qa2"]])
        let absent = WireContainerProject(
            name: "half", state: .absent, repo: "/home/x/projects/half", origin: .new, image_current: false, memory: "4g",
            agents: 0, unfetched: nil, shares: nil, error: nil)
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
            SharingRequest.removeProjectPlan(instance: nil, name: "shop", deleteFolder: true).fields,
            ["type": "projects", "action": "remove_plan", "args": ["name": "shop", "delete_folder": true]])
        XCTAssertEqual(
            SharingRequest.removeProjectPlan(instance: nil, name: "shop", deleteFolder: false).fields,
            ["type": "projects", "action": "remove_plan", "args": ["name": "shop"]])
        XCTAssertEqual(
            SharingRequest.removeProject(instance: "ana", plan: "p").fields,
            ["type": "projects", "action": "remove", "args": ["plan": "p", "instance": "ana"]])
    }
}

private struct NameCase: Decodable {
    let typed: String
    let name: String?
}
