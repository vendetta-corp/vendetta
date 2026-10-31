import Foundation

/// The canvas: every live agent as a window on a board, one frame per project.
/// The server lays it out in terminal cells; the app draws it, moves it while
/// the owner drags, and keeps the owner's moves to undo.
public struct Canvas: Equatable, Sendable {
    public var asOfMs: Int64
    public var windows: [WireCanvasWindow]
    public var frames: [WireCanvasFrame]

    public init(asOfMs: Int64 = 0, windows: [WireCanvasWindow], frames: [WireCanvasFrame]) {
        self.asOfMs = asOfMs
        self.windows = windows
        self.frames = frames
    }

    /// The `canvas` reply.
    public static func parse(_ value: JSON) -> Canvas? {
        (try? value.decode(WireCanvas.self)).map { Canvas(asOfMs: $0.as_of_ms, windows: $0.windows, frames: $0.frames) }
    }

    /// Board points per terminal cell: a cell is twice as tall as it is wide.
    public static let cellWidth = 8.0
    public static let cellHeight = 16.0

    /// The room a frame keeps around its windows, in cells: its header above, a margin on the other sides.
    public static let framePad = (left: 2, right: 2, top: 3, bottom: 1)

    // MARK: Frames

    /// What a window adds to its frame's state.
    public static func frameState(of state: AgentState) -> WireFrameState {
        switch state {
        case .approval, .question: .attention
        case .running, .starting: .running
        case .idle: .ready
        case .unknown, .exited: .unknown
        }
    }

    private static let urgency: [WireFrameState] = [.attention, .running, .ready, .unknown]

    /// The most urgent of its windows' states.
    public static func frameState(_ states: [AgentState]) -> WireFrameState {
        var best = urgency.count - 1
        for state in states { best = min(best, urgency.firstIndex(of: frameState(of: state)) ?? best) }
        return urgency[best]
    }

    /// A project's frame around its windows, as the server draws it: 2 columns each side, 3 rows above, 1 below.
    public static func frame(around project: String, _ windows: [WireCanvasWindow]) -> WireCanvasFrame? {
        guard let box = CanvasRect.bounds(windows.map(\.cells)) else { return nil }
        let pad = framePad
        return WireCanvasFrame(
            project: project, state: frameState(windows.map { AgentState($0.state) }),
            x: Int32(box.x) - Int32(pad.left), y: Int32(box.y) - Int32(pad.top),
            w: UInt32(box.w) + UInt32(pad.left + pad.right), h: UInt32(box.h) + UInt32(pad.top + pad.bottom))
    }

    /// The canvas with these windows moved, in cells: their frames are drawn
    /// again around them, and every other frame stays as the server sent it.
    public func moving(_ moves: [String: CanvasCell]) -> Canvas {
        guard !moves.isEmpty else { return self }
        var moved: [String] = []
        let windows = self.windows.map { window -> WireCanvasWindow in
            guard let to = moves[window.key], to.x != Int(window.x) || to.y != Int(window.y) else { return window }
            if !moved.contains(window.project) { moved.append(window.project) }
            return window.at(to)
        }
        guard !moved.isEmpty else { return self }
        var frames = self.frames.map { frame in
            moved.contains(frame.project)
                ? Self.frame(around: frame.project, windows.filter { $0.project == frame.project }) ?? frame : frame
        }
        for project in moved where !frames.contains(where: { $0.project == project }) {
            if let frame = Self.frame(around: project, windows.filter { $0.project == project }) { frames.append(frame) }
        }
        return Canvas(asOfMs: asOfMs, windows: windows, frames: frames)
    }

    /// Everything on the board, in board points.
    public var contentBounds: CanvasRect? {
        CanvasRect.bounds(frames.map(\.cells) + windows.map(\.cells))?.points
    }

    /// The windows `keys` name, in board order.
    public func windows(_ keys: Set<String>) -> [WireCanvasWindow] {
        windows.filter { keys.contains($0.key) }
    }

