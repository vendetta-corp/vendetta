import QuartzCore
import SwiftUI
import UIKit

extension ChatScroll {
    // MARK: Measuring ahead

    func keep(_ row: ChatCell.Built, for id: String, _ key: RowHeightCache.Key) {
        guard built[id] != nil || built.count < Self.builtLimit else { return }
        built[id] = (key, row)
    }

    /// The entry drawn ahead as it draws now, taken out for its cell.
    func takeBuilt(_ id: String, _ key: RowHeightCache.Key?) -> ChatCell.Built? {
        guard let kept = built.removeValue(forKey: id) else { return nil }
        return kept.key == key ? kept.row : nil
    }

    /// Lays out ahead the rows UIKit draws next to what shows, a few a frame, in frames
    /// that showed no new one and took no change: as the reader scrolls, a row coming in
    /// only places what was laid out (`ChatBubble.layout`), even one whose height `cache` held.
    func layAhead() {
        guard !applying else { return }
        defer { busyPass = false }
        guard !busyPass, let view, view.bounds.width > 0, !layout.ids.isEmpty else { return }
        let ids = layout.ids
        let top = view.contentOffset.y + view.adjustedContentInset.top
        let bottom = view.contentOffset.y + view.bounds.height - view.adjustedContentInset.bottom
        let first = min(layout.first(below: top) ?? ids.count, ids.count)
        let last = min(layout.first(below: bottom) ?? ids.count, ids.count - 1)
        let start = CACurrentMediaTime()
        var order: [Int] = []
        for step in 1...Self.layAheadRows {
            if first - step >= 0 { order.append(first - step) }
            if last + step < ids.count { order.append(last + step) }
        }
        for index in order {
            guard let item = entries[ids[index]], let row = native(item) else { continue }
            if ChatBubble.prepare(row, width: view.bounds.width), CACurrentMediaTime() - start > Self.layAheadBudget { return }
        }
    }

    /// The list came on screen.
    func appeared() {
        lastMoved = CACurrentMediaTime() + Self.appearRest
        pacer.snapAllAndNotify()
    }

    /// The list left the window: stop any pacing timers until it returns.
    func disappeared() {
        pacer.pauseForBackground()
    }

