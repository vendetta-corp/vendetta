import MuxscopeKit
import SwiftUI
import UIKit
import UIKit.UIGestureRecognizerSubclass

/// The overview: every live agent's terminal as a window on a board, one
/// frame per project, lines from each agent to those it launched, and the
/// overview's lists a tap away. The owner pans, zooms, drags windows and
/// frames (saved on the server for every app), and prompts the selected window.
struct CanvasScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase
    /// The lists, over the board where there is no room beside it.
    @State private var lists = false
    /// The lists beside the board where there is room.
    @AppStorage("canvasPanel") private var panel = true
    @State private var width: CGFloat = 0
    /// When the board opened, which it waits from to show.
    @State private var opening: BoardOpening?
    /// The board has been read since it opened: rereads wait a moment, so a burst of changes reads once.
    @State private var primed = false

    /// Wide enough for the lists beside a board that still shows its windows.
    private var roomy: Bool { width >= 900 }

    /// Changes whenever an agent appears, leaves, or changes state.
    private var agentStates: String {
        model.listing.topics.sorted { $0.key < $1.key }.map { "\($0.key):\($0.value.state.rawValue)" }.joined(separator: ",")
    }

    var body: some View {
        HStack(spacing: 0) {
            board
            if roomy && panel {
                Divider()
                OverviewLists().frame(width: 360)
            }
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        .navigationTitle("Overview")
        .navigationBarTitleDisplayMode(.inline)
        // Swipes move around the board; only the Back button leaves it.
        .background { NoBackSwipe().frame(width: 0, height: 0) }
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                // Every recent ended agent, or only those that started live ones.
                Toggle(isOn: Binding(get: { model.canvasExited }, set: { on in
                    Haptics.select()
                    Task { await model.setCanvasExited(on) }
                })) {
                    Image(systemName: "clock.arrow.circlepath")
                }
                .toggleStyle(.button)
                .accessibilityLabel("Show Ended Agents")
                .accessibilityHint("Every recent ended agent, not only those that started one still running")
                .accessibilityIdentifier("canvas-exited")
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    Haptics.select()
                    if roomy { panel.toggle() } else { lists = true }
                } label: {
                    Image(systemName: "list.bullet.rectangle.portrait")
                }
                .accessibilityLabel("Lists")
                .accessibilityHint("What needs you, what comes up, today's tasks, and what ended")
                .accessibilityIdentifier("canvas-lists")
            }
        }
        .sheet(isPresented: $lists) {
            NavigationStack {
                OverviewLists()
                    .navigationTitle("Overview")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) { Button("Done") { lists = false } }
                    }
            }
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
        }
        // A chat, task, or schedule opened from the lists shows at once.
        .onChange(of: model.path) { lists = false }
        // Reread when agents change, and every 10 seconds while the board shows;
        // the lists' clock-driven parts each minute.
        .task(id: "\(model.link == .online)|\(agentStates)") {
            guard model.link == .online else { return }
            if primed {
                try? await Task.sleep(nanoseconds: 300_000_000)
                guard !Task.isCancelled else { return }
            }
            primed = true
            await model.refreshCanvas()
            await model.refreshOverview()
        }
        .onAppear {
            if opening == nil { opening = BoardOpening(reads: model.canvasReads, at: ProcessInfo.processInfo.systemUptime) }
        }
        .task(id: scenePhase == .active && model.link == .online) {
            guard scenePhase == .active, model.link == .online else { return }
            var ticks = 0
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 10_000_000_000)
                guard !Task.isCancelled else { return }
                ticks += 1
                await model.refreshCanvas()
                if ticks % 6 == 0 { await model.refreshOverview() }
            }
        }
    }

    @ViewBuilder private var board: some View {
        if let canvas = model.shownCanvas {
            BoardSurface(
                canvas: canvas, opening: opening ?? BoardOpening(reads: model.canvasReads, at: ProcessInfo.processInfo.systemUptime))
        } else if let error = model.canvasError {
            ContentUnavailableView("Canvas Unavailable", systemImage: "square.grid.2x2", description: Text(error))
        } else {
            BoardLoading()
        }
    }
}

/// When the board opened: the canvas reads finished by then, and the time.
struct BoardOpening: Equatable {
    var reads: Int
    var at: TimeInterval
}

/// The board while it is read and laid out.
struct BoardLoading: View {
    var body: some View {
        ProgressView("Reading the canvas")
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .accessibilityIdentifier("canvas-loading")
    }
}

// MARK: The board

extension WireCanvasFrame {
    /// The project's own color, as it reads on this theme.
    func tint(dark: Bool) -> Color { Color(ProjectColor.rgb(color, dark: dark)) }
}

extension WireFrameState {
    /// A frame's header dot by what its agents need: red asks, amber works, green is ready, grey is unknown.
    var color: Color {
        switch self {
        case .attention: .red
        case .running: Color(red: 0.96, green: 0.64, blue: 0.12)
        case .ready: .green
        case .unknown: .gray
        }
    }

    var label: String {
        switch self {
        case .attention: "Needs you"
        case .running: "Working"
        case .ready: "Ready"
        case .unknown: "Unknown"
        }
    }
}

/// Windows being dragged, and by how many cells.
private struct WindowDrag: Equatable {
    var keys: [String]
    var delta: CanvasCell
}

/// What a gesture started on, and what it moves from.
private enum GestureStart {
    case pan(CanvasCamera)
    case windows([String], select: String?)
    case pinch(CanvasCamera, at: CanvasPoint)
}

