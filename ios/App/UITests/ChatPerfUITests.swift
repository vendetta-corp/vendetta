import XCTest

/// Chats under load, for measuring with Instruments: twenty agents, each chat 2,000
/// messages long (`MockPerf`). Each test drives one flow and prints the chat's frame
/// probe (`PerfProbe.frames`): frames away from the end, blank frames, and the chat's
/// own repairs. They run only with `VENDETTA_PERF=1` in the runner's environment:
/// they take minutes and judge nothing but what they print.
final class ChatPerfUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUpWithError() throws {
        continueAfterFailure = true
        try XCTSkipUnless(ProcessInfo.processInfo.environment["VENDETTA_PERF"] == "1", "VENDETTA_PERF=1 runs the chat measurements")
    }

    /// The paired mock with twenty agents of 2,000 messages, `streams` of them streaming.
    func launch(streams: Int = 0, held: Int = 20, resume: Bool = false) {
        let env = ProcessInfo.processInfo.environment
        app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"]
        app.launchEnvironment["MUX_PERF_AGENTS"] = env["VENDETTA_PERF_AGENTS"] ?? "20"
        app.launchEnvironment["MUX_PERF_MESSAGES"] = env["VENDETTA_PERF_MESSAGES"] ?? "2000"
        app.launchEnvironment["MUX_PERF_HELD"] = env["VENDETTA_PERF_HELD"] ?? String(held)
        app.launchEnvironment["MUX_PERF_STREAMS"] = env["VENDETTA_PERF_STREAMS"] ?? String(streams)
        app.launchEnvironment["MUX_FRAME_PROBE"] = env["VENDETTA_PERF_FRAMES"] ?? "1"
        app.launchEnvironment["MUX_SWIPE_PROBE"] = "1"
        for name in ["MUX_PERF_STREAM_MS", "MUX_LONG_CHAT", "MUX_LONG_ITEMS", "MUX_CHATS"] { app.launchEnvironment[name] = env[name] }
        if env["VENDETTA_PERF_WORKING"] == "1" { app.launchArguments += ["-toggledSections", "review"] }
        if resume || env["VENDETTA_PERF_RESUME"] == "1" { app.launchEnvironment["MUX_RESUME"] = "1" }
        app.launch()
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 30))
    }

    func open(_ topic: String) {
        let row = app.buttons[topic]
        let list = app.collectionViews.firstMatch
        for _ in 0..<30 where !(row.exists && row.isHittable) { list.swipeUp(velocity: .fast) }
        row.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0)).withOffset(CGVector(dx: 0, dy: 16)).tap()
        XCTAssertTrue(app.buttons["chat-title"].waitForExistence(timeout: 10), "\(topic) opens")
    }

    func back() {
        let button = app.navigationBars.buttons.firstMatch
        if button.exists && button.isHittable { button.tap() }
        XCTAssertTrue(app.tabBars.buttons["More"].waitForExistence(timeout: 10), "back on the home list")
    }

    /// The probe's line, printed and attached under `step`.
    @discardableResult func probe(_ step: String) -> String {
        let probe = app.staticTexts["chat-frames"]
        guard probe.waitForExistence(timeout: 5) else {
            print("PERF \(step): no probe")
            return ""
        }
        let label = probe.label.components(separatedBy: " | ").first ?? probe.label
        print("PERF \(name) \(step): \(label)")
        return label
    }

    func mark(_ step: String) { print("PERF \(name) mark \(step) at \(Date().timeIntervalSince1970)") }

    /// Fast flicks through the chat, by the app's coordinates: an element's swipe
    /// first snapshots the app's whole accessibility tree, which costs a long chat's
    /// main thread more than the scrolling measured.
    func swipes(_ count: Int, up: Bool) {
        let high = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3))
        let low = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.75))
        for _ in 0..<count {
            let (from, to) = up ? (high, low) : (low, high)
            from.press(forDuration: 0.01, thenDragTo: to, withVelocity: .fast, thenHoldForDuration: 0)
        }
    }

    /// Opening a chat of the twenty, another, and the first again.
    func testPerfOpen() {
        launch()
        mark("open")
        open("topic-t-perf-0")
        Thread.sleep(forTimeInterval: 4)
        probe("opened")
        back()
        open("topic-t-perf-1")
        Thread.sleep(forTimeInterval: 4)
        probe("other opened")
        back()
        open("topic-t-perf-0")
        Thread.sleep(forTimeInterval: 4)
        probe("reopened")
        mark("done")
    }

    /// Fast swipes up through older pages as they load, then down to the end.
    func testPerfScroll() {
        launch()
        open("topic-t-perf-0")
        Thread.sleep(forTimeInterval: 3)
        mark("up")
        swipes(40, up: true)
        probe("up")
        mark("down")
        swipes(40, up: false)
        probe("down")
        if app.buttons["jump-to-latest"].exists { app.buttons["jump-to-latest"].tap() }
        Thread.sleep(forTimeInterval: 3)
        probe("end")
        mark("done")
    }

    /// Five agents streaming, the open chat among them: at its end, then scrolled up.
    func testPerfStream() {
        launch(streams: 5)
        open("topic-t-perf-0")
        mark("following")
        Thread.sleep(forTimeInterval: 12)
        probe("following")
        mark("scrolled up")
        swipes(6, up: true)
        Thread.sleep(forTimeInterval: 12)
        probe("scrolled up")
        mark("done")
    }

    /// Five agents streaming; away from the app over 5 s, which reconnects, scrolled up
    /// and at the end, missing messages each time (`MUX_PERF_MISSED`).
    func testPerfBackground() {
        launch(streams: 5)
        open("topic-t-perf-0")
        Thread.sleep(forTimeInterval: 4)
        swipes(6, up: true)
        Thread.sleep(forTimeInterval: 2)
        probe("scrolled up")
        mark("away scrolled up")
        XCUIDevice.shared.press(.home)
        Thread.sleep(forTimeInterval: 7)
        app.activate()
        mark("back scrolled up")
        Thread.sleep(forTimeInterval: 6)
        probe("back scrolled up")
        if app.buttons["jump-to-latest"].exists { app.buttons["jump-to-latest"].tap() }
        Thread.sleep(forTimeInterval: 3)
        probe("at end")
        mark("away at end")
        XCUIDevice.shared.press(.home)
        Thread.sleep(forTimeInterval: 7)
        app.activate()
        mark("back at end")
        Thread.sleep(forTimeInterval: 6)
        probe("back at end")
        mark("done")
    }

    /// Back from a chat by the finger, slowly, and once let go too early: eight swipes, read from the app's
    /// `swipe-probe.log`. `VENDETTA_PERF_STREAMS` agents work meanwhile. The chat is `VENDETTA_PERF_CHAT`, or with
    /// `VENDETTA_PERF_WORKING=1` the first of those at work, their section brought up by folding the one above it.
    func testPerfSwipe() {
        launch()
        // Its place on the screen, once: asking for its row again reads the whole screen from the app.
        let env = ProcessInfo.processInfo.environment
        let row = env["VENDETTA_PERF_WORKING"] == "1"
            ? app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'topic-t-perf-'")).firstMatch
            : app.buttons["topic-\(env["VENDETTA_PERF_CHAT"] ?? "t-perf-50")"]
        XCTAssertTrue(row.waitForExistence(timeout: 5), "in sight as the list opens")
        let frame = row.frame
        let place = app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: frame.midX, dy: frame.minY + 16))
        for round in 0..<8 {
            place.tap()
            // What arrives while the chat covers the list.
            Thread.sleep(forTimeInterval: 1.5)
            let edge = app.coordinate(withNormalizedOffset: CGVector(dx: 0.005, dy: 0.5))
            let to = round == 7 ? 0.2 : 0.85
            edge.press(
                forDuration: 0.01, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: to, dy: 0.5)),
                withVelocity: 500, thenHoldForDuration: round == 7 ? 0.3 : 0)
            Thread.sleep(forTimeInterval: 1)
        }
    }
}
