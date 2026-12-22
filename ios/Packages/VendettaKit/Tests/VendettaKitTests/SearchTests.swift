import Foundation
import XCTest

@testable import VendettaKit

/// A large state: `chats` chats in 20 projects, each with `messages` messages
/// of owner prompts, Markdown replies, and running turns' responses, in
/// English with typographic punctuation; one message in `accented` also has
/// accented words.
func largeState(chats: Int = 200, messages: Int = 500, accented: Int = 50) -> ChatState {
    let words = [
        "deploy", "cache", "tests", "release", "notes", "checkout", "anchor", "build", "pipeline", "schema",
        "migration", "the", "and", "with", "fixes", "panel", "server", "client", "socket", "worker", "queue",
        "review", "branch", "merge", "commit", "Swift", "Rust", "React", "layout", "—", "→", "it's", "“done”", "🚀",
    ]
    var seed: UInt64 = 42
    func next() -> Int {
        seed = seed &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
        return Int(seed >> 33)
    }
    func sentence(_ count: Int, accents: Bool = false) -> String {
        let text = (0..<count).map { _ in words[next() % words.count] }.joined(separator: " ")
        return accents ? text + " café résumé naïve" : text
    }
    var topics: [JSON] = []
    var held: [Message] = []
    var ts: Int64 = 1
    for c in 0..<chats {
        let id = "t\(c)"
        topics.append(topic(id, "Agent \(c) \(sentence(3))", "idle", group: "g\(c % 20)"))
        var list: [Message] = []
        list.reserveCapacity(messages)
        for m in 0..<messages {
            ts += 1
            let accents = next() % accented == 0
            switch m % 3 {
            case 0:
                list.append(Message(id: "\(id)-\(m)", topic: id, from: .owner, ts: ts, text: sentence(14, accents: accents)))
            case 1:
                list.append(
                    Message(
                        id: "\(id)-\(m)", topic: id, from: .agent, ts: ts,
                        text: "## Done\n\n**\(sentence(4))** \(sentence(120, accents: accents))", format: .markdown))
            default:
                var message = Message(id: "\(id)-\(m)", topic: id, from: .agent, ts: ts, text: sentence(10), format: .progress)
                message.responses = [sentence(60), sentence(60, accents: accents), sentence(60)]
                list.append(message)
            }
        }
        held += list
    }
    var state = engineState(topics: topics, groups: (0..<20).map { ["id": .string("g\($0)"), "name": .string("project-\($0)")] })
    state.list = .spread(chats: chats)
    state.upsert(contentsOf: held)
    return state
}

/// A state whose engine holds these chats, as a snapshot brings them.
func engineState(topics: [JSON], groups: [JSON] = []) -> ChatState {
    var state = ChatState()
    state.apply([
        "type": "snapshot", "epoch": "e1", "seq": 1, "device": "d1", "features": ["personal_hub": false],
        "groups": .array(groups), "topics": .array(topics), "messages": [], "root_read": "0", "queues": [],
    ])
    return state
}

/// The search before the byte matcher, as the reference it must agree with.
func referenceSearch(_ state: ChatState, _ query: String, limit: Int = 50) -> [SearchHit] {
    let query = query.trimmingCharacters(in: .whitespaces)
    guard query.count >= 2 else { return [] }
    var hits: [SearchHit] = []
    for (key, list) in state.messages {
        if key != ChatState.rootKey && state.topics[key] == nil { continue }
        for message in list
        where ([message.text, message.transcript ?? ""] + (message.responses ?? [])).joined(separator: "\n").range(
            of: query, options: [.caseInsensitive, .diacriticInsensitive]) != nil
        {
            hits.append(SearchHit(topic: key.isEmpty ? nil : key, message: message, snippet: ""))
        }
    }
    hits.sort { $0.message.ts > $1.message.ts }
    return Array(hits.prefix(limit))
}

final class SearchTests: XCTestCase {
    func testASearchStartsOnTitles() {
        XCTAssertEqual(SearchScope.initial, .titles)
        XCTAssertEqual(SearchScope.allCases.first, .titles)
        XCTAssertTrue(SearchScope.titles.findsTitles)
        XCTAssertFalse(SearchScope.titles.findsMessages)
        XCTAssertFalse(SearchScope.messages.findsTitles)
        XCTAssertTrue(SearchScope.messages.findsMessages)
        XCTAssertTrue(SearchScope.all.findsTitles && SearchScope.all.findsMessages)
    }

