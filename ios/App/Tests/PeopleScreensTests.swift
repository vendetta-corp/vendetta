import VendettaKit
import XCTest

@testable import Vendetta

/// People and sharing on the mock, which answers from fixtures/kit/people_overview.json
/// as docs/dev/plans/sharing.md has it.
extension AppModelTests {
    /// Worked out again from the fixture's entries, every list and line is the fixture's own:
    /// the mock's resolver follows the contract's rules.
    func testTheMocksResolverGivesTheFixturesLists() throws {
        let mock = MockPeople()
        let before = mock.overview
        mock.resolve()
        XCTAssertEqual(mock.overview["everyone"], before["everyone"])
        XCTAssertEqual(mock.overview["projects"], before["projects"])
        XCTAssertEqual(mock.overview["me"]?["line"], before["me"]?["line"])
        XCTAssertEqual(mock.overview["host"], before["host"])
        for (got, want) in zip(mock.people, (before["people"]?.array ?? []).map(MockPeople.object)) {
            let name = want["name"]?.string ?? ""
            XCTAssertEqual(got["sharing"], want["sharing"], name)
            XCTAssertEqual(got["line"], want["line"], name)
            if let projects = want["project_sharing"] { XCTAssertEqual(got["project_sharing"], projects, name) }
        }
    }

    func peopleModel() async -> AppModel {
        MockPeople.shared.reset()
        addTeardownBlock { @MainActor in MockPeople.shared.reset() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced && model.peopleOverview != nil }
        return model
    }

    func testPeopleReadTheOverviewAndASwitchChangesTheList() async throws {
        let model = await peopleModel()
        let overview = try XCTUnwrap(model.peopleOverview)
        XCTAssertEqual(overview.people.map(\.name), ["ana", "boris", "cleo", "dana"])
        XCTAssertEqual(overview.me.line, "3 projects · 1 shared with Ana")
        let ana = try XCTUnwrap(overview.person("ana"))
        XCTAssertEqual(ana.summary, "Claude · Git · Voice · 4 more · 2 projects")
        XCTAssertEqual(overview.person("boris")?.summary, "Address not live yet")
        XCTAssertEqual(overview.person("dana")?.summary, "Setting up: their Master")
        XCTAssertEqual(model.sharingList(.person("ana")).first { $0.what == "skill:writing-plans" }?.from(owner: nil), "From Everyone")
        XCTAssertEqual(
            model.sharingList(.project(owner: "ana", name: "pinebox")).filter(\.here).map(\.what), ["mcp:gateway"],
            "Ana's project: her list, and its own extra")

        // Off, then on again: a running project of hers takes it at its next restart.
        let off = await model.setSharing(.person("ana"), "claude", on: false)
        XCTAssertTrue(off)
        XCTAssertNil(model.sharingList(.person("ana")).first { $0.kind == .claude })
        let on = await model.setSharing(.person("ana"), "claude", on: true)
        XCTAssertTrue(on)
        let claude = try XCTUnwrap(model.sharingList(.person("ana")).first { $0.kind == .claude })
        XCTAssertEqual(claude.stateLine, "Applies when pinebox restarts")

        // My own project has my Git: refused, nothing changes.
        let refused = await model.setSharing(.project(owner: nil, name: "vendetta"), "git", on: true)
        XCTAssertFalse(refused)
        XCTAssertNotNil(model.toast)
    }

    /// Claude's source per target: replaced on a target's own entry, an entry of its own on one
    /// that inherits Claude, and the default dropping the source (and on the host or my own
    /// project, the entry).
    func testClaudesSourceIsChosenPerTarget() async throws {
        let model = await peopleModel()
        func claude(_ target: ShareTarget) -> SharingItem? { model.sharingList(target).first { $0.kind == .claude } }

        let ana = try XCTUnwrap(claude(.person("ana")))
        XCTAssertEqual(ana.what, "claude@own")
        XCTAssertEqual(ana.loginChoice?.shown, "This worker")
        XCTAssertEqual(claude(.person("cleo"))?.loginChoice?.shown, "Default · Coordinator")

        var done = await model.setClaudeLogin(.person("ana"), .coordinator)
        XCTAssertTrue(done)
        XCTAssertEqual(claude(.person("ana"))?.what, "claude@coordinator")
        XCTAssertEqual(claude(.person("ana"))?.login?.here, .coordinator)
        XCTAssertEqual(claude(.person("ana"))?.detail, "Your login, from the coordinator")
        XCTAssertEqual(claude(.project(owner: "ana", name: "pinebox"))?.login?.uses, .coordinator, "her projects follow her")

        done = await model.setClaudeLogin(.person("ana"), nil)
        XCTAssertTrue(done)
        XCTAssertEqual(claude(.person("ana"))?.what, "claude")
        XCTAssertNil(claude(.person("ana"))?.login?.here)
        XCTAssertTrue(claude(.person("ana"))?.here == true, "still hers")

        // A project that has Claude from her gets an entry naming the source.
        done = await model.setClaudeLogin(.project(owner: "ana", name: "pinebox"), .own)
        XCTAssertTrue(done)
        let pinebox = try XCTUnwrap(claude(.project(owner: "ana", name: "pinebox")))
        XCTAssertEqual(pinebox.login?.here, .own)
        XCTAssertTrue(pinebox.here)
        XCTAssertEqual(pinebox.sources, [.person, .project])

        // My own agents and projects always have Claude: default drops the entry.
        XCTAssertEqual(claude(.host)?.isAlways, true)
        XCTAssertEqual(claude(.host)?.login?.here, .own)
        done = await model.setClaudeLogin(.host, nil)
        XCTAssertTrue(done)
        XCTAssertNil(claude(.host)?.login?.here)
        XCTAssertEqual(claude(.host)?.loginChoice?.shown, "Default · Coordinator")
        let mine = ShareTarget.project(owner: nil, name: "vendetta")
        XCTAssertEqual(model.sharingList(mine).first?.isAlways, true)
        done = await model.setClaudeLogin(mine, .own)
        XCTAssertTrue(done)
        XCTAssertEqual(claude(mine)?.login?.here, .own)
        XCTAssertEqual(claude(mine)?.detail, "Your login, from this worker")
        XCTAssertEqual(model.sharingList(mine).filter { $0.kind == .claude }.count, 1)

        // Off names the entry as it is kept: Claude from its source goes.
        _ = await model.setClaudeLogin(.person("ana"), .own)
        let off = await model.setSharing(.person("ana"), try XCTUnwrap(claude(.person("ana"))).what, on: false)
        XCTAssertTrue(off)
        XCTAssertNil(claude(.person("ana")))
    }

