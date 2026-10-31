import XCTest

@testable import MuxscopeKit

func window(
    _ key: String, _ project: String, _ x: Int32, _ y: Int32, state: WireTopicState = .idle, topic: String? = "",
    parent: String? = nil, terminal: Bool = true
) -> WireCanvasWindow {
    WireCanvasWindow(
        key: key, title: key, provider: "claude", project: project, state: state, detail: "", updated_ms: 0,
        topic: topic == "" ? "t-\(key)" : topic, conversation_key: key, parent: parent, x: x, y: y, w: 80, h: 24,
        terminal: terminal, peek: nil)
}

func board(_ windows: [WireCanvasWindow]) -> Canvas {
    var projects: [String] = []
    for window in windows where !projects.contains(window.project) { projects.append(window.project) }
    return Canvas(
        asOfMs: 1, windows: windows,
        frames: projects.compactMap { project in Canvas.frame(around: project, windows.filter { $0.project == project }) })
}

final class CanvasFrameTests: XCTestCase {
    func testAFrameIsItsWindowsBoundsWithRoomForItsHeader() {
        let frame = Canvas.frame(around: "muxscope", [window("a", "muxscope", 10, 20), window("b", "muxscope", 94, 20)])
        XCTAssertEqual(frame, WireCanvasFrame(project: "muxscope", state: .ready, x: 8, y: 17, w: 168, h: 28))
        XCTAssertNil(Canvas.frame(around: "none", []))
    }

    func testTakesItsMostUrgentWindowsState() {
        XCTAssertEqual(Canvas.frameState([.idle, .running, .question]), .attention)
        XCTAssertEqual(Canvas.frameState([.idle, .approval]), .attention)
        XCTAssertEqual(Canvas.frameState([.idle, .starting]), .running)
        XCTAssertEqual(Canvas.frameState([.idle, .unknown]), .ready)
        XCTAssertEqual(Canvas.frameState([.unknown, .exited]), .unknown)
        XCTAssertEqual(Canvas.frameState([]), .unknown)
    }

    func testMovingAWindowGrowsItsFrameAndLeavesOtherProjectsAlone() {
        let canvas = board([window("a", "muxscope", 2, 3), window("b", "muxscope", 86, 3), window("c", "shop", 200, 3)])
        let moved = canvas.moving(["b": CanvasCell(x: 86, y: 40)])
        XCTAssertEqual(moved.windows.first { $0.key == "b" }.map { [$0.x, $0.y] }, [86, 40])
        XCTAssertEqual(
            moved.frames.first { $0.project == "muxscope" },
            WireCanvasFrame(project: "muxscope", state: .ready, x: 0, y: 0, w: 168, h: 65))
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
                "updated_ms": 1, "conversation_key": "k1", "x": 0, "y": 3, "w": 80, "h": 24, "terminal": false,
                "peek": [["owner": true, "response": false, "text": "hi", "ts_ms": 1]],
            ]],
            "frames": [["project": "p", "state": "attention", "x": -2, "y": 0, "w": 84, "h": 28]],
        ]
        let canvas = try XCTUnwrap(Canvas.parse(value))
        XCTAssertEqual(canvas.asOfMs, 5)
        XCTAssertEqual(canvas.windows.map(\.key), ["k1"])
        XCTAssertNil(canvas.windows[0].topic)
        XCTAssertNil(canvas.windows[0].parent)
        XCTAssertEqual(canvas.windows[0].peek?.first?.text, "hi")
        XCTAssertEqual(canvas.frames[0].state, .attention)
        XCTAssertEqual(canvas.frames[0].x, -2)
        XCTAssertNil(Canvas.parse(["windows": []]))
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
        XCTAssertEqual(Canvas.cellDelta(dx: 8 * 5 * 0.5, dy: 16 * -2 * 0.5, zoom: 0.5), CanvasCell(x: 5, y: -2))
        XCTAssertEqual(Canvas.cellDelta(dx: 2, dy: 2, zoom: 1), CanvasCell(x: 0, y: 0))
    }

    func testDotsNeverCrowdCloserThan14Points() {
        XCTAssertEqual(CanvasCamera.dotSpacing(1), 24)
        XCTAssertGreaterThanOrEqual(CanvasCamera.dotSpacing(0.1), 14)
        XCTAssertLessThan(CanvasCamera.dotSpacing(0.1), 28)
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
        XCTAssertEqual(Canvas.pollOrder(windows, camera: camera, viewport: viewport), ["t-middle", "t-picked", "t-corner"])
        XCTAssertEqual(
            Canvas.pollOrder(windows, camera: camera, viewport: viewport, selected: "corner"),
            ["t-corner", "t-middle", "t-picked"])
    }

    func testAtMostTheLimit() {
        let many = (0..<40).map { window("w\($0)", "p", Int32($0 % 8) * 20, Int32($0 / 8) * 10) }
        XCTAssertEqual(Canvas.pollOrder(many, camera: CanvasCamera(x: 0, y: 0, zoom: 0.5), viewport: viewport).count, 24)
    }
}

final class CanvasEdgeTests: XCTestCase {
    func testFromEachParentOnTheBoardToItsChildren() {
        let windows = [
            window("m", "dot", 0, 0), window("a", "p", 0, 40, parent: "m"), window("b", "q", 90, 40, parent: "gone"),
            window("c", "q", 0, 80, parent: "c"),
        ]
        XCTAssertEqual(Canvas.edges(windows), [CanvasEdge(parent: "m", child: "a")])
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
        let moved = try XCTUnwrap(CanvasChange.between(before, [window("a", "p", 0, 0), window("b", "p", 90, 30)]))
        XCTAssertEqual(moved, CanvasChange(before: [WireCanvasMove(key: "b", x: 90, y: 0)], after: [WireCanvasMove(key: "b", x: 90, y: 30)]))
        XCTAssertNil(CanvasChange.between(before, [window("a", "p", 0, 0)]))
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
        let change = CanvasChange.moving([window("a", "p", 2, 3), window("b", "p", 86, 3)], by: CanvasCell(x: -1, y: 4))
        XCTAssertEqual(change.after, [WireCanvasMove(key: "a", x: 1, y: 7), WireCanvasMove(key: "b", x: 85, y: 7)])
        XCTAssertEqual(change.before, [WireCanvasMove(key: "a", x: 2, y: 3), WireCanvasMove(key: "b", x: 86, y: 3)])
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
    func testTitleBarsStayGrabbableWithoutFillingSmallWindows() {
        XCTAssertEqual(CanvasLayout.bar(windowHeight: 384, zoom: 1), 30)
        XCTAssertEqual(CanvasLayout.bar(windowHeight: 384 * 0.2, zoom: 0.2), 20)
        XCTAssertEqual(CanvasLayout.bar(windowHeight: 384 * 0.08, zoom: 0.08), 384 * 0.08 * 0.45, accuracy: 1e-9)
        XCTAssertEqual(CanvasLayout.labelScale(zoom: 0.1), 0.8)
        XCTAssertEqual(CanvasLayout.labelScale(zoom: 1.5), 1.5)
    }

    func testAHeaderSitsOverItsFirstWindows() {
        let frame = WireCanvasFrame(project: "p", state: .ready, x: 8, y: 17, w: 168, h: 28)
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
}
