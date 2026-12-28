import QuartzCore
import UIKit

#if DEBUG
    extension ChatScroll {
        /// Cells on screen the list placed at a height not measured for them, or whose content
        /// is not as tall as the list placed them: drawing over a neighbor (clipped) or leaving
        /// a gap. A cell whose content has not reported its height yet is measured at the list's
        /// width: one placed, and drawn, at an estimate shorter than its content still counts.
        var staleShown: Int {
            guard let view else { return 0 }
            var count = 0
            for case let cell as ChatBubbleCell in view.visibleCells {
                guard let id = cell.id, let frame = layout.frame(of: id), let drawn = cell.drawnHeight else { continue }
                if !layout.measured(id) || abs(drawn - frame.height) > 1 || abs(cell.frame.height - frame.height) > 1 { count += 1 }
            }
            for case let cell as ChatCell in view.visibleCells {
                guard let id = cell.id, let frame = layout.frame(of: id) else { continue }
                let drawn = drawnHeights[id] ?? cell.fittingHeight(width: view.bounds.width)
                if !layout.measured(id) || abs(drawn - frame.height) > 1 || abs(cell.frame.height - frame.height) > 1 { count += 1 }
            }
            return count
        }
    }

    /// The open chat's frames, for UI tests and measurements (`MUX_FRAME_PROBE=1`):
    /// frames a following chat at rest showed away from its end, frames with part of
    /// the screen holding no cell, and frames the main thread missed.
    @MainActor
    final class PerfProbe {
        static let on = ProcessInfo.processInfo.environment["MUX_FRAME_PROBE"] == "1"
        /// The chat's bodies worked out, lists updated, and entries drawn again; cells
        /// measured, entries measured ahead off screen, and heights taken from the cache.
        static var counts = (bodies: 0, updates: 0, applies: 0, reconfigured: 0, measured: 0, premeasured: 0, hits: 0)
        private weak var scroll: ChatScroll?
        private var away = (committed: 0, shown: 0)
        private var mostAway: CGFloat = 0
        private var showedEnd = false
        private var before = 0
        private var blank = (count: 0, run: 0, longestRun: 0)
        /// Frames a cell on screen drew at another height than the list placed it at, and the most at once.
        private var stale = (frames: 0, most: 0)
        private var blankSince: CFTimeInterval?
        private var longestBlank: CFTimeInterval = 0
        private var hitches = (count: 0, total: 0.0, most: 0.0, frames: 0, first: 0.0, last: 0.0)
        /// Main-thread time spent between display frames, past what waiting took.
        private var observer: CFRunLoopObserver?
        private var link: CADisplayLink?
        /// When the list first showed rows, after it was made.
        private var made = CACurrentMediaTime()
        private var firstRows: CFTimeInterval?
        /// Main-thread time spent awake, from each wake to its next wait.
        private var busy: CFTimeInterval = 0
        private var woke: CFTimeInterval?
        private var wakeObserver: CFRunLoopObserver?

        var frames: String {
            String(
                format: "away committed %d shown %d most %.1f before %d blank %d longest %d ms %d frames attaches 1 hitches %d total %d ms most %d ms frames %d over %d ms first %d ms",
                away.committed, away.shown, mostAway, before, blank.count, Int(longestBlank * 1000), blank.longestRun,
                hitches.count, Int(hitches.total * 1000), Int(hitches.most * 1000), hitches.frames,
                Int((hitches.last - hitches.first) * 1000), Int((firstRows.map { $0 - made } ?? -0.001) * 1000))
                + String(format: " busy %d ms bodies %d updates %d applies %d redrawn %d", Int(busy * 1000),
                    Self.counts.bodies, Self.counts.updates, Self.counts.applies, Self.counts.reconfigured)
                + String(format: " measured %d premeasured %d hits %d", Self.counts.measured, Self.counts.premeasured, Self.counts.hits)
                + String(format: " stale %d most %d hz %d", stale.frames, stale.most, UIScreen.main.maximumFramesPerSecond)
        }

        func watch(_ scroll: ChatScroll) {
            guard observer == nil else { return }
            self.scroll = scroll
            made = CACurrentMediaTime()
            let observer = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.beforeWaiting.rawValue, true, 2_100_000) {
                [weak self] observer, _ in
                MainActor.assumeIsolated {
                    guard let self else { return CFRunLoopObserverInvalidate(observer) }
                    self.check(shown: false)
                }
            }
            CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
            self.observer = observer
            let wake = CFRunLoopObserverCreateWithHandler(
                nil, CFRunLoopActivity.afterWaiting.rawValue | CFRunLoopActivity.beforeWaiting.rawValue, true, 0
            ) { [weak self] observer, activity in
                MainActor.assumeIsolated {
                    guard let self else { return CFRunLoopObserverInvalidate(observer) }
                    let now = CACurrentMediaTime()
                    if activity == .afterWaiting {
                        self.woke = now
                    } else if let woke = self.woke {
                        self.busy += now - woke
                        self.woke = nil
                    }
                }
            }
            CFRunLoopAddObserver(CFRunLoopGetMain(), wake, .commonModes)
            wakeObserver = wake
            if let seconds = ProcessInfo.processInfo.environment["MUX_PERF_SCROLL"].flatMap(Double.init) { drive(seconds) }
            let link = CADisplayLink(target: Target(self), selector: #selector(Target.tick(_:)))
            // Every frame a 120 Hz screen shows.
            link.preferredFrameRateRange = CAFrameRateRange(minimum: 80, maximum: 120, preferred: 120)
            link.add(to: .main, forMode: .common)
            self.link = link
            if ProcessInfo.processInfo.environment["MUX_PERF_PRINT"] == "1" {
                let url = FileManager.default.temporaryDirectory.appendingPathComponent("perf-probe.log")
                if !FileManager.default.fileExists(atPath: url.path) { FileManager.default.createFile(atPath: url.path, contents: nil) }
                let file = try? FileHandle(forWritingTo: url)
                Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] timer in
                    MainActor.assumeIsolated {
                        guard let self, self.scroll != nil, let file else { return timer.invalidate() }
                        file.seekToEndOfFile()
                        file.write(Data("PERF probe \(Date().timeIntervalSince1970) \(self.frames)\n".utf8))
                    }
                }
            }
        }

        /// Scrolls the chat as a reader flicking through it would, without touches or UI tests:
        /// up at 2,400 points a second for `seconds`, then down to the end as fast; each step
        /// is marked in the probe's log.
        private func drive(_ seconds: Double) {
            Task { @MainActor [weak self] in
                try? await Task.sleep(nanoseconds: 6_000_000_000)
                guard let scroll = self?.scroll, let view = scroll.view else { return }
                self?.mark("up")
                scroll.release()
                // A step a frame of the screen's fastest rate.
                let rate = Double(max(view.window?.screen.maximumFramesPerSecond ?? 60, 60))
                let speed = CGFloat(2400 / rate)
                let frame = UInt64(1_000_000_000 / rate)
                var start = Date()
                while Date().timeIntervalSince(start) < seconds, view.contentOffset.y > -view.adjustedContentInset.top {
                    view.contentOffset.y = max(view.contentOffset.y - speed, -view.adjustedContentInset.top)
                    try? await Task.sleep(nanoseconds: frame)
                }
                self?.mark("down")
                start = Date()
                while Date().timeIntervalSince(start) < seconds * 2, view.contentOffset.y < scroll.end - 1 {
                    view.contentOffset.y = min(view.contentOffset.y + speed, scroll.end)
                    try? await Task.sleep(nanoseconds: frame)
                }
                scroll.follow()
                self?.mark("done")
            }
        }

        private func mark(_ step: String) {
            let url = FileManager.default.temporaryDirectory.appendingPathComponent("perf-probe.log")
            guard let file = try? FileHandle(forWritingTo: url) else { return }
            file.seekToEndOfFile()
            file.write(Data("PERF mark \(step) \(Date().timeIntervalSince1970) \(frames)\n".utf8))
        }

        private final class Target: NSObject {
            weak var probe: PerfProbe?
            init(_ probe: PerfProbe) { self.probe = probe }
            @objc func tick(_ link: CADisplayLink) {
                MainActor.assumeIsolated {
                    guard let probe else { return link.invalidate() }
                    guard probe.scroll != nil else {
                        if let observer = probe.observer { CFRunLoopObserverInvalidate(observer) }
                        return link.invalidate()
                    }
                    probe.check(shown: true)
                    probe.checkBlank()
                    probe.checkStale()
                    probe.checkHitch(link)
                }
            }
        }

        private func check(shown: Bool) {
            guard let scroll, let view = scroll.view, scroll.holdsRows, scroll.pinsEnd, view.window != nil else { return }
            let end = scroll.end
            guard end > -view.adjustedContentInset.top else { return }
            let distance = abs(end - view.contentOffset.y)
            if shown, !showedEnd, distance > 1 { before += 1 }
            if distance <= 1 {
                showedEnd = true
                return
            }
            guard showedEnd else { return }
            if shown { away.shown += 1 } else { away.committed += 1 }
            mostAway = max(mostAway, distance)
        }

        private func checkBlank() {
            guard let scroll, let view = scroll.view, scroll.holdsRows, view.window != nil else { return }
            let now = CACurrentMediaTime()
            let visible = view.visibleCells.map(\.frame).filter { $0.height > 0 }.sorted { $0.minY < $1.minY }
            var y = max(view.contentOffset.y + view.adjustedContentInset.top, 0)
            let bottom = min(view.contentOffset.y + view.bounds.height - view.adjustedContentInset.bottom, view.contentSize.height)
            var gap = visible.isEmpty
            for frame in visible where frame.maxY > y && frame.minY < bottom {
                if frame.minY > y + 160 { gap = true }
                y = frame.maxY
            }
            if y < bottom - 160 { gap = true }
            if !gap, firstRows == nil { firstRows = now }
            if gap {
                blank.count += 1
                blank.run += 1
                blank.longestRun = max(blank.longestRun, blank.run)
                let since = blankSince ?? now
                blankSince = since
                longestBlank = max(longestBlank, now - since)
            } else {
                blank.run = 0
                blankSince = nil
            }
        }

        private func checkStale() {
            guard let scroll, scroll.view?.window != nil else { return }
            let count = scroll.staleShown
            guard count > 0 else { return }
            stale.frames += 1
            stale.most = max(stale.most, count)
        }

        private func checkHitch(_ link: CADisplayLink) {
            let period = link.targetTimestamp - link.timestamp
            if hitches.frames > 0, period > 0 {
                let late = link.timestamp - hitches.last - period
                if late > period / 2 {
                    hitches.count += 1
                    hitches.total += late
                    hitches.most = max(hitches.most, late)
                }
            } else {
                hitches.first = link.timestamp
            }
            hitches.frames += 1
            hitches.last = link.timestamp
        }
    }

    /// Every move of one screen over another by the navigation stack, for measuring (`MUX_SWIPE_PROBE=1`):
    /// how late its frames came and what the main thread did meanwhile, a line each in `swipe-probe.log`
    /// in the app's temporary folder. A swipe counts from the finger's first move to the screens' rest.
    @MainActor
    final class SwipeProbe: NSObject {
        static let shared = SwipeProbe()
        static let on = ProcessInfo.processInfo.environment["MUX_SWIPE_PROBE"] == "1"
        private var link: CADisplayLink?
        private var last: CFTimeInterval = 0
        private var woke: CFTimeInterval?
        private var wokeCPU: UInt64 = 0
        /// The main thread's stretches of work since the last frame that saw no swipe: their ends, and the
        /// processor's time they took, which a busy computer leaves as it is.
        private var stretches: [(end: CFTimeInterval, length: Double)] = []
        private var swipe: Swipe?

        private struct Swipe {
            var began: CFTimeInterval
            /// The finger let go.
            var released: CFTimeInterval?
            var cancelled = false
            var interactive: Bool
            /// Each frame's lateness past one period, in ms, with whether the finger was still down.
            var late: [(ms: Double, held: Bool)] = []
            var frames = 0
        }

        func start() {
            guard Self.on, link == nil else { return }
            let link = CADisplayLink(target: self, selector: #selector(tick(_:)))
            link.preferredFrameRateRange = CAFrameRateRange(minimum: 80, maximum: 120, preferred: 120)
            link.add(to: .main, forMode: .common)
            self.link = link
            let activities = CFRunLoopActivity.afterWaiting.rawValue | CFRunLoopActivity.beforeWaiting.rawValue
            let observer = CFRunLoopObserverCreateWithHandler(nil, activities, true, 2_200_000) { [weak self] _, activity in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    let now = CACurrentMediaTime()
                    if activity == .afterWaiting {
                        self.woke = now
                        self.wokeCPU = Self.cpu()
                    } else if self.woke != nil {
                        self.stretches.append((now, Double(Self.cpu() - self.wokeCPU) / 1e6))
                        self.woke = nil
                    }
                }
            }
            CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
        }

        /// This thread's processor time, in ns.
        private static func cpu() -> UInt64 { clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID) }

        private func coordinator() -> UIViewControllerTransitionCoordinator? {
            for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
                for window in scene.windows {
                    guard let root = window.rootViewController else { continue }
                    if let found = Self.moving(root) { return found }
                }
            }
            return nil
        }

        private static func moving(_ controller: UIViewController) -> UIViewControllerTransitionCoordinator? {
            if let stack = controller as? UINavigationController, let moving = stack.transitionCoordinator { return moving }
            for child in controller.children { if let found = moving(child) { return found } }
            return nil
        }

        @objc private func tick(_ link: CADisplayLink) {
            let now = link.timestamp, period = link.targetTimestamp - link.timestamp
            defer { last = now }
            let moving = coordinator()
            if let moving {
                if swipe == nil {
                    // The work that began it ran since the last frame.
                    swipe = Swipe(began: last > 0 ? last : now, interactive: moving.initiallyInteractive)
                    stretches.removeAll { $0.end < last }
                }
                if !moving.isInteractive, swipe?.released == nil {
                    swipe?.released = now
                    swipe?.cancelled = moving.isCancelled
                }
            }
            if swipe != nil, last > 0 {
                swipe?.frames += 1
                let held = swipe?.released == nil
                swipe?.late.append((max(0, (now - last - period) * 1000), held))
            }
            if moving == nil {
                if let swipe { write(swipe, now, period) }
                swipe = nil
                stretches = []
            }
        }

        private func write(_ swipe: Swipe, _ now: CFTimeInterval, _ period: CFTimeInterval) {
            let half = period * 500
            func hitches(_ held: Bool) -> String {
                let late = swipe.late.filter { $0.held == held && $0.ms > half }.map(\.ms)
                return String(format: "%d hitches %.0f ms most %.0f", late.count, late.reduce(0, +), late.max() ?? 0)
            }
            let work = stretches.map(\.length)
            let line = String(
                format: "SWIPE at %.3f %@%@ %.0f ms frames %d | finger down: %@ | settling: %@ | main thread's processor time %.0f ms, longest %.1f, over 8.3 ms %d, over 16.7 ms %d\n",
                Date().timeIntervalSince1970 - (CACurrentMediaTime() - swipe.began), swipe.interactive ? "finger" : "tap", swipe.cancelled ? " cancelled" : "", (now - swipe.began) * 1000, swipe.frames,
                hitches(true), hitches(false), work.reduce(0, +), work.max() ?? 0, work.count { $0 > 8.3 }, work.count { $0 > 16.7 })
            let url = FileManager.default.temporaryDirectory.appendingPathComponent("swipe-probe.log")
            if !FileManager.default.fileExists(atPath: url.path) { FileManager.default.createFile(atPath: url.path, contents: nil) }
            guard let file = try? FileHandle(forWritingTo: url) else { return }
            file.seekToEndOfFile()
            file.write(Data(line.utf8))
        }
    }
#endif
