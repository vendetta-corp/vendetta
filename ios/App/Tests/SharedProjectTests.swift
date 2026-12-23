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

    /// An ended conversation of hers is hers to keep and delete, in History and on its card; one's own stays as it was.
    func testASharedEndedConversationIsTheSharersToKeepAndDelete() async throws {
        let model = try await bothRecipes()
        await model.refreshHistory()
        let hers = try XCTUnwrap(model.history.first { $0.title == "Freezer soups" })
        let own = try XCTUnwrap(model.history.first { $0.title == "Personal coach" })
        XCTAssertEqual(hers.projectTitle, "recipes · Ana")
        XCTAssertFalse(model.canKeep(hers))
        XCTAssertNil(model.deletion(hers))
        XCTAssertTrue(model.access(hers).allows("resume"))
        XCTAssertTrue(model.canKeep(own))
        XCTAssertEqual(model.deletion(own), AgentDeletion(entry: own))
        // A live chat's entry too, as its chat says, whatever the entry holds.
        func live(_ topic: String) -> HistoryEntry {
            HistoryEntry(wire: WireHistoryEntry(
                id: "h-\(topic)", title: topic, provider: "claude", project: "", state: .idle, updated_ms: 0, topic: topic,
                conversation_key: "conv-\(topic)", muted: false, kept: false, ephemeral: false, deletes_ms: nil,
                sandbox: nil, declared: nil, shared: nil, avatar: nil))
        }
        XCTAssertFalse(model.canKeep(live("ts1")))
        XCTAssertTrue(model.canKeep(live("t-coach")))
        // It resumes in hers, and makes no project of one's own by the plain name.
        XCTAssertEqual(model.resumeWording(hers.projectTitle), "Resumes the conversation in recipes · Ana.")
        let titles = MockList.value(
            topics: [], groups: MockSharing.shared.groups, pins: Pins(agents: [], projects: []), history: MockSharing.shared.ended(now: 0), files: []
        )["sections"].array?.compactMap { $0["title"].string }
        XCTAssertEqual(titles?.filter { $0.hasPrefix("recipes") }, ["recipes · Ana"])
    }

    /// A live chat and an ended conversation of hers name her as the host that is away, in the same words, while
    /// her Vendetta is out of reach; reachable, neither says it.
    func testBothLiveAndEndedRowsSayTheSharerIsOffline() async throws {
        let model = try await bothRecipes(ana: "unreachable")
        await model.refreshHistory()
        let live = await wait { model.feed("ts1").place.first?.down == true }
        XCTAssertTrue(live)
        let ended = try XCTUnwrap(model.history.first { $0.title == "Freezer soups" }).place
        XCTAssertEqual(ended.first, PlacePart(kind: .host, text: "Ana offline", down: true))
        XCTAssertEqual(model.feed("ts1").place, ended)
        let linked = PlacePart.of(
            sandbox: WireAgentSandbox(name: "recipes", state: .running), project: "recipes", shared: WireSharedFrom(by: "Ana", state: .linked))
        XCTAssertNil(linked.first { $0.kind == .host })
    }

    /// One of another person's chats among the chosen turns Delete and the team actions off, and none of theirs is
    /// offered as a manager.
    func testAnothersChatIsNeitherDeletedNorInATeam() async throws {
        let model = try await bothRecipes()
        let hers = try XCTUnwrap(model.listing.topics["ts1"])
        let own = try XCTUnwrap(model.listing.topics["t-coach"])
        for action in ["team", "delete"] {
            XCTAssertTrue([own].allow(action))
            XCTAssertFalse([hers].allow(action))
            XCTAssertFalse([own, hers].allow(action))
        }
        let asked = ChatsAsked(chats: model.listing.shown, query: "")
        XCTAssertTrue(asked.agents().contains { $0.id == "ts1" })
        let managers = asked.managers(of: ["t-coach"])
        XCTAssertFalse(managers.isEmpty)
        XCTAssertFalse(managers.contains { $0.shared != nil || $0.master || $0.id == "t-coach" })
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
