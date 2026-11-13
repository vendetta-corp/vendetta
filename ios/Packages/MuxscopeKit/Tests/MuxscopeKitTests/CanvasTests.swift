import XCTest

@testable import MuxscopeKit

func window(
    _ key: String, _ project: String, _ x: Int32, _ y: Int32, state: WireTopicState = .idle, topic: String? = "",
    parent: String? = nil, terminal: Bool = true, exited: Bool = false, h: Int = 24
) -> WireCanvasWindow {
    var fields: [String: JSON] = [
        "key": .string(key), "title": .string(key), "provider": "claude", "project": .string(project),
        "state": .string(state.rawValue), "detail": "", "updated_ms": 0, "conversation_key": .string(key), "kept": false, "ephemeral": false,
        "x": .number(Double(x)), "y": .number(Double(y)), "w": 80, "h": .number(Double(h)), "terminal": .bool(terminal),
    ]
    if let topic = topic == "" ? "t-\(key)" : topic { fields["topic"] = .string(topic) }
    if let parent { fields["parent"] = .string(parent) }
    if exited { fields["exited"] = true }
    return try! JSON.object(fields).decode(WireCanvasWindow.self)
}

/// A schedule's note, 80 columns by 6 rows.
func note(_ id: String, _ project: String, _ x: Int32, _ y: Int32) -> WireCanvasNote {
    WireCanvasNote(
        key: "note:\(id):\(project)", kind: .schedule, id: id, title: id, detail: "Daily cluster health check",
        project: project, x: x, y: y, w: 80, h: 6)
}

func board(_ windows: [WireCanvasWindow]) -> Board {
    var projects: [String] = []
    for window in windows where !projects.contains(window.project) { projects.append(window.project) }
    return Board(
        asOfMs: 1, windows: windows,
        frames: projects.enumerated().compactMap { index, project in
            Board.frame(
                around: project, windows.filter { $0.project == project }, color: UInt32(index),
                parent: index == 0 ? nil : projects[0])
        })
}

final class CanvasFrameTests: XCTestCase {
    func testAFrameIsItsWindowsBoundsWithRoomForItsHeader() {
        let frame = Board.frame(around: "muxscope", [window("a", "muxscope", 10, 20), window("b", "muxscope", 94, 20)])
        XCTAssertEqual(
            frame, WireCanvasFrame(project: "muxscope", state: .ready, color: 0, parent: nil, x: 8, y: 17, w: 168, h: 28, person: nil, shared_by: nil))
        XCTAssertNil(Board.frame(around: "none", []))
    }

    func testTakesItsMostUrgentWindowsState() {
        XCTAssertEqual(Board.frameState([.idle, .running, .question]), .attention)
        XCTAssertEqual(Board.frameState([.idle, .approval]), .attention)
        XCTAssertEqual(Board.frameState([.idle, .starting]), .running)
        XCTAssertEqual(Board.frameState([.idle, .unknown]), .ready)
        XCTAssertEqual(Board.frameState([.unknown, .exited]), .unknown)
        XCTAssertEqual(Board.frameState([]), .unknown)
    }

    func testMovingAWindowGrowsItsFrameAndLeavesOtherProjectsAlone() {
        let canvas = board([window("a", "muxscope", 2, 3), window("b", "muxscope", 86, 3), window("c", "shop", 200, 3)])
        let moved = canvas.moving(["b": CanvasCell(x: 86, y: 40)])
        XCTAssertEqual(moved.windows.first { $0.key == "b" }.map { [$0.x, $0.y] }, [86, 40])
        // Drawn again around its windows, it keeps its color and its place in the tree.
        XCTAssertEqual(
            moved.frames.first { $0.project == "muxscope" },
            WireCanvasFrame(project: "muxscope", state: .ready, color: 0, parent: nil, x: 0, y: 0, w: 168, h: 65, person: nil, shared_by: nil))
        let shop = canvas.moving(["c": CanvasCell(x: 210, y: 3)]).frames.first { $0.project == "shop" }
        XCTAssertEqual(shop?.color, 1)
        XCTAssertEqual(shop?.parent, "muxscope")
        XCTAssertEqual(shop?.x, 208)
        XCTAssertEqual(moved.frames.first { $0.project == "shop" }, canvas.frames.first { $0.project == "shop" })
        // The original is untouched, and no move is no change.
        XCTAssertEqual(canvas.windows.first { $0.key == "b" }?.y, 3)
        XCTAssertEqual(canvas.moving([:]), canvas)
        XCTAssertEqual(canvas.moving(["b": CanvasCell(x: 86, y: 3)]), canvas)
    }

    func testMovingAWholeFrameMovesItByTheSameAmount() {
        let canvas = board([window("a", "muxscope", 2, 3), window("b", "muxscope", 86, 3)])
        let moves = Dictionary(uniqueKeysWithValues: canvas.windows.map { ($0.key, CanvasCell(x: Int($0.x) + 10, y: Int($0.y) + 5)) })
        let frame = canvas.moving(moves).frames[0]
        XCTAssertEqual([frame.x, frame.y], [10, 5])
        XCTAssertEqual([frame.w, frame.h], [canvas.frames[0].w, canvas.frames[0].h])
    }

    func testAWindowMovedIntoANewProjectGetsAFrame() {
        var canvas = board([window("a", "p", 2, 3)])
        canvas.frames = []
        XCTAssertEqual(canvas.moving(["a": CanvasCell(x: 4, y: 3)]).frames.map(\.project), ["p"])
    }

    func testReadsTheServersCanvas() throws {
        let value: JSON = [
            "as_of_ms": 5,
            "windows": [[
                "key": "k1", "title": "One", "provider": "codex", "project": "p", "state": "question", "detail": "",
                "updated_ms": 1, "conversation_key": "k1", "kept": false, "ephemeral": false, "x": 0, "y": 3, "w": 80, "h": 24, "terminal": false,
                "peek": [["owner": true, "response": false, "text": "hi", "ts_ms": 1]],
            ]],
            "frames": [["project": "p", "state": "attention", "color": 7, "parent": "hub", "x": -2, "y": 0, "w": 84, "h": 28]],
        ]
        let canvas = try XCTUnwrap(Board.parse(value))
        XCTAssertEqual(canvas.asOfMs, 5)
        XCTAssertEqual(canvas.windows.map(\.key), ["k1"])
        XCTAssertNil(canvas.windows[0].topic)
        XCTAssertNil(canvas.windows[0].parent)
        XCTAssertEqual(canvas.windows[0].peek?.first?.text, "hi")
        XCTAssertEqual(canvas.frames[0].state, .attention)
        XCTAssertEqual(canvas.frames[0].x, -2)
        XCTAssertEqual(canvas.frames[0].color, 7)
        XCTAssertEqual(canvas.frames[0].parent, "hub")
        XCTAssertEqual(canvas.notes, [])
        XCTAssertNil(Board.parse(["windows": []]))
    }

    func testEveryKeptColorColorsItsProjectAndARecolorShowsAtOnce() throws {
        let value: JSON = [
            "as_of_ms": 5, "windows": [],
            "frames": [["project": "p", "state": "ready", "color": 7, "x": 0, "y": 0, "w": 84, "h": 28]],
            "colors": [
                ["project": "p", "color": 7], ["project": "ended", "color": 2],
                ["project": "theirs", "person": "ana", "color": 9],
            ],
        ]
        let canvas = try XCTUnwrap(Board.parse(value))
        XCTAssertEqual(canvas.projectColors, ["p": 7, "ended": 2, "theirs@ana": 9])
        // A project with no live agent changes too, and only the one named.
        let ended = canvas.recolored("ended", to: 4)
        XCTAssertEqual(ended.projectColors, ["p": 7, "ended": 4, "theirs@ana": 9])
        let live = canvas.recolored("p", to: 11)
        XCTAssertEqual(live.frames[0].color, 11)
        XCTAssertEqual(live.projectColors["p"], 11)
        XCTAssertEqual(canvas.recolored("theirs", person: "ana", to: 0).projectColors["theirs@ana"], 0)
        XCTAssertEqual(canvas.recolored("new", to: 3).projectColors["new"], 3)
        // A board read without kept colours still has its frames'.
        XCTAssertEqual(board([window("a", "solo", 0, 0)]).projectColors, ["solo": 0])
    }

