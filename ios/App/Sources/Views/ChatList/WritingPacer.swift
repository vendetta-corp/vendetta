import QuartzCore
import UIKit
import VendettaKit

/// Smoothly paces live reply text onto `ChatBubbleCell`s at up to 60 Hz using
/// the shared kit's grapheme-safe pace (`VendettaKit.paceAdvance`). Runs a
/// `CADisplayLink` only while at least one row has unshown text; stops at once
/// when caught up, backgrounded, or when Reduce Motion is enabled.
@MainActor
final class WritingPacer {
    struct Track {
        var held: String
        var shownBytes: Int
        var fence: UInt8
        var writing: Bool
        var finishing: Bool
        var waitingForText: Bool = false
        var lastAdvance: CFTimeInterval
    }

    /// Clamp a single hitched frame's dt (~1 frame at 60 Hz) so it never dumps a large jump at once.
    private static let maxFrameMs: Double = 20.0

    var onTick: (([String]) -> Void)?
    var reduceMotion: () -> Bool = { UIAccessibility.isReduceMotionEnabled }
    var isActive: () -> Bool = { UIApplication.shared.applicationState == .active }
    /// Delay before flushing held-back incomplete Markdown marks if no new text arrives.
    var waitFlushDelay: TimeInterval = 0.5

    private var tracks: [String: Track] = [:]
    private var link: CADisplayLink?
    private var waitTimer: Timer?
    private var observers: [NSObjectProtocol] = []

    var isRunning: Bool { link != nil }
    var isWaiting: Bool { waitTimer != nil }
    var trackedCount: Int { tracks.count }

