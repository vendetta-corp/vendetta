import XCTest

@testable import VendettaKit

final class ProjectSummaryTests: XCTestCase {
    let groups = [
        "g1": ProjectGroup(id: "g1", name: "vendetta"), "g2": ProjectGroup(id: "g2", name: "shop"),
        "g3": ProjectGroup(id: "g3", name: "legacy"),
    ]
    let topics: [String: Topic] = [
        "m": Topic(id: "m", title: "Master", state: .idle, group: "g1", master: true),
        "a": Topic(id: "a", title: "Runs", state: .running, group: "g1", createdMs: 50),
        "b": Topic(id: "b", title: "Runs too", state: .running, group: "g1"),
        "c": Topic(id: "c", title: "Asks", state: .question, group: "g1"),
        "d": Topic(id: "d", title: "Done", state: .exited, group: "g1"),
        "e": Topic(id: "e", title: "Waits", state: .approval, group: "g2", createdMs: 90),
        "f": Topic(id: "f", title: "Ready", state: .idle, group: "g2"),
        "g": Topic(id: "g", title: "Old", state: .exited, group: "g3", createdMs: 10),
    ]

    func entry(_ id: String, project: String, state: WireTopicState, topic: String? = nil, ms: Int64 = 0) -> HistoryEntry {
        HistoryEntry(
            wire: WireHistoryEntry(
                id: id, title: id, provider: "claude", project: project, state: state, updated_ms: ms, topic: topic,
                conversation_key: "conv-\(id)", muted: false, kept: false, ephemeral: false, deletes_ms: nil, sandbox: nil, declared: nil, shared: nil, avatar: nil))
    }

    func tree() -> Tree {
        Tree(topics: topics, groups: groups, activity: { $0.createdMs }, filter: "", exited: true, starting: [], project: nil)
    }

    /// Each project counts its agents by state, what needs the owner first,
    /// only the states it has, then its exited chats and conversations, each
    /// once: an exited chat history also lists counts as one.
    func testProjectsCountTheirAgentsByState() {
        let history = [
            entry("h1", project: "vendetta", state: .exited, topic: "d"),
            entry("h2", project: "vendetta", state: .exited),
            entry("h3", project: "vendetta", state: .running, topic: "a"),
        ]
        let list = ProjectSummary.list(tree: tree(), history: history)
        let mux = try! XCTUnwrap(list.first { $0.name == "vendetta" })
        XCTAssertEqual(mux.counts, [.init(state: .question, count: 1), .init(state: .running, count: 2)])
        XCTAssertEqual(mux.exited, 2)
        XCTAssertEqual(mux.live, 3)
        XCTAssertEqual(mux.attention, .question)
        XCTAssertEqual(mux.spoken, "1 question waiting, 2 running, 2 exited")
        XCTAssertFalse(mux.chats.contains("m"), "the Master heads no project")
        let shop = try! XCTUnwrap(list.first { $0.name == "shop" })
        XCTAssertEqual(shop.counts, [.init(state: .approval, count: 1), .init(state: .idle, count: 1)])
        XCTAssertEqual(shop.attention, .approval)
        XCTAssertEqual(shop.exited, 0)
    }

    /// A project with only exited conversations lists with no live counts.
    func testAProjectOfOnlyExitedConversationsLists() {
        let list = ProjectSummary.list(tree: tree(), history: [])
        let legacy = try! XCTUnwrap(list.first { $0.name == "legacy" })
        XCTAssertEqual(legacy.counts, [])
        XCTAssertEqual(legacy.exited, 1)
        XCTAssertNil(legacy.attention)
        XCTAssertEqual(legacy.spoken, "1 exited")
    }

    /// The tree's order, then projects history alone knows, newest first.
    func testProjectsKeepTheTreesOrderThenHistorys() {
        let history = [
            entry("h1", project: "xdealer", state: .exited, ms: 10),
            entry("h2", project: "notes", state: .exited, ms: 20),
            entry("h3", project: "notes", state: .exited, ms: 5),
        ]
        let names = ProjectSummary.list(tree: tree(), history: history).map(\.name)
        XCTAssertEqual(names, tree().sections.map(\.title) + ["notes", "xdealer"])
        XCTAssertEqual(ProjectSummary.list(tree: tree(), history: history).last?.exited, 1)
        XCTAssertEqual(ProjectSummary.list(tree: tree(), history: history).first { $0.name == "notes" }?.exited, 2)
    }