    /// A drag of so many screen points, in whole cells at this zoom.
    public static func cellDelta(dx: Double, dy: Double, zoom: Double) -> CanvasCell {
        CanvasCell(x: Int((dx / zoom / cellWidth).rounded()), y: Int((dy / zoom / cellHeight).rounded()))
    }

    // MARK: Screens

    /// At most this many screens per `screens` request.
    public static let screensPerPoll = 24

    /// The chats whose screens to read: windows in view with a terminal and a
    /// chat, the selected one first and then the most central, at most `limit`.
    public static func pollOrder(
        _ windows: [WireCanvasWindow], camera: CanvasCamera, viewport: CanvasSize, selected: String? = nil,
        limit: Int = screensPerPoll
    ) -> [String] {
        let shown = camera.visible(viewport)
        let middle = shown.mid
        return windows.compactMap { window -> (topic: String, first: Bool, far: Double)? in
            let rect = window.cells.points
            guard let topic = window.topic, window.terminal, rect.intersects(shown) else { return nil }
            return (topic, window.key == selected, hypot(rect.mid.x - middle.x, rect.mid.y - middle.y))
        }
        .sorted { $0.first != $1.first ? $0.first : $0.far < $1.far }
        .prefix(limit)
        .map(\.topic)
    }

    // MARK: Edges

    /// A line from each window to every window it launched that is on the board.
    public static func edges(_ windows: [WireCanvasWindow]) -> [CanvasEdge] {
        let keys = Set(windows.map(\.key))
        return windows.compactMap { window in
            guard let parent = window.parent, parent != window.key, keys.contains(parent) else { return nil }
            return CanvasEdge(parent: parent, child: window.key)
        }
    }
}

/// A window's place in whole cells.
public struct CanvasCell: Hashable, Sendable {
    public var x: Int
    public var y: Int

    public init(x: Int, y: Int) {
        self.x = x
        self.y = y
    }
}

public struct CanvasPoint: Equatable, Sendable {
    public var x: Double
    public var y: Double

    public init(x: Double, y: Double) {
        self.x = x
        self.y = y
    }
}

public struct CanvasSize: Equatable, Sendable {
    public var w: Double
    public var h: Double

    public init(w: Double, h: Double) {
        self.w = w
        self.h = h
    }
}

public struct CanvasRect: Equatable, Sendable {
    public var x: Double
    public var y: Double
    public var w: Double
    public var h: Double

    public init(x: Double, y: Double, w: Double, h: Double) {
        self.x = x
        self.y = y
        self.w = w
        self.h = h
    }

    public var maxX: Double { x + w }
    public var maxY: Double { y + h }
    public var mid: CanvasPoint { CanvasPoint(x: x + w / 2, y: y + h / 2) }

    /// Board points from cells.
    public var points: CanvasRect {
        CanvasRect(x: x * Canvas.cellWidth, y: y * Canvas.cellHeight, w: w * Canvas.cellWidth, h: h * Canvas.cellHeight)
    }

    public func intersects(_ other: CanvasRect) -> Bool {
        x < other.maxX && other.x < maxX && y < other.maxY && other.y < maxY
    }

    public func contains(_ point: CanvasPoint) -> Bool {
        point.x >= x && point.x <= maxX && point.y >= y && point.y <= maxY
    }

    /// The smallest rectangle holding all of these; nothing for none.
    public static func bounds(_ rects: [CanvasRect]) -> CanvasRect? {
        guard let first = rects.first else { return nil }
        var (left, top, right, bottom) = (first.x, first.y, first.maxX, first.maxY)
        for rect in rects.dropFirst() {
            left = min(left, rect.x)
            top = min(top, rect.y)
            right = max(right, rect.maxX)
            bottom = max(bottom, rect.maxY)
        }
        return CanvasRect(x: left, y: top, w: right - left, h: bottom - top)
    }
}

extension WireCanvasWindow: Identifiable {
    public var id: String { key }

