import SwiftUI
import UIKit
import VendettaKit
import XCTest

@testable import Vendetta

/// How a chat row draws what the kit reads: blocks in list items and quotes, callouts, and links.
@MainActor
final class MarkdownRowTests: XCTestCase {
    private func row(_ text: String, id: String = "m") throws -> ChatBubble.Row {
        let message = Message(id: id, topic: "t", from: .agent, ts: 1, kind: .text, text: text, format: .markdown)
        return try XCTUnwrap(ChatBubble.Row(
            message: message, look: kitLooks([message])[id]!, day: nil, collapsed: false, active: false,
            hidesToolCalls: false, sender: nil))
    }

    private func layout(_ text: String) throws -> (parts: [(part: ChatBubble.Part, nest: ChatBubble.Nest)], layout: ChatBubble.Layout) {
        let row = try row(text)
        let content = ChatBubble.content(row)
        return (content.parts.map(\.unnested), ChatBubble.Layout(row, content, width: 390))
    }

    /// A step's code and second paragraph stand under its text, right of its number.
    func testAStepHoldsItsCodeAndParagraphs() throws {
        let (parts, layout) = try layout("1. Build:\n\n   ```sh\n   make\n   ```\n\n   Then wait.\n2. Ship")
        XCTAssertEqual(parts.count, 4)
        guard case .text(let first, _) = parts[0].part, case .code(_, _, let code) = parts[1].part,
            case .text(let then, _) = parts[2].part, case .text(let second, _) = parts[3].part
        else { return XCTFail("\(parts)") }
        XCTAssertEqual([first.string, code, then.string, second.string], ["Build:", "make", "Then wait.", "Ship"])
        XCTAssertEqual(parts.map { $0.nest.markers.map(\.text.string) }, [["1."], [], [], ["2."]])
        let left = layout.parts[0].frame.minX
        XCTAssertGreaterThan(left, layout.parts[0].itemMarkers[0].maxX)
        for part in layout.parts { XCTAssertEqual(part.frame.minX, left, accuracy: 1) }
        for (above, below) in zip(layout.parts, layout.parts.dropFirst()) {
            XCTAssertGreaterThan(below.frame.minY, above.frame.maxY)
        }
    }

    /// An item that starts with an item has both marks on one line.
    func testNestedItemsStepIn() throws {
        let (parts, layout) = try layout("- one\n  - two\n    > said\n- - deep")
        XCTAssertEqual(parts.map(\.nest.markers.count), [1, 1, 0, 2])
        XCTAssertGreaterThan(layout.parts[1].frame.minX, layout.parts[0].frame.minX)
        XCTAssertEqual(layout.bars.count, 1)
        XCTAssertEqual(layout.bars[0].frame.minX, layout.parts[1].frame.minX, accuracy: 0.5)
        XCTAssertEqual(layout.parts[3].itemMarkers[0].minY, layout.parts[3].itemMarkers[1].minY)
    }

    /// A callout has its name and one bar in its colour beside all it holds; a plain quote has neither.
    func testACalloutHasItsNameAndOneBar() throws {
        let (parts, layout) = try layout("> [!WARNING]\n> Back up.\n>\n> - then migrate\n\n> plain")
        guard case .text(let name, _) = parts[0].part else { return XCTFail("\(parts)") }
        XCTAssertEqual(name.string, "Warning")
        XCTAssertEqual(layout.bars.map(\.color), [Quiet.askUI, Quiet.rule2UI])
        XCTAssertEqual(layout.bars[0].frame.minY, layout.parts[0].frame.minY, accuracy: 1)
        XCTAssertEqual(layout.bars[0].frame.maxY, layout.parts[2].frame.maxY, accuracy: 1)
        XCTAssertGreaterThan(layout.bars[1].frame.minY, layout.bars[0].frame.maxY)
    }