    /// Search finds projects by name, whatever the case.
    func testSearchFiltersProjectsByName() {
        let history = [entry("h1", project: "Shopfront", state: .exited)]
        XCTAssertEqual(ProjectSummary.list(tree: tree(), history: history, query: " SHOP ").map(\.name), ["shop", "Shopfront"])
        XCTAssertEqual(ProjectSummary.list(tree: tree(), history: history, query: "nothing"), [])
    }

    /// Inside a project, search finds agents by name, never by the project's:
    /// a matching manager keeps its team, otherwise its matching members show
    /// beneath it.
    func testAProjectsSearchFindsAgentsByName() {
        let lead = Topic(id: "l", title: "Release lead", state: .idle, group: "g1", manager: true)
        let fix = Topic(id: "x", title: "Fix flaky tests", state: .running, group: "g1", managers: ["l"])
        let deploy = Topic(id: "y", title: "Deploy", state: .approval, group: "g1", managers: ["l"])
        let solo = Topic(id: "s", title: "Docs", state: .idle, group: "g1")
        let section = TreeSection(id: "g1", title: "vendetta", rows: [TreeRow(topic: lead, members: [fix, deploy]), TreeRow(topic: solo)])
        XCTAssertEqual(section.matching(""), section)
        XCTAssertEqual(section.matching("lead").rows, [TreeRow(topic: lead, members: [fix, deploy])])
        XCTAssertEqual(section.matching(" DEPLOY ").rows, [TreeRow(topic: lead, members: [deploy])])
        XCTAssertEqual(section.matching("docs").rows.map(\.id), ["s"])
        XCTAssertEqual(section.matching("vendetta").rows, [])
        XCTAssertTrue(TreeSection.matches("Docs pass", "pass"))
    }

    /// The projects view counts what entering a project shows: a member that
    /// runs here under a manager elsewhere counts here, and with its manager.
    func testAMemberCountsWhereItRunsAndWithItsManager() {
        var topics = topics
        topics["lead"] = Topic(id: "lead", title: "Lead", state: .idle, group: "g1", manager: true)
        topics["e"]?.managers = ["lead"]
        let tree = Tree(topics: topics, groups: groups, activity: { $0.createdMs }, filter: "", exited: true, starting: [], project: nil)
        func shown(_ project: String) -> [Topic] {
            Tree(topics: topics, groups: groups, activity: { $0.createdMs }, filter: "", exited: true, starting: [], project: project)
                .sections.first { $0.title == project }?.topics ?? []
        }
        let byTree = ProjectSummary.list(tree: tree, history: [])
        XCTAssertEqual(byTree.first { $0.name == "shop" }?.attention, .approval, "the member heads its own project too")
        let entered = ProjectSummary.list(tree: tree, history: [], topics: shown)
        XCTAssertEqual(entered.first { $0.name == "shop" }?.attention, .approval)
        XCTAssertEqual(entered.first { $0.name == "vendetta" }?.attention, .approval)
    }

    /// A project only its vendetta.toml names comes last, once.
    func testProjectsOnlyAFileNamesComeLast() {
        let files = ProjectFiles(json: ["files": [
            ["folder": "/src/blog", "project": "blog", "state": "untrusted", "trusted": false],
            ["folder": "/src/blog/docs", "project": "blog", "state": "untrusted", "trusted": false],
            ["folder": "/src/shop", "project": "shop", "state": "trusted", "trusted": true],
        ]])
        let list = ProjectSummary.list(tree: tree(), history: [], files: files)
        XCTAssertEqual(list.map(\.name), ProjectSummary.list(tree: tree(), history: []).map(\.name) + ["blog"])
        XCTAssertEqual(list.last?.counts, [])
        XCTAssertEqual(ProjectSummary.list(tree: tree(), history: [], query: "blo", files: files).map(\.name), ["blog"])
    }
}

final class UnreadTotalTests: XCTestCase {
    /// Totals over several chats leave muted ones out, as the server's badge does.
    func testTotalsCountOnlyChatsThatAreNotMuted() {
        XCTAssertEqual(UnreadTotal.of([]), 0)
        XCTAssertEqual(UnreadTotal.of([(3, false), (120, true), (2, false)]), 5)
        XCTAssertEqual(UnreadTotal.of([(120, true), (4, true)]), 0)
    }
}