    func testMessagesAreSearchedOnlyWhenPicked() async {
        let state = largeState(chats: 4, messages: 30)
        XCTAssertFalse(state.search("deploy").isEmpty)
        // Titles alone never wait or scan, however long the pause would be.
        let clock = ContinuousClock()
        let start = clock.now
        let titles = await state.messageSearch.results("deploy", scope: .titles, delay: .seconds(60))
        XCTAssertEqual(titles, MessageResults())
        XCTAssertLessThan(clock.now - start, .seconds(1))
        for scope in [SearchScope.messages, .all] {
            let found = await state.messageSearch.results("deploy", scope: scope, delay: .zero)
            XCTAssertEqual(found?.query, "deploy")
            XCTAssertEqual(found?.hits, state.search("deploy"))
        }
        // Too short to search: nothing, at once.
        let short = await state.messageSearch.results("d", scope: .messages, delay: .seconds(60))
        XCTAssertEqual(short, MessageResults())
    }

    func testANewerQueryCancelsTheWaitingScan() async {
        let state = largeState(chats: 4, messages: 30)
        let scan = Task { await state.messageSearch.results("deploy", scope: .messages, delay: .seconds(60)) }
        scan.cancel()
        let result = await scan.value
        XCTAssertNil(result)
    }

    func testTheKitsMatcherAgreesWithFoundation() {
        let texts = [
            "Fix the CHECKOUT flow", "checkout", "check out", "Café au lait", "cafe\u{301} au lait", "CAFE\u{301}S",
            "naïve résumé", "Straße", "STRASSE", "ﬁle ﬂow", "file flow", "Kelvin \u{212A}elvin", "İstanbul",
            "fix—now", "“fix” it…", "fix\u{301}", "fix\u{20E3}", "1\u{FE0F}\u{20E3} one", "soft\u{AD}ware", "software",
            "zero\u{200B}width", "a`b", "a^b", "emoji 🚀 fix", "日本語 fix", "", "f", "FIX", "xfixx",
        ]
        let queries = ["fix", "FiX", "checkout", "cafe", "café", "cafes", "strasse", "ss", "file", "fi", "kelvin",
            "istanbul", "software", "zerowidth", "ab", "a`b", "a^b", "1 one", "日本", "résumé", "resume", "naive"]
        for query in queries {
            for text in texts {
                let expected = text.range(of: query, options: [.caseInsensitive, .diacriticInsensitive]) != nil
                XCTAssertEqual(foldMatches(query: query, text: text), expected, "\(query) in \(text)")
            }
        }
    }

    func testSearchFindsWhatTheReferenceFinds() {
        let state = largeState(chats: 30, messages: 60, accented: 3)
        for query in ["checkout", "CAFE", "café", "resume", "schema migration", "zebra-unfound", "the", "ux"] {
            XCTAssertEqual(state.search(query).map(\.id), referenceSearch(state, query).map(\.id), query)
        }
    }

    /// Times title filtering and the message scan on a large state, as the
    /// owner types. Set VENDETTA_BENCHMARK=1 and build with
    /// `-c release -Xswiftc -enable-testing` for numbers that mean something.
    func testBenchmarkHomeSearch() throws {
        guard ProcessInfo.processInfo.environment["VENDETTA_BENCHMARK"] != nil else {
            throw XCTSkip("set VENDETTA_BENCHMARK=1 to time search")
        }
        let state = largeState()
        let accented = largeState(accented: 1)
        let count = state.messages.values.reduce(0) { $0 + $1.count }
        func time(_ label: String, runs: Int = 5, _ body: () -> Void) {
            body()
            let clock = ContinuousClock()
            var best = Duration.seconds(1000)
            for _ in 0..<runs {
                let start = clock.now
                body()
                best = min(best, clock.now - start)
            }
            let ms = Double(best.components.attoseconds) / 1e15 + Double(best.components.seconds) * 1000
            print(String(format: "benchmark %@: %.2f ms", label, ms))
        }
        print("benchmark state: \(state.topics.count) chats, \(count) messages")
        let typed = ["ch", "che", "chec", "check", "checko", "checkou", "checkout"]
        time("titles, each keystroke of 'checkout'") {
            for prefix in typed { _ = state.tree(filter: prefix, exited: true) }
        }
        time("titles, one keystroke") { _ = state.tree(filter: "checkout", exited: true) }
        for (label, query) in [("'checkout'", "checkout"), ("no match", "zebra-unfound"), ("'café'", "café")] {
            time("messages before, \(label)", runs: 3) { _ = referenceSearch(state, query) }
            time("messages after, \(label)") { _ = state.search(query) }
        }
        print("benchmark: every message accented")
        for (label, query) in [("'checkout'", "checkout"), ("no match", "zebra-unfound")] {
            time("messages before, \(label)", runs: 3) { _ = referenceSearch(accented, query) }
            time("messages after, \(label)") { _ = accented.search(query) }
        }
    }
}

