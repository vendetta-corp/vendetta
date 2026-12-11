import XCTest

@testable import VendettaKit

/// A sandbox project with no agents is on home the moment it is listed.
final class HomeProjectsTests: XCTestCase {
    let chats = Kit.constants.chats

    func sandboxProject(_ name: String, _ state: WireSandboxProjectState = .running) -> WireSandboxProject {
        WireSandboxProject(
            name: name, state: state, repo: "/home/nora/projects/\(name)", origin: .new, image_current: true, memory: "4g",
            agents: 0, unfetched: nil, shares: nil, error: nil, host: nil)
    }

    func job(_ id: String, _ state: WireJobState, _ target: String = "soup", kind: WireJobKind = .projectCreate, person: String? = nil) -> WireJob {
        WireJob(id: id, kind: kind, person: person, target: target, step: nil, steps: ["config", "ready"], labels: nil, step_label: nil, state: state, error: nil, started_ms: 1, ended_ms: nil,
            title: nil, connect: nil)
    }

    func testEverySandboxProjectIsListedWithItsSandboxAfterThoseWithAgents() {
        let jobs = Jobs([job("j1", .running, "soup"), job("j2", .failed, "stew")])
        let home = Tree(master: nil, sections: [TreeSection(id: "g-shop", title: "shop", rows: [])]).withProjects(
            [sandboxProject("shop"), sandboxProject("garden", .stopped), sandboxProject("soup", .absent), sandboxProject("stew", .absent)],
            jobs: jobs, groups: [:])
        XCTAssertEqual(home.sections.map(\.title), [chats, "shop", "garden", "soup", "stew"])
        XCTAssertEqual(home.sections.map(\.status), [nil, .running, .stopped, .building, .failed])
        XCTAssertTrue(home.sections.allSatisfy { $0.topics.isEmpty })
    }

    /// Once the create job says done, home says running even while the list,
    /// read before the sandbox linked, still says absent.
    func testAProjectWhoseCreateIsDoneReadsRunningNotBuilding() {
        let absent = sandboxProject("soup", .absent)
        XCTAssertEqual(ProjectStatus(project: absent, jobs: Jobs([job("j1", .done, "soup")])), .running)
        XCTAssertEqual(ProjectStatus(project: absent, jobs: Jobs([job("j1", .running, "soup")])), .building)
        XCTAssertEqual(ProjectStatus(project: absent, jobs: Jobs([job("j1", .failed, "soup")])), .failed)
        // No create running, as after a restart cut one off: never finished, not building for good.
        XCTAssertEqual(ProjectStatus(project: absent, jobs: Jobs()), .failed)
        // Right after the worker starts, one not read yet reads starting, never unfinished.
        XCTAssertEqual(ProjectStatus(project: sandboxProject("soup", .starting), jobs: Jobs()), .starting)
        // Listed states win once the list has them.
        XCTAssertEqual(ProjectStatus(project: sandboxProject("soup", .stopped), jobs: Jobs([job("j1", .done, "soup")])), .stopped)
    }

    /// A sandbox project with agents keeps its sandbox's label, its group's live state first.
    func testAProjectWithAgentsKeepsItsSandboxLabel() {
        let groups = ["g-shop": ProjectGroup(id: "g-shop", name: "shop", sandbox: WireAgentSandbox(name: "shop", state: .stopped))]
        let home = Tree(master: nil, sections: [TreeSection(id: "g-shop", title: "shop", rows: []), TreeSection(id: "g-dot", title: "dot", rows: [])])
            .withProjects([sandboxProject("shop")], jobs: Jobs(), groups: groups)
        XCTAssertEqual(home.sections.map(\.status), [nil, .stopped, nil])
    }

