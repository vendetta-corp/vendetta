import AVFoundation
import VendettaKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Vendetta

@MainActor
final class ChatScrollTests: XCTestCase {
    /// Like UIKit on a 3x phone, an offset lands on a whole pixel. It reports
    /// each set itself: isim's UIKit reports none made through an override.
    final class PixelScrollView: UIScrollView {
        override var contentOffset: CGPoint {
            get { super.contentOffset }
            set {
                sets += 1
                willChangeValue(for: \.contentOffset)
                super.contentOffset = CGPoint(x: newValue.x, y: (newValue.y * 3).rounded() / 3)
                didChangeValue(for: \.contentOffset)
            }
        }
        /// How many times the offset was set.
        var sets = 0
        /// The reader's finger on it.
        var touching = false
        override var isDragging: Bool { touching }
    }

    /// A chat's rows as SwiftUI lays them out, top to bottom, reported to the
    /// tracker as its rows report themselves; heights land between pixels.
    @MainActor final class Chat {
        let scroll = PixelScrollView(frame: CGRect(x: 0, y: 0, width: 390, height: 700))
        let tracker = PullTracker()
        var rows: [(id: String, height: CGFloat)]
        var reported: [String: CGRect] = [:]

        init(rows count: Int) {
            rows = (0..<count).map { ("m\($0)", 90.4 + CGFloat($0 % 5) * 20.25) }
            tracker.attach(scroll)
            layOut()
            tracker.follow(settling: 0)
        }

        /// Lays the rows out again: the content's size first, as UIKit hears it, then
        /// each row whose place changed, or the other way round.
        func layOut(sizeFirst: Bool = true) {
            var y: CGFloat = 8
            var frames: [String: CGRect] = [:]
            for row in rows {
                frames[row.id] = CGRect(x: 12, y: y, width: 366, height: row.height)
                y += row.height + 2
            }
            let gone = reported.keys.filter { frames[$0] == nil }
            if sizeFirst { scroll.contentSize = CGSize(width: 390, height: y + 8) }
            for id in gone { tracker.removed(id) }
            for row in rows where reported[row.id] != frames[row.id] { tracker.placed(row.id, frames[row.id]!) }
            if !sizeFirst { scroll.contentSize = CGSize(width: 390, height: y + 8) }
            reported = frames
        }

        /// Where a row is on screen.
        func onScreen(_ id: String) -> CGFloat { reported[id]!.minY - scroll.contentOffset.y }

        var end: CGFloat { scroll.contentSize.height + scroll.adjustedContentInset.bottom - scroll.bounds.height }

        /// The reader drags up to `offset` and lets go.
        func scrollUp(to offset: CGFloat) {
            scroll.touching = true
            for step in stride(from: scroll.contentOffset.y, through: offset, by: -137.7) { scroll.contentOffset.y = step }
            scroll.contentOffset.y = offset
            scroll.touching = false
        }

        /// The row at the middle of the screen.
        var middle: String {
            let y = scroll.contentOffset.y + scroll.bounds.height / 2
            return rows.first { reported[$0.id]!.maxY > y }!.id
        }
    }

    func testAFollowingChatSettlesAtAnEndBetweenPixels() {
        let scroll = PixelScrollView(frame: CGRect(x: 0, y: 0, width: 390, height: 700))
        scroll.contentSize = CGSize(width: 390, height: 5000.25)
        let tracker = PullTracker()
        tracker.attach(scroll)
        tracker.follow(settling: 2)
        XCTAssertEqual(scroll.contentOffset.y, 4300.25, accuracy: 1)
        scroll.contentSize.height = 5100.1
        XCTAssertEqual(scroll.contentOffset.y, 4400.1, accuracy: 1)
        XCTAssertTrue(tracker.following)
    }