/// The board itself: dots, frames, lines, windows, and the controls over them.
struct BoardSurface: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dynamicTypeSize) private var typeSize
    @AppStorage(ChatView.thinkingKey) private var showThinking = true
    @AppStorage(ChatView.toolsKey) private var showTools = true
    let canvas: Board
    /// When the board opened: it shows once laid out as it will stay (`BoardLoad`).
    let opening: BoardOpening
    /// Shown: once it has, nothing hides it again.
    @State private var revealed = false
    /// The camera the board is drawn for; `live` moves it while a gesture
    /// runs, and the board is drawn again, sharp, once it ends.
    @State private var camera: CanvasCamera?
    @State private var live: CanvasCamera?
    /// Until the owner moves the board, it keeps everything in view.
    @State private var fitting = true
    @State private var size = CGSize.zero
    @State private var selected: String?
    @State private var drag: WindowDrag?
    @State private var start: GestureStart?
    @State private var history = CanvasHistory()
    @State private var confirmTidy = false
    @State private var tidying = false
    @State private var stopping: Topic?
    /// An ended conversation to resume, once the owner confirms.
    @State private var resuming: HistoryEntry?
    /// The chat whose long-press menu was last used, and the action chosen there.
    @State private var acting: String?
    @State private var request: ChatActionRequest?
    /// An animated move of the camera, and where it lands.
    @State private var flight: Task<Void, Never>?
    @State private var landing: CanvasCamera?
    /// A tapped window to bring close once the prompt box it brings up has made room.
    @State private var focusing: String?
    /// Where windows' text is drawn to be read: around the view, moved only as the view nears its edge.
    @State private var detail: CanvasRect?
    /// Every window's chat, or every window's terminal, as this device keeps it.
    @AppStorage(CanvasMode.key) private var mode = CanvasMode.standard
    /// Each Chat view window's whole exchange, as tall as it lays out at the
    /// reading width, and the version of it measured.
    @State private var measured: [String: ExchangeMeasurer.Measure] = [:]
    /// A redraw at the zoom a gesture rests at.
    @State private var sharpen: Task<Void, Never>?
    /// Each frame of a glide after a pan lets go moving.
    @State private var clock = FrameClock()

    /// Room the toolbar keeps at the bottom when the board fits.
    static let toolbarRoom = 64.0

    /// The windows with a chat here, whose exchanges Chat view measures.
    private var chats: [ExchangeMeasurer.Chat] {
        canvas.windows.compactMap { window in
            window.topic.flatMap { model.listing.topics[$0] != nil ? ExchangeMeasurer.Chat(key: window.key, topic: $0) : nil }
        }
    }

    /// Whether a Chat view window's exchange is still to be measured as it is now.
    private var measuring: Bool {
        mode == .chat
            && chats.contains { chat in
                measured[chat.key]?.version
                    != ExchangeMeasurer.version(
                        model, topic: chat.topic, showThinking: showThinking, showTools: showTools, typeSize: typeSize)
            }
    }

    /// The heights the board draws its windows at, in rows: in Chat view as
    /// tall as their whole exchange, else a terminal's.
    private var rows: [String: Int] {
        guard mode == .chat else { return [:] }
        let live = Set(shown.windows.map(\.key))
        return measured.filter { live.contains($0.key) }.mapValues { CanvasLayout.rows(content: Double($0.height)) }
    }

    /// Sends the heights once every exchange is measured as it is now, so the board is laid out once for all of them.
    private func proposeRows() {
        guard !measuring else { return }
        model.proposeCanvasRows(rows)
    }

    /// What the board waits on before it first shows.
    private var load: BoardLoad {
        BoardLoad(
            read: model.canvasReads > opening.reads, failed: model.canvasError != nil, measuring: measuring,
            sizes: WireCanvasSize.list(rows), laidOut: model.canvasLaidOut)
    }

    /// Shows the board, laid out as it will stay, with all of it in view.
    private func showBoard() {
        guard !revealed else { return }
        fitting = true
        fitAll()
        withAnimation(.easeOut(duration: 0.2)) { revealed = true }
    }

    /// Keeps the pictures of windows drawn in detail, and lets go of the rest.
    private func keepPictures() {
        guard let camera else { return }
        model.rasters.keep(
            Set(shown.windows.filter { CanvasLayout.detailed($0, zoom: camera.zoom, region: detail) }.map(\.key)))
    }

    /// Keeps the region drawn in detail around the view.
    private func track() {
        // Not while the board moves: a gesture never waits for a redraw.
        guard !model.rasters.holding else { return }
        guard let current, size.width > 0 else { return }
        if let next = CanvasLayout.detailRegion(
            current: detail, visible: current.visible(CanvasSize(w: size.width, h: size.height)))
        {
            detail = next
        }
    }

    /// The board as drawn: windows being dragged where they are now.
    private var shown: Board {
        guard let drag, drag.delta != CanvasCell(x: 0, y: 0) else { return canvas }
        return canvas.moving(
            Dictionary(
                uniqueKeysWithValues: canvas.places(Set(drag.keys)).map {
                    ($0.key, CanvasCell(x: Int($0.x) + drag.delta.x, y: Int($0.y) + drag.delta.y))
                }))
    }

    private var current: CanvasCamera? { live ?? camera }

    private var selectedWindow: WireCanvasWindow? {
        selected.flatMap { key in shown.windows.first { $0.key == key } }
    }

    var body: some View {
        let shown = shown
        let dark = scheme == .dark
        GeometryReader { geo in
            ZStack(alignment: .topLeading) {
                if let camera, let current {
                    BoardDots(camera: current)
                    // The board at its own size, its origin at the viewport's, which it never resizes.
                    let extent = BoardContent.extent(shown, zoom: camera.zoom)
                    BoardContent(
                        canvas: shown, zoom: camera.zoom, selected: selected, dark: dark, detail: detail, mode: mode,
                        choose: { choose($1, for: $0) }, resume: { resuming = $0 })
                        .equatable()
                        .fixedSize()
                        .position(x: extent.width / 2, y: extent.height / 2)
                        .scaleEffect(current.zoom / camera.zoom, anchor: .topLeading)
                        .offset(x: current.x, y: current.y)
                }
                if canvas.windows.isEmpty {
                    ContentUnavailableView(
                        "No Agents Running", systemImage: "square.grid.2x2",
                        description: Text("Start one with New Agent; each shows here in its project's frame.")
                    )
                    .frame(width: geo.size.width, height: geo.size.height)
                    .allowsHitTesting(false)
                }
                // Over everything drawn: every touch on the board is the board's,
                // whatever a window shows where it lands.
                BoardTouches(handler: handler(shown))
                    .accessibilityHidden(true)
            }
            .frame(width: geo.size.width, height: geo.size.height, alignment: .topLeading)
            .clipped()
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("canvas-board")
            .onAppear { resize(geo.size) }
            .onChange(of: geo.size) { _, size in resize(size) }
            // A board left while it glides stays where it got to.
            .onDisappear {
                if gliding {
                    halt()
                    settle()
                }
            }
        }
        // Until it is laid out as it will stay, the board is drawn unseen, so
        // its pictures and heights are ready, and only once shown takes a touch.
        .opacity(revealed ? 1 : 0)
        .allowsHitTesting(revealed)
        .background(Color(uiColor: .systemGroupedBackground))
        .overlay {
            if !revealed { BoardLoading() }
        }
        .overlay(alignment: .bottom) {
            if revealed, let current {
                toolbar(current).padding(.bottom, 10)
            }
        }
        .overlay(alignment: .topTrailing) {
            if revealed, let current, !canvas.windows.isEmpty {
                BoardMinimap(canvas: shown, camera: current, viewport: size, onMove: { centre($0, ended: $1) })
                    .padding(10)
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if let window = selectedWindow {
                CanvasPrompt(window: window, close: { selected = nil }, stop: { stopping = $0 }, resume: { resuming = $0 })
                    .id(window.key)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(.snappy(duration: 0.25), value: selected)
        .onChange(of: camera) { track() }
        .onChange(of: detail) { keepPictures() }
        // While a gesture or a move goes on, nothing is laid out: the board, its
        // windows' pictures among it, moves and scales whole. As soon as it rests,
        // or ends, it is drawn again at its zoom and the pictures it needs follow.
        .onChange(of: live) { _, live in
            sharpen?.cancel()
            model.rasters.holding = live != nil
            guard let live else { return track() }
            sharpen = Task { @MainActor in
                try? await Task.sleep(nanoseconds: 150_000_000)
                guard !Task.isCancelled, let rest = self.live, rest == live else { return }
                model.rasters.holding = false
                self.camera = rest
                track()
            }
        }
        .onChange(of: canvas.contentBounds) { if fitting { fitAll() } }
        // Laid out anew, the board keeps what the owner looks at where it is.
        .onChange(of: canvas) { old, new in keepInView(old, new) }
        .onChange(of: canvas.windows.map(\.key)) { _, keys in
            if let selected, !keys.contains(selected) { self.selected = nil }
        }
        // The screens of the windows in view, about once a second.
        // Only while windows show their terminals.
        .task(id: scenePhase == .active && mode.readsScreens) {
            guard scenePhase == .active, mode.readsScreens else { return }
            try? await Task.sleep(nanoseconds: 100_000_000)
            while !Task.isCancelled {
                // Not while the board moves: screens wait for it to rest.
                if live == nil, let camera, let board = model.shownCanvas, size.width > 0 {
                    let topics = Board.pollOrder(
                        board.windows, camera: camera, viewport: CanvasSize(w: size.width, h: size.height), selected: selected)
                    await model.readScreens(topics)
                }
                try? await Task.sleep(nanoseconds: 1_000_000_000)
            }
        }
        .background {
            if mode == .chat {
                ExchangeMeasurer(chats: chats, report: { measured[$0] = $1 })
                    .equatable()
            }
        }
        .onChange(of: measured) { proposeRows() }
        .onChange(of: mode, initial: true) { proposeRows() }
        // The board shows once it is laid out as it will stay, or once it has waited long enough.
        .onChange(of: revealed ? nil : load, initial: true) { _, load in
            if load?.ready == true { showBoard() }
        }
        .task {
            let wait = opening.at + BoardLoad.mostWait - ProcessInfo.processInfo.systemUptime
            if wait > 0 { try? await Task.sleep(nanoseconds: UInt64(wait * 1_000_000_000)) }
            guard !Task.isCancelled else { return }
            showBoard()
        }
        // What a window's long-press menu chose, carried out as its ⋯ menu would.
        .background {
            if let id = acting, let topic = model.listing.topics[id] {
                Color.clear
                    .modifier(
                        ChatActions(
                            topic: topic, title: topic.master ? "Master" : topic.title, stop: { stopping = $0 },
                            interrupt: true, placement: .requests, request: $request)
                    )
                    .id(id)
            }
        }
        .confirmationDialog("Tidy the board?", isPresented: $confirmTidy, titleVisibility: .visible) {
            Button("Tidy") { tidy() }
        } message: {
            Text("Lays every window out again in its project's frame, for every app. Undo puts them back.")
        }
        .confirmationDialog(
            "Stop \(stopping.map { model.listing.displayName($0.id) } ?? "")?",
            isPresented: Binding(get: { stopping != nil }, set: { if !$0 { stopping = nil } }), titleVisibility: .visible
        ) {
            if let topic = stopping {
                Button("Stop Agent", role: .destructive) { Task { await model.stop(topic: topic.id) } }
            }
        } message: {
            Text("The agent process exits; its conversation is kept and can be resumed from History.")
        }
        .confirmationDialog(
            "Resume \(resuming?.title ?? "")?", isPresented: Binding(get: { resuming != nil }, set: { if !$0 { resuming = nil } }),
            titleVisibility: .visible
        ) {
            if let entry = resuming {
                Button("Resume") { Task { await model.resume(entry) } }
            }
        } message: {
            Text("Restores the conversation in a new pane of \(resuming?.project ?? "its project")'s Agents window.")
        }
        // An ended window offers Resume from history, so history is read as ended windows show.
        .task(id: canvas.windows.filter { $0.exited == true }.map(\.conversation_key)) {
            if canvas.windows.contains(where: { $0.exited == true }) { await model.refreshHistory() }
        }
    }

    // MARK: The camera

    /// Keeps everything in view while the board fits, except when the prompt
    /// box or the keyboard only makes it shorter, which would move what the owner is using.
    private func resize(_ next: CGSize) {
        let wider = next.width != size.width
        let shorter = next.height < size.height
        size = next
        defer { track() }
        if let key = focusing {
            focus(on: key)
        } else if camera == nil || (fitting && (wider || selected == nil)) {
            fitAll()
        } else if shorter {
            reveal()
        }
    }

    /// Pans the selected window up into view when the keyboard, or the
    /// prompt box of a window selected without a tap, covers it, keeping its
    /// title bar on screen.
    private func reveal() {
        guard let camera, live == nil, landing == nil, let window = selectedWindow else { return }
        let rect = camera.toScreen(window.cells.points)
        let bottom = size.height - Self.toolbarRoom
        guard rect.maxY > bottom else { return }
        let lift = min(rect.maxY - bottom, max(0, rect.y - 8))
        if lift > 0 { self.camera = camera.panned(dx: 0, dy: -lift) }
    }

    /// Shows every window, above the toolbar.
    private func fitAll() {
        guard let fit = fitCamera else { return }
        land()
        camera = fit
    }

    /// The camera that shows every window, above the toolbar.
    private var fitCamera: CanvasCamera? {
        guard size.width > 0, size.height > Self.toolbarRoom else { return nil }
        let room = CanvasSize(w: size.width, h: size.height - Self.toolbarRoom)
        let board = model.shownCanvas ?? canvas
        return board.contentBounds.map { CanvasCamera.fit($0, viewport: room, padding: 16) }
            ?? CanvasCamera.centre(on: CanvasPoint(x: 0, y: 0), viewport: room, zoom: 1)
    }

    // MARK: Animated moves

    /// Moves the camera to `target` over a moment, keeping the board point
    /// under `anchor` on a straight course, then draws the board sharp there.
    /// A new move, a gesture, or a button stops it where it is.
    private func fly(to target: CanvasCamera, anchor: CGPoint, duration: Double = 0.3) {
        guard let from = current else { return }
        flight?.cancel()
        clock.stop()
        landing = target
        let anchor = CanvasPoint(x: anchor.x, y: anchor.y)
        flight = Task { @MainActor in
            let start = ProcessInfo.processInfo.systemUptime
            while !Task.isCancelled {
                let t = min(1, (ProcessInfo.processInfo.systemUptime - start) / duration)
                // Ease out: quick at first, settling gently.
                live = CanvasCamera.between(from, target, anchor: anchor, progress: 1 - pow(1 - t, 3))
                if t >= 1 { break }
                try? await Task.sleep(nanoseconds: 16_000_000)
            }
            guard !Task.isCancelled else { return }
            camera = target
            live = nil
            landing = nil
            flight = nil
        }
    }

    /// Keeps a board let go moving on at the finger's `velocity` (points per
    /// second), slowing as a scroll view does and stopping before its content
    /// leaves the view. Each frame moves it whole, as a pan does; it is drawn
    /// sharp where it stops. A touch, a gesture, or a button stops it where it is.
    private func glide(_ velocity: CGPoint) {
        guard let from = current, size.width > 0,
            let glide = CanvasGlide(
                velocity: CanvasPoint(x: velocity.x, y: velocity.y), camera: from, content: shown.contentBounds,
                viewport: CanvasSize(w: size.width, h: size.height))
        else { return settle() }
        halt()
        live = from
        clock.run { elapsed in
            let travel = glide.travel(at: elapsed)
            live = from.panned(dx: travel.x, dy: travel.y)
            guard elapsed >= glide.duration else { return }
            clock.stop()
            settle()
        }
    }

    private var gliding: Bool { clock.running }

    /// Stops a move where it is, as a gesture takes over.
    private func halt() {
        flight?.cancel()
        flight = nil
        clock.stop()
        landing = nil
        focusing = nil
    }

    /// Selects a tapped window and brings it close enough to read: as wide as
    /// the board's visible area, above the toolbar and the prompt box it
    /// brings up, its top in view (`CanvasCamera.reading`). With the prompt
    /// box already up, at once; else once it has made room. A tap on the
    /// selected window brings it there again.
    private func select(tapped key: String) {
        let promptShows = selected != nil
        if selected != key { Haptics.select() }
        selected = key
        fitting = false
        if promptShows {
            focus(on: key)
        } else {
            focusing = key
            // If the board's size never changes, as beside the lists, it comes close anyway.
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: 350_000_000)
                if focusing == key { focus(on: key) }
            }
        }
    }

    private func focus(on key: String) {
        focusing = nil
        guard let window = shown.windows.first(where: { $0.key == key }), size.width > 0, size.height > Self.toolbarRoom else {
            return
        }
        let area = CanvasRect(x: 0, y: 0, w: size.width, h: size.height - Self.toolbarRoom)
        let target = CanvasCamera.reading(window.cells.points, in: area)
        fly(to: target, anchor: CGPoint(x: area.mid.x, y: area.mid.y))
    }

    /// Ends any move and drawn-ahead view, so the camera can be set at once.
    private func land() {
        halt()
        live = nil
    }

    /// Twice as close where the finger is, as in Maps, from where a move under
    /// way lands, as after the first tap of a double tap brought a window
    /// close; at the closest, back to everything.
    private func zoomIn(at point: CGPoint) {
        guard let current else { return }
        focusing = nil
        let base = landing ?? current
        if base.atMostZoom {
            guard let fit = fitCamera else { return }
            fitting = true
            fly(to: fit, anchor: CGPoint(x: size.width / 2, y: size.height / 2))
            return
        }
        fitting = false
        let at = CanvasPoint(x: point.x, y: point.y)
        fly(to: base.zoomed(by: 2, keeping: current.toBoard(at), at: at), anchor: point)
    }

    /// Half as close around two fingers' midpoint.
    private func zoomOut(at point: CGPoint) {
        guard let current else { return }
        focusing = nil
        fitting = false
        let at = CanvasPoint(x: point.x, y: point.y)
        fly(to: (landing ?? current).zoomed(by: 0.5, keeping: current.toBoard(at), at: at), anchor: point)
    }

    private func zoom(by factor: Double) {
        guard let current else { return }
        Haptics.select()
        fitting = false
        land()
        camera = current.zoomed(at: CanvasPoint(x: size.width / 2, y: size.height / 2), to: current.zoom * factor)
    }

    private func zoom(to zoom: Double) {
        guard let current else { return }
        Haptics.select()
        fitting = false
        land()
        camera = current.zoomed(at: CanvasPoint(x: size.width / 2, y: size.height / 2), to: zoom)
    }

    /// Puts a board point in the middle, from the minimap; drawn sharp once the finger lifts.
    private func centre(_ point: CanvasPoint, ended: Bool) {
        guard let current else { return }
        halt()
        fitting = false
        let next = CanvasCamera.centre(on: point, viewport: CanvasSize(w: size.width, h: size.height), zoom: current.zoom)
        if ended {
            camera = next
            live = nil
        } else {
            live = next
        }
    }

    private func settle() {
        if let live { camera = live }
        live = nil
    }

    /// Keeps what the owner looks at where it is on screen as the worker lays
    /// the board out anew (`CanvasCamera.movement`), under a gesture too. A
    /// glide stops where it is, and an animated move lands, first.
    private func keepInView(_ old: Board, _ new: Board) {
        guard !fitting, let base = current, size.width > 0,
            let moved = base.movement(from: old, to: new, viewport: CanvasSize(w: size.width, h: size.height), selected: selected)
        else { return }
        if gliding {
            halt()
            settle()
        } else if let target = landing {
            land()
            camera = target
        }
        camera = camera?.following(moved)
        live = live?.following(moved)
        switch start {
        case .pan(let from): start = .pan(from.following(moved))
        case .pinch(let from, let at): start = .pinch(from.following(moved), at: at)
        case .windows, nil: break
        }
    }

    // MARK: Touches

    /// Header rectangles on screen, where touches find them.
    private func labels(_ board: Board, camera: CanvasCamera) -> [(project: String, rect: CanvasRect)] {
        let scale = CanvasLayout.labelScale(zoom: camera.zoom)
        return board.frames.map { frame in
            let pill = FrameLabel.size(frame.project, scale: scale, most: Double(frame.w) * Board.cellWidth * camera.zoom)
            let anchor = camera.toScreen(CanvasLayout.labelAnchor(frame))
            return (frame.project, CanvasRect(x: anchor.x, y: anchor.y - FrameLabel.lift * scale - pill.height, w: pill.width, h: pill.height))
        }
    }

    private func hit(_ point: CGPoint, _ board: Board) -> CanvasHit {
        guard let current else { return .board }
        return CanvasLayout.hit(
            CanvasPoint(x: point.x, y: point.y), canvas: board, camera: current, labels: labels(board, camera: current))
    }

    private func handler(_ board: Board) -> BoardTouches.Handler {
        BoardTouches.Handler(
            touched: {
                guard gliding else { return false }
                halt()
                settle()
                return true
            },
            panBegan: { point in
                guard let current else { return }
                if case .pinch = start { return }
                halt()
                switch hit(point, board) {
                case .menu(let key) where hasMenu(key, board):
                    // Its ⋯ took the touch and opens the window's menu.
                    start = nil
                case .bar(let key), .menu(let key):
                    start = .windows([key], select: key)
                case .label(let project):
                    start = .windows(
                        board.windows.filter { $0.project == project }.map(\.key) + board.notes.filter { $0.project == project }.map(\.key),
                        select: nil)
                case .note(let key):
                    start = .windows([key], select: nil)
                case .body, .board:
                    start = .pan(current)
                }
            },
            panMoved: { dx, dy in
                switch start {
                case .pan(let from):
                    fitting = false
                    live = from.panned(dx: dx, dy: dy)
                case .windows(let keys, _):
                    let delta = Board.cellDelta(dx: dx, dy: dy, zoom: current?.zoom ?? 1)
                    if drag?.delta != delta { drag = WindowDrag(keys: keys, delta: delta) }
                default: break
                }
            },
            panEnded: { dx, dy, velocity in
                if case .pinch = start { return }
                switch start {
                case .pan(let from):
                    // Let go moving, it glides on and slows to a stop.
                    if let velocity {
                        live = from.panned(dx: dx, dy: dy)
                        glide(velocity)
                    } else {
                        settle()
                    }
                case .windows(let keys, let select):
                    let delta = Board.cellDelta(dx: dx, dy: dy, zoom: current?.zoom ?? 1)
                    drag = nil
                    if let select { selected = select }
                    if velocity != nil, delta != CanvasCell(x: 0, y: 0) {
                        // The owner arranges the board now: it no longer jumps to fit.
                        fitting = false
                        let change = CanvasChange.moving(canvas.places(Set(keys)), by: delta)
                        history.record(change)
                        Haptics.select()
                        model.moveWindows(change.after)
                    }
                default: break
                }
                start = nil
            },
            pinchBegan: { point in
                guard let current else { return }
                halt()
                start = .pinch(current, at: CanvasPoint(x: point.x, y: point.y))
            },
            pinchMoved: { scale, point in
                guard case .pinch(let from, let at) = start else { return }
                fitting = false
                live = from.zoomed(at: at, to: from.zoom * scale).panned(dx: point.x - at.x, dy: point.y - at.y)
            },
            pinchEnded: {
                settle()
                start = nil
            },
            tapped: { point in
                switch hit(point, board) {
                case .menu(let key) where hasMenu(key, board):
                    // Its ⋯ opened the window's menu.
                    break
                case .body(let key), .bar(let key), .menu(let key):
                    select(tapped: key)
                case .note(let key):
                    if let note = board.notes.first(where: { $0.key == key }) { openSchedule(note.id) }
                case .board:
                    focusing = nil
                    selected = nil
                case .label: break
                }
            },
            doubleTapped: { point in zoomIn(at: point) },
            twoFingerTapped: { point in zoomOut(at: point) },
            menu: { point in menu(at: point, board) },
            actions: { point in actions(at: point, board) })
    }

    /// What a window, its title bar or anything it shows, opens where the
    /// owner presses and holds; on a frame's header, its project's colors; on
    /// a note, its schedule; nothing on the board. Holding a window selects it
    /// once its menu closes.
    private func menu(at point: CGPoint, _ board: Board) -> BoardTouches.Menu? {
        guard let current else { return nil }
        if case .label(let project) = hit(point, board), let frame = board.frames.first(where: { $0.project == project }),
            let rect = labels(board, camera: current).first(where: { $0.project == project })?.rect
        {
            return BoardTouches.Menu(
                key: "label:" + project, rect: CGRect(rect), corner: rect.h / 2, menu: colorMenu(frame), closed: {})
        }
        if case .note(let key) = hit(point, board), let note = board.notes.first(where: { $0.key == key }) {
            let open = UIAction(title: "Open Schedule", image: UIImage(systemName: "clock")) { _ in openSchedule(note.id) }
            return BoardTouches.Menu(
                key: key, rect: CGRect(current.toScreen(note.cells.points)), corner: NoteView.corner(zoom: current.zoom),
                menu: UIMenu(title: note.title, children: [open]), closed: {})
        }
        guard
            let window = CanvasLayout.window(
                at: CanvasPoint(x: point.x, y: point.y), canvas: board, camera: current, labels: labels(board, camera: current)),
            let menu = windowMenu(window)
        else { return nil }
        return BoardTouches.Menu(
            key: window.key, rect: CGRect(current.toScreen(window.cells.points)), corner: min(10, max(3, 10 * current.zoom)),
            menu: menu, closed: { selected = window.key })
    }

    /// The ⋯ at the end of a window's title bar under a touch, which opens the window's menu at once.
    private func actions(at point: CGPoint, _ board: Board) -> BoardTouches.Menu? {
        guard let current, case .menu(let key) = hit(point, board), let window = board.windows.first(where: { $0.key == key }),
            let menu = windowMenu(window)
        else { return nil }
        let rect = current.toScreen(window.cells.points)
        let bar = CanvasLayout.bar(windowHeight: rect.h, zoom: current.zoom)
        return BoardTouches.Menu(
            key: key, rect: CGRect(x: rect.maxX - bar, y: rect.y, width: bar, height: bar), corner: 0, menu: menu, closed: {})
    }

    /// A window's menu, as holding it or its ⋯ opens it: a live chat's Open
    /// Chat and Send Voice Note, then its other actions as its chat's ⋯ menu
    /// has them; an ended conversation's chat, when it has one here, and
    /// Resume, when history has it; none for a window with neither.
    private func windowMenu(_ window: WireCanvasWindow) -> UIMenu? {
        if window.exited == true {
            let (chat, entry) = model.endedChoices(window)
            let choices = [
                chat.map { chat in
                    UIAction(title: ChatAction.open.title, image: UIImage(systemName: ChatAction.open.symbol)) { _ in
                        choose(.open, for: chat)
                    }
                },
                entry.map { entry in
                    UIAction(title: "Resume", image: UIImage(systemName: "arrow.counterclockwise")) { _ in resuming = entry }
                },
            ].compactMap { $0 }
            guard !choices.isEmpty else { return nil }
            return UIMenu(title: window.topic.flatMap { model.listing.topics[$0]?.title } ?? window.title, children: choices)
        }
        guard let id = window.topic, let topic = model.listing.topics[id] else { return nil }
        return ChatAction.uiMenu(
            for: topic, title: topic.master ? "Master" : topic.title, interrupt: true, pinned: model.pins.pinned(chat: id),
            interrupting: model.interrupting.contains(id), open: true, voice: model.listing.transcription
        ) { action in choose(action, for: id) }
    }

    /// Whether a window has a menu, and so a ⋯ that opens it.
    private func hasMenu(_ key: String, _ board: Board) -> Bool {
        guard let window = board.windows.first(where: { $0.key == key }) else { return false }
        if window.exited == true {
            let choices = model.endedChoices(window)
            return choices.chat != nil || choices.resume != nil
        }
        return window.topic.flatMap { model.listing.topics[$0] } != nil
    }

    /// Carries out a chat's action chosen on the board, as its ⋯ menu would.
    private func choose(_ action: ChatAction, for topic: String) {
        acting = topic
        request = ChatActionRequest(action: action)
    }

    /// A project's 12 colors as swatches, as its frame will look in each, the current one checked.
    private func colorMenu(_ frame: WireCanvasFrame) -> UIMenu {
        let dark = scheme == .dark
        let project = frame.project
        let swatches = ProjectColor.all.map { color in
            let swatch = UIGraphicsImageRenderer(size: CGSize(width: 26, height: 26)).image { context in
                let tint = ProjectColor.rgb(color, dark: dark)
                UIColor(red: CGFloat(tint.r) / 255, green: CGFloat(tint.g) / 255, blue: CGFloat(tint.b) / 255, alpha: 1).setFill()
                context.cgContext.fillEllipse(in: CGRect(x: 1, y: 1, width: 24, height: 24))
            }.withRenderingMode(.alwaysOriginal)
            return UIAction(title: ProjectColor.name(color), image: swatch, state: color == frame.color ? .on : .off) { _ in
                Task { await model.setProjectColor(project, color: color) }
            } as UIMenuElement
        }
        return UIMenu(
            title: "\(project.isEmpty ? "No project" : project)'s Color",
            children: [UIMenu(options: .displayInline, children: swatches)])
    }

    /// Opens the schedule a note stands for over the board; Back returns to the board as it was.
    private func openSchedule(_ id: String) {
        Haptics.select()
        model.push(.schedule(id))
    }

    // MARK: Changes

    private var liveKeys: Set<String> { Set((model.shownCanvas ?? canvas).places.map(\.key)) }

    private func undo() {
        guard let moves = history.undo(live: liveKeys) else { return }
        Haptics.select()
        model.moveWindows(moves)
    }

    private func redo() {
        guard let moves = history.redo(live: liveKeys) else { return }
        Haptics.select()
        model.moveWindows(moves)
    }

    private func tidy() {
        let before = canvas.places
        tidying = true
        Task {
            let done = await model.tidyCanvas()
            tidying = false
            guard done else { return }
            if let now = model.canvas, let change = CanvasChange.between(before, now.places) { history.record(change) }
            fitting = true
            fitAll()
        }
    }

    // MARK: Controls

    private func toolbar(_ camera: CanvasCamera) -> some View {
        HStack(spacing: 0) {
            // Every window's chat, or every window's terminal.
            tool(mode == .chat ? "apple.terminal" : "bubble.left.and.bubble.right",
                 mode == .chat ? "Show Terminals" : "Show Chats", id: "canvas-mode") {
                Haptics.select()
                mode = mode == .chat ? .terminal : .chat
            }
            rule
            tool("arrow.uturn.backward", "Undo Move", id: "canvas-undo", action: undo).disabled(!history.canUndo)
            tool("arrow.uturn.forward", "Redo Move", id: "canvas-redo", action: redo).disabled(!history.canRedo)
            rule
            if tidying {
                ProgressView().frame(width: 40, height: 40).accessibilityLabel("Tidying")
            } else {
                tool("wand.and.stars", "Tidy", id: "canvas-tidy") { confirmTidy = true }.disabled(canvas.windows.isEmpty)
            }
            tool("arrow.up.left.and.arrow.down.right", "Fit All", id: "canvas-fit") {
                Haptics.select()
                fitting = true
                fitAll()
            }
            rule
            tool("minus", "Zoom Out", id: "canvas-zoom-out") { zoom(by: 1 / CanvasCamera.zoomStep) }
            Button { zoom(to: 1) } label: {
                Text("\(Int((camera.zoom * 100).rounded()))%")
                    .font(.footnote.weight(.medium).monospacedDigit())
                    .frame(minWidth: 46, minHeight: 40)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Zoom \(Int((camera.zoom * 100).rounded())) percent")
            .accessibilityHint("Zooms to 100 percent")
            .accessibilityIdentifier("canvas-zoom")
            tool("plus", "Zoom In", id: "canvas-zoom-in") { zoom(by: CanvasCamera.zoomStep) }
        }
        .padding(.horizontal, 4)
        .padding(.vertical, 2)
        .background(.regularMaterial, in: Capsule())
        .overlay(Capsule().strokeBorder(Color(uiColor: .separator), lineWidth: 0.5))
        .shadow(color: .black.opacity(0.12), radius: 10, y: 3)
        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
    }

    private var rule: some View {
        Rectangle().fill(Color(uiColor: .separator)).frame(width: 1, height: 22).padding(.horizontal, 3)
    }

    private func tool(_ symbol: String, _ label: String, id: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 16, weight: .medium))
                .frame(width: 37, height: 40)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityIdentifier(id)
    }
}

