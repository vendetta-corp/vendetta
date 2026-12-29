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
        var finishing: Bool
        var lastAdvance: CFTimeInterval
    }

    /// Clamp a single hitched frame's dt (~2 frames at 60 Hz) so it never dumps a burst at once.
    private static let maxFrameMs: Double = 34.0

    var onTick: (([String]) -> Void)?
    var reduceMotion: () -> Bool = { UIAccessibility.isReduceMotionEnabled }
    var isActive: () -> Bool = { UIApplication.shared.applicationState == .active }

    private var tracks: [String: Track] = [:]
    private var link: CADisplayLink?
    private var observers: [NSObjectProtocol] = []

    var isRunning: Bool { link != nil }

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
        MainActor.assumeIsolated { link?.invalidate() }
    }

    /// Synchronizes pacing state for `row` and returns the row to draw plus whether it is still streaming.
    func sync(_ row: ChatBubble.Row) -> (row: ChatBubble.Row, streaming: Bool) {
        let id = row.message.id
        let full = row.message.text
        let fullCount = full.utf8.count
        let instant = reduceMotion() || !isActive()

        if row.message.writing {
            if instant {
                tracks[id] = Track(held: full, shownBytes: fullCount, finishing: row.message.writingDone, lastAdvance: 0)
                stopIfIdle()
                return (row, true)
            }
            if var track = tracks[id] {
                if track.held != full {
                    if track.shownBytes > fullCount || !full.utf8.starts(with: track.held.utf8.prefix(track.shownBytes)) {
                        track.shownBytes = Self.commonPrefixBytes(track.held, full, limit: track.shownBytes)
                    }
                    track.held = full
                }
                track.finishing = row.message.writingDone
                tracks[id] = track
            } else {
                let settled = min(Int(row.message.writingSettled), fullCount)
                tracks[id] = Track(held: full, shownBytes: settled, finishing: row.message.writingDone, lastAdvance: 0)
            }
            ensureRunning()
            return (pacedRow(row, id: id), true)
        }

        // Not writing: if this row was actively streaming under the same ID and still has unshown text,
        // finish draining it quickly without jumping.
        if !instant, var track = tracks[id], track.shownBytes < fullCount {
            if track.held != full {
                if track.shownBytes > fullCount || !full.utf8.starts(with: track.held.utf8.prefix(track.shownBytes)) {
                    track.shownBytes = Self.commonPrefixBytes(track.held, full, limit: track.shownBytes)
                }
                track.held = full
            }
            if track.shownBytes < fullCount {
                track.finishing = true
                tracks[id] = track
                ensureRunning()
                return (pacedRow(row, id: id), true)
            }
        }

        tracks.removeValue(forKey: id)
        stopIfIdle()
        return (row, false)
    }

    /// Returns the currently paced version of `row` without mutating state.
    func paced(_ row: ChatBubble.Row) -> (row: ChatBubble.Row, streaming: Bool) {
        let id = row.message.id
        guard let track = tracks[id] else { return (row, row.message.writing) }
        let behind = track.shownBytes < row.message.text.utf8.count
        return (pacedRow(row, id: id), row.message.writing || behind)
    }

    /// Drops tracks for IDs no longer in the chat list.
    func prune(keeping ids: Set<String>) {
        tracks = tracks.filter { ids.contains($0.key) }
        stopIfIdle()
    }

    /// Stops any running display link (e.g. when the list leaves the window).
    func stop() {
        link?.invalidate()
        link = nil
    }

    /// Advances all behind tracks for frame time `timestamp`; returns the IDs whose shown text grew.
    @discardableResult
    func step(at timestamp: CFTimeInterval) -> [String] {
        guard !reduceMotion(), isActive() else {
            if reduceMotion() { snapAll() }
            stop()
            return []
        }
        var advanced: [String] = []
        var anyBehind = false
        for id in Array(tracks.keys) {
            guard var track = tracks[id] else { continue }
            let fullCount = track.held.utf8.count
            if track.shownBytes >= fullCount {
                track.lastAdvance = 0
                tracks[id] = track
                continue
            }
            let dtMs = track.lastAdvance > 0 ? min((timestamp - track.lastAdvance) * 1000.0, Self.maxFrameMs) : 16.67
            let tail = String(decoding: track.held.utf8.dropFirst(track.shownBytes), as: UTF8.self)
            let delta = Int(VendettaKit.paceAdvance(tail: tail, dtMs: dtMs, finishing: track.finishing))
            if delta > 0 {
                track.shownBytes = min(fullCount, track.shownBytes + delta)
                track.lastAdvance = timestamp
                advanced.append(id)
            }
            if track.shownBytes < fullCount {
                anyBehind = true
                tracks[id] = track
            } else {
                track.lastAdvance = 0
                tracks[id] = track
            }
        }
        if !anyBehind { stop() }
        return advanced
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
                track.lastAdvance = 0
                tracks[id] = track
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

    private func hasBehind() -> Bool {
        tracks.values.contains { $0.shownBytes < $0.held.utf8.count }
    }

    private func ensureRunning() {
        guard !reduceMotion(), isActive(), hasBehind() else {
            stopIfIdle()
            return
        }
        guard link == nil else { return }
        let proxy = LinkProxy(self)
        let displayLink = CADisplayLink(target: proxy, selector: #selector(LinkProxy.tick(_:)))
        displayLink.preferredFrameRateRange = CAFrameRateRange(minimum: 30, maximum: 60, preferred: 60)
        displayLink.add(to: .main, forMode: .common)
        link = displayLink
    }

    private func stopIfIdle() {
        if !hasBehind() { stop() }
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
