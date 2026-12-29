import QuartzCore
import UIKit
import VendettaKit
import XCTest

@testable import Vendetta

@MainActor
final class WritingPacerTests: XCTestCase {
    private func bubbleRow(
        id: String = "written~b.1",
        text: String,
        writing: Bool = true,
        settled: UInt32 = 0,
        done: Bool = false
    ) throws -> ChatBubble.Row {
        var message = Message(id: id, topic: "t1", from: .agent, ts: 1, kind: .text, text: text, format: .markdown)
        message.writing = writing
        message.writingSettled = settled
        message.writingDone = done
        return try XCTUnwrap(ChatBubble.Row(
            message: message, look: kitLooks([message])[id]!, day: nil, collapsed: false, active: false,
            hidesToolCalls: false, sender: nil))
    }

    func testHistoryAndWholeRepliesShowAtOnceWithoutTimer() throws {
        let pacer = WritingPacer()
        pacer.reduceMotion = { false }
        pacer.isActive = { true }

        let row = try bubbleRow(id: "c.1", text: "Already whole reply.", writing: false)
        let (paced, streaming) = pacer.sync(row)
        XCTAssertEqual(paced.message.text, "Already whole reply.")
        XCTAssertFalse(streaming)
        XCTAssertFalse(pacer.isRunning)
    }

    func testOpeningMidReplyShowsSettledTextAtOnceThenPacesNewText() throws {
        let pacer = WritingPacer()
        pacer.reduceMotion = { false }
        pacer.isActive = { true }

        let initial = "Already written before opening."
        let first = try bubbleRow(text: initial, writing: true, settled: UInt32(initial.utf8.count))
        let (paced1, streaming1) = pacer.sync(first)
        XCTAssertEqual(paced1.message.text, initial)
        XCTAssertTrue(streaming1)
        XCTAssertFalse(pacer.isRunning, "no timer when caught up to settled text")

        let full = initial + " Now new words arrive smoothly."
        let second = try bubbleRow(text: full, writing: true, settled: UInt32(initial.utf8.count))
        let (paced2, _) = pacer.sync(second)
        XCTAssertEqual(paced2.message.text, initial)
        XCTAssertTrue(pacer.isRunning)

        var t: CFTimeInterval = 1.0
        var lengths: [Int] = []
        for _ in 0..<40 where pacer.isRunning {
            t += 1.0 / 60.0
            let advanced = pacer.step(at: t)
            if !advanced.isEmpty {
                lengths.append(pacer.paced(second).row.message.text.utf8.count)
            }
        }
        XCTAssertGreaterThan(lengths.count, 3)
        XCTAssertLessThan(lengths.first ?? full.utf8.count, full.utf8.count)
        XCTAssertEqual(pacer.paced(second).row.message.text, full)
        XCTAssertFalse(pacer.isRunning, "timer stops once caught up")
    }

    func testFinishingDrainsQuicklyWithoutJumpingAndNeverSplitsGraphemes() throws {
        let pacer = WritingPacer()
        pacer.reduceMotion = { false }
        pacer.isActive = { true }

        let text = "Smooth emoji 👨‍👩‍👧‍👦🇧🇬👋🏽 e\u{0301} streaming reply that finishes cleanly."
        let writingRow = try bubbleRow(text: text, writing: true, settled: 0)
        _ = pacer.sync(writingRow)
        _ = pacer.step(at: 1.0)
        let partial = pacer.paced(writingRow).row.message.text
        XCTAssertFalse(partial.isEmpty)
        XCTAssertLessThan(partial.utf8.count, text.utf8.count)

        // Log row replaces writing block under the same ID (`writing: false`).
        let finalRow = try bubbleRow(text: text, writing: false)
        let (pacedAfterReplace, streamingAfterReplace) = pacer.sync(finalRow)
        XCTAssertEqual(pacedAfterReplace.message.text, partial, "must not jump when row arrives")
        XCTAssertTrue(streamingAfterReplace)

        var t: CFTimeInterval = 1.0
        var steps = 0
        while pacer.isRunning && steps < 30 {
            t += 1.0 / 60.0
            _ = pacer.step(at: t)
            let shown = pacer.paced(finalRow).row.message.text
            XCTAssertTrue(text.hasPrefix(shown), "never split a grapheme or scalar")
            steps += 1
        }
        XCTAssertEqual(pacer.paced(finalRow).row.message.text, text)
        XCTAssertGreaterThanOrEqual(steps, 2)
        XCTAssertLessThanOrEqual(steps, 18)
        XCTAssertFalse(pacer.isRunning)
    }