    func testReadsScheduleNotes() throws {
        let value: JSON = [
            "as_of_ms": 5,
            "windows": [[
                "key": "k1", "title": "Health check", "provider": "claude", "project": "p", "state": "exited", "detail": "",
                "updated_ms": 1, "conversation_key": "k1", "kept": false, "ephemeral": false, "parent": "note:daily:p", "x": 0, "y": 12, "w": 80, "h": 24,
                "terminal": false, "exited": true,
            ]],
            "frames": [["project": "p", "state": "unknown", "color": 0, "x": -2, "y": -3, "w": 84, "h": 40]],
            "notes": [[
                "key": "note:daily:p", "kind": "schedule", "id": "daily", "title": "daily", "detail": "Daily cluster health check",
                "project": "p", "x": 0, "y": 0, "w": 80, "h": 6,
            ]],
        ]
        let canvas = try XCTUnwrap(Board.parse(value))
        XCTAssertEqual(canvas.windows[0].exited, true)
        XCTAssertEqual(canvas.notes, [note("daily", "p", 0, 0)])
        XCTAssertEqual(Board.edges(canvas.windows, notes: canvas.notes), [CanvasEdge(parent: "note:daily:p", child: "k1")])
        // Everything on the board, notes too.
        XCTAssertEqual(canvas.contentBounds?.y, -3 * Board.cellHeight)
        XCTAssertEqual(canvas.places, [WireCanvasMove(key: "k1", x: 0, y: 12), WireCanvasMove(key: "note:daily:p", x: 0, y: 0)])
        XCTAssertEqual(canvas.places(["note:daily:p"]), [WireCanvasMove(key: "note:daily:p", x: 0, y: 0)])
    }

    func testAnEndedWindowHasNoScreenToRead() {
        XCTAssertEqual(
            Board.pollOrder(
                [window("e", "p", 0, 0, state: .exited, exited: true), window("l", "p", 90, 0)],
                camera: CanvasCamera(x: 0, y: 0, zoom: 0.5), viewport: CanvasSize(w: 2000, h: 2000)),
            ["t-l"])
    }

    func testMovingANoteMovesItAndItsFrameHoldsIt() throws {
        var canvas = board([window("a", "p", 2, 12)])
        canvas.notes = [note("daily", "p", 2, 3)]
        canvas.frames = [try XCTUnwrap(Board.frame(around: "p", canvas.windows, notes: canvas.notes, color: 4))]
        XCTAssertEqual(canvas.frames[0].y, 0)
        let moved = canvas.moving(["note:daily:p": CanvasCell(x: 2, y: -10)])
        XCTAssertEqual(moved.notes.map(\.y), [-10])
        XCTAssertEqual(moved.notes[0].detail, "Daily cluster health check")
        XCTAssertEqual(moved.frames[0].y, -13)
        XCTAssertEqual(moved.frames[0].color, 4)
        XCTAssertEqual(moved.windows, canvas.windows)
    }

    func testMovesGoAsCanvasMoveTakesThem() {
        XCTAssertEqual(WireCanvasMove(key: "k", x: -3, y: 7).json, ["key": "k", "x": -3, "y": 7])
        XCTAssertEqual(window("a", "p", 1, 2).move, WireCanvasMove(key: "a", x: 1, y: 2))
    }

    func testBoundsSpanEveryRectangle() {
        XCTAssertNil(CanvasRect.bounds([]))
        XCTAssertEqual(
            CanvasRect.bounds([CanvasRect(x: -5, y: 2, w: 10, h: 1), CanvasRect(x: 0, y: -1, w: 1, h: 1)]),
            CanvasRect(x: -5, y: -1, w: 10, h: 4))
    }
}

final class CanvasTreeTests: XCTestCase {
    func frame(_ project: String, parent: String? = nil, color: UInt32 = 0, x: Int32, y: Int32, w: UInt32 = 84, h: UInt32 = 28)
        -> WireCanvasFrame
    {
        WireCanvasFrame(project: project, state: .ready, color: color, parent: parent, x: x, y: y, w: w, h: h, person: nil, shared_by: nil)
    }

    func testEachProjectsColorIsAHueThirtyDegreesApartFrom45() {
        XCTAssertEqual(ProjectColor.hue(0), 45)
        XCTAssertEqual(ProjectColor.hue(1), 75)
        XCTAssertEqual(ProjectColor.hue(10), 345)
        XCTAssertEqual(ProjectColor.hue(11), 15)
        XCTAssertEqual(Set((0..<12).map { ProjectColor.hue(UInt32($0)) }).count, 12)
        // Out of range wraps, never crashes.
        XCTAssertEqual(ProjectColor.hue(12), 45)
    }

    func testEveryColorHasItsOwnName() {
        XCTAssertEqual(ProjectColor.all.count, 12)
        XCTAssertEqual(Set(ProjectColor.all.map(ProjectColor.name)).count, 12)
        XCTAssertEqual(ProjectColor.name(0), "Amber")
        XCTAssertEqual(ProjectColor.name(6), "Blue")
        XCTAssertEqual(ProjectColor.name(11), "Orange")
    }

    func testHSLBecomesTheExpectedRGB() {
        XCTAssertEqual(ProjectColor.hsl(0, 1, 0.5), TermColor(r: 255, g: 0, b: 0))
        XCTAssertEqual(ProjectColor.hsl(120, 1, 0.25), TermColor(r: 0, g: 128, b: 0))
        XCTAssertEqual(ProjectColor.hsl(240, 1, 0.5), TermColor(r: 0, g: 0, b: 255))
        XCTAssertEqual(ProjectColor.hsl(45, 0.65, 0.42), TermColor(r: 177, g: 142, b: 37))
        XCTAssertEqual(ProjectColor.hsl(200, 0, 0.5), TermColor(r: 128, g: 128, b: 128))
    }

    func testProjectColorsReadOnBothThemes() {
        // Most hues keep the suggested lightness; the bright ones darken by day, the deep ones lighten at night.
        XCTAssertEqual(ProjectColor.rgb(6, dark: false), ProjectColor.hsl(225, 0.65, 0.42))
        XCTAssertEqual(ProjectColor.rgb(5, dark: true), ProjectColor.hsl(195, 0.70, 0.62))
        XCTAssertNotEqual(ProjectColor.rgb(1, dark: false), ProjectColor.hsl(75, 0.65, 0.42))
        for color in UInt32(0)..<12 {
            let light = ProjectColor.rgb(color, dark: false)
            let dark = ProjectColor.rgb(color, dark: true)
            XCTAssertGreaterThanOrEqual(light.contrast(ProjectColor.lightGround), 3, "light \(color)")
            XCTAssertGreaterThanOrEqual(dark.contrast(ProjectColor.darkGround), 3, "dark \(color)")
            // Each stays its own hue: no two projects look alike.
            XCTAssertLessThan(light.luminance, dark.luminance)
        }
        XCTAssertEqual(Set((0..<12).map { ProjectColor.rgb(UInt32($0), dark: false) }).count, 12)
    }

