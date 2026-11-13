import Foundation
import MuxscopeKit

/// The canvas: the board, its windows' moves and rows, and terminal screens.
extension AppModel {
    // MARK: The canvas

    /// The board as the server last sent it, with this device's drops where they went.
    var shownCanvas: Board? {
        canvas?.moving(heldMoves.mapValues(\.cell))
    }

    /// What an ended window offers: its chat, when it has one here, and its
    /// conversation to resume, when history has it.
    func endedChoices(_ window: WireCanvasWindow) -> (chat: String?, resume: HistoryEntry?) {
        (window.topic.flatMap { state.topics[$0] != nil ? $0 : nil },
         history.first { $0.exited && $0.conversationKey == window.conversation_key })
    }

    /// Rereads the canvas; asked again while a read is out, it reads once more
    /// after it, and both callers wait for that. A failure keeps the last one shown.
    func refreshCanvas() async {
        if let canvasRead {
            canvasStale = true
            return await canvasRead.value
        }
        let read = Task { @MainActor [weak self] in
            guard let self else { return }
            repeat {
                canvasStale = false
                let args = canvasArgs(sizes: true)
                let sizes = WireCanvasSize.list(canvasRows)
                switch await request("agents", "canvas", args.isEmpty ? .null : .object(args), timeout: 20) {
                case .done(let value):
                    if let parsed = Board.parse(value) {
                        canvas = parsed
                        canvasLaidOut = sizes
                        canvasError = nil
                        screens.keep(Set(parsed.windows.compactMap(\.topic)))
                    } else {
                        canvasError = "The server sent a canvas this app cannot read"
                    }
                case .failed(let message), .uncertain(let message):
                    canvasError = message
                }
                canvasReads += 1
            } while canvasStale
            canvasRead = nil
        }
        canvasRead = read
        await read.value
    }

    /// Saves where windows were dropped. They show there at once and stay
    /// there until the reread that follows; a refused move puts them back.
    /// Nothing is sent again, whatever the outcome. The task tells whether it was saved.
    @discardableResult
    func moveWindows(_ moves: [WireCanvasMove]) -> Task<Bool, Never> {
        guard !moves.isEmpty else { return Task { true } }
        let drop = UUID()
        for move in moves { heldMoves[move.key] = (CanvasCell(x: Int(move.x), y: Int(move.y)), drop) }
        return Task { [weak self] in
            guard let self else { return false }
            var args = canvasArgs(sizes: true)
            args["moves"] = .array(moves.map(\.json))
            let outcome = await request("agents", "canvas_move", .object(args), timeout: 20)
            switch outcome {
            case .done: break
            case .failed(let message):
                Haptics.error()
                toast = Toast(text: message, isError: true)
            case .uncertain(let message):
                Haptics.error()
                toast = Toast(text: "\(message) The windows may have moved.", isError: true)
            }
            await refreshCanvas()
            // A later drop of the same window keeps its own place.
            for move in moves where heldMoves[move.key]?.drop == drop { heldMoves[move.key] = nil }
            if case .done = outcome { return true }
            return false
        }
    }

    /// What every canvas request says of this device: with `sizes`, the
    /// heights its windows are drawn at, unless every one is a terminal's; and
    /// whether it shows every recent ended agent.
    private func canvasArgs(sizes: Bool) -> [String: JSON] {
        var args: [String: JSON] = [:]
        let rows = WireCanvasSize.list(canvasRows)
        if sizes, !rows.isEmpty { args["sizes"] = .array(rows.map(\.json)) }
        if canvasExited { args["exited"] = true }
        return args
    }

    /// Shows every recent ended agent on the board, or only those that started live ones, then rereads it.
    func setCanvasExited(_ on: Bool) async {
        canvasExited = on
        UserDefaults.standard.set(on, forKey: Self.canvasExitedKey)
        await refreshCanvas()
    }

    /// The heights the board draws its windows at, as they settle: once they
    /// have held for a moment and differ from those sent, the board is read
    /// again with them, so the worker makes room.
    func proposeCanvasRows(_ rows: [String: Int]) {
        proposedRows?.cancel()
        proposedRows = Task { [weak self] in
            try? await Task.sleep(nanoseconds: Self.rowsSettle)
            guard let self, !Task.isCancelled else { return }
            let kept = rows.filter { $0.value != CanvasLayout.terminalRows }
            guard kept != canvasRows.filter({ $0.value != CanvasLayout.terminalRows }) else { return }
            canvasRows = rows
            await refreshCanvas()
        }
    }