    /// Scrolled up, the window of newest rows takes a new one below and drops its oldest above.
    func testScrolledUpANewMessageLeavesWhatShowsInPlace() {
        for sizeFirst in [true, false] {
            let chat = Chat(rows: 60)
            chat.scrollUp(to: 2000.2)
            let id = chat.middle, before = chat.onScreen(id)
            for n in 0..<3 {
                chat.rows.removeFirst()
                chat.rows.append(("new\(n)", 240.6))
                chat.layOut(sizeFirst: sizeFirst)
                XCTAssertEqual(chat.onScreen(id), before, accuracy: 1, "new message \(n), size first: \(sizeFirst)")
            }
            XCTAssertFalse(chat.tracker.following)
        }
    }

    /// Scrolled up, the turn's Activity below grows and nothing that shows moves.
    func testScrolledUpAGrowingMessageLeavesWhatShowsInPlace() {
        let chat = Chat(rows: 60)
        chat.scrollUp(to: 2000.2)
        let id = chat.middle, before = chat.onScreen(id), offset = chat.scroll.contentOffset.y
        for _ in 0..<5 {
            chat.rows[chat.rows.count - 1].height += 61.7
            chat.layOut()
            XCTAssertEqual(chat.onScreen(id), before, accuracy: 1)
            XCTAssertEqual(chat.scroll.contentOffset.y, offset, accuracy: 1)
        }
        XCTAssertFalse(chat.tracker.following)
    }

    /// Scrolled up, a message above what shows is edited and grows, then shrinks.
    func testScrolledUpAnEditAboveLeavesWhatShowsInPlace() {
        for sizeFirst in [true, false] {
            let chat = Chat(rows: 60)
            chat.scrollUp(to: 3000.1)
            let id = chat.middle, before = chat.onScreen(id)
            let above = chat.rows.firstIndex { chat.reported[$0.id]!.maxY < chat.scroll.contentOffset.y }!
            chat.rows[above].height += 250.5
            chat.layOut(sizeFirst: sizeFirst)
            XCTAssertEqual(chat.onScreen(id), before, accuracy: 1, "grew, size first: \(sizeFirst)")
            chat.rows[above].height -= 180.2
            chat.layOut(sizeFirst: sizeFirst)
            XCTAssertEqual(chat.onScreen(id), before, accuracy: 1, "shrank, size first: \(sizeFirst)")
        }
    }

    /// Scrolled up, a Progress card and its update arrive below, and rows lay out above, as Show earlier does.
    func testScrolledUpACardAndRowsAboveLeaveWhatShowsInPlace() {
        let chat = Chat(rows: 60)
        chat.scrollUp(to: 1500.5)
        let id = chat.middle, before = chat.onScreen(id)
        chat.rows.append(("card", 310.3))
        chat.layOut()
        XCTAssertEqual(chat.onScreen(id), before, accuracy: 1)
        chat.rows.append(("update", 44.6))
        chat.layOut()
        XCTAssertEqual(chat.onScreen(id), before, accuracy: 1)
        chat.rows.insert(contentsOf: (0..<10).map { ("earlier\($0)", 120.25) }, at: 0)
        chat.layOut(sizeFirst: false)
        XCTAssertEqual(chat.onScreen(id), before, accuracy: 1)
        XCTAssertFalse(chat.tracker.following)
    }

    /// Holding the place sets the offset a bounded number of times, never from within its own report over and over.
    func testHoldingThePlaceSettlesWithoutRecursing() {
        let chat = Chat(rows: 60)
        chat.scrollUp(to: 2000.2)
        chat.scroll.sets = 0
        chat.rows.removeFirst()
        chat.rows.append(("new", 240.6))
        chat.layOut()
        XCTAssertLessThanOrEqual(chat.scroll.sets, 2)
        chat.scroll.sets = 0
        chat.layOut()
        XCTAssertEqual(chat.scroll.sets, 0)
    }