// MARK: Drawing

/// The board's dots, a cell multiple apart that never crowds, moving with it.
struct BoardDots: View {
    let camera: CanvasCamera

    var body: some View {
        SwiftUI.Canvas { context, size in
            let spacing = CanvasCamera.dotSpacing(camera.zoom)
            let x0 = camera.x.truncatingRemainder(dividingBy: spacing) - spacing
            let y0 = camera.y.truncatingRemainder(dividingBy: spacing) - spacing
            var dots = Path()
            var y = y0
            while y < size.height + spacing {
                var x = x0
                while x < size.width + spacing {
                    dots.addEllipse(in: CGRect(x: x - 0.9, y: y - 0.9, width: 1.8, height: 1.8))
                    x += spacing
                }
                y += spacing
            }
            context.fill(dots, with: .color(.primary.opacity(0.16)))
        }
        .allowsHitTesting(false)
    }
}

/// Everything on the board, drawn for one zoom with the board's origin at
/// its top left; the camera's position and a gesture's zoom move it whole.
struct BoardContent: View, Equatable {
    let canvas: Board
    let zoom: Double
    let selected: String?
    let dark: Bool
    /// Where windows' text is drawn to be read, in board points; elsewhere their rows are bars.
    let detail: CanvasRect?
    let mode: CanvasMode
    /// A chat's action, as its window's menu chooses it.
    var choose: (String, ChatAction) -> Void
    var resume: (HistoryEntry) -> Void