    func testALineGoesDownHalfwayAcrossAndDownIntoTheChild() {
        let master = frame("hub", color: 4, x: 100, y: 0, w: 84, h: 28)
        let child = frame("shop", parent: "hub", color: 1, x: 0, y: 38)
        let line = TreeLine(parent: master, child: child)
        XCTAssertEqual(line.color, 4)
        // Parent bottom middle (142, 28) cells, child top middle (42, 38): halfway at row 33.
        XCTAssertEqual(
            line.points,
            [
                CanvasPoint(x: 142 * 8, y: 28 * 16), CanvasPoint(x: 142 * 8, y: 33 * 16),
                CanvasPoint(x: 42 * 8, y: 33 * 16), CanvasPoint(x: 42 * 8, y: 38 * 16),
            ])
        // A child dragged above its parent still meets it halfway.
        let above = TreeLine(parent: master, child: frame("shop", parent: "hub", x: 0, y: -60))
        XCTAssertEqual(above.points.map(\.y), [28 * 16, -16 * 16, -16 * 16, -60 * 16] as [Double])
    }

    func testLinesJoinFramesOnTheBoardAndFollowADrag() {
        let frames = [
            frame("hub", x: 0, y: 0), frame("a", parent: "hub", x: 0, y: 38), frame("b", parent: "gone", x: 100, y: 38),
            frame("c", parent: "c", x: 200, y: 38),
        ]
        XCTAssertEqual(Board.treeLines(frames).map(\.id), ["hub>a"])
        // Frames drawn again around dragged windows draw their lines again too.
        let canvas = board([window("m", "hub", 2, 3), window("w", "work", 2, 40)])
        let before = Board.treeLines(canvas.frames)
        let after = Board.treeLines(canvas.moving(["w": CanvasCell(x: 60, y: 40)]).frames)
        XCTAssertEqual(before.count, 1)
        XCTAssertEqual(after.first?.points.last, CanvasPoint(x: (58 + 42) * 8, y: 37 * 16))
        XCTAssertNotEqual(before, after)
    }
}

final class ChatGlanceTests: XCTestCase {
    func message(_ id: String, _ from: Sender, _ text: String, kind: MessageKind = .text, format: MessageFormat = .plain) -> Message {
        Message(id: id, topic: "t", from: from, ts: Int64(id) ?? 0, kind: kind, text: text, format: format)
    }

    func testShowsTheOwnersNewestMessageAndTheAgentsNewestAfterIt() {
        let voice = message("3", .owner, "", kind: .voice)
        let glance = ChatGlance(
            messages: [message("1", .owner, "Fix it"), message("2", .agent, "Done", format: .markdown), voice,
                       message("4", .agent, "On it", format: .markdown)],
            showThinking: true, running: false)
        XCTAssertEqual(glance.owner?.id, "3")
        XCTAssertEqual(glance.owner?.kind, .voice)
        XCTAssertEqual(glance.agent?.text, "On it")
        XCTAssertNil(glance.status)
        // Nothing yet since the owner's newest: no older reply shows below it.
        let waiting = ChatGlance(messages: [message("1", .agent, "Hello"), message("2", .owner, "Go")], showThinking: true, running: true)
        XCTAssertEqual(waiting.owner?.text, "Go")
        XCTAssertNil(waiting.agent)
        // Without anything from the owner, the agent's newest.
        XCTAssertEqual(ChatGlance(messages: [message("1", .agent, "Hi")], showThinking: true, running: false).agent?.text, "Hi")
    }

    func testARunningTurnShowsItsNewestResponseAndItsStatusAndThinkingAsTheChatDoes() {
        var progress = message("2", .agent, "", format: .progress)
        progress.responses = ["Reading the tests.", "Weighing the race."]
        progress.thinking = [1]
        let messages = [message("1", .owner, "Run the suite"), progress]
        let shown = ChatGlance(messages: messages, showThinking: true, running: true)
        XCTAssertEqual(shown.agent?.text, "Weighing the race.")
        XCTAssertEqual(shown.agent?.isThinking, true)
        XCTAssertNotNil(shown.status)
        XCTAssertTrue(shown.status?.isStatus ?? false)
        // With thinking hidden on this device, the response before it.
        let hidden = ChatGlance(messages: messages, showThinking: false, running: true)
        XCTAssertEqual(hidden.agent?.text, "Reading the tests.")
        // A finished turn has no working line.
        XCTAssertNil(ChatGlance(messages: messages, showThinking: true, running: false).status)
    }

    func testHiddenToolCallsLeaveEachResponseWithoutItsToolLinesOrOutWhenOnlyThose() {
        var progress = message("2", .agent, "", format: .progress)
        progress.responses = ["Reading the tests.\n\n\u{23FA} Bash(cargo test)", "\u{23FA} Edit(src/a.rs)", "Weighing it.\n\u{23FA} Read(b.rs)"]
        progress.thinking = [2]
        let messages = [message("1", .owner, "Run the suite"), progress]
        let all = messages.displayed(showThinking: true, showToolCalls: true)
        XCTAssertEqual(all.filter { $0.step == true }.map(\.text), progress.responses)
        // Thinking keeps what it says; the rest lose their tool lines, and one of only those is left out.
        let hidden = messages.displayed(showThinking: true, showToolCalls: false)
        XCTAssertEqual(hidden.filter { $0.step == true }.map(\.text), ["Reading the tests.", "Weighing it.\n\u{23FA} Read(b.rs)"])
        XCTAssertEqual(hidden.filter { $0.step == true }.map(\.id), ["2~0", "2~2"])
        XCTAssertEqual(messages.displayed(showThinking: false, showToolCalls: false).filter { $0.step == true }.map(\.text), ["Reading the tests."])
        let glance = ChatGlance(messages: messages, showThinking: false, running: true, showToolCalls: false)
        XCTAssertEqual(glance.agent?.text, "Reading the tests.")
        XCTAssertEqual(ChatGlance(messages: messages, showThinking: false, running: true).agent?.text, "\u{23FA} Edit(src/a.rs)")
    }

    func testTheModeIsChatUntilTheDeviceKeepsTerminalAndOnlyTerminalReadsScreens() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "canvas-mode-\(UUID())"))
        XCTAssertEqual(CanvasMode.stored(in: defaults), .chat)
        defaults.set("terminal", forKey: CanvasMode.key)
        XCTAssertEqual(CanvasMode.stored(in: defaults), .terminal)
        defaults.set("nonsense", forKey: CanvasMode.key)
        XCTAssertEqual(CanvasMode.stored(in: defaults), .chat)
        XCTAssertFalse(CanvasMode.chat.readsScreens)
        XCTAssertTrue(CanvasMode.terminal.readsScreens)
    }
}

