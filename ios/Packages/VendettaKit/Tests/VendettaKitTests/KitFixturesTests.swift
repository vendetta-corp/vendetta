import Foundation
import XCTest
@testable import VendettaKit

/// Replays fixtures/kit through VendettaKit's own functions, which call the
/// shared Rust kit: the cases are what this kit did before, so both apps and
/// the server agree.
final class KitFixturesTests: XCTestCase {
    func fixture(_ name: String) throws -> JSON {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/\(name).json").standardized
        return try JSON.parse(String(contentsOf: url, encoding: .utf8))
    }

    /// Spans filled in Swift as clocks tick read as the kit words them (fixtures/kit/people.json).
    func testSpansFilledHereReadAsTheKitsWords() throws {
        let people = try fixture("people")
        let now = Date(timeIntervalSince1970: 1_700_000_000)
        let nowMs: Int64 = 1_700_000_000_000
        let times = people["times"].array ?? []
        XCTAssertFalse(times.isEmpty)
        for item in times {
            let delta = Int64(item["delta"].number ?? 0)
            XCTAssertEqual(Spans.ago(nowMs - delta, now: now), item["ago"].string, "\(delta)")
            XCTAssertEqual(Spans.deletesIn(nowMs + delta, now: now), item["deletes"].string, "\(delta)")
        }
        for item in people["stale"].array ?? [] {
            let delta = Int64(item["delta"].number ?? 0)
            XCTAssertEqual(Spans.staleFor(nowMs - delta, now: now), item["text"].string, "\(delta)")
        }
        for item in people["elapsed"].array ?? [] {
            let ms = item["ms"].number ?? 0
            XCTAssertEqual(Spans.elapsed(ms / 1000), item["text"].string, "\(ms)")
        }
        for item in people["sizes"].array ?? [] {
            XCTAssertEqual(wordsFileSize(bytes: UInt64(item["bytes"].number ?? 0)), item["text"].string)
        }
    }

    func testLeavesResponsesWithoutTheirToolCalls() throws {
        let cases = try fixture("tool_calls").array ?? []
        XCTAssertFalse(cases.isEmpty)
        for item in cases {
            let text = item["text"].string ?? ""
            XCTAssertEqual(ToolCalls.without(text), item["without"].string, "for \(text.debugDescription)")
        }
    }

    func testApprovalCardsFoldCommandsAndEditsAndSayEveryArgument() throws {
        let cases = try fixture("approvals")
        let cards = cases["cards"].array ?? []
        XCTAssertFalse(cards.isEmpty)
        for item in cards {
            let wire = try JSONDecoder().decode(WireApproval.self, from: Data(item["approval"].serialized().utf8))
            let always = item["always"] != .null
                ? try JSONDecoder().decode(WireAlwaysAllow.self, from: Data(item["always"].serialized().utf8))
                : nil
            let denyWords = item["deny_words"].bool ?? false
            let card = try XCTUnwrap(Approvals.card(wire, always: always, denyWords: denyWords))
            let expected = item["card"]
            let name = expected["tool"].string ?? ""
            XCTAssertEqual("\(card.kind)", expected["kind"].string, name)
            XCTAssertEqual(card.tool, expected["tool"].string, name)
            XCTAssertEqual(card.title, expected["title"].string, name)
            XCTAssertEqual(card.code, expected["code"].string, name)
            XCTAssertEqual(card.codeFolded, expected["code_folded"].string, name)
            XCTAssertEqual(card.path, expected["path"].string, name)
            XCTAssertEqual(card.diff.map { "\($0.sign)\($0.text)" },
                           (expected["diff"].array ?? []).map { ($0["sign"].string ?? "") + ($0["text"].string ?? "") }, name)
            XCTAssertEqual(Double(card.diffFolded), expected["diff_folded"].number, name)
            XCTAssertEqual(card.args, expected["args"].string, name)
            XCTAssertEqual(card.argsFolded, expected["args_folded"].string, name)
            XCTAssertEqual(card.partial?.note, expected["partial"]["note"].string, name)
            XCTAssertEqual(card.partial?.confirm, expected["partial"]["confirm"].string, name)
            XCTAssertEqual(card.always?.label, expected["always"]["label"].string, name)
            XCTAssertEqual(card.always?.says, expected["always"]["says"].string, name)
            XCTAssertEqual(card.always?.data, expected["always"]["data"].string, name)
            XCTAssertEqual(card.always?.confirm, expected["always"]["confirm"].string, name)
            XCTAssertEqual(card.denyWords, expected["deny_words"].bool, name)
            XCTAssertEqual(card.reason, expected["reason"].string, name)
            XCTAssertEqual(card.agent, expected["agent"].string, name)
            XCTAssertEqual(card.open, expected["open"].bool, name)
            XCTAssertEqual(card.outcome, expected["outcome"].string, name)
            XCTAssertEqual(card.note, expected["note"].string, name)
        }
    }