    /// A reread that changed nothing draws nothing again.
    static func == (a: Self, b: Self) -> Bool {
        a.canvas.windows == b.canvas.windows && a.canvas.frames == b.canvas.frames && a.canvas.notes == b.canvas.notes
            && a.zoom == b.zoom
            && a.selected == b.selected && a.dark == b.dark && a.detail == b.detail && a.mode == b.mode
    }

    var body: some View {
        let camera = CanvasCamera(x: 0, y: 0, zoom: zoom)
        let scale = CanvasLayout.labelScale(zoom: zoom)
        ZStack(alignment: .topLeading) {
            ForEach(canvas.frames) { frame in
                let rect = camera.toScreen(frame.cells.points)
                let tint = frame.tint(dark: dark)
                RoundedRectangle(cornerRadius: max(6, 16 * zoom), style: .continuous)
                    .fill(tint.opacity(0.07))
                    .overlay {
                        RoundedRectangle(cornerRadius: max(6, 16 * zoom), style: .continuous)
                            .strokeBorder(tint.opacity(0.85), lineWidth: 1.5)
                    }
                    .frame(width: rect.w, height: rect.h)
                    .offset(x: rect.x, y: rect.y)
                    .allowsHitTesting(false)
            }
            BoardTree(frames: canvas.frames, zoom: zoom, dark: dark)
            BoardEdges(canvas: canvas, zoom: zoom, selected: selected)
            ForEach(canvas.notes, id: \.key) { note in
                let rect = camera.toScreen(note.cells.points)
                NoteView(note: note, zoom: zoom, tint: canvas.frames.first { $0.project == note.project }?.tint(dark: dark) ?? .secondary)
                    .frame(width: rect.w, height: rect.h)
                    .offset(x: rect.x, y: rect.y)
            }
            ForEach(canvas.windows) { window in
                let rect = camera.toScreen(window.cells.points)
                CanvasWindowView(
                    window: window, rect: rect, zoom: zoom, selected: window.key == selected, dark: dark,
                    detailed: CanvasLayout.detailed(window, zoom: zoom, region: detail), mode: mode, choose: choose, resume: resume)
                    .equatable()
                    .frame(width: rect.w, height: rect.h)
                    .offset(x: rect.x, y: rect.y)
            }
            ForEach(canvas.frames) { frame in
                let anchor = camera.toScreen(CanvasLayout.labelAnchor(frame))
                let pill = FrameLabel.size(frame.project, scale: scale, most: Double(frame.w) * Board.cellWidth * zoom)
                FrameLabel(frame: frame, scale: scale, dark: dark)
                    .frame(width: pill.width, height: pill.height)
                    .offset(x: anchor.x, y: anchor.y - FrameLabel.lift * scale - pill.height)
                    .allowsHitTesting(false)
            }
        }
        // As large as everything on it, so nothing is laid out narrower than it is drawn.
        .frame(width: Self.extent(canvas, zoom: zoom).width, height: Self.extent(canvas, zoom: zoom).height, alignment: .topLeading)
        // A picture of the board: its size follows the zoom, not the text size.
        .environment(\.dynamicTypeSize, .large)
    }

    /// The room a board's content needs from its origin, at this zoom.
    static func extent(_ canvas: Board, zoom: Double) -> CGSize {
        guard let bounds = canvas.contentBounds else { return CGSize(width: 1, height: 1) }
        return CGSize(width: max(1, bounds.maxX, bounds.w) * zoom, height: max(1, bounds.maxY, bounds.h) * zoom)
    }
}

/// The board's tree: a line from each frame down to each frame under it, in
/// the parent's color, beneath the windows and their launch lines.
struct BoardTree: View {
    let frames: [WireCanvasFrame]
    let zoom: Double
    let dark: Bool

    var body: some View {
        let byProject = Dictionary(frames.map { ($0.project, $0) }, uniquingKeysWith: { first, _ in first })
        ZStack(alignment: .topLeading) {
            ForEach(Board.treeLines(frames)) { line in
                Path { path in
                    path.addLines(line.points.map { CGPoint(x: $0.x * zoom, y: $0.y * zoom) })
                }
                .stroke(
                    (byProject[line.parent]?.tint(dark: dark) ?? .secondary).opacity(0.5),
                    style: StrokeStyle(lineWidth: 2, lineCap: .round, lineJoin: .round))
            }
        }
        .allowsHitTesting(false)
    }
}

/// A line from each agent, and each schedule's note, to every agent it started, lit for the selected window.
struct BoardEdges: View {
    let canvas: Board
    let zoom: Double
    let selected: String?

    var body: some View {
        let camera = CanvasCamera(x: 0, y: 0, zoom: zoom)
        let routes = Board.edges(canvas.windows, notes: canvas.notes).compactMap { edge -> (lit: Bool, route: EdgeRoute)? in
            guard let parent = canvas.cells(edge.parent), let child = canvas.cells(edge.child) else { return nil }
            let route = EdgeRoute(parent: camera.toScreen(parent.points), child: camera.toScreen(child.points), bend: 48 * zoom)
            return (edge.parent == selected || edge.child == selected, route)
        }
        let dot = max(2, 4 * zoom)
        ZStack(alignment: .topLeading) {
            curves(routes.filter { !$0.lit }.map(\.route))
                .stroke(Color.primary.opacity(0.38), style: StrokeStyle(lineWidth: 1.75, lineCap: .round))
            ends(routes.filter { !$0.lit }.map(\.route), radius: dot).fill(Color.primary.opacity(0.38))
            curves(routes.filter(\.lit).map(\.route))
                .stroke(Color.app, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
            ends(routes.filter(\.lit).map(\.route), radius: dot).fill(Color.app)
        }
        .allowsHitTesting(false)
    }

    private func curves(_ routes: [EdgeRoute]) -> Path {
        var path = Path()
        for route in routes {
            path.move(to: CGPoint(route.from))
            path.addCurve(to: CGPoint(route.to), control1: CGPoint(route.control1), control2: CGPoint(route.control2))
        }
        return path
    }

    private func ends(_ routes: [EdgeRoute], radius: Double) -> Path {
        var path = Path()
        for route in routes {
            for point in [route.from, route.to] {
                path.addEllipse(in: CGRect(x: point.x - radius, y: point.y - radius, width: radius * 2, height: radius * 2))
            }
        }
        return path
    }
}

extension CGPoint {
    init(_ point: CanvasPoint) { self.init(x: point.x, y: point.y) }
}

/// A frame's header: its state as a dot and its project in the project's
/// color, readable at any zoom; dragging it moves the whole frame.
struct FrameLabel: View {
    @Environment(AppModel.self) private var model
    let frame: WireCanvasFrame
    let scale: Double
    let dark: Bool

    /// How far above its first windows it sits, at full size.
    static let lift = 8.0
    static let fontSize = 16.0

    /// Its size on screen, measured the way it is drawn so touches find it,
    /// and never wider than `most`, its frame.
    static func size(_ project: String, scale: Double, most: Double) -> CGSize {
        let font = UIFont.systemFont(ofSize: fontSize * scale, weight: .semibold)
        let text = ((project.isEmpty ? "No project" : project) as NSString).size(withAttributes: [.font: font])
        let width = ceil(text.width) + (12 + 10 + 8 + 15) * scale
        return CGSize(width: min(width, max(most, 48 * scale)), height: ceil(font.lineHeight) + 12 * scale)
    }

    var body: some View {
        let tint = frame.tint(dark: dark)
        HStack(spacing: 8 * scale) {
            Circle()
                .fill(frame.state.color)
                .frame(width: 10 * scale, height: 10 * scale)
                .background(Circle().fill(frame.state.color.opacity(0.25)).padding(-3 * scale))
            Text(frame.project.isEmpty ? "No project" : frame.project)
                .font(.system(size: Self.fontSize * scale, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.tail)
        }
        .padding(.leading, 12 * scale)
        .padding(.trailing, 10 * scale)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
        .background(
            Capsule().fill(Color(uiColor: .secondarySystemGroupedBackground))
                .overlay(Capsule().fill(tint.opacity(0.16)))
        )
        .overlay(Capsule().strokeBorder(tint.opacity(0.85), lineWidth: 1.25))
        .shadow(color: .black.opacity(0.18), radius: 6 * scale, y: 3 * scale)
        .allowsHitTesting(false)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(frame.project.isEmpty ? "No project" : frame.project): \(frame.state.label)")
        .accessibilityValue(ProjectColor.name(frame.color))
        .accessibilityHint("Hold to change the project's color, or swipe up or down")
        .accessibilityAdjustableAction { direction in
            let step: UInt32 = direction == .increment ? 1 : 11
            Task { await model.setProjectColor(frame.project, color: (frame.color + step) % 12) }
        }
        .accessibilityIdentifier("canvas-label-\(frame.project)")
    }
}

// MARK: Notes

/// A schedule that started agents, as a card in its frame's color above
/// them: a clock, the schedule's id, and its prompt's first line. A tap
/// opens the schedule; dragging it moves it.
struct NoteView: View {
    @Environment(AppModel.self) private var model
    let note: WireCanvasNote
    let zoom: Double
    let tint: Color

