import MuxscopeKit
import SwiftUI
import UIKit

enum MarkTool: String, CaseIterable, Identifiable {
    case select, box, highlight
    var id: String { rawValue }

    var label: String {
        switch self {
        case .select: "Select"
        case .box: "Box"
        case .highlight: "Highlight"
        }
    }

    var symbol: String {
        switch self {
        case .select: "hand.point.up.left"
        case .box: "rectangle.dashed"
        case .highlight: "highlighter"
        }
    }
}

/// A picture to mark: one finger draws with the tool or, with Select, moves
/// and resizes the selected mark; two fingers pan and pinch, and drop a
/// stroke the first finger began. A tap on a mark selects it.
struct MarkCanvas: UIViewRepresentable {
    var image: UIImage?
    /// Width over height of the picture, before its image arrives.
    var aspect: Double
    var marks: [Mark]
    var selected: String?
    var tool: MarkTool
    var create: (MarkRegion) -> Void
    var select: (String?) -> Void
    var change: (String, MarkRegion) -> Void

    static let strokeWidth = 0.035

    func makeUIView(context: Context) -> CanvasScroll {
        let scroll = CanvasScroll()
        scroll.coordinator = context.coordinator
        context.coordinator.scroll = scroll
        scroll.accessibilityIdentifier = "mark-canvas"
        return scroll
    }