    /// A scroll that ends a few points short of the end, as rounding and the
    /// composer's inset leave it, still follows; one that ends a screen up does not.
    func testAFewPointsShortOfTheEndStillFollows() {
        for short: CGFloat in [0.2, 5.4, 12.7] {
            let chat = Chat(rows: 60)
            chat.scrollUp(to: chat.end - short)
            XCTAssertTrue(chat.tracker.following, "\(short) pt short")
            chat.rows.append(("new", 240.6))
            chat.layOut()
            XCTAssertEqual(chat.scroll.contentOffset.y, chat.end, accuracy: 1, "\(short) pt short")
            // The composer grows by a line; the chat follows it as ChatView does when the bars change height.
            chat.scroll.contentInset.bottom += 22.3
            chat.scroll.layoutIfNeeded()
            XCTAssertTrue(chat.tracker.following, "\(short) pt short, composer grew")
            chat.tracker.follow()
            XCTAssertEqual(chat.scroll.contentOffset.y, chat.end, accuracy: 1, "\(short) pt short, composer grew")
            XCTAssertNil(chat.tracker.anchor)
        }
        let chat = Chat(rows: 60)
        chat.scrollUp(to: chat.end - 300)
        XCTAssertFalse(chat.tracker.following)
    }

    /// At the end, the chat follows each new message, growing message, and card.
    func testAtTheEndTheChatFollows() {
        let chat = Chat(rows: 60)
        XCTAssertEqual(chat.scroll.contentOffset.y, chat.end, accuracy: 1)
        chat.rows.append(("new", 240.6))
        chat.layOut()
        XCTAssertEqual(chat.scroll.contentOffset.y, chat.end, accuracy: 1)
        chat.rows[chat.rows.count - 1].height += 120.4
        chat.layOut(sizeFirst: false)
        XCTAssertEqual(chat.scroll.contentOffset.y, chat.end, accuracy: 1)
        chat.rows.removeFirst()
        chat.rows.append(("card", 310.3))
        chat.layOut()
        XCTAssertEqual(chat.scroll.contentOffset.y, chat.end, accuracy: 1)
        XCTAssertTrue(chat.tracker.following)
        XCTAssertNil(chat.tracker.anchor)
    }

    /// Scrolled up to the top, older messages Vendetta sends lay out above, with
    /// the reader's finger still on the chat or not, and what shows stays put.
    func testOlderMessagesLoadedAtTheTopLeaveWhatShowsInPlace() {
        for touching in [false, true] {
            for sizeFirst in [true, false] {
                let chat = Chat(rows: 20)
                XCTAssertFalse(chat.tracker.nearTop, "a chat following its end is not near its top")
                chat.scrollUp(to: 120.4)
                XCTAssertTrue(chat.tracker.nearTop)
                let id = chat.middle, before = chat.onScreen(id)
                chat.scroll.touching = touching
                chat.tracker.growingAbove = true
                chat.rows.insert(contentsOf: (0..<50).map { ("older\($0)", 96.3 + CGFloat($0 % 3) * 40.1) }, at: 0)
                chat.layOut(sizeFirst: sizeFirst)
                chat.scroll.touching = false
                chat.tracker.growingAbove = false
                XCTAssertEqual(chat.onScreen(id), before, accuracy: 1, "touching: \(touching), size first: \(sizeFirst)")
                XCTAssertFalse(chat.tracker.nearTop, "touching: \(touching), size first: \(sizeFirst)")
                XCTAssertFalse(chat.tracker.following)
            }
        }
    }

    /// A chat's rows as a lazy stack lays them out: only rows near the screen are
    /// laid out and report themselves; one never laid out takes an estimated
    /// height until it first shows, and keeps its real one after.
    @MainActor final class LazyChat {
        let scroll = PixelScrollView(frame: CGRect(x: 0, y: 0, width: 390, height: 700))
        let tracker = PullTracker()
        var rows: [(id: String, height: CGFloat)]
        /// Rows laid out once, at their real height.
        var measured: Set<String> = []
        var reported: [String: CGRect] = [:]
        static let estimate: CGFloat = 100
        /// How far past the screen rows are laid out.
        static let margin: CGFloat = 350

        init(rows count: Int) {
            rows = (0..<count).map { ("m\($0)", 90.4 + CGFloat($0 % 7) * 61.25) }
            tracker.attach(scroll)
            settle()
            tracker.follow(settling: 0)
            settle()
        }