final class ChatMenuTests: XCTestCase {
    func testAWindowsMenuPutsInterruptFirstThenTheChatListsActions() {
        let running = Topic(id: "t", title: "Fix", state: .running)
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: true, pinned: false),
            [[.interrupt], [.voiceNote, .pin, .mute, .keep, .ephemeral, .status, .terminal, .rename, .picture, .managers, .stop, .delete]])
        XCTAssertTrue(ChatAction.enabled(.interrupt, topic: running, interrupting: false))
        // Only once until the server answers.
        XCTAssertFalse(ChatAction.enabled(.interrupt, topic: running, interrupting: true))
        // The chat list has no Interrupt.
        XCTAssertEqual(ChatAction.menu(for: running, interrupt: false, pinned: true).first?.first, .voiceNote)
        // A board window's menu opens its chat or records a voice note first, then
        // the rest in their order, each once.
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: true, pinned: false, open: true),
            [[.open, .voiceNote], [.interrupt], [.pin, .mute, .keep, .ephemeral, .status, .terminal, .rename, .picture, .managers, .stop, .delete]])
        XCTAssertEqual(
            ChatAction.menu(for: Topic(id: "m", title: "Master", state: .idle, master: true), interrupt: true, pinned: true, open: true),
            [[.open, .voiceNote], [.interrupt], [.unpin, .mute, .status, .terminal, .picture, .stop]])
        XCTAssertTrue(ChatAction.enabled(.open, topic: running, interrupting: true))
        XCTAssertTrue(ChatAction.enabled(.voiceNote, topic: running, interrupting: true))
    }

    func testAnIdleWindowCannotBeInterruptedAndTheMasterIsNeverRenamedOrDeleted() {
        let idle = Topic(id: "m", title: "Master", state: .idle, master: true)
        let menu = ChatAction.menu(for: idle, interrupt: true, pinned: true)
        XCTAssertEqual(menu, [[.interrupt], [.voiceNote, .unpin, .mute, .status, .terminal, .picture, .stop]])
        XCTAssertFalse(ChatAction.enabled(.interrupt, topic: idle, interrupting: false))
        XCTAssertTrue(menu.joined().filter { $0 != .interrupt }.allSatisfy { ChatAction.enabled($0, topic: idle, interrupting: false) })
        // An exited agent is not stopped.
        let exited = Topic(id: "x", title: "Done", state: .exited)
        XCTAssertFalse(ChatAction.menu(for: exited, interrupt: true, pinned: false).joined().contains(.stop))
        XCTAssertEqual(ChatAction.allCases.filter(\.destructive), [.pause, .stop, .delete])
    }

    func testAPressFindsTheWindowUnderItButNotAHeaderOrTheBoard() {
        let canvas = board([window("a", "p", 2, 3), window("b", "p", 50, 3)])
        let camera = CanvasCamera(x: 0, y: 0, zoom: 1)
        let labels = [(project: "p", rect: CanvasRect(x: 16, y: 10, w: 100, h: 30))]
        let at = { (x: Double, y: Double) in
            CanvasLayout.window(at: CanvasPoint(x: x, y: y), canvas: canvas, camera: camera, labels: labels)?.key
        }
        XCTAssertEqual(at(200, 60), "a")
        XCTAssertEqual(at(200, 300), "a")
        XCTAssertEqual(at(450, 300), "b")
        XCTAssertEqual(at(1035, 60), "b")
        XCTAssertNil(at(20, 20))
        XCTAssertNil(at(2000, 60))
    }
}

final class CanvasCameraTests: XCTestCase {
    func testFitCentresEverythingAndNeverZoomsPastItsLimit() {
        let content = CanvasRect(x: 100, y: 50, w: 2000, h: 1000)
        let camera = CanvasCamera.fit(content, viewport: CanvasSize(w: 1096, h: 596), padding: 48)
        XCTAssertEqual(camera.zoom, 0.5, accuracy: 1e-9)
        let shown = camera.toScreen(content)
        XCTAssertEqual(shown.x, 48, accuracy: 1e-9)
        XCTAssertEqual(shown.mid.y, 298, accuracy: 1e-9)
        // A small board shows at full size, not blown up.
        XCTAssertEqual(CanvasCamera.fit(CanvasRect(x: 0, y: 0, w: 100, h: 100), viewport: CanvasSize(w: 1000, h: 1000)).zoom, 1)
        XCTAssertEqual(
            CanvasCamera.fit(CanvasRect(x: 0, y: 0, w: 1e7, h: 1e7), viewport: CanvasSize(w: 1000, h: 1000)).zoom,
            CanvasCamera.minZoom)
        // A phone in portrait fits a wide board by its width.
        let phone = CanvasCamera.fit(CanvasRect(x: 0, y: 0, w: 2880, h: 1200), viewport: CanvasSize(w: 402, h: 700), padding: 16)
        XCTAssertEqual(phone.zoom, 370.0 / 2880, accuracy: 1e-9)
    }

    func testZoomingKeepsThePointUnderTheFingersWhereItIs() {
        let camera = CanvasCamera(x: 120, y: -40, zoom: 0.5)
        let at = CanvasPoint(x: 300, y: 200)
        let under = camera.toBoard(at)
        let zoomed = camera.zoomed(at: at, to: 0.8)
        XCTAssertEqual(zoomed.zoom, 0.8)
        let still = zoomed.toBoard(at)
        XCTAssertEqual(still.x, under.x, accuracy: 1e-9)
        XCTAssertEqual(still.y, under.y, accuracy: 1e-9)
        XCTAssertEqual(camera.zoomed(at: at, to: 50).zoom, CanvasCamera.maxZoom)
        XCTAssertEqual(camera.zoomed(at: at, to: 0).zoom, CanvasCamera.minZoom)
        XCTAssertEqual(camera.panned(dx: 10, dy: -5), CanvasCamera(x: 130, y: -45, zoom: 0.5))
    }

    func testTheVisibleBoardAndADragInCellsFollowTheZoom() {
        XCTAssertEqual(
            CanvasCamera(x: -200, y: 100, zoom: 0.5).visible(CanvasSize(w: 800, h: 600)),
            CanvasRect(x: 400, y: -200, w: 1600, h: 1200))
        XCTAssertEqual(Board.cellDelta(dx: 8 * 5 * 0.5, dy: 16 * -2 * 0.5, zoom: 0.5), CanvasCell(x: 5, y: -2))
        XCTAssertEqual(Board.cellDelta(dx: 2, dy: 2, zoom: 1), CanvasCell(x: 0, y: 0))
    }

    func testDotsNeverCrowdCloserThan14Points() {
        XCTAssertEqual(CanvasCamera.dotSpacing(1), 24)
        XCTAssertGreaterThanOrEqual(CanvasCamera.dotSpacing(0.1), 14)
        XCTAssertLessThan(CanvasCamera.dotSpacing(0.1), 28)
    }

    func testADoubleTapZoomsInTwiceAroundTheFingerUpToTheMost() {
        let camera = CanvasCamera(x: 40, y: -10, zoom: 0.3)
        let at = CanvasPoint(x: 120, y: 300)
        let under = camera.toBoard(at)
        let closer = camera.zoomed(by: 2, keeping: under, at: at)
        XCTAssertEqual(closer.zoom, 0.6, accuracy: 1e-9)
        XCTAssertEqual(closer.toBoard(at).x, under.x, accuracy: 1e-9)
        XCTAssertEqual(closer.toBoard(at).y, under.y, accuracy: 1e-9)
        XCTAssertFalse(closer.atMostZoom)
        XCTAssertTrue(CanvasCamera(x: 0, y: 0, zoom: 1.5).zoomed(by: 2, keeping: under, at: at).atMostZoom)
        XCTAssertEqual(CanvasCamera(x: 0, y: 0, zoom: 0.1).zoomed(by: 0.5, keeping: under, at: at).zoom, CanvasCamera.minZoom)
    }