    static func corner(zoom: Double) -> Double { min(10, max(3, 10 * zoom)) }

    /// Its content's scale: the zoom's, but readable from a little farther, as far as the card's height allows.
    static func scale(zoom: Double) -> Double { max(zoom, min(0.4, 2 * zoom)) }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Self.corner(zoom: zoom), style: .continuous)
        let k = Self.scale(zoom: zoom)
        HStack(spacing: 14 * k) {
            Image(systemName: "clock")
                .font(.system(size: 22 * k, weight: .semibold))
                .foregroundStyle(tint)
                .frame(width: 44 * k, height: 44 * k)
                .background(Circle().fill(tint.opacity(0.16)))
            VStack(alignment: .leading, spacing: 4 * k) {
                Text(note.title)
                    .font(.system(size: 20 * k, weight: .semibold))
                    .foregroundStyle(.primary)
                Text(note.detail)
                    .font(.system(size: 16 * k))
                    .foregroundStyle(.secondary)
            }
            .lineLimit(1)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 16 * k)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
        .background(shape.fill(Color(uiColor: .secondarySystemGroupedBackground)).overlay(shape.fill(tint.opacity(0.1))))
        .overlay(shape.strokeBorder(tint.opacity(0.85), lineWidth: 1.5))
        .clipShape(shape)
        .shadow(color: .black.opacity(0.12), radius: max(2, 6 * zoom), y: max(1, 2 * zoom))
        // Touches reach the board beneath, which knows what they are on.
        .allowsHitTesting(false)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Schedule \(note.title)")
        .accessibilityValue(note.detail)
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { model.push(.schedule(note.id)) }
        .accessibilityIdentifier("canvas-note-\(note.key)")
    }
}

// MARK: Windows

/// An agent's window: its title bar with the chat's avatar, state, and ⋯,
/// over its chat, its live terminal screen or, without one, what it last
/// said. Only drawn: the board's touch view over it reads every touch.
struct CanvasWindowView: View, Equatable {
    @Environment(AppModel.self) private var model
    @Environment(AudioPlayback.self) private var playback
    @Environment(\.displayScale) private var displayScale
    @Environment(\.dynamicTypeSize) private var typeSize
    @AppStorage(ChatView.thinkingKey) private var showThinking = true
    @AppStorage(ChatView.toolsKey) private var showTools = true
    let window: WireCanvasWindow
    let rect: CanvasRect
    let zoom: Double
    let selected: Bool
    let dark: Bool
    let detailed: Bool
    let mode: CanvasMode
    /// A chat's action, as the window's menu chooses it.
    var choose: (String, ChatAction) -> Void
    var resume: (HistoryEntry) -> Void
    /// The photos of its exchange whose thumbnails are made for its picture, by blob ID.
    @State private var attached: [String] = []

    static func == (a: Self, b: Self) -> Bool {
        a.window == b.window && a.rect == b.rect && a.zoom == b.zoom && a.selected == b.selected && a.dark == b.dark
            && a.detailed == b.detailed && a.mode == b.mode
    }

    /// The screen's inset in the window, at full size.
    static let inset = 8.0

    /// An ended conversation: dimmed, with no terminal.
    private var ended: Bool { window.exited == true }
    /// How much an ended window shows through.
    static let endedOpacity = 0.55