        func height(_ row: (id: String, height: CGFloat)) -> CGFloat {
            measured.contains(row.id) ? row.height : Self.estimate
        }

        /// One layout pass: the rows near what shows are laid out at their real
        /// height, the content's size follows, and the rows laid out report.
        func layOut(sizeFirst: Bool = true) {
            var y: CGFloat = 8
            var frames: [String: CGRect] = [:]
            let top = scroll.contentOffset.y - Self.margin
            let bottom = scroll.contentOffset.y + scroll.bounds.height + Self.margin
            for row in rows {
                let h = height(row)
                if y + h > top && y < bottom {
                    measured.insert(row.id)
                    frames[row.id] = CGRect(x: 12, y: y, width: 366, height: row.height)
                }
                y += height(row) + 2
            }
            // A row first laid out above changes what follows: lay them out again.
            y = 8
            for row in rows {
                if frames[row.id] != nil { frames[row.id] = CGRect(x: 12, y: y, width: 366, height: row.height) }
                y += height(row) + 2
            }
            let gone = reported.keys.filter { frames[$0] == nil }
            if sizeFirst { scroll.contentSize = CGSize(width: 390, height: y + 8) }
            for id in gone { tracker.removed(id) }
            for (id, frame) in frames.sorted(by: { $0.value.minY < $1.value.minY }) where reported[id] != frame {
                tracker.placed(id, frame)
            }
            if !sizeFirst { scroll.contentSize = CGSize(width: 390, height: y + 8) }
            reported = frames
        }

        /// Layout passes until nothing new is laid out.
        func settle() {
            for _ in 0..<12 {
                let before = measured.count
                layOut()
                if measured.count == before { break }
            }
        }

        /// Where a row is on screen.
        func onScreen(_ id: String) -> CGFloat {
            // Not laid out: far from where it showed, which fails the check.
            reported[id].map { $0.minY - scroll.contentOffset.y } ?? .greatestFiniteMagnitude
        }

        var end: CGFloat { scroll.contentSize.height + scroll.adjustedContentInset.bottom - scroll.bounds.height }

        /// The row at the middle of the screen.
        var middle: String {
            let y = scroll.contentOffset.y + scroll.bounds.height / 2
            return rows.first { (reported[$0.id]?.maxY ?? 0) > y && reported[$0.id] != nil }!.id
        }

        /// The reader drags up by `distance` a step at a time, rows above laid out
        /// as they near the screen; each step, what was under the finger moves only by the step.
        func drag(up distance: CGFloat, check: (String, CGFloat, CGFloat) -> Void) {
            scroll.touching = true
            var left = distance
            // A drag stops at the top, as the chat holds no more above.
            while left > 0, scroll.contentOffset.y > -scroll.adjustedContentInset.top {
                let step = min(left, 137.7, scroll.contentOffset.y + scroll.adjustedContentInset.top)
                left -= step
                let id = middle, before = onScreen(id)
                scroll.contentOffset.y -= step
                layOut()
                check(id, before + step, onScreen(id))
            }
            scroll.touching = false
            settle()
        }
    }

    /// A lazy chat opens at its very end, its last rows at their real heights.
    func testALazyChatOpensAtItsEnd() {
        let chat = LazyChat(rows: 300)
        XCTAssertEqual(chat.scroll.contentOffset.y, chat.end, accuracy: 1)
        XCTAssertTrue(chat.tracker.following)
        XCTAssertNotNil(chat.reported["m299"])
        XCTAssertNil(chat.reported["m0"], "rows far above are not laid out")
    }

    /// Scrolling up a lazy chat, rows above settle from their estimated heights,
    /// and what the reader reads stays under their finger, then in place at rest.
    func testScrollingUpALazyChatKeepsWhatShowsUnderTheFinger() {
        let chat = LazyChat(rows: 300)
        chat.drag(up: 6000) { id, expected, actual in
            XCTAssertEqual(actual, expected, accuracy: 1, "\(id) moved while rows above settled")
        }
        XCTAssertFalse(chat.tracker.following)
        let id = chat.middle, before = chat.onScreen(id)
        chat.settle()
        XCTAssertEqual(chat.onScreen(id), before, accuracy: 1)
    }