    /// Where it is, in cells.
    public var cells: CanvasRect { CanvasRect(x: Double(x), y: Double(y), w: Double(w), h: Double(h)) }

    public var move: WireCanvasMove { WireCanvasMove(key: key, x: x, y: y) }

    /// The same window at another place.
    public func at(_ cell: CanvasCell) -> WireCanvasWindow {
        WireCanvasWindow(
            key: key, title: title, provider: provider, project: project, state: state, detail: detail,
            updated_ms: updated_ms, topic: topic, conversation_key: conversation_key, parent: parent,
            x: Int32(cell.x), y: Int32(cell.y), w: w, h: h, terminal: terminal, peek: peek)
    }
}

extension WireCanvasFrame: Identifiable {
    public var id: String { project }
    public var cells: CanvasRect { CanvasRect(x: Double(x), y: Double(y), w: Double(w), h: Double(h)) }
}

extension WireCanvasMove {
    /// As `canvas_move` takes it.
    public var json: JSON { ["key": .string(key), "x": .number(Double(x)), "y": .number(Double(y))] }
}

// MARK: The camera

/// Where the board is: a board point `p` shows at `p * zoom + (x, y)` on screen.
public struct CanvasCamera: Equatable, Sendable {
    public var x: Double
    public var y: Double
    public var zoom: Double

    public init(x: Double, y: Double, zoom: Double) {
        self.x = x
        self.y = y
        self.zoom = zoom
    }

    public static let minZoom = 0.08
    public static let maxZoom = 2.0
    /// Each zoom button press.
    public static let zoomStep = 1.25

    public static func clamp(_ zoom: Double) -> Double { min(maxZoom, max(minZoom, zoom)) }

    /// The camera that shows all of `content` centred in the viewport, never above `most`.
    public static func fit(_ content: CanvasRect, viewport: CanvasSize, padding: Double = 48, most: Double = 1) -> CanvasCamera {
        let room = CanvasSize(w: max(1, viewport.w - 2 * padding), h: max(1, viewport.h - 2 * padding))
        let zoom = clamp(min(most, room.w / max(1, content.w), room.h / max(1, content.h)))
        return centre(on: content.mid, viewport: viewport, zoom: zoom)
    }

    /// The camera at this zoom with a board point in the middle of the viewport.
    public static func centre(on point: CanvasPoint, viewport: CanvasSize, zoom: Double) -> CanvasCamera {
        CanvasCamera(x: viewport.w / 2 - point.x * zoom, y: viewport.h / 2 - point.y * zoom, zoom: zoom)
    }

    /// Zooms keeping the board point under `at` (a viewport point) where it is.
    public func zoomed(at point: CanvasPoint, to zoom: Double) -> CanvasCamera {
        let next = Self.clamp(zoom)
        let ratio = next / self.zoom
        return CanvasCamera(x: point.x - (point.x - x) * ratio, y: point.y - (point.y - y) * ratio, zoom: next)
    }

    public func panned(dx: Double, dy: Double) -> CanvasCamera {
        CanvasCamera(x: x + dx, y: y + dy, zoom: zoom)
    }

    /// The board point under a viewport point.
    public func toBoard(_ point: CanvasPoint) -> CanvasPoint {
        CanvasPoint(x: (point.x - x) / zoom, y: (point.y - y) / zoom)
    }

    /// A board point in viewport points.
    public func toScreen(_ point: CanvasPoint) -> CanvasPoint {
        CanvasPoint(x: point.x * zoom + x, y: point.y * zoom + y)
    }

    /// A board rectangle in viewport points.
    public func toScreen(_ rect: CanvasRect) -> CanvasRect {
        CanvasRect(x: rect.x * zoom + x, y: rect.y * zoom + y, w: rect.w * zoom, h: rect.h * zoom)
    }

    /// The part of the board the viewport shows, in board points.
    public func visible(_ viewport: CanvasSize) -> CanvasRect {
        let corner = toBoard(CanvasPoint(x: 0, y: 0))
        return CanvasRect(x: corner.x, y: corner.y, w: viewport.w / zoom, h: viewport.h / zoom)
    }