    /// Chats is always listed, right below the Master and above pinned
    /// projects: as an empty project while only the Master is in it, by its
    /// group when there is one. The Master stays its own row.
    func testChatsIsListedRightBelowTheMasterAndAbovePinnedProjects() {
        let master = Topic(id: "t-master", title: "Master", state: .idle, group: "g-chats", master: true, createdMs: 1)
        let shop = Topic(id: "t-shop", title: "Fix checkout", state: .idle, group: "g-shop", createdMs: 3)
        let trip = Topic(id: "t-trip", title: "Weekend trip", state: .idle, group: "g-chats", createdMs: 2)
        let groups = [
            "g-chats": ProjectGroup(id: "g-chats", name: chats), "g-shop": ProjectGroup(id: "g-shop", name: "shop"),
        ]
        var pins = Pins()
        pins.toggle(project: "shop")
        pins.toggle(project: chats)
        func home(_ topics: [Topic]) -> Tree {
            pins.arrange(Tree(topics: Dictionary(uniqueKeysWithValues: topics.map { ($0.id, $0) }), groups: groups, activity: { $0.createdMs }, filter: "", exited: true, starting: [], project: nil))
                .withProjects([sandboxProject("garden")], jobs: Jobs(), groups: groups, chatGroups: Set(topics.compactMap(\.group)))
        }
        let busy = home([master, shop, trip])
        XCTAssertEqual(busy.master?.id, "t-master")
        XCTAssertEqual(busy.sections.map(\.title), [chats, "shop", "garden"])
        XCTAssertEqual(busy.sections.first?.topics.map(\.id), ["t-trip"], "the Master is no row in Chats")
        // Only the Master in it: Chats is still there, empty, by its group.
        let alone = home([master, shop])
        XCTAssertEqual(alone.sections.map(\.id), ["g-chats", "g-shop", "sandbox:garden"])
        XCTAssertTrue(alone.sections[0].topics.isEmpty)
        // No group for it yet, as before any chat: still listed first.
        XCTAssertEqual(Tree(master: nil, sections: []).withProjects([], jobs: Jobs(), groups: [:]).sections.map(\.id), ["chats"])
        // Home with only that empty Chats still says nothing is there yet.
        XCTAssertTrue(Tree(master: nil, sections: []).withProjects([], jobs: Jobs(), groups: [:]).listsNothing)
        XCTAssertFalse(busy.listsNothing)
        // The projects view lists it first too.
        XCTAssertEqual(ProjectSummary.list(tree: alone, history: []).map(\.name), [chats, "shop", "garden"])
    }

    func testASharedProjectWithoutChatsIsListedAndASearchFilters() {
        let groups = ["g-ana-recipes": ProjectGroup(id: "g-ana-recipes", name: "recipes", sharedBy: "Ana")]
        let tree = Tree(master: nil, sections: [])
        XCTAssertEqual(tree.withProjects([], jobs: Jobs(), groups: groups, received: ["g-ana-recipes"]).sections.map(\.id), ["chats", "g-ana-recipes"])
        // Once the share ends, its group left behind is not listed.
        XCTAssertEqual(tree.withProjects([], jobs: Jobs(), groups: groups).sections.map(\.id), ["chats"])
        XCTAssertEqual(tree.withProjects([sandboxProject("garden")], jobs: Jobs(), groups: groups, filter: "GAR").sections.map(\.title), ["garden"])
    }

    /// Auto-delete removed a project's only agent; its group stays, and so does
    /// the project, opening to its history and New Agent. A share that ended
    /// is still no project.
    func testAProjectWhoseChatsAreAllGoneIsStillListed() {
        let groups = [
            "g-cal": ProjectGroup(id: "g-cal", name: "shkolo-calendar"),
            "g-chats": ProjectGroup(id: "g-chats", name: chats),
            "g-shared": ProjectGroup(id: "g-shared", name: "recipes", sharedBy: "Ana"),
        ]
        let shop = TreeSection(id: "g-shop", title: "shop", rows: [])
        let home = Tree(master: nil, sections: [shop]).withProjects([], jobs: Jobs(), groups: groups, chatGroups: ["g-chats"])
        XCTAssertEqual(home.sections.map(\.id), ["g-chats", "g-shop", "g-cal"])
        XCTAssertEqual(home.sections.last?.title, "shkolo-calendar")
        XCTAssertTrue(home.sections.last?.topics.isEmpty ?? false)
        let ended = HistoryEntry(wire: WireHistoryEntry(
            id: "h1", title: "calendar sync", provider: "claude", project: "shkolo-calendar", state: .exited, updated_ms: 1, topic: nil,
            conversation_key: "c1", muted: false, kept: false, ephemeral: false, deletes_ms: nil, sandbox: nil, declared: nil, shared: nil, avatar: nil))
        let summaries = ProjectSummary.list(tree: home, history: [ended])
        XCTAssertEqual(summaries.map(\.name), [chats, "shop", "shkolo-calendar"])
        XCTAssertEqual(summaries.last?.exited, 1)
        // A search finds it by name with the rest.
        XCTAssertEqual(
            Tree(master: nil, sections: []).withProjects([], jobs: Jobs(), groups: groups, filter: "SHK").sections.map(\.id),
            ["g-cal"])
    }