    func testThePickersSourcesSayWhatIsOnAndWhyOneCannotBe() async throws {
        let model = await peopleModel()
        let skills = try await model.sharingSources(.skills, .person("ana")).get().items
        XCTAssertEqual(skills.first { $0.what == "skill:humanizer" }?.on, true)
        XCTAssertEqual(skills.first { $0.what == "skill:writing-plans" }?.sources, [.everyone])
        XCTAssertEqual(skills.first { $0.what == "skill:proton-pass" }?.state, .refused)
        XCTAssertNotNil(skills.first { $0.what == "skill:proton-pass" }?.reason)
        let found = await model.searchSharingItems("npm", .person("ana"))
        XCTAssertEqual(found.map(\.title), ["npm token"])
        let shared = await model.setSharing(.person("ana"), found[0].what, on: true)
        XCTAssertTrue(shared)
        XCTAssertTrue(model.sharingList(.person("ana")).contains { $0.what == found[0].what && $0.here })
    }

    func testAnAddedPersonSetsUpThenHasACode() async throws {
        let model = await peopleModel()
        guard case .done = await model.startJob(.addPerson(name: "eva", displayName: "Eva")) else { return XCTFail("refused") }
        let online = await wait { model.peopleOverview?.person("eva")?.status == .online }
        XCTAssertTrue(online)
        let eva = try XCTUnwrap(model.peopleOverview?.person("eva"))
        XCTAssertEqual(eva.sharing?.map(\.kind), [.claude, .git, .voice, .skill], "the defaults, and what Everyone has")
        let card = try await model.connect("eva").get()
        XCTAssertFalse(card.code.isEmpty)
        XCTAssertTrue(card.invite.contains(card.code))
    }

    /// The source menu's words, and which lists show Claude's row.
    func testClaudesSourceMenuWordsAndRows() throws {
        let chosen = WireSharingLogin(uses: .own, here: .own, default: .coordinator, choose: true)
        XCTAssertEqual(chosen.shown, "This worker")
        XCTAssertEqual(chosen.defaultTitle, "Default (Coordinator)")
        let following = WireSharingLogin(uses: .coordinator, here: nil, default: .coordinator, choose: true)
        XCTAssertEqual(following.shown, "Default · Coordinator")
        XCTAssertEqual(WireSharingLogin(uses: .own, here: nil, default: .own, choose: true).shown, "Default · This worker")
        XCTAssertEqual(WireSharingLogin(uses: .own, here: .coordinator, default: .own, choose: true).defaultTitle, "Default (This worker)")

        func item(_ what: String, kind: WireSharingKind = .claude, always: Bool? = nil, login: WireSharingLogin?) -> SharingItem {
            SharingItem(
                what: what, kind: kind, title: "Claude", detail: nil, sources: [], here: true, state: .ok, restart: [], always: always,
                login: login)
        }
        XCTAssertEqual(item("claude@own", login: chosen).loginChoice, chosen)
        XCTAssertNil(item("claude", login: WireSharingLogin(uses: .own, here: nil, default: .own, choose: false)).loginChoice, "no choice: as today")
        XCTAssertNil(item("git", kind: .git, login: chosen).loginChoice)

        let mine = ShareTarget.project(owner: nil, name: "vendetta")
        XCTAssertEqual(SharingRows.rows(mine, []), [.codex, .agy, .skills, .mcp, .passwords])
        XCTAssertEqual(SharingRows.rows(mine, [item("claude", always: true, login: following)]), [.claude, .codex, .agy, .skills, .mcp, .passwords])
        XCTAssertEqual(SharingRows.rows(.host, []), [.claude], "my own agents always have my Codex and Google logins")
        XCTAssertEqual(SharingRows.rows(.person("ana"), [item("claude@own", login: chosen)]), ShareRow.allCases)
        XCTAssertEqual(ShareTarget.host.to, "host")
    }
}
