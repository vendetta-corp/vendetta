import Foundation
import XCTest
@testable import MuxscopeKit

/// Replays fixtures/kit through MuxscopeKit's own functions, which call the
/// shared Rust kit: the cases are what this kit did before, so both apps and
/// the server agree.
final class KitFixturesTests: XCTestCase {
    func fixture(_ name: String) throws -> JSON {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/\(name).json").standardized
        return try JSON.parse(String(contentsOf: url, encoding: .utf8))
    }

    func testReadsAloud() throws {
        let cases = try fixture("speakable").array ?? []
        XCTAssertFalse(cases.isEmpty)
        for item in cases {
            let text = item["text"].string ?? ""
            XCTAssertEqual(Speakable.text(text), item["spoken"].string, "for \(text.debugDescription)")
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

    func testPreviewsNeverShowToolCallLines() throws {
        let cases = try fixture("tool_previews").array ?? []
        XCTAssertFalse(cases.isEmpty)
        for item in cases {
            let message = try XCTUnwrap(Message(json: item["wire"]))
            XCTAssertEqual(message.preview, item["preview"].string, message.id)
            XCTAssertEqual(message.rowPreview(state: .running), item["running"].string, message.id)
            XCTAssertEqual(message.rowPreview(state: .idle), item["idle"].string, message.id)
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
        }
    }

    func testSplitsMarkdown() throws {
        for item in try fixture("markdown").array ?? [] {
            let text = item["text"].string ?? ""
            let expected: [MarkdownBlock] = (item["blocks"].array ?? []).map { block in
                switch block["type"].string {
                case "heading": .heading(level: block["level"].int ?? 0, text: block["text"].string ?? "")
                case "paragraph": .paragraph(block["text"].string ?? "")
                case "code": .code(language: block["language"].string, text: block["text"].string ?? "")
                case "quote": .quote(block["text"].string ?? "")
                case "list":
                    .list((block["items"].array ?? []).map {
                        .init(marker: $0["marker"].string ?? "", depth: $0["depth"].int ?? 0, text: $0["text"].string ?? "",
                            checked: $0["checked"].bool)
                    })
                case "table":
                    .table(header: (block["header"].array ?? []).compactMap(\.string),
                        rows: (block["rows"].array ?? []).map { ($0.array ?? []).compactMap(\.string) })
                case "tool": .tool(name: block["name"].string ?? "", detail: block["detail"].string)
                default: .rule
                }
            }
            XCTAssertEqual(Markdown.blocks(text), expected, "for \(text.debugDescription)")
        }
    }

    func testFindsWhatFoundationFinds() throws {
        let grid = try fixture("search")
        let texts = (grid["texts"].array ?? []).compactMap(\.string)
        for query in grid["queries"].array ?? [] {
            let matcher = TextMatcher(query["query"].string ?? "")
            for (text, found) in zip(texts, query["found"].array ?? []) {
                XCTAssertEqual(matcher.matches(text), found.bool, "\(matcher.query) in \(text)")
            }
        }
    }

    func testMentions() throws {
        let cases = try fixture("mentions")
        for item in cases["typing"].array ?? [] {
            XCTAssertEqual(Mention.typing(in: item["text"].string ?? ""), item["term"].string)
        }
        for item in cases["inserted"].array ?? [] {
            let mention = Mention(kind: .agent, id: "x", name: item["name"].string ?? "", detail: "")
            XCTAssertEqual(mention.inserted(into: item["text"].string ?? ""), item["result"].string)
        }
        for item in cases["matches"].array ?? [] {
            let fields = (item["fields"].array ?? []).compactMap(\.string)
            let mention = Mention(kind: .agent, id: "x", name: fields[0], detail: fields[1])
            XCTAssertEqual(mention.matches(item["term"].string ?? ""), item["matches"].bool)
        }
        for item in cases["references"].array ?? [] {
            let mentions = (item["mentions"].array ?? []).map {
                Mention(kind: Mention.Kind(rawValue: $0["kind"].string ?? "")!, id: $0["id"].string ?? "",
                    name: $0["name"].string ?? "", detail: "")
            }
            XCTAssertEqual(Mention.references(item["text"].string ?? "", mentions: mentions), item["named"])
        }
    }

    /// A team update shows each member in a line; Muxscope's prompts are Markdown.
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
                XCTAssertTrue(url.absoluteString.hasPrefix("muxscope://"))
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

    // MARK: Canvas and strokes, through the kit's plain C calls

    func nums(_ value: JSON) -> [Double] { (value.array ?? []).compactMap(\.number) }
    func point(_ value: JSON) -> CanvasPoint { let v = nums(value); return CanvasPoint(x: v[0], y: v[1]) }
    func camera(_ value: JSON) -> CanvasCamera { let v = nums(value); return CanvasCamera(x: v[0], y: v[1], zoom: v[2]) }
    func rect(_ value: JSON) -> CanvasRect { let v = nums(value); return CanvasRect(x: v[0], y: v[1], w: v[2], h: v[3]) }
    func close(_ got: [Double], _ expected: [Double], _ label: String, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(got.count, expected.count, label, file: file, line: line)
        for (a, b) in zip(got, expected) { XCTAssertEqual(a, b, accuracy: 1e-9, label, file: file, line: line) }
    }

    func testCanvasMath() throws {
        let c = try fixture("canvas")
        for item in c["between"].array ?? [] {
            let got = CanvasCamera.between(
                camera(item["from"]), camera(item["to"]), anchor: point(item["anchor"]), progress: item["progress"].number ?? 0)
            close([got.x, got.y, got.zoom], nums(item["result"]), "between")
        }
        for item in c["zoomed_by"].array ?? [] {
            let got = camera(item["camera"]).zoomed(by: item["factor"].number ?? 0, keeping: point(item["kept"]), at: point(item["at"]))
            close([got.x, got.y, got.zoom], nums(item["result"]), "zoomed_by")
        }
        for item in c["glide"].array ?? [] {
            let v = nums(item["viewport"])
            let glide = CanvasGlide(
                velocity: point(item["velocity"]), camera: camera(item["camera"]),
                content: item["content"].array == nil ? nil : rect(item["content"]), viewport: CanvasSize(w: v[0], h: v[1]))
            guard case .object = item["glide"] else {
                XCTAssertNil(glide, "\(item)")
                continue
            }
            let expected = item["glide"]
            let got = try XCTUnwrap(glide, "\(item)")
            close([got.velocity.x, got.velocity.y, got.duration, got.distance.x, got.distance.y],
                nums(expected["velocity"]) + [expected["duration"].number ?? 0] + nums(expected["distance"]), "glide")
            let travel = [0, 0.05, 0.2, 1, 10].flatMap { t -> [Double] in
                let p = got.travel(at: t)
                return [p.x, p.y]
            }
            close(travel, (expected["travel"].array ?? []).flatMap(nums), "travel")
        }
        for item in c["edge_route"].array ?? [] {
            let route = EdgeRoute(parent: rect(item["parent"]), child: rect(item["child"]))
            close([route.from, route.control1, route.control2, route.to].flatMap { [$0.x, $0.y] },
                (item["curve"].array ?? []).flatMap(nums), "edge route")
        }
        let layout = c["layout"]
        for item in layout["picture_zoom"].array ?? [] {
            XCTAssertEqual(CanvasLayout.pictureZoom(item["zoom"].number ?? 0), item["picture"].number, "\(item)")
        }
        for item in layout["detail_region"].array ?? [] {
            let region = CanvasLayout.detailRegion(
                current: item["current"].array == nil ? nil : rect(item["current"]), visible: rect(item["visible"]))
            close(region.map { [$0.x, $0.y, $0.w, $0.h] } ?? [], item["region"].array == nil ? [] : nums(item["region"]), "detail region")
        }
    }

    func testStrokes() throws {
        for item in try fixture("marks")["strokes"].array ?? [] {
            let points = (item["points"].array ?? []).map { MarkPoint(nums($0)[0], nums($0)[1]) }
            let stroke = MarkStroke(width: item["width"].number ?? 0, points: points)
            let aspect = item["aspect"].number ?? 1
            XCTAssertEqual(stroke.isValid, item["valid"].bool, "\(item)")
            let b = stroke.bounds(aspect: aspect)
            close([b.x, b.y, b.w, b.h], nums(item["bounds"]), "stroke bounds")
            let simple = stroke.simplified(aspect: aspect)
            close([simple.width], [item["simplified"]["width"].number ?? 0], "width")
            close(simple.points.flatMap { [$0.x, $0.y] }, (item["simplified"]["points"].array ?? []).flatMap(nums), "points")
        }
    }
}