    init() {
        let center = NotificationCenter.default
        observers.append(center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.pauseForBackground() }
        })
        observers.append(center.addObserver(forName: UIApplication.willResignActiveNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.pauseForBackground() }
        })
        observers.append(center.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.snapAllAndNotify() }
        })
        observers.append(center.addObserver(forName: UIAccessibility.reduceMotionStatusDidChangeNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                if self?.reduceMotion() == true { self?.snapAllAndNotify() }
            }
        })
    }

    deinit {
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
        MainActor.assumeIsolated {
            link?.invalidate()
            waitTimer?.invalidate()
        }
    }

    /// Synchronizes pacing state for `row` and returns the row to draw plus whether it is still streaming.
    func sync(_ row: ChatBubble.Row) -> (row: ChatBubble.Row, streaming: Bool) {
        let id = row.message.id
        let full = row.message.text
        let fullCount = full.utf8.count
        let instant = reduceMotion() || !isActive()

        if row.message.writing {
            if instant {
                let fence = Self.fenceBeforeLine(of: full, bytes: fullCount)
                tracks[id] = Track(held: full, shownBytes: fullCount, fence: fence, writing: true, finishing: row.message.writingDone, lastAdvance: 0)
                syncTimers()
                return (row, true)
            }
            if var track = tracks[id] {
                let changed = track.held != full || track.finishing != row.message.writingDone
                if track.held != full {
                    if track.shownBytes > fullCount || !full.utf8.starts(with: track.held.utf8.prefix(track.shownBytes)) {
                        track.shownBytes = Self.commonPrefixBytes(track.held, full, limit: track.shownBytes)
                        track.fence = Self.fenceBeforeLine(of: full, bytes: track.shownBytes)
                    }
                    track.held = full
                }
                track.writing = true
                track.finishing = row.message.writingDone
                if changed { track.waitingForText = false }
                tracks[id] = track
            } else {
                let settled = min(Int(row.message.writingSettled), fullCount)
                let fence = Self.fenceBeforeLine(of: full, bytes: settled)
                tracks[id] = Track(held: full, shownBytes: settled, fence: fence, writing: true, finishing: row.message.writingDone, lastAdvance: 0)
            }
            syncTimers()
            return (pacedRow(row, id: id), true)
        }

        // Not writing: if this row was actively streaming under the same ID and still has unshown text,
        // finish draining it quickly without jumping.
        if !instant, var track = tracks[id], track.shownBytes < fullCount {
            if track.held != full {
                if track.shownBytes > fullCount || !full.utf8.starts(with: track.held.utf8.prefix(track.shownBytes)) {
                    track.shownBytes = Self.commonPrefixBytes(track.held, full, limit: track.shownBytes)
                    track.fence = Self.fenceBeforeLine(of: full, bytes: track.shownBytes)
                }
                track.held = full
            }
            if track.shownBytes < fullCount {
                track.writing = false
                track.finishing = true
                track.waitingForText = false
                tracks[id] = track
                syncTimers()
                return (pacedRow(row, id: id), true)
            }
        }

        tracks.removeValue(forKey: id)
        syncTimers()
        return (row, false)
    }

    /// Returns the currently paced version of `row` without mutating state.
    func paced(_ row: ChatBubble.Row) -> (row: ChatBubble.Row, streaming: Bool) {
        let id = row.message.id
        guard let track = tracks[id] else { return (row, row.message.writing) }
        let behind = track.shownBytes < row.message.text.utf8.count
        return (pacedRow(row, id: id), row.message.writing || behind)
    }

    /// Drops tracks for IDs no longer drawn by the pacer.
    func prune(keeping ids: Set<String>) {
        tracks = tracks.filter { ids.contains($0.key) }
        syncTimers()
    }

    /// Stops any running display link and wait timer (e.g. when the list leaves the window).
    func stop() {
        stopDisplayLink()
        cancelWaitTimer()
    }

    /// Advances all animating tracks for frame time `timestamp`; returns the IDs whose shown text grew.
    @discardableResult
    func step(at timestamp: CFTimeInterval) -> [String] {
        guard !reduceMotion(), isActive() else {
            if reduceMotion() { snapAll() }
            stop()
            return []
        }
        var advanced: [String] = []
        for id in Array(tracks.keys) {
            guard var track = tracks[id] else { continue }
            let fullCount = track.held.utf8.count
            if track.shownBytes >= fullCount {
                track.lastAdvance = 0
                track.waitingForText = false
                if !track.writing {
                    tracks.removeValue(forKey: id)
                } else {
                    tracks[id] = track
                }
                continue
            }
            if track.waitingForText { continue }
            let dtMs = track.lastAdvance > 0 ? min((timestamp - track.lastAdvance) * 1000.0, Self.maxFrameMs) : 16.67
            let (linePrefix, tail) = Self.linePrefixAndTail(of: track.held, atBytes: track.shownBytes)
            let step = VendettaKit.paceAdvance(
                linePrefix: linePrefix, tail: tail, fence: track.fence, dtMs: dtMs, finishing: track.finishing)
            let delta = Int(step.delta)
            if delta > 0 {
                track.shownBytes = min(fullCount, track.shownBytes + delta)
                track.fence = step.fence
                track.lastAdvance = timestamp
                advanced.append(id)
            }
            if track.shownBytes < fullCount {
                track.waitingForText = step.waiting
                if step.waiting { track.lastAdvance = 0 }
                tracks[id] = track
            } else {
                track.waitingForText = false
                track.lastAdvance = 0
                if !track.writing {
                    tracks.removeValue(forKey: id)
                } else {
                    tracks[id] = track
                }
            }
        }
        syncTimers()
        return advanced
    }

    /// Reveals held-back text for any track waiting for more input.
    func flushWaiting() {
        cancelWaitTimer()
        var flushed: [String] = []
        for id in Array(tracks.keys) {
            guard var track = tracks[id], track.waitingForText else { continue }
            let fullCount = track.held.utf8.count
            if track.shownBytes < fullCount {
                track.shownBytes = fullCount
                track.fence = Self.fenceBeforeLine(of: track.held, bytes: fullCount)
                track.waitingForText = false
                track.lastAdvance = 0
                if !track.writing {
                    tracks.removeValue(forKey: id)
                } else {
                    tracks[id] = track
                }
                flushed.append(id)
            }
        }
        syncTimers()
        if !flushed.isEmpty { onTick?(flushed) }
    }

    func pauseForBackground() {
        stop()
        for id in tracks.keys { tracks[id]?.lastAdvance = 0 }
    }

    func snapAllAndNotify() {
        let snapped = snapAll()
        stop()
        if !snapped.isEmpty { onTick?(snapped) }
    }

    @discardableResult
    private func snapAll() -> [String] {
        var snapped: [String] = []
        for id in Array(tracks.keys) {
            guard var track = tracks[id] else { continue }
            let fullCount = track.held.utf8.count
            if track.shownBytes < fullCount {
                track.shownBytes = fullCount
                track.fence = Self.fenceBeforeLine(of: track.held, bytes: fullCount)
                track.waitingForText = false
                track.lastAdvance = 0
                if !track.writing {
                    tracks.removeValue(forKey: id)
                } else {
                    tracks[id] = track
                }
                snapped.append(id)
            }
        }
        return snapped
    }

    private func pacedRow(_ row: ChatBubble.Row, id: String) -> ChatBubble.Row {
        guard let track = tracks[id], track.shownBytes < row.message.text.utf8.count else { return row }
        let prefix = String(decoding: row.message.text.utf8.prefix(track.shownBytes), as: UTF8.self)
        return row.withText(prefix)
    }

    private func hasAnimating() -> Bool {
        tracks.values.contains { $0.shownBytes < $0.held.utf8.count && !$0.waitingForText }
    }

    private func hasWaiting() -> Bool {
        tracks.values.contains { $0.shownBytes < $0.held.utf8.count && $0.waitingForText }
    }

    private func syncTimers() {
        guard !reduceMotion(), isActive() else {
            stop()
            return
        }
        if hasAnimating() {
            startDisplayLink()
        } else {
            stopDisplayLink()
        }
        if hasWaiting() {
            armWaitTimer()
        } else {
            cancelWaitTimer()
        }
    }

    private func startDisplayLink() {
        guard link == nil else { return }
        let proxy = LinkProxy(self)
        let displayLink = CADisplayLink(target: proxy, selector: #selector(LinkProxy.tick(_:)))
        displayLink.preferredFrameRateRange = CAFrameRateRange(minimum: 30, maximum: 60, preferred: 60)
        displayLink.add(to: .main, forMode: .common)
        link = displayLink
    }

    private func stopDisplayLink() {
        link?.invalidate()
        link = nil
    }

    private func armWaitTimer() {
        guard waitTimer == nil else { return }
        waitTimer = Timer.scheduledTimer(withTimeInterval: waitFlushDelay, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.flushWaiting() }
        }
    }

    private func cancelWaitTimer() {
        waitTimer?.invalidate()
        waitTimer = nil
    }

    private static func lineStartOffset(in text: String, bytes: Int) -> Int {
        guard bytes > 0 else { return 0 }
        let utf8 = text.utf8
        let end = utf8.index(utf8.startIndex, offsetBy: min(bytes, utf8.count))
        var idx = end
        while idx > utf8.startIndex {
            let prev = utf8.index(before: idx)
            if utf8[prev] == 10 { // '\n'
                return utf8.distance(from: utf8.startIndex, to: idx)
            }
            idx = prev
        }
        return 0
    }

    private static func fenceBeforeLine(of text: String, bytes: Int) -> UInt8 {
        let start = lineStartOffset(in: text, bytes: bytes)
        guard start > 0 else { return 0 }
        let before = String(decoding: text.utf8.prefix(start), as: UTF8.self)
        return VendettaKit.paceFenceState(prefix: before)
    }

    private static func linePrefixAndTail(of text: String, atBytes bytes: Int) -> (String, String) {
        let utf8 = text.utf8
        let clamped = min(bytes, utf8.count)
        let lineStart = lineStartOffset(in: text, bytes: clamped)
        let startIdx = utf8.index(utf8.startIndex, offsetBy: lineStart)
        let curIdx = utf8.index(utf8.startIndex, offsetBy: clamped)
        let linePrefix = String(decoding: utf8[startIdx..<curIdx], as: UTF8.self)
        let tail = String(decoding: utf8[curIdx...], as: UTF8.self)
        return (linePrefix, tail)
    }

    private static func commonPrefixBytes(_ a: String, _ b: String, limit: Int) -> Int {
        var i = 0
        var ia = a.utf8.startIndex
        var ib = b.utf8.startIndex
        while i < limit, ia < a.utf8.endIndex, ib < b.utf8.endIndex, a.utf8[ia] == b.utf8[ib] {
            ia = a.utf8.index(after: ia)
            ib = b.utf8.index(after: ib)
            i += 1
        }
        // Snap down to a valid UTF-8 scalar boundary in `b`.
        var idx = b.utf8.index(b.utf8.startIndex, offsetBy: i)
        while idx > b.utf8.startIndex && idx.samePosition(in: b.unicodeScalars) == nil {
            idx = b.utf8.index(before: idx)
        }
        return b.utf8.distance(from: b.utf8.startIndex, to: idx)
    }

    private final class LinkProxy: NSObject {
        weak var pacer: WritingPacer?
        init(_ pacer: WritingPacer) { self.pacer = pacer }
        @objc func tick(_ link: CADisplayLink) {
            MainActor.assumeIsolated {
                guard let pacer else { return link.invalidate() }
                let advanced = pacer.step(at: link.timestamp)
                if !advanced.isEmpty { pacer.onTick?(advanced) }
            }
        }
    }
}