    func testPreviewsNeverShowToolCallLines() throws {
        let cases = try fixture("tool_previews").array ?? []
        XCTAssertFalse(cases.isEmpty)
        for item in cases {
            let message = try XCTUnwrap(Message(json: item["wire"]))
            XCTAssertEqual(preview(item["wire"]), item["preview"].string, message.id)
        }
    }

    func testParsesToolCallsAndNamesTheirKind() throws {
        let cases = try fixture("tool_kinds")
        guard case .object(let kinds) = cases["kinds"] else { return XCTFail("kinds") }
        XCTAssertFalse(kinds.isEmpty)
        for (name, kind) in kinds {
            XCTAssertEqual("\(ToolCalls.kind(name))", kind.string, name)
        }
        for item in cases["lines"].array ?? [] {
            let parsed = ToolCalls.parse(item["line"].string ?? "")
            XCTAssertEqual(parsed?.name, item["name"].string)
            XCTAssertEqual(parsed?.detail, item["detail"].string)
            XCTAssertEqual(parsed?.described ?? false, item["described"].bool ?? false)
        }
    }

    func testReadsMarkdown() throws {
        func runs(_ json: JSON) -> [TextRun] {
            (json.array ?? []).map {
                TextRun(
                    text: $0["text"].string ?? "", bold: $0["bold"].bool ?? false, italic: $0["italic"].bool ?? false,
                    strike: $0["strike"].bool ?? false, code: $0["code"].bool ?? false, image: $0["image"].bool ?? false,
                    link: $0["link"].string)
            }
        }
        func cells(_ json: JSON) -> [[TextRun]] { (json.array ?? []).map(runs) }
        let callouts: [String: Callout] = [
            "note": .note, "tip": .tip, "important": .important, "warning": .warning, "caution": .caution,
        ]
        func blocks(_ json: JSON) -> [Block] {
            (json.array ?? []).map { block in
                switch block["type"].string {
                case "heading": .heading(level: UInt32(block["level"].int ?? 0), runs: runs(block["runs"]))
                case "paragraph": .paragraph(runs: runs(block["runs"]))
                case "code": .code(language: block["language"].string, text: block["text"].string ?? "")
                case "quote": .quote(callout: block["callout"].string.flatMap { callouts[$0] }, blocks: blocks(block["blocks"]))
                case "list":
                    .list(items: (block["items"].array ?? []).map {
                        BlockItem(marker: $0["marker"].string ?? "", checked: $0["checked"].bool, blocks: blocks($0["blocks"]))
                    }, joined: false)
                case "table": .table(header: cells(block["header"]), rows: (block["rows"].array ?? []).map(cells))
                case "tool": .tool(name: block["name"].string ?? "", detail: block["detail"].string, described: block["described"].bool ?? false)
                default: .rule
                }
            }
        }
        for item in try fixture("markdown").array ?? [] {
            let text = item["text"].string ?? ""
            XCTAssertEqual(Markdown.blocks(text), blocks(item["blocks"]), "for \(text.debugDescription)")
        }
    }

