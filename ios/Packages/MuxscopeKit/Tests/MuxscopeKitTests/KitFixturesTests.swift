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
}
