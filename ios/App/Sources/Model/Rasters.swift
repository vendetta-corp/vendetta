import MuxscopeKit
import SwiftUI
import UIKit

/// Chat windows' exchanges laid out off the board: their heights, for the room
/// the worker makes, and their pictures, shown scaled while the board zooms.
/// Each is done once per content, one a turn so no frame waits for all of
/// them, and none while the board moves. A picture stays until its next one is ready.
@MainActor
final class RasterCache {
    private var slots: [String: WindowRaster] = [:]
    private var pictures: [String: Picture] = [:]
    private var heights: [String: Height] = [:]
    /// Window keys waiting, heights first: they decide the board's layout.
    private var measuring: [String] = []
    private var drawing: [String] = []
    /// Each window's height, and the version it was laid out for.
    private var known: [String: (version: String, height: CGFloat)] = [:]
    private var pump: Task<Void, Never>?
    /// While the board moves, the work waits, so a gesture never waits for it.
    var holding = false

    private struct Picture {
        var version: String
        var scale: CGFloat
        var view: AnyView
    }

    private struct Height {
        var version: String
        var view: AnyView
        var report: (CGFloat) -> Void
    }

    func slot(_ key: String) -> WindowRaster {
        if let slot = slots[key] { return slot }
        let slot = WindowRaster()
        slots[key] = slot
        return slot
    }

    /// Draws a window's body as `version` says, unless it already is or is about to be.
    func request(_ key: String, version: String, scale: CGFloat, view: @autoclosure () -> AnyView) {
        guard slot(key).version != version, pictures[key]?.version != version else { return }
        pictures[key] = Picture(version: version, scale: scale, view: view())
        if !drawing.contains(key) { drawing.append(key) }
        run()
    }

    /// Reports the height of a window's exchange as `version` says, laid out
    /// at the reading width: at once if it already was.
    func measure(_ key: String, version: String, view: @autoclosure () -> AnyView, report: @escaping (CGFloat) -> Void) {
        if let known = known[key], known.version == version { return report(known.height) }
        guard heights[key]?.version != version else { return }
        heights[key] = Height(version: version, view: view(), report: report)
        if !measuring.contains(key) { measuring.append(key) }
        run()
    }

    /// The height of `view` laid out at `width`.
    static func height(of view: AnyView, width: CGFloat) -> CGFloat {
        UIHostingController(rootView: view).sizeThatFits(in: CGSize(width: width, height: .greatestFiniteMagnitude)).height
    }

    private func run() {
        guard pump == nil else { return }
        pump = Task { [weak self] in
            while let self, !self.measuring.isEmpty || !self.drawing.isEmpty {
                if self.holding {
                    try? await Task.sleep(nanoseconds: 50_000_000)
                    continue
                }
                if !self.measuring.isEmpty {
                    let key = self.measuring.removeFirst()
                    if let job = self.heights.removeValue(forKey: key) {
                        let height = Self.height(of: job.view, width: CanvasLayout.readingWidth)
                        self.known[key] = (job.version, height)
                        job.report(height)
                    }
                } else {
                    let key = self.drawing.removeFirst()
                    if let job = self.pictures.removeValue(forKey: key) {
                        let renderer = ImageRenderer(content: job.view)
                        renderer.scale = job.scale
                        if let image = renderer.cgImage {
                            self.slot(key).show(image, version: job.version, scale: job.scale)
                        }
                    }
                }
                // One a turn: the board keeps drawing between them.
                await Task.yield()
            }
            self?.pump = nil
        }
    }

    /// Lets go of the pictures of windows no longer drawn in detail.
    func keep(_ keys: Set<String>) {
        for key in slots.keys where !keys.contains(key) { slots[key]?.clear() }
        pictures = pictures.filter { keys.contains($0.key) }
        drawing.removeAll { !keys.contains($0) }
    }

    func clear() {
        keep([])
        heights = [:]
        measuring = []
        known = [:]
    }
}

/// One window's picture, and what it shows.
@MainActor
@Observable
final class WindowRaster {
    private(set) var image: CGImage?
    /// Each new picture, for crossfading to it.
    private(set) var generation = 0
    private(set) var scale: CGFloat = 1
    @ObservationIgnored private(set) var version = ""

    func show(_ image: CGImage, version: String, scale: CGFloat) {
        self.image = image
        self.version = version
        self.scale = scale
        generation += 1
    }

    func clear() {
        guard image != nil else { return }
        image = nil
        version = ""
    }

    /// The picture's size in points.
    var size: CGSize {
        guard let image else { return .zero }
        return CGSize(width: CGFloat(image.width) / scale, height: CGFloat(image.height) / scale)
    }
}