    /// What fixtures/kit/markdown.json has no case of: a cut message, and text without blocks.
    func testReadsMarkdownCutAndInline() {
        func run(
            _ text: String, bold: Bool = false, italic: Bool = false, strike: Bool = false, code: Bool = false,
            image: Bool = false, link: String? = nil
        ) -> TextRun {
            TextRun(text: text, bold: bold, italic: italic, strike: strike, code: code, image: image, link: link)
        }
        XCTAssertEqual(
            Markdown.inline("é [**b**](https://e.x) *i* ~~s~~ `c` ![p](https://e.x/p)"),
            [
                run("é "), run("b", bold: true, link: "https://e.x"), run(" "), run("i", italic: true), run(" "),
                run("s", strike: true), run(" "), run("c", code: true), run(" "),
                run("p", image: true, link: "https://e.x/p"),
            ])
        XCTAssertEqual(Markdown.inline(""), [])
        XCTAssertEqual(Markdown.linked("to a@e.co"), [run("to "), run("a@e.co", link: "mailto:a@e.co")])

        let short = Markdown.rendered("- [x] done\n- [ ] open")
        XCTAssertEqual(
            short.blocks,
            [
                .list(
                    items: [
                        BlockItem(marker: "", checked: true, blocks: [.paragraph(runs: [run("done")])]),
                        BlockItem(marker: "", checked: false, blocks: [.paragraph(runs: [run("open")])]),
                    ], joined: false)
            ])
        XCTAssertNil(short.start)
        XCTAssertNil(short.end)

        let line = String(repeating: "x", count: 100)
        let long = Markdown.rendered(Array(repeating: line, count: 40).joined(separator: "\n\n"))
        XCTAssertEqual(long.blocks, Array(repeating: .paragraph(runs: [run(line)]), count: 40))
        XCTAssertEqual(long.start, 0..<12)
        XCTAssertEqual(long.end, 35..<40)
        let list = Markdown.rendered(Array(repeating: "- \(line)", count: 40).joined(separator: "\n"))
        let joined = list.blocks.map { if case .list(_, let joined) = $0 { joined } else { false } }
        XCTAssertEqual(joined, [false, true, true])
        XCTAssertEqual(list.start, 0..<1)
        XCTAssertEqual(list.end, 2..<3)
    }

    func testFindsWhatFoundationFinds() throws {
        let grid = try fixture("search")
        let texts = (grid["texts"].array ?? []).compactMap(\.string)
        for query in grid["queries"].array ?? [] {
            let needle = query["query"].string ?? ""
            for (text, found) in zip(texts, query["found"].array ?? []) {
                XCTAssertEqual(foldMatches(query: needle, text: text), found.bool, "\(needle) in \(text)")
            }
        }
    }

    func testMentions() throws {
        let cases = try fixture("mentions")
        for item in cases["typing"].array ?? [] {
            let finished = (item["finished"].array ?? []).compactMap(\.string)
            XCTAssertEqual(Mention.typing(in: item["text"].string ?? "", finished: finished), item["term"].string)
        }
        for item in cases["inserted"].array ?? [] {
            let mention = Mention(kind: .agent, id: "x", name: item["name"].string ?? "")
            XCTAssertEqual(mention.inserted(into: item["text"].string ?? ""), item["result"].string)
        }
        for item in cases["references"].array ?? [] {
            let mentions = (item["mentions"].array ?? []).map {
                Mention(kind: Mention.Kind(rawValue: $0["kind"].string ?? "")!, id: $0["id"].string ?? "",
                    name: $0["name"].string ?? "")
            }
            XCTAssertEqual(Mention.references(item["text"].string ?? "", mentions: mentions), item["named"])
        }
    }