    func testATappedWindowComesCloseEnoughToReadItsChat() {
        // A window 640 board points wide, on a phone's board 393 wide and 600 tall.
        let short = CanvasRect(x: 1000, y: 200, w: 640, h: 384)
        let area = CanvasRect(x: 0, y: 0, w: 393, h: 600)
        let camera = CanvasCamera.reading(short, in: area)
        // As wide as the board less its margins: its chat, laid out 360 wide, at its own size.
        let shown = camera.toScreen(short)
        XCTAssertEqual(shown.w, 361, accuracy: 1e-9)
        XCTAssertEqual(shown.w / CanvasLayout.readingWidth, 1, accuracy: 0.01)
        XCTAssertEqual(shown.mid.x, 196.5, accuracy: 1e-9)
        // It fits down, so it is centred.
        XCTAssertEqual(shown.mid.y, 300, accuracy: 1e-9)
        // A tall window starts at the top, at the same zoom, to read on by panning.
        let tall = CanvasRect(x: 1000, y: 200, w: 640, h: 3200)
        let reading = CanvasCamera.reading(tall, in: area)
        XCTAssertEqual(reading.zoom, camera.zoom, accuracy: 1e-9)
        XCTAssertEqual(reading.toScreen(tall).y, CanvasCamera.readingMargin, accuracy: 1e-9)
        XCTAssertEqual(reading.toScreen(tall).mid.x, 196.5, accuracy: 1e-9)
        // On a wide screen its text is never much larger than a chat's.
        let wide = CanvasCamera.reading(short, in: CanvasRect(x: 0, y: 0, w: 1200, h: 800))
        XCTAssertEqual(wide.toScreen(short).w, CanvasLayout.readingWidth * CanvasCamera.readingMost, accuracy: 1e-9)
        // Never beyond the zoom limits.
        XCTAssertEqual(CanvasCamera.reading(CanvasRect(x: 0, y: 0, w: 8, h: 16), in: area).zoom, CanvasCamera.maxZoom)
    }

    func testANewLayoutKeepsTheWindowInViewWhereItWas() {
        let viewport = CanvasSize(w: 393, h: 600)
        let before = board([window("a", "p", 0, 0), window("b", "p", 0, 30), window("c", "p", 100, 0)])
        // The first window's exchange grew, so the worker moved the one under it down.
        let after = board([window("a", "p", 0, 0, h: 40), window("b", "p", 0, 46), window("c", "p", 100, 0)])
        let b = { (board: Board) in board.cells("b")!.points }
        let camera = CanvasCamera.centre(on: b(before).mid, viewport: viewport, zoom: 0.5)
        // The window under the view's middle stays where it was on screen, at any zoom.
        let moved = camera.movement(from: before, to: after, viewport: viewport, selected: nil)
        XCTAssertEqual(moved, CanvasPoint(x: 0, y: 16 * Board.cellHeight))
        XCTAssertEqual(camera.following(moved!).toScreen(b(after)), camera.toScreen(b(before)))
        let closer = camera.zoomed(at: CanvasPoint(x: 100, y: 100), to: 1.5)
        XCTAssertEqual(closer.following(moved!).toScreen(b(after)), closer.toScreen(b(before)))
        // The selected window, when in view, stays instead: here it did not move.
        XCTAssertNil(camera.movement(from: before, to: after, viewport: viewport, selected: "a"))
        // One out of view does not count.
        XCTAssertEqual(camera.movement(from: before, to: after, viewport: viewport, selected: "c"), moved)
        // Away from every window, the one in view nearest the middle.
        XCTAssertEqual(camera.panned(dx: 0, dy: -300).movement(from: before, to: after, viewport: viewport, selected: nil), moved)
        // A window coming moves the view as well.
        let grown = board([window("a", "p", 0, 0), window("b", "p", 0, 46), window("c", "p", 100, 0), window("d", "q", 0, 200)])
        XCTAssertEqual(camera.movement(from: before, to: grown, viewport: viewport, selected: nil), moved)
        // The window under the middle gone, the nearest still there.
        let gone = board([window("a", "p", 0, 10), window("c", "p", 100, 0)])
        XCTAssertEqual(camera.movement(from: before, to: gone, viewport: viewport, selected: "b"), CanvasPoint(x: 0, y: 10 * Board.cellHeight))
        // The owner's own move changes only places: nothing moves back.
        let dragged = board([window("a", "p", 0, 0), window("b", "p", 0, 60), window("c", "p", 100, 0)])
        XCTAssertNil(camera.movement(from: before, to: dragged, viewport: viewport, selected: nil))
        // With nothing in view, nothing to keep.
        XCTAssertNil(CanvasCamera(x: 5000, y: 5000, zoom: 0.5).movement(from: before, to: after, viewport: viewport, selected: nil))
    }

    func testAnAnimatedZoomKeepsItsAnchorStillAndLandsExactly() {
        let from = CanvasCamera(x: 10, y: 20, zoom: 0.2)
        let at = CanvasPoint(x: 200, y: 400)
        let to = from.zoomed(by: 2, keeping: from.toBoard(at), at: at)
        XCTAssertEqual(CanvasCamera.between(from, to, anchor: at, progress: 0), from)
        XCTAssertEqual(CanvasCamera.between(from, to, anchor: at, progress: 1), to)
        let halfway = CanvasCamera.between(from, to, anchor: at, progress: 0.5)
        // Even in scale: halfway from 0.2 to 0.4 is √2 × 0.2.
        XCTAssertEqual(halfway.zoom, 0.2 * 2.0.squareRoot(), accuracy: 1e-9)
        XCTAssertEqual(halfway.toBoard(at).x, from.toBoard(at).x, accuracy: 1e-9)
        XCTAssertEqual(halfway.toBoard(at).y, from.toBoard(at).y, accuracy: 1e-9)
        // Moving and zooming, the anchor's board point goes straight between its ends.
        let elsewhere = CanvasCamera(x: -500, y: 90, zoom: 0.8)
        let mid = CanvasCamera.between(from, elsewhere, anchor: at, progress: 0.5)
        XCTAssertEqual(mid.toBoard(at).x, (from.toBoard(at).x + elsewhere.toBoard(at).x) / 2, accuracy: 1e-9)
    }

    func testTheMinimapMapsTouchesBackToTheBoard() {
        let map = MapScale(fitting: CanvasRect(x: -100, y: 0, w: 2000, h: 1000), in: CanvasSize(w: 216, h: 116), margin: 8)
        XCTAssertEqual(map.scale, 0.1, accuracy: 1e-9)
        let middle = map.toBoard(CanvasPoint(x: 108, y: 58))
        XCTAssertEqual(middle.x, 900, accuracy: 1e-9)
        XCTAssertEqual(middle.y, 500, accuracy: 1e-9)
        XCTAssertEqual(map.toMap(CanvasRect(x: 900, y: 500, w: 2, h: 100)).w, 1)
    }
}

final class CanvasGlideTests: XCTestCase {
    let phone = CanvasSize(w: 402, h: 700)
    let camera = CanvasCamera(x: 0, y: 0, zoom: 1)

    /// The speed `t` seconds in, from the distance either side of it.
    func speed(_ glide: CanvasGlide, at t: Double) -> CanvasPoint {
        let (a, b) = (glide.travel(at: t - 0.0005), glide.travel(at: t + 0.0005))
        return CanvasPoint(x: (b.x - a.x) / 0.001, y: (b.y - a.y) / 0.001)
    }

    func testALetGoPanKeepsTheFingersSpeedAndSlowsToAStopAsAScrollViewDoes() throws {
        let glide = try XCTUnwrap(CanvasGlide(velocity: CanvasPoint(x: 1000, y: 0), camera: camera, content: nil, viewport: phone))
        // A scroll view's normal deceleration carries 1000 points a second about 499 points.
        XCTAssertEqual(glide.distance.x, 499, accuracy: 499 * 0.03)
        XCTAssertEqual(glide.distance.y, 0)
        XCTAssertEqual(glide.duration, log(1000 / CanvasGlide.leastSpeed) / (-log(CanvasGlide.rate) * 1000), accuracy: 1e-9)
        XCTAssertLessThan(glide.duration, 3)
        XCTAssertEqual(glide.travel(at: 0), CanvasPoint(x: 0, y: 0))
        XCTAssertEqual(glide.travel(at: glide.duration).x, glide.distance.x, accuracy: 1e-9)
        XCTAssertEqual(glide.travel(at: glide.duration + 10), glide.distance)
        // It starts at the finger's speed and slows, never turning back, to the least speed.
        XCTAssertEqual(glide.travel(at: 0.0001).x / 0.0001, 1000, accuracy: 1)
        XCTAssertEqual(speed(glide, at: glide.duration - 0.001).x, CanvasGlide.leastSpeed, accuracy: 0.5)
        var last = 0.0
        var step = Double.infinity
        for frame in 1...Int(glide.duration * 120) {
            let x = glide.travel(at: Double(frame) / 120).x
            XCTAssertGreaterThan(x, last)
            XCTAssertLessThan(x - last, step)
            step = x - last
            last = x
        }
    }