    /// How far apart the board's dots are on screen: a cell multiple that never gets too dense.
    public static func dotSpacing(_ zoom: Double) -> Double {
        var spacing = Canvas.cellWidth * 3 * zoom
        while spacing < 14 { spacing *= 2 }
        return spacing
    }
}

// MARK: Edges

public struct CanvasEdge: Hashable, Sendable, Identifiable {
    public var parent: String
    public var child: String
    public var id: String { parent + ">" + child }

    public init(parent: String, child: String) {
        self.parent = parent
        self.child = child
    }
}

/// A cubic curve from `from` to `to` through two control points.
public struct EdgeRoute: Equatable, Sendable {
    public var from: CanvasPoint
    public var control1: CanvasPoint
    public var control2: CanvasPoint
    public var to: CanvasPoint

    /// A smooth curve from the middle of the parent's bottom edge to the
    /// middle of the child's top. A child that is not below its parent, as one
    /// beside it in a row of frames, is joined side to side instead, so the
    /// line never doubles back over either window. Rectangles in any one unit;
    /// `bend` is the least a curve leaves its end straight, in that unit.
    public init(parent: CanvasRect, child: CanvasRect, bend least: Double = 48) {
        if child.y >= parent.maxY {
            from = CanvasPoint(x: parent.mid.x, y: parent.maxY)
            to = CanvasPoint(x: child.mid.x, y: child.y)
            let bend = max(least, (to.y - from.y) / 2)
            control1 = CanvasPoint(x: from.x, y: from.y + bend)
            control2 = CanvasPoint(x: to.x, y: to.y - bend)
        } else {
            let right = child.mid.x >= parent.mid.x
            from = CanvasPoint(x: right ? parent.maxX : parent.x, y: parent.mid.y)
            to = CanvasPoint(x: right ? child.x : child.maxX, y: child.mid.y)
            let bend = (right ? 1 : -1) * max(least, abs(to.x - from.x) / 2)
            control1 = CanvasPoint(x: from.x + bend, y: from.y)
            control2 = CanvasPoint(x: to.x - bend, y: to.y)
        }
    }
}

// MARK: Undo

/// One of the owner's changes: where its windows were, and where they went.
public struct CanvasChange: Equatable, Sendable {
    public var before: [WireCanvasMove]
    public var after: [WireCanvasMove]

    public init(before: [WireCanvasMove], after: [WireCanvasMove]) {
        self.before = before
        self.after = after
    }

    /// The change from where windows were to where these windows are now; nothing if none moved.
    public static func between(_ before: [WireCanvasMove], _ now: [WireCanvasWindow]) -> CanvasChange? {
        let was = Dictionary(before.map { ($0.key, $0) }, uniquingKeysWith: { first, _ in first })
        let moved = now.filter { window in
            guard let old = was[window.key] else { return false }
            return old.x != window.x || old.y != window.y
        }
        guard !moved.isEmpty else { return nil }
        return CanvasChange(before: moved.compactMap { was[$0.key] }, after: moved.map(\.move))
    }

    /// These windows moved by whole cells.
    public static func moving(_ windows: [WireCanvasWindow], by delta: CanvasCell) -> CanvasChange {
        CanvasChange(
            before: windows.map(\.move),
            after: windows.map { WireCanvasMove(key: $0.key, x: $0.x + Int32(delta.x), y: $0.y + Int32(delta.y)) })
    }
}

/// The owner's moves on this device, to undo and redo.
public struct CanvasHistory: Equatable, Sendable {
    public private(set) var done: [CanvasChange] = []
    public private(set) var undone: [CanvasChange] = []
    static let kept = 100

    public init() {}

    public var canUndo: Bool { !done.isEmpty }
    public var canRedo: Bool { !undone.isEmpty }