    /// The menu @ opens, its rows named by what they stand for.
    func testTheMentionMenu() throws {
        let menu = try fixture("mentions")["menu"]
        func strings(_ json: JSON) -> [String] { (json.array ?? []).compactMap(\.string) }
        for item in menu["cases"].array ?? [] {
            guard case .object(let input) = menu["input"], case .object(let change) = item["change"] else { return XCTFail("no input") }
            let from = input.merging(change) { $1 }
            let chats = (from["chats"]?.array ?? []).map {
                MentionChat(
                    topic: $0["topic"].string ?? "", title: $0["title"].string ?? "", project: $0["project"].string,
                    projectTitle: $0["projectTitle"].string ?? "", computer: $0["computer"].string ?? "",
                    manager: $0["manager"].string ?? "", harness: $0["harness"].string ?? "", state: $0["state"].string ?? "",
                    activeMs: Int64($0["activeMs"].number ?? 0))
            }
            let tasks = (from["tasks"]?.array ?? []).map { MentionTask(title: $0["title"].string ?? "", project: $0["project"].string ?? "") }
            let first = strings(from["first"] ?? [])
            let got = mentionMenu(input: MentionMenuInput(
                sections: strings(from["sections"] ?? []), chats: chats, tasks: tasks, first: first, open: from["open"]?.string,
                chosen: from["chosen"]?.string, term: from["term"]?.string ?? "", older: from["older"]?.bool ?? false,
                nowMs: Int64(from["nowMs"]?.number ?? 0)))
            let rows = got.rows.map { row in
                switch row {
                case .first(let index): "first \(first[Int(index)])"
                case .chat(let index): "chat \(chats[Int(index)].topic)"
                case .task(let index): "task \(tasks[Int(index)].title)"
                case .older(let count): "older \(count)"
                case .elsewhere(let count): "elsewhere \(count)"
                }
            }
            let name = item["name"].string ?? ""
            XCTAssertEqual(rows, strings(item["rows"]), name)
            XCTAssertEqual(got.chosen, item["chosen"].string, name)
            XCTAssertEqual(got.over, item["over"].bool, name)
            if item["projects"].array != nil { XCTAssertEqual(got.projects.map(\.id), strings(item["projects"]), name) }
        }
        for item in try fixture("mentions")["marks"].array ?? [] {
            let marks = Mention.marks(in: item["text"].string ?? "", term: item["term"].string ?? "")
            XCTAssertEqual(marks.flatMap { [$0.location, $0.upperBound] }, (item["marks"].array ?? []).compactMap { $0.number.map { Int($0) } })
        }
    }

    /// A team update shows each member in a line; Vendetta's prompts are Markdown.
    func testTeamUpdatesShowEachMemberInALine() throws {
        for item in try fixture("team_updates").array ?? [] {
            let text = item["text"].string ?? ""
            XCTAssertEqual(teamShown(text: text), item["shown"].string, text)
            var state = ChatState()
            _ = state.apply(["type": "message", "seq": 1, "message": [
                "id": "1", "topic": "t", "from": "owner", "ts": 1, "kind": "text", "format": "plain",
                "text": .string(text), "origin": ["kind": "worker", "name": "Team update"]]])
            let message = state.messages["t"]?.first
            XCTAssertEqual(message?.format, .markdown)
            XCTAssertEqual(message?.text, item["shown"].string ?? text)
        }
    }

    /// A queued message shows without its references block, and an edit of
    /// that keeps the block's lines for the names it still has.
    func testAnEditedQueuedMessageKeepsTheReferencesItStillNames() throws {
        for item in try fixture("mentions")["edited"].array ?? [] {
            let queued = MessageQueue.Item(id: "1", text: item["queued"].string ?? "")
            let edit = item["edited"].string ?? ""
            let sent = queued.edited(edit)
            XCTAssertEqual(sent, item["text"].string, edit)
            XCTAssertEqual(MessageQueue.Item(id: "1", text: sent).shown, edit)
        }
    }