    /// Measures entries not measured yet in turns, a turn a frame, from the next frame on,
    /// while the list rests: never while it opens or applies a change, nor as it scrolls,
    /// when UIKit prepares the cells about to show and they are measured as it lays out
    /// (measured here too, they would be laid out twice).
    func premeasureSoon() {
        guard premeasurePending, let view, view.window != nil else { return }
        if let ticker {
            ticker.isPaused = false
            return
        }
        let ticker = CADisplayLink(target: Ticker(self), selector: #selector(Ticker.tick(_:)))
        ticker.add(to: .main, forMode: .common)
        self.ticker = ticker
    }

    private final class Ticker: NSObject {
        weak var scroll: ChatScroll?
        init(_ scroll: ChatScroll) { self.scroll = scroll }
        @objc func tick(_ link: CADisplayLink) {
            MainActor.assumeIsolated {
                guard let scroll else { return link.invalidate() }
                if !scroll.premeasure() { link.isPaused = true }
            }
        }
    }

    /// The next entry to measure ahead: those UIKit said were about to show, then the
    /// nearest above what shows (what scrolling up and older pages reach), then those
    /// below, then those showing whose cells were not measured as they draw now (a new
    /// revision drawing the same, a new width); only within a few screens.
    private func nextToMeasure() -> String? {
        while let id = ahead.popLast() {
            if layout.index[id] != nil, !layout.measured(id) { return id }
        }
        guard let view else { return nil }
        let ids = layout.ids
        let top = view.contentOffset.y + view.adjustedContentInset.top
        let bottom = view.contentOffset.y + view.bounds.height - view.adjustedContentInset.bottom
        let screen = max(bottom - top, 1)
        let first = layout.first(below: top) ?? ids.count
        let last = layout.first(below: bottom) ?? ids.count
        let lowest = min(layout.first(below: top - Self.premeasureAbove * screen) ?? 0, max(first - Self.premeasureRows, 0))
        let highest = min(layout.first(below: bottom + Self.premeasureBelow * screen) ?? ids.count, ids.count - 1)
        if first > lowest {
            for i in stride(from: min(first, ids.count) - 1, through: lowest, by: -1) where !layout.measured(ids[i]) { return ids[i] }
        }
        if last + 1 <= highest {
            for i in (last + 1)...highest where !layout.measured(ids[i]) { return ids[i] }
        }
        for i in min(first, ids.count)..<min(last + 1, ids.count) where !layout.measured(ids[i]) { return ids[i] }
        return nil
    }

    /// One turn at measuring ahead: entries not laid out drawn off screen, the first and
    /// then those `cache` holds within the turn's time; rows above what shows move the
    /// offset with them. Whether any are left; while the list moves, it waits.
    @discardableResult func premeasure() -> Bool {
        guard premeasurePending, let view, view.window != nil, view.bounds.width > 0 else { return false }
        let start = CACurrentMediaTime()
        if view.isTracking || view.isDragging || view.isDecelerating || scrollAnimating || animatingToEnd
            || start - lastMoved < Self.premeasureRest
        {
            return true
        }
        var drawn = false
        var changed = false
        /// How far rows above what shows moved it, applied at once: on the pixel grid,
        /// where UIKit keeps offsets, a move per row would round each time.
        var shift: CGFloat = 0
        while true {
            guard let id = nextToMeasure() else {
                premeasurePending = false
                break
            }
            guard let item = entries[id], let key = key(id) else { break }
            let cached = cache.height(key) != nil
            // One entry drawn a turn: a long one alone takes a frame's time.
            if !cached && drawn { break }
            drawn = drawn || !cached
            let height = offscreenHeight(item, key)
            measuredKeys[id] = key
            let above = aboveTop(id)
            let was = layout.height(of: id)
            if layout.set(height, for: id, above: false) {
                changed = true
                if above { shift += height - was }
            }
            if CACurrentMediaTime() - start >= Self.premeasureBudget { break }
        }
        if changed {
            layout.shift(by: shift)
            let wasInLayout = inLayout
            inLayout = true
            defer { inLayout = wasInLayout }
            UIView.performWithoutAnimation {
                layout.invalidateLayout()
                view.layoutIfNeeded()
            }
            metrics()
        }
        return premeasurePending
    }

    /// Whether an entry starts above the top of what shows: a change of its height moves what shows. The one the reader
    /// opens something in grows below the line they tapped, and moves it only once they scrolled past that line.
    func aboveTop(_ id: String) -> Bool {
        guard let view, let frame = layout.frame(of: id) else { return false }
        let top = view.contentOffset.y + view.adjustedContentInset.top
        if let line = growing.line, line.row == id, Date.now < growing.until {
            return line.place.map { frame.minY + $0.maxY <= top } ?? false
        }
        return frame.minY < top
    }

    /// The entries from the top of what shows on, and how far below the offset each starts: the first holds the reader's
    /// place, the next where that one is gone, as a line of tool calls is once the calls before them are here.
    func topRows() -> [(id: String, offset: CGFloat)] {
        guard let view, let first = layout.first(below: view.contentOffset.y + view.adjustedContentInset.top) else { return [] }
        return layout.ids[first...].prefix(8).compactMap { id in
            layout.frame(of: id).map { (id, $0.minY - view.contentOffset.y) }
        }
    }

    func restore(_ anchors: [(id: String, offset: CGFloat)]) {
        // What says that older ones load stays on top of them.
        let kept = anchors.filter { layout.index[$0.id] != nil }
        guard let view, let anchor = kept.first(where: { $0.id != Self.older }) ?? kept.first, let frame = layout.frame(of: anchor.id)
        else { return }
        set(frame.minY - anchor.offset, clamped: !view.isDragging && !view.isDecelerating)
    }

    private func set(_ offset: CGFloat, clamped: Bool = true) {
        guard let view else { return }
        // On the pixel grid, where UIKit keeps offsets: a move of one pixel (a third of a point
        // at 3x) lands, and an offset already there is left alone.
        let scale = max(view.traitCollection.displayScale, 3)
        let target = ((clamped ? min(max(offset, top), end) : offset) * scale).rounded() / scale
        settingOffset = true
        defer { settingOffset = false }
        if abs(view.contentOffset.y - target) >= 0.5 / scale { view.contentOffset.y = target }
    }

    private var top: CGFloat { -(view?.adjustedContentInset.top ?? 0) }

    /// The offset of the very end, as the layout last placed the entries.
    var end: CGFloat {
        guard let view else { return 0 }
        return max(layout.collectionViewContentSize.height + view.adjustedContentInset.bottom - view.bounds.height, top)
    }

    /// Whether a change of size keeps the end at the bottom now.
    var pinsEnd: Bool {
        guard following, !held, let view else { return false }
        return Date.now >= heldUntil && !view.isDragging && !view.isDecelerating && !animatingToEnd
    }

    func pin() { set(rest) }

    /// The bars or the keyboard changed the room while a row the reader folded settles: the end stays above them.
    func pinHeld() {
        guard held, stood, following || resumes, let view, !view.isDragging, !view.isDecelerating, !scrollAnimating, !animatingToEnd
        else { return }
        centering = nil
        pin()
    }

    /// Where a chat that follows rests: its end, short of what grew below a request in sight.
    var rest: CGFloat { max(end - layout.grown, top) }

    /// Where the chat stands, or scrolls to now.
    private var standing: CGFloat? {
        guard let view else { return nil }
        guard let centering, Date.now < centering.until else { return view.contentOffset.y }
        return target(of: centering.id, center: centering.center) ?? view.contentOffset.y
    }

    /// Whether it stands where a chat that follows rests, but for what was `written` below it, or at the very end, or
    /// scrolls there now.
    /// At the end, what grew below a request counts no more: the chat rests where it stands.
    private func atRest(but written: CGFloat = 0) -> Bool {
        guard let offset = standing else { return false }
        if abs(offset - rest) <= Self.pinned || offset < rest && offset + written >= rest - Self.pinned { return true }
        guard offset >= end - Self.pinned else { return false }
        reachedEnd()
        return true
    }

    /// Follows on once the chat stands at its rest again, after what the reader opened took it off.
    private func resume() {
        guard resumes, !held, Date.now >= heldUntil, let view, !view.isDragging, !view.isDecelerating, !scrollAnimating, !animatingToEnd,
            atRest()
        else { return }
        (following, resumes) = (true, false)
    }

    /// The list placed its cells, as its size, insets, offset, or content changed. Whether
    /// it places them again in this pass: for heights its cells measured (not on the `last`
    /// pass, which leaves them to the next), or for an offset this moved to keep the end or
    /// an entry in place.
    func laidOut(last: Bool) -> Bool {
        let wasInLayout = inLayout
        inLayout = true
        defer { inLayout = wasInLayout }
        if !last, measureDrawn() { return true }
        if last, heightsChanged || !dirty.isEmpty { relayout() }
        premeasureSoon()
        guard let view else { return false }
        let offset = view.contentOffset.y
        resume()
        if pinsEnd {
            pin()
        } else if let centering, Date.now < centering.until, !scrollAnimating, !view.isDragging, !view.isDecelerating,
            let target = target(of: centering.id, center: centering.center)
        {
            set(target)
        }
        metrics()
        return view.contentOffset.y != offset
    }

    // MARK: Moving

    /// Back to the newest message, following it from now on.
    func follow() {
        following = true
        reachedEnd()
        centering = nil
        guard view != nil else { return }
        pin()
        metrics()
    }

    /// The jump button: back to the newest message from wherever the reader is.
    /// From far up it goes there at once; from near, it scrolls there.
    func jumpToEnd() {
        following = true
        reachedEnd()
        centering = nil
        guard let view else { return }
        if end - view.contentOffset.y > 2 * view.bounds.height {
            pin()
            restedAtEnd?()
        } else {
            animatingToEnd = true
            view.animate(to: end)
        }
        metrics()
    }

    /// What the reader opened under `line` reaches below the screen's bottom: the list scrolls up by what
    /// shows short, keeping the line in view. The row's new height is known once it measures, so this
    /// waits for that, up to 10 seconds: the reveal ends once it has scrolled, when the reader takes hold of
    /// the list, and when the time is up, so a row growing later never moves a list read elsewhere.
    func reveal(under line: RowLine) {
        guard shows(line) else { return }
        revealing = (line, .now.addingTimeInterval(Self.revealWait))
        revealed()
        for delay in [0.2, 1, 3, 6] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in self?.revealed() }
        }
    }

    /// Scrolls to what `reveal` waits for, when it now reaches below the screen.
    func revealed() {
        guard let (line, until) = revealing, Date.now < until, let view, let frame = layout.frame(of: line.row),
            !view.isTracking, !view.isDragging, !view.isDecelerating
        else { return }
        let inset = view.adjustedContentInset
        let short = frame.maxY - line.rest + 8 - (view.contentOffset.y + view.bounds.height - inset.bottom)
        guard short > 1 else { return }
        let most = max(frame.minY + (line.place?.minY ?? 0) - view.contentOffset.y - inset.top - 8, 0)
        revealing = nil
        animate(to: view.contentOffset.y + min(short, most))
        metrics()
    }

    /// Scrolls there; standing there already, UIKit would tell of no end.
    private func animate(to offset: CGFloat) {
        guard let view, abs(view.contentOffset.y - offset) >= 0.5 else { return }
        scrollAnimating = true
        view.animate(to: offset)
    }

    /// Scrolled to something above the end on purpose, as a search match.
    func release() { (following, resumes) = (false, false) }

    /// Scrolls to an entry: its middle at the screen's, or its top at the top.
    /// One not in the list yet is scrolled to once it is. `keeps`: a chat that follows, or is due to, goes on so.
    func scroll(to id: String, center: Bool, animated: Bool, keeps: Bool = false) {
        if !keeps { release() }
        guard let view, layout.index[id] != nil else {
            pending = (id, center, animated, keeps)
            return
        }
        view.layoutIfNeeded()
        centering = (id, center, .now.addingTimeInterval(1))
        guard let target = target(of: id, center: center) else { return }
        if animated {
            animate(to: target)
        } else {
            // Rows around it settle to their heights as they show: placed again until it holds.
            for _ in 0..<4 {
                guard let target = self.target(of: id, center: center) else { break }
                set(target)
                view.layoutIfNeeded()
                measure()
            }
        }
        metrics()
    }

    private func target(of id: String, center: Bool) -> CGFloat? {
        guard let view, let frame = layout.frame(of: id) else { return nil }
        let room = view.bounds.height - view.adjustedContentInset.top - view.adjustedContentInset.bottom
        let offset = center
            ? frame.midY - room / 2 - view.adjustedContentInset.top
            : frame.minY - view.adjustedContentInset.top
        return min(max(offset, top), end)
    }

    /// The row the reader opens or closes grows or shrinks below what shows, and below the `line` they tapped in it;
    /// a chat that followed goes on only where it still stands at its rest, as the row settled
    /// or once it does again (`resume`). What a turn adds after the row settled takes it off no more, and where the chat
    /// stood at its rest by then, is not held against the next row the reader opens or closes either (`written`).
    func holdPlace(under line: RowLine? = nil, of row: String? = nil) {
        let height = layout.collectionViewContentSize.height
        if held, stood {
            (written, turned) = (max(rest - (standing ?? rest), 0), [:])
        } else if !held, !resumes {
            (written, turned) = (0, [:])
        }
        if let row = row ?? line?.row, turned[row] == nil { turned[row] = layout.height(of: row) }
        stood = false
        heldUntil = .now.addingTimeInterval(1)
        growing = (line, heldUntil)
        holds += 1
        let hold = holds
        // Measured again as the row redraws, and once its animation ends: then whether it
        // still follows is decided, before any pass can take it to an end it left.
        for delay in [0.05, 0.4, 1.05] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
                guard let self else { return }
                self.measure(fresh: true)
                let last = delay == 1.05 && hold == self.holds
                guard let view = self.view else { return }
                let decides = !view.isDragging && !view.isDecelerating && (self.following || self.resumes)
                // A row that folded has its height at once; one that opened may take until its animation ends.
                if decides, hold == self.holds, !self.stood, delay != 0.05 || self.layout.collectionViewContentSize.height < height {
                    self.stood = self.atRest(but: self.passed)
                }
                guard last || Date.now >= self.heldUntil else { return }
                if decides {
                    // Asked even where it stood: at the very end by now, it stays there.
                    let rests = self.atRest(but: self.passed)
                    self.following = self.stood || rests
                    self.resumes = !self.following
                }
                if last {
                    self.held = false
                    view.setNeedsLayout()
                }
            }
        }
        held = true
    }

    /// The same where the line's own place isn't known: it is in sight, as the reader taps it, and what it `opens` is below
    /// it. Of a row that folds, or grows as a whole, no line is kept.
    func holdPlace(in row: String?, opens: Bool = true) {
        holdPlace(under: opens ? row.map { RowLine(row: $0) } : nil, of: row)
    }

    /// What was `written`, unless a row the reader opened since is still open. Another they folded doesn't make up for it:
    /// one that starts above the screen takes what shows along.
    private var passed: CGFloat {
        let grown = turned.reduce(0) { sum, row in layout.index[row.key] == nil ? sum : sum + max(layout.height(of: row.key) - row.value, 0) }
        return grown <= Self.pinned ? written : 0
    }

    /// How much of a row follows this place in it.
    func rest(below place: CGRect, in row: String?) -> CGFloat {
        row.flatMap { layout.frame(of: $0) }.map { max($0.height - place.maxY, 0) } ?? 0
    }

    /// What the reader opened under `line` is about to show, however long after their tap: it grows there. Once they
    /// scrolled away from the line, further up or down its row or elsewhere, the chat stays with what they read, or goes
    /// on following.
    func arriving(under line: RowLine) {
        if shows(line) { return holdPlace(under: line) }
        growing = (line, .now.addingTimeInterval(1))
    }

    /// Whether the line is in sight, or any of its row where the line's own place isn't known.
    private func shows(_ line: RowLine) -> Bool {
        guard let view, let frame = layout.frame(of: line.row) else { return false }
        let shown = view.bounds.inset(by: view.adjustedContentInset)
        let place = line.place ?? CGRect(origin: .zero, size: frame.size)
        return frame.minY + place.maxY > shown.minY && frame.minY + place.minY < shown.maxY
    }

    // MARK: What the chat reads

    func metrics() {
        guard let view else { return }
        let beyond = view.contentOffset.y + view.bounds.height - view.adjustedContentInset.bottom - view.contentSize.height
        let near = beyond > -48
        if near != nearEnd { nearEnd = near }
        let inset = view.adjustedContentInset
        let fits = layout.fits
        let atTop = view.contentOffset.y + inset.top < view.bounds.height / 2 && (!following || fits)
        let nearTopNow = holdsRows && atTop
        if nearTopNow != nearTop { nearTop = nearTopNow }
    }

    private func scrolled(_ view: UIScrollView) {
        let moved = view.contentOffset.y - seenOffset
        seenOffset = view.contentOffset.y
        if reading, !adjustingOffset, !settingOffset { readerMoved += moved }
        // The list moved its offset for rows above that settled, before its content size
        // caught up: where the reader is follows once it lays out.
        guard !adjustingOffset, !settingOffset else { return }
        let userMoving = view.isTracking || view.isDragging || view.isDecelerating
        let resizing = (view as? ChatCollectionView)?.resizing == true
        // Scrolled by the reader or by code from outside (a scroll to the top, a driver): it
        // measures ahead only once the list rests again.
        if userMoving || (!inLayout && !resizing) {
            lastMoved = CACurrentMediaTime()
        }
        let beyond = view.contentOffset.y + view.bounds.height - view.adjustedContentInset.bottom - view.contentSize.height
        // Stop following on user scrolling OR external programmatic scrolls (status-bar
        // scrollToTop, accessibility / UI test scroll-into-view), while preserving following
        // across layout/resize passes and animated end jumps.
        if userMoving || (!inLayout && !resizing && !animatingToEnd && !scrollAnimating) {
            let followed = following
            following = beyond > -Self.pinned
            (resumes, written) = (false, 0)
            // The reader's own drag comes to rest first (`rested`).
            if following, !userMoving, !followed || kept != nil { reachedEnd() }
        }
        if !view.isDragging && !view.isDecelerating { resting = max(0, beyond) }
        let pulled = max(0, beyond - resting)
        if !view.isDragging {
            fromEnd = nil
        } else if fromEnd == nil {
            fromEnd = beyond >= resting - 8
        }
        if view.isDragging, fromEnd == true, pulled >= distance {
            if holding == nil {
                holding = Task { @MainActor [weak self] in
                    try? await Task.sleep(nanoseconds: Self.hold)
                    guard let self, !Task.isCancelled, self.view?.isDragging == true, self.pull >= self.distance else { return }
                    self.crossed?()
                }
            }
        } else {
            holding?.cancel()
            holding = nil
        }
        if pulled != pull { pull = pulled }
        metrics()
    }

    private func rested() {
        guard let view else { return }
        following = view.contentOffset.y >= end - Self.pinned
        (resumes, stood) = (false, following)
        measure()
        if following {
            reachedEnd()
            pin()
            restedAtEnd?()
        }
        metrics()
    }
}