    func updateUIView(_ scroll: CanvasScroll, context: Context) {
        let coordinator = context.coordinator
        coordinator.parent = self
        scroll.setImage(image, aspect: aspect)
        // A note typed changes nothing drawn: only marks' places, numbers, and the selection redraw.
        scroll.overlay.show(marks, selected: selected)
    }

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    final class CanvasScroll: UIScrollView, UIScrollViewDelegate {
        let content = UIView()
        let imageView = UIImageView()
        let overlay = Overlay()
        weak var coordinator: Coordinator?
        private var aspect: Double = 1
        private var laidOutFor: CGSize = .zero
        private var imageSet = false

        init() {
            super.init(frame: .zero)
            delegate = self
            minimumZoomScale = 1
            maximumZoomScale = 6
            showsVerticalScrollIndicator = false
            showsHorizontalScrollIndicator = false
            contentInsetAdjustmentBehavior = .never
            backgroundColor = .black
            panGestureRecognizer.minimumNumberOfTouches = 2
            delaysContentTouches = false
            imageView.contentMode = .scaleAspectFit
            imageView.backgroundColor = UIColor(white: 0.12, alpha: 1)
            content.addSubview(imageView)
            content.addSubview(overlay)
            addSubview(content)
            pinchGestureRecognizer?.addTarget(self, action: #selector(twoFingers(_:)))
            panGestureRecognizer.addTarget(self, action: #selector(twoFingers(_:)))
        }

        required init?(coder: NSCoder) { fatalError() }

        func attach(_ coordinator: Coordinator) {
            let draw = UIPanGestureRecognizer(target: coordinator, action: #selector(Coordinator.pan(_:)))
            draw.maximumNumberOfTouches = 1
            draw.delegate = coordinator
            content.addGestureRecognizer(draw)
            coordinator.draw = draw
            let tap = UITapGestureRecognizer(target: coordinator, action: #selector(Coordinator.tap(_:)))
            content.addGestureRecognizer(tap)
        }

        func setImage(_ image: UIImage?, aspect: Double) {
            let changed = abs(aspect - self.aspect) > 0.0001
            self.aspect = aspect
            if imageView.image !== image { imageView.image = image }
            if changed || !imageSet {
                imageSet = true
                laidOutFor = .zero
                setNeedsLayout()
            }
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            guard bounds.size != .zero, bounds.size != laidOutFor else { return }
            // A new size (the keyboard came or went) keeps the zoom and what is
            // in the middle; a new picture starts fitted.
            let keep = laidOutFor != .zero && zoomScale > 1.01 ? zoomScale : 1
            let old = content.bounds.size
            let middle = CGPoint(x: (contentOffset.x + bounds.width / 2) / zoomScale, y: (contentOffset.y + bounds.height / 2) / zoomScale)
            laidOutFor = bounds.size
            zoomScale = 1
            let ratio = min(bounds.width / CGFloat(aspect), bounds.height)
            let size = CGSize(width: (CGFloat(aspect) * ratio).rounded(.down), height: ratio.rounded(.down))
            content.frame = CGRect(origin: .zero, size: size)
            imageView.frame = content.bounds
            overlay.frame = content.bounds
            contentSize = size
            if keep > 1, old.width > 0 {
                zoomScale = min(keep, maximumZoomScale)
                let factor = size.width / old.width * zoomScale
                let target = CGPoint(x: middle.x * factor - bounds.width / 2, y: middle.y * factor - bounds.height / 2)
                contentOffset = CGPoint(
                    x: min(max(target.x, -contentInset.left), max(-contentInset.left, contentSize.width - bounds.width)),
                    y: min(max(target.y, -contentInset.top), max(-contentInset.top, contentSize.height - bounds.height)))
            }
            center()
            overlay.contentScaleFactor = Overlay.backingScale(screen: window?.screen.scale ?? 2, zoom: zoomScale, size: overlay.bounds.size)
        }

        func viewForZooming(in scrollView: UIScrollView) -> UIView? { content }

        func scrollViewDidZoom(_ scrollView: UIScrollView) { center() }

        func scrollViewDidEndZooming(_ scrollView: UIScrollView, with view: UIView?, atScale scale: CGFloat) {
            overlay.contentScaleFactor = Overlay.backingScale(screen: window?.screen.scale ?? 2, zoom: scale, size: overlay.bounds.size)
            overlay.setNeedsDisplay()
        }

        private func center() {
            let horizontal = max(0, (bounds.width - contentSize.width) / 2)
            let vertical = max(0, (bounds.height - contentSize.height) / 2)
            contentInset = UIEdgeInsets(top: vertical, left: horizontal, bottom: vertical, right: horizontal)
        }

        @objc private func twoFingers(_ recognizer: UIGestureRecognizer) {
            if recognizer.state == .began { coordinator?.cancelStroke() }
        }
    }

    /// The marks, the one being drawn, and the selected one's handles.
    final class Overlay: DrawingView {
        private(set) var marks: [Mark] = []
        private(set) var selected: String?
        /// The region being drawn or changed, in place of its mark's; a
        /// change redraws only where it was and where it is.
        var draft: (id: String?, region: MarkRegion)? {
            didSet {
                // A mark being moved also leaves its own place.
                let moved = [oldValue?.id, draft?.id].compactMap { $0 }.compactMap { id in marks.first { $0.id == id }?.region }
                invalidate([oldValue?.region, draft?.region] + moved)
            }
        }
        /// How many times it was asked to draw everything: tests read it.
        private(set) var fullRedraws = 0

        /// What drawing shows of a mark: never its note.
        private struct Drawn: Equatable {
            let id: String
            let number: Int
            let region: MarkRegion?
        }

        func show(_ marks: [Mark], selected: String?) {
            let changed = marks.map { Drawn(id: $0.id, number: $0.number, region: $0.region) }
                != self.marks.map { Drawn(id: $0.id, number: $0.number, region: $0.region) } || selected != self.selected
            self.marks = marks
            self.selected = selected
            if changed {
                fullRedraws += 1
                setNeedsDisplay()
            }
        }

        /// Sharp when zoomed, within bounds: at most three times the screen
        /// and 4,096 pixels on its long side.
        static func backingScale(screen: CGFloat, zoom: CGFloat, size: CGSize) -> CGFloat {
            let longest = max(size.width, size.height, 1)
            return max(1, min(screen * max(zoom, 1), screen * 3, 4096 / longest))
        }

        /// Redraws where regions are, with room for their numbers and handles.
        func invalidate(_ regions: [MarkRegion?]) {
            let size = bounds.size
            guard size.width > 0, size.height > 0 else { return }
            let aspect = size.width / size.height
            var dirty = CGRect.null
            for region in regions.compactMap({ $0 }) {
                let box = region.bounds(aspect: aspect)
                dirty = dirty.union(CGRect(x: box.x * size.width, y: box.y * size.height, width: box.w * size.width, height: box.h * size.height))
            }
            guard !dirty.isNull else { return }
            setNeedsDisplay(dirty.insetBy(dx: -40, dy: -40))
        }

        override func draw(_ rect: CGRect) {
            guard let context = UIGraphicsGetCurrentContext() else { return }
            var shown = marks
            if let draft, let id = draft.id, let index = shown.firstIndex(where: { $0.id == id }) {
                shown[index].region = draft.region
            }
            MarkDrawing.draw(shown, in: bounds, context: context, selected: selected)
            if let draft, draft.id == nil {
                let preview = Mark(id: "draft", number: (marks.map(\.number).max() ?? 0) + 1, blob: "", region: draft.region)
                MarkDrawing.draw([preview], in: bounds, context: context, selected: "draft")
            }
            if let selected, let mark = shown.first(where: { $0.id == selected }), case .rect(let box) = mark.region {
                for corner in Coordinator.corners(box, in: bounds.size) {
                    let handle = CGRect(x: corner.x - 7, y: corner.y - 7, width: 14, height: 14)
                    UIColor.white.setFill()
                    UIBezierPath(ovalIn: handle).fill()
                    UIColor.black.withAlphaComponent(0.6).setStroke()
                    UIBezierPath(ovalIn: handle).stroke()
                }
            }
        }
    }

    @MainActor
    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var parent: MarkCanvas
        weak var scroll: CanvasScroll? {
            didSet { scroll?.attach(self) }
        }
        weak var draw: UIPanGestureRecognizer?
        private var start: CGPoint = .zero
        private var points: [MarkPoint] = []
        private enum Editing { case none, drawing, moving(MarkRegion), resizing(MarkRect, corner: Int) }
        private var editing: Editing = .none
        private var cancelled = false
        private var editingId: String?

        init(parent: MarkCanvas) { self.parent = parent }

        private var size: CGSize { scroll?.content.bounds.size ?? .zero }

        private func normalized(_ point: CGPoint) -> MarkPoint {
            let size = size
            guard size.width > 0, size.height > 0 else { return MarkPoint(0, 0) }
            return MarkPoint(min(max(point.x / size.width, 0), 1), min(max(point.y / size.height, 0), 1))
        }

        static func corners(_ box: MarkRect, in size: CGSize) -> [CGPoint] {
            let (x0, y0) = (box.x * size.width, box.y * size.height)
            let (x1, y1) = ((box.x + box.w) * size.width, (box.y + box.h) * size.height)
            return [CGPoint(x: x0, y: y0), CGPoint(x: x1, y: y0), CGPoint(x: x0, y: y1), CGPoint(x: x1, y: y1)]
        }

        /// The topmost mark at a point: the last drawn wins.
        private func hit(_ point: CGPoint) -> Mark? {
            let at = normalized(point)
            let slop = 14 / max(size.width, 1)
            return parent.marks.reversed().first { mark in
                guard let region = mark.region else { return false }
                let box = region.bounds(aspect: parent.aspect)
                return at.x >= box.x - slop && at.x <= box.x + box.w + slop && at.y >= box.y - slop * parent.aspect
                    && at.y <= box.y + box.h + slop * parent.aspect
            }
        }

        func cancelStroke() {
            guard case .drawing = editing else { return }
            cancelled = true
            editing = .none
            points = []
            scroll?.overlay.draft = nil
            // Ends the recognizer's gesture so its end draws nothing.
            draw?.isEnabled = false
            draw?.isEnabled = true
        }

        @objc func tap(_ tap: UITapGestureRecognizer) {
            let mark = hit(tap.location(in: scroll?.content))
            parent.select(mark?.id)
        }

        @objc func pan(_ pan: UIPanGestureRecognizer) {
            guard let scroll else { return }
            let point = pan.location(in: scroll.content)
            switch pan.state {
            case .began:
                cancelled = false
                start = point
                if parent.tool == .select {
                    let current = parent.selected.flatMap { id in parent.marks.first { $0.id == id } }
                    if let current, case .rect(let box)? = current.region,
                        let corner = Self.corners(box, in: size).firstIndex(where: { hypot($0.x - point.x, $0.y - point.y) < 22 })
                    {
                        editingId = current.id
                        editing = .resizing(box, corner: corner)
                    } else if let mark = hit(point), let region = mark.region {
                        if parent.selected != mark.id { parent.select(mark.id) }
                        editingId = mark.id
                        editing = .moving(region)
                    } else {
                        editing = .none
                        return
                    }
                } else {
                    editing = .drawing
                    points = [normalized(point)]
                }
            case .changed:
                guard !cancelled else { return }
                let now = normalized(point)
                let from = normalized(start)
                switch editing {
                case .drawing:
                    if parent.tool == .box {
                        let box = MarkRect(x: min(from.x, now.x), y: min(from.y, now.y), w: abs(now.x - from.x), h: abs(now.y - from.y))
                        scroll.overlay.draft = (nil, .rect(box))
                    } else {
                        points.append(now)
                        scroll.overlay.draft = (nil, .stroke(MarkStroke(width: MarkCanvas.strokeWidth, points: points)))
                    }
                case .moving(let region):
                    scroll.overlay.draft = (editingId, Self.moved(region, by: (now.x - from.x, now.y - from.y)))
                case .resizing(let box, let corner):
                    scroll.overlay.draft = (editingId, .rect(Self.resized(box, corner: corner, to: now)))
                case .none:
                    return
                }
            case .ended:
                defer {
                    editing = .none
                    points = []
                    scroll.overlay.draft = nil
                }
                guard !cancelled, let draft = scroll.overlay.draft else { return }
                switch editing {
                case .drawing:
                    switch draft.region {
                    case .rect(let box):
                        guard box.w > 0.02, box.h > 0.02 else { return }
                        parent.create(.rect(box.clamped()))
                    case .stroke(let stroke):
                        guard stroke.points.count >= 2 else { return }
                        parent.create(.stroke(stroke.simplified(aspect: parent.aspect)))
                    }
                case .moving, .resizing:
                    if let id = draft.id { parent.change(id, draft.region) }
                case .none:
                    return
                }
            case .cancelled, .failed:
                editing = .none
                points = []
                scroll.overlay.draft = nil
            default:
                break
            }
        }

        static func moved(_ region: MarkRegion, by delta: (Double, Double)) -> MarkRegion {
            switch region {
            case .rect(let box):
                return .rect(MarkRect(x: box.x + delta.0, y: box.y + delta.1, w: box.w, h: box.h).clamped())
            case .stroke(let stroke):
                // Kept whole inside the picture.
                let xs = stroke.points.map(\.x)
                let ys = stroke.points.map(\.y)
                let dx = min(max(delta.0, -(xs.min() ?? 0)), 1 - (xs.max() ?? 1))
                let dy = min(max(delta.1, -(ys.min() ?? 0)), 1 - (ys.max() ?? 1))
                return .stroke(MarkStroke(width: stroke.width, points: stroke.points.map { MarkPoint($0.x + dx, $0.y + dy) }))
            }
        }

        static func resized(_ box: MarkRect, corner: Int, to point: MarkPoint) -> MarkRect {
            var (x0, y0, x1, y1) = (box.x, box.y, box.x + box.w, box.y + box.h)
            switch corner {
            case 0: (x0, y0) = (point.x, point.y)
            case 1: (x1, y0) = (point.x, point.y)
            case 2: (x0, y1) = (point.x, point.y)
            default: (x1, y1) = (point.x, point.y)
            }
            return MarkRect(x: min(x0, x1), y: min(y0, y1), w: max(abs(x1 - x0), 0.02), h: max(abs(y1 - y0), 0.02)).clamped(minimum: 0.02)
        }

        /// The one-finger recognizer waits for nothing; the scroll view's
        /// two-finger gestures run beside it and cancel its stroke.
        nonisolated func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer
        ) -> Bool { true }
    }
}