    var body: some View {
        let topic = window.topic.flatMap { model.listing.topics[$0] }
        let state = topic.map { $0.state == .exited || ended ? AgentState(window.state) : model.shownState($0) } ?? AgentState(window.state)
        // The chat's own title, so a rename shows at once.
        let title = topic?.master == true ? "Master" : topic?.title ?? window.title
        let bar = CanvasLayout.bar(windowHeight: rect.h, zoom: zoom)
        let palette = dark ? TermPalette.dark : TermPalette.light
        let corner = min(10, max(3, 10 * zoom))
        // An ended conversation's chat, when it has one, and Resume, when history has it.
        let resumable = ended ? model.endedChoices(window).resume : nil
        VStack(spacing: 0) {
            titleBar(title: title, state: state, bar: bar, topic: topic, menu: ended ? topic != nil || resumable != nil : topic != nil)
            Rectangle().fill(Color(uiColor: .separator)).frame(height: 0.5)
            content(bar: bar)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Color(palette.bg))
        }
        // The board's touch view, over every window, reads what a touch is on.
        .allowsHitTesting(false)
        .clipShape(RoundedRectangle(cornerRadius: corner, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: corner, style: .continuous)
                .strokeBorder(selected ? Color.app : Color(uiColor: .separator), lineWidth: selected ? 2 : 0.5)
        }
        .background {
            RoundedRectangle(cornerRadius: corner, style: .continuous)
                .fill(Color(palette.bg))
                .shadow(color: .black.opacity(dark ? 0.5 : 0.14), radius: max(2, 8 * zoom), y: max(1, 3 * zoom))
        }
        .opacity(ended ? Self.endedOpacity : 1)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(title), \(ended ? "Ended" : state.label)")
        .accessibilityAddTraits(selected ? [.isSelected] : [])
        // The first of its menu; the rest are in the prompt box's ⋯ once it is selected.
        .accessibilityAction(named: ChatAction.open.title) {
            if let topic { choose(topic.id, .open) }
        }
        .accessibilityAction(named: ended ? "Resume" : ChatAction.voiceNote.title) {
            if let resumable {
                resume(resumable)
            } else if !ended, model.listing.transcription, let topic {
                choose(topic.id, .voiceNote)
            }
        }
        .accessibilityIdentifier("canvas-window-\(window.key)")
    }

    private func titleBar(title: String, state: AgentState, bar: Double, topic: Topic?, menu: Bool) -> some View {
        let busy = window.topic.map {
            model.stopping.contains($0) || model.interrupting.contains($0) || model.muting.contains($0) || model.keeping.contains($0)
        } ?? false
        return HStack(spacing: bar * 0.28) {
            AgentAvatar(
                name: title, state: state, symbol: topic?.master == true ? "crown.fill" : nil,
                colors: topic?.master == true ? Theme.master : nil, picture: topic?.picture, size: bar * 0.68
            )
            .frame(width: bar * 0.68, height: bar * 0.68)
            Text(title)
                .font(.system(size: bar * 0.44, weight: .semibold))
                .lineLimit(1)
                .foregroundStyle(.primary)
            TeamTagMark(topic: topic, size: bar * 0.3)
            if let topic { MutedMark(topic: topic, size: bar * 0.34) }
            // Its chat's topic events are newer than the board's read.
            let kept = topic?.kept ?? window.kept
            KeptMark(kept: kept, size: bar * 0.34)
            MachineMark(machine: topic.map(\.machine) ?? window.machine, size: bar * 0.34)
            if ended {
                Text("Ended")
                    .font(.system(size: bar * 0.32, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, bar * 0.22)
                    .padding(.vertical, bar * 0.06)
                    .background(Capsule().fill(Color(uiColor: .tertiarySystemFill)))
                    .lineLimit(1)
                    .fixedSize()
                    .accessibilityIdentifier("canvas-ended-\(window.key)")
                // Only where the title keeps its room.
                if !kept, rect.w > bar * 12 {
                    DeletesIn(deletesMs: topic.map(\.deletesMs) ?? window.deletes_ms, font: .system(size: bar * 0.32))
                }
            }
            if busy {
                Spinner(color: .secondary, lineWidth: max(1, bar * 0.06))
                    .frame(width: bar * 0.4, height: bar * 0.4)
            }
            Spacer(minLength: 0)
            if rect.w > bar * 9 {
                Text(window.provider.lowercased())
                    .font(.system(size: bar * 0.36, weight: .medium, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            if menu {
                // A tap here opens the window's menu (`BoardTouches`).
                Image(systemName: "ellipsis")
                    .font(.system(size: bar * 0.42, weight: .bold))
                    .foregroundStyle(.secondary)
                    .frame(width: bar, height: bar)
            } else {
                Color.clear.frame(width: bar * 0.3, height: bar)
            }
        }
        .padding(.leading, bar * 0.24)
        .frame(height: bar)
        .background(Color(uiColor: .secondarySystemGroupedBackground))
    }

    @ViewBuilder
    private func content(bar: Double) -> some View {
        if detailed, mode == .chat, let drawn = CanvasLayout.pictureZoom(zoom), let topic = window.topic {
            pictured(topic: topic, drawn: drawn, height: rect.h - bar - 0.5)
        } else if mode == .chat, let topic = window.topic {
            ChatGlanceBody(topic: topic, width: rect.w, height: rect.h - bar - 0.5, detailed: detailed)
        } else if !ended, window.terminal, let topic = window.topic {
            TerminalBody(
                slot: model.screens.slot(topic), window: window, zoom: zoom, width: rect.w, height: rect.h - bar - 0.5,
                dark: dark, detailed: detailed)
        } else if ended {
            PeekBody(peek: window.peek ?? [], zoom: zoom, note: "Ended · latest messages", empty: "This conversation has ended.")
        } else if !window.terminal, let machine = window.machine, let state = machine.stateLabel {
            // A machine that is not running has no screen to read.
            PeekBody(
                peek: window.peek ?? [], zoom: zoom, note: "Machine \(state) · latest messages",
                empty: "\(machine.name) is \(state), so its screen can't be read.")
        } else {
            PeekBody(
                peek: window.peek ?? [], zoom: zoom,
                note: window.terminal ? "No chat yet · latest messages" : "Outside tmux · latest messages",
                empty: window.terminal
                    ? "This agent has no chat yet, so its screen can't be read." : "Outside tmux, with nothing said yet.")
        }
    }
}

/// Each chat window's whole exchange, laid out off the board at the reading
/// width, so the worker makes the room it needs on the board: again only as
/// an exchange changes, never as the board moves.
struct ExchangeMeasurer: View, Equatable {
    @Environment(AppModel.self) private var model
    @Environment(AudioPlayback.self) private var playback
    @Environment(\.dynamicTypeSize) private var typeSize
    @AppStorage(ChatView.thinkingKey) private var showThinking = true
    @AppStorage(ChatView.toolsKey) private var showTools = true

    struct Chat: Equatable {
        let key: String
        let topic: String
    }

    /// An exchange's height, and the version of it laid out.
    struct Measure: Equatable {
        var version: String
        var height: CGFloat
    }

    let chats: [Chat]
    let report: (String, Measure) -> Void

    static func == (a: Self, b: Self) -> Bool { a.chats == b.chats }

    /// What a chat's exchange shows at this text size, changing whenever its height may.
    static func version(
        _ model: AppModel, topic: String, showThinking: Bool, showTools: Bool, typeSize: DynamicTypeSize
    ) -> String {
        GlanceContent.version(model, topic: topic, showThinking: showThinking, showTools: showTools) + "|\(typeSize)"
    }

    var body: some View {
        let versions = chats.map {
            Self.version(model, topic: $0.topic, showThinking: showThinking, showTools: showTools, typeSize: typeSize)
        }
        Color.clear
            .frame(width: 0, height: 0)
            .accessibilityHidden(true)
            .task(id: versions) {
                for (chat, version) in zip(chats, versions) {
                    model.rasters.measure(
                        chat.key, version: version,
                        view: GlanceContent.offscreen(topic: chat.topic, model: model, playback: playback, typeSize: typeSize)
                    ) { report(chat.key, Measure(version: version, height: $0)) }
                }
            }
    }
}

/// A window's chat at a glance: its whole latest exchange, nothing cut
/// off, with the window as tall as it needs (`GlanceContent`), laid out at
/// least a phone's reading width and scaled to the window, like its
/// terminal's text. It never scrolls and takes no touches.
struct ChatGlanceBody: View {
    @Environment(AppModel.self) private var model
    let topic: String
    let width: Double
    /// The room under the title bar.
    let height: Double
    /// Drawn to be read; otherwise as bubbles' shapes, as for a window too small or far to read.
    let detailed: Bool
    /// The content's height as laid out, to fit it to the window whole.
    @State private var tall: CGFloat = 0

    var body: some View {
        if detailed {
            let room = max(CanvasLayout.readingWidth, width)
            // Never larger than the window draws it, and never cut off: a little smaller where the title bar takes more.
            let scale = min(width / room, tall > 0 ? height / tall : 1)
            GlanceContent(topic: topic, width: room, animated: true)
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { tall = $0 }
                // Placed by position, never by alignment, so it lands the same everywhere.
                .position(x: room / 2, y: tall / 2)
                .frame(width: room, height: max(tall, 1))
                .position(x: room / 2, y: max(tall, 1) / 2)
                .frame(width: width, height: height)
                .scaleEffect(scale, anchor: .topLeading)
                .clipped()
                .background(Color(uiColor: .systemBackground))
                .allowsHitTesting(false)
                .accessibilityElement(children: .combine)
        } else {
            let glance = ChatGlance(messages: model.feed(topic).messages, showThinking: true, running: false)
            // The bubbles' shapes, cheap to draw.
            VStack(spacing: height * 0.04) {
                if glance.owner != nil {
                    RoundedRectangle(cornerRadius: min(height, width) * 0.05).fill(Color.app.opacity(0.7))
                        .frame(width: width * 0.55, height: height * 0.18).frame(maxWidth: .infinity, alignment: .trailing)
                }
                if glance.agent != nil {
                    RoundedRectangle(cornerRadius: min(height, width) * 0.05).fill(Color.secondary.opacity(0.25))
                        .frame(width: width * 0.8, height: height * 0.6).frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .padding(width * 0.04)
            .frame(width: width, height: height, alignment: .top)
            .background(Color(uiColor: .systemBackground))
        }
    }
}

/// A window's whole latest exchange, drawn with the chat's own pieces: the
/// owner's newest message, a voice note as a voice note with what it said;
/// the agent's newest since, a reply, a response of the running turn, its
/// thinking as this device shows thinking, or a question; and while it runs,
/// its working line. Everything shows in full, at `width`.
struct GlanceContent: View {
    @Environment(AppModel.self) private var model
    @AppStorage(ChatView.thinkingKey) private var showThinking = true
    @AppStorage(ChatView.toolsKey) private var showTools = true
    let topic: String
    let width: Double
    /// Its working dots move; measured or kept as a picture, they hold still.
    var animated = false

    var body: some View {
        // This chat's feed: the window redraws when its chat changes, not when any does.
        let feed = model.feed(topic)
        let info = feed.topic
        let running = info?.state == .running
        let glance = ChatGlance(messages: feed.messages, showThinking: showThinking, running: running)
        VStack(alignment: .leading, spacing: 8) {
            if glance.owner == nil && glance.agent == nil {
                Text(info.map { model.shownState($0) == .starting ? AgentState.starting.label : "No messages yet" } ?? "")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 24)
            }
            if let owner = glance.owner { GlanceMessage(message: owner, running: false) }
            if let agent = glance.agent { GlanceMessage(message: agent, running: running) }
            if running {
                HStack(spacing: 8) {
                    if animated {
                        WorkingDots()
                    } else {
                        HStack(spacing: 3) { ForEach(0..<3, id: \.self) { _ in Circle().frame(width: 5, height: 5) } }
                            .frame(height: 10)
                            .foregroundStyle(.tint)
                    }
                    if showTools, let tool = feed.currentTool {
                        CurrentToolLine(call: tool.call, others: tool.others)
                    } else {
                        Text("Working").font(.subheadline.weight(.semibold)).foregroundStyle(.tint)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 4)
            }
        }
        .padding(10)
        .frame(width: width, alignment: .topLeading)
        .tint(.app)
        // Only shown: nothing in it may take a touch from the board beneath.
        .environment(\.staticMessages, true)
    }
}

/// One message of a window's exchange, in full: the chat's bubble and
/// content, with nothing collapsed or excerpted.
struct GlanceMessage: View {
    let message: Message
    var running: Bool

    private var owner: Bool { message.from == .owner }

    var body: some View {
        HStack(spacing: 0) {
            if owner { Spacer(minLength: 40) }
            content.fixedSize(horizontal: false, vertical: true)
            if !owner { Spacer(minLength: 24) }
        }
    }

    @ViewBuilder
    private var content: some View {
        if message.isThinking == true {
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 1).fill(Color.purple.opacity(0.35)).frame(width: 2)
                VStack(alignment: .leading, spacing: 4) {
                    Label("Thinking", systemImage: "brain")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Color.purple.opacity(0.85))
                    Text(RenderedMarkdown.inline(message.text)).font(.callout).italic().foregroundStyle(.secondary)
                }
            }
            .padding(.leading, 4)
        } else if let answered = message.answered {
            AnsweredCard(answered: answered)
        } else if message.isResolvedQuestion {
            ResolvedQuestionView(thread: QuestionThread(menus: [message], ending: .resolved))
        } else if message.format == .question, let card = QuestionCard(message: message) {
            // The question and its choices, answered in the chat.
            VStack(alignment: .leading, spacing: 6) {
                Label("Question", systemImage: "questionmark.circle.fill")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.orange)
                Text(card.prompt).font(.body.weight(.semibold))
                ForEach(Array(card.options.enumerated()), id: \.offset) { _, option in
                    Text("\(option.number). \(option.label)\(option.recommended ? "  (recommended)" : "")")
                        .font(.subheadline)
                    if let detail = option.detail { Text(detail).font(.caption).foregroundStyle(.secondary) }
                }
            }
            .padding(12)
            .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        } else {
            MessageContent(message: message, active: running, collapsed: false, toggle: nil)
                .padding(.horizontal, 13)
                .padding(.vertical, 9)
                .background(
                    owner
                        ? AnyShapeStyle(LinearGradient(colors: [Color.app.opacity(0.85), Color.app], startPoint: .top, endPoint: .bottom))
                        : AnyShapeStyle(Color(uiColor: .secondarySystemBackground)),
                    in: BubbleShape(owner: owner, tail: true)
                )
                .overlay {
                    if message.isFinal { BubbleShape(owner: false, tail: true).stroke(Color.app, lineWidth: 1.5) }
                }
                .foregroundStyle(owner ? Color.white : Color.primary)
                .tint(owner ? .white : .app)
                .environment(\.messageInk, owner ? MessageInk(text: .white, link: .white) : MessageInk())
        }
    }
}

extension CanvasWindowView {
    /// The most pixels a window's picture takes.
    static let mostPixels = 4_000_000.0

    /// A chat window's exchange as a picture drawn for the zoom `drawn`, laid
    /// out at its reading width whatever the zoom, and drawn again only as the
    /// exchange changes. Until the first is ready, the exchange itself.
    @ViewBuilder
    func pictured(topic: String, drawn: Double, height: Double) -> some View {
        let slot = model.rasters.slot(window.key)
        let room = CanvasLayout.readingWidth
        // The window's width at the step, and the exchange's height at the reading width.
        let wide = Double(window.w) * Board.cellWidth * drawn
        let content = max(1, (Double(window.h) * Board.cellHeight - CanvasLayout.barHeight) * room / (Double(window.w) * Board.cellWidth))
        let version = GlanceContent.version(model, topic: topic, showThinking: showThinking, showTools: showTools)
            + "|\(typeSize)|\(drawn)|\(dark)|\(Int(content))|\(attached.joined(separator: ","))"
        let glance = ChatGlance(messages: model.feed(topic).messages, showThinking: showThinking, running: false)
        let photos = GlanceContent.photos(model, topic: topic, showThinking: showThinking)
        RasterBody(slot: slot, width: rect.w, height: height, label: [glance.owner, glance.agent].compactMap { $0?.text }.joined(separator: "\n")) {
            ChatGlanceBody(topic: topic, width: rect.w, height: height, detailed: false)
        }
        // Nothing in a picture loads as it is drawn: its photos load first,
        // and it is drawn again with them.
        .task(id: photos.map(\.id)) {
            var loaded: [String] = []
            for photo in photos {
                guard let url = await model.blobURL(photo.id), await Thumbnails.load(url, pixels: Thumbnails.tile) != nil else { continue }
                loaded.append(photo.id)
            }
            if !Task.isCancelled { attached = loaded }
        }
        .task(id: version) {
            let scale = min(displayScale * max(wide / room, 0.2), (Self.mostPixels / (room * content)).squareRoot())
            model.rasters.request(
                window.key, version: version, scale: scale,
                view: GlanceContent.offscreen(topic: topic, model: model, playback: playback, typeSize: typeSize, dark: dark))
        }
    }
}

extension GlanceContent {
    /// The exchange as laid out off the board: at the reading width, as tall
    /// as it is, on the chat's background in `dark` or, for its height alone, as is.
    static func offscreen(
        topic: String, model: AppModel, playback: AudioPlayback, typeSize: DynamicTypeSize, dark: Bool? = nil
    ) -> AnyView {
        AnyView(
            GlanceContent(topic: topic, width: CanvasLayout.readingWidth)
                .fixedSize(horizontal: false, vertical: true)
                .background(Color(uiColor: .systemBackground))
                .environment(model).environment(playback)
                .environment(\.colorScheme, dark == true ? .dark : .light)
                .environment(\.dynamicTypeSize, typeSize)
                .tint(.app))
    }

    /// The photos in a chat's exchange as it shows.
    static func photos(_ model: AppModel, topic: String, showThinking: Bool) -> [Blob] {
        let feed = model.feed(topic)
        let running = feed.topic?.state == .running
        let glance = ChatGlance(messages: feed.messages, showThinking: showThinking, running: running)
        return [glance.owner, glance.agent].compactMap { $0 }.flatMap(\.blobs).filter { $0.mime.hasPrefix("image/") }
    }

    /// What a chat's exchange shows, changing whenever it does.
    static func version(_ model: AppModel, topic: String, showThinking: Bool, showTools: Bool) -> String {
        let feed = model.feed(topic)
        let info = feed.topic
        let running = info?.state == .running
        let glance = ChatGlance(messages: feed.messages, showThinking: showThinking, running: running)
        let said = [glance.owner, glance.agent].map { m in
            m.map { "\($0.id)/\($0.edited ?? 0)/\($0.text.count)/\($0.transcript?.count ?? 0)/\($0.delivery?.rawValue ?? "")" } ?? "-"
        }
        let tool = running && showTools ? feed.currentTool.map { "\($0.call.name)/\($0.call.detail ?? "")/\($0.call.done)/\($0.others)" } ?? "" : ""
        return said.joined(separator: "|") + "|\(running)|\(tool)|\(info.map { model.shownState($0).rawValue } ?? "")"
    }
}

/// A chat window's exchange as its picture, fitted whole; until the first
/// picture, `fallback`. Each new picture fades in over the one before.
struct RasterBody<Fallback: View>: View {
    let slot: WindowRaster
    let width: Double
    let height: Double
    /// What the picture says, for VoiceOver.
    let label: String
    @ViewBuilder var fallback: Fallback

    var body: some View {
        ZStack(alignment: .topLeading) {
            if let image = slot.image {
                let size = slot.size
                let fit = min(width / max(1, size.width), height / max(1, size.height))
                Image(decorative: image, scale: 1)
                    .resizable()
                    .interpolation(.high)
                    .frame(width: size.width * fit, height: size.height * fit)
                    .id(slot.generation)
                    .transition(.opacity)
            } else {
                fallback.transition(.opacity)
            }
        }
        .frame(width: width, height: height, alignment: .topLeading)
        .background(Color(uiColor: .systemBackground))
        .clipped()
        .animation(.easeOut(duration: 0.2), value: slot.generation)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
    }
}

/// A chat's live screen, or what it last said while there is none.
struct TerminalBody: View {
    let slot: ScreenSlot
    let window: WireCanvasWindow
    let zoom: Double
    let width: Double
    /// The room under the title bar.
    let height: Double
    let dark: Bool
    /// Its text drawn to be read; otherwise its rows as bars, as for a window too small or far to read.
    let detailed: Bool

    /// A monospace character's width per point of size.
    static let advance: Double = {
        let font = UIFont.monospacedSystemFont(ofSize: 100, weight: .regular)
        let width = ("0000000000" as NSString).size(withAttributes: [.font: font]).width / 1000
        return width > 0.3 && width < 1 ? width : 0.6
    }()

    var body: some View {
        if let screen = slot.screen, screen.lines != nil {
            let inset = CanvasWindowView.inset * zoom
            let size = RunStyle.fontSize(cols: screen.columns, width: width - 2 * inset, advance: Self.advance)
            let line = UIFont.monospacedSystemFont(ofSize: size, weight: .regular).lineHeight
            let palette = dark ? TermPalette.dark : TermPalette.light
            // The bottom rows that fit: what a terminal shows last.
            let shown = max(0, Int((height - inset * 0.75) / line))
            let rows = Array(slot.rows(dark: dark).suffix(shown))
            let text = detailed ? Array(slot.text(dark: dark).suffix(shown)) : []
            let cell = size * Self.advance
            let font = Font.system(size: size, design: .monospaced)
            let fg = Color(palette.fg)
            let detailed = detailed
            // One drawing per window, never a view per row, so the board redraws quickly.
            SwiftUI.Canvas { context, canvas in
                let top = canvas.height - inset * 0.75 - Double(rows.count) * line
                for (index, row) in rows.enumerated() {
                    let y = top + Double(index) * line
                    if detailed {
                        for fill in row.fills {
                            context.fill(
                                Path(CGRect(x: inset + Double(fill.column) * cell, y: y, width: Double(fill.width) * cell, height: line)),
                                with: .color(fill.color))
                        }
                        context.draw(Text(text[index]).font(font).foregroundStyle(fg), at: CGPoint(x: inset, y: y), anchor: .topLeading)
                    } else {
                        for fill in row.fills {
                            context.fill(
                                Path(CGRect(x: inset + Double(fill.column) * cell, y: y, width: Double(fill.width) * cell, height: line)),
                                with: .color(fill.color.opacity(0.7)))
                        }
                        for bar in row.bars {
                            context.fill(
                                Path(CGRect(
                                    x: inset + Double(bar.column) * cell, y: y + line * 0.25, width: Double(bar.width) * cell,
                                    height: line * 0.5)),
                                with: .color(bar.color.opacity(0.45)))
                        }
                    }
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Terminal screen")
        } else if slot.screen?.unavailable != nil {
            PeekBody(
                peek: window.peek ?? [], zoom: zoom, note: "No terminal screen · latest messages",
                empty: "No terminal screen.")
        } else {
            Note(text: "Reading the terminal…", zoom: zoom)
        }
    }
}

/// What an agent last said and was asked: the owner's prompts in their bubble, text between steps muted.
struct PeekBody: View {
    let peek: [WireOverviewMessage]
    let zoom: Double
    let note: String
    let empty: String

    var body: some View {
        if peek.isEmpty {
            Note(text: empty, zoom: zoom)
        } else {
            let size = 14 * zoom
            VStack(alignment: .leading, spacing: 8 * zoom) {
                Text(note.uppercased())
                    .font(.system(size: 11 * zoom, weight: .semibold))
                    .foregroundStyle(.secondary)
                ForEach(Array(peek.enumerated()), id: \.offset) { _, message in
                    if message.owner {
                        Text(message.text)
                            .font(.system(size: size))
                            .lineLimit(3)
                            .foregroundStyle(Color.white)
                            .padding(.horizontal, 10 * zoom)
                            .padding(.vertical, 5 * zoom)
                            .background(Color.app, in: RoundedRectangle(cornerRadius: 12 * zoom, style: .continuous))
                            .frame(maxWidth: .infinity, alignment: .trailing)
                    } else {
                        Text(message.text)
                            .font(.system(size: size))
                            .italic(message.response)
                            .lineLimit(5)
                            .foregroundStyle(message.response ? Color.secondary : Color.primary)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            .padding(14 * zoom)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
            .clipped()
        }
    }
}

private struct Note: View {
    let text: String
    let zoom: Double

    var body: some View {
        Text(text)
            .font(.system(size: 13 * zoom))
            .foregroundStyle(.secondary)
            .padding(12 * zoom)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}

// MARK: The minimap

/// The whole board small, by frame state, with the part in view; a touch or drag there moves the view.
struct BoardMinimap: View {
    @Environment(\.colorScheme) private var scheme
    let canvas: Board
    let camera: CanvasCamera
    let viewport: CGSize
    /// A board point to centre on, and whether the finger lifted.
    var onMove: (CanvasPoint, Bool) -> Void

    static let size = CGSize(width: 132, height: 84)

    var body: some View {
        let view = camera.visible(CanvasSize(w: viewport.width, h: viewport.height))
        let map = MapScale(fitting: canvas.contentBounds ?? view, in: CanvasSize(w: Self.size.width, h: Self.size.height), margin: 8)
        SwiftUI.Canvas { context, _ in
            for frame in canvas.frames {
                let rect = CGRect(map.toMap(frame.cells.points))
                let shape = Path(roundedRect: rect, cornerRadius: 2)
                let tint = frame.tint(dark: scheme == .dark)
                context.fill(shape, with: .color(tint.opacity(0.3)))
                context.stroke(shape, with: .color(tint.opacity(0.85)), lineWidth: 1)
            }
            for window in canvas.windows {
                context.fill(Path(CGRect(map.toMap(window.cells.points))), with: .color(.primary.opacity(0.3)))
            }
            for note in canvas.notes {
                let tint = canvas.frames.first { $0.project == note.project }?.tint(dark: scheme == .dark) ?? .secondary
                context.fill(Path(CGRect(map.toMap(note.cells.points))), with: .color(tint.opacity(0.7)))
            }
            let shown = Path(roundedRect: CGRect(map.toMap(view)), cornerRadius: 2)
            context.fill(shown, with: .color(Color.app.opacity(0.12)))
            context.stroke(shown, with: .color(Color.app), lineWidth: 1.5)
        }
        .frame(width: Self.size.width, height: Self.size.height)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color(uiColor: .separator), lineWidth: 0.5))
        .shadow(color: .black.opacity(0.12), radius: 10, y: 3)
        .gesture(
            DragGesture(minimumDistance: 0)
                .onChanged { value in onMove(map.toBoard(CanvasPoint(x: value.location.x, y: value.location.y)), false) }
                .onEnded { value in onMove(map.toBoard(CanvasPoint(x: value.location.x, y: value.location.y)), true) }
        )
        .accessibilityElement()
        .accessibilityLabel("Minimap")
        .accessibilityHint("Touch or drag to move the view")
        .accessibilityIdentifier("canvas-minimap")
    }
}

extension CGRect {
    init(_ rect: CanvasRect) { self.init(x: rect.x, y: rect.y, width: rect.w, height: rect.h) }
}

// MARK: The prompt

/// The selected window's prompt box, docked under the board: it sends the way
/// the chat does, and shows how its last message from here went.
struct CanvasPrompt: View {
    @Environment(AppModel.self) private var model
    let window: WireCanvasWindow
    var close: () -> Void
    var stop: (Topic) -> Void
    var resume: (HistoryEntry) -> Void
    @State private var queueMode = false
    @State private var opened = Int64(Date().timeIntervalSince1970 * 1000)

    var body: some View {
        let topic = window.topic.flatMap { model.listing.topics[$0] }
        let title = topic?.master == true ? "Master" : topic?.title ?? window.title
        let state = topic.map(model.shownState) ?? AgentState(window.state)
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                AgentAvatar(
                    name: title, state: state, symbol: topic?.master == true ? "crown.fill" : nil,
                    colors: topic?.master == true ? Theme.master : nil, picture: topic?.picture, size: 30)
                VStack(alignment: .leading, spacing: 1) {
                    HStack(spacing: 4) {
                        Text(title).font(.subheadline.weight(.semibold)).lineLimit(1)
                        if let topic { MutedMark(topic: topic) }
                        KeptMark(kept: topic?.kept ?? window.kept)
                        // The project beneath names the machine.
                        MachineMark(machine: topic.map(\.machine) ?? window.machine, name: false)
                    }
                    HStack(spacing: 4) {
                        TeamTagMark(topic: topic, part: .manager, followed: true)
                        Text([state.label, window.project].filter { !$0.isEmpty }.joined(separator: " · ")).lineLimit(1)
                        TeamTagMark(topic: topic, part: .member, separated: true)
                        if let sent = lastSent(window.topic) {
                            Text("·")
                            DeliveryMark(message: sent).imageScale(.small)
                        }
                    }
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
                .accessibilityElement(children: .combine)
                Spacer(minLength: 4)
                if let topic {
                    Button {
                        model.push(.topic(topic.id))
                    } label: {
                        Text("Open").font(.subheadline.weight(.semibold))
                            .padding(.horizontal, 12)
                            .frame(minHeight: 32)
                            .background(Color.app.opacity(0.14), in: Capsule())
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(Color.app)
                    .accessibilityLabel("Open Chat")
                    .accessibilityIdentifier("canvas-open-chat")
                    Image(systemName: "ellipsis.circle")
                        .font(.title3)
                        .foregroundStyle(Color.app)
                        .frame(width: 36, height: 36)
                        .contentShape(Rectangle())
                        .modifier(ChatActions(topic: topic, title: title, stop: stop, interrupt: true, placement: .menu))
                        .accessibilityLabel("Actions for \(title)")
                        .accessibilityIdentifier("canvas-prompt-actions")
                }
                Button(action: close) {
                    Image(systemName: "xmark.circle.fill")
                        .font(.title3)
                        .symbolRenderingMode(.hierarchical)
                        .foregroundStyle(.secondary)
                        .frame(width: 36, height: 36)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Deselect")
                .accessibilityIdentifier("canvas-deselect")
            }
            .padding(.horizontal, 14)
            .padding(.top, 10)
            .padding(.bottom, 6)
            if window.exited == true {
                HStack {
                    Text("This conversation has ended.")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 8)
                    if let entry = model.endedChoices(window).resume {
                        Button("Resume", systemImage: "arrow.counterclockwise") { resume(entry) }
                            .buttonStyle(.bordered)
                            .accessibilityIdentifier("canvas-resume")
                    }
                }
                .padding(.horizontal, 14)
                .padding(.bottom, 14)
            } else if let topic, topic.state != .exited {
                Composer(topic: topic.id, replyTo: .constant(nil), queueMode: $queueMode, showsModes: topic.state == .running)
            } else {
                Text(window.topic == nil ? "This agent has no chat yet, so it can't take a prompt from here." : "This agent has exited.")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 14)
                    .padding(.bottom, 14)
            }
        }
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("canvas-prompt")
    }

    /// The newest message the owner sent to this chat since the box opened.
    private func lastSent(_ topic: String?) -> Message? {
        guard let topic else { return nil }
        let messages = model.feed(topic).messages
        for message in messages.reversed() {
            if message.ts < opened { return nil }
            if message.from == .owner && message.clientId != nil { return message }
        }
        return nil
    }
}

// MARK: Touches

/// Calls back once a frame, as the screen draws, with the seconds since it started, until stopped.
@MainActor
final class FrameClock: NSObject {
    private var link: CADisplayLink?
    private var start: CFTimeInterval = 0
    private var tick: ((Double) -> Void)?

    var running: Bool { link != nil }

    func run(_ tick: @escaping (Double) -> Void) {
        stop()
        self.tick = tick
        let link = CADisplayLink(target: self, selector: #selector(step))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        start = CACurrentMediaTime()
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    func stop() {
        link?.invalidate()
        link = nil
        tick = nil
    }

    @objc private func step(_ link: CADisplayLink) {
        // Where the board is when this frame shows.
        tick?(link.targetTimestamp - start)
    }
}

/// The board's touches, read by UIKit recognizers on a view over everything
/// drawn on it, so whatever a window shows never takes one: one finger pans
/// the board, wherever it starts on a window's chat or terminal, or drags a
/// window by its title bar or a frame by its header; two pinch, wherever they
/// are; a tap selects, a double tap zooms in, and a two-finger tap zooms out,
/// as in Maps; holding a window, anywhere on it, opens its menu, as does its ⋯.
struct BoardTouches: UIViewRepresentable {
    struct Handler {
        /// A finger touched down with none already down; true if that stopped the board gliding.
        var touched: () -> Bool
        var panBegan: (CGPoint) -> Void
        /// The finger's travel since it began.
        var panMoved: (Double, Double) -> Void
        /// The travel, and the finger's velocity as it lifted, in points per
        /// second; none when the pan was cancelled (as by a pinch).
        var panEnded: (Double, Double, CGPoint?) -> Void
        var pinchBegan: (CGPoint) -> Void
        var pinchMoved: (Double, CGPoint) -> Void
        var pinchEnded: () -> Void
        var tapped: (CGPoint) -> Void
        /// A second tap soon after the first, near it.
        var doubleTapped: (CGPoint) -> Void
        /// Two fingers tapping together, at their midpoint.
        var twoFingerTapped: (CGPoint) -> Void
        /// The menu a long press here opens, if it is on a window with one, a frame's header, or a note.
        var menu: (CGPoint) -> Menu?
        /// The ⋯ of a window here, which opens its menu at once, if it has one.
        var actions: (CGPoint) -> Menu?
    }

    /// A window's actions, opened by pressing and holding it.
    struct Menu {
        var key: String
        /// The window on screen, which lifts while its menu shows.
        var rect: CGRect
        var corner: CGFloat
        var menu: UIMenu
        /// Called once the menu has closed.
        var closed: () -> Void
    }

    var handler: Handler

    func makeUIView(context: Context) -> TouchView {
        TouchView(handler: handler)
    }

    func updateUIView(_ view: TouchView, context: Context) {
        view.handler = handler
    }

    /// Takes every touch on the board. The board's recognizers are its own;
    /// the press a window's menu waits on is on `presses`, a view that fills
    /// it, as a list's rows are in the list that scrolls them; a window's ⋯
    /// is `actions`, placed under the finger that touches it.
    final class TouchView: UIView, UIGestureRecognizerDelegate, UIContextMenuInteractionDelegate {
        var handler: Handler
        let presses = UIView()
        let actions = UIButton(type: .custom)
        /// The window whose menu was asked for, and whether it shows now.
        private var shown: Menu?
        private var showing = false
        private let pan = UIPanGestureRecognizer()
        private let pinch = UIPinchGestureRecognizer()
        private let tap = UITapGestureRecognizer()
        private let twoFingerTap = UITapGestureRecognizer()
        private let touchDown = TouchDown()
        /// The last tap, which a second one soon after and near it makes a double tap.
        private var lastTap: (at: CGPoint, time: TimeInterval)?
        static let doubleTapTime: TimeInterval = 0.4
        /// Where the latest touch went down: what a pan starts on.
        private var down: CGPoint?
        /// Two fingers pinched since they went down: lifting them is not a two-finger tap.
        private var pinchedThisTouch = false
        /// The touch down now stopped the board gliding: lifting it is not a tap.
        private var stoppedGlide = false
        /// The board's own recognizers.
        var own: [UIGestureRecognizer] { [pan, pinch, tap, twoFingerTap, touchDown] }

        init(handler: Handler) {
            self.handler = handler
            super.init(frame: .zero)
            backgroundColor = .clear
            isMultipleTouchEnabled = true
            pan.maximumNumberOfTouches = 1
            pan.addTarget(self, action: #selector(panned))
            pinch.addTarget(self, action: #selector(pinched))
            // A tap selects at once; a second one soon after and near it zooms in.
            tap.addTarget(self, action: #selector(tapped))
            twoFingerTap.numberOfTouchesRequired = 2
            twoFingerTap.addTarget(self, action: #selector(twoFingerTapped))
            // A short pinch moves its fingers less than a tap allows; it must not
            // also zoom back out as a two-finger tap when they lift.
            twoFingerTap.require(toFail: pinch)
            touchDown.landed = { [weak self] touches in self?.landed(touches) }
            for recognizer in own {
                recognizer.delegate = self
                addGestureRecognizer(recognizer)
            }
            presses.backgroundColor = .clear
            presses.isMultipleTouchEnabled = true
            // Pressing and holding a window, or a secondary click, opens its actions.
            presses.addInteraction(UIContextMenuInteraction(delegate: self))
            addSubview(presses)
            actions.backgroundColor = .clear
            actions.showsMenuAsPrimaryAction = true
            actions.isAccessibilityElement = false
            addSubview(actions)
        }

        required init?(coder: NSCoder) { fatalError("not used") }

        override func layoutSubviews() {
            super.layoutSubviews()
            presses.frame = bounds
        }

        /// Every touch on the board lands here, never on what is drawn under
        /// it: on a window's ⋯, the button that opens its menu; anywhere else,
        /// `presses`, under the board's own recognizers.
        override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
            guard isUserInteractionEnabled, !isHidden, alpha > 0.01, self.point(inside: point, with: event) else { return nil }
            // Whatever the event says of itself: SwiftUI may ask with none.
            if !showing, let button = handler.actions(point) {
                actions.frame = button.rect
                actions.menu = button.menu
                return actions
            }
            return presses
        }

        /// The first finger of a touch: a new touch starts afresh, and stops the board where it glides.
        private func landed(_ touches: Set<UITouch>) {
            pinchedThisTouch = false
            stoppedGlide = handler.touched()
            down = touches.count == 1 ? touches.first?.location(in: self) : nil
        }

        @objc private func panned(_ recognizer: UIPanGestureRecognizer) {
            let travel = recognizer.translation(in: self)
            switch recognizer.state {
            case .began:
                cancelPress()
                let at = recognizer.location(in: self)
                handler.panBegan(down ?? CGPoint(x: at.x - travel.x, y: at.y - travel.y))
                handler.panMoved(travel.x, travel.y)
            case .changed:
                handler.panMoved(travel.x, travel.y)
            case .ended:
                handler.panEnded(travel.x, travel.y, recognizer.velocity(in: self))
            case .cancelled, .failed:
                handler.panEnded(travel.x, travel.y, nil)
            default: break
            }
        }

        @objc private func pinched(_ recognizer: UIPinchGestureRecognizer) {
            switch recognizer.state {
            case .began:
                cancelPress()
                pinchedThisTouch = true
                // A pinch takes over from a one-finger pan or drag, which ends where it is.
                if pan.state == .began || pan.state == .changed {
                    pan.isEnabled = false
                    pan.isEnabled = true
                }
                handler.pinchBegan(recognizer.location(in: self))
            case .changed:
                handler.pinchMoved(recognizer.scale, recognizer.location(in: self))
            case .ended, .cancelled, .failed:
                handler.pinchEnded()
            default: break
            }
        }

        @objc private func tapped(_ recognizer: UITapGestureRecognizer) {
            guard recognizer.state == .ended else { return }
            // A touch that stopped the board gliding only stops it, as in a scroll view.
            guard !stoppedGlide else {
                lastTap = nil
                return
            }
            let at = recognizer.location(in: self)
            let now = ProcessInfo.processInfo.systemUptime
            if let last = lastTap, now - last.time < Self.doubleTapTime, hypot(at.x - last.at.x, at.y - last.at.y) < 30 {
                lastTap = nil
                handler.doubleTapped(at)
            } else {
                lastTap = (at, now)
                handler.tapped(at)
            }
        }

        @objc private func twoFingerTapped(_ recognizer: UITapGestureRecognizer) {
            guard recognizer.state == .ended, recognizer.numberOfTouches >= 2, !pinchedThisTouch else { return }
            handler.twoFingerTapped(recognizer.location(in: self))
        }

        override func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
            // Never a pan while two fingers pinch, and nothing moves the board while a window's menu shows.
            if recognizer === pan, pinch.state == .began || pinch.state == .changed { return false }
            if showing, own.contains(where: { $0 === recognizer }) { return false }
            return super.gestureRecognizerShouldBegin(recognizer)
        }

        func gestureRecognizer(
            _ recognizer: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer
        ) -> Bool {
            // A swipe across the board pans it: the screens around it, as the
            // navigation's swipes back from the edge or from anywhere, wait for its pan.
            guard recognizer === pan, other.view !== self, other.view !== presses, other.view !== actions else { return false }
            if backSwipes.contains(where: { $0 === other }) { return true }
            guard other is UIPanGestureRecognizer, let view = other.view else { return false }
            return isDescendant(of: view)
        }

        /// The swipes back of the navigation showing the board.
        private var backSwipes: [UIGestureRecognizer] {
            var next = self.next
            while let responder = next, !(responder is UINavigationController) { next = responder.next }
            guard let navigation = next as? UINavigationController else { return [] }
            var swipes = [navigation.interactivePopGestureRecognizer]
            if #available(iOS 26.0, *) { swipes.append(navigation.interactiveContentPopGestureRecognizer) }
            return swipes.compactMap { $0 }
        }

        func gestureRecognizer(
            _ recognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer
        ) -> Bool {
            // The board's recognizers never wait on one another (the pan gives way to
            // the pinch above), nor on anything else around. The press a window's menu
            // waits on never stops the pan or the pinch, which stop it as they begin
            // (`cancelPress`); taps still give way to it, and nothing begins while it shows.
            guard other.view === presses else { return true }
            return recognizer !== tap && recognizer !== twoFingerTap
        }

        /// Stops the press a window's menu waits on, so the menu never opens over a board that moves.
        private func cancelPress() {
            guard !showing else { return }
            for recognizer in presses.gestureRecognizers ?? [] {
                recognizer.isEnabled = false
                recognizer.isEnabled = true
            }
        }

        // MARK: A window's menu

        func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, configurationForMenuAtLocation location: CGPoint
        ) -> UIContextMenuConfiguration? {
            // A press that became a pan, a drag, or a pinch stays one.
            for recognizer in [pan, pinch] as [UIGestureRecognizer] where recognizer.state == .began || recognizer.state == .changed {
                return nil
            }
            guard let target = handler.menu(location) else { return nil }
            shown = target
            return UIContextMenuConfiguration(identifier: target.key as NSString, previewProvider: nil) { _ in target.menu }
        }

        func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, configuration: UIContextMenuConfiguration,
            highlightPreviewForItemWithIdentifier identifier: any NSCopying
        ) -> UITargetedPreview? {
            preview()
        }

        func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, configuration: UIContextMenuConfiguration,
            dismissalPreviewForItemWithIdentifier identifier: any NSCopying
        ) -> UITargetedPreview? {
            preview()
        }

        func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, willDisplayMenuFor configuration: UIContextMenuConfiguration,
            animator: (any UIContextMenuInteractionAnimating)?
        ) {
            // Once the menu is up, moving the finger never drags the window or pans the board.
            showing = true
            for recognizer in [pan, pinch] as [UIGestureRecognizer] {
                recognizer.isEnabled = false
                recognizer.isEnabled = true
            }
        }

        func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, willEndFor configuration: UIContextMenuConfiguration,
            animator: (any UIContextMenuInteractionAnimating)?
        ) {
            showing = false
            guard let target = shown else { return }
            shown = nil
            if let animator { animator.addCompletion { target.closed() } } else { target.closed() }
        }

        /// The pressed window, lifted as it is on screen, rounded like it.
        private func preview() -> UITargetedPreview? {
            guard let target = shown else { return nil }
            let rect = target.rect.intersection(bounds)
            guard !rect.isNull, rect.width >= 1, rect.height >= 1 else { return nil }
            let view = window.flatMap {
                $0.resizableSnapshotView(from: convert(rect, to: $0), afterScreenUpdates: false, withCapInsets: .zero)
            } ?? UIView()
            view.frame = CGRect(origin: .zero, size: rect.size)
            let parameters = UIPreviewParameters()
            parameters.visiblePath = UIBezierPath(roundedRect: view.bounds, cornerRadius: target.corner)
            parameters.backgroundColor = .clear
            return UITargetedPreview(
                view: view, parameters: parameters, target: UIPreviewTarget(container: self, center: CGPoint(x: rect.midX, y: rect.midY)))
        }
    }

    /// Tells of the fingers of a new touch as they land, before any other
    /// recognizer decides or the view hears of them, and recognizes nothing.
    final class TouchDown: UIGestureRecognizer {
        var landed: (Set<UITouch>) -> Void = { _ in }

        override init(target: Any?, action: Selector?) {
            super.init(target: target, action: action)
            cancelsTouchesInView = false
            delaysTouchesEnded = false
        }

        convenience init() { self.init(target: nil, action: nil) }

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
            // Only the first of a touch: failed, it hears nothing more until every finger lifts.
            landed(touches)
            state = .failed
        }
    }
}