    /// Both layouts list home's projects in one order: Chats, pinned, by
    /// latest activity counting exited chats, those with none, those only
    /// history knows, those only a project file names. Hiding exited agents
    /// keeps a project whose chats have all exited, as its header alone.
    func testBothLayoutsListEveryProjectInOneOrder() {
        var state = ChatState()
        state.groups = [
            "g-v": ProjectGroup(id: "g-v", name: "vendetta"), "g-shop": ProjectGroup(id: "g-shop", name: "shop"),
            "g-pin": ProjectGroup(id: "g-pin", name: "pinned"), "g-cal": ProjectGroup(id: "g-cal", name: "calendar"),
        ]
        state.topics = [
            "v1": Topic(id: "v1", title: "Old work", state: .exited, group: "g-v", createdMs: 90),
            "v2": Topic(id: "v2", title: "Older", state: .exited, group: "g-v", createdMs: 80),
            "s1": Topic(id: "s1", title: "Cart", state: .idle, group: "g-shop", createdMs: 50),
            "p1": Topic(id: "p1", title: "Pinned one", state: .running, group: "g-pin", createdMs: 10),
        ]
        let listing = Listing(state)
        var pins = Pins()
        pins.toggle(project: "pinned")
        let history = [
            HistoryEntry(wire: WireHistoryEntry(
                id: "h1", title: "notes", provider: "claude", project: "notes", state: .exited, updated_ms: 5, topic: nil,
                conversation_key: "c1", muted: false, kept: false, ephemeral: false, deletes_ms: nil, sandbox: nil, declared: nil, shared: nil, avatar: nil))
        ]
        let home = listing.home(pins: pins, sandboxes: [sandboxProject("garden")], jobs: Jobs(), history: history)
        let order = [chats, "pinned", "vendetta", "shop", "garden", "calendar", "notes"]
        XCTAssertEqual(home.sections.map(\.title), order)
        XCTAssertEqual(ProjectSummary.list(tree: home, history: history).map(\.name), order)

        // The tree layout, exited agents hidden: vendetta stays, in its place, with no rows.
        func shown(_ query: String = "", exited: Bool = false) -> Tree {
            pins.arrange(listing.tree(filter: query, exited: exited))
                .withProjects([sandboxProject("garden")], jobs: Jobs(), groups: listing.groups, filter: query, chatGroups: listing.chatGroups)
                .inHomeOrder(home, query: query)
        }
        let tree = shown()
        XCTAssertEqual(tree.sections.map(\.title), order)
        XCTAssertEqual(tree.sections.first { $0.title == "vendetta" }?.rows, [])
        XCTAssertEqual(tree.sections.first { $0.title == "garden" }?.status, .running)
        XCTAssertEqual(shown(exited: true).sections.first { $0.title == "vendetta" }?.topics.map(\.id), ["v1", "v2"])
        // A search keeps the order: a chat's title or a project's name finds it.
        XCTAssertEqual(shown("o", exited: true).sections.map(\.title), ["pinned", "vendetta", "shop", "notes"])
        XCTAssertEqual(shown("ve").sections.map(\.title), ["vendetta"])
    }

    func testProjectsAreRereadAsAProjectJobStartsAndEnds() {
        XCTAssertEqual(Jobs([job("j1", .running)]).changedProjects(since: Jobs()), [nil])
        XCTAssertEqual(Jobs([job("j1", .done)]).changedProjects(since: Jobs([job("j1", .running)])), [nil])
        XCTAssertEqual(Jobs([job("j1", .done)]).changedProjects(since: Jobs([job("j1", .done)])), [])
        XCTAssertEqual(Jobs([job("j2", .done, person: "ana")]).changedProjects(since: Jobs()), ["ana"])
        XCTAssertEqual(Jobs([job("j3", .done, "ana", kind: .peopleAdd)]).changedProjects(since: Jobs()), [])
    }
}
