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

    /// Home's projects as the server lists them, history's and a file's alone among them.
    let list = KitChatList.written(master: "m", [
        ("g1", "vendetta", ["a", "b", "c", "d"]), ("g2", "shop", ["e", "f"]), ("g3", "legacy", ["g"]),
        ("project:notes", "notes", []), ("project:Shopfront", "Shopfront", []), ("project:blog", "blog", []),
    ])

    func tree(_ list: KitChatList? = nil, topics: [String: Topic]? = nil, once: Bool = false, dropEmpty: Bool = false) -> Tree {
        Tree(
            list: list ?? self.list, topics: topics ?? self.topics, groups: groups, filter: "", exited: true, starting: [], project: nil,
            once: once, dropEmpty: dropEmpty)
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
        let list = ProjectSummary.list(tree: tree(), history: history, held: held(tree()))
        let mux = try! XCTUnwrap(list.first { $0.name == "vendetta" })
        XCTAssertEqual(mux.counts, [.init(state: .question, count: 1), .init(state: .running, count: 2)])
        XCTAssertEqual(mux.exited, 2)
        XCTAssertEqual(mux.live, 3)
        XCTAssertEqual(mux.attention, .question)
        XCTAssertEqual(mux.spoken, "1 question waiting, 2 working, 2 ended")
        XCTAssertFalse(mux.chats.contains("m"), "the Master heads no project")
        let shop = try! XCTUnwrap(list.first { $0.name == "shop" })
        XCTAssertEqual(shop.counts, [.init(state: .approval, count: 1), .init(state: .idle, count: 1)])
        XCTAssertEqual(shop.attention, .approval)
        XCTAssertEqual(shop.exited, 0)
    }

    func testWaitingCountsWhatWaitsOnTheOwnerAndOneOutOfUsage() {
        let summary = ProjectSummary(
            name: "shop", counts: [.init(state: .question, count: 1), .init(state: .running, count: 2), .init(state: .limited, count: 1), .init(state: .idle, count: 3)],
            exited: 0, chats: [])
        XCTAssertEqual(summary.waiting.counts, [.init(state: .question, count: 1), .init(state: .limited, count: 1)])
        XCTAssertEqual(summary.working, 2)
    }

    /// A conversation with no chat here says where it ran, and whose shared project that was.
    @MainActor func testAnEntrysPlaceNamesWhoSharesItsProject() {
        var own = entry("h1", project: "groceries", state: .exited)
        XCTAssertEqual(own.place.map(\.text), ["groceries"])
        own.shared = WireSharedFrom(by: "Ana", state: .linked)
        XCTAssertEqual(own.place.map(\.text), ["groceries · Ana"])
    }

    /// Replays fixtures/kit/chat_row.json's rows through `RowLook`, as the web does.
    func testRowLooksAreTheKits() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/chat_row.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        let rows = fixture["rows"].array ?? []
        var all: [RowLook.Facts] = []
        for row in rows {
            let f = row["facts"], busy = f["busy"]
            var facts = RowLook.Facts(state: f["state"].string.flatMap(AgentState.init(rawValue:)) ?? .unknown)
            facts.away = f["away"].bool ?? false
            facts.sandboxDown = f["sandbox_down"].bool ?? false
            facts.unlinked = f["unlinked"].bool ?? false
            facts.muted = f["muted"].bool ?? false
            facts.kept = f["kept"].bool ?? false
            facts.unread = f["unread"].int ?? 0
            facts.starting = f["starting"].bool ?? false
            facts.teamWorks = f["team_works"].bool ?? false
            facts.failed = f["failed"].string
            let deletion = f["deletion"]
            if let state = deletion["state"].string {
                facts.deletion = KitDeletionNote(
                    state: state, text: deletion["text"].string ?? "", button: deletion["button"].string, instead: deletion["instead"].bool ?? false)
            }
            facts.deleting = busy["deleting"].bool ?? false
            facts.stopping = busy["stopping"].bool ?? false
            facts.forceStopping = busy["force_stopping"].bool ?? false
            facts.restarting = busy["restarting"].bool ?? false
            facts.interrupting = busy["interrupting"].bool ?? false
            facts.renaming = busy["renaming"].bool ?? false
            facts.muting = busy["muting"].bool ?? false
            facts.keeping = busy["keeping"].bool ?? false
            facts.teamUpdating = busy["team_updating"].bool ?? false
            facts.header = f["header"].bool ?? false
            all.append(facts)
        }
        // All of them in one crossing, as the model asks.
        for (row, look) in zip(rows, RowLook.looks(all)) {
            let want = row["look"], name = row["name"].string ?? ""
            XCTAssertEqual(look.state.rawValue, want["state"].string, name)
            XCTAssertEqual(look.team, want["team"].bool, name)
            XCTAssertEqual(look.dimmed, want["dimmed"].bool, name)
            XCTAssertEqual(look.unread, want["unread"].bool, name)
            XCTAssertEqual(look.count, want["count"].string, name)
            XCTAssertEqual(look.spoken, want["spoken"].string, name)
            let mark: RowLook.Mark? =
                switch want["mark"]["kind"].string {
                case "start": .start
                case "failed": .failed(want["mark"]["label"].string ?? "")
                case "busy": .busy(want["mark"]["label"].string ?? "")
                case "deletes": .deletes(want["mark"]["label"].string ?? "")
                default: nil
                }
            XCTAssertEqual(look.mark, mark, name)
        }
    }

    /// A history entry's and a chat header's marks are worded as a chat row's, by the kit.
    func testMarksApartFromARowAreTheKits() {
        XCTAssertEqual(RowLook.words.deleting, "Deleting")
        XCTAssertEqual(RowLook.words.stopping, "Stopping")
        XCTAssertEqual(RowLook.words.forceStopping, "Force stopping")
        XCTAssertEqual(RowLook.words.restarting, "Restarting")
        XCTAssertEqual(RowLook.words.interrupting, "Interrupting")
        XCTAssertEqual(RowLook.words.renaming, "Renaming")
        XCTAssertEqual(RowLook.words.muting(muted: false), "Muting")
        XCTAssertEqual(RowLook.words.muting(muted: true), "Unmuting")
        XCTAssertEqual(RowLook.words.keeping(kept: false), "Keeping")
        XCTAssertEqual(RowLook.words.keeping(kept: true), "No longer keeping")
    }

    /// A conversation counts as exited only where no chat the app holds shows it,
    /// listed or not, as on the web: the Master's ended one counts nowhere.
    func testAConversationOfAHeldChatCountsNowhere() {
        let history = [entry("h1", project: "vendetta", state: .exited, topic: "m")]
        let tree = tree()
        let vendetta = ProjectSummary.list(tree: tree, history: history, held: held(tree)).first { $0.name == "vendetta" }
        XCTAssertEqual(vendetta?.exited, 1)
        let unheld = ProjectSummary.list(tree: tree, history: history, held: held(tree).filter { $0 != "m" }).first { $0.name == "vendetta" }
        XCTAssertEqual(unheld?.exited, 2)
    }

    /// Every chat a tree holds, the Master's too.
    private func held(_ tree: Tree) -> [String] {
        (tree.master.map { [$0.id] } ?? []) + tree.sections.flatMap { $0.topics.map(\.id) }
    }

    /// A project with only exited conversations lists with no live counts.
    func testAProjectOfOnlyExitedConversationsLists() {
        let list = ProjectSummary.list(tree: tree(), history: [], held: held(tree()))
        let legacy = try! XCTUnwrap(list.first { $0.name == "legacy" })
        XCTAssertEqual(legacy.counts, [])
        XCTAssertEqual(legacy.exited, 1)
        XCTAssertNil(legacy.attention)
        XCTAssertEqual(legacy.spoken, "1 ended")
    }

    /// The projects are the tree's, the server's, in its order: one only
    /// history or a file knows counts its exited conversations.
    func testProjectsAreTheTreesInItsOrder() {
        let history = [entry("h2", project: "notes", state: .exited, ms: 20), entry("h3", project: "notes", state: .exited, ms: 5)]
        let names = ProjectSummary.list(tree: tree(), history: history, held: held(tree())).map(\.name)
        XCTAssertEqual(names, ["vendetta", "shop", "legacy", "notes", "Shopfront", "blog"])
        XCTAssertEqual(ProjectSummary.list(tree: tree(), history: history, held: held(tree())).first { $0.name == "notes" }?.exited, 2)
        XCTAssertEqual(ProjectSummary.list(tree: tree(), history: history, held: held(tree())).last?.counts, [])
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
        // One the project's file declares is found by its id there too.
        var api = Topic(id: "a", title: "Invoice API", state: .idle, group: "g1")
        api.declared = WireDeclared(folder: "~/billing", worker: nil, id: "backend", paused: false, idle_stopped: false, failed: nil)
        let declared = TreeSection(id: "g1", title: "billing", rows: [TreeRow(topic: api), TreeRow(topic: solo)])
        XCTAssertEqual(declared.matching("backend").rows.map(\.id), ["a"])
        XCTAssertEqual(declared.matching("invoice").rows.map(\.id), ["a"])
        XCTAssertTrue(TreeSection.matches("Docs pass", "pass"))
    }

    /// A member that runs in shop under a manager in vendetta: the list shows it once,
    /// beneath its manager, and the projects count it there alone.
    func testAMemberBeneathAManagerElsewhereShowsAndCountsOnce() {
        var topics = topics
        topics["lead"] = Topic(id: "lead", title: "Lead", state: .idle, group: "g1", manager: true)
        topics["e"]?.managers = ["lead"]
        topics["e"]?.manager = true
        topics["s"] = Topic(id: "s", title: "Sub", state: .running, group: "g2", managers: ["e"])
        // e manages s in shop; the server lists e beneath lead and at the top of shop, with s beneath each.
        let list = KitChatList.written(
            master: "m", [("g1", "vendetta", ["lead", " e", "  s", "a"]), ("g2", "shop", ["e", " s", "f"]), ("g3", "legacy", ["g"])],
            away: ["e": "lead"], elsewhere: ["e"])
        let full = tree(list, topics: topics)
        XCTAssertEqual(full.sections.first { $0.title == "shop" }?.rows.map(\.id), ["e", "f"], "the server's tree has it twice")
        let once = tree(list, topics: topics, once: true)
        XCTAssertEqual(once.sections.map(\.title), ["vendetta", "shop", "legacy"])
        XCTAssertEqual(once.sections[0].rows.map(\.id), ["lead", "a"])
        XCTAssertEqual(once.sections[0].topics.map(\.id), ["lead", "e", "s", "a"])
        XCTAssertEqual(once.sections[1].rows.map(\.id), ["f"], "its row, with its team, leaves shop's top level")
        XCTAssertEqual(once.sections[2], full.sections[2])
        let summaries = ProjectSummary.list(tree: once, history: [], held: held(once))
        XCTAssertEqual(summaries.first { $0.name == "vendetta" }?.attention, .approval, "counted with its manager")
        XCTAssertNotEqual(summaries.first { $0.name == "shop" }?.attention, .approval, "and not in shop too")
        XCTAssertEqual(summaries.first { $0.name == "shop" }?.chats, ["f"])
        // A section it empties stays listed, but goes while searching.
        let alone = KitChatList.written(master: "m", [("g1", "vendetta", ["lead", " e"]), ("g2", "shop", ["e"])], away: ["e": "lead"], elsewhere: ["e"])
        let emptied = tree(alone, topics: topics, once: true)
        XCTAssertEqual(emptied.sections.map(\.title), ["vendetta", "shop"])
        XCTAssertEqual(emptied.sections[1].rows, [])
        XCTAssertEqual(tree(alone, topics: topics, once: true, dropEmpty: true).sections.map(\.title), ["vendetta"])
    }
}