    func testEachDirectionSlowsOnItsOwnAndOnlyAFlingGlides() throws {
        let glide = try XCTUnwrap(CanvasGlide(velocity: CanvasPoint(x: -1000, y: 300), camera: camera, content: nil, viewport: phone))
        XCTAssertLessThan(glide.distance.x, 0)
        XCTAssertGreaterThan(glide.distance.y, 0)
        XCTAssertEqual(glide.distance.x / glide.distance.y, -(1000 - 20) / (300 - 20.0), accuracy: 1e-9)
        // The slower direction stops first and stays put.
        let early = glide.travel(at: glide.duration * 0.9)
        XCTAssertEqual(early.y, glide.distance.y, accuracy: 1e-9)
        XCTAssertNotEqual(early.x, glide.distance.x)
        // A finger that stopped before it lifted, or barely moved, lets the board rest.
        XCTAssertNil(CanvasGlide(velocity: CanvasPoint(x: 0, y: 0), camera: camera, content: nil, viewport: phone))
        XCTAssertNil(CanvasGlide(velocity: CanvasPoint(x: 15, y: -19), camera: camera, content: nil, viewport: phone))
    }

    func testAGlideGoesAsFarOnScreenAtAnyZoom() throws {
        let content = CanvasRect(x: -100_000, y: -100_000, w: 200_000, h: 200_000)
        let near = try XCTUnwrap(
            CanvasGlide(velocity: CanvasPoint(x: 800, y: -600), camera: CanvasCamera(x: 0, y: 0, zoom: 1.5), content: content, viewport: phone))
        let far = try XCTUnwrap(
            CanvasGlide(velocity: CanvasPoint(x: 800, y: -600), camera: CanvasCamera(x: 0, y: 0, zoom: 0.1), content: content, viewport: phone))
        XCTAssertEqual(near, far)
    }

    func testAGlideStopsSmoothlyBeforeTheBoardsContentLeavesTheView() throws {
        // Everything in view, 200 × 100 at (100, 300): a fling keeps all of it in view.
        let small = CanvasRect(x: 0, y: 0, w: 200, h: 100)
        let shown = CanvasCamera(x: 100, y: 300, zoom: 1)
        let right = try XCTUnwrap(CanvasGlide(velocity: CanvasPoint(x: 5000, y: 3000), camera: shown, content: small, viewport: phone))
        XCTAssertEqual(right.distance.x, 402 - 300, accuracy: 1e-6)
        XCTAssertEqual(right.distance.y, 700 - 400, accuracy: 1e-6)
        // It starts slower than the fling, so it slows all the way to the edge rather than hitting it.
        XCTAssertLessThan(right.velocity.x, 5000)
        let across = try XCTUnwrap(CanvasGlide(velocity: CanvasPoint(x: 5000, y: 0), camera: shown, content: small, viewport: phone))
        XCTAssertEqual(across.distance.x, right.distance.x, accuracy: 1e-9)
        XCTAssertEqual(speed(across, at: across.duration - 0.001).x, CanvasGlide.leastSpeed, accuracy: 0.5)
        let left = try XCTUnwrap(CanvasGlide(velocity: CanvasPoint(x: -5000, y: -3000), camera: shown, content: small, viewport: phone))
        XCTAssertEqual(left.distance.x, -100, accuracy: 1e-6)
        XCTAssertEqual(left.distance.y, -300, accuracy: 1e-6)
        // A gentle fling stops well before the edge, as far as it would anyway.
        let gentle = try XCTUnwrap(CanvasGlide(velocity: CanvasPoint(x: 100, y: 0), camera: shown, content: small, viewport: phone))
        XCTAssertEqual(gentle, CanvasGlide(velocity: CanvasPoint(x: 100, y: 0), camera: shown, content: nil, viewport: phone))

        // Zoomed in on a large board, it glides until the board's end reaches the middle of the view.
        let large = CanvasRect(x: 0, y: 0, w: 4000, h: 4000)
        let inside = CanvasCamera(x: -1000, y: -1000, zoom: 1)
        let toEnd = try XCTUnwrap(CanvasGlide(velocity: CanvasPoint(x: 9000, y: 0), camera: inside, content: large, viewport: phone))
        XCTAssertEqual(inside.panned(dx: toEnd.distance.x, dy: 0).toScreen(large).x, 201, accuracy: 1e-6)
        let short = try XCTUnwrap(CanvasGlide(velocity: CanvasPoint(x: 2000, y: 0), camera: inside, content: large, viewport: phone))
        XCTAssertEqual(short, CanvasGlide(velocity: CanvasPoint(x: 2000, y: 0), camera: inside, content: nil, viewport: phone))

        // Content the finger already dragged out of view glides no farther out, but back in.
        let away = CanvasCamera(x: 1000, y: 300, zoom: 1)
        XCTAssertNil(CanvasGlide(velocity: CanvasPoint(x: 3000, y: 0), camera: away, content: small, viewport: phone))
        let back = try XCTUnwrap(CanvasGlide(velocity: CanvasPoint(x: -3000, y: 0), camera: away, content: small, viewport: phone))
        XCTAssertLessThan(back.distance.x, 0)
    }
}

final class BoardLoadTests: XCTestCase {
    let tall = [WireCanvasSize(key: "a", h: 40)]

    func testABoardShowsOnceItsCanvasIsLaidOutWithTheHeightsItsChatsMake() {
        // Nothing read since it opened: a canvas kept from before may be out of date.
        XCTAssertFalse(BoardLoad(read: false, failed: false, measuring: false, sizes: [], laidOut: []).ready)
        // Read, but a chat is still being measured.
        XCTAssertFalse(BoardLoad(read: true, failed: false, measuring: true, sizes: [], laidOut: []).ready)
        // Measured taller than the canvas was laid out: the read with these heights is still to come.
        XCTAssertFalse(BoardLoad(read: true, failed: false, measuring: false, sizes: tall, laidOut: []).ready)
        XCTAssertFalse(BoardLoad(read: true, failed: false, measuring: false, sizes: tall, laidOut: nil).ready)
        XCTAssertFalse(
            BoardLoad(read: true, failed: false, measuring: false, sizes: tall, laidOut: [WireCanvasSize(key: "a", h: 30)]).ready)
        // Laid out with them.
        XCTAssertTrue(BoardLoad(read: true, failed: false, measuring: false, sizes: tall, laidOut: tall).ready)
        // Every window a terminal: no heights, and a canvas laid out with none.
        XCTAssertTrue(BoardLoad(read: true, failed: false, measuring: false, sizes: [], laidOut: []).ready)
    }

    func testAFailedReadShowsWhatThereIsAtOnce() {
        XCTAssertTrue(BoardLoad(read: true, failed: true, measuring: true, sizes: tall, laidOut: nil).ready)
        // Only once a read since opening failed: an old failure says nothing of this one.
        XCTAssertFalse(BoardLoad(read: false, failed: true, measuring: false, sizes: [], laidOut: []).ready)
        XCTAssertEqual(BoardLoad.mostWait, 3)
    }