/// Muted agents go after the rest: in History's sections and in what a search
/// finds (owner, 2026-12-08), in the kit's order.
final class MutedLastTests: XCTestCase {
    func testMessagesInMutedChatsComeAfterTheRestEachNewestFirst() {
        var state = engineState(topics: [topic("t1", "Lead", "idle", group: "g"), topic("t2", "Member", "idle", group: "g", muted: true)])
        state.upsert(contentsOf: [1, 2].map { Message(id: "a\($0)", topic: "t1", from: .agent, ts: $0, text: "fix \($0)") })
        state.upsert(contentsOf: [3, 4].map { Message(id: "b\($0)", topic: "t2", from: .agent, ts: $0, text: "fix \($0)") })
        XCTAssertEqual(state.search("fix").map(\.id), ["a2", "a1", "b4", "b3"])
        XCTAssertEqual(state.search("fix", limit: 3).map(\.id), ["a2", "a1", "b4"])
    }

    func testHistorySectionsPutTheMutedBelowEachNewestFirst() {
        func entry(_ id: String, exited: Bool, muted: Bool, topic: String? = nil) -> HistoryEntry {
            HistoryEntry(wire: WireHistoryEntry(
                id: id, title: id, provider: "claude", project: "p", state: exited ? .exited : .idle, updated_ms: 1, topic: topic,
                conversation_key: "k-\(id)", muted: muted, kept: false, ephemeral: false, deletes_ms: nil, sandbox: nil,
                declared: nil, shared: nil, avatar: nil))
        }
        let entries = [
            entry("a", exited: false, muted: true), entry("b", exited: false, muted: false), entry("c", exited: true, muted: true),
            entry("d", exited: true, muted: false), entry("e", exited: false, muted: false),
        ]
        let sections = HistoryEntry.sections(entries) { _ in .distantPast }
        XCTAssertEqual(sections.live.map(\.id), ["b", "e"])
        XCTAssertEqual(sections.exited.map(\.id), ["d"])
        XCTAssertEqual(sections.muted.map(\.id), ["a", "c"])
        // By the time its rows show, whatever order the server gave.
        let newest = HistoryEntry.sections(entries) { Date(timeIntervalSince1970: $0.id == "e" || $0.id == "c" ? 2 : 1) }
        XCTAssertEqual(newest.live.map(\.id), ["e", "b"])
        XCTAssertEqual(newest.muted.map(\.id), ["c", "a"])
        let starting = HistoryEntry.sections(entries) { Date(timeIntervalSince1970: $0.id == "e" ? 0 : 1) }
        XCTAssertEqual(starting.live.map(\.id), ["e", "b"], "one without a time is only starting")
        XCTAssertEqual(entries.mutedLast(\.muted).map(\.id), ["b", "d", "e", "a", "c"])
        // A chat muted or unmuted since history was read moves its entry.
        let listed = entry("f", exited: false, muted: false, topic: "t1")
        XCTAssertTrue(listed.following(Topic(id: "t1", title: "f", state: .idle, group: "g", muted: true)).muted)
        XCTAssertFalse(entry("g", exited: false, muted: true, topic: "t2").following(Topic(id: "t2", title: "g", state: .idle, group: "g")).muted)
    }

    func testTheSearchPopupRanksMutedAfterTheUnmutedItOutranks() {
        func choice(_ title: String, activity: Int64, muted: Bool = false) -> SwitcherChoice {
            SwitcherChoice(
                title: title, project: "p", activity: activity, exited: false, muted: muted, isProject: false, visited: nil,
                current: false)
        }
        let choices = [choice("Deploy web", activity: 50, muted: true), choice("Old web", activity: 2), choice("Other", activity: 40)]
        XCTAssertEqual(switcherRank(choices: choices, query: "web", limit: 60), [1, 0])
        XCTAssertEqual(switcherRank(choices: choices, query: "", limit: 60), [2, 1, 0])
    }
}

/// The search's chats and projects, as the web's: by name and when used,
/// the muted after the rest; with nothing typed, the last visited first.
final class SwitcherTests: XCTestCase {
    func listing() -> (Tree, Listing) {
        var state = ChatState()
        state.groups = ["g-web": ProjectGroup(id: "g-web", name: "web"), "g-ops": ProjectGroup(id: "g-ops", name: "ops")]
        state.topics = [
            "t1": Topic(id: "t1", title: "Fix web login", state: .idle, group: "g-web", createdMs: 5),
            "t2": Topic(id: "t2", title: "Deploy web", state: .running, group: "g-ops", createdMs: 9, muted: true),
            "t3": Topic(id: "t3", title: "Old web notes", state: .exited, group: "g-web", createdMs: 1),
        ]
        state.list = .written([("g-ops", "ops", ["t2"]), ("g-web", "web", ["t1", "t3"])], bands: ["t3": .exited])
        let listing = Listing(state)
        return (listing.tree(filter: "", exited: true), listing)
    }