    func testReduceMotionAndBackgroundBehavior() throws {
        var reduced = true
        var active = true
        let pacer = WritingPacer()
        pacer.reduceMotion = { reduced }
        pacer.isActive = { active }

        let row = try bubbleRow(text: "Instant under reduce motion.", writing: true, settled: 0)
        let (paced, _) = pacer.sync(row)
        XCTAssertEqual(paced.message.text, "Instant under reduce motion.")
        XCTAssertFalse(pacer.isRunning)

        // Turn off reduce motion and stream a new block, then background and return.
        reduced = false
        let row2 = try bubbleRow(id: "written~b.2", text: "Streaming when user backgrounds the app.", writing: true, settled: 0)
        _ = pacer.sync(row2)
        XCTAssertTrue(pacer.isRunning)
        _ = pacer.step(at: 1.0)
        XCTAssertLessThan(pacer.paced(row2).row.message.text.utf8.count, row2.message.text.utf8.count)

        active = false
        pacer.pauseForBackground()
        XCTAssertFalse(pacer.isRunning, "no timer while backgrounded")

        var notified: [String] = []
        pacer.onTick = { notified = $0 }
        active = true
        pacer.snapAllAndNotify()
        XCTAssertEqual(notified, ["written~b.2"])
        XCTAssertEqual(pacer.paced(row2).row.message.text, row2.message.text)
        XCTAssertFalse(pacer.isRunning)
    }

    func testTwentyThousandCharRichMarkdownFitsInAFrame() throws {
        let rich = try String(contentsOf: TestFiles.url("markdown/rich.md"), encoding: .utf8)
        let big = String((rich + "\n\n" + rich).prefix(20_000))
        let row = try bubbleRow(id: "written~big", text: big, writing: true, settled: 0)
        // Warm once, then measure 5 streaming updates near 20,000 chars (uncached).
        _ = ChatBubble.height(row, width: 390, caching: false)
        var times: [Double] = []
        for i in 0..<5 {
            let cut = String(big.prefix(19_900 + i * 20))
            let r = try bubbleRow(id: "written~big", text: cut, writing: true, settled: 0)
            let start = DispatchTime.now().uptimeNanoseconds
            _ = ChatBubble.height(r, width: 390, caching: false)
            let ms = Double(DispatchTime.now().uptimeNanoseconds - start) / 1e6
            times.append(ms)
        }
        let median = times.sorted()[times.count / 2]
        print("IOS_MARKDOWN_20K_MS", String(format: "%.2f", median), "all:", times.map { String(format: "%.2f", $0) })
        XCTAssertLessThan(median, 16.0, "20,000-char rich Markdown streaming update must fit within a 60 Hz frame")
    }

    /// Flattens a `ChatBubble.Part` into a comparable structural summary (kind, text, nesting).
    private func describePart(_ part: ChatBubble.Part) -> String {
        switch part {
        case .kicker(let s, _): return "kicker:\(s.string)"
        case .text(let s, _): return "text:\(s.string)"
        case .lines(let s, let n): return "lines(\(n)):\(s.string)"
        case .tools(let list): return "tools:\(list.map(\.string))"
        case .code(let lang, _, let raw): return "code(\(lang.string)):\(raw)"
        case .table(let rows): return "table:\(rows.map { $0.map(\.string) })"
        case .changes(let c): return "changes:\(c.map { $0.text.string })"
        case .plan(let p): return "plan:\(p.count)"
        case .rule: return "rule"
        case .more(let t, let e): return "more(\(e)):\(t)"
        case .nested(let inner, let nest):
            return "nested(left=\(Int(nest.left)),markers=\(nest.markers.map(\.text.string)),bars=\(nest.bars.count)):\(describePart(inner))"
        }
    }

    func testSplitStreamingMatchesWholeMarkdownForEveryCut() throws {
        // Rich text with a >1 KB intro so splitStreaming activates, followed by a loose list with
        // multi-paragraph items and nested items, a multi-paragraph quote, a fenced code block,
        // a table, and a reference link definition at the end.
        let intro = String(repeating: "Intro paragraph with **bold** and `code` to exceed the split threshold. ", count: 16)
        let rich = """
        \(intro)

        ## Loose list with nested paragraphs

        1. First item paragraph one.

           Indented continuation paragraph of item one.

           - Nested bullet inside item one.

        2. Second item after a blank line.

        > First paragraph of a quote.
        >
        > Second paragraph of the same quote.

        ```swift
        let x = 1

        let y = 2
        ```

        | Name | Note |
        | --- | --- |
        | **a** | `b` |

        See [the reference][ref] below.

        [ref]: https://example.com/ref
        """

        let bytes = Array(rich.utf8)
        // Test cuts every 17 bytes across the whole document, plus the full document.
        var cuts = Array(stride(from: 1050, to: bytes.count, by: 17))
        cuts.append(bytes.count)

        var splitCount = 0
        for cut in cuts {
            var end = cut
            while end < bytes.count && (bytes[end] & 0xC0) == 0x80 { end += 1 }
            let slice = String(decoding: bytes[..<end], as: UTF8.self)
            if ChatBubble.splitStreaming(slice) != nil { splitCount += 1 }
            let row = try bubbleRow(id: "written~eq", text: slice, writing: true, settled: 0)
            let whole = ChatBubble.content(row, caching: true).parts.filter {
                if case .more = $0 { return false }
                return true
            }.map(describePart)
            let streamed = ChatBubble.content(row, caching: false).parts.filter {
                if case .more = $0 { return false }
                return true
            }.map(describePart)
            XCTAssertEqual(streamed, whole, "splitStreaming diverged from whole Markdown at byte \(end)")
        }
        XCTAssertGreaterThan(splitCount, 10, "expected splitStreaming to exercise the incremental split path")
    }
}