    func testTheHeightsCompareAsTheyAreSent() {
        // Terminal heights are never sent, and heights are kept within the board's bounds.
        let rows = ["a": 40, "b": CanvasLayout.terminalRows, "c": 9_999]
        let sizes = WireCanvasSize.list(rows)
        XCTAssertEqual(sizes, [WireCanvasSize(key: "a", h: 40), WireCanvasSize(key: "c", h: UInt32(CanvasLayout.mostRows))])
        XCTAssertTrue(BoardLoad(read: true, failed: false, measuring: false, sizes: sizes, laidOut: WireCanvasSize.list(rows)).ready)
    }
}

final class CanvasScreenOrderTests: XCTestCase {
    let camera = CanvasCamera(x: 0, y: 0, zoom: 1)
    let viewport = CanvasSize(w: 1600, h: 900)

    func testOnlyWindowsInViewWithATerminalAndAChatSelectedFirstThenTheMostCentral() {
        let windows = [
            window("corner", "p", 0, 0),
            window("middle", "p", 60, 16),
            window("far", "p", 1000, 1000),
            window("peek", "p", 100, 0, terminal: false),
            window("chatless", "p", 100, 30, topic: nil),
            window("picked", "p", 100, 0),
        ]
        XCTAssertEqual(Board.pollOrder(windows, camera: camera, viewport: viewport), ["t-middle", "t-picked", "t-corner"])
        XCTAssertEqual(
            Board.pollOrder(windows, camera: camera, viewport: viewport, selected: "corner"),
            ["t-corner", "t-middle", "t-picked"])
    }

    func testAtMostTheLimit() {
        let many = (0..<40).map { window("w\($0)", "p", Int32($0 % 8) * 20, Int32($0 / 8) * 10) }
        XCTAssertEqual(Board.pollOrder(many, camera: CanvasCamera(x: 0, y: 0, zoom: 0.5), viewport: viewport).count, 24)
    }
}

final class CanvasEdgeTests: XCTestCase {
    func testFromEachParentOnTheBoardToItsChildren() {
        let windows = [
            window("m", "dot", 0, 0), window("a", "p", 0, 40, parent: "m"), window("b", "q", 90, 40, parent: "gone"),
            window("c", "q", 0, 80, parent: "c"),
        ]
        XCTAssertEqual(Board.edges(windows), [CanvasEdge(parent: "m", child: "a")])
    }

    func testFromAScheduleNoteToEachWindowItStarted() {
        let windows = [
            window("ended", "p", 0, 10, state: .exited, parent: "note:daily:p", exited: true),
            window("live", "p", 0, 37, parent: "ended"), window("other", "p", 90, 10, parent: "note:gone:p"),
        ]
        XCTAssertEqual(
            Board.edges(windows, notes: [note("daily", "p", 0, 0)]),
            [CanvasEdge(parent: "note:daily:p", child: "ended"), CanvasEdge(parent: "ended", child: "live")])
        XCTAssertEqual(Board(windows: windows, frames: [], notes: [note("daily", "p", 0, 0)]).cells("note:daily:p"), CanvasRect(x: 0, y: 0, w: 80, h: 6))
    }

    func testCurvesFromTheParentsBottomMiddleToTheChildsTopMiddle() {
        let route = EdgeRoute(
            parent: CanvasRect(x: 0, y: 0, w: 80, h: 24).points, child: CanvasRect(x: 100, y: 40, w: 80, h: 24).points)
        XCTAssertEqual(route.from, CanvasPoint(x: 320, y: 384))
        XCTAssertEqual(route.control1, CanvasPoint(x: 320, y: 512))
        XCTAssertEqual(route.control2, CanvasPoint(x: 1120, y: 512))
        XCTAssertEqual(route.to, CanvasPoint(x: 1120, y: 640))
    }

    func testAChildBesideItsParentIsJoinedSideToSideTowardIt() {
        let parent = CanvasRect(x: 0, y: 3, w: 80, h: 24).points
        let right = EdgeRoute(parent: parent, child: CanvasRect(x: 92, y: 3, w: 80, h: 24).points)
        XCTAssertEqual(right.from, CanvasPoint(x: 640, y: 240))
        XCTAssertEqual(right.control1, CanvasPoint(x: 688, y: 240))
        XCTAssertEqual(right.control2, CanvasPoint(x: 688, y: 240))
        XCTAssertEqual(right.to, CanvasPoint(x: 736, y: 240))
        let left = EdgeRoute(parent: parent, child: CanvasRect(x: -200, y: 10, w: 80, h: 24).points)
        XCTAssertEqual(left.from, CanvasPoint(x: 0, y: 240))
        XCTAssertEqual(left.to, CanvasPoint(x: -960, y: 352))
    }
}

final class CanvasUndoTests: XCTestCase {
    func testRecordsWhatMovedUndoesAndRedoesItAndSkipsWindowsThatLeft() throws {
        let before = [WireCanvasMove(key: "a", x: 0, y: 0), WireCanvasMove(key: "b", x: 90, y: 0)]
        let moved = try XCTUnwrap(CanvasChange.between(before, [window("a", "p", 0, 0).move, window("b", "p", 90, 30).move]))
        XCTAssertEqual(moved, CanvasChange(before: [WireCanvasMove(key: "b", x: 90, y: 0)], after: [WireCanvasMove(key: "b", x: 90, y: 30)]))
        XCTAssertNil(CanvasChange.between(before, [window("a", "p", 0, 0).move]))
        var history = CanvasHistory()
        XCTAssertFalse(history.canUndo)
        history.record(moved)
        XCTAssertEqual(history.undo(live: ["a", "b"]), [WireCanvasMove(key: "b", x: 90, y: 0)])
        XCTAssertNil(history.undo(live: []))
        XCTAssertTrue(history.canRedo)
        XCTAssertEqual(history.redo(live: ["a", "b"]), [WireCanvasMove(key: "b", x: 90, y: 30)])
        XCTAssertNil(history.redo(live: []))
        XCTAssertEqual(history.undo(live: ["a"]), [])
        // A new change drops what was undone.
        history.record(moved)
        XCTAssertFalse(history.canRedo)
    }

    func testADragMovesEachWindowByTheSameCells() {
        let change = CanvasChange.moving([window("a", "p", 2, 3).move, note("daily", "p", 86, 3).move], by: CanvasCell(x: -1, y: 4))
        XCTAssertEqual(change.after, [WireCanvasMove(key: "a", x: 1, y: 7), WireCanvasMove(key: "note:daily:p", x: 85, y: 7)])
        XCTAssertEqual(change.before, [WireCanvasMove(key: "a", x: 2, y: 3), WireCanvasMove(key: "note:daily:p", x: 86, y: 3)])
    }

    func testKeepsTheLatestHundredChanges() {
        var history = CanvasHistory()
        for i in 0..<120 {
            history.record(CanvasChange(before: [WireCanvasMove(key: "a", x: Int32(i), y: 0)], after: []))
        }
        XCTAssertEqual(history.done.count, 100)
        XCTAssertEqual(history.done.first?.before.first?.x, 20)
    }
}

final class CanvasLayoutTests: XCTestCase {
    func testAChatWindowIsAsTallAsItsTitleBarAndItsWholeChatInWholeRows() {
        // 30 points of title bar, then the chat at 640 / 360 of its laid-out height.
        XCTAssertEqual(CanvasLayout.rows(content: 0), 8)
        XCTAssertEqual(CanvasLayout.rows(content: 100), 13)  // 30 + 177.8 = 207.8 points: 12.99 rows
        XCTAssertEqual(CanvasLayout.rows(content: 279), 33)  // 30 + 496 = 526 points: 32.9 rows
        XCTAssertEqual(CanvasLayout.rows(content: 281.25), 34)  // 30 + 500 = 530 points: 33.1 rows, up
        XCTAssertEqual(CanvasLayout.rows(content: 270), 32)  // exactly 30 + 480 = 510 points: 31.9
        XCTAssertEqual(CanvasLayout.rows(content: -5), 8)
        XCTAssertEqual(CanvasLayout.rows(content: 1e7), 400)
    }

