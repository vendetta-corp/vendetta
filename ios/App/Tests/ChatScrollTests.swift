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
}