extension ChatScroll: UICollectionViewDelegate, UICollectionViewDataSourcePrefetching {
    func scrollViewDidScroll(_ scrollView: UIScrollView) { scrolled(scrollView) }

    func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate decelerate: Bool) {
        if !decelerate { rested() }
    }

    func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) { rested() }

    func scrollViewDidScrollToTop(_ scrollView: UIScrollView) { rested() }

    func scrollViewDidEndScrollingAnimation(_ scrollView: UIScrollView) {
        scrollAnimating = false
        if let centering, Date.now < centering.until { self.centering!.until = .now.addingTimeInterval(0.5) }
        if animatingToEnd {
            animatingToEnd = false
            following = true
            reachedEnd()
            pin()
            restedAtEnd?()
        }
        measure()
        metrics()
    }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) {
        revealing = nil
        lastMoved = CACurrentMediaTime()
        animatingToEnd = false
        scrollAnimating = false
        centering = nil
    }

    func collectionView(_ collectionView: UICollectionView, prefetchItemsAt indexPaths: [IndexPath]) {
        let ids = indexPaths.compactMap { layout.ids.indices.contains($0.item) ? layout.ids[$0.item] : nil }
        guard !ids.isEmpty else { return }
        prefetch?(ids)
        // Taken from the end: in the order UIKit asks, the latest ask first.
        let wanted = ids.filter { !layout.measured($0) }
        guard !wanted.isEmpty else { return }
        ahead = Array((ahead + wanted.reversed()).suffix(64))
        premeasurePending = true
        premeasureSoon()
    }
}