    /// A new change; what was undone can no longer be redone.
    public mutating func record(_ change: CanvasChange) {
        done = Array((done + [change]).suffix(Self.kept))
        undone = []
    }

    /// Undoes the latest change: the moves that put its windows back that are still on the board.
    public mutating func undo(live: Set<String>) -> [WireCanvasMove]? {
        guard let last = done.popLast() else { return nil }
        undone.append(last)
        return last.before.filter { live.contains($0.key) }
    }

    public mutating func redo(live: Set<String>) -> [WireCanvasMove]? {
        guard let next = undone.popLast() else { return nil }
        done.append(next)
        return next.after.filter { live.contains($0.key) }
    }
}

// MARK: The minimap

/// How the minimap draws the board: `board * scale + (x, y)`, fitting `area` with a margin.
public struct MapScale: Equatable, Sendable {
    public var scale: Double
    public var x: Double
    public var y: Double

    public init(fitting area: CanvasRect, in size: CanvasSize, margin: Double = 8) {
        scale = min((size.w - 2 * margin) / max(1, area.w), (size.h - 2 * margin) / max(1, area.h))
        x = size.w / 2 - area.mid.x * scale
        y = size.h / 2 - area.mid.y * scale
    }

    /// The board point under a minimap point.
    public func toBoard(_ point: CanvasPoint) -> CanvasPoint {
        CanvasPoint(x: (point.x - x) / scale, y: (point.y - y) / scale)
    }

    /// A board rectangle on the minimap, at least a point a side.
    public func toMap(_ rect: CanvasRect) -> CanvasRect {
        CanvasRect(x: rect.x * scale + x, y: rect.y * scale + y, w: max(1, rect.w * scale), h: max(1, rect.h * scale))
    }
}

// MARK: Laying out on screen

/// Where the canvas's parts are on screen, for drawing and for deciding what a touch is on.
public enum CanvasLayout {
    /// A window's title bar, in board points at full size.
    public static let barHeight = 30.0
    /// Always tall enough to read and to grab, unless that takes most of a small window.
    public static let leastBar = 20.0
    public static let mostBarShare = 0.45

    /// A window's title bar height on screen.
    public static func bar(windowHeight: Double, zoom: Double) -> Double {
        min(max(barHeight * zoom, leastBar), windowHeight * mostBarShare)
    }

    /// A frame header's scale on screen: its size at full zoom, never below 0.8 of it.
    public static func labelScale(zoom: Double) -> Double { max(zoom, 0.8) }

    /// The bottom-left corner of a frame's header, on the board: over its first windows.
    public static func labelAnchor(_ frame: WireCanvasFrame) -> CanvasPoint {
        CanvasPoint(
            x: Double(Int(frame.x) + Canvas.framePad.left) * Canvas.cellWidth,
            y: Double(Int(frame.y) + Canvas.framePad.top) * Canvas.cellHeight)
    }

    /// What a touch is on, topmost first: a frame's header, then a window's
    /// menu button or title bar or body (the last drawn on top), then the board.
    public static func hit(
        _ point: CanvasPoint, canvas: Canvas, camera: CanvasCamera, labels: [(project: String, rect: CanvasRect)]
    ) -> CanvasHit {
        for label in labels.reversed() where label.rect.contains(point) { return .label(label.project) }
        for window in canvas.windows.reversed() {
            let rect = camera.toScreen(window.cells.points)
            guard rect.contains(point) else { continue }
            let bar = bar(windowHeight: rect.h, zoom: camera.zoom)
            guard point.y <= rect.y + bar else { return .body(window.key) }
            return point.x >= rect.maxX - bar ? .menu(window.key) : .bar(window.key)
        }
        return .board
    }
}

public enum CanvasHit: Equatable, Sendable {
    /// A frame's header, by project: dragging it moves the frame.
    case label(String)
    /// A window's title bar: dragging it moves the window.
    case bar(String)
    /// A window's actions button, at the end of its title bar.
    case menu(String)
    /// The rest of a window: its screen.
    case body(String)
    case board
}
