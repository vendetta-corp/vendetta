import Foundation

/// The canvas, a board: every live agent as a window, one frame per project,
/// with the agents that ended before them and notes for the schedules that
/// started them. The server lays it out in terminal cells; the app draws it,
/// moves it while the owner drags, and keeps the owner's moves to undo.
public struct Board: Equatable, Sendable {
    public var asOfMs: Int64
    public var windows: [WireCanvasWindow]
    public var frames: [WireCanvasFrame]
    public var notes: [WireCanvasNote]

    public init(asOfMs: Int64 = 0, windows: [WireCanvasWindow], frames: [WireCanvasFrame], notes: [WireCanvasNote] = []) {
        self.asOfMs = asOfMs
        self.windows = windows
        self.frames = frames
        self.notes = notes
    }

    /// The `canvas` reply.
    public static func parse(_ value: JSON) -> Board? {
        (try? value.decode(WireCanvas.self)).map {
            Board(asOfMs: $0.as_of_ms, windows: $0.windows, frames: $0.frames, notes: $0.notes ?? [])
        }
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

    /// A project's frame around its windows and notes, as the server draws
    /// it: 2 columns each side, 3 rows above, 1 below, in the project's color
    /// and under its parent in the board's tree.
    public static func frame(
        around project: String, _ windows: [WireCanvasWindow], notes: [WireCanvasNote] = [], color: UInt32 = 0,
        parent: String? = nil, person: String? = nil, sharedBy: String? = nil
    ) -> WireCanvasFrame? {
        guard let box = CanvasRect.bounds(windows.map(\.cells) + notes.map(\.cells)) else { return nil }
        let pad = framePad
        return WireCanvasFrame(
            project: project, state: frameState(windows.map { AgentState($0.state) }), color: color, parent: parent,
            x: Int32(box.x) - Int32(pad.left), y: Int32(box.y) - Int32(pad.top),
            w: UInt32(box.w) + UInt32(pad.left + pad.right), h: UInt32(box.h) + UInt32(pad.top + pad.bottom),
            person: person, shared_by: sharedBy)
    }

    /// The same frame drawn again around these windows and notes, keeping its color and place in the tree.
    public static func frame(
        _ frame: WireCanvasFrame, around windows: [WireCanvasWindow], notes: [WireCanvasNote] = []
    ) -> WireCanvasFrame? {
        Self.frame(
            around: frame.project, windows, notes: notes, color: frame.color, parent: frame.parent,
            person: frame.person, sharedBy: frame.shared_by)
    }

    /// The canvas with these windows and notes moved, in cells: their frames
    /// are drawn again around them, and every other frame stays as the server sent it.
    public func moving(_ moves: [String: CanvasCell]) -> Board {
        guard !moves.isEmpty else { return self }
        var moved: [String] = []
        func target(_ key: String, project: String, x: Int32, y: Int32) -> CanvasCell? {
            guard let to = moves[key], to.x != Int(x) || to.y != Int(y) else { return nil }
            if !moved.contains(project) { moved.append(project) }
            return to
        }
        let windows = self.windows.map { window in
            target(window.key, project: window.project, x: window.x, y: window.y).map(window.at) ?? window
        }
        let notes = self.notes.map { note in target(note.key, project: note.project, x: note.x, y: note.y).map(note.at) ?? note }
        guard !moved.isEmpty else { return self }
        func around(_ project: String, like frame: WireCanvasFrame?) -> WireCanvasFrame? {
            let own = windows.filter { $0.project == project }, notes = notes.filter { $0.project == project }
            return frame.map { Self.frame($0, around: own, notes: notes) } ?? Self.frame(around: project, own, notes: notes)
        }
        var frames = self.frames.map { frame in moved.contains(frame.project) ? around(frame.project, like: frame) ?? frame : frame }
        for project in moved where !frames.contains(where: { $0.project == project }) {
            if let frame = around(project, like: nil) { frames.append(frame) }
        }
        return Board(asOfMs: asOfMs, windows: windows, frames: frames, notes: notes)
    }

    /// Everything on the board, in board points.
    public var contentBounds: CanvasRect? {
        CanvasRect.bounds(frames.map(\.cells) + windows.map(\.cells) + notes.map(\.cells))?.points
    }

    /// Where the windows and notes `keys` name are, in board order, as `canvas_move` takes it.
    public func places(_ keys: Set<String>) -> [WireCanvasMove] {
        places.filter { keys.contains($0.key) }
    }

    /// Where every window and note is.
    public var places: [WireCanvasMove] { windows.map(\.move) + notes.map(\.move) }

    /// Where a window or note is, in cells.
    public func cells(_ key: String) -> CanvasRect? {
        windows.first { $0.key == key }?.cells ?? notes.first { $0.key == key }?.cells
    }

    /// A drag of so many screen points, in whole cells at this zoom.
    public static func cellDelta(dx: Double, dy: Double, zoom: Double) -> CanvasCell {
        CanvasCell(x: Int((dx / zoom / cellWidth).rounded()), y: Int((dy / zoom / cellHeight).rounded()))
    }

    // MARK: Screens

    /// At most this many screens per `screens` request.
    public static let screensPerPoll = 24

    /// The chats whose screens to read: live windows in view with a terminal
    /// and a chat, the selected one first and then the most central, at most `limit`.
    public static func pollOrder(
        _ windows: [WireCanvasWindow], camera: CanvasCamera, viewport: CanvasSize, selected: String? = nil,
        limit: Int = screensPerPoll
    ) -> [String] {
        let shown = camera.visible(viewport)
        let middle = shown.mid
        return windows.compactMap { window -> (topic: String, first: Bool, far: Double)? in
            let rect = window.cells.points
            guard let topic = window.topic, window.terminal, window.exited != true, rect.intersects(shown) else { return nil }
            return (topic, window.key == selected, hypot(rect.mid.x - middle.x, rect.mid.y - middle.y))
        }
        .sorted { $0.first != $1.first ? $0.first : $0.far < $1.far }
        .prefix(limit)
        .map(\.topic)
    }

    // MARK: Edges

    /// A line from each window, or note, to every window it started that is on the board.
    public static func edges(_ windows: [WireCanvasWindow], notes: [WireCanvasNote] = []) -> [CanvasEdge] {
        let keys = Set(windows.map(\.key) + notes.map(\.key))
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
        CanvasRect(x: x * Board.cellWidth, y: y * Board.cellHeight, w: w * Board.cellWidth, h: h * Board.cellHeight)
    }

    public func intersects(_ other: CanvasRect) -> Bool {
        x < other.maxX && other.x < maxX && y < other.maxY && other.y < maxY
    }

    public func contains(_ point: CanvasPoint) -> Bool {
        point.x >= x && point.x <= maxX && point.y >= y && point.y <= maxY
    }

    public func contains(_ other: CanvasRect) -> Bool {
        other.x >= x && other.maxX <= maxX && other.y >= y && other.maxY <= maxY
    }

    /// Grown by `fraction` of its size on each side.
    public func expanded(by fraction: Double) -> CanvasRect {
        CanvasRect(x: x - w * fraction, y: y - h * fraction, w: w * (1 + 2 * fraction), h: h * (1 + 2 * fraction))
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

    /// The same window at another place; every other field, whatever the wire carries, kept.
    public func at(_ cell: CanvasCell) -> WireCanvasWindow {
        guard let data = try? JSONEncoder().encode(self), case .object(var fields)? = try? JSONDecoder().decode(JSON.self, from: data)
        else { return self }
        fields["x"] = .number(Double(cell.x))
        fields["y"] = .number(Double(cell.y))
        return (try? JSON.object(fields).decode(WireCanvasWindow.self)) ?? self
    }
}

extension WireCanvasNote {
    /// Its place and size in cells.
    public var cells: CanvasRect { CanvasRect(x: Double(x), y: Double(y), w: Double(w), h: Double(h)) }
    public var move: WireCanvasMove { WireCanvasMove(key: key, x: x, y: y) }

    /// The same note at another place; every other field, whatever the wire carries, kept.
    public func at(_ cell: CanvasCell) -> WireCanvasNote {
        guard let data = try? JSONEncoder().encode(self), case .object(var fields)? = try? JSONDecoder().decode(JSON.self, from: data)
        else { return self }
        fields["x"] = .number(Double(cell.x))
        fields["y"] = .number(Double(cell.y))
        return (try? JSON.object(fields).decode(WireCanvasNote.self)) ?? self
    }
}

extension WireCanvasFrame: Identifiable {
    public var id: String { project }
    public var cells: CanvasRect { CanvasRect(x: Double(x), y: Double(y), w: Double(w), h: Double(h)) }
}

extension WireCanvasSize {
    /// As `canvas` and `canvas_move` take it.
    public var json: JSON { ["key": .string(key), "h": .number(Double(h))] }

    /// The heights this client draws other than a terminal's, as `sizes` lists them, by key.
    public static func list(_ rows: [String: Int]) -> [WireCanvasSize] {
        rows.filter { $0.value != CanvasLayout.terminalRows }.sorted { $0.key < $1.key }
            .map { WireCanvasSize(key: $0.key, h: UInt32(min(CanvasLayout.mostRows, max(CanvasLayout.leastRows, $0.value)))) }
    }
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

    /// What a window brought close to read keeps clear at the visible area's edges, in points.
    public static let readingMargin = 16.0
    /// The most a window brought close to read enlarges its chat's text over a chat's own.
    public static let readingMost = 1.25

    /// The camera that brings `rect` (board points) close enough to read in
    /// `area` (viewport points): as wide as the area less its margins, where
    /// a window's chat, laid out at a phone's reading width, reads at its own
    /// size on a phone and never much larger on a wider screen; centred
    /// across, and down when it fits, else with its top at the top, to read on
    /// by panning.
    public static func reading(_ rect: CanvasRect, in area: CanvasRect) -> CanvasCamera {
        let width = min(area.w - 2 * readingMargin, CanvasLayout.readingWidth * readingMost)
        let zoom = clamp(max(1, width) / max(1, rect.w))
        let y =
            rect.h * zoom <= area.h - 2 * readingMargin
            ? area.mid.y - rect.mid.y * zoom : area.y + readingMargin - rect.y * zoom
        return CanvasCamera(x: area.mid.x - rect.mid.x * zoom, y: y, zoom: zoom)
    }

    /// This camera's zoom times `factor`, clamped, with the board point `kept`
    /// at the viewport point `at`: as a double tap zooms where the finger is.
    public func zoomed(by factor: Double, keeping kept: CanvasPoint, at point: CanvasPoint) -> CanvasCamera {
        let next = Self.clamp(zoom * factor)
        return CanvasCamera(x: point.x - kept.x * next, y: point.y - kept.y * next, zoom: next)
    }

    /// Whether it is as close as the board goes.
    public var atMostZoom: Bool { zoom >= Self.maxZoom - 1e-9 }

    /// How far, in board points, what the owner was looking at moved as the
    /// worker laid the board out anew because a window came or went or
    /// changed height: the selected window if it was in view, else the one
    /// under the view's middle, else the one in view nearest it, of those
    /// still on the board. None when
    /// nothing in view moved, or only places changed, as by the owner's own
    /// moves, which nothing moves back.
    public func movement(from old: Board, to new: Board, viewport: CanvasSize, selected: String?) -> CanvasPoint? {
        let heights = { (board: Board) in Dictionary(board.windows.map { ($0.key, $0.h) }, uniquingKeysWith: { a, _ in a }) }
        guard heights(old) != heights(new) else { return nil }
        let view = visible(viewport)
        let middle = view.mid
        // How far the view's middle is from a window: none from one under it.
        let distance = { (rect: CanvasRect) in
            hypot(max(rect.x - middle.x, 0, middle.x - rect.maxX), max(rect.y - middle.y, 0, middle.y - rect.maxY))
        }
        let shown = old.windows.filter { new.cells($0.key) != nil && $0.cells.points.intersects(view) }
        guard
            let anchor = shown.first(where: { $0.key == selected })
                ?? shown.min(by: { distance($0.cells.points) < distance($1.cells.points) }),
            let moved = new.cells(anchor.key)?.points
        else { return nil }
        let was = anchor.cells.points
        return moved.x == was.x && moved.y == was.y ? nil : CanvasPoint(x: moved.x - was.x, y: moved.y - was.y)
    }

    /// This camera moved with the board's content, so what moved by
    /// `movement` (board points) stays where it was on screen.
    public func following(_ movement: CanvasPoint) -> CanvasCamera {
        panned(dx: -movement.x * zoom, dy: -movement.y * zoom)
    }

    /// The camera `progress` (0 to 1) of the way from one to another, as an
    /// animation shows it: the zoom changes evenly in scale, and the board
    /// point under `anchor` goes straight from where it was to where it
    /// lands, so a zoom about a point keeps that point still.
    public static func between(_ from: CanvasCamera, _ to: CanvasCamera, anchor: CanvasPoint, progress: Double) -> CanvasCamera {
        let t = min(1, max(0, progress))
        if t >= 1 { return to }
        let zoom = from.zoom * pow(to.zoom / from.zoom, t)
        let start = from.toBoard(anchor)
        let end = to.toBoard(anchor)
        let kept = CanvasPoint(x: start.x + (end.x - start.x) * t, y: start.y + (end.y - start.y) * t)
        return CanvasCamera(x: anchor.x - kept.x * zoom, y: anchor.y - kept.y * zoom, zoom: zoom)
    }

    /// How far apart the board's dots are on screen: a cell multiple that never gets too dense.
    public static func dotSpacing(_ zoom: Double) -> Double {
        var spacing = Board.cellWidth * 3 * zoom
        while spacing < 14 { spacing *= 2 }
        return spacing
    }
}

// MARK: Gliding

/// The board's glide once a pan lets go moving: it keeps the finger's
/// velocity and slows as a scroll view does, each direction on its own, and
/// stops before the board's content leaves the view. All in viewport points,
/// as the camera moves, so it goes as far on screen at any zoom.
public struct CanvasGlide: Equatable, Sendable {
    /// The velocity it starts at, in viewport points per second.
    public let velocity: CanvasPoint
    /// How long it lasts, in seconds.
    public let duration: Double
    /// How far it goes in all.
    public let distance: CanvasPoint

    /// A scroll view's normal deceleration: the speed kept each millisecond.
    public static let rate = 0.998
    /// Slower than this, in points per second, a direction stops.
    public static let leastSpeed = 20.0
    /// How much of the view the content keeps filling, across and down, as a glide carries it toward an edge.
    public static let kept = 0.5

    /// The glide for a pan let go at `velocity` (viewport points per second)
    /// with `camera` showing `content` (board points) in `viewport`; none
    /// when it would not move.
    public init?(velocity: CanvasPoint, camera: CanvasCamera, content: CanvasRect?, viewport: CanvasSize) {
        let room = content.map { Self.room(for: camera, content: $0, viewport: viewport) }
        let x = Self.axis(velocity.x, room: room.map { velocity.x > 0 ? $0.right : $0.left })
        let y = Self.axis(velocity.y, room: room.map { velocity.y > 0 ? $0.down : $0.up })
        guard x.speed != 0 || y.speed != 0 else { return nil }
        self.velocity = CanvasPoint(x: x.speed, y: y.speed)
        duration = max(x.duration, y.duration)
        distance = CanvasPoint(x: Self.travel(x.speed, at: x.duration), y: Self.travel(y.speed, at: y.duration))
    }

    /// The speed lost each second, as an exponent: a scroll view's 0.998 a millisecond.
    static let decay = -log(rate) * 1000

    /// How far it has gone `t` seconds after letting go.
    public func travel(at t: Double) -> CanvasPoint {
        let t = max(0, t)
        return CanvasPoint(
            x: Self.travel(velocity.x, at: min(t, Self.duration(velocity.x))),
            y: Self.travel(velocity.y, at: min(t, Self.duration(velocity.y))))
    }

    /// Distance after `t` seconds from speed `v`, slowing exponentially.
    private static func travel(_ v: Double, at t: Double) -> Double {
        v / decay * (1 - exp(-decay * t))
    }

    /// Seconds until speed `v` slows to the least.
    private static func duration(_ v: Double) -> Double {
        abs(v) > leastSpeed ? log(abs(v) / leastSpeed) / decay : 0
    }

    /// One direction's starting speed and length, slowed from the start to
    /// stop smoothly at the edge of `room` when it would otherwise go past it.
    private static func axis(_ v: Double, room: Double?) -> (speed: Double, duration: Double) {
        guard abs(v) > leastSpeed else { return (0, 0) }
        // As far as it goes before slowing to the least speed.
        var speed = abs(v)
        if let room {
            let most = max(0, room) * decay + leastSpeed
            speed = min(speed, most)
        }
        guard speed > leastSpeed + 1e-9 else { return (0, 0) }
        let signed = v < 0 ? -speed : speed
        return (signed, duration(signed))
    }

    /// How far the camera may move each way before the content (board
    /// points) fills less than `kept` of the view across or down, or, when it
    /// is smaller than that, before any of it leaves the view. Never less than
    /// nothing: content already past that moves no farther out.
    static func room(for camera: CanvasCamera, content: CanvasRect, viewport: CanvasSize) -> (
        left: Double, right: Double, up: Double, down: Double
    ) {
        let shown = camera.toScreen(content)
        let across = min(shown.w, viewport.w * kept)
        let down = min(shown.h, viewport.h * kept)
        return (
            left: max(0, shown.maxX - across), right: max(0, viewport.w - across - shown.x),
            up: max(0, shown.maxY - down), down: max(0, viewport.h - down - shown.y))
    }
}

// MARK: Opening

/// Whether a board just opened can show, drawn as it will stay: once a
/// canvas read has come back since it opened (and with it everything the
/// server sent before, its chats' messages among them), each chat window's
/// exchange is measured as it is now, and the latest canvas was laid out with
/// the heights those make. A read that failed shows what there is at once.
/// The board waits no longer than `mostWait` after opening, whatever comes.
public struct BoardLoad: Equatable, Sendable {
    /// A canvas read finished since the board opened.
    public var read: Bool
    /// The latest read failed.
    public var failed: Bool
    /// A chat window's exchange is still to be measured as it is now.
    public var measuring: Bool
    /// The heights the board draws its windows at, as `sizes` sends them.
    public var sizes: [WireCanvasSize]
    /// The heights the latest canvas was laid out with; none before one came.
    public var laidOut: [WireCanvasSize]?

    /// The longest a board waits to show, in seconds after it opened.
    public static let mostWait = 3.0

    public init(read: Bool, failed: Bool, measuring: Bool, sizes: [WireCanvasSize], laidOut: [WireCanvasSize]?) {
        self.read = read
        self.failed = failed
        self.measuring = measuring
        self.sizes = sizes
        self.laidOut = laidOut
    }

    public var ready: Bool {
        guard read else { return false }
        return failed || (!measuring && laidOut == sizes)
    }
}

// MARK: The tree of frames

/// The line from a frame to one under it in the board's tree, in the
/// parent's color: down from the middle of the parent's bottom edge halfway
/// to the child's top, across, and down into the middle of the child's top
/// edge (board points).
public struct TreeLine: Equatable, Sendable, Identifiable {
    public var parent: String
    public var child: String
    /// The parent's project color, 0 to 11.
    public var color: UInt32
    /// The elbow's four corners, from the parent to the child.
    public var points: [CanvasPoint]
    public var id: String { parent + ">" + child }

    public init(parent: WireCanvasFrame, child: WireCanvasFrame) {
        self.parent = parent.project
        self.child = child.project
        color = parent.color
        let from = parent.cells.points
        let to = child.cells.points
        // Halfway from the parent's bottom to the child's top, wherever the child is.
        let middle = from.maxY + (to.y - from.maxY) / 2
        points = [
            CanvasPoint(x: from.mid.x, y: from.maxY), CanvasPoint(x: from.mid.x, y: middle),
            CanvasPoint(x: to.mid.x, y: middle), CanvasPoint(x: to.mid.x, y: to.y),
        ]
    }
}

extension Board {
    /// A line from each frame to every frame under it that is on the board.
    public static func treeLines(_ frames: [WireCanvasFrame]) -> [TreeLine] {
        let byProject = Dictionary(frames.map { ($0.project, $0) }, uniquingKeysWith: { first, _ in first })
        return frames.compactMap { frame in
            guard let name = frame.parent, name != frame.project, let parent = byProject[name] else { return nil }
            return TreeLine(parent: parent, child: frame)
        }
    }
}

/// A project's own color: hue `45 + 30 × color` degrees, at a lightness that
/// reads on each theme.
public enum ProjectColor {
    /// The 12 colors a project can have.
    public static let all: [UInt32] = Array(0..<12)

    /// Each color's name, by its hue: 45° amber round to 15° orange.
    public static func name(_ color: UInt32) -> String {
        ["Amber", "Lime", "Green", "Emerald", "Teal", "Sky", "Blue", "Indigo", "Violet", "Magenta", "Rose", "Orange"][
            Int(color % 12)]
    }

    public static func hue(_ color: UInt32) -> Double {
        Double((45 + 30 * Int(color % 12)) % 360)
    }

    /// The grounds it is drawn on: the board by day, a header at night.
    public static let lightGround = TermColor(r: 0xf2, g: 0xf2, b: 0xf7)
    public static let darkGround = TermColor(r: 0x1c, g: 0x1c, b: 0x1e)
    /// What a border needs to read on its ground.
    public static let minContrast = 3.0

    /// The color on the light or dark theme, for borders, headers, and lines:
    /// HSL(h, 65%, 42%) by day and HSL(h, 70%, 62%) at night, darkened or
    /// lightened where a hue would not read on its ground.
    public static func rgb(_ color: UInt32, dark: Bool) -> TermColor {
        let hue = hue(color)
        var lightness = dark ? 0.62 : 0.42
        var shown = hsl(hue, dark ? 0.70 : 0.65, lightness)
        let ground = dark ? darkGround : lightGround
        while shown.contrast(ground) < minContrast && lightness > 0.05 && lightness < 0.95 {
            lightness += dark ? 0.02 : -0.02
            shown = hsl(hue, dark ? 0.70 : 0.65, lightness)
        }
        return shown
    }

    /// HSL (hue in degrees, saturation and lightness 0 to 1) as RGB.
    public static func hsl(_ hue: Double, _ saturation: Double, _ lightness: Double) -> TermColor {
        let chroma = (1 - abs(2 * lightness - 1)) * saturation
        let h = hue.truncatingRemainder(dividingBy: 360) / 60
        let x = chroma * (1 - abs(h.truncatingRemainder(dividingBy: 2) - 1))
        let (r, g, b): (Double, Double, Double) =
            switch Int(h) {
            case 0: (chroma, x, 0)
            case 1: (x, chroma, 0)
            case 2: (0, chroma, x)
            case 3: (0, x, chroma)
            case 4: (x, 0, chroma)
            default: (chroma, 0, x)
            }
        let m = lightness - chroma / 2
        func byte(_ v: Double) -> UInt8 { UInt8(max(0, min(255, ((v + m) * 255).rounded()))) }
        return TermColor(r: byte(r), g: byte(g), b: byte(b))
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

    /// The change from where windows and notes were to where they are now; nothing if none moved.
    public static func between(_ before: [WireCanvasMove], _ now: [WireCanvasMove]) -> CanvasChange? {
        let was = Dictionary(before.map { ($0.key, $0) }, uniquingKeysWith: { first, _ in first })
        let moved = now.filter { place in
            guard let old = was[place.key] else { return false }
            return old.x != place.x || old.y != place.y
        }
        guard !moved.isEmpty else { return nil }
        return CanvasChange(before: moved.compactMap { was[$0.key] }, after: moved)
    }

    /// These windows and notes moved by whole cells.
    public static func moving(_ places: [WireCanvasMove], by delta: CanvasCell) -> CanvasChange {
        CanvasChange(
            before: places,
            after: places.map { WireCanvasMove(key: $0.key, x: $0.x + Int32(delta.x), y: $0.y + Int32(delta.y)) })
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

    /// A frame header's scale on screen: its size at full zoom, never below 0.65 of it.
    public static func labelScale(zoom: Double) -> Double { max(zoom, 0.65) }

    /// The bottom-left corner of a frame's header, on the board: over its first windows.
    public static func labelAnchor(_ frame: WireCanvasFrame) -> CanvasPoint {
        CanvasPoint(
            x: Double(Int(frame.x) + Board.framePad.left) * Board.cellWidth,
            y: Double(Int(frame.y) + Board.framePad.top) * Board.cellHeight)
    }

    /// What a touch is on, topmost first: a frame's header, then a window's
    /// menu button or title bar or body (the last drawn on top), then a note, then the board.
    public static func hit(
        _ point: CanvasPoint, canvas: Board, camera: CanvasCamera, labels: [(project: String, rect: CanvasRect)]
    ) -> CanvasHit {
        for label in labels.reversed() where label.rect.contains(point) { return .label(label.project) }
        for window in canvas.windows.reversed() {
            let rect = camera.toScreen(window.cells.points)
            guard rect.contains(point) else { continue }
            let bar = bar(windowHeight: rect.h, zoom: camera.zoom)
            guard point.y <= rect.y + bar else { return .body(window.key) }
            return point.x >= rect.maxX - bar ? .menu(window.key) : .bar(window.key)
        }
        for note in canvas.notes.reversed() where camera.toScreen(note.cells.points).contains(point) { return .note(note.key) }
        return .board
    }
}

extension CanvasLayout {
    /// The width a window's chat is laid out at, in points: a phone's reading width.
    public static let readingWidth = 360.0
    /// The heights the board takes, in rows; a window's terminal is 24.
    public static let leastRows = 8
    public static let mostRows = 400
    public static let terminalRows = 24

    /// A Chat view window's height in rows: its title bar, and its chat laid
    /// out `content` points tall at the reading width and drawn across the
    /// window's 80 columns, rounded up to whole rows.
    public static func rows(content: Double, columns: Int = 80) -> Int {
        let points = barHeight + max(0, content) * Double(columns) * Board.cellWidth / readingWidth
        return min(mostRows, max(leastRows, Int((points / Board.cellHeight).rounded(.up))))
    }

    /// The least width on screen at which a window's text is drawn to be read; smaller, its rows are bars.
    public static let leastDetail = 72.0
    /// How far around the view windows are drawn in detail, as a share of the view on each side.
    public static let detailMargin = 0.5

    /// Chat windows drawn closer than this are drawn live rather than kept as pictures.
    public static let mostPictureZoom = 1.1
    /// Chat windows drawn at up to this zoom share one picture; closer, another.
    public static let farPictureZoom = 0.4

    /// The zoom a chat window's picture is drawn at for this zoom: the far one
    /// for the board seen whole, else the close one, so a picture is only ever
    /// drawn smaller, never enlarged; none above the most, where windows are drawn live.
    public static func pictureZoom(_ zoom: Double) -> Double? {
        guard zoom > 0, zoom <= mostPictureZoom else { return nil }
        return zoom <= farPictureZoom ? farPictureZoom : mostPictureZoom
    }

    /// Whether a window's text is drawn to be read: wide enough on screen at
    /// this zoom, and within the region around the view.
    public static func detailed(_ window: WireCanvasWindow, zoom: Double, region: CanvasRect?) -> Bool {
        let rect = window.cells.points
        return rect.w * zoom >= leastDetail && (region.map(rect.intersects) ?? true)
    }

    /// The region to draw in detail for this view: the view with a margin
    /// around it, kept while the view stays inside it and is not far smaller,
    /// so a pan redraws only as it nears the edge. Nil keeps the current one.
    public static func detailRegion(current: CanvasRect?, visible: CanvasRect) -> CanvasRect? {
        if let current, current.contains(visible), current.w * current.h <= 16 * visible.w * visible.h { return nil }
        return visible.expanded(by: detailMargin)
    }

    /// The window a press at this point is on, title bar, menu, or screen;
    /// none on a frame's header or the board.
    public static func window(
        at point: CanvasPoint, canvas: Board, camera: CanvasCamera, labels: [(project: String, rect: CanvasRect)]
    ) -> WireCanvasWindow? {
        switch hit(point, canvas: canvas, camera: camera, labels: labels) {
        case .bar(let key), .body(let key), .menu(let key): canvas.windows.first { $0.key == key }
        case .label, .note, .board: nil
        }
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
    /// A note, by key: a tap opens its schedule, dragging it moves it.
    case note(String)
    case board
}
