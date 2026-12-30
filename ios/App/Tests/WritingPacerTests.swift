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
        case .code(let lang, let code, _): return "code(\(lang.string)):\(code.string)"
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
        let intro = String(repeating: "Intro paragraph with **bold** and `code` to exceed the split threshold. ", count: 24)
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
            // Show less among them, which would else come in under the reply as it ends.
            let whole = ChatBubble.content(row, caching: true).parts.map(describePart)
            let streamed = ChatBubble.content(row, caching: false).parts.map(describePart)
            XCTAssertEqual(streamed, whole, "splitStreaming diverged from whole Markdown at byte \(end)")
        }
        XCTAssertGreaterThan(splitCount, 10, "expected splitStreaming to exercise the incremental split path")
    }

    func testOnlyTheBlockStillBeingWrittenKeepsItsLinksAndCopyBack() throws {
        /// Whether each text has a link and each code its Copy, top to bottom.
        func acts(_ text: String, streaming: Bool) throws -> [Bool] {
            let row = try bubbleRow(id: "written~act", text: text, writing: streaming, settled: 0)
            return ChatBubble.content(row, caching: !streaming).parts.compactMap { part in
                switch part {
                case .code(_, _, let raw): return raw != nil
                case .text(let words, _), .nested(.text(let words, _), _):
                    var linked = false
                    words.enumerateAttribute(.link, in: NSRange(location: 0, length: words.length)) { value, _, _ in
                        linked = linked || value != nil
                    }
                    return linked
                default: return nil
                }
            }
        }
        let code = "```sh\nmake\n```"
        let link = "- [notes](https://example.com/no)"
        XCTAssertEqual(try acts("\(link)\n\n\(code)", streaming: true), [true, false])
        XCTAssertEqual(try acts("\(code)\n\n\(link)", streaming: true), [true, false])
        XCTAssertEqual(try acts("\(code)\n\n\(link)", streaming: false), [true, true])
        // Long enough to be drawn in two parts.
        let intro = String(repeating: "A [linked](https://example.com) paragraph of the finished start. ", count: 40)
        XCTAssertEqual(try acts("\(intro)\n\n\(code)", streaming: true), [true, false])
    }

    func testWaitingForTextStopsDisplayLinkFlushesOnTimerAndWakesOnNewText() throws {
        let pacer = WritingPacer()
        pacer.reduceMotion = { false }
        pacer.isActive = { true }
        pacer.waitFlushDelay = 0.02

        // 1. Open bold holds back without spinning CADisplayLink, then flushes on timer.
        let held = try bubbleRow(id: "written~w.1", text: "Hi **bo", writing: true, settled: 0)
        _ = pacer.sync(held)
        var t: CFTimeInterval = 1.0
        for _ in 0..<10 where pacer.isRunning {
            t += 1.0 / 60.0
            _ = pacer.step(at: t)
        }
        XCTAssertEqual(pacer.paced(held).row.message.text, "Hi ")
        XCTAssertFalse(pacer.isRunning, "display link must not spin while waiting for text")
        XCTAssertTrue(pacer.isWaiting, "fallback wait timer should be armed")

        let flushed = expectation(description: "wait timer flushes held-back text")
        pacer.onTick = { ids in
            if ids.contains("written~w.1") { flushed.fulfill() }
        }
        wait(for: [flushed], timeout: 1.0)
        XCTAssertEqual(pacer.paced(held).row.message.text, "Hi **bo")
        XCTAssertFalse(pacer.isRunning)
        XCTAssertFalse(pacer.isWaiting)

        // 2. New text arriving before the timer wakes the pacer immediately.
        let pacer2 = WritingPacer()
        pacer2.reduceMotion = { false }
        pacer2.isActive = { true }
        pacer2.waitFlushDelay = 5.0
        let held2 = try bubbleRow(id: "written~w.2", text: "Hi **bo", writing: true, settled: 0)
        _ = pacer2.sync(held2)
        t = 1.0
        for _ in 0..<10 where pacer2.isRunning {
            t += 1.0 / 60.0
            _ = pacer2.step(at: t)
        }
        XCTAssertFalse(pacer2.isRunning)
        XCTAssertTrue(pacer2.isWaiting)

        let closed = try bubbleRow(id: "written~w.2", text: "Hi **bold**!", writing: true, settled: 0)
        _ = pacer2.sync(closed)
        XCTAssertTrue(pacer2.isRunning, "new text should wake display link")
        XCTAssertFalse(pacer2.isWaiting)
        while pacer2.isRunning {
            t += 1.0 / 60.0
            _ = pacer2.step(at: t)
        }
        XCTAssertEqual(pacer2.paced(closed).row.message.text, "Hi **bold**!")
        pacer2.stop()
    }

    func testFinishedTrackIsDroppedOnceDrainedAndCellActionsGetWholeMessage() throws {
        let pacer = WritingPacer()
        pacer.reduceMotion = { false }
        pacer.isActive = { true }

        let fullText = "Complete finished reply text that is still draining onto the screen."
        let writing = try bubbleRow(id: "written~act.1", text: fullText, writing: true, settled: 0)
        _ = pacer.sync(writing)
        _ = pacer.step(at: 1.0)

        let finished = try bubbleRow(id: "written~act.1", text: fullText, writing: false)
        let (paced, streaming) = pacer.sync(finished)
        XCTAssertTrue(streaming)
        XCTAssertLessThan(paced.message.text.utf8.count, fullText.utf8.count)

        // Cell draws `paced` but keeps `finished.message` for Copy/Share/Reader/Reply/Listen.
        let cell = ChatBubbleCell(frame: CGRect(x: 0, y: 0, width: 360, height: 120))
        cell.show(paced, whole: finished.message, actions: nil, streaming: streaming)
        XCTAssertEqual(cell.row?.message.text, paced.message.text)
        XCTAssertEqual(cell.actionMessage?.text, fullText)

        // Drain to completion: finished track must be dropped from the pacer.
        var t: CFTimeInterval = 1.0
        for _ in 0..<30 where pacer.isRunning {
            t += 1.0 / 60.0
            _ = pacer.step(at: t)
        }
        XCTAssertEqual(pacer.trackedCount, 0, "finished row track should be dropped once drained")
    }

    func testPruneAndSnapRecomputeFenceAndStopDisplayLink() throws {
        let pacer = WritingPacer()
        pacer.reduceMotion = { false }
        pacer.isActive = { true }

        // Snap inside an open code fence must recompute fence state so `**` flows as code.
        let start = "```rust\nlet a = 1;\n"
        let row1 = try bubbleRow(id: "written~f.1", text: start, writing: true, settled: 0)
        _ = pacer.sync(row1)
        pacer.snapAllAndNotify()
        XCTAssertFalse(pacer.isRunning)

        let next = start + "let b = **x"
        let row2 = try bubbleRow(id: "written~f.1", text: next, writing: true, settled: 0)
        _ = pacer.sync(row2)
        var t: CFTimeInterval = 1.0
        for _ in 0..<25 where pacer.isRunning {
            t += 1.0 / 60.0
            _ = pacer.step(at: t)
        }
        XCTAssertEqual(pacer.paced(row2).row.message.text, next)
        XCTAssertFalse(pacer.isWaiting, "code inside fence after snap must not wait on **")

        // Pruning drops a row that switched away from native bubbles and stops the display link.
        let row3 = try bubbleRow(id: "written~sw.1", text: "Streaming row that turns into SwiftUI.", writing: true, settled: 0)
        _ = pacer.sync(row3)
        XCTAssertTrue(pacer.isRunning)
        pacer.prune(keeping: [])
        XCTAssertFalse(pacer.isRunning)
        XCTAssertEqual(pacer.trackedCount, 0)
    }
}
