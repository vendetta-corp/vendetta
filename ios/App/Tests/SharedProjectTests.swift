import SwiftUI
import VendettaKit
import XCTest

@testable import Vendetta

/// A project another person shares beside one of this person's own of the same name: each opens as itself.
extension AppModelTests {
    /// Ana shares recipes with this person, who has a project of that name too.
    private func bothRecipes(ana state: String = "linked") async throws -> AppModel {
        MockSharing.testing = true
        MockSharing.shared.world()
        MockSharing.shared.setLink("ana", state)
        addTeardownBlock { @MainActor in
            MockSharing.testing = false
            MockSharing.shared.world()
        }
        let model = model()
        model.start()
        let ready = await wait { model.isOnline && model.synced && model.listing.groups["g-peer-ana-recipes"] != nil }
        XCTAssertTrue(ready)
        await model.refreshProjects()
        model.projects.append(ProjectSession(name: "recipes", cwd: "/home/me/recipes", record: "local:host:recipes"))
        return model
    }

    /// New agent on Ana's recipes starts in hers, on one's own in one's own.
    func testNewAgentOnASharedProjectStartsInThatOne() async throws {
        let model = try await bothRecipes()
        var shared = NewAgentForm(opened: "recipes · Ana")
        shared.know(model.newAgentKnown)
        XCTAssertEqual(shared.project?.group, "g-peer-ana-recipes")
        XCTAssertEqual(shared.create["group"], "g-peer-ana-recipes")
        XCTAssertNil(shared.shown.refused)
        var own = NewAgentForm(opened: "recipes")
        own.know(model.newAgentKnown)
        XCTAssertEqual(own.project?.record, "local:host:recipes")
        XCTAssertNil(own.create["group"])
        // Listed after one's own, each under its owner; Boris's Vendetta is out of reach, so his is not.
        let offered = own.known.projects.filter { $0.group != nil }
        XCTAssertEqual(offered.map(\.title), ["qa-hello · Ana", "recipes · Ana"])
        XCTAssertEqual(own.rows["g-peer-ana-recipes"]?.line, "Shared by Ana, in their sandbox")
        // What the share sheet offers names them apart too.
        XCTAssertEqual(model.offeredProjects.map(\.title).filter { $0.hasPrefix("recipes") }, ["recipes", "recipes · Ana"])
    }

    /// Its screen is its own: its chats and record, and no New agent while Ana's Vendetta is out of reach.
    func testASharedProjectsScreenIsItsOwn() async throws {
        let model = try await bothRecipes(ana: "unreachable")
        let section = try XCTUnwrap(model.listing.home().sections.first { $0.id == "g-peer-ana-recipes" })
        XCTAssertEqual(section.title, "recipes · Ana")
        XCTAssertEqual(section.name, "recipes")
        XCTAssertEqual(model.listing.tree(project: section.title).sections.map(\.id), ["g-peer-ana-recipes"])
        XCTAssertEqual(model.listing.projectName(try XCTUnwrap(model.listing.topics["ts1"])), "recipes · Ana")
        XCTAssertFalse(model.startsAgents(in: "recipes · Ana"))
        XCTAssertTrue(model.startsAgents(in: "recipes"))
        XCTAssertNil(model.record("recipes · Ana"))
        XCTAssertEqual(model.record("recipes")?.cwd, "/home/me/recipes")
        XCTAssertFalse(model.speaksTerminal("recipes · Ana"))
        XCTAssertFalse(model.offeredProjects.contains { $0.sharedBy == "Ana" })
    }
}
