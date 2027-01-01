import XCTest

@testable import VendettaKit

/// A new agent's form as its picks and what the server says change; the kit's answer for each ask is held by
/// fixtures/kit/new_agent.json, whose options and harnesses these use.
final class NewAgentFormTests: XCTestCase {
    private func place(_ name: String, sandbox: Bool = false, on: String? = nil, refused: WireProjectRefusal? = nil) -> WireProjectPlace {
        WireProjectPlace(
            place: name, kind: sandbox ? .sandbox : .host, on: on, os: "linux", tags: [], checkout: "/home/me/shop", clonable: false,
            refused: refused, reason: nil)
    }

    /// `shop` starts on vm, has a sandbox there, and the Mac, which refuses Codex.
    private var shop: ProjectSession {
        ProjectSession(
            name: "shop", cwd: "/home/me/shop", record: "p1", defaultPlace: "vm",
            places: [place("vm"), place("mac"), place("vm/shop", sandbox: true, on: "vm")])
    }
    private var chats: ProjectSession {
        ProjectSession(name: "Chats", cwd: "", record: "chats", defaultPlace: "desk", places: [place("desk"), place("vm")], builtIn: true)
    }
    private var box: ProjectSession {
        ProjectSession(name: "box", cwd: "", record: "p2", defaultPlace: "vm/box", places: [place("vm/box", sandbox: true, on: "vm")])
    }
    private let soup = ProjectSession(name: "soup", cwd: "", group: "g1", sharedBy: "Ana")

    private func known(_ projects: [ProjectSession]) throws -> NewAgentForm.Known {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/new_agent.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        let list = harnesses(fixture["harnesses"])
        return NewAgentForm.Known(
            projects: projects, listed: true, options: try XCTUnwrap(LaunchOptions(fixture["options"], harnesses: list)), harnesses: list,
            own: "desk")
    }

    private func form(_ projects: [ProjectSession]? = nil, opened: String? = "shop", place: String? = nil) throws -> NewAgentForm {
        var form = NewAgentForm(opened: opened, place: place)
        form.know(try known(projects ?? [chats, shop, box, soup]))
        return form
    }

    /// What a start names is what the form shows: the default place too, and a login only on a host.
    func testItSendsThePlaceItShows() throws {
        var form = try form()
        XCTAssertEqual(form.shown.host.said, "vm")
        XCTAssertEqual(
            form.create,
            ["project_id": "p1", "place": "vm", "login": ["provider": "codex", "source": "own"], "model": "gpt-6", "effort": "high"])
        XCTAssertEqual(form.takenLogin?.label, "Codex on vm")
        form.pick(place: "vm/shop")
        XCTAssertEqual(form.shown.harnesses.map(\.id), ["claude", "omp"], "only what a sandbox runs")
        XCTAssertEqual(form.shown.logins, [])
        XCTAssertEqual(
            form.create, ["project_id": "p1", "place": "vm/shop", "provider": "claude", "model": "opus", "effort": "high"])
        // Back on the host, the owner's own harness again: the default.
        form.pick(place: "vm")
        XCTAssertEqual(form.shown.provider, "")
        XCTAssertEqual(form.shown.runs, "codex")
    }