    /// An owner message shows without the server's references block, each name
    /// it lists a link; an agent's text is left as it came.
    func testOwnerMessagesShowWithoutTheReferencesBlock() throws {
        for item in try fixture("mentions")["shown"].array ?? [] {
            let text = item["text"].string ?? ""
            let expected = item["shown"]
            let shown = MentionLink.shown(text)
            XCTAssertEqual(shown?.text, expected["text"].string, text)
            let wanted = (expected["mentions"].array ?? []).map { link in
                MentionLink(
                    name: link["name"].string ?? "", kind: Mention.Kind(rawValue: link["kind"].string ?? "")!,
                    id: link["id"].string ?? "", link: link["link"].string ?? "",
                    at: (link["at"].array ?? []).map { ($0.array ?? []).compactMap(\.int) })
            }
            XCTAssertEqual(shown?.mentions ?? [], wanted, text)
            // Each name is found where it is, and a start that cuts one off leaves it out.
            let full = shown?.text ?? text
            let found = MentionLink.ranges(in: full, wanted)
            XCTAssertEqual(found.count, wanted.reduce(0) { $0 + $1.at.count }, text)
            for (range, url) in found {
                XCTAssertTrue((full as NSString).substring(with: range).hasPrefix("@"))
                XCTAssertTrue(url.absoluteString.hasPrefix("vendetta://"))
            }
            if let last = found.last {
                let cut = (full as NSString).substring(to: last.0.location + last.0.length - 1)
                XCTAssertEqual(MentionLink.ranges(in: cut, wanted).count, found.count - 1, text)
            }
            var state = ChatState()
            for (seq, from) in ["owner", "agent"].enumerated() {
                let message: JSON = ["id": .string("\(seq + 1)"), "topic": "t", "from": .string(from), "ts": 1, "kind": "text",
                    "text": .string(text), "format": "plain"]
                _ = state.apply(["type": "message", "seq": .number(Double(seq + 1)), "message": message])
            }
            let owner = state.messages["t"]?.first { $0.id == "1" }
            let agent = state.messages["t"]?.first { $0.id == "2" }
            XCTAssertEqual(owner?.text, expected["text"].string ?? text, text)
            XCTAssertEqual(owner?.mentions ?? [], wanted, text)
            XCTAssertEqual(agent?.text, text)
            XCTAssertNil(agent?.mentions)
            // Saved and read back, the links stay.
            let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
            XCTAssertEqual(saved.messages["t"]?.first { $0.id == "1" }?.mentions ?? [], wanted, text)
        }
    }

    func testSlashCommands() throws {
        let cases = try fixture("commands")
        for item in cases["typing"].array ?? [] {
            XCTAssertEqual(SlashCommand.typing(in: item["text"].string ?? ""), item["name"].string)
        }
        let commands = (cases["commands"].array ?? []).map {
            SlashCommand(name: $0["name"].string ?? "", description: $0["description"].string ?? "",
                source: $0["source"].string ?? "builtin")
        }
        for item in cases["matching"].array ?? [] {
            let names = SlashCommand.matching(item["query"].string ?? "", in: commands).map(\.name)
            XCTAssertEqual(names, (item["names"].array ?? []).compactMap(\.string), item["query"].string ?? "")
        }
        for item in cases["matched"].array ?? [] {
            let command = SlashCommand(name: item["name"].string ?? "")
            let part = command.matched(item["query"].string ?? "").map { String(command.name[$0]) }
            XCTAssertEqual(part, item["part"].string)
        }
        for item in cases["labels"].array ?? [] {
            XCTAssertEqual(SlashCommand(name: "x", source: item["source"].string ?? "").sourceLabel, item["label"].string)
        }
    }

    // MARK: Strokes, through the kit's plain C calls

    func nums(_ value: JSON) -> [Double] { (value.array ?? []).compactMap(\.number) }
    func close(_ got: [Double], _ expected: [Double], _ label: String, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(got.count, expected.count, label, file: file, line: line)
        for (a, b) in zip(got, expected) { XCTAssertEqual(a, b, accuracy: 1e-9, label, file: file, line: line) }
    }

    func testStrokes() throws {
        for item in try fixture("marks")["strokes"].array ?? [] {
            let points = (item["points"].array ?? []).map { MarkPoint(nums($0)[0], nums($0)[1]) }
            let stroke = MarkStroke(width: item["width"].number ?? 0, points: points)
            let aspect = item["aspect"].number ?? 1
            XCTAssertEqual(KitC.strokeValid(width: stroke.width, points: stroke.points), item["valid"].bool, "\(item)")
            let b = stroke.bounds(aspect: aspect)
            close([b.x, b.y, b.w, b.h], nums(item["bounds"]), "stroke bounds")
            let simple = stroke.simplified(aspect: aspect)
            close([simple.width], [item["simplified"]["width"].number ?? 0], "width")
            close(simple.points.flatMap { [$0.x, $0.y] }, (item["simplified"]["points"].array ?? []).flatMap(nums), "points")
        }
    }
}