    /// Gives a project, live or not, another of the 12 colors for every app;
    /// everything drawn in it changes at once, then the board is read again.
    /// `person` names another person's shared project.
    @discardableResult
    func setProjectColor(_ project: String, person: String? = nil, color: UInt32) async -> Bool {
        if ProjectColor.all.contains(color) { canvas = canvas?.recolored(project, person: person, to: color) }
        var args: [String: JSON] = ["project": .string(project), "color": .number(Double(color))]
        if let person { args["person"] = .string(person) }
        let outcome = await request("agents", "canvas_color", .object(args), timeout: 20)
        switch outcome {
        case .done: Haptics.select()
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) Its color may have changed.", isError: true)
        }
        await refreshCanvas()
        if case .done = outcome { return true }
        return false
    }

    /// What `canvas_color` names for a project as a list shows it: its own
    /// name, or for one another person shares (`group` its group here) its
    /// name and their person, nil until the share says who.
    func colorTarget(_ project: String, group: String?) -> (project: String, person: String?)? {
        guard let group = group.flatMap({ listing.groups[$0] }), group.sharedBy != nil else { return (project, nil) }
        guard let share = shares?.received(group: group.id) else { return nil }
        return (share.project, share.person)
    }

    /// Lays every window out again, then rereads the board.
    @discardableResult
    func tidyCanvas() async -> Bool {
        let args = canvasArgs(sizes: false)
        let outcome = await request("agents", "canvas_tidy", args.isEmpty ? .null : .object(args), timeout: 20)
        switch outcome {
        case .done: Haptics.success()
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) The board may have been tidied.", isError: true)
        }
        await refreshCanvas()
        if case .done = outcome { return true }
        return false
    }

    /// Reads these chats' terminal screens, sending each hash last read so
    /// unchanged ones come back without lines. Screens are only ever shown.
    func readScreens(_ topics: [String]) async {
        guard isOnline, !topics.isEmpty else { return }
        if case .done(let value) = await request("agents", "screens", screens.request(topics), timeout: 10),
            let list = Screen.list(value)
        {
            screens.apply(list)
        }
    }
}

// MARK: Colour that means a project or a manager

extension AppModel {
    /// Each project's colour, 0 to 11, from the board's last read, by project
    /// name, with or without a frame; a project shared with the owner by `project@person`.
    var projectColors: [String: UInt32] { canvas?.projectColors ?? [:] }

    /// The project's colour, or nil while the board has given it none.
    func projectColor(_ project: String) -> UInt32? { projectColors[project] }

    /// A project's colour as a list shows it: a shared one's (`group` its
    /// group here) under its sharer's person, apart from a same-named one of the owner's.
    func projectColor(_ project: String, group: String?) -> UInt32? {
        guard let target = colorTarget(project, group: group) else { return nil }
        return projectColors[target.person.map { "\(target.project)@\($0)" } ?? target.project]
    }

    /// A manager's own colour, the same on every device: from its chat id,
    /// which the server gives the conversation once and keeps across resumes.
    func managerColor(_ topic: Topic) -> UInt32? {
        guard topic.manager else { return nil }
        return ManagerColor.index(key: topic.id, projectColor: projectColor(listing.projectName(topic), group: topic.group))
    }

    /// The colour of the manager `id`, for a member's reference and the team rail.
    func managerColor(id: String?) -> UInt32? {
        id.flatMap { listing.topics[$0] }.flatMap(managerColor)
    }

    /// Reads the board for the home list's colours when one of `projects` has
    /// none yet, at most once a minute; the board keeps its own rereads.
    func readColors(for projects: [String]) async {
        guard link == .online else { return }
        let colors = projectColors
        guard canvas == nil || projects.contains(where: { colors[$0] == nil }) else { return }
        if let read = colorsRead, Date.now.timeIntervalSince(read) < 60 { return }
        colorsRead = .now
        await refreshCanvas()
    }
}