    /// A long list collapses between its items, and whole shows no wider gap there.
    func testAListOfStepsCollapsesBetweenItsItems() throws {
        let step = String(repeating: "word ", count: 60)
        let text = (1...12).map { "\($0). \(step)" }.joined(separator: "\n")
        let rendered = RenderedMarkdown.of(text)
        let cut = try XCTUnwrap(rendered.cut(.start))
        XCTAssertLessThan(cut.upperBound, rendered.blocks.count)
        let (parts, layout) = try layout(text)
        XCTAssertEqual(parts.count, 13, "every step, and Show less")
        let steps = layout.parts.dropLast()
        for (above, below) in zip(steps, steps.dropFirst()) {
            XCTAssertEqual(below.frame.minY - above.frame.maxY, ChatBubble.itemGap, accuracy: 0.5)
        }
    }

    /// The styles and links are the kit's; what it refuses to link, and HTML, is plain text.
    func testRunsKeepTheirStylesAndOnlyAllowedLinks() {
        let refused = "[js](javascript:alert(1)) [ent](java&#115;cript:x)"
        let value = RenderedMarkdown.inline(
            "**b** `c` [ok](https://e.x/a) [mail](mailto:a@e.x) \(refused) <a href=\"https://e.x\">h</a>")
        XCTAssertTrue(String(value.characters).hasPrefix("b c ok mail \(refused) <a href="))
        func intent(_ text: String) -> InlinePresentationIntent? {
            value.runs.first { String(value[$0.range].characters) == text }?.inlinePresentationIntent
        }
        XCTAssertEqual(intent("b"), .stronglyEmphasized)
        XCTAssertEqual(intent("c"), .code)
        for run in value.runs {
            guard let link = run.link else { continue }
            XCTAssertTrue(["https", "mailto"].contains(link.scheme), "\(link)")
        }
        let linked = value.runs.filter { $0.link != nil }.map { String(value[$0.range].characters) }
        XCTAssertTrue(linked.contains("ok") && linked.contains("mail"))
        XCTAssertFalse(linked.contains { $0.contains("js") || $0.contains("ent") })
    }

    /// What a growing reply costs per update, and opening 60 replies. Set VENDETTA_BENCHMARK=1
    /// (TEST_RUNNER_VENDETTA_BENCHMARK=1 for xcodebuild) and build for release.
    func testWhatReadingARowCosts() throws {
        guard ProcessInfo.processInfo.environment["VENDETTA_BENCHMARK"] != nil else {
            throw XCTSkip("set VENDETTA_BENCHMARK=1 to time the rows")
        }
        func time(_ work: () throws -> Void) rethrows -> Double {
            let start = DispatchTime.now().uptimeNanoseconds
            try work()
            return Double(DispatchTime.now().uptimeNanoseconds - start) / 1e6
        }
        for name in ["rich", "plain"] {
            let reply = try String(contentsOf: TestFiles.url("markdown/\(name).md"), encoding: .utf8)
            let bytes = Array(reply.utf8)
            // Texts and ids nobody has seen, so nothing comes from a cache.
            var parse = 0.0, whole = 0.0, count = 0.0
            for end in stride(from: 24, to: bytes.count, by: 72) {
                let text = String(decoding: bytes[..<end], as: UTF8.self) + "\u{200b}"
                parse += time { _ = RenderedMarkdown.of(text) }
                let row = try row(text + "x", id: UUID().uuidString)
                whole += time { _ = ChatBubble.height(row, width: 390) }
                count += 1
            }
            let opened = try (0..<5).map { round in
                let rows = try (0..<60).map { try row("Message \($0) of \(round)\n\n" + reply, id: UUID().uuidString) }
                return time { for row in rows { _ = ChatBubble.height(row, width: 390) } }
            }.sorted()[2]
            print(String(format: "benchmark %@ reply: parse and style %.2f ms, whole row %.2f ms per update; 60 opened %.0f ms",
                         name as NSString, parse / count, whole / count, opened))
        }
    }
}