    /// The model and effort it starts with are chosen from the start; untouched they are sent
    /// by name, and a team's own come before the harness's.
    func testTheModelAndEffortItStartsWithAreChosenFromTheStart() throws {
        var options = try JSON.parse(#"""
            {"default_provider": "claude", "ephemeral_after_ms": 0,
             "providers": [{"provider": "claude", "team": {}, "models": [
                 {"id": "opus", "name": "Opus 5.5"}, {"id": "haiku", "name": "Haiku 5.5", "efforts": []}]}],
             "defaults": {"vm": {"claude": [{"model": "opus", "efforts": {"opus": "high"}}]}}}
            """#)
        var known = try known([shop])
        known.options = try XCTUnwrap(LaunchOptions(options, harnesses: known.harnesses))
        var form = NewAgentForm(opened: "shop")
        form.know(known)
        let choices = try XCTUnwrap(form.choices)
        XCTAssertEqual(form.models(choices)?.selected, "opus")
        XCTAssertEqual(form.efforts()?.selected, "high")
        XCTAssertEqual([form.create["model"], form.create["effort"]], ["opus", "high"])
        form.agentPick.model = "haiku"
        XCTAssertNil(form.efforts(), "a model without efforts asks for none")
        XCTAssertEqual(form.create["model"], "haiku")
        form.agentPick.model = nil
        form.joins = TeamChoices(["claude": LaunchPick(effort: "low")])
        XCTAssertEqual(form.efforts()?.selected, "low")
        // Until the team's are read, nothing is shown or named for them.
        form.teamUnread = true
        XCTAssertTrue(form.reading)
        XCTAssertNil(form.create["effort"])
        form.teamUnread = false
        // A harness that lists no model has neither.
        options = try JSON.parse(#"{"default_provider": "claude", "ephemeral_after_ms": 0, "providers": [{"provider": "claude", "team": {}, "models": []}]}"#)
        known.options = try XCTUnwrap(LaunchOptions(options, harnesses: known.harnesses))
        form.joins = nil
        form.know(known)
        XCTAssertNil(form.models(try XCTUnwrap(form.choices)))
        XCTAssertNil(form.efforts())
        XCTAssertNil(form.create["model"])
        XCTAssertNil(form.create["effort"])
    }

    /// Opened beside an agent, it starts on that one's host; another project starts on its own default.
    func testAnotherProjectStartsOnItsOwnDefault() throws {
        var form = try form(place: "mac")
        XCTAssertEqual(form.shown.place?.place, "mac")
        form.pick(project: chats)
        XCTAssertEqual(form.create["place"], "desk")
        form.pick(project: shop)
        XCTAssertEqual(form.create["place"], "vm")
    }

    /// With none opened from it is Chats; opened from one that is not listed, none until one is picked.
    func testTheProjectItOpensOn() throws {
        XCTAssertEqual(try form(opened: nil).project?.name, "Chats")
        let missing = try form(opened: "aquarium")
        XCTAssertNil(missing.project)
        XCTAssertEqual(missing.shown.refused, "Choose a project first")
        var sheet = NewAgentForm(elseChats: false)
        sheet.know(try known([chats, shop]))
        XCTAssertNil(sheet.project)
        sheet.open(from: "shop")
        XCTAssertEqual(sheet.project?.name, "shop")
    }

    /// A host picked that goes away stays, unreachable, and is still in its picker; a default never picked follows the project.
    func testAPlacePickedThatGoesAwayWaits() throws {
        let less = ProjectSession(name: "shop", cwd: "/home/me/shop", record: "p1", defaultPlace: "vm", places: [place("vm")])
        var form = try form()
        form.pick(place: "vm/shop")
        var down = less
        down.places = [place("vm", refused: .workerUnreachable)]
        form.know(try known([chats, down]))
        XCTAssertEqual(form.shown.lost, "worker_unreachable")
        XCTAssertEqual(form.shown.refused, "vm is unreachable")
        XCTAssertEqual(form.places.last?.status, "Not reachable now")
        // Its host answers: the sandbox itself is gone.
        form.know(try known([chats, less]))
        XCTAssertEqual(form.shown.lost, "place_unknown")
        XCTAssertEqual(form.shown.host.said, "vm, sandbox shop")
        XCTAssertEqual(form.shown.refused, "Sandbox shop is no longer listed")
        XCTAssertEqual(form.places.last?.status, "No longer listed")
        XCTAssertTrue(form.blocked)
        XCTAssertTrue(form.picksPlace, "one place is left, to pick instead")
        XCTAssertEqual(form.places.map(\.place), ["vm", "vm/shop"])
        XCTAssertEqual(form.places.last?.starts, false)
        form.pick(place: "vm")
        XCTAssertNil(form.shown.refused)
        // Back again before another was picked, it starts there.
        form.know(try known([chats, shop]))
        form.pick(place: "vm/shop")
        form.know(try known([chats, less]))
        form.know(try known([chats, shop]))
        XCTAssertNil(form.shown.refused)

        var never = try self.form(opened: nil)
        XCTAssertEqual(never.create["place"], "desk")
        var moved = chats
        moved.places = [place("vm")]
        never.know(try known([moved]))
        XCTAssertEqual(never.create["place"], "vm")
        XCTAssertNil(never.shown.refused)
    }

    private let acme = WireRunKind(kind: "acme", name: "Acme run", glyph: "A", svg: "<svg/>", png: "")
    /// `shop` where new runs are made, for `reason` not now; `acme-login` is one going.
    private func running(reason: String? = nil, going: Bool = true) -> ProjectSession {
        var shop = shop
        let new = WireProjectPlace(
            place: "vm/acme", kind: .run, on: "vm", os: "", tags: [], checkout: nil, clonable: reason == nil, refused: nil, reason: reason)
        shop.places += [new] + (going ? [place("acme-login")] : [])
        shop.runs = [acme]
        return shop
    }
    private func knownRunning(_ shop: ProjectSession) throws -> NewAgentForm.Known {
        var known = try known([chats, shop])
        known.runWorkers = ["acme-login"]
        return known
    }

    /// A new run stands after the hosts, one going among them, and takes a name, which says whether it joins that one.
    func testANewRunTakesAName() throws {
        var form = try form()
        form.know(try knownRunning(running()))
        XCTAssertEqual(form.places.map(\.name), ["vm", "mac", "acme-login", "New Acme run", "shop"])
        XCTAssertNil(form.shown.run)
        form.pick(place: "vm/acme")
        XCTAssertEqual(form.shown.run?.label, "Run name")
        XCTAssertEqual(form.shown.note, "Starts a new Acme run first")
        XCTAssertEqual(form.create["place"], "vm/acme")
        XCTAssertEqual(form.shown.logins, [], "its worker takes the coordinator's")
        form.runName = "arm-build"
        XCTAssertEqual(form.create["place"], "vm/acme-arm-build")
        XCTAssertNil(form.shown.refused)
        form.runName = "login"
        XCTAssertEqual(form.shown.note, "The agent joins acme-login")
        form.runName = "Arm build"
        XCTAssertEqual(form.shown.run?.problem, "A run's name has only a-z, 0-9 and -.")
        XCTAssertEqual(form.shown.refused, form.shown.run?.problem)
        XCTAssertFalse(form.blocked, "the name is why, not the place")
        // Picked again it keeps the name; another place, or project, has none.
        form.pick(place: "vm/acme")
        XCTAssertEqual(form.runName, "Arm build")
        form.pick(place: "mac")
        XCTAssertNil(form.shown.run)
        form.pick(place: "vm/acme")
        XCTAssertEqual(form.runName, "")
        form.runName = "x"
        form.pick(project: chats)
        XCTAssertEqual(form.runName, "")
    }

    /// One that cannot start says why, offers no name, and is no project's default.
    func testARunThatCannotStartSaysWhy() throws {
        let shop = running(reason: "me/shop has no workflow")
        let off = try XCTUnwrap(shop.placeViews.first { $0.run != nil })
        XCTAssertFalse(off.starts)
        XCTAssertEqual(off.status, "me/shop has no workflow")
        XCTAssertEqual(shop.placeViews.filter(\.canBeDefault).map(\.place), ["vm", "mac", "acme-login", "vm/shop"])
        var form = try form()
        form.know(try knownRunning(shop))
        form.pick(place: "vm/acme")
        XCTAssertNil(form.shown.run)
        XCTAssertEqual(form.shown.refused, "Can't start here: me/shop has no workflow")
    }

    /// A kind goes with the last worker that makes it: the run picked keeps its name and its mark.
    func testARunPickedThatEndsKeepsItsKind() throws {
        var form = try form()
        form.know(try knownRunning(running()))
        form.pick(place: "acme-login")
        form.know(try knownRunning(shop))
        XCTAssertEqual(form.runs, [acme])
        XCTAssertEqual(form.places.last?.name, "acme-login")
        XCTAssertEqual(form.places.last?.run, "acme")
        XCTAssertEqual(form.shown.refused, "acme-login is no longer listed")
        form.pick(place: "vm")
        XCTAssertEqual(form.runs, [])
        XCTAssertNil(form.shown.refused)
    }

    /// A shared project whose sharer unlinks stays picked, and Start waits.
    func testAProjectPickedThatGoesAwayWaits() throws {
        var form = try form()
        form.pick(project: soup)
        XCTAssertEqual(
            form.create, ["project": "soup", "cwd": "", "group": "g1", "provider": "claude", "model": "opus", "effort": "high"])
        var away = try known([chats, shop])
        away.away = ["g1"]
        form.know(away)
        XCTAssertEqual(form.project?.name, "soup")
        XCTAssertEqual(form.shown.refused, "Ana's Vendetta is unreachable")
        // Ana shares it no more: nothing to wait for.
        form.know(try known([chats, shop]))
        XCTAssertEqual(form.project?.name, "soup")
        XCTAssertEqual(form.shown.refused, "soup is no longer shared with you")
    }

    /// Model, effort, and team are the harness's they were picked for, whatever changes it.
    func testPicksBelongToTheirHarness() throws {
        var form = try form()
        form.manager = true
        form.pick(provider: "claude")
        form.agentPick = LaunchPick(model: "opus", effort: "max")
        form.teamPick = LaunchPick(effort: "max")
        XCTAssertEqual(form.create["model"], "opus")
        XCTAssertEqual(form.create["team"], ["claude": ["effort": "max"]])
        form.pick(provider: "codex")
        XCTAssertEqual(form.agentPick, LaunchPick())
        XCTAssertEqual(form.teamPick, LaunchPick())
        form.agentPick = LaunchPick(model: "gpt-6", effort: "high")
        // The Mac refuses Codex: the place changes the harness.
        form.pick(place: "mac")
        XCTAssertEqual(form.shown.runs, "claude")
        XCTAssertEqual(form.agentPick, LaunchPick(effort: "high"))
        XCTAssertNil(form.create["team"])
        // One refused there takes no pick.
        form.pick(provider: "codex")
        XCTAssertEqual(form.shown.runs, "claude")
    }

    /// The models offered are the login's, and a login the place refuses takes no pick.
    func testModelsFollowTheLogin() throws {
        var form = try form()
        form.pick(provider: "omp")
        XCTAssertEqual(form.takenLogin?.id, "claude=own")
        XCTAssertEqual(form.choices?.models.map(\.id), ["opus"])
        form.pick(login: "codex=own")
        XCTAssertEqual(form.choices?.models.map(\.id), ["gpt-6"])
        XCTAssertEqual(form.create["login"], ["provider": "codex", "source": "own"])
        form.pick(place: "mac")
        form.pick(login: "claude=own")
        XCTAssertEqual(form.takenLogin?.id, "codex=own")
    }

    /// Each row says where it starts and what it cannot take; a tap starts on that project's own place.
    func testARowStartsWithItsOwnProjectsPlace() throws {
        var form = try form()
        form.pick(place: "mac")
        XCTAssertEqual(form.rows["shop"]?.line, "vm · ~/shop")
        XCTAssertEqual(form.rows["g1"]?.line, "Shared by Ana, in their sandbox")
        let tapped = form.starting(in: box)
        XCTAssertEqual(
            tapped.create, ["project_id": "p2", "place": "vm/box", "provider": "claude", "model": "opus", "effort": "high"])
        form.pick(place: "vm")
        form.pick(provider: "codex")
        XCTAssertEqual(form.rows["box"]?.noPick, "Its sandbox runs Claude, OMP only")
        XCTAssertNil(form.rows["shop"]?.noPick)
        // The form's own project starts as the form shows it.
        XCTAssertEqual(form.starting(in: shop), form)
    }

    /// The harness a sandbox shows is not the owner's pick: other projects are judged by theirs, until they tap it.
    func testASandboxesHarnessIsAPickOnceTapped() throws {
        let gpu = ProjectSession(name: "gpu", cwd: "", record: "p3", defaultPlace: "quiet", places: [place("quiet")])
        var form = try form([chats, shop, box, gpu], opened: "box")
        XCTAssertEqual(form.shown.runs, "claude")
        XCTAssertNil(form.rows["gpu"]?.noPick)
        XCTAssertEqual(form.rows["gpu"]?.noStart, "Claude can't start here: Claude stays off it")
        var other = form
        other.pick(project: gpu)
        XCTAssertEqual(other.shown.runs, "codex")
        XCTAssertNil(other.shown.refused)
        form.pick(provider: "claude")
        XCTAssertEqual(form.rows["gpu"]?.noPick, "Claude can't start here: Claude stays off it")
        form.pick(project: shop)
        XCTAssertEqual(form.shown.provider, "claude")
    }

    /// Until the options are read, nothing picked is dropped.
    func testBeforeTheOptionsNothingIsDropped() throws {
        var form = NewAgentForm(opened: "shop")
        var early = try known([shop])
        early.options = nil
        early.harnesses = []
        form.know(early)
        XCTAssertNil(form.shown.refused)
        XCTAssertEqual(form.create, ["project_id": "p1", "place": "vm"])
    }

    /// Regular or Headless follows the computer's default, always sends placement when shown,
    /// resets when changing project or place, shows for managers too, and is hidden before a
    /// project is chosen or for sandboxes, unsupported harnesses, and older computers.
    func testHeadlessChoiceFollowsDefaultAndExclusions() throws {
        let raw = """
        {"default_provider":"claude","ephemeral_after_ms":1800000,
         "providers":[{"provider":"claude","models":[],"team":{}},{"provider":"codex","models":[],"team":{}}],
         "headless":{"vm":{"claude":false},"mac":{"claude":true}}}
        """
        let p = ProjectSession(name: "shop", cwd: "", record: "p1", defaultPlace: "vm", places: [place("vm"), place("mac"), place("old"), place("vm/shop", sandbox: true, on: "vm")])
        let other = ProjectSession(name: "other", cwd: "", record: "p2", defaultPlace: "mac", places: [place("mac")])
        var state = try known([p, other])
        state.options = try XCTUnwrap(LaunchOptions(try JSON.parse(raw), harnesses: state.harnesses))

        // Before a project is chosen, the sheet does not show the choice.
        var sheet = NewAgentForm(elseChats: false)
        sheet.know(state)
        XCTAssertNil(sheet.shown.headless)
        XCTAssertNil(sheet.create["placement"])

        var form = NewAgentForm(opened: "shop")
        form.know(state)
        XCTAssertEqual(form.shown.headless?.headless, false)
        XCTAssertEqual(form.shown.headless?.note, "Runs in a terminal you can open.")
        XCTAssertEqual(form.create["placement"], .string("tmux"))

        form.pick(headless: true)
        XCTAssertEqual(form.shown.headless?.headless, true)
        XCTAssertEqual(form.shown.headless?.note, "Runs without a terminal. Lighter, and all in the apps.")
        XCTAssertEqual(form.create["placement"], .string("headless"))

        // Switching project resets the pick to the new project's computer default.
        form.pick(project: other)
        XCTAssertEqual(form.shown.headless?.headless, true)
        form.pick(headless: false)
        XCTAssertEqual(form.create["placement"], .string("tmux"))
        form.pick(project: p)
        XCTAssertEqual(form.shown.headless?.headless, false)
        XCTAssertEqual(form.create["placement"], .string("tmux"))

        // Switching place resets the pick and adopts mac's Headless default.
        form.pick(headless: true)
        form.pick(place: "mac")
        XCTAssertEqual(form.shown.headless?.headless, true)
        XCTAssertEqual(form.create["placement"], .string("headless"))
        form.pick(headless: false)
        XCTAssertEqual(form.create["placement"], .string("tmux"))

        // Older computer, sandbox, and Codex omit the choice and placement; managers keep it.
        form.pick(place: "old")
        XCTAssertNil(form.shown.headless)
        XCTAssertNil(form.create["placement"])
        form.pick(place: "vm/shop")
        XCTAssertNil(form.shown.headless)
        form.pick(place: "vm")
        form.pick(provider: "codex")
        XCTAssertNil(form.shown.headless)
        form.pick(provider: "claude")
        form.manager = true
        XCTAssertEqual(form.shown.headless?.headless, false)
        form.pick(headless: true)
        XCTAssertEqual(form.create["placement"], .string("headless"))
        XCTAssertNil(form.create["team"])
    }
}
