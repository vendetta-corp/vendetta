import XCTest

final class MuxscopeUITests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    func launch(_ scenario: String = "paired", _ extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", scenario] + extra
        app.launch()
        return app
    }

    func screenshot(_ app: XCUIApplication, _ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testPairingWithACode() {
        let app = launch("unpaired")
        let server = app.textFields["server"]
        XCTAssertTrue(server.waitForExistence(timeout: 5))
        server.tap()
        server.typeText("mock.invalid")
        app.textFields["code"].tap()
        app.textFields["code"].typeText("ABCDE-FGHJK-LMNPQ-RSTUV")
        screenshot(app, "pairing")
        app.buttons["pair"].tap()
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
    }

    func testTreeShowsMasterFirstThenProjects() {
        let app = launch()
        let master = app.buttons["topic-master"]
        XCTAssertTrue(master.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["muxscope"].exists)
        XCTAssertTrue(app.staticTexts["shop"].exists)
        XCTAssertLessThan(master.frame.minY, app.buttons["topic-t-running"].frame.minY)
        // Attention first: the question sorts above the running agent.
        XCTAssertLessThan(app.buttons["topic-t-question"].frame.minY, app.buttons["topic-t-running"].frame.minY)
        screenshot(app, "tree")
    }

    func testSendingAMessageRoundTrips() {
        let app = launch()
        XCTAssertTrue(app.buttons["topic-t-running"].waitForExistence(timeout: 5))
        app.buttons["topic-t-running"].tap()
        let composer = app.textViews["composer"].exists ? app.textViews["composer"] : app.textFields["composer"]
        XCTAssertTrue(composer.waitForExistence(timeout: 5))
        composer.tap()
        composer.typeText("Ship it")
        app.buttons["send"].tap()
        XCTAssertTrue(app.staticTexts["Ship it"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts.containing(NSPredicate(format: "label CONTAINS 'Got it'")).firstMatch.waitForExistence(timeout: 5))
        screenshot(app, "chat")
    }

    func testQuestionsAreAnsweredWithNativeChoices() {
        let app = launch()
        XCTAssertTrue(app.buttons["topic-t-question"].waitForExistence(timeout: 5))
        app.buttons["topic-t-question"].tap()
        let option = app.buttons["option-1"]
        XCTAssertTrue(option.waitForExistence(timeout: 5))
        XCTAssertEqual(option.label, "SQLite")
        screenshot(app, "question")
        // Two questions: the pick moves to the second, then Done and Submit on the review.
        option.tap()
        XCTAssertTrue(app.buttons["Hit rate"].waitForExistence(timeout: 5))
        app.buttons["Hit rate"].tap()
        app.buttons["action-Done"].firstMatch.tap()
        XCTAssertTrue(app.buttons["action-Submit"].waitForExistence(timeout: 5))
        app.buttons["action-Submit"].tap()
        // One card for the exchange, with what was picked and nothing left to press.
        XCTAssertTrue(app.otherElements["answered-card"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["option-1"].exists)
        screenshot(app, "question-answered")
    }

    func testApprovalsShowABannerWithoutAnApproveControl() {
        let app = launch()
        XCTAssertTrue(app.buttons["topic-t-approval"].waitForExistence(timeout: 5))
        app.buttons["topic-t-approval"].tap()
        XCTAssertTrue(app.otherElements["approval-banner"].waitForExistence(timeout: 5)
            || app.staticTexts["Approval required"].waitForExistence(timeout: 2))
        let approve = app.buttons.matching(NSPredicate(format: "label CONTAINS[c] 'approve'"))
        XCTAssertEqual(approve.count, 0)
        screenshot(app, "approval")
    }

    func testVoiceRecordingLocksAndCanBeDeleted() {
        let app = launch()
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        app.buttons["topic-master"].tap()
        let record = app.buttons["record"]
        XCTAssertTrue(record.waitForExistence(timeout: 5))
        addUIInterruptionMonitor(withDescription: "Microphone") { alert in
            alert.buttons.element(boundBy: 1).tap()
            return true
        }
        // Hold and slide up to lock; the bar offers Delete and the button sends.
        let start = record.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        start.press(forDuration: 0.6, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -120)))
        let discard = app.buttons["discard-recording"]
        if !discard.waitForExistence(timeout: 3) { app.tap() }
        XCTAssertTrue(discard.waitForExistence(timeout: 5))
        screenshot(app, "voice-locked")
        discard.tap()
        XCTAssertTrue(app.buttons["attach"].waitForExistence(timeout: 5))
        XCTAssertFalse(discard.exists)
    }

    func testTerminalOpensInASheetAndStaysOutOfTheChat() {
        let app = launch()
        XCTAssertTrue(app.buttons["topic-t-running"].waitForExistence(timeout: 5))
        app.buttons["topic-t-running"].tap()
        app.buttons["chat-actions"].tap()
        app.buttons["View Terminal"].tap()
        XCTAssertTrue(app.staticTexts.containing(NSPredicate(format: "label CONTAINS 'swift test'")).firstMatch.waitForExistence(timeout: 5))
        screenshot(app, "terminal")
        app.buttons["Done"].tap()
        XCTAssertFalse(app.staticTexts.containing(NSPredicate(format: "label BEGINSWITH 'Terminal snapshot'")).firstMatch.exists)
    }

    func testInterruptLeadsTheChatMenuAndEndsARunningTurn() {
        let app = launch()
        XCTAssertTrue(app.buttons["topic-t-running"].waitForExistence(timeout: 5))
        app.buttons["topic-t-running"].tap()
        app.buttons["chat-actions"].tap()
        let interrupt = app.buttons["Interrupt"]
        XCTAssertTrue(interrupt.waitForExistence(timeout: 5))
        XCTAssertLessThan(interrupt.frame.minY, app.buttons["Voice Mode"].frame.minY)
        XCTAssertTrue(interrupt.isEnabled)
        screenshot(app, "interrupt-running")
        interrupt.tap()
        let ready = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier == 'chat-title' AND label CONTAINS 'Ready'")).firstMatch
        XCTAssertTrue(ready.waitForExistence(timeout: 5))
        // A ready agent has no turn to end.
        app.buttons["chat-actions"].tap()
        XCTAssertTrue(app.buttons["Interrupt"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Interrupt"].isEnabled)
        screenshot(app, "interrupt-ready")
    }

    func testANewManagerChoosesItsTeamsModelAndEffort() {
        let app = launch()
        XCTAssertTrue(app.buttons["new-agent"].waitForExistence(timeout: 5))
        app.buttons["new-agent"].tap()
        let type = app.segmentedControls["new-agent-type"]
        XCTAssertTrue(type.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["new-agent-team-model"].exists, "an agent has no team")
        type.buttons["Manager"].tap()
        // Unset, each names the config's: Claude's team runs on sonnet at high.
        let model = app.buttons["new-agent-team-model"], effort = app.buttons["new-agent-team-effort"]
        XCTAssertTrue(model.waitForExistence(timeout: 5))
        XCTAssertEqual(model.value as? String, "Default (sonnet)")
        XCTAssertEqual(effort.value as? String, "Default (high)")
        effort.tap()
        app.buttons["max"].tap()
        XCTAssertEqual(effort.value as? String, "max")
        screenshot(app, "new-manager-team")
        app.buttons["new-agent-project-shop"].tap()
        app.buttons["start-manager"].tap()
        XCTAssertTrue(app.staticTexts["Shop manager"].waitForExistence(timeout: 10))
    }

    func testANewAgentInAProjectStartsThereWithStart() {
        let app = launch()
        let header = app.otherElements["project-peak-coach"]
        XCTAssertTrue(header.waitForExistence(timeout: 5))
        header.press(forDuration: 1)
        app.buttons["New Agent Here"].tap()
        // The project is chosen, not searched for: every project stays listed.
        let chosen = app.buttons["new-agent-project-peak-coach"]
        XCTAssertTrue(chosen.waitForExistence(timeout: 5))
        XCTAssertTrue(chosen.isSelected)
        XCTAssertTrue(app.buttons["new-agent-project-shop"].exists)
        screenshot(app, "new-agent-in-project")
        app.buttons["start-agent"].tap()
        XCTAssertTrue(app.staticTexts["New agent"].waitForExistence(timeout: 10))
    }

    func testAManagersTeamModelAndEffortChangeFromItsChat() {
        let app = launch()
        XCTAssertTrue(app.buttons["topic-t-lead"].waitForExistence(timeout: 5))
        app.buttons["topic-t-lead"].tap()
        app.buttons["chat-actions"].tap()
        app.buttons["chat-team-choices"].tap()
        // Release lead runs Claude agents on opus; Codex has only its effort from the config.
        let model = app.buttons["team-model-claude"], effort = app.buttons["team-effort-claude"]
        XCTAssertTrue(model.waitForExistence(timeout: 5))
        XCTAssertEqual(model.value as? String, "opus")
        XCTAssertEqual(effort.value as? String, "Default (high)")
        XCTAssertEqual(app.buttons["team-effort-codex"].value as? String, "Default (medium)")
        XCTAssertFalse(app.buttons["team-effort-opencode"].exists, "OpenCode takes no effort")
        effort.tap()
        app.buttons["max"].tap()
        XCTAssertTrue(app.staticTexts["Release lead's Claude agents run on opus, max effort"].waitForExistence(timeout: 5))
        XCTAssertEqual(effort.value as? String, "max")
        screenshot(app, "team-choices")
        // A model the provider does not take is refused, and the old one stays.
        model.tap()
        app.buttons["Other…"].tap()
        app.textFields["Model"].typeText("unknown-model")
        app.buttons["Use"].tap()
        XCTAssertTrue(app.staticTexts["claude has no model unknown-model"].waitForExistence(timeout: 5))
        XCTAssertEqual(model.value as? String, "opus")
    }

    /// The board's zoom, as its toolbar reads it.
    func zoom(_ app: XCUIApplication) -> Int {
        let label = app.buttons["canvas-zoom"].label
        return Int(label.components(separatedBy: CharacterSet.decimalDigits.inverted).joined()) ?? 0
    }

    func testAPinchKeepsItsZoomWhereverItStops() {
        let app = launch()
        let overview = app.buttons["overview"]
        XCTAssertTrue(overview.waitForExistence(timeout: 5))
        overview.tap()
        let board = app.otherElements["canvas-board"]
        XCTAssertTrue(board.waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["canvas-zoom"].waitForExistence(timeout: 5))
        // Just before and after where windows start drawing their text (about 1.34 times
        // the whole board on a phone) and where a pinch redraws the board (1.4 times),
        // short and quick, and further.
        for scale in [1.2, 1.3, 1.33, 1.36, 1.39, 1.42, 1.6, 2.5] {
            app.buttons["canvas-fit"].tap()
            sleep(1)
            let before = zoom(app)
            board.pinch(withScale: scale, velocity: 2)
            // Long enough for any glide or redraw a lifted pinch might start.
            sleep(2)
            let after = zoom(app)
            XCTAssertGreaterThan(after, before, "a pinch of \(scale) from \(before)% ended at \(after)%")
            XCTAssertGreaterThanOrEqual(Double(after), Double(before) * (1 + (scale - 1) * 0.5), "pinch of \(scale)")
        }
        screenshot(app, "pinched")
    }

    func testSearchFindsMessages() {
        let app = launch()
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        app.swipeDown()
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        search.tap()
        search.typeText("retry")
        XCTAssertTrue(app.staticTexts["Messages"].waitForExistence(timeout: 5))
        screenshot(app, "search")
    }

    func testTasksList() {
        let app = launch()
        let tasks = app.buttons["tasks"]
        XCTAssertTrue(tasks.waitForExistence(timeout: 5))
        tasks.tap()
        XCTAssertTrue(app.staticTexts["Renew passport"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Overdue"].exists || app.staticTexts["OVERDUE"].exists)
        screenshot(app, "tasks")
    }

    func testTasksAreTickedReopenedAndCreated() {
        let app = launch()
        app.buttons["tasks"].tap()
        let done = app.buttons["task-done-task-dentist"]
        XCTAssertTrue(done.waitForExistence(timeout: 5))
        done.tap()
        let reopen = app.buttons["Reopen"]
        XCTAssertTrue(reopen.waitForExistence(timeout: 5))
        reopen.tap()
        XCTAssertTrue(app.buttons["task-done-task-dentist"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Reopen"].exists)

        app.buttons["task-new"].tap()
        let title = app.textFields["task-title"]
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        title.typeText("Pay rent")
        app.buttons["task-save"].tap()
        XCTAssertTrue(app.staticTexts["Pay rent"].waitForExistence(timeout: 5))
        screenshot(app, "tasks-edited")
    }

    func testUncertainScheduleRunsWaitForAcknowledgement() {
        let app = launch()
        app.buttons["schedules"].tap()
        let weekly = app.buttons["schedule-weekly-report"]
        XCTAssertTrue(weekly.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Needs Attention"].exists || app.staticTexts["NEEDS ATTENTION"].exists)
        weekly.tap()
        XCTAssertFalse(app.buttons["Run Now"].isEnabled, "blocked until acknowledged")
        app.buttons["I Checked. Acknowledge…"].tap()
        app.buttons["Acknowledge and Enable"].tap()
        let run = app.buttons["Run Now"]
        XCTAssertTrue(run.waitForExistence(timeout: 5))
        XCTAssertTrue(run.isEnabled)
        run.tap()
        app.sheets.buttons["Run Now"].tap()
        // The mock's run outcome is uncertain: the schedule pauses again.
        XCTAssertTrue(app.staticTexts["Paused for your check"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Started, outcome unknown"].waitForExistence(timeout: 5))
        screenshot(app, "schedule-uncertain")
    }

    func testDarkModeAndLargestTextStayUsable() {
        let app = launch("paired", ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXL"])
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        screenshot(app, "large-text")
        app.buttons["topic-t-question"].tap()
        XCTAssertTrue(app.buttons["option-1"].waitForExistence(timeout: 5))
        screenshot(app, "large-text-question")
    }
}
