import VendettaKit
import SwiftUI
import UIKit
import XCTest

@testable import Vendetta

/// The chat's list as UIKit lays it out (`ChatScroll`, `ChatLayout`), in a window of
/// its own: entries whose heights the test sets, measured as the list measures them.
@MainActor
final class ChatScrollTests: XCTestCase {
    @MainActor final class Chat {
        let scroll: ChatScroll
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let view: ChatCollectionView
        /// Each entry's height as it draws, by ID, in order.
        private(set) var heights: [(id: String, height: CGFloat)] = []
        /// Entries that draw text instead, wrapped at the list's width.
        var texts: [String: String] = [:]
        /// Each entry's revision, 0 unless set.
        var revisions: [String: UInt64] = [:]
        /// Entries that ask something that takes an answer.
        var asks: Set<String> = []
        var environment = EnvironmentValues()
        var insets = EdgeInsets(top: 100, leading: 0, bottom: 90, trailing: 0)
        /// Each time the chat came to rest at its end.
        var restedAtEnd = 0

        /// A chat of its own heights, unless given a cache another chat shares.
        init(rows: Int, cache: RowHeightCache = RowHeightCache(), height: (Int) -> CGFloat = { 80 + CGFloat($0 % 5) * 40 }) {
            scroll = ChatScroll(cache: cache)
            view = scroll.make()
            let host = UIViewController()
            window.rootViewController = host
            window.isHidden = false
            view.frame = window.bounds
            host.view.addSubview(view)
            scroll.restedAtEnd = { [weak self] in self?.restedAtEnd += 1 }
            heights = (0..<rows).map { ("m\($0)", height($0)) }
            scroll.holdsRows = rows > 0
            scroll.follow()
            update()
        }

        /// The list takes the entries as they now draw, and lays them out.
        func update(settling: Bool = true) {
            let items = heights.map { entry in
                ChatItem(
                    id: entry.id, revision: revisions[entry.id] ?? 0, look: .line(texts[entry.id].map { "t \($0)" } ?? "h \(entry.height)"),
                    asks: asks.contains(entry.id))
            }
            scroll.update(items: items, insets: insets, environment: environment) { [unowned self] item in
                guard case .line(let line) = item.look else { return AnyView(EmptyView()) }
                if line.hasPrefix("t ") { return AnyView(Text(line.dropFirst(2)).padding(12).frame(maxWidth: .infinity, alignment: .leading)) }
                guard let height = Double(line.dropFirst(2)) else { return AnyView(EmptyView()) }
                guard item.asks else { return AnyView(Color.red.frame(height: height)) }
                return AnyView(
                    Color.red.frame(height: height)
                        .overlay(alignment: .bottom) { ChatAnswers(request: item.id) { Color.blue.frame(height: 44) } }
                        .coordinateSpace(.named(CardSpace.name))
                        .environment(\.chatRowID, item.id).environment(\.chatScroll, self.scroll))
            }
            if settling { settle() }
        }

        /// Measures the entries queued ahead within the look-ahead window, turn by turn.
        func measureAhead() {
            // Wait past the scroll rest delay so off-screen pre-measuring is active.
            RunLoop.main.run(until: Date().addingTimeInterval(ChatScroll.premeasureRest + ChatScroll.appearRest + 0.03))
            var turns = 0
            while scroll.premeasure() { turns += 1 }
            XCTAssertLessThan(turns, 10_000)
            settle()
        }

        /// Layout passes, and what self-sizing they bring, until nothing moves.
        func settle() {
            for _ in 0..<4 {
                view.layoutIfNeeded()
                RunLoop.main.run(until: Date().addingTimeInterval(0.01))
            }
        }

        /// Waits until the answers of `row` are in sight, two seconds at most.
        func seen(_ row: String) -> Bool {
            let end = Date().addingTimeInterval(2)
            while !scroll.asksInSight.contains(row), Date() < end { settle() }
            return scroll.asksInSight.contains(row)
        }

        func append(_ count: Int, height: CGFloat = 100, settling: Bool = true) {
            let start = heights.count
            heights += (0..<count).map { ("n\(start + $0)", height) }
            update(settling: settling)
        }

        func append(_ id: String, height: CGFloat) {
            heights.append((id, height))
            update()
        }

        func prepend(_ count: Int, height: CGFloat = 140, settling: Bool = true) {
            heights = (0..<count).map { ("o\($0)-\(heights.count)", height) } + heights
            update(settling: settling)
        }

        func replaceTop(with entries: [(id: String, height: CGFloat)], removing ids: Set<String>) {
            heights = entries + heights.filter { !ids.contains($0.id) }
            update()
        }

        func resize(_ id: String, to height: CGFloat, settling: Bool = true) {
            guard let index = heights.firstIndex(where: { $0.id == id }) else { return XCTFail("no \(id)") }
            heights[index].height = height
            update(settling: settling)
        }

        func remove(_ ids: Set<String>) {
            heights.removeAll { ids.contains($0.id) }
            update()
        }

        var offset: CGFloat { view.contentOffset.y }
        var end: CGFloat { scroll.end }
        var top: CGFloat { view.contentOffset.y + view.adjustedContentInset.top }
        var bottom: CGFloat { view.contentOffset.y + view.bounds.height - view.adjustedContentInset.bottom }

        /// The reader drags the chat to `offset` and lets go there.
        func drag(to offset: CGFloat) {
            scroll.scrollViewWillBeginDragging(view)
            view.contentOffset.y = offset
            scroll.scrollViewDidEndDragging(view, willDecelerate: false)
            settle()
        }

        func drag(up distance: CGFloat) { drag(to: max(offset - distance, -view.adjustedContentInset.top)) }

        /// The reader flicks the chat to `offset`, a step a frame, as UIKit draws each:
        /// it prepares cells ahead of the scroll (prefetching) between frames. Each frame
        /// shows what `frame` checks.
        func flick(to offset: CGFloat, step: CGFloat = 120, frame: (() -> Void)? = nil) {
            scroll.scrollViewWillBeginDragging(view)
            var frames = 0
            while abs(self.offset - offset) > 0.5, frames < 1_000 {
                frames += 1
                view.contentOffset.y = self.offset > offset ? max(self.offset - step, offset) : min(self.offset + step, offset)
                view.layoutIfNeeded()
                frame?()
                RunLoop.main.run(until: Date().addingTimeInterval(1.0 / 60))
            }
            scroll.scrollViewDidEndDragging(view, willDecelerate: false)
            settle()
        }

        /// Where an entry shows on screen, from the top of the list's frame.
        func screenY(_ id: String) -> CGFloat? { scroll.layout.frame(of: id).map { $0.minY - offset } }

        /// The first entry that shows, at least partly.
        var firstShown: String? {
            scroll.layout.first(below: top).map { scroll.layout.ids[$0] }
        }

        /// Whether cells cover what shows, from the top of what shows (or the content's) to its bottom.
        var covered: Bool {
            let cells = view.visibleCells.map(\.frame).sorted { $0.minY < $1.minY }
            guard !cells.isEmpty else { return heights.isEmpty }
            var y = max(top, cells[0].minY)
            let bottom = min(bottom, view.contentSize.height - ChatLayout.padding)
            for frame in cells where frame.maxY > y && frame.minY < bottom {
                if frame.minY > y + ChatLayout.spacing + 0.5 { return false }
                y = frame.maxY
            }
            // The spacing between two cells may fall on the bottom edge, as on the top.
            return y >= bottom - ChatLayout.spacing - 0.5
        }

        /// The newest entry shows, its bottom above the bars below.
        var showsNewest: Bool {
            guard let last = heights.last, let frame = scroll.layout.frame(of: last.id) else { return true }
            return frame.maxY <= bottom + 0.5 && frame.maxY > top
        }
    }

    private func scale(_ view: UIView) -> CGFloat { view.traitCollection.displayScale > 0 ? view.traitCollection.displayScale : 3 }

    // MARK: Opening and following

    /// A chat opens at its very end, its newest rows at their real heights, those far above never laid out.
    func testAChatOpensAtItsEnd() {
        let chat = Chat(rows: 300)
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
        XCTAssertTrue(chat.scroll.following)
        XCTAssertTrue(chat.showsNewest)
        XCTAssertTrue(chat.covered)
        XCTAssertEqual(chat.scroll.layout.frame(of: "m299")?.height, 80 + 4 * 40)
        XCTAssertNil(chat.view.visibleCells.first { ($0 as? ChatCell)?.id == "m0" }, "rows far above are not laid out")
    }

    /// A following chat rests on a whole pixel at its end, whatever heights the rows have.
    func testAFollowingChatSettlesAtAnEndBetweenPixels() {
        let chat = Chat(rows: 40) { 50.3 + CGFloat($0) * 0.37 }
        let pixel = 1 / scale(chat.view)
        XCTAssertEqual(chat.offset, chat.end, accuracy: pixel)
        chat.append(1, height: 33.33)
        XCTAssertEqual(chat.offset, chat.end, accuracy: pixel)
        XCTAssertTrue(chat.showsNewest)
    }

    /// A chat shorter than the screen sits at its bottom, above the bars, and does not move.
    func testAShortChatSitsAtTheBottom() {
        let chat = Chat(rows: 2) { _ in 100 }
        guard let last = chat.scroll.layout.frame(of: "m1") else { return XCTFail() }
        XCTAssertEqual(last.maxY + ChatLayout.padding, chat.bottom, accuracy: 0.5)
        XCTAssertTrue(chat.scroll.layout.fits)
    }

    /// A chat with no messages shows its placeholder: nothing moves.
    func testAnEmptyChatStaysPut() {
        let chat = Chat(rows: 0)
        let offset = chat.offset
        chat.update()
        XCTAssertEqual(chat.offset, offset, accuracy: 0.5)
        XCTAssertTrue(chat.covered)
    }

    /// At the end, the chat follows each new message.
    func testAtTheEndTheChatFollows() {
        let chat = Chat(rows: 60)
        for _ in 0..<5 {
            chat.append(1, height: 220)
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
            XCTAssertTrue(chat.showsNewest)
        }
    }

    /// A reply growing as it streams keeps its end in view while the reader follows.
    func testAFollowingChatKeepsAGrowingReplyInView() {
        let chat = Chat(rows: 60)
        for height in stride(from: 100, through: 1200, by: 110) {
            chat.resize("m59", to: CGFloat(height))
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
            XCTAssertTrue(chat.covered)
        }
    }

    /// A few points short of the end, letting go still follows.
    func testAFewPointsShortOfTheEndStillFollows() {
        let chat = Chat(rows: 60)
        chat.drag(to: chat.end - 10)
        XCTAssertTrue(chat.scroll.following)
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
        chat.append(1)
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
    }

    /// Rows above settling to heights other than their estimates as the chat opens
    /// never move a following chat off its end.
    func testAnOpeningChatShowsItsNewestMessageAsRowsGrowAbove() {
        let chat = Chat(rows: 120)
        for n in stride(from: 100, to: 120, by: 3) { chat.resize("m\(n)", to: 400) }
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
        XCTAssertTrue(chat.showsNewest)
        XCTAssertTrue(chat.covered)
    }

