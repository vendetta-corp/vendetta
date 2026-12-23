import XCTest

@testable import VendettaKit

/// A new agent's form as its picks and what the server says change; the kit's answer for each ask is held by
/// fixtures/kit/new_agent.json, whose options and harnesses these use.
final class NewAgentFormTests: XCTestCase {
    private func place(_ name: String, sandbox: Bool = false, on: String? = nil, refused: WireProjectRefusal? = nil) -> WireProjectPlace {
        WireProjectPlace(
            place: name, kind: sandbox ? .sandbox : .host, on: on, host: nil, beside_hosts: nil, os: "linux", tags: [], checkout: "/home/me/shop", clonable: false,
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
        XCTAssertEqual(form.create, ["project_id": "p1", "place": "vm", "login": ["provider": "codex", "source": "own"]])
        XCTAssertEqual(form.takenLogin?.label, "Codex on vm")
        form.pick(place: "vm/shop")
        XCTAssertEqual(form.shown.harnesses.map(\.id), ["claude", "omp"], "only what a sandbox runs")
        XCTAssertEqual(form.shown.logins, [])
        XCTAssertEqual(form.create, ["project_id": "p1", "place": "vm/shop", "provider": "claude"])
        // Back on the host, the owner's own harness again: the default.
        form.pick(place: "vm")
        XCTAssertEqual(form.shown.provider, "")
        XCTAssertEqual(form.shown.runs, "codex")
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
        XCTAssertEqual(form.offered?.placeViews.last?.status, "Not reachable now")
        // Its host answers: the sandbox itself is gone.
        form.know(try known([chats, less]))
        XCTAssertEqual(form.shown.lost, "place_unknown")
        XCTAssertEqual(form.shown.host.said, "vm, sandbox shop")
        XCTAssertEqual(form.shown.refused, "Sandbox shop is no longer listed")
        XCTAssertEqual(form.offered?.placeViews.last?.status, "No longer listed")
        XCTAssertTrue(form.blocked)
        XCTAssertTrue(form.picksPlace, "one place is left, to pick instead")
        XCTAssertEqual(form.offered?.places.map(\.place), ["vm", "vm/shop"])
        XCTAssertEqual(form.offered?.placeViews.last?.starts, false)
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

    /// A shared project whose sharer unlinks stays picked, and Start waits.
    func testAProjectPickedThatGoesAwayWaits() throws {
        var form = try form()
        form.pick(project: soup)
        XCTAssertEqual(form.create, ["project": "soup", "cwd": "", "group": "g1", "provider": "claude"])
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
        XCTAssertEqual(tapped.create, ["project_id": "p2", "place": "vm/box", "provider": "claude"])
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
}
