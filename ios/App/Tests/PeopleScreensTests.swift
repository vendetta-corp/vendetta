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
        XCTAssertNil(model.sharingList(.person("ana")).first { $0.kind == "claude" })
        let on = await model.setSharing(.person("ana"), "claude", on: true)
        XCTAssertTrue(on)
        let claude = try XCTUnwrap(model.sharingList(.person("ana")).first { $0.kind == "claude" })
        XCTAssertEqual(claude.stateLine, "Applies when pinebox restarts")

        // My own project has my Claude: refused, nothing changes.
        let refused = await model.setSharing(.project(owner: nil, name: "vendetta"), "claude", on: true)
        XCTAssertFalse(refused)
        XCTAssertNotNil(model.toast)
    }

    func testThePickersSourcesSayWhatIsOnAndWhyOneCannotBe() async throws {
        let model = await peopleModel()
        let skills = try await model.sharingSources(.skills, .person("ana")).get().items
        XCTAssertEqual(skills.first { $0.what == "skill:humanizer" }?.on, true)
        XCTAssertEqual(skills.first { $0.what == "skill:writing-plans" }?.sources, ["everyone"])
        XCTAssertEqual(skills.first { $0.what == "skill:proton-pass" }?.state, "refused")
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
        let online = await wait { model.peopleOverview?.person("eva")?.status == "online" }
        XCTAssertTrue(online)
        let eva = try XCTUnwrap(model.peopleOverview?.person("eva"))
        XCTAssertEqual(eva.sharing?.map(\.kind), ["claude", "git", "voice", "skill"], "the defaults, and what Everyone has")
        let card = try await model.connect("eva").get()
        XCTAssertFalse(card.code.isEmpty)
        XCTAssertTrue(card.invite.contains(card.code))
    }
}