    /// The keyboard and the message box growing change the chat's height:
    /// following, it stays at its end; scrolled up, what shows stays put.
    func testTheKeyboardAndTheComposerKeepTheEndOrWhatShows() {
        let chat = LazyChat(rows: 300)
        // The keyboard shortens the scroll view; the message box below is the
        // chat's bottom inset, and ChatView follows when the bars change height.
        let keyboard = { (up: Bool) in
            chat.scroll.bounds = CGRect(origin: chat.scroll.bounds.origin, size: CGSize(width: 390, height: up ? 363.6 : 700))
            chat.settle()
        }
        let composer = { (inset: CGFloat) in
            chat.scroll.contentInset.bottom = inset
            if chat.tracker.following { chat.tracker.follow() }
            chat.settle()
        }
        for (step, change) in [("keyboard up", { keyboard(true) }), ("grew a line", { composer(22.3) }),
            ("grew more", { composer(66.9) }), ("sent", { composer(0) }), ("keyboard down", { keyboard(false) })] {
            change()
            XCTAssertEqual(chat.scroll.contentOffset.y, chat.end, accuracy: 1, step)
            XCTAssertTrue(chat.tracker.following, step)
        }
        chat.drag(up: 2500) { _, _, _ in }
        let id = chat.middle, before = chat.onScreen(id)
        keyboard(true)
        XCTAssertEqual(chat.onScreen(id), before, accuracy: 1, "keyboard up while scrolled up")
        composer(44.6)
        XCTAssertEqual(chat.onScreen(id), before, accuracy: 1, "composer grew while scrolled up")
        keyboard(false)
        XCTAssertEqual(chat.onScreen(id), before, accuracy: 1, "keyboard down while scrolled up")
        XCTAssertFalse(chat.tracker.following)
    }

    /// At its end, a lazy chat follows a new message, a growing one, and the
    /// keyboard coming up for a reply.
    func testALazyChatAtItsEndFollowsNewMessages() {
        let chat = LazyChat(rows: 300)
        chat.rows.append(("new", 240.6))
        chat.settle()
        XCTAssertEqual(chat.scroll.contentOffset.y, chat.end, accuracy: 1)
        chat.rows[chat.rows.count - 1].height += 180.4
        chat.layOut(sizeFirst: false)
        chat.settle()
        XCTAssertEqual(chat.scroll.contentOffset.y, chat.end, accuracy: 1)
        chat.scroll.contentInset.bottom = 336.4
        chat.rows.append(("reply", 120.2))
        chat.settle()
        XCTAssertEqual(chat.scroll.contentOffset.y, chat.end, accuracy: 1)
        XCTAssertTrue(chat.tracker.following)
    }

    /// Scrolled to a lazy chat's top, a page of older messages lays out above at
    /// estimated heights and what shows stays put, then as the reader scrolls on.
    func testOlderMessagesAboveALazyChatLeaveWhatShowsInPlace() {
        for sizeFirst in [true, false] {
            let chat = LazyChat(rows: 60)
            chat.drag(up: 20000) { _, _, _ in }
            XCTAssertTrue(chat.tracker.nearTop)
            let id = chat.middle, before = chat.onScreen(id)
            chat.tracker.growingAbove = true
            chat.rows.insert(contentsOf: (0..<50).map { ("older\($0)", 96.3 + CGFloat($0 % 3) * 140.1) }, at: 0)
            chat.layOut(sizeFirst: sizeFirst)
            chat.settle()
            chat.tracker.growingAbove = false
            XCTAssertEqual(chat.onScreen(id), before, accuracy: 1, "size first: \(sizeFirst)")
            XCTAssertFalse(chat.tracker.following)
            chat.drag(up: 3000) { id, expected, actual in
                XCTAssertEqual(actual, expected, accuracy: 1, "\(id) moved while older rows settled")
            }
        }
    }
}