    /// The keyboard and the composer change the bars' height: a following chat keeps its
    /// end above them; a scrolled-up one keeps what shows at the top of the screen.
    func testTheKeyboardAndTheComposerKeepTheEndOrWhatShows() {
        let chat = Chat(rows: 100)
        for bottom: CGFloat in [400, 120, 90] {
            chat.insets.bottom = bottom
            chat.update()
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "bars \(bottom)")
            XCTAssertTrue(chat.showsNewest, "bars \(bottom)")
        }
        chat.drag(up: 3000)
        XCTAssertFalse(chat.scroll.following)
        let shown = chat.firstShown!
        let place = chat.screenY(shown)!
        for bottom: CGFloat in [400, 90] {
            chat.insets.bottom = bottom
            chat.update()
            XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5, "bars \(bottom)")
        }
    }

    /// A frame change, as a rotation or a split window, keeps a following chat at its end:
    /// shorter, taller, wider and back, each shown at its end in the pass that lays it out.
    func testANewFrameKeepsTheEnd() {
        let chat = Chat(rows: 80)
        for frame in [
            CGRect(x: 0, y: 0, width: 390, height: 500), chat.window.bounds, CGRect(x: 0, y: 0, width: 844, height: 390),
            CGRect(x: 0, y: 0, width: 600, height: 700), chat.window.bounds,
        ] {
            chat.view.frame = frame
            chat.view.layoutIfNeeded()
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "\(frame.size) as it lays out")
            chat.settle()
            XCTAssertTrue(chat.scroll.following, "\(frame.size)")
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "\(frame.size)")
            XCTAssertTrue(chat.showsNewest, "\(frame.size)")
            XCTAssertTrue(chat.covered, "\(frame.size)")
            XCTAssertEqual(chat.scroll.staleShown, 0, "\(frame.size)")
        }
        chat.append(2, height: 300)
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "still following after the frames")
    }

    /// A frame change of a scrolled-up chat leaves it scrolled up, not following.
    func testANewFrameLeavesAScrolledUpChatThere() {
        let chat = Chat(rows: 80)
        chat.drag(up: 3000)
        XCTAssertFalse(chat.scroll.following)
        for frame in [CGRect(x: 0, y: 0, width: 390, height: 500), chat.window.bounds] {
            chat.view.frame = frame
            chat.settle()
            XCTAssertFalse(chat.scroll.following, "\(frame.size)")
            XCTAssertLessThan(chat.offset, chat.end - 1000, "\(frame.size)")
            XCTAssertTrue(chat.covered, "\(frame.size)")
        }
    }

    // MARK: Scrolled up

    /// Scrolled up, a new message below leaves what shows in place, and the chat doesn't follow.
    func testScrolledUpANewMessageLeavesWhatShowsInPlace() {
        let chat = Chat(rows: 100)
        chat.drag(up: 4000)
        let shown = chat.firstShown!, place = chat.screenY(shown)!
        chat.append(3, height: 500)
        XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5)
        XCTAssertFalse(chat.scroll.following)
    }

    /// Scrolled up, the newest message growing below leaves what shows in place.
    func testScrolledUpAGrowingMessageLeavesWhatShowsInPlace() {
        let chat = Chat(rows: 100)
        chat.drag(up: 4000)
        let shown = chat.firstShown!, place = chat.screenY(shown)!
        for height in stride(from: 200, through: 2000, by: 300) {
            chat.resize("m99", to: CGFloat(height))
            XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5)
        }
    }

    /// A card opened in a row waits for its new height to reveal it; the reader taking hold of the list
    /// ends that wait, and so does the reveal itself.
    func testARevealEndsWhenTheReaderTakesHoldAndOnceItHasScrolled() {
        /// A chat scrolled up, the row near its screen's bottom that a card opens in, its height, and where it
        /// stands on the screen: the offset also counts the rows above, whose heights are still being measured.
        func scrolledUp() -> (Chat, String, CGFloat, CGFloat) {
            let chat = Chat(rows: 100)
            chat.drag(up: 4000)
            let row = chat.scroll.layout.ids[chat.scroll.layout.first(below: chat.bottom - 300)!]
            return (chat, row, chat.scroll.layout.frame(of: row)!.height, chat.screenY(row)!)
        }
        // Without a reveal, a row growing stays where it is.
        let (plain, plainRow, plainHeight, plainPlace) = scrolledUp()
        plain.resize(plainRow, to: plainHeight + 1200)
        RunLoop.main.run(until: Date().addingTimeInterval(0.5))
        XCTAssertEqual(plain.screenY(plainRow)!, plainPlace, accuracy: 0.5)

        // The reader takes hold while it waits: the row growing afterwards is not revealed.
        let (held, heldRow, heldHeight, heldPlace) = scrolledUp()
        held.scroll.reveal(under: RowLine(row: heldRow))
        XCTAssertNotNil(held.scroll.revealing, "the row still fits: the reveal waits for its height")
        held.scroll.scrollViewWillBeginDragging(held.view)
        XCTAssertNil(held.scroll.revealing)
        held.resize(heldRow, to: heldHeight + 1200)
        RunLoop.main.run(until: Date().addingTimeInterval(0.5))
        XCTAssertEqual(held.screenY(heldRow)!, heldPlace, accuracy: 0.5)

        // Waiting, the row grows below the screen: it scrolls into view once and the reveal ends.
        let (waiting, waitingRow, waitingHeight, waitingPlace) = scrolledUp()
        waiting.scroll.reveal(under: RowLine(row: waitingRow))
        waiting.resize(waitingRow, to: waitingHeight + 1200)
        RunLoop.main.run(until: Date().addingTimeInterval(0.5))
        XCTAssertLessThan(waiting.screenY(waitingRow)!, waitingPlace - 100)
        XCTAssertNil(waiting.scroll.revealing)
        XCTAssertLessThanOrEqual(ChatScroll.revealWait, 10)
    }

    /// Scrolled up, a row above what shows changing height leaves what shows in place.
    func testScrolledUpAnEditAboveLeavesWhatShowsInPlace() {
        let chat = Chat(rows: 100)
        chat.drag(up: 4000)
        let shown = chat.firstShown!, place = chat.screenY(shown)!
        let index = chat.scroll.layout.index[shown]!
        chat.resize("m\(index - 2)", to: 700)
        XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5)
        chat.resize("m\(index - 1)", to: 30)
        XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5)
    }

    /// Scrolled up, a card and rows changing above and below at once leave what shows in place.
    func testScrolledUpACardAndRowsAboveLeaveWhatShowsInPlace() {
        let chat = Chat(rows: 100)
        chat.drag(up: 4000)
        let shown = chat.firstShown!, place = chat.screenY(shown)!
        let index = chat.scroll.layout.index[shown]!
        chat.resize("m\(index - 3)", to: 500)
        chat.remove(["m\(index - 5)"])
        chat.append(2)
        chat.resize("m\(index + 1)", to: 420)
        XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5)
        XCTAssertTrue(chat.covered)
    }

    /// The entry at the top gone as older ones load, as a line of tool calls that counts those before it too: the next
    /// one holds the place. What says that they load never holds it.
    func testOlderEntriesThatReplaceTheTopOneLeaveWhatShowsInPlace() {
        let chat = Chat(rows: 60)
        chat.replaceTop(with: [(ChatScroll.older, 44), ("calls-1", 60)], removing: [])
        chat.drag(to: -chat.view.adjustedContentInset.top)
        XCTAssertEqual(chat.firstShown, ChatScroll.older)
        let place = chat.screenY("m0")!
        chat.replaceTop(with: [(ChatScroll.older, 44)] + (0..<40).map { ("o\($0)", 140) } + [("calls-0", 90)], removing: [ChatScroll.older, "calls-1"])
        XCTAssertEqual(chat.screenY("m0")!, place, accuracy: 0.5)
        XCTAssertTrue(chat.covered)
    }

    /// Older messages loaded above a reader at the top leave what shows where it is, never blank.
    func testOlderMessagesLoadedAtTheTopLeaveWhatShowsInPlace() {
        let chat = Chat(rows: 30)
        chat.drag(to: -chat.view.adjustedContentInset.top)
        XCTAssertTrue(chat.scroll.nearTop)
        let shown = chat.firstShown!, place = chat.screenY(shown)!
        for _ in 0..<3 {
            chat.prepend(50, settling: false)
            // As the list takes them, before another pass: cells where the reader is.
            XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5)
            XCTAssertTrue(chat.covered, "as the rows arrive")
            chat.settle()
            XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5)
            XCTAssertTrue(chat.covered)
        }
        XCTAssertFalse(chat.scroll.following)
    }

    /// Scrolling up through rows whose estimated heights are wrong, they settle as they
    /// show and what the reader reads stays where it is on screen. Each frame of the scroll
    /// shows cells over all of what shows at the heights the list placed them at: rows
    /// measured as they come in are placed again in the same pass.
    func testScrollingUpKeepsWhatShowsAsRowsAboveSettle() {
        let chat = Chat(rows: 300) { $0 % 7 == 0 ? 900 : 60 }
        for step in 0..<12 {
            chat.scroll.scrollViewWillBeginDragging(chat.view)
            chat.view.contentOffset.y = max(chat.offset - 600, -chat.view.adjustedContentInset.top)
            // One layout pass, as a frame of the scroll gets.
            chat.view.layoutIfNeeded()
            XCTAssertTrue(chat.covered, "step \(step), the frame it scrolls")
            XCTAssertEqual(chat.scroll.staleShown, 0, "step \(step), the frame it scrolls")
            chat.scroll.scrollViewDidEndDragging(chat.view, willDecelerate: false)
            let shown = chat.firstShown!, place = chat.screenY(shown)!
            chat.settle()
            XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5, "step \(step)")
            XCTAssertTrue(chat.covered, "step \(step)")
        }
    }

    /// A flick up shows, frame by frame, cells over all of what shows and none clipped.
    func testFlickingUpNeverShowsAGapOrAClippedRow() {
        let chat = Chat(rows: 300) { $0 % 7 == 0 ? 900 : 40 + CGFloat($0 % 5) * 35 }
        var gaps = 0, stale = 0
        chat.flick(to: chat.offset - 12_000, step: 80) {
            if !chat.covered { gaps += 1 }
            stale += chat.scroll.staleShown
        }
        XCTAssertEqual(gaps, 0, "frames with a gap")
        XCTAssertEqual(stale, 0, "clipped or short cells shown")
    }

    /// A cell on screen the list placed at a height other than its content's, or never
    /// measured, counts as stale; measured, it settles.
    func testAMismatchedOrUnmeasuredCellOnScreenCountsAsStale() {
        let chat = Chat(rows: 40)
        XCTAssertEqual(chat.scroll.staleShown, 0)
        chat.scroll.layout.seed(180, for: "m39")
        chat.scroll.layout.invalidateLayout()
        chat.view.layoutIfNeeded()
        XCTAssertEqual(chat.scroll.layout.frame(of: "m39")?.height ?? 0, 180, accuracy: 0.5)
        XCTAssertEqual(chat.scroll.staleShown, 1, "placed 60 pt shorter than it draws")
        chat.scroll.measure(["m39"], fresh: true)
        chat.settle()
        XCTAssertEqual(chat.scroll.layout.frame(of: "m39")?.height ?? 0, 240, accuracy: 0.5)
        XCTAssertEqual(chat.scroll.staleShown, 0)
        chat.scroll.layout.unmeasure("m38")
        XCTAssertEqual(chat.scroll.staleShown, 1, "shown at a height never measured")
        chat.scroll.measure(["m38"])
        XCTAssertEqual(chat.scroll.staleShown, 0)
        // Drawn again taller, it shows at its new height from the pass that takes it,
        // and its old height is never read as the new one's.
        chat.resize("m38", to: 420, settling: false)
        XCTAssertEqual(chat.scroll.layout.frame(of: "m38")?.height ?? 0, 420, accuracy: 0.5)
        XCTAssertEqual(chat.scroll.staleShown, 0, "as it is drawn again")
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
    }

    /// A row placed at a wrong height the cache held shows at its content's height from the
    /// pass that first lays it out: its content says so and the list places it again.
    func testARowCachedAtAWrongHeightNeverShowsClipped() {
        let cache = RowHeightCache()
        let chat = Chat(rows: 38, cache: cache)
        // The cache holds a wrong height for the next row: it is placed at it, not measured.
        let scale = scale(chat.view)
        let item = ChatItem(id: "n38", look: .line("h \(CGFloat(200))"))
        cache.set(
            140,
            for: RowHeightCache.Key(
                id: item.id, revision: 0, lookHash: item.lookHash, widthPx: Int((chat.view.bounds.width * scale).rounded()),
                scale: Int(scale.rounded()), dynamicTypeSize: chat.environment.dynamicTypeSize,
                hidesToolCalls: chat.environment.hidesToolCalls))
        chat.append(1, height: 200, settling: false)
        XCTAssertEqual(chat.scroll.layout.frame(of: "n38")?.height ?? 0, 200, accuracy: 0.5)
        XCTAssertEqual(chat.scroll.staleShown, 0)
        XCTAssertTrue(chat.covered)
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
    }

    /// Scrolled up in a busy chat, many changes in a row (streamed responses, new rows)
    /// never move the reader, take them to the end, or build a new list.
    func testScrolledUpABusyChatNeverMovesTheReader() {
        let chat = Chat(rows: 200)
        let list = chat.view
        chat.drag(up: 6000)
        let shown = chat.firstShown!, place = chat.screenY(shown)!
        for step in 0..<40 {
            if step % 5 == 0 { chat.append(1) } else { chat.resize(chat.heights.last!.id, to: 100 + CGFloat(step) * 20) }
            XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5, "step \(step)")
        }
        XCTAssertFalse(chat.scroll.following)
        XCTAssertTrue(chat.covered)
        XCTAssertTrue(chat.scroll.view === list, "the same list")
    }

    /// Rows that fold away under a scrolled-up reader leave the chat showing rows, never blank.
    func testFoldedRowsUnderAScrolledUpReaderNeverLeaveItBlank() {
        let chat = Chat(rows: 200)
        chat.drag(up: 3000)
        let ids = Set(chat.heights.suffix(60).map(\.id))
        chat.remove(ids)
        XCTAssertTrue(chat.covered)
        XCTAssertLessThanOrEqual(chat.offset, chat.end + 0.5)
    }

    /// A following chat whose newest responses fold into one row shows its newest message.
    func testAChatWhoseResponsesFoldShowsItsNewestMessage() {
        let chat = Chat(rows: 200)
        chat.remove(Set(chat.heights.suffix(30).dropLast().map(\.id)))
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
        XCTAssertTrue(chat.showsNewest)
        XCTAssertTrue(chat.covered)
    }

    // MARK: Moving on purpose

    /// The jump button from far up shows the newest message at once.
    func testJumpingToTheEndFromFarUpShowsTheNewestMessage() {
        let chat = Chat(rows: 300)
        chat.drag(up: 20000)
        let rested = chat.restedAtEnd
        chat.scroll.jumpToEnd()
        chat.settle()
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
        XCTAssertTrue(chat.scroll.following)
        XCTAssertTrue(chat.showsNewest)
        XCTAssertTrue(chat.covered)
        XCTAssertEqual(chat.restedAtEnd, rested + 1, "at the end, the window shrinks back")
    }

    /// From near the end, the jump scrolls there and lands at the end.
    func testJumpingToTheEndFromNearItLandsThere() {
        let chat = Chat(rows: 100)
        chat.drag(up: 300)
        let rested = chat.restedAtEnd
        chat.scroll.jumpToEnd()
        let deadline = Date().addingTimeInterval(2)
        while Date() < deadline, chat.restedAtEnd == rested { RunLoop.main.run(until: Date().addingTimeInterval(0.05)) }
        chat.settle()
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
        XCTAssertTrue(chat.scroll.following)
        XCTAssertEqual(chat.restedAtEnd, rested + 1, "landed, the window shrinks back")
    }

    /// A search match or a reference scrolls its row to the middle, and stays there as
    /// rows change; one not in the list yet is scrolled to once it is.
    func testScrollingToARowShowsItInTheMiddle() {
        let chat = Chat(rows: 200)
        chat.scroll.scroll(to: "m50", center: true, animated: false)
        chat.settle()
        guard let frame = chat.scroll.layout.frame(of: "m50") else { return XCTFail() }
        XCTAssertEqual(frame.midY, (chat.top + chat.bottom) / 2, accuracy: 1)
        XCTAssertFalse(chat.scroll.following)
        chat.scroll.scroll(to: "o0-200", center: true, animated: false)
        chat.prepend(10)
        guard let older = chat.scroll.layout.frame(of: "o0-200") else { return XCTFail() }
        XCTAssertTrue(older.maxY > chat.top && older.minY < chat.bottom, "the pending row shows once it is in the list")
    }

    /// A row the reader opens grows below what shows, not pushing it up, though the chat
    /// followed; once it settles, the chat follows only if the end still shows.
    func testARowTheReaderOpensGrowsInPlace() {
        let chat = Chat(rows: 60)
        let row = chat.heights[57].id
        let place = chat.screenY(row)!
        chat.scroll.holdPlace()
        chat.resize(row, to: 1500)
        XCTAssertEqual(chat.screenY(row)!, place, accuracy: 0.5)
        RunLoop.main.run(until: Date().addingTimeInterval(1.2))
        chat.settle()
        XCTAssertEqual(chat.screenY(row)!, place, accuracy: 0.5)
        XCTAssertFalse(chat.scroll.following, "the end went below the screen")
    }

    /// A row opened between a request and the end, where the reader scrolled to read, starts no following.
    func testARowOpenedAwayFromTheEndStartsNoFollowing() {
        for answered in [false, true] {
            let chat = Chat(rows: 40)
            chat.asks = ["n40"]
            chat.append(1, height: 200)
            chat.append(1, height: 60)
            chat.resize("n41", to: 900)
            XCTAssertGreaterThan(chat.end - chat.offset, 800)
            chat.drag(to: chat.offset + 400)
            XCTAssertFalse(chat.scroll.following)
            let place = chat.screenY("n41")!
            chat.scroll.holdPlace()
            chat.resize("n41", to: 960)
            if answered {
                chat.asks = []
                chat.update()
            }
            RunLoop.main.run(until: Date().addingTimeInterval(1.2))
            chat.append(1, height: 100)
            XCTAssertFalse(chat.scroll.following)
            XCTAssertEqual(chat.screenY("n41")!, place, accuracy: 0.5, answered ? "answered" : "waiting")
        }
    }

    /// A request opened by a reader who follows stops the following; answered, its card folds and the chat follows again,
    /// unless they scrolled meanwhile.
    func testAChatFollowsAgainOnceWhatTheReaderOpenedFolds() {
        for scrolls in [false, true] {
            let chat = Chat(rows: 40)
            chat.asks = ["n40"]
            chat.append(1, height: 300)
            chat.scroll.holdPlace()
            chat.resize("n40", to: 1300)
            RunLoop.main.run(until: Date().addingTimeInterval(1.2))
            chat.settle()
            XCTAssertFalse(chat.scroll.following)
            if scrolls { chat.drag(up: 200) }
            chat.asks = []
            chat.resize("n40", to: 40)
            chat.append(1, height: 500)
            XCTAssertEqual(chat.scroll.following, !scrolls)
            if !scrolls { XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5) }
        }
    }

    // MARK: Window, background, covers

    /// Back at the end the chat is told so, to hold a page again; rows leaving above
    /// a following chat leave it at its end.
    func testBackAtTheEndTheWindowShrinksWithoutAJump() {
        let chat = Chat(rows: 60)
        chat.drag(up: 2000)
        chat.prepend(300)
        XCTAssertEqual(chat.restedAtEnd, 0)
        chat.drag(to: chat.end)
        XCTAssertEqual(chat.restedAtEnd, 1)
        XCTAssertTrue(chat.scroll.following)
        chat.remove(Set(chat.heights.prefix(300).map(\.id)))
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
        XCTAssertTrue(chat.showsNewest)
        XCTAssertTrue(chat.covered)
    }

    /// Back from the background, a resync replaces the chat's rows with more of them:
    /// following, it shows the newest; scrolled up, what showed stays.
    func testAResyncKeepsTheEndOrWhatShows() {
        let chat = Chat(rows: 100)
        chat.window.isHidden = true
        chat.append(30, height: 180)
        chat.window.isHidden = false
        chat.settle()
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
        XCTAssertTrue(chat.showsNewest)
        chat.drag(up: 5000)
        let shown = chat.firstShown!, place = chat.screenY(shown)!
        chat.window.isHidden = true
        chat.append(30, height: 180)
        chat.prepend(20)
        chat.window.isHidden = false
        chat.settle()
        XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5)
    }

    /// A photo opened from a row covers the chat full screen: UIKit takes the list out of
    /// its window. Nothing moves or is built anew, and once it closes the chat is where it was.
    func testAFullScreenCoverLeavesTheChatAsItWas() {
        for scrolledUp in [true, false] {
            let chat = Chat(rows: 300)
            let list = chat.view
            if scrolledUp { chat.drag(up: 5000) }
            chat.measureAhead()
            let offset = chat.offset
            let parent = chat.view.superview
            chat.view.removeFromSuperview()
            chat.settle()
            parent?.addSubview(chat.view)
            chat.settle()
            XCTAssertEqual(chat.offset, offset, accuracy: 0.5, "scrolled up \(scrolledUp)")
            XCTAssertEqual(chat.scroll.following, !scrolledUp)
            XCTAssertTrue(chat.scroll.view === list)
            XCTAssertTrue(chat.covered)
        }
    }

    /// An open streaming chat: rows arrive and grow on every tick while it opens and
    /// settles; every layout shows rows at its end, and the list is the one it opened with.
    func testAStreamingChatOpensOnItsNewestRowsWithoutAGap() {
        let chat = Chat(rows: 60)
        let list = chat.view
        for tick in 0..<30 {
            if tick % 6 == 0 { chat.append(1, height: 60) } else { chat.resize(chat.heights.last!.id, to: 60 + CGFloat(tick) * 15) }
            XCTAssertTrue(chat.covered, "tick \(tick)")
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "tick \(tick)")
        }
        XCTAssertTrue(chat.scroll.view === list)
    }

    // MARK: Heights measured once

    private var measured: Int { PerfProbe.counts.measured }
    private var premeasured: Int { PerfProbe.counts.premeasured }

    /// A chat opened again, in another list, takes the heights the first measured:
    /// none of its rows is measured again, scrolled through or not.
    func testAChatOpenedAgainTakesItsHeightsFromTheCache() {
        let cache = RowHeightCache()
        let first = Chat(rows: 120, cache: cache) { $0 % 7 == 0 ? 900 : 60 }
        // Scroll through the whole chat (~21,500 pt) so every row is measured and cached.
        for _ in 0..<28 { first.drag(up: 900) }
        first.drag(to: first.end)
        XCTAssertEqual(cache.count, 120)
        let cells = measured, ahead = premeasured
        let again = Chat(rows: 120, cache: cache) { $0 % 7 == 0 ? 900 : 60 }
        again.measureAhead()
        for _ in 0..<28 { again.drag(up: 900) }
        XCTAssertEqual(measured - cells, 0, "no cell measured")
        XCTAssertEqual(premeasured - ahead, 0, "nothing measured off screen")
        XCTAssertTrue(again.covered)
        XCTAssertEqual(again.scroll.layout.frame(of: "m7")?.height, 900)
    }

    /// A row is measured again when its revision, the list's width, or the text size changes;
    /// not as the color scheme changes.
    func testAHeightIsMeasuredAgainOnlyForWhatChangesIt() {
        let chat = Chat(rows: 15)
        chat.measureAhead()
        var cells = measured

        chat.environment.colorScheme = .dark
        chat.update()
        chat.measureAhead()
        XCTAssertEqual(measured, cells, "the color scheme keeps heights")
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)

        let work = measured + premeasured
        chat.revisions["m14"] = 7
        chat.update()
        chat.measureAhead()
        XCTAssertEqual(measured + premeasured, work + 1, "a new revision is measured again")
        XCTAssertTrue(chat.scroll.layout.measured("m14"))
        cells = measured

        chat.environment.dynamicTypeSize = .xxxLarge
        chat.update()
        XCTAssertGreaterThan(measured, cells, "a new text size measures what shows again")
        chat.measureAhead()
        XCTAssertTrue((0..<15).allSatisfy { chat.scroll.layout.measured("m\($0)") })

        chat.environment.dynamicTypeSize = .large
        chat.update()
        chat.measureAhead()
        cells = measured
        let ahead = premeasured
        chat.view.frame = CGRect(x: 0, y: 0, width: 320, height: 844)
        chat.settle()
        chat.measureAhead()
        XCTAssertGreaterThan(measured + premeasured, cells + ahead, "a new width measures again")
        cells = measured
        let narrow = premeasured
        chat.view.frame = chat.window.bounds
        chat.settle()
        chat.measureAhead()
        XCTAssertEqual(measured + premeasured, cells + narrow, "the width before takes its heights from the cache")
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
    }

    /// A row's revision changes with what it draws and around it, and not with what only lights it up.
    func testARowsRevisionFollowsWhatChangesItsHeight() {
        let message = Message(id: "1", topic: "t", from: .agent, ts: 1, text: "hello")
        let look = ChatView.RowLook(row: .message(message))
        let base = ChatView.revision(.message(message), look)
        var lit = look
        lit.match = "1"
        lit.highlighted = "1"
        XCTAssertEqual(ChatView.revision(.message(message), lit), base, "a search match or highlight keeps it")
        var edited = message
        edited.text = "hello there"
        XCTAssertNotEqual(ChatView.revision(.message(edited), look), base, "new text without a revision")
        var revised = message
        revised.rev = 3
        XCTAssertNotEqual(ChatView.revision(.message(revised), look), base)
        var delivered = message
        delivered.delivery = .failed
        XCTAssertNotEqual(ChatView.revision(.message(delivered), look), base)
        for change: (inout ChatView.RowLook) -> Void in [
            { $0.day = Date(timeIntervalSince1970: 0) }, { $0.first = true }, { $0.last = true },
            { $0.collapsed = ["1"] }, { $0.readOnly = true }, { $0.marked = true },
            { $0.speaking = "1" }, { $0.latest = "1"; $0.running = true },
        ] {
            var changed = look
            change(&changed)
            XCTAssertNotEqual(ChatView.revision(.message(message), changed), base)
        }
    }

    /// A secret card asked again for its words, as the harnesses they name changed,
    /// changes its row's revision, so its height is measured again.
    func testARewordedSecretCardChangesItsRowsRevision() throws {
        let known = KnownHarnesses.current
        defer { KnownHarnesses.current = known }
        KnownHarnesses.current = []
        let card = try JSONDecoder().decode(WireSecretCard.self, from: Data("""
            {"request": "r", "access": "read", "expires_ms": 1, "requester": {"name": "Release", "provider": "omp"},
             "choices": [], "deny": "d", "items": [{"reference": "pass://Agents/PAT/password", "provider": "Proton Pass",
             "vault": "Agents", "title": "PAT", "kind": "login", "field": "password"}]}
            """.utf8))
        var message = Message(id: "1", topic: "t", from: .agent, ts: 1, text: "")
        message.secret = card
        let look = ChatView.RowLook(row: .message(message))
        let base = ChatView.revision(.message(message), look)
        XCTAssertEqual(ChatView.revision(.message(message), look), base)
        KnownHarnesses.current = try JSONDecoder().decode([WireHarness].self, from: Data("""
            [{"id": "omp", "name": "OMP Agent with a much longer name", "capabilities": [], "efforts": [], "launchable": true, "running": true}]
            """.utf8))
        message.rewordSecret()
        XCTAssertNotEqual(ChatView.revision(.message(message), look), base)
    }

    /// Scrolled up, rows above are measured ahead off screen: what shows stays where it is
    /// meanwhile, and the rows within the look-ahead window show without being measured in cells.
    func testRowsAboveAreMeasuredAheadAndShowWithoutMeasuring() {
        let chat = Chat(rows: 300) { $0 % 7 == 0 ? 900 : 60 + CGFloat($0 % 4) * 25 }
        chat.drag(up: 4000)
        let shown = chat.firstShown!, place = chat.screenY(shown)!
        let index = chat.scroll.layout.index[shown]!
        chat.measureAhead()
        let screen = max(chat.bottom - chat.top, 1)
        let near = chat.scroll.layout.first(below: chat.top - 2 * screen) ?? 0
        XCTAssertLessThan(near, index)
        XCTAssertTrue((near..<index).allSatisfy { chat.scroll.layout.measured("m\($0)") }, "rows within look-ahead above measured")
        XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5, "what shows stays put")
        XCTAssertFalse(chat.scroll.following)
        let cells = measured
        for _ in 0..<2 {
            chat.drag(up: 700)
            XCTAssertTrue(chat.covered)
        }
        XCTAssertEqual(measured, cells, "rows measured ahead show without measuring their cells")
        chat.measureAhead()
        let settled = measured
        for _ in 0..<2 { chat.drag(to: min(chat.offset + 700, chat.end)) }
        XCTAssertEqual(measured, settled, "nor scrolled back to")
    }

    /// The off-screen measure is the cell's: text that wraps measures the same either way.
    func testMeasuringAheadMatchesTheCell() {
        let chat = Chat(rows: 80)
        let words = (0..<120).map { "word\($0 % 17)" }
        let target = Array(68..<73)
        for n in target { chat.texts["m\(n)"] = words.prefix(20 * (n - 67)).joined(separator: " ") }
        chat.update()
        let cellsBefore = measured
        chat.measureAhead()
        XCTAssertEqual(measured, cellsBefore, "off-screen targets measured ahead without cell materialization")
        let ahead = target.map { chat.scroll.layout.measuredHeight(of: "m\($0)") ?? 0 }
        XCTAssertTrue(ahead.allSatisfy { $0 > 30 })
        chat.scroll.scroll(to: "m\(target[0])", center: false, animated: false)
        chat.scroll.measure(fresh: true)
        chat.settle()
        let cells = target.map { chat.scroll.layout.measuredHeight(of: "m\($0)") ?? 0 }
        for (i, n) in target.enumerated() { XCTAssertEqual(cells[i], ahead[i], accuracy: 0.5 / scale(chat.view), "m\(n)") }
    }

    /// A cell taken for another row settles at the height that row measured: it is not
    /// measured again, while a row's own change of size still is.
    func testARecycledCellOnAMeasuredRowIsNotMeasuredAgain() {
        let chat = Chat(rows: 200) { 40 + CGFloat($0 % 9) * 37 }
        chat.measureAhead()
        let cells = measured
        for _ in 0..<4 {
            chat.drag(up: 350)
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        // Drag partway back down (staying scrolled up above end so resizing below doesn't clamp offset at end).
        for _ in 0..<2 {
            chat.drag(to: min(chat.offset + 350, chat.end))
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        chat.settle()
        XCTAssertEqual(measured, cells, "no cell measured again as cells are reused")
        let shown = chat.firstShown!, place = chat.screenY(shown)!
        let below = chat.scroll.layout.ids[chat.scroll.layout.index[shown]! + 1]
        chat.resize(below, to: 333)
        XCTAssertEqual(chat.scroll.layout.frame(of: below)?.height, 333)
        XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5)
    }

    /// Cells UIKit prepares ahead of a flick (prefetching) and shows keep their dirty marks
    /// and measure cleanly: a short row among tall estimates leaves no blank gap, and a tall
    /// row never overlaps its neighbors, in any frame of the flick or after.
    func testOffscreenPreparedCellIsNeverDroppedAndLeavesNoGapOrOverlap() {
        // Long bottom rows push `estimate` well above 300 pt; m2 is short (40 pt), m3 is tall (760 pt).
        let chat = Chat(rows: 100) { index in
            if index == 2 { return 40 }
            if index == 3 { return 760 }
            return index >= 80 ? 450 : 90
        }
        var gaps = 0, stale = 0
        chat.flick(to: -chat.view.adjustedContentInset.top, step: 150) {
            if !chat.covered { gaps += 1 }
            stale += chat.scroll.staleShown
        }
        XCTAssertEqual(gaps, 0, "frames of the flick with a gap")
        XCTAssertEqual(stale, 0, "clipped or short cells in the flick")
        XCTAssertTrue(chat.scroll.layout.measured("m2"), "offscreen prepared short row was measured")
        XCTAssertTrue(chat.scroll.layout.measured("m3"), "offscreen prepared tall row was measured")
        XCTAssertEqual(chat.scroll.layout.frame(of: "m2")?.height ?? 0, 40, accuracy: 0.5)
        XCTAssertEqual(chat.scroll.layout.frame(of: "m3")?.height ?? 0, 760, accuracy: 0.5)
        chat.scroll.scroll(to: "m2", center: true, animated: false)
        chat.settle()
        XCTAssertEqual(chat.scroll.staleShown, 0)
        XCTAssertTrue(chat.covered)
    }

    func testRowMeasuredBeforeAsyncContentArrivesUpdatesAboveAndBelowViewport() {
        let aboveBox = ChatScrollTestAsyncBox(90)
        let offBox = ChatScrollTestAsyncBox(90)
        let belowBox = ChatScrollTestAsyncBox(90)
        let scroll = ChatScroll(cache: RowHeightCache())
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let view = scroll.make()
        let host = UIViewController()
        window.rootViewController = host
        window.makeKeyAndVisible()
        view.frame = window.bounds
        host.view.addSubview(view)
        let insets = EdgeInsets(top: 100, leading: 0, bottom: 90, trailing: 0)
        scroll.holdsRows = true
        scroll.follow()

        var arrivedOff: CGFloat? = nil
        func render(_ item: ChatItem) -> AnyView {
            if item.id == "above" { return AnyView(ChatScrollTestAsyncView(box: aboveBox)) }
            if item.id == "off" { return AnyView(arrivedOff.map { AnyView(Color.blue.frame(height: $0)) } ?? AnyView(ChatScrollTestAsyncView(box: offBox))) }
            if item.id == "below" { return AnyView(ChatScrollTestAsyncView(box: belowBox)) }
            return AnyView(Color.red.frame(height: 120))
        }
        func makeItems(offRev: UInt64 = 0) -> [ChatItem] {
            (0..<80).map { i -> ChatItem in
                let id = i == 22 ? "off" : (i == 30 ? "above" : (i == 34 ? "below" : "m\(i)"))
                return ChatItem(id: id, revision: id == "off" ? offRev : 0, look: .line("row \(id) \(id == "off" ? offRev : 0)"))
            }
        }
        scroll.update(items: makeItems(), insets: insets, environment: EnvironmentValues(), render: render)
        for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }

        // Place "above" partially above the top edge (frame.minY < top < frame.maxY) with m31 below it.
        scroll.scroll(to: "above", center: false, animated: false)
        for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        scroll.scrollViewWillBeginDragging(view)
        view.contentOffset.y = scroll.layout.frame(of: "above")!.minY - view.adjustedContentInset.top + 45
        scroll.scrollViewDidEndDragging(view, willDecelerate: false)
        for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        let place = scroll.layout.frame(of: "m31")!.minY - view.contentOffset.y

        // In-cell content height changes for the row crossing the top edge: grows, shifts offset to pin m31.
        aboveBox.height = 420
        scroll.measure(["above"], fresh: true)
        for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        XCTAssertEqual(scroll.layout.frame(of: "above")?.height ?? 0, 420, accuracy: 0.5)
        XCTAssertEqual(scroll.layout.frame(of: "m31")!.minY - view.contentOffset.y, place, accuracy: 1.0)
        XCTAssertEqual(scroll.staleShown, 0)

        // And shrinks back cleanly without losing m31's screen position.
        aboveBox.height = 44
        scroll.measure(["above"], fresh: true)
        for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        XCTAssertEqual(scroll.layout.frame(of: "above")?.height ?? 0, 44, accuracy: 0.5)
        XCTAssertEqual(scroll.layout.frame(of: "m31")!.minY - view.contentOffset.y, place, accuracy: 1.0)
        XCTAssertEqual(scroll.staleShown, 0)

        // A row drawn in a cell BEFORE its content arrives, scrolled back off screen (its cell kept
        // for reuse, still drawing the old content); then the content arrives: the old cell must not
        // be measured at 90; the new 260 measures cleanly and keeps m31 where it is.
        func drag(to offset: CGFloat) {
            scroll.scrollViewWillBeginDragging(view)
            view.contentOffset.y = offset
            scroll.scrollViewDidEndDragging(view, willDecelerate: false)
            for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        }
        let back = view.contentOffset.y
        drag(to: scroll.layout.frame(of: "off")!.minY - view.adjustedContentInset.top - 100)
        XCTAssertNotNil(view.visibleCells.first { ($0 as? ChatCell)?.id == "off" }, "off drawn in a cell")
        XCTAssertEqual(scroll.layout.frame(of: "off")?.height ?? 0, 90, accuracy: 0.5)
        drag(to: back)
        XCTAssertNil(view.visibleCells.first { ($0 as? ChatCell)?.id == "off" }, "off scrolled away")
        XCTAssertEqual(scroll.layout.frame(of: "off")?.height ?? 0, 90, accuracy: 0.5)
        let placeBeforeOff = scroll.layout.frame(of: "m31")!.minY - view.contentOffset.y
        arrivedOff = 260
        scroll.update(items: makeItems(offRev: 1), insets: insets, environment: EnvironmentValues(), render: render)
        RunLoop.main.run(until: Date().addingTimeInterval(ChatScroll.premeasureRest + ChatScroll.appearRest + 0.03))
        while scroll.premeasure() {}
        for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        XCTAssertEqual(scroll.layout.frame(of: "off")?.height ?? 0, 260, accuracy: 0.5)
        XCTAssertEqual(scroll.layout.frame(of: "m31")!.minY - view.contentOffset.y, placeBeforeOff, accuracy: 1.0)
        XCTAssertEqual(scroll.staleShown, 0)

        // Row below m31 grows: updates height without moving m31.
        let placeBeforeBelow = scroll.layout.frame(of: "m31")!.minY - view.contentOffset.y
        belowBox.height = 380
        scroll.measure(["below"], fresh: true)
        for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        XCTAssertEqual(scroll.layout.frame(of: "below")?.height ?? 0, 380, accuracy: 0.5)
        XCTAssertEqual(scroll.layout.frame(of: "m31")!.minY - view.contentOffset.y, placeBeforeBelow, accuracy: 1.0)
        XCTAssertEqual(scroll.staleShown, 0)
    }

    /// Scrolling a chat that holds approvals, questions open and resolved, a
    /// document, a run of steps and working bars asks the kit nothing:
    /// every row's look, card, note and size were worked out with
    /// the rows, and the bars' ticks only format.
    func testScrollingAChatWithApprovalsARunOfStepsAndAWorkingBarAsksTheKitNothing() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("chat-scroll-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(nil),
            persistence: StatePersistence(url: dir.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: dir.appendingPathComponent("blobs"), kept: dir.appendingPathComponent("kept")))
        let scroll = ChatScroll(cache: RowHeightCache())
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let view = scroll.make()
        let host = UIViewController()
        window.rootViewController = host
        window.makeKeyAndVisible()
        view.frame = window.bounds
        host.view.addSubview(view)
        let started = Int64(Date().timeIntervalSince1970 * 1000) - 65_000
        // Its strip counts the turn, which began a minute ago.
        var running = ChatState()
        running.apply(["type": "topic", "seq": 1, "topic": [
            "id": "t-strip", "title": "Strip", "state": "running", "group": "g", "master": false, "manager": false, "read": "0",
            "created_ms": 0, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false,
            "turn_started_ms": .number(Double(started)),
        ]])
        model.replace(running)
        XCTAssertEqual(model.feed("t-strip").strip?.sinceMs, started)
        let bar = UIHostingController(rootView: VStack(spacing: 0) {
            ChatStrip(topic: "t-strip")
        }.environment(model))
        bar.view.frame = CGRect(x: 0, y: 724, width: 390, height: 120)
        host.view.addSubview(bar.view)
        let insets = EdgeInsets(top: 100, leading: 0, bottom: 90, trailing: 0)
        scroll.holdsRows = true
        scroll.follow()

        func approval(_ id: String, _ ts: Int64, _ command: String) throws -> Message {
            var m = Message(id: id, topic: "t-lead", from: .agent, ts: ts, kind: .text, text: "Run \(command)?", format: .plain)
            m.approval = try JSONDecoder().decode(
                WireApproval.self, from: Data(#"{"tool": "Bash", "title": "Run the tests", "code": "\#(command)"}"#.utf8))
            return m
        }
        var messages: [Message] = []
        for i in 0..<12 {
            messages.append(Message(
                id: "m\(i)", topic: "t-lead", from: i % 2 == 0 ? .owner : .agent, ts: Int64(100 + i), kind: .text,
                text: String(repeating: "Line \(i) of a reply about scrolling. ", count: 6), format: .markdown))
        }
        // A question its agent takes no answer to from here: its card says why.
        let asked = try XCTUnwrap(Message(json: [
            "id": "q1", "topic": "t-lead", "from": "agent", "ts": 150, "kind": "text", "format": "question",
            "text": "Question 1 of 1\nWhich backend?",
            "question": [
                "step": 1, "steps": 1, "review": false, "prompt": "Which backend?", "multi": false, "freeform": false,
                "options": [["number": 1, "label": "SQLite", "recommended": true, "selected": false, "data": "q:1"]],
                "actions": [], "extras": [], "submits_on_pick": false,
                "answerable": ["by": "message", "reason": "exited"],
            ],
            "buttons": [[["text": "1", "data": "q:1"]]],
        ]))
        messages.append(asked)
        // A question resolved without an answer from here, as its card shows it.
        messages.append(try XCTUnwrap(Message(json: [
            "id": "q2", "topic": "t-lead", "from": "agent", "ts": 160, "kind": "text", "format": "question",
            "text": "Question 1 of 1\nWhich port?",
            "question": [
                "step": 1, "steps": 1, "review": false, "prompt": "Which port?", "multi": false, "freeform": false,
                "options": [["number": 1, "label": "8080", "recommended": false, "selected": false, "data": "q:1"]],
                "actions": [], "extras": [], "submits_on_pick": false, "resolved": true,
            ],
        ])))
        // A document, its size beside its name.
        messages.append(try XCTUnwrap(Message(json: [
            "id": "d1", "topic": "t-lead", "from": "agent", "ts": 170, "kind": "document", "format": "plain", "text": "",
            "blobs": [["id": "doc1", "mime": "application/pdf", "size": 30, "file_name": "plan.pdf"]],
        ])))
        messages.append(try approval("a1", 200, "cargo test"))
        messages.append(try approval("a2", 201, "cargo build"))
        let run: [Message] = (0..<8).map { i in
            var m = Message(
                id: "s\(i)", topic: "t-lead", from: .agent, ts: Int64(300 + i), kind: .text,
                text: "Step \(i): `Read` crates/kit/src/words.rs", format: .progress)
            m.step = true
            return m
        }
        messages += run
        var state = ChatState()
        _ = state.upsert(contentsOf: messages)
        let looks = state.rows("t-lead", RowsOptions(rows: 10_000, showThinking: true, showToolCalls: true, running: true)).looks
        XCTAssertNotNil(looks["a1"]?.approval, "the approval's card comes with its look")
        XCTAssertNotNil(looks["q1"]?.askedNote, "why a question takes no answer here comes with its look")
        XCTAssertEqual(looks["q2"]?.kind, .resolved)
        XCTAssertEqual(looks["d1"]?.sizes["doc1"], "30 bytes", "a document's size comes with its look")

        let rows: [ChatRow] = messages.map { .message($0) }
        let items = rows.map { row -> ChatItem in
            var look = ChatView.RowLook(row: ChatView.steady(row))
            look.first = true
            look.last = true
            for m in row.messages { look.looks[m.id] = looks[m.id] }
            return ChatItem(id: row.id, revision: ChatView.revision(row, look), look: .row(look))
        }
        func render(_ item: ChatItem) -> AnyView {
            guard case .row(let look) = item.look else { return AnyView(EmptyView()) }
            switch look.row {
            case .message(let message):
                return AnyView(
                    MessageRow(
                        message: message, look: look.looks[message.id]!, latest: false, running: false,
                        reply: { _ in }, open: { _ in })
                    .padding(.horizontal, 12)
                    .environment(model))
            default:
                return AnyView(EmptyView())
            }
        }
        func settle(_ seconds: TimeInterval = 0.02) {
            view.layoutIfNeeded()
            bar.view.layoutIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(seconds))
        }
        scroll.update(items: items, insets: insets, environment: EnvironmentValues(), render: render)
        RunLoop.main.run(until: Date().addingTimeInterval(ChatScroll.premeasureRest + ChatScroll.appearRest + 0.03))
        while scroll.premeasure() {}
        for _ in 0..<4 { settle() }
        XCTAssertGreaterThan(view.contentSize.height, view.bounds.height * 2, "the chat scrolls")

        KitCalls.counting = true
        defer { KitCalls.counting = false }
        // Xcode runs every test in one process: earlier tests' models stay connected, and
        // their frames apply on this thread. Their connections go quiet, and what they had
        // sent settles first.
        MockSocket.generation += 1
        let settling = KitCalls.count
        var quiet = 0
        for _ in 0..<160 where quiet < 12 {
            let start = KitCalls.count
            settle(0.05)
            quiet = KitCalls.count == start ? quiet + 1 : 0
        }
        XCTAssertEqual(quiet, 12, "earlier tests' models settle: \(KitCalls.since(settling))")
        let before = KitCalls.count
        // Up to the top and back, long enough for the bar's elapsed time to tick.
        let bottom = view.contentOffset.y
        for step in 0...40 {
            view.contentOffset.y = max(-insets.top, bottom - CGFloat(step) * view.bounds.height / 8)
            settle(0.03)
        }
        for step in 0...40 {
            view.contentOffset.y = min(bottom, -insets.top + CGFloat(step) * view.bounds.height / 8)
            settle(0.03)
        }
        XCTAssertEqual(KitCalls.count - before, 0, "scrolling asked the kit: \(KitCalls.since(before))")
    }

    /// A new newest message takes a chat to its end wherever it is only when this
    /// device sent it; owner messages from elsewhere, as a busy Master chat gets, do not.
    func testOnlyThisDevicesSendTakesAScrolledUpChatToItsEnd() {
        let sent = Message(id: "local-c1", topic: "t", from: .owner, ts: 1, text: "hi")
        let relayed = Message(id: "41", topic: "t", from: .owner, ts: 2, text: "from a teammate")
        let reply = Message(id: "42", topic: "t", from: .agent, ts: 3, text: "on it")
        XCTAssertTrue(ChatView.endsAt(sent))
        XCTAssertFalse(ChatView.endsAt(relayed))
        XCTAssertFalse(ChatView.endsAt(reply))
    }

    /// What an agent goes on writing below a request leaves it, and its hold, where they are, in a long chat and in one
    /// that fits on the screen; answered, the chat follows its end again.
    func testWhatGrowsBelowARequestInSightLeavesItInPlace() {
        for rows in [40, 2] {
            let chat = Chat(rows: rows)
            chat.append(1, height: 200)
            chat.asks = ["n\(rows)"]
            chat.append(1, height: 60)
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
            let (ask, line) = ("n\(rows)", "n\(rows + 1)")
            let place = chat.screenY(ask)!, shifts = chat.scroll.answers.shifts[ask]
            for height in [90, 150, 400, 900] as [CGFloat] {
                chat.resize(line, to: height)
                XCTAssertEqual(chat.screenY(ask)!, place, accuracy: 0.5, "\(rows) rows, \(height)")
            }
            chat.append(2)
            XCTAssertEqual(chat.screenY(ask)!, place, accuracy: 0.5)
            XCTAssertEqual(chat.scroll.answers.shifts[ask], shifts)
            XCTAssertFalse(chat.scroll.nearEnd, "the jump button shows")
            XCTAssertTrue(chat.scroll.following)

            chat.asks = []
            chat.resize(ask, to: 40)
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "answered, it follows")
            XCTAssertNil(chat.scroll.answers.shifts[ask], "forgotten")
        }
    }

    /// A second request is shown as it arrives, and holds the chat in its turn.
    func testARequestThatArrivesBelowAnotherIsShown() {
        let chat = Chat(rows: 40)
        chat.asks = ["n40"]
        chat.append(1, height: 200)
        chat.append(1, height: 500)
        XCTAssertLessThan(chat.offset, chat.end - 400)
        chat.asks = ["n40", "n42"]
        chat.append(1, height: 200)
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
        XCTAssertEqual(chat.scroll.answers.shifts["n42"], 1, "it came to stand there")
        let place = chat.screenY("n42")!
        chat.append(1, height: 300)
        XCTAssertEqual(chat.screenY("n42")!, place, accuracy: 0.5)
        // The second answered and the first out of sight: the chat follows its end again.
        chat.asks = ["n40"]
        chat.update()
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
    }

    /// The reader who goes to the end gets it once; what grows after leaves the request in place again. One who
    /// scrolled off is not taken to the end by the answer.
    func testTheReaderGoesPastARequestToTheEnd() {
        let chat = Chat(rows: 40)
        chat.asks = ["n40"]
        chat.append(1, height: 200)
        chat.append(1, height: 200)
        XCTAssertLessThan(chat.offset, chat.end - 150)
        chat.drag(to: chat.end)
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
        let place = chat.screenY("n40")!
        chat.append(1, height: 120)
        XCTAssertEqual(chat.screenY("n40")!, place, accuracy: 0.5)
        chat.scroll.follow()
        chat.settle()
        XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "the owner's own send")

        chat.append(1, height: 120)
        chat.drag(up: 60)
        let shown = chat.offset
        chat.asks = []
        chat.update()
        XCTAssertFalse(chat.scroll.following)
        XCTAssertEqual(chat.offset, shown, accuracy: 0.5)
    }

    /// The jump button brings a request under the finger: it counts as having come there.
    func testARequestTheListBringsIntoSightCountsAsMoved() {
        let chat = Chat(rows: 80)
        chat.asks = ["n80"]
        chat.append(1, height: 200)
        chat.scroll.scroll(to: "m5", center: true, animated: false)
        chat.settle()
        let shifts = chat.scroll.answers.shifts["n80"] ?? 0
        chat.scroll.jumpToEnd()
        chat.settle()
        XCTAssertNotNil(chat.screenY("n80"))
        XCTAssertEqual(chat.scroll.answers.shifts["n80"], shifts + 1)
    }

    /// A spoken "allow" goes only to a request read to its end.
    func testARequestIsInSightWhereItsAnswersStand() {
        let chat = Chat(rows: 80)
        chat.asks = ["m40"]
        chat.update()
        XCTAssertEqual(chat.scroll.asksInSight, [])
        chat.scroll.scroll(to: "m40", center: true, animated: false)
        chat.settle()
        XCTAssertEqual(chat.scroll.asksInSight, [], "they take no press yet")
        XCTAssertTrue(chat.seen("m40"))
        // Moved there by the chat, they wait again.
        chat.scroll.scroll(to: "m39", center: true, animated: false)
        XCTAssertEqual(chat.scroll.asksInSight, [])
        XCTAssertTrue(chat.seen("m40"))
        // Its end below what shows, then above it.
        let place = chat.offset
        chat.drag(to: place - chat.view.bounds.height / 2)
        XCTAssertEqual(chat.scroll.asksInSight, [])
        chat.drag(to: place + chat.view.bounds.height)
        XCTAssertEqual(chat.scroll.asksInSight, [])
        // Its answers cut by the bar above, its end still in sight.
        chat.drag(to: chat.scroll.layout.frame(of: "m40")!.maxY - chat.view.adjustedContentInset.top - 20)
        XCTAssertEqual(chat.scroll.asksInSight, [])
        chat.scroll.scroll(to: "m40", center: true, animated: false)
        XCTAssertTrue(chat.seen("m40"))
        // The keyboard comes up over it.
        RunLoop.main.run(until: Date().addingTimeInterval(1))
        chat.insets.bottom = 500
        chat.update()
        XCTAssertEqual(chat.scroll.asksInSight, [])
    }

    /// Nothing under a sheet, or the chat's own list of pages, is in sight.
    func testARequestUnderASheetIsNotInSight() throws {
        let chat = Chat(rows: 80)
        chat.asks = ["m40"]
        chat.update()
        chat.scroll.scroll(to: "m40", center: true, animated: false)
        XCTAssertTrue(chat.seen("m40"))
        let host = try XCTUnwrap(chat.window.rootViewController)
        host.present(UIViewController(), animated: false)
        chat.settle()
        XCTAssertNotNil(host.presentedViewController)
        XCTAssertEqual(chat.scroll.asksInSight, [])
        host.dismiss(animated: false)
        XCTAssertTrue(chat.seen("m40"))
        chat.scroll.covered = true
        XCTAssertEqual(chat.scroll.asksInSight, [])
    }

    /// Folding a long last reply takes a chat that follows to the reply, at the end: what comes next is followed to.
    /// A search's scroll there ends the following.
    func testAFoldedReplyIsScrolledToWithoutEndingTheFollowing() {
        for keeps in [true, false] {
            let chat = Chat(rows: 40)
            chat.append(1, height: 2000)
            XCTAssertTrue(chat.scroll.following)
            chat.scroll.holdPlace()
            chat.resize("n40", to: 300)
            chat.scroll.scroll(to: "n40", center: true, animated: true, keeps: keeps)
            RunLoop.main.run(until: Date().addingTimeInterval(1.3))
            chat.settle()
            chat.append(1, height: 400)
            XCTAssertEqual(chat.scroll.following, keeps)
            if keeps { XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5) }
        }
    }

    /// A turn that goes on writing as a fold settles, scrolled to or not, is followed on.
    func testAFoldAsATurnWritesKeepsTheFollowing() {
        for (scrolls, delays) in [(true, [0.9]), (false, [0.9]), (false, [0.2, 0.9])] {
            let chat = Chat(rows: 40)
            chat.append(1, height: 2000)
            chat.append(1, height: 60)
            XCTAssertTrue(chat.scroll.following)
            chat.scroll.holdPlace()
            chat.resize("n40", to: 300)
            if scrolls { chat.scroll.scroll(to: "n40", center: true, animated: true, keeps: true) }
            let start = Date()
            for (n, delay) in delays.enumerated() {
                RunLoop.main.run(until: start.addingTimeInterval(delay))
                // The scroll to the reply is over, however long it took.
                if scrolls { chat.scroll.centering = nil }
                chat.resize("n41", to: 100 + CGFloat(n) * 40)
            }
            RunLoop.main.run(until: start.addingTimeInterval(1.3))
            chat.settle()
            XCTAssertTrue(chat.scroll.following, "\(scrolls) \(delays)")
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "\(scrolls) \(delays)")
            chat.append(1, height: 400)
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "\(scrolls) \(delays)")
        }
    }

    /// Rows folded one after another within a second, a reply growing in between, leave a chat at its end following. One
    /// opened past the end still stops it, and a reader who scrolled up stays where they read.
    func testRowsFoldedOneAfterAnotherAsAReplyGrowsKeepTheFollowing() {
        enum Then: CaseIterable { case folds, foldsThrice, opens, scrolledUp }
        for then in Then.allCases {
            let chat = Chat(rows: 40)
            for _ in 0..<3 { chat.append(1, height: 250) }
            chat.append(1, height: 60)
            XCTAssertTrue(chat.scroll.following)
            chat.scroll.holdPlace()
            chat.resize("n40", to: 60)
            RunLoop.main.run(until: Date().addingTimeInterval(0.5))
            // More than the second fold takes away.
            chat.resize("n43", to: 500)
            if then == .scrolledUp { chat.drag(up: 300) }
            let read = chat.screenY("n41")!
            chat.scroll.holdPlace()
            chat.resize("n41", to: then == .opens ? 1500 : 60)
            if then == .foldsThrice {
                RunLoop.main.run(until: Date().addingTimeInterval(0.5))
                chat.resize("n43", to: 900)
                chat.scroll.holdPlace()
                chat.resize("n42", to: 60)
            }
            RunLoop.main.run(until: Date().addingTimeInterval(1.3))
            chat.settle()
            let follows = then == .folds || then == .foldsThrice
            XCTAssertEqual(chat.scroll.following, follows, "\(then)")
            if follows {
                XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "\(then)")
                chat.append(1, height: 400)
                XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "\(then)")
            } else {
                XCTAssertEqual(chat.screenY("n41")!, read, accuracy: 0.5, "\(then)")
            }
        }
    }

    /// The same where the reader opens a row between, past the end, and closes it, within the second or after it.
    func testARowOpenedAndClosedAfterAFoldAsAReplyGrowsKeepsTheFollowing() {
        for open in [0.3, 1.4] {
            let chat = Chat(rows: 40)
            for _ in 0..<2 { chat.append(1, height: 250) }
            chat.append(1, height: 60)
            chat.scroll.holdPlace(in: "n40", opens: false)
            chat.resize("n40", to: 60)
            RunLoop.main.run(until: Date().addingTimeInterval(0.5))
            chat.resize("n42", to: 300)
            let read = chat.screenY("n41")!
            chat.scroll.holdPlace(in: "n41")
            chat.resize("n41", to: 1500)
            RunLoop.main.run(until: Date().addingTimeInterval(open))
            chat.settle()
            if open > 1 { XCTAssertFalse(chat.scroll.following, "the open row reaches past the end") }
            XCTAssertEqual(chat.screenY("n41")!, read, accuracy: 0.5, "\(open)")
            chat.scroll.holdPlace(in: "n41", opens: false)
            chat.resize("n41", to: 250)
            RunLoop.main.run(until: Date().addingTimeInterval(1.3))
            chat.settle()
            XCTAssertTrue(chat.scroll.following, "\(open)")
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "\(open)")
        }
    }

    /// Rows opened past the end after a fold stay where they are as what the turn wrote meanwhile folds, within the second
    /// or after it, and as the reader opens or folds another.
    func testARowOpenedAfterAFoldStaysAsTheTurnsRowsFold() {
        // The last folds one that starts above the screen.
        for (wait, row, next) in [(0.2, "n42", nil), (1.3, "n42", nil), (1.3, "n42", 310), (1.3, "n42", 150), (1.3, "m30", 10)]
            as [(Double, String, CGFloat?)]
        {
            let chat = Chat(rows: 40)
            chat.resize("m30", to: 1200)
            for _ in 0..<3 { chat.append(1, height: 250) }
            chat.append(1, height: 60)
            chat.scroll.holdPlace(in: "n40", opens: false)
            chat.resize("n40", to: 60)
            RunLoop.main.run(until: Date().addingTimeInterval(0.5))
            chat.append(1, height: 300)
            chat.scroll.holdPlace(in: "n41")
            chat.resize("n41", to: 450)
            RunLoop.main.run(until: Date().addingTimeInterval(wait))
            chat.settle()
            let read = chat.screenY("n41")!
            chat.resize("n44", to: 40)
            if let next {
                chat.settle()
                XCTAssertFalse(chat.scroll.following, "\(wait)")
                chat.scroll.holdPlace(in: row, opens: next > 250)
                chat.resize(row, to: next)
            }
            RunLoop.main.run(until: Date().addingTimeInterval(1.3))
            chat.settle()
            XCTAssertFalse(chat.scroll.following, "\(wait) \(row) \(next ?? 0)")
            XCTAssertEqual(chat.screenY("n41")!, read, accuracy: 0.5, "\(wait) \(row) \(next ?? 0)")
        }
    }

    /// A long reply folded second, and scrolled to well above the end, stays in view as after a single fold.
    func testAReplyFoldedSecondAndScrolledToStaysInView() {
        for second in [false, true] {
            let chat = Chat(rows: 40)
            chat.append(1, height: 250)
            chat.append(1, height: 900)
            for _ in 0..<4 { chat.append(1, height: 120) }
            chat.append(1, height: 60)
            if second {
                chat.scroll.holdPlace()
                chat.resize("n40", to: 60)
                RunLoop.main.run(until: Date().addingTimeInterval(0.5))
                chat.resize("n46", to: 260)
            }
            chat.scroll.holdPlace()
            // Scrolled to before the fold settles, as the app does.
            chat.resize("n41", to: 100, settling: false)
            chat.scroll.scroll(to: "n41", center: true, animated: true, keeps: true)
            RunLoop.main.run(until: Date().addingTimeInterval(1.5))
            chat.settle()
            XCTAssertFalse(chat.scroll.following, "\(second)")
            let reply = chat.screenY("n41")!
            XCTAssertGreaterThan(reply, chat.insets.top, "\(second)")
            XCTAssertLessThan(reply, chat.view.bounds.height - chat.insets.bottom, "\(second)")
        }
    }

    /// A tool call opened at the end shows "Loading", then its answer, within the second its tap held the place or long
    /// after: a tall one grows down from where its line stands, a short one leaves the chat following.
    func testAnAnswerThatComesAfterItsRowOpenedLeavesTheRowInPlace() {
        for (delay, tall) in [(0.7, true), (1.5, true), (0.7, false), (1.5, false)] {
            let chat = Chat(rows: 40)
            chat.append(1, height: 300)
            func grow(to height: CGFloat) {
                chat.scroll.holdPlace()
                chat.resize("n40", to: height)
                chat.scroll.reveal(under: RowLine(row: "n40"))
            }
            grow(to: 345)
            RunLoop.main.run(until: Date().addingTimeInterval(delay))
            grow(to: tall ? 1500 : 420)
            RunLoop.main.run(until: Date().addingTimeInterval(1.3))
            chat.settle()
            XCTAssertGreaterThanOrEqual(chat.screenY("n40")!, chat.insets.top, "\(delay) \(tall)")
            XCTAssertEqual(chat.scroll.following, !tall, "\(delay) \(tall)")
            if !tall { XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "\(delay)") }
        }
    }

    /// A long message whose top is behind the header, 800 points of it, and where the line at `y` in it stands on the screen.
    private func longMessage(_ chat: Chat, line y: CGFloat) -> (RowLine, () -> CGFloat) {
        chat.resize("m30", to: 1500)
        // Shown first, so it and the rows around it have the heights they draw at.
        for below in [CGFloat(0), 800] {
            chat.drag(to: chat.scroll.layout.frame(of: "m30")!.minY - chat.view.adjustedContentInset.top + below)
            chat.measureAhead()
        }
        let place = CGRect(x: 0, y: y, width: 300, height: 20)
        return (RowLine(row: "m30", place: place, rest: chat.scroll.rest(below: place, in: "m30")), { chat.screenY("m30")! + y })
    }

    /// A tool call opened in a message whose top is behind the header grows down from its line, as it loads and as its
    /// answer comes, within the second its tap held the place or long after.
    func testALineOpenedInALongMessageStaysWhereItStands() {
        for delay in [0.1, 1.5] {
            let chat = Chat(rows: 60)
            let (line, stands) = longMessage(chat, line: 1000)
            let place = stands()
            XCTAssertGreaterThan(place, chat.insets.top)
            chat.scroll.holdPlace(under: line)
            chat.resize("m30", to: 1545)
            XCTAssertEqual(stands(), place, accuracy: 0.5, "loading, \(delay)")
            RunLoop.main.run(until: Date().addingTimeInterval(delay))
            chat.scroll.arriving(under: line)
            chat.resize("m30", to: 1950)
            XCTAssertEqual(stands(), place, accuracy: 0.5, "answered, \(delay)")
            RunLoop.main.run(until: Date().addingTimeInterval(1.3))
            chat.settle()
            XCTAssertEqual(stands(), place, accuracy: 0.5, "settled, \(delay)")
        }
    }

    /// What it opens reaches below the message box: the chat scrolls to its end, however much of the message follows, the
    /// line at most to the header.
    func testWhatALineOpensInALongMessageIsScrolledTo() {
        for (grows, moves) in [(CGFloat(60), CGFloat(0)), (300, 174), (1200, 492)] {
            let chat = Chat(rows: 60)
            let (line, stands) = longMessage(chat, line: 1300)
            XCTAssertEqual(stands(), 600, accuracy: 0.5)
            chat.scroll.holdPlace(under: line)
            chat.resize("m30", to: 1500 + grows)
            chat.scroll.reveal(under: line)
            RunLoop.main.run(until: Date().addingTimeInterval(1.5))
            chat.settle()
            XCTAssertEqual(600 - stands(), moves, accuracy: 1, "\(grows)")
        }
    }

    /// Details that come once the reader scrolled past their line move nothing they read; back at the end, the chat goes
    /// on following.
    func testDetailsThatComeOnceTheReaderWentOnMoveNothing() {
        let reading = Chat(rows: 60)
        let (line, _) = longMessage(reading, line: 700)
        let next = reading.screenY("m31")!
        reading.scroll.arriving(under: line)
        XCTAssertFalse(reading.scroll.held)
        reading.resize("m30", to: 1950)
        XCTAssertEqual(reading.screenY("m31")!, next, accuracy: 0.5, "read further down the same message")

        let back = Chat(rows: 60)
        let (below, stands) = longMessage(back, line: 1000)
        back.drag(to: back.offset - 700)
        XCTAssertGreaterThan(stands(), back.view.bounds.height - back.view.adjustedContentInset.bottom)
        let offset = back.offset
        back.scroll.arriving(under: below)
        back.resize("m30", to: 1950)
        back.scroll.reveal(under: below)
        RunLoop.main.run(until: Date().addingTimeInterval(0.6))
        XCTAssertEqual(back.offset, offset, accuracy: 0.5, "read further up the same message")

        let following = Chat(rows: 60)
        let (above, _) = longMessage(following, line: 1000)
        following.scroll.holdPlace(under: above)
        following.resize("m30", to: 1545)
        RunLoop.main.run(until: Date().addingTimeInterval(1.2))
        following.scroll.follow()
        following.settle()
        following.scroll.arriving(under: above)
        following.resize("m30", to: 1950)
        XCTAssertTrue(following.scroll.following)
        XCTAssertEqual(following.offset, following.end, accuracy: 0.5)
        following.append(1, height: 300)
        XCTAssertEqual(following.offset, following.end, accuracy: 0.5)
    }

    /// A long reply below a request that waits, folded: the chat stays where the fold took it, however soon the scroll
    /// there begins.
    func testAReplyFoldedBelowARequestDoesNotLeapBack() {
        for late in [false, true] {
            let chat = Chat(rows: 40)
            chat.asks = ["n40"]
            chat.append(1, height: 200)
            chat.append(1, height: 60)
            chat.resize("n41", to: 900)
            XCTAssertGreaterThan(chat.end - chat.offset, 800)
            chat.scroll.holdPlace()
            chat.resize("n41", to: 300)
            if late { RunLoop.main.run(until: Date().addingTimeInterval(0.1)) }
            chat.scroll.scroll(to: "n41", center: true, animated: true, keeps: true)
            RunLoop.main.run(until: Date().addingTimeInterval(0.8))
            XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5, "\(late)")
            let place = chat.screenY("n41")!
            RunLoop.main.run(until: Date().addingTimeInterval(0.5))
            chat.settle()
            XCTAssertTrue(chat.scroll.following, "\(late)")
            XCTAssertEqual(chat.screenY("n41")!, place, accuracy: 0.5, "\(late)")
        }
    }

    /// The keyboard up within a second of a fold keeps the end above it; of a row opened past the end, it moves nothing.
    func testTheKeyboardRightAfterAFoldKeepsTheEnd() {
        for folds in [true, false] {
            let chat = Chat(rows: 40)
            chat.append(1, height: folds ? 2000 : 300)
            let place = chat.screenY("n40")!
            chat.scroll.holdPlace()
            chat.resize("n40", to: folds ? 300 : 2000)
            RunLoop.main.run(until: Date().addingTimeInterval(0.5))
            chat.insets.bottom = 400
            chat.update()
            if folds { XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5) }
            RunLoop.main.run(until: Date().addingTimeInterval(0.8))
            chat.settle()
            XCTAssertEqual(chat.scroll.following, folds)
            if folds {
                XCTAssertEqual(chat.offset, chat.end, accuracy: 0.5)
            } else {
                XCTAssertEqual(chat.screenY("n40")!, place, accuracy: 0.5)
            }
        }
    }

    /// An external programmatic scroll up (status-bar tap, accessibility/UI test scroll-into-view)
    /// exits following so subsequent live updates/layouts don't snap the reader back to the end.
    func testAnExternalScrollUpStopsFollowing() {
        let chat = Chat(rows: 80)
        XCTAssertTrue(chat.scroll.following)
        chat.view.setContentOffset(CGPoint(x: 0, y: max(-chat.view.adjustedContentInset.top, chat.offset - 2000)), animated: false)
        chat.settle()
        XCTAssertFalse(chat.scroll.following)
        let shown = chat.firstShown!, place = chat.screenY(shown)!
        chat.append(3, height: 180)
        XCTAssertFalse(chat.scroll.following)
        XCTAssertEqual(chat.screenY(shown)!, place, accuracy: 0.5)
        chat.scroll.follow()
        XCTAssertTrue(chat.scroll.following)
        chat.view.contentOffset.y = -chat.view.adjustedContentInset.top
        chat.scroll.scrollViewDidScrollToTop(chat.view)
        XCTAssertFalse(chat.scroll.following)
    }

    /// A day header reads and sits the same whichever draws it: UIKit's centred, in SwiftUI's words.
    func testBothDayHeadersReadTheSame() {
        let date = Date(timeIntervalSince1970: 1_797_465_600)  // 2026-12-17
        let text = ChatBubble.dayText(date)
        XCTAssertEqual(text.string, DayHeader.words(date))
        // Of another year, it says which; of this one, it doesn't.
        XCTAssertEqual(text.string, date.formatted(.dateTime.weekday(.wide).day().month().year()))
        XCTAssertEqual(ChatBubble.dayText(.now).string, Date.now.formatted(.dateTime.weekday(.wide).day().month()))
        if Locale.current.identifier.hasPrefix("en") { XCTAssertTrue(text.string.contains("Dec"), text.string) }
        let style = text.attribute(.paragraphStyle, at: 0, effectiveRange: nil) as? NSParagraphStyle
        XCTAssertEqual(style?.alignment, .center)
        // SwiftUI's sits centred in a row as wide as the chat, as the rows place it.
        let width: CGFloat = 390
        let row = VStack(spacing: 2) {
            DayHeader(date: date)
            Color.clear.frame(maxWidth: .infinity, maxHeight: 1)
        }
        .frame(width: width)
        .background(Color.white)
        let host = UIHostingController(rootView: row)
        host.view.frame = CGRect(x: 0, y: 0, width: width, height: 80)
        host.view.layoutIfNeeded()
        let image = UIGraphicsImageRenderer(bounds: host.view.bounds).image { _ in
            host.view.drawHierarchy(in: host.view.bounds, afterScreenUpdates: true)
        }
        let inked = inkedColumns(image)
        XCTAssertFalse(inked.isEmpty, "the header draws")
        if let first = inked.first, let last = inked.last {
            // Within a glyph's side bearings of the middle; left-aligned it would sit far off.
            XCTAssertEqual((CGFloat(first + last) / 2) / image.scale, width / 2, accuracy: 10)
        }
    }

    /// The columns of `image` holding anything darker than its white background.
    private func inkedColumns(_ image: UIImage) -> [Int] {
        guard let cg = image.cgImage, let data = cg.dataProvider?.data, let bytes = CFDataGetBytePtr(data) else { return [] }
        let step = cg.bitsPerPixel / 8
        var columns: [Int] = []
        for x in 0..<cg.width {
            let dark = (0..<cg.height).contains { y in
                let at = y * cg.bytesPerRow + x * step
                return Int(bytes[at]) + Int(bytes[at + 1]) + Int(bytes[at + 2]) < 600
            }
            if dark { columns.append(x) }
        }
        return columns
    }

    /// The gap after "Progress" and before a chevron is a stretch of its own: kern on the word's last letter opens
    /// before that letter in isim ("Progres s 0/5").
    func testAHeadingsGapIsNoLettersKern() throws {
        let item = WireProgressItem(id: "1", text: "Fix overlaps", status: .active, link: nil, change: nil)
        var message = Message(id: "card", topic: "t-lead", from: .agent, ts: 10, kind: .text, text: "Progress 0/5", format: .progressCard)
        message.progress = WireProgress(
            id: "p", rev: 1,
            summary: WireProgressSummary(done: 0, total: 5, active: 1, pending: 4, blocked: 0, abandoned: 0, now: item, next: nil, last_done: nil),
            phases: [WireProgressPhase(name: "Fix", items: [item])])
        let row = try XCTUnwrap(ChatBubble.Row(
            message: message, look: XCTUnwrap(kitLooks([message])[message.id]), day: nil, collapsed: false, active: false, hidesToolCalls: false, sender: nil))
        guard case .kicker(let heading, let spoken)? = ChatBubble.content(row).parts.first else { return XCTFail("a heading") }
        XCTAssertEqual(spoken, "Progress 0 of 5", "VoiceOver reads no gap")
        XCTAssertEqual(heading.string, "Progress\u{FFFC}0/5")
        for line in [heading, ChatBubble.moreTitle("Show more", expand: true)] {
            line.enumerateAttributes(in: NSRange(location: 0, length: line.length)) { attributes, _, _ in
                XCTAssertFalse(attributes.keys.contains { $0 == .kern || $0.rawValue == "NSKern" }, line.string)
            }
        }
        // Six points between the word and the figures.
        let word = heading.attributedSubstring(from: NSRange(location: 0, length: 8)).size().width
        let figures = heading.attributedSubstring(from: NSRange(location: 9, length: 3)).size().width
        XCTAssertEqual(heading.size().width, word + 6 + figures, accuracy: 0.5)
    }

    /// `ChatBubble.Row` accepts common text rows (including Markdown tools, tables, cards, and
    /// inactive progress), rejects media and active turns, renders in light and dark, and
    /// re-measures in `ChatScroll` when `hidesToolCalls` toggles without a revision bump.
    func testNativeBubbleRowsEligibilityHidingToolsAndColorScheme() {
        let image = Message(id: "img", topic: "t", from: .agent, ts: 1, kind: .image, text: "")
        XCTAssertNil(ChatBubble.Row(
            message: image, look: kitLooks([image])[image.id]!, day: nil, collapsed: false, active: false,
            hidesToolCalls: false, sender: nil))

        let progress = Message(id: "prog", topic: "t", from: .agent, ts: 2, kind: .text, text: "Working", format: .progress)
        let progressLook = kitLooks([progress])[progress.id]!
        XCTAssertNil(ChatBubble.Row(
            message: progress, look: progressLook, day: nil, collapsed: false, active: true,
            hidesToolCalls: false, sender: nil))
        XCTAssertNotNil(ChatBubble.Row(
            message: progress, look: progressLook, day: nil, collapsed: false, active: false,
            hidesToolCalls: false, sender: nil))

        let toolText = "Checking\n\n⏺ Read(ios/App/Sources/Views/ChatBubble.swift)\n⏺ Bash(cargo test -p vendetta-kit)\n\n```swift\nlet ok = true\n```"
        let msg = Message(id: "m-tools", topic: "t", from: .agent, ts: 3, kind: .text, text: toolText, format: .markdown)
        let msgLook = kitLooks([msg])[msg.id]!
        let light = ChatBubble.Row(
            message: msg, look: msgLook, day: nil, collapsed: false, active: false,
            hidesToolCalls: false, dark: false, sender: nil)
        let dark = ChatBubble.Row(
            message: msg, look: msgLook, day: nil, collapsed: false, active: false,
            hidesToolCalls: false, dark: true, sender: nil)
        XCTAssertNotNil(light)
        XCTAssertNotNil(dark)
        if let light, let dark {
            XCTAssertEqual(ChatBubble.content(light).parts.count, ChatBubble.content(dark).parts.count)
            XCTAssertGreaterThan(ChatBubble.height(light, width: 390), 20)
        }

        let scroll = ChatScroll(cache: RowHeightCache())
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let view = scroll.make()
        let host = UIViewController()
        window.rootViewController = host
        window.makeKeyAndVisible()
        view.frame = window.bounds
        host.view.addSubview(view)
        let insets = EdgeInsets(top: 100, leading: 0, bottom: 90, trailing: 0)
        scroll.holdsRows = true
        scroll.follow()

        var look = ChatView.RowLook(row: .message(msg))
        look.first = true
        look.last = true
        look.looks[msg.id] = msgLook
        let items = [ChatItem(id: msg.id, revision: ChatView.revision(.message(msg), look), look: .row(look))]
        var env = EnvironmentValues()
        env.hidesToolCalls = false
        let actions = ChatBubble.Actions(
            reply: { _ in }, read: { _ in }, toggle: { _ in }, think: { _ in },
            listen: { _ in }, open: { _, _ in false }, chat: { _ in }, replyItem: { _ in })
        func native(_ item: ChatItem) -> ChatBubble.Row? {
            guard case .row(let l) = item.look, case .message(let m) = l.row else { return nil }
            return ChatBubble.Row(
                message: m, look: l.looks[m.id]!, day: l.day, collapsed: false,
                active: false, hidesToolCalls: env.hidesToolCalls, dark: env.colorScheme == .dark, sender: nil)
        }

        scroll.update(items: items, insets: insets, environment: env, render: { _ in AnyView(EmptyView()) }, native: native, actions: actions)
        for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        let shownToolsHeight = scroll.layout.frame(of: msg.id)?.height ?? 0
        XCTAssertTrue(view.visibleCells.contains { $0 is ChatBubbleCell })
        XCTAssertEqual(scroll.staleShown, 0)

        env.hidesToolCalls = true
        scroll.update(items: items, insets: insets, environment: env, render: { _ in AnyView(EmptyView()) }, native: native, actions: actions)
        for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        let hiddenToolsHeight = scroll.layout.frame(of: msg.id)?.height ?? 0
        XCTAssertLessThan(hiddenToolsHeight, shownToolsHeight - 10)
        XCTAssertEqual(scroll.staleShown, 0)
    }

    /// Mixed common rows (Markdown, tables, Show more, OriginCard, ProgressCard, ProgressUpdate,
    /// reply quotes) drawn by `ChatBubbleCell` keep zero stale or uncovered frames when scrolled up
    /// and resized by collapsing/expanding.
    func testNativeBubbleMixedRowsScrollUpAndToggleWithoutStaleFrames() {
        let scroll = ChatScroll(cache: RowHeightCache())
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let view = scroll.make()
        let host = UIViewController()
        window.rootViewController = host
        window.makeKeyAndVisible()
        view.frame = window.bounds
        host.view.addSubview(view)
        let insets = EdgeInsets(top: 100, leading: 0, bottom: 90, trailing: 0)
        scroll.holdsRows = true
        scroll.follow()

        let longMarkdown = MockPerf.expandableReply(1)
        let tableMarkdown = MockPerf.tableReply(1)
        let originText = MockPerf.teamUpdate(1) + "\nExtra details so full height exceeds the clamp cleanly on every screen width."
        let planItem1 = WireProgressItem(id: "1", text: "Fix overlaps", status: .done, link: nil, change: nil)
        let planItem2 = WireProgressItem(id: "2", text: "Check ProMotion", status: .active, link: nil, change: nil)
        let plan = WireProgress(
            id: "p-native", rev: 1,
            summary: WireProgressSummary(done: 1, total: 2, active: 1, pending: 0, blocked: 0, abandoned: 0, now: planItem2, next: nil, last_done: planItem1),
            phases: [WireProgressPhase(name: "Fix", items: [planItem1, planItem2])])

        var messages: [Message] = []
        for i in 0..<24 {
            let id = "nb-\(i)"
            switch i % 6 {
            case 0:
                var origin = Message(id: id, topic: "t-lead", from: .owner, ts: Int64(i * 10), kind: .text, text: originText, format: .markdown)
                origin.origin = WireOrigin(kind: .agent, name: "Manage Team Agents", topic: "t-lead", via: nil)
                messages.append(origin)
            case 1:
                messages.append(Message(id: id, topic: "t-lead", from: .agent, ts: Int64(i * 10), kind: .text, text: tableMarkdown, format: .markdown))
            case 2:
                messages.append(Message(id: id, topic: "t-lead", from: .agent, ts: Int64(i * 10), kind: .text, text: longMarkdown, format: .markdown))
            case 3:
                var card = Message(id: id, topic: "t-lead", from: .agent, ts: Int64(i * 10), kind: .text, text: "Progress 1/2", format: .progressCard)
                card.progress = plan
                messages.append(card)
            case 4:
                var upd = Message(id: id, topic: "t-lead", from: .agent, ts: Int64(i * 10), kind: .text, text: "Progress 2/2", format: .progressUpdate)
                upd.progressUpdate = WireProgressUpdate(plan: "p-native", changes: [WireProgressChange(kind: .done, item: planItem2)], done: 2, total: 2)
                messages.append(upd)
            default:
                let prev = messages.last?.id
                messages.append(Message(
                    id: id, topic: "t-lead", from: .owner, ts: Int64(i * 10), kind: .text,
                    text: "Verified step \(i) with quote and **Markdown**.", format: .markdown, replyTo: prev))
            }
        }
        var collapsed: Set<String> = ["nb-2", "nb-8", "nb-14", "nb-20"]
        var openOrigin: Set<String> = []
        let env = EnvironmentValues()
        let actions = ChatBubble.Actions(
            reply: { _ in }, read: { _ in }, toggle: { _ in }, think: { _ in },
            listen: { _ in }, open: { _, _ in false }, chat: { _ in }, replyItem: { _ in })

        let looks = kitLooks(messages)
        func makeItems() -> [ChatItem] {
            messages.map { m in
                var look = ChatView.RowLook(row: .message(m))
                look.first = true
                look.last = true
                if m.origin != nil && openOrigin.contains(m.id) { look.collapsed.insert(m.id) }
                if m.origin == nil && collapsed.contains(m.id) { look.collapsed.insert(m.id) }
                look.looks[m.id] = looks[m.id]
                return ChatItem(id: m.id, revision: ChatView.revision(.message(m), look), look: .row(look))
            }
        }
        func native(_ item: ChatItem) -> ChatBubble.Row? {
            guard case .row(let l) = item.look, case .message(let m) = l.row else { return nil }
            return ChatBubble.Row(
                message: m, look: l.looks[m.id]!, day: l.day,
                collapsed: l.collapsed.contains(m.id), active: false, hidesToolCalls: env.hidesToolCalls,
                dark: env.colorScheme == .dark, sender: m.origin?.topic)
        }

        scroll.update(items: makeItems(), insets: insets, environment: env, render: { _ in AnyView(EmptyView()) }, native: native, actions: actions)
        RunLoop.main.run(until: Date().addingTimeInterval(ChatScroll.premeasureRest + ChatScroll.appearRest + 0.03))
        while scroll.premeasure() {}
        for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        XCTAssertTrue(scroll.following)
        XCTAssertEqual(scroll.staleShown, 0)
        XCTAssertTrue(view.visibleCells.allSatisfy { $0 is ChatBubbleCell })

        for step in 0..<10 {
            let nextOffset = max(-view.adjustedContentInset.top, view.contentOffset.y - 260)
            scroll.scrollViewWillBeginDragging(view)
            view.contentOffset.y = nextOffset
            scroll.scrollViewDidEndDragging(view, willDecelerate: false)
            for _ in 0..<3 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
            XCTAssertEqual(scroll.staleShown, 0, "step \(step)")
        }

        let longBefore = scroll.layout.frame(of: "nb-14")?.height ?? 0
        let originBefore = scroll.layout.frame(of: "nb-12")?.height ?? 0
        scroll.scroll(to: "nb-14", center: true, animated: false)
        for _ in 0..<3 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        collapsed.remove("nb-14")
        openOrigin.insert("nb-12")
        scroll.update(items: makeItems(), insets: insets, environment: env, render: { _ in AnyView(EmptyView()) }, native: native, actions: actions)
        for _ in 0..<4 { view.layoutIfNeeded(); RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        XCTAssertGreaterThan(scroll.layout.frame(of: "nb-14")?.height ?? 0, longBefore + 20)
        XCTAssertGreaterThan(scroll.layout.frame(of: "nb-12")?.height ?? 0, originBefore + 10)
        XCTAssertEqual(scroll.staleShown, 0)
    }

    /// A plan step's mark changes at once: its ring never animates a change of path, color or
    /// stroke (isim crashed animating one between shapes), only the current step's turn.
    func testAStepMarkChangesWithoutImplicitAnimations() throws {
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let mark = StepMark(frame: CGRect(x: 0, y: 0, width: 16, height: 16))
        window.addSubview(mark)
        window.isHidden = false
        defer { window.isHidden = true }
        let ring = try XCTUnwrap(mark.layer.sublayers?.compactMap { $0 as? CAShapeLayer }.first)
        func drawn() {
            _ = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in window.drawHierarchy(in: window.bounds, afterScreenUpdates: true) }
        }
        drawn()
        for status: QuietStep.Status in [.done, .pending, .blocked, .abandoned, .done, .current, .done, .pending] {
            mark.status = status
            mark.frame.size = CGSize(width: mark.frame.width + 2, height: mark.frame.height + 2)
            mark.layoutIfNeeded()
            drawn()
            XCTAssertEqual(Set(ring.animationKeys() ?? []), status == .current ? ["turn"] : [], "\(status)")
            // What shows is what was set, unless it turns. Before Core Animation commits the
            // ring (a hosted simulator's test may not have yet) it has no presentation: it shows as set.
            guard status != .current else { continue }
            let shown = ring.presentation() ?? ring
            XCTAssertEqual(shown.path?.boundingBox, ring.path?.boundingBox, "\(status)")
            XCTAssertEqual(shown.frame, ring.frame, "\(status)")
        }
    }
}

@MainActor @Observable
private final class ChatScrollTestAsyncBox {
    var height: CGFloat
    init(_ height: CGFloat) { self.height = height }
}

private struct ChatScrollTestAsyncView: View {
    let box: ChatScrollTestAsyncBox
    var body: some View { Color.blue.frame(height: box.height) }
}

/// The kit's looks for messages as one chat shows them.
func kitLooks(_ messages: [Message]) -> [String: MessageLook] {
    var state = ChatState()
    _ = state.upsert(contentsOf: messages)
    return state.rows(messages.first?.topic, RowsOptions(rows: 10_000, showThinking: true, showToolCalls: true)).looks
}
