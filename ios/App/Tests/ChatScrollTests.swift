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
    /// Like UIKit on a 3x phone, an offset lands on a whole pixel. As on a phone,
    /// the offset stays as the content's size changes: isim's UIKit moves it to
    /// keep the end where it was, and Apple's sets it again, both from within the
    /// size's setter; that set is left out, unreported. It reports each set it
    /// makes and each size itself, once set: neither UIKit reports a set made
    /// through an override, which Swift calls directly, past KVO's, and Apple's
    /// would report the set it leaves out, whose observers' moves it then drops.
    class PixelScrollView: UIScrollView {
        private var sizing = false
        override class func automaticallyNotifiesObservers(forKey key: String) -> Bool {
            key == "contentSize" || key == "contentOffset" ? false : super.automaticallyNotifiesObservers(forKey: key)
        }
        override var contentSize: CGSize {
            get { super.contentSize }
            set {
                willChangeValue(for: \.contentSize)
                sizing = true
                super.contentSize = newValue
                sizing = false
                didChangeValue(for: \.contentSize)
            }
        }
        override var contentOffset: CGPoint {
            get { super.contentOffset }
            set {
                if sizing { return }
                sets += 1
                willChangeValue(for: \.contentOffset)
                super.contentOffset = CGPoint(x: newValue.x, y: pixels ? (newValue.y * 3).rounded() / 3 : newValue.y)
                didChangeValue(for: \.contentOffset)
                moved?()
            }
        }
        /// How many times the offset was set.
        var sets = 0
        /// After each set.
        var moved: (() -> Void)?
        /// Off, it keeps offsets exact, as isim does.
        var pixels = true
        /// An animated scroll's target, reached a frame at a time (`LazyChat.animate`).
        /// As on UIKit, setting the offset meanwhile does not end it.
        var animating: CGPoint?
        override func setContentOffset(_ offset: CGPoint, animated: Bool) {
            if animated { animating = offset } else { contentOffset = offset }
        }
        /// The reader's finger on it.
        var touching = false
        override var isDragging: Bool { touching }
    }

    /// As a phone's UIKit did in CI run 995: unless dragged, it sets the offset
    /// again as it sets the content's size, its observers reading the new size
    /// before the size's observers hear of it. isim's UIKit never does.
    final class OffsetFirstScrollView: PixelScrollView {
        private var pendingSize: CGSize?
        override var contentSize: CGSize {
            get { pendingSize ?? super.contentSize }
            set {
                if !isDragging {
                    pendingSize = newValue
                    contentOffset = contentOffset
                    pendingSize = nil
                }
                super.contentSize = newValue
            }
        }
    }

    /// A layout pass, as the tracker's `afterLayout` sees it: what it defers
    /// while the pass runs runs once the pass ends, in order; outside a pass, at once.
    @MainActor final class LayoutPass {
        private(set) var laying = false
        private var pending: [() -> Void] = []

        func run(_ work: @escaping () -> Void) {
            if laying { pending.append(work) } else { work() }
        }

        func begin() { laying = true }

        func end() {
            laying = false
            while !pending.isEmpty { pending.removeFirst()() }
        }
    }

    /// A chat's rows as SwiftUI lays them out, top to bottom, reported to the
    /// tracker as its rows report themselves; heights land between pixels.
    @MainActor final class Chat {
        let scroll: PixelScrollView
        let tracker = PullTracker()
        let pass = LayoutPass()
        var rows: [(id: String, height: CGFloat)]
        var reported: [String: CGRect] = [:]

        init(rows count: Int, offsetFirst: Bool = false) {
            let frame = CGRect(x: 0, y: 0, width: 390, height: 700)
            scroll = offsetFirst ? OffsetFirstScrollView(frame: frame) : PixelScrollView(frame: frame)
            rows = (0..<count).map { ("m\($0)", 90.4 + CGFloat($0 % 5) * 20.25) }
            tracker.afterLayout = { [pass] in pass.run($0) }
            tracker.attach(scroll)
            layOut()
            tracker.follow(settling: 0)
        }

        /// Lays the rows out again: the content's size first, as UIKit hears it, then
        /// each row whose place changed, or the other way round.
        func layOut(sizeFirst: Bool = true) {
            pass.begin()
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
            pass.end()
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
        tracker.afterLayout = { $0() }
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
        for (touching, offsetFirst) in [(false, false), (true, false), (false, true), (true, true)] {
            for sizeFirst in [true, false] {
                let chat = Chat(rows: 20, offsetFirst: offsetFirst)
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
                XCTAssertEqual(
                    chat.onScreen(id), before, accuracy: 1, "touching: \(touching), size first: \(sizeFirst), offset first: \(offsetFirst)")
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
        var estimate: CGFloat = 100
        /// How far past the screen rows are laid out.
        static let margin: CGFloat = 350
        /// Rows this far from the screen go back to estimated heights, as a lazy
        /// stack keeps the sizes of rows near what shows; nil keeps them all.
        var forgets: CGFloat?

        /// Like a phone's SwiftUI, the stack misses an offset set while it lays
        /// out the content (the tracker's size and row callbacks) and lays out the
        /// rows around the offset it last heard of (`seen`).
        var stale = false
        var seen: CGFloat = 0
        let pass = LayoutPass()
        /// Moved since the last layout pass began: the stack lays out again.
        private var moved = false

        init(
            rows count: Int, estimate: CGFloat = 100, forgets: CGFloat? = nil, pixels: Bool = true,
            heights: ((Int) -> CGFloat)? = nil, stale: Bool = false, movesInLayout: Bool = false
        ) {
            self.estimate = estimate
            self.forgets = forgets
            self.stale = stale
            scroll.pixels = pixels
            rows = (0..<count).map { ("m\($0)", heights?($0) ?? 90.4 + CGFloat($0 % 7) * 61.25) }
            scroll.moved = { [unowned self] in
                if !pass.laying {
                    seen = scroll.contentOffset.y
                    moved = true
                }
            }
            // `movesInLayout`: the tracker as it was, moving the view from inside the layout.
            tracker.afterLayout = movesInLayout ? { $0() } : { [pass] in pass.run($0) }
            // ChatView's ScrollViewProxy: SwiftUI scrolls there and knows where it is.
            tracker.reveal = { [unowned self] id in
                // It lays out the rows there, then puts the row where asked as they settle.
                for _ in 0..<5 {
                    if let id, let index = rows.firstIndex(where: { $0.id == id }) {
                        scroll.contentOffset.y = rows[..<index].reduce(8) { $0 + height($1) + 2 }
                    } else {
                        scroll.contentOffset.y = end
                    }
                    layOut()
                }
            }
            tracker.attach(scroll)
            settle()
            tracker.follow(settling: 0)
            settle()
        }

        func height(_ row: (id: String, height: CGFloat)) -> CGFloat {
            measured.contains(row.id) ? row.height : estimate
        }

        /// One layout pass: the rows near what shows are laid out at their real
        /// height, the content's size follows, and the rows laid out report.
        func layOut(sizeFirst: Bool = true) {
            pass.begin()
            moved = false
            defer { pass.end() }
            var y: CGFloat = 8
            var frames: [String: CGRect] = [:]
            tracker.holdsRows = !rows.isEmpty
            let origin = stale ? seen : scroll.contentOffset.y
            let top = origin - Self.margin
            let bottom = origin + scroll.bounds.height + Self.margin
            for row in rows {
                let h = height(row)
                if y + h > top && y < bottom {
                    measured.insert(row.id)
                    frames[row.id] = CGRect(x: 12, y: y, width: 366, height: row.height)
                } else if let forgets, y + h < top - forgets || y > bottom + forgets {
                    measured.remove(row.id)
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

        /// An animated scroll's frames, rows laid out at each, until it reaches
        /// the target it was given, then layout passes until nothing changes.
        func animate() {
            while let target = scroll.animating {
                let distance = target.y - scroll.contentOffset.y
                if abs(distance) <= 400 {
                    scroll.animating = nil
                    scroll.contentOffset.y = target.y
                } else {
                    scroll.contentOffset.y += distance > 0 ? 400 : -400
                }
                layOut()
            }
            settle()
        }

        /// Settles the chat as the app does after the jump button: the end again a few times.
        func settleJump() {
            for _ in 0..<3 {
                if tracker.following { tracker.keepEnd() }
                settle()
            }
        }

        /// The newest row shows at the bottom of the screen.
        var atEnd: Bool {
            guard let last = rows.last, let frame = reported[last.id] else { return false }
            let bottom = scroll.contentOffset.y + scroll.bounds.height - scroll.adjustedContentInset.bottom
            return abs(scroll.contentOffset.y - end) < 1 && abs(frame.maxY + 10 - bottom) < 1
        }

        /// Rows laid out fill the screen, but for the padding and spacing between them.
        var showsRows: Bool {
            let top = max(scroll.contentOffset.y + scroll.adjustedContentInset.top, 8)
            let bottom = min(
                scroll.contentOffset.y + scroll.bounds.height - scroll.adjustedContentInset.bottom,
                scroll.contentSize.height - 8)
            var y = top
            for frame in reported.values.sorted(by: { $0.minY < $1.minY }) where frame.maxY > y && frame.minY < bottom {
                if frame.minY > y + 2 { return false }
                y = frame.maxY
            }
            return y >= bottom - 2
        }

        /// SwiftUI opens the chat at its end itself (`defaultScrollAnchor`), knowing where it is.
        func opened() {
            for _ in 0..<10 where seen != scroll.contentOffset.y {
                seen = scroll.contentOffset.y
                settle()
            }
        }

        /// At rest: the tracker's check for a blank screen, then the layout that follows.
        func rest() {
            settle()
            tracker.verify()
            settle()
        }

        /// Layout passes until nothing new is laid out, and any animated scroll
        /// begun meanwhile run to its end.
        func settle() {
            for _ in 0..<12 {
                let before = measured.count
                layOut()
                if measured.count == before && !moved { break }
            }
            if scroll.animating != nil { animate() }
        }

        /// Where a row is on screen.
        func onScreen(_ id: String) -> CGFloat {
            // Not laid out: far from where it showed, which fails the check.
            reported[id].map { $0.minY - scroll.contentOffset.y } ?? .greatestFiniteMagnitude
        }

        var end: CGFloat { scroll.contentSize.height + scroll.adjustedContentInset.bottom - scroll.bounds.height }

        /// The row at the middle of the screen.
        var middle: String { middleRow! }
        var middleRow: String? {
            let y = scroll.contentOffset.y + scroll.bounds.height / 2
            return rows.first { (reported[$0.id]?.maxY ?? 0) > y && reported[$0.id] != nil }?.id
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
                let id = middleRow, before = id.map(onScreen)
                scroll.contentOffset.y -= step
                layOut()
                if let id, let before { check(id, before + step, onScreen(id)) }
            }
            scroll.touching = false
            settle()
        }
    }

    /// A chat opens on its newest messages holding about two screens of text,
    /// at least two, and grows by a few screens at a time from there.
    func testAChatOpensOnItsNewestScreensOfText() {
        let long = String(repeating: "A long Markdown reply. ", count: 90)
        let messages: [Message] = (0..<100).map { (n: Int) -> Message in
            let owner = n % 2 == 0
            return Message(id: String(n), topic: "t", from: owner ? .owner : .agent, ts: Int64(n), text: owner ? "Go on." : long)
        }
        XCTAssertEqual(ChatView.filling(messages, from: 0, text: ChatView.openingText), 3)
        XCTAssertEqual(ChatView.filling(messages, from: 3, text: ChatView.growingText), 8)
        // Short messages fill the screen in more of them; a chat of one shows it.
        let short: [Message] = (0..<100).map { (n: Int) -> Message in
            Message(id: String(n), topic: "t", from: .agent, ts: Int64(n), text: "ok")
        }
        XCTAssertEqual(ChatView.filling(short, from: 0, text: ChatView.openingText), 15)
        XCTAssertEqual(ChatView.filling(Array(short.prefix(1)), from: 0, text: ChatView.openingText), 2)
    }

    /// Unfolded, a turn draws a row for each of its responses: the chat opens
    /// on its newest messages, never on a window starting past all of them.
    func testAChatOfManyResponsesOpensOnItsNewestMessages() throws {
        // Long final replies: the opening holds two of them.
        let long = String(repeating: "A long final reply. ", count: 80)
        let turns = (1...6).map { (n: Int) -> String in
            #"{"id": "\#(n)", "topic": "t", "from": "agent", "ts": \#(n), "kind": "text", "format": "plain", "text": "\#(long)", "responses": ["Reading", "Editing", "Testing"]}"#
        }
        let snapshot = #"{"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [], "topics": [{"id": "t", "title": "t", "state": "idle", "master": false, "manager": false, "read": "0", "created_ms": 0, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false}], "messages": ["#
            + turns.joined(separator: ",") + #"], "root_read": "0", "queues": [], "older": []}"#
        var state = ChatState()
        _ = state.apply(try JSON.parse(snapshot))
        let messages = state.messages["t"] ?? []
        XCTAssertEqual(messages.count, 6)
        for fold in [false, true] {
            let options = { (rows: Int) in
                RowsOptions(rows: rows, showThinking: true, showToolCalls: true, foldResponses: fold)
            }
            let window = ChatView.opening(messages) { state.rowCount("t", from: $0, options(0)) }
            let shown = state.rows("t", options(window)).shown
            XCTAssertEqual(shown.last?.id, "6", "fold \(fold): window \(window)")
            XCTAssertEqual(Set(shown.map { $0.id.prefix { $0 != "~" } }), ["5", "6"], "fold \(fold): window \(window)")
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

    /// The jump button from far up lands on the newest message, shown, whether
    /// the rows on the way and at the end lay out taller or shorter than their
    /// estimate, on whole pixels or exact, and when the chat is placed short of
    /// its end once it lands, as a phone's SwiftUI does.
    func testJumpingToTheEndFromFarUpShowsTheNewestMessage() {
        for estimate: CGFloat in [100, 600] {
            for pixels in [true, false] {
                for nudged in [false, true] {
                    let label = "estimate \(estimate), pixels \(pixels), nudged \(nudged)"
                    let chat = LazyChat(rows: 300, estimate: estimate, forgets: 3000, pixels: pixels)
                    chat.drag(up: 1_000_000) { _, _, _ in }
                    XCTAssertFalse(chat.tracker.following, label)
                    XCTAssertNil(chat.reported["m299"], label)
                    chat.tracker.jumpToEnd()
                    chat.animate()
                    if nudged {
                        chat.scroll.contentOffset.y -= 200
                        chat.settle()
                    }
                    XCTAssertTrue(chat.tracker.following, label)
                    XCTAssertTrue(chat.atEnd, "\(label): offset \(chat.scroll.contentOffset.y), end \(chat.end)")
                    // A new message after it is followed.
                    chat.rows.append(("new", 180.3))
                    chat.settle()
                    XCTAssertTrue(chat.atEnd, "\(label): new message")
                }
            }
        }
    }

    /// From just above the end, the jump scrolls there, to the end as a message
    /// arriving on the way leaves it.
    func testJumpingToTheEndFromNearItLandsThere() {
        let chat = LazyChat(rows: 300, estimate: 600, forgets: 3000)
        chat.drag(up: 900) { _, _, _ in }
        XCTAssertFalse(chat.tracker.following)
        chat.tracker.jumpToEnd()
        XCTAssertNotNil(chat.scroll.animating, "near the end it scrolls there")
        chat.rows.append(("new", 300.7))
        chat.animate()
        XCTAssertTrue(chat.tracker.following)
        XCTAssertTrue(chat.atEnd, "offset \(chat.scroll.contentOffset.y), end \(chat.end)")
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

    /// The newest rows of a chat of long replies, as it opens on two screens of text.
    static func tall(_ n: Int) -> CGFloat { 640.3 + CGFloat(n % 3) * 410.6 }

    /// A chat opens on its newest messages and lays out more above while it
    /// stays at its end, as it does reopened and after it grew while closed.
    /// A phone's lazy stack misses an offset set while it lays out and lays out
    /// rows where the chat was: the tracker moved the view from inside the
    /// layout and the chat stood blank (builds 1.1.868 to 1.1.1045). It moves it
    /// once the layout ends: the chat shows its rows after every pass, its
    /// newest message at the end, with no check at rest.
    func testAnOpeningChatShowsItsNewestMessageAsRowsGrowAbove() {
        for movesInLayout in [true, false] {
            for opening in [2, 6] {
                for sizeFirst in [true, false] {
                    for pixels in [true, false] {
                        let label = "moves in layout \(movesInLayout), opening \(opening), size first \(sizeFirst), pixels \(pixels)"
                        let chat = LazyChat(
                            rows: opening, estimate: 300, pixels: pixels, heights: Self.tall, stale: true,
                            movesInLayout: movesInLayout)
                        chat.opened()
                        XCTAssertTrue(chat.atEnd, label)
                        chat.tracker.growingAbove = true
                        var blank = false
                        for batch in 0..<4 {
                            chat.rows.insert(
                                contentsOf: (0..<5).map { ("b\(batch)-\($0)", Self.tall($0 + batch)) }, at: 0)
                            chat.layOut(sizeFirst: sizeFirst)
                            chat.settle()
                            blank = blank || !chat.showsRows
                        }
                        chat.tracker.growingAbove = false
                        if movesInLayout {
                            XCTAssertTrue(blank, "\(label): the stand-in stack leaves the chat blank")
                            continue
                        }
                        XCTAssertFalse(blank, "\(label): blank, offset \(chat.scroll.contentOffset.y), end \(chat.end)")
                        XCTAssertTrue(chat.atEnd, "\(label): offset \(chat.scroll.contentOffset.y), end \(chat.end)")
                        XCTAssertTrue(chat.tracker.following, label)
                    }
                }
            }
        }
    }

    /// Back from the background, the screen and the bars change size and the chat's
    /// rows are read again: it shows its newest message throughout.
    func testAChatBackFromTheBackgroundShowsItsNewestMessage() {
        for movesInLayout in [true, false] {
            let label = "moves in layout \(movesInLayout)"
            let chat = LazyChat(rows: 40, estimate: 300, heights: Self.tall, stale: true, movesInLayout: movesInLayout)
            chat.opened()
            XCTAssertTrue(chat.atEnd, label)
            var blank = false
            let step = { (change: () -> Void) in
                change()
                chat.settle()
                blank = blank || !chat.showsRows
            }
            step { chat.scroll.bounds = CGRect(origin: chat.scroll.bounds.origin, size: CGSize(width: 390, height: 640)) }
            step { chat.scroll.contentInset.bottom = 48.3 }
            step { chat.scroll.bounds = CGRect(origin: chat.scroll.bounds.origin, size: CGSize(width: 390, height: 700)) }
            // The newest messages again, and older ones than before above them.
            step {
                chat.rows.removeFirst(10)
                chat.rows.append(("new", Self.tall(1)))
                chat.layOut()
            }
            step {
                chat.rows.insert(contentsOf: (0..<30).map { ("older\($0)", Self.tall($0)) }, at: 0)
                chat.layOut(sizeFirst: false)
            }
            if movesInLayout {
                XCTAssertTrue(blank, "the stand-in stack leaves the chat blank")
                continue
            }
            XCTAssertFalse(blank, "blank, offset \(chat.scroll.contentOffset.y), end \(chat.end)")
            XCTAssertTrue(chat.atEnd, "offset \(chat.scroll.contentOffset.y), end \(chat.end)")
        }
    }

    /// Scrolled up to the top, older messages lay out above: the chat shows the
    /// row read before, where it was.
    func testOlderMessagesAboveNeverLeaveAScrolledUpChatBlank() {
        for movesInLayout in [true, false] {
            let chat = LazyChat(rows: 30, estimate: 300, heights: Self.tall, stale: true, movesInLayout: movesInLayout)
            chat.opened()
            chat.drag(up: 1_000_000) { _, _, _ in }
            XCTAssertFalse(chat.tracker.following)
            let id = chat.tracker.anchor!.id, before = chat.onScreen(id)
            chat.tracker.growingAbove = true
            chat.rows.insert(contentsOf: (0..<40).map { ("older\($0)", Self.tall($0)) }, at: 0)
            chat.layOut()
            chat.settle()
            chat.tracker.growingAbove = false
            if movesInLayout {
                XCTAssertFalse(chat.showsRows, "the stand-in stack leaves the chat blank")
                continue
            }
            XCTAssertTrue(chat.showsRows, "blank, offset \(chat.scroll.contentOffset.y)")
            XCTAssertEqual(chat.onScreen(id), before, accuracy: 1, "the row read before")
            XCTAssertFalse(chat.tracker.following)
        }
    }

    /// A new turn's rows under the last turn's responses folded into one.
    static let newTurn: [(id: String, height: CGFloat)] = [("folded", 44.3), ("prompt", 60.6), ("working", 30.2)]

    /// A new turn folds the last turn's responses into one row, and the content
    /// shrinks by screens. A phone's lazy stack missed the new end set while it
    /// laid out and laid out rows around the old one, past the content: it
    /// dropped every row (build 1.1.904). The chat shows its newest message.
    func testAChatWhoseResponsesFoldShowsItsNewestMessage() {
        for movesInLayout in [true, false] {
            for sizeFirst in [true, false] {
                let label = "moves in layout \(movesInLayout), size first \(sizeFirst)"
                let chat = LazyChat(rows: 40, estimate: 300, heights: Self.tall, stale: true, movesInLayout: movesInLayout)
                chat.opened()
                XCTAssertTrue(chat.atEnd)
                chat.rows.removeLast(8)
                chat.rows.append(contentsOf: Self.newTurn)
                chat.layOut(sizeFirst: sizeFirst)
                chat.settle()
                if movesInLayout {
                    XCTAssertTrue(chat.reported.isEmpty, "\(label): the stand-in stack drops every row")
                    continue
                }
                XCTAssertTrue(chat.showsRows, "\(label): blank, offset \(chat.scroll.contentOffset.y), end \(chat.end)")
                XCTAssertTrue(chat.atEnd, "\(label): offset \(chat.scroll.contentOffset.y), end \(chat.end)")
                XCTAssertTrue(chat.tracker.following, label)
            }
        }
    }

    /// Scrolled up just above the end, the rows read fold away under a new
    /// turn and the offset stays past the content's new end, as UIKit leaves
    /// it: the chat shows rows.
    func testFoldedRowsUnderAScrolledUpReaderNeverLeaveItBlank() {
        for movesInLayout in [true, false] {
            let chat = LazyChat(rows: 40, estimate: 300, heights: Self.tall, stale: true, movesInLayout: movesInLayout)
            chat.opened()
            chat.drag(up: 400) { _, _, _ in }
            XCTAssertFalse(chat.tracker.following)
            chat.rows.removeLast(8)
            chat.rows.append(contentsOf: Self.newTurn)
            chat.layOut()
            chat.settle()
            if movesInLayout {
                XCTAssertTrue(chat.reported.isEmpty, "the stand-in stack drops every row")
                continue
            }
            XCTAssertTrue(chat.showsRows, "blank, offset \(chat.scroll.contentOffset.y), end \(chat.end)")
        }
    }

    /// The stack lays out no row at all where the chat is, though it has rows:
    /// the screen is blank, and at rest it shows its newest message.
    func testAChatWithNoRowLaidOutShowsItsNewestMessage() {
        let chat = LazyChat(rows: 40, estimate: 300, heights: Self.tall, stale: true)
        chat.opened()
        chat.seen = chat.scroll.contentSize.height * 3
        chat.layOut()
        XCTAssertTrue(chat.reported.isEmpty, "the stand-in stack drops every row")
        XCTAssertTrue(chat.tracker.blank())
        chat.rest()
        XCTAssertTrue(chat.showsRows, "blank, offset \(chat.scroll.contentOffset.y), end \(chat.end)")
        XCTAssertTrue(chat.atEnd)
    }

    /// The stack lays out no row where the chat is and a reveal does not move it,
    /// as on a phone whose lazy stack lost track of the offset (#215): the chat
    /// builds its list anew, once, and shows its newest message.
    func testABlankChatARevealDoesNotFixIsRebuilt() {
        let chat = LazyChat(rows: 40, estimate: 300, heights: Self.tall, stale: true)
        chat.opened()
        // Its stack hears of no move: neither a reveal nor the tracker's own fix it.
        chat.tracker.reveal = { _ in }
        chat.scroll.moved = {}
        var rebuilt = 0
        // ChatView's new list: a stack that knows where the chat is.
        chat.tracker.rebuild = { [unowned chat] in
            rebuilt += 1
            chat.seen = chat.scroll.contentOffset.y
        }
        chat.seen = chat.scroll.contentSize.height * 3
        chat.layOut()
        XCTAssertTrue(chat.tracker.blank())
        chat.rest()
        XCTAssertEqual(rebuilt, 0, "a reveal first")
        chat.rest()
        XCTAssertEqual(rebuilt, 1)
        XCTAssertTrue(chat.showsRows, "blank, offset \(chat.scroll.contentOffset.y), end \(chat.end)")
        XCTAssertTrue(chat.atEnd)
        // Blank again at once: no second rebuild before `rebuildEvery`.
        chat.seen = chat.scroll.contentSize.height * 3
        chat.layOut()
        for _ in 0..<4 { chat.rest() }
        XCTAssertEqual(rebuilt, 1)
    }

    /// The rows always laid out start at the first sent when the chat opened.
    func testTheNewestRowsAreAlwaysLaidOutFromTheOpening() {
        let rows = (0..<6).map { ChatRow.message(Message(id: "\($0)", topic: "t", from: .agent, ts: Int64($0 * 10), text: "")) }
        XCTAssertEqual(ChatView.eagerStart(rows, from: nil), 0)
        XCTAssertEqual(ChatView.eagerStart(rows, from: 30), 3)
        XCTAssertEqual(ChatView.eagerStart(rows, from: 25), 3)
        XCTAssertEqual(ChatView.eagerStart(rows, from: 0), 0)
        XCTAssertEqual(ChatView.eagerStart(rows, from: 99), 6)
    }

    /// A short chat's rows are all laid out lazily, a longer one's newest together.
    func testAShortChatLaysOutNoRowsTogether() {
        let rows = { (count: Int) in
            (0..<count).map { ChatRow.message(Message(id: "\($0)", topic: "t", from: .agent, ts: Int64($0 * 10), text: "")) }
        }
        XCTAssertEqual(ChatView.eagerIndex(rows(ChatView.eagerFew), from: 0), ChatView.eagerFew)
        XCTAssertEqual(ChatView.eagerIndex(rows(ChatView.eagerFew + 1), from: 0), 0)
        XCTAssertEqual(ChatView.eagerIndex(rows(12), from: 30), 3)
    }

    /// A chat with no messages shows its placeholder, not rows: it is not blank.
    func testAnEmptyChatIsNotBlank() {
        let chat = LazyChat(rows: 0)
        let offset = chat.scroll.contentOffset.y
        XCTAssertFalse(chat.tracker.blank())
        chat.rest()
        XCTAssertEqual(chat.scroll.contentOffset.y, offset, accuracy: 0.5)
    }

    /// A chat that shows its rows is left alone.
    func testAChatThatShowsItsRowsIsNotMoved() {
        let chat = LazyChat(rows: 300)
        chat.drag(up: 5000) { _, _, _ in }
        let offset = chat.scroll.contentOffset.y
        XCTAssertFalse(chat.tracker.blank())
        chat.rest()
        XCTAssertEqual(chat.scroll.contentOffset.y, offset, accuracy: 0.5)
        XCTAssertFalse(chat.tracker.following)
    }

    /// Scrolled up in a busy chat, rows that show are missing from the tracker's books, as
    /// rows a lazy stack laid out again without reporting: a check at rest never takes the
    /// reader to the end, never builds a new list (which closes a photo opened from a row),
    /// and leaves what shows where it is.
    func testScrolledUpABlankCheckNeverMovesTheReader() {
        let chat = LazyChat(rows: 300)
        var rebuilt = 0
        chat.tracker.rebuild = { rebuilt += 1 }
        chat.drag(up: 5000) { _, _, _ in }
        XCTAssertFalse(chat.tracker.following)
        let offset = chat.scroll.contentOffset.y
        let top = offset + chat.scroll.adjustedContentInset.top
        let bottom = offset + chat.scroll.bounds.height
        // The rows that show leave the books; the stand-in stack still has them laid out.
        for (id, frame) in chat.reported where frame.maxY > top && frame.minY < bottom { chat.tracker.removed(id) }
        XCTAssertTrue(chat.tracker.blank(), "the check sees a gap")
        for _ in 0..<6 { chat.rest() }
        XCTAssertEqual(chat.scroll.contentOffset.y, offset, accuracy: 0.5)
        XCTAssertFalse(chat.tracker.following)
        XCTAssertEqual(rebuilt, 0)
    }

    /// A photo opened from a row covers the chat full screen: UIKit takes the chat out of
    /// its window and SwiftUI says every row left. Nothing moves or is rebuilt under the
    /// viewer, scrolled up or following, and once it closes the chat is where it was.
    func testAFullScreenPhotoLeavesTheChatAsItWas() {
        for scrolledUp in [true, false] {
            let chat = LazyChat(rows: 300)
            var rebuilt = 0
            chat.tracker.rebuild = { rebuilt += 1 }
            if scrolledUp { chat.drag(up: 5000) { _, _, _ in } }
            let offset = chat.scroll.contentOffset.y
            chat.tracker.covered = true
            // Laid out where they were, they report no new place when they show again.
            for id in chat.reported.keys { chat.tracker.removed(id) }
            for _ in 0..<6 { chat.rest() }
            XCTAssertEqual(chat.scroll.contentOffset.y, offset, accuracy: 0.5, "scrolled up \(scrolledUp)")
            XCTAssertEqual(rebuilt, 0, "scrolled up \(scrolledUp)")
            chat.tracker.covered = false
            XCTAssertFalse(chat.tracker.blank(), "scrolled up \(scrolledUp)")
            for _ in 0..<6 { chat.rest() }
            XCTAssertEqual(chat.scroll.contentOffset.y, offset, accuracy: 0.5, "scrolled up \(scrolledUp)")
            XCTAssertEqual(chat.tracker.following, !scrolledUp)
            XCTAssertEqual(rebuilt, 0, "scrolled up \(scrolledUp)")
        }
    }

    /// A new newest message takes the chat to its end only while it follows, or when this
    /// device sent it; owner messages from elsewhere, as a busy Master chat gets, do not.
    func testOnlyThisDevicesSendTakesAScrolledUpChatToItsEnd() {
        let sent = Message(id: "local-c1", topic: "t", from: .owner, ts: 1, text: "hi")
        let relayed = Message(id: "41", topic: "t", from: .owner, ts: 2, text: "from a teammate")
        let reply = Message(id: "42", topic: "t", from: .agent, ts: 3, text: "on it")
        XCTAssertTrue(ChatView.follows(sent, following: false))
        XCTAssertFalse(ChatView.follows(relayed, following: false))
        XCTAssertFalse(ChatView.follows(reply, following: false))
        XCTAssertTrue(ChatView.follows(relayed, following: true))
        XCTAssertTrue(ChatView.follows(reply, following: true))
    }
}
