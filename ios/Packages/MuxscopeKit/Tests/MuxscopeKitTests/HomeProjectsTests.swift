import XCTest

@testable import MuxscopeKit

/// A container project with no agents is on home the moment it is listed.
final class HomeProjectsTests: XCTestCase {
    func container(_ name: String, _ state: WireContainerState = .running) -> WireContainerProject {
        WireContainerProject(
            name: name, state: state, repo: "/home/nora/projects/\(name)", origin: .new, image_current: true, memory: "4g",
            agents: 0, unfetched: nil, shares: nil, error: nil)
    }

    func job(_ id: String, _ state: WireJobState, _ target: String = "soup", kind: WireJobKind = .projectCreate, instance: String? = nil) -> WireJob {
        WireJob(id: id, kind: kind, instance: instance, target: target, step: nil, steps: ["config", "ready"], labels: nil, step_label: nil, state: state, error: nil, started_ms: 1, ended_ms: nil,
            title: nil, pairing: nil)
    }

    func testEveryContainerProjectIsListedWithItsMachineAfterThoseWithAgents() {
        let jobs = Jobs([job("j1", .running, "soup"), job("j2", .failed, "stew")])
        let home = Tree(master: nil, sections: [TreeSection(id: "g-shop", title: "shop", rows: [])]).withProjects(
            [container("shop"), container("garden", .stopped), container("soup", .absent), container("stew", .absent)],
            jobs: jobs, groups: [:])
        XCTAssertEqual(home.sections.map(\.title), ["shop", "garden", "soup", "stew"])
        XCTAssertEqual(home.sections.map(\.status), [.running, .stopped, .building, .failed])
        XCTAssertTrue(home.sections.allSatisfy { $0.topics.isEmpty })
    }

    /// Once the create job says done, home says running even while the list,
    /// read before the machine linked, still says absent.
    func testAProjectWhoseCreateIsDoneReadsRunningNotBuilding() {
        let absent = container("soup", .absent)
        XCTAssertEqual(ProjectStatus(project: absent, jobs: Jobs([job("j1", .done, "soup")])), .running)
        XCTAssertEqual(ProjectStatus(project: absent, jobs: Jobs([job("j1", .running, "soup")])), .building)
        XCTAssertEqual(ProjectStatus(project: absent, jobs: Jobs([job("j1", .failed, "soup")])), .failed)
        // No create running, as after a restart cut one off: never finished, not building for good.
        XCTAssertEqual(ProjectStatus(project: absent, jobs: Jobs()), .failed)
        // Listed states win once the list has them.
        XCTAssertEqual(ProjectStatus(project: container("soup", .stopped), jobs: Jobs([job("j1", .done, "soup")])), .stopped)
    }

    /// A container project with agents keeps its machine's label, its group's live state first.
    func testAProjectWithAgentsKeepsItsMachinesLabel() {
        let groups = ["g-shop": ProjectGroup(id: "g-shop", name: "shop", machine: WireAgentMachine(name: "shop", state: .stopped))]
        let home = Tree(master: nil, sections: [TreeSection(id: "g-shop", title: "shop", rows: []), TreeSection(id: "g-dot", title: "dot", rows: [])])
            .withProjects([container("shop")], jobs: Jobs(), groups: groups)
        XCTAssertEqual(home.sections.map(\.status), [.stopped, nil])
    }

    /// A person's Master runs in a container project of its own; the Master's
    /// row stands for it, so it is no project on home or the projects view.
    func testTheMastersContainerProjectIsNoProject() {
        let home = Tree(master: nil, sections: []).withProjects(
            [container("master"), container("pinebox")], jobs: Jobs(), groups: [:], masterProject: "master")
        XCTAssertEqual(home.sections.map(\.title), ["pinebox"])
        // Its past conversations are the Master's too.
        let ended = HistoryEntry(wire: WireHistoryEntry(
            id: "h1", title: "Master", provider: "claude", project: "master", state: .exited, updated_ms: 1, topic: nil,
            conversation_key: "c1", kept: false, ephemeral: false, deletes_ms: nil, machine: nil, declared: nil, shared: nil))
        XCTAssertEqual(ProjectSummary.list(tree: home, history: [ended], masterProject: "master").map(\.name), ["pinebox"])
        XCTAssertEqual(ProjectSummary.list(tree: home, history: [ended]).map(\.name), ["pinebox", "master"])
        // A project another person shares under the same name is still theirs to show.
        let groups = ["g-ana-master": ProjectGroup(id: "g-ana-master", name: "master", sharedBy: "Ana")]
        XCTAssertEqual(
            Tree(master: nil, sections: []).withProjects([], jobs: Jobs(), groups: groups, received: ["g-ana-master"], masterProject: "master")
                .sections.map(\.id),
            ["g-ana-master"])
    }

    func testASharedProjectWithoutChatsIsListedAndASearchFilters() {
        let groups = ["g-ana-recipes": ProjectGroup(id: "g-ana-recipes", name: "recipes", sharedBy: "Ana")]
        let tree = Tree(master: nil, sections: [])
        XCTAssertEqual(tree.withProjects([], jobs: Jobs(), groups: groups, received: ["g-ana-recipes"]).sections.map(\.id), ["g-ana-recipes"])
        // Once the share ends, its group left behind is not listed.
        XCTAssertEqual(tree.withProjects([], jobs: Jobs(), groups: groups).sections, [])
        XCTAssertEqual(tree.withProjects([container("garden")], jobs: Jobs(), groups: groups, filter: "GAR").sections.map(\.title), ["garden"])
    }

    func testProjectsAreRereadAsAProjectJobStartsAndEnds() {
        XCTAssertEqual(Jobs([job("j1", .running)]).changedProjects(since: Jobs()), [nil])
        XCTAssertEqual(Jobs([job("j1", .done)]).changedProjects(since: Jobs([job("j1", .running)])), [nil])
        XCTAssertEqual(Jobs([job("j1", .done)]).changedProjects(since: Jobs([job("j1", .done)])), [])
        XCTAssertEqual(Jobs([job("j2", .done, instance: "ana")]).changedProjects(since: Jobs()), ["ana"])
        XCTAssertEqual(Jobs([job("j3", .done, "ana", kind: .instanceAdd)]).changedProjects(since: Jobs()), [])
    }
}