    func testSizesListOnlyHeightsOtherThanATerminalsKeptInBounds() {
        XCTAssertEqual(
            WireCanvasSize.list(["b": 40, "a": 24, "c": 3, "d": 900]),
            [WireCanvasSize(key: "b", h: 40), WireCanvasSize(key: "c", h: 8), WireCanvasSize(key: "d", h: 400)])
        XCTAssertEqual(WireCanvasSize(key: "k", h: 33).json, ["key": "k", "h": 33])
    }

    func testChatPicturesAreDrawnAtTwoZoomsAndNeverEnlarged() throws {
        for zoom in [0.09, 0.2, 0.4, 0.41, 0.71, 1.0, 1.1] {
            XCTAssertGreaterThanOrEqual(try XCTUnwrap(CanvasLayout.pictureZoom(zoom)), zoom, "\(zoom)")
        }
        // A pinch within either range reuses its picture.
        XCTAssertEqual(CanvasLayout.pictureZoom(0.1), CanvasLayout.pictureZoom(0.4))
        XCTAssertEqual(CanvasLayout.pictureZoom(0.5), CanvasLayout.pictureZoom(1.1))
        XCTAssertNotEqual(CanvasLayout.pictureZoom(0.4), CanvasLayout.pictureZoom(0.5))
        XCTAssertNil(CanvasLayout.pictureZoom(1.5))
        XCTAssertNil(CanvasLayout.pictureZoom(0))
    }

    func testOnlyWindowsNearTheViewAndBigEnoughAreDrawnToBeRead() {
        let near = window("a", "p", 0, 0)
        let far = window("b", "p", 1000, 0)
        let region = CanvasRect(x: -100, y: -100, w: 1000, h: 800)
        XCTAssertTrue(CanvasLayout.detailed(near, zoom: 0.5, region: region))
        XCTAssertFalse(CanvasLayout.detailed(far, zoom: 0.5, region: region))
        // 640 points wide: below 72 on screen, bars.
        XCTAssertFalse(CanvasLayout.detailed(near, zoom: 0.1, region: region))
        XCTAssertTrue(CanvasLayout.detailed(near, zoom: 0.12, region: nil))
    }

    func testTheDetailRegionMovesOnlyNearItsEdgeOrWhenFarTooBig() {
        let view = CanvasRect(x: 0, y: 0, w: 400, h: 800)
        let region = try! XCTUnwrap(CanvasLayout.detailRegion(current: nil, visible: view))
        XCTAssertEqual(region, CanvasRect(x: -200, y: -400, w: 800, h: 1600))
        // A small pan stays inside: nothing redraws.
        XCTAssertNil(CanvasLayout.detailRegion(current: region, visible: CanvasRect(x: 150, y: 300, w: 400, h: 800)))
        // Past its edge, it moves with the view.
        XCTAssertEqual(
            CanvasLayout.detailRegion(current: region, visible: CanvasRect(x: 450, y: 0, w: 400, h: 800)),
            CanvasRect(x: 250, y: -400, w: 800, h: 1600))
        // Zoomed far in, a region many times the view shrinks to it.
        XCTAssertNotNil(CanvasLayout.detailRegion(current: region, visible: CanvasRect(x: 0, y: 0, w: 80, h: 160)))
        XCTAssertTrue(region.contains(view))
        XCTAssertFalse(view.contains(region))
    }

    func testTitleBarsStayGrabbableWithoutFillingSmallWindows() {
        XCTAssertEqual(CanvasLayout.bar(windowHeight: 384, zoom: 1), 30)
        XCTAssertEqual(CanvasLayout.bar(windowHeight: 384 * 0.2, zoom: 0.2), 20)
        XCTAssertEqual(CanvasLayout.bar(windowHeight: 384 * 0.08, zoom: 0.08), 384 * 0.08 * 0.45, accuracy: 1e-9)
        XCTAssertEqual(CanvasLayout.labelScale(zoom: 0.1), 0.65)
        XCTAssertEqual(CanvasLayout.labelScale(zoom: 1.5), 1.5)
    }

    func testAHeaderSitsOverItsFirstWindows() {
        let frame = WireCanvasFrame(project: "p", state: .ready, color: 0, parent: nil, x: 8, y: 17, w: 168, h: 28, person: nil, shared_by: nil)
        XCTAssertEqual(CanvasLayout.labelAnchor(frame), CanvasPoint(x: 80, y: 320))
    }

    func testTouchesFindHeadersThenTheTopWindowsPartsThenTheBoard() {
        let canvas = board([window("a", "p", 2, 3), window("b", "p", 50, 3)])
        let camera = CanvasCamera(x: 0, y: 0, zoom: 1)
        let labels = [(project: "p", rect: CanvasRect(x: 16, y: 10, w: 100, h: 30))]
        // b overlaps a from x=400 and is drawn above it.
        XCTAssertEqual(CanvasLayout.hit(CanvasPoint(x: 20, y: 20), canvas: canvas, camera: camera, labels: labels), .label("p"))
        XCTAssertEqual(CanvasLayout.hit(CanvasPoint(x: 200, y: 60), canvas: canvas, camera: camera, labels: labels), .bar("a"))
        XCTAssertEqual(CanvasLayout.hit(CanvasPoint(x: 200, y: 200), canvas: canvas, camera: camera, labels: labels), .body("a"))
        XCTAssertEqual(CanvasLayout.hit(CanvasPoint(x: 450, y: 60), canvas: canvas, camera: camera, labels: labels), .bar("b"))
        XCTAssertEqual(CanvasLayout.hit(CanvasPoint(x: 1035, y: 60), canvas: canvas, camera: camera, labels: labels), .menu("b"))
        XCTAssertEqual(CanvasLayout.hit(CanvasPoint(x: 2000, y: 60), canvas: canvas, camera: camera, labels: labels), .board)
        // Zoomed out, the title bar keeps its least height.
        let far = CanvasCamera(x: 0, y: 0, zoom: 0.2)
        XCTAssertEqual(CanvasLayout.hit(CanvasPoint(x: 10, y: 9.6 + 18), canvas: canvas, camera: far, labels: []), .bar("a"))
        XCTAssertEqual(CanvasLayout.hit(CanvasPoint(x: 10, y: 9.6 + 22), canvas: canvas, camera: far, labels: []), .body("a"))
    }

    func testANoteIsFoundWhereNoWindowIsAndIsNoWindowToPress() {
        var canvas = board([window("a", "p", 2, 12)])
        canvas.notes = [note("daily", "p", 2, 3)]
        let camera = CanvasCamera(x: 0, y: 0, zoom: 1)
        let point = CanvasPoint(x: 100, y: 80)
        XCTAssertEqual(CanvasLayout.hit(point, canvas: canvas, camera: camera, labels: []), .note("note:daily:p"))
        XCTAssertNil(CanvasLayout.window(at: point, canvas: canvas, camera: camera, labels: []))
        XCTAssertEqual(CanvasLayout.hit(CanvasPoint(x: 100, y: 200), canvas: canvas, camera: camera, labels: []), .bar("a"))
        XCTAssertEqual(CanvasLayout.hit(CanvasPoint(x: 100, y: 40), canvas: canvas, camera: camera, labels: []), .board)
    }
}