    func testChoicesListEveryChatOnceThenEachProject() {
        let (tree, listing) = listing()
        let choices = Switcher.choices(tree, listing: listing)
        XCTAssertEqual(Set(choices.filter { !$0.isProject }.map(\.title)), ["Fix web login", "Deploy web", "Old web notes"])
        XCTAssertEqual(Set(choices.filter(\.isProject).map(\.title)), ["web", "ops"])
        XCTAssertEqual(choices.first { $0.title == "web" }?.kind, .project(agents: 2))
        XCTAssertEqual(choices.first { $0.title == "Deploy web" }?.muted, true)
        XCTAssertEqual(choices.first { $0.title == "Old web notes" }?.exited, true)
    }

    func testATypedNameRanksTheMutedLastAndNothingTypedTheLastVisitedFirst() {
        let (tree, listing) = listing()
        let choices = Switcher.choices(tree, listing: listing)
        let typed = Switcher.ranked(choices, query: "web", visits: [:], current: nil).map(\.title)
        XCTAssertEqual(typed.last, "Deploy web", "\(typed)")
        XCTAssertLessThan(typed.firstIndex(of: "Fix web login")!, typed.firstIndex(of: "Old web notes")!)
        let visits = ["chat:t3": Int64(20), "chat:t1": 30]
        // The one shown now goes second, so the first is the one before it.
        let empty = Switcher.ranked(choices, query: "", visits: visits, current: "chat:t1").map(\.title)
        XCTAssertEqual(Array(empty.prefix(2)), ["Old web notes", "Fix web login"])
    }

    /// A chat is found by where it runs, in the list and in the search (#381).
    func testAChatIsFoundByWhereItRuns() {
        var state = ChatState()
        state.groups = ["g-web": ProjectGroup(id: "g-web", name: "web")]
        var onVm = Topic(id: "t1", title: "Fix login", state: .idle, group: "g-web", createdMs: 5)
        onVm.worker = WireTopicWorker(id: "8899aabbccddeeff", name: "vm")
        var boxed = Topic(id: "t2", title: "Notes", state: .idle, group: "g-web", createdMs: 4)
        boxed.sandbox = WireAgentSandbox(name: "home", state: .running, host: nil, reason: nil)
        state.topics = ["t1": onVm, "t2": boxed]
        state.list = .written([("g-web", "web", ["t1", "t2"])])
        let listing = Listing(state)
        XCTAssertEqual(onVm.place, "vm")
        XCTAssertEqual(boxed.place, "sandbox home")
        XCTAssertEqual(AgentPlace(worker: "arch", sandbox: "home", host: "lab")?.full, "arch · sandbox home on lab")
        XCTAssertNil(AgentPlace(worker: nil, sandbox: nil))
        XCTAssertEqual(listing.tree(filter: "vm", exited: true).sections.flatMap(\.topics).map(\.id), ["t1"])
        let choices = Switcher.choices(listing.tree(filter: "", exited: true), listing: listing)
        XCTAssertEqual(Switcher.ranked(choices, query: "sandbox home", visits: [:], current: nil).map(\.title), ["Notes"])
    }

    func testVisitsKeepTheNewestAndResumableTakesTheUnmutedFirst() {
        let visits = Switcher.withVisit(["a": 1, "b": 2], "c", at: 3, kept: 2)
        XCTAssertEqual(visits, ["b": 2, "c": 3])
        func entry(_ id: String, muted: Bool, topic: String? = nil) -> HistoryEntry {
            HistoryEntry(wire: WireHistoryEntry(
                id: id, title: "web \(id)", provider: "claude", project: "p", state: .exited, updated_ms: 1, topic: topic,
                conversation_key: "k-\(id)", muted: muted, kept: false, ephemeral: false, deletes_ms: nil, sandbox: nil,
                declared: nil, shared: nil, avatar: nil))
        }
        let history = [entry("a", muted: true), entry("b", muted: false), entry("c", muted: false, topic: "t1")]
        XCTAssertEqual(Switcher.resumable(history, query: "web") { $0 == "t1" }.map(\.id), ["b", "a"])
    }
}
