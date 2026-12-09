import XCTest

final class VendettaUITests: XCTestCase {
    /// The app this test launched, whose screen a failure prints.
    private var launched: XCUIApplication?

    override func setUp() {
        continueAfterFailure = false
    }

    func launch(_ scenario: String = "paired", _ extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", scenario] + extra
        app.launch()
        launched = app
        return app
    }

    /// What the app showed at the first issue, printed once the test failed: XCTest also
    /// records issues it then drops (an element gone between a query and reading it).
    private var treeAtIssue: String?

    /// A failure prints what the app showed, as CI's ui-trees.txt collects it, and keeps the
    /// screen, which needs no element tree: a query that timed out reading one prints none.
    override func record(_ issue: XCTIssue) {
        var issue = issue
        if let app = launched, app.state == .runningForeground {
            let screen = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
            screen.name = "failure-\(name)"
            screen.lifetime = .keepAlways
            issue.add(screen)
            if treeAtIssue == nil { treeAtIssue = app.debugDescription }
        }
        super.record(issue)
    }

    override func tearDown() {
        if let tree = treeAtIssue, testRun?.hasSucceeded == false {
            print("== UI tree at failure: \(name)\n\(tree)\n== end of UI tree")
        }
        treeAtIssue = nil
        super.tearDown()
    }

    /// Opens the screen's floating menu and taps one of its options.
    func choose(_ app: XCUIApplication, _ option: String) {
        let menu = app.buttons["menu"]
        XCTAssertTrue(menu.waitForExistence(timeout: 5))
        menu.tap()
        let item = app.buttons[option]
        XCTAssertTrue(item.waitForExistence(timeout: 5))
        item.tap()
    }

    func screenshot(_ app: XCUIApplication, _ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// Scrolls a list (the home list unless named) until `found` holds: a list draws only the
    /// rows near the screen.
    @discardableResult
    func scroll(_ app: XCUIApplication, in list: XCUIElement? = nil, until found: () -> Bool) -> Bool {
        let list = list ?? app.collectionViews.firstMatch
        for _ in 0..<15 {
            if found() { return true }
            list.swipeUp(velocity: .slow)
        }
        return found()
    }

    /// Whether a member's rows show beneath `count` managers, scrolling the home list from its
    /// top: each names the others, and its managers may be a screen or more apart.
    func beneath(_ app: XCUIApplication, _ rows: XCUIElementQuery, count: Int) -> Bool {
        let list = app.collectionViews.firstMatch
        for _ in 0..<15 where !app.buttons["topic-master"].isHittable { list.swipeDown(velocity: .fast) }
        var seen = Set<String>()
        for _ in 0..<15 {
            for row in rows.allElementsBoundByIndex where row.exists { seen.insert(row.label) }
            if seen.count >= count { return true }
            list.swipeUp(velocity: .slow)
        }
        return false
    }

    /// A chat's row in the home list, scrolled to.
    func chat(_ app: XCUIApplication, _ id: String) -> XCUIElement {
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        let row = app.buttons[id]
        XCTAssertTrue(scroll(app) { row.exists && row.isHittable }, "\(id) is in the list")
        return row
    }

    /// Opens a chat from the home list by its title line: a member's tag lower in the
    /// row opens its manager instead.
    func openChat(_ app: XCUIApplication, _ id: String) {
        chat(app, id).coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0)).withOffset(CGVector(dx: 0, dy: 16)).tap()
    }

    /// The first element of `id`: a stack's identifier names each part of it too.
    func element(_ app: XCUIApplication, _ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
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
        // The Master heads the list: above every other chat drawn.
        let chats = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'topic-t-'"))
        XCTAssertTrue(chats.firstMatch.waitForExistence(timeout: 5))
        XCTAssertLessThan(master.frame.minY, chats.firstMatch.frame.minY)
        // Projects follow in one order, below the Master and Chats.
        XCTAssertTrue(element(app, "project-peak-coach").exists)
        XCTAssertTrue(element(app, "project-shop").exists)
        XCTAssertLessThan(master.frame.minY, element(app, "project-shop").frame.minY)
        screenshot(app, "tree")
        // Attention first: the question sorts above the running agent.
        let question = app.buttons["topic-t-question"], running = app.buttons["topic-t-running"]
        XCTAssertTrue(scroll(app) { question.exists && running.exists })
        XCTAssertLessThan(question.frame.minY, running.frame.minY)
    }

    func testSendingAMessageRoundTrips() {
        let app = launch()
        openChat(app, "topic-t-running")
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
        openChat(app, "topic-t-question")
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
        openChat(app, "topic-t-approval")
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
        openChat(app, "topic-t-running")
        app.buttons["chat-actions"].tap()
        app.buttons["View Terminal"].tap()
        XCTAssertTrue(app.staticTexts.containing(NSPredicate(format: "label CONTAINS 'swift test'")).firstMatch.waitForExistence(timeout: 5))
        screenshot(app, "terminal")
        app.buttons["Done"].tap()
        XCTAssertFalse(app.staticTexts.containing(NSPredicate(format: "label BEGINSWITH 'Terminal snapshot'")).firstMatch.exists)
    }

    func testInterruptLeadsTheChatMenuAndEndsARunningTurn() {
        let app = launch()
        openChat(app, "topic-t-running")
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

    /// The new chat's text, which the full-screen composer focuses.
    func newChatText(_ app: XCUIApplication) -> XCUIElement {
        let text = app.textViews["full-composer"]
        XCTAssertTrue(text.waitForExistence(timeout: 5))
        return text
    }

    func testANewChatGoesToChatsAndCanGoToTheMaster() {
        let app = launch()
        choose(app, "new-agent")
        let project = app.buttons["new-chat-project"]
        XCTAssertTrue(project.waitForExistence(timeout: 5))
        XCTAssertEqual(project.value as? String, "Chats")
        // Ephemeral: off until pressed, then the chat says when it goes.
        let ephemeral = app.buttons["new-chat-ephemeral"]
        XCTAssertEqual(ephemeral.value as? String, "Off")
        ephemeral.tap()
        XCTAssertTrue(app.staticTexts["Deletes after 30 min idle"].waitForExistence(timeout: 5))
        // To Master shows before anything is written, beside the mic, waiting for text.
        let toMaster = app.buttons["send-to-master"]
        XCTAssertTrue(toMaster.exists)
        XCTAssertFalse(toMaster.isEnabled)
        newChatText(app).typeText("Plan the week")
        XCTAssertTrue(toMaster.isEnabled)
        screenshot(app, "new-chat")
        app.buttons["send-to-master"].tap()
        XCTAssertTrue(app.staticTexts["Plan the week"].waitForExistence(timeout: 10))
    }

    /// The release checklist is in two teams: it shows beneath each manager,
    /// marked with the other; Managers… adds a third.
    func testAMemberOfTwoManagersShowsBeneathEachAndGainsAManager() {
        let app = launch()
        let rows = app.buttons.matching(identifier: "topic-t-checklist")
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        XCTAssertTrue(beneath(app, rows, count: 2), "beneath each of its two managers")
        XCTAssertTrue(element(app, "team-tag-managers").exists, "marked with the other manager")
        screenshot(app, "two-managers")
        rows.firstMatch.press(forDuration: 1)
        app.buttons["Managers…"].tap()
        let refactor = app.buttons["managers-t-question"]
        // The sheet lists every agent that could manage it: Refactor may be below the fold.
        let candidates = app.collectionViews.containing(NSPredicate(format: "identifier BEGINSWITH 'managers-t-'")).firstMatch
        XCTAssertTrue(candidates.waitForExistence(timeout: 5))
        XCTAssertTrue(scroll(app, in: candidates) { refactor.exists && refactor.isHittable })
        refactor.tap()
        app.buttons["managers-save"].tap()
        XCTAssertTrue(app.staticTexts["3 managers"].waitForExistence(timeout: 5))
        XCTAssertTrue(beneath(app, rows, count: 3), "beneath each of its three managers")
    }

    func testANewManagerStartsWithItsRequest() {
        let app = launch()
        choose(app, "new-agent")
        let kind = app.buttons["new-chat-kind"]
        XCTAssertTrue(kind.waitForExistence(timeout: 5))
        kind.tap()
        app.buttons["Manager"].tap()
        // A manager takes no photos, files, or voice notes, nor goes to the Master.
        XCTAssertFalse(app.buttons["attach"].exists)
        XCTAssertFalse(app.buttons["send-to-master"].exists)
        newChatText(app).typeText("Ship the release")
        // Past ten projects, the project is chosen from a searchable list.
        app.buttons["new-chat-project"].tap()
        let shop = app.buttons["new-chat-project-shop"]
        XCTAssertTrue(shop.waitForExistence(timeout: 5))
        shop.tap()
        XCTAssertEqual(app.buttons["new-chat-project"].value as? String, "shop")
        screenshot(app, "new-manager")
        app.buttons["start-manager"].tap()
        XCTAssertTrue(app.staticTexts["Shop manager"].waitForExistence(timeout: 10))
    }

    func testANewAgentInAProjectStartsThere() {
        let app = launch()
        // A project's header has its own New agent button: shop's, as peak-coach's
        // default place cannot start one.
        let here = app.buttons["project-new-shop"]
        XCTAssertTrue(here.waitForExistence(timeout: 5))
        here.tap()
        let project = app.buttons["new-chat-project"]
        XCTAssertTrue(project.waitForExistence(timeout: 5))
        XCTAssertEqual(project.value as? String, "shop")
        newChatText(app).typeText("Log today")
        screenshot(app, "new-agent-in-project")
        app.buttons["start-agent"].tap()
        XCTAssertTrue(app.staticTexts["New agent"].waitForExistence(timeout: 10))
    }

    /// Each screen's options come out of one button, named, and go back on a tap outside.
    func testTheFloatingMenuOpensWithNamedOptions() {
        let app = launch()
        let menu = app.buttons["menu"]
        XCTAssertTrue(menu.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["new-agent"].exists)
        menu.tap()
        for option in ["new-agent", "menu-chats", "overview", "tasks", "menu-schedules", "dock-settings"] {
            XCTAssertTrue(app.buttons[option].waitForExistence(timeout: 5), option)
        }
        XCTAssertEqual(app.buttons["dock-settings"].label, "Settings")
        screenshot(app, "menu-open")
        app.buttons["Close the menu"].firstMatch.tap()
        XCTAssertTrue(NSPredicate(format: "exists == false").evaluate(with: app.buttons["new-agent"]))

        // A project's screen: its new agent, tasks, and schedules, the same way.
        // The header opens its project.
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'project-peak-coach'")).firstMatch.tap()
        let projectMenu = app.buttons["project-menu"]
        XCTAssertTrue(projectMenu.waitForExistence(timeout: 5))
        projectMenu.tap()
        XCTAssertTrue(app.buttons["project-new-agent"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["project-schedules"].exists)
        screenshot(app, "project-menu-open")
        app.buttons["project-new-agent"].tap()
        let project = app.buttons["new-chat-project"]
        XCTAssertTrue(project.waitForExistence(timeout: 5))
        XCTAssertEqual(project.value as? String, "peak-coach")
    }

    func testAManagersTeamModelAndEffortChangeFromItsChat() {
        let app = launch()
        openChat(app, "topic-t-lead")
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
        XCTAssertTrue(toasted(app, "Release lead's Claude agents run on opus, max effort"))
        XCTAssertEqual(effort.value as? String, "max")
        screenshot(app, "team-choices")
        // A model the provider does not take is refused, and the old one stays.
        model.tap()
        app.buttons["Other…"].tap()
        let typed = app.textFields["Model"]
        XCTAssertTrue(typed.waitForExistence(timeout: 5), "Other… asks for the model")
        typed.tap()
        // It starts with the model in use: cleared first.
        let start = (typed.value as? String) ?? ""
        typed.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: start.count))
        typed.typeText("unknown-model")
        let use = app.buttons["Use"]
        XCTAssertTrue(use.isEnabled, "a typed model can be used")
        use.tap()
        XCTAssertTrue(app.staticTexts["claude has no model unknown-model"].waitForExistence(timeout: 5))
        XCTAssertEqual(model.value as? String, "opus")
    }

    func testTheOverviewShowsLanesAndMovesBetweenThem() {
        let app = launch()
        choose(app, "overview")
        XCTAssertTrue(app.otherElements["plugin-page-dashboard-overview"].waitForExistence(timeout: 10))
        // Something needs the owner, so a phone opens on Needs you.
        XCTAssertTrue(app.buttons["lane-tab-needs"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["lane-tab-needs"].isSelected)
        app.buttons["lane-tab-working"].tap()
        XCTAssertTrue(element(app, "card-conv-t-running").waitForExistence(timeout: 5))
        screenshot(app, "dashboard-working")
    }

    func testSearchFindsMessages() {
        let app = launch()
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        app.swipeDown()
        // The list's search field opens the one search over chats, projects, and messages.
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        search.tap()
        let field = app.textFields["search-field"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.typeText("retry")
        // Titles are searched first; the Messages scope finds what was said.
        let messages = app.buttons["Messages"]
        XCTAssertTrue(messages.waitForExistence(timeout: 5))
        messages.tap()
        XCTAssertTrue(app.staticTexts["Messages"].waitForExistence(timeout: 5))
        screenshot(app, "search")
    }

    func testTasksList() {
        let app = launch()
        choose(app, "tasks")
        // Every task, by project, personal first: a row is a button that reads its title and due date.
        let passport = app.buttons["task-task-passport"]
        XCTAssertTrue(passport.waitForExistence(timeout: 5))
        XCTAssertTrue(passport.label.hasPrefix("Renew passport"), passport.label)
        XCTAssertTrue(passport.label.contains("Due"), passport.label)
        XCTAssertTrue(app.staticTexts["Personal"].exists)
        screenshot(app, "tasks")
    }

    func testTasksAreTickedReopenedAndCreated() {
        let app = launch()
        choose(app, "tasks")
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
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Pay rent'")).firstMatch.waitForExistence(timeout: 5))
        screenshot(app, "tasks-edited")
    }

    func testUncertainScheduleRunsWaitForAcknowledgement() {
        let app = launch()
        choose(app, "menu-schedules")
        let weekly = app.buttons["schedule-weekly-report"]
        XCTAssertTrue(weekly.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Needs attention"].exists)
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
        openChat(app, "topic-t-question")
        XCTAssertTrue(app.buttons["option-1"].waitForExistence(timeout: 5))
        screenshot(app, "large-text-question")
    }

    /// Text of the long chat's messages (`MUX_LONG_CHAT`) that lies on screen, between the
    /// chat's title and its composer: none is a blank chat.
    func chatTextOnScreen(_ app: XCUIApplication) -> [String] {
        let window = app.windows.firstMatch.frame
        let band = CGRect(x: window.minX, y: window.minY + 160, width: window.width, height: window.height - 380)
        let rows = app.staticTexts.matching(NSPredicate(
            format: "label CONTAINS 'Status ' OR label CONTAINS 'Implement issue' OR label CONTAINS 'Everything merged' OR label CONTAINS 'built on branch' OR label CONTAINS 'My team is empty'"))
        return rows.allElementsBoundByIndex.filter { $0.exists && $0.frame.intersects(band) }.map(\.label)
    }

    /// Back from a chat to the home list.
    func back(_ app: XCUIApplication) {
        let button = app.navigationBars.buttons.firstMatch
        if button.exists && button.isHittable {
            button.tap()
        } else {
            app.coordinate(withNormalizedOffset: CGVector(dx: 0.01, dy: 0.5))
                .press(forDuration: 0.1, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)))
        }
        XCTAssertTrue(app.buttons["home-more"].waitForExistence(timeout: 5), "back on the home list")
        // The home list keeps where it was scrolled to: back to its top, where the Master is.
        let list = app.collectionViews.firstMatch
        for _ in 0..<15 where !app.buttons["topic-master"].isHittable { list.swipeDown(velocity: .fast) }
    }

    /// The paired mock with a long chat of tall replies, `t-long` (`MUX_LONG_CHAT`), its newest "Status 59",
    /// and the chat's frame probe (`MUX_FRAME_PROBE`).
    func launchLongChat(shape: String = "") -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"]
        app.launchEnvironment["MUX_LONG_CHAT"] = "60"
        app.launchEnvironment["MUX_LONG_SHAPE"] = shape
        app.launchEnvironment["MUX_FRAME_PROBE"] = "1"
        app.launch()
        launched = app
        return app
    }

    /// The chat shows rows, at rest: the tracker's own check has had its moment,
    /// and a chat still blank stays so.
    func showsRows(_ app: XCUIApplication, _ step: String) {
        Thread.sleep(forTimeInterval: 1)
        XCTAssertFalse(chatTextOnScreen(app).isEmpty, "\(step): the chat is blank")
    }

    /// The long chat at its end: its newest reply laid out and its last line on screen.
    func atNewest(_ app: XCUIApplication, _ step: String) {
        let newest = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Status 59'")).firstMatch
        XCTAssertTrue(newest.waitForExistence(timeout: 10), "\(step): the newest message is laid out")
        showsRows(app, step)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'My team is empty'"))
            .allElementsBoundByIndex.contains { $0.exists && $0.isHittable }, "\(step): the newest reply's end shows")
        XCTAssertFalse(element(app, "jump-to-latest").exists, "\(step): at the end, no jump button")
    }

    /// Whether the app showed `text` as its newest toast, though it may have gone already.
    func toasted(_ app: XCUIApplication, _ text: String) -> Bool {
        app.staticTexts.matching(identifier: "last-toast").matching(NSPredicate(format: "label == %@", text))
            .firstMatch.waitForExistence(timeout: 5)
    }

    /// The chat's frame probe (`PullTracker.frames`): "away committed N shown M most X".
    func framesAway(_ app: XCUIApplication) -> (committed: Int, shown: Int, label: String) {
        let probe = app.staticTexts["chat-frames"]
        XCTAssertTrue(probe.waitForExistence(timeout: 5), "the chat's frame probe")
        let label = probe.label
        let numbers = label.split(separator: " ").compactMap { Int($0) }
        return (numbers.first ?? -1, numbers.dropFirst().first ?? -1, label)
    }

    /// Opened, the chat shows its final layout: no frame, committed or shown, has a
    /// chat following its newest message anywhere but at its end once it got there,
    /// while the rest of its first page lays out above.
    func opensWithoutAJump(_ app: XCUIApplication, _ step: String) {
        atNewest(app, step)
        // The first page grows above from 450 ms after the chat shows.
        Thread.sleep(forTimeInterval: 2.5)
        let frames = framesAway(app)
        XCTAssertEqual(frames.committed, 0, "\(step): \(frames.label)")
        XCTAssertEqual(frames.shown, 0, "\(step): \(frames.label)")
    }

    /// A long chat of design turns (a voice note, tool rows, two images, a Markdown reply)
    /// opens on its newest message and stays there, frame by frame, as the rest of its first
    /// page lays out above it: for a frame the screen showed rows far above (#244).
    func testALongChatOpensWithoutAJump() {
        continueAfterFailure = true
        let app = launchLongChat(shape: "turns")
        openChat(app, "topic-t-long")
        opensWithoutAJump(app, "opened")
        back(app)
        openChat(app, "topic-t-long")
        opensWithoutAJump(app, "reopened")
    }

    /// On Apple's SwiftUI, a long chat of tall replies opens on its newest message, again after
    /// another chat was opened and scrolled up, and shows rows as older messages load above a
    /// reader scrolled to its top. Its lazy stack lays out only the rows around the offset it
    /// knows of: one the chat's tracker set while it laid them out left the screen blank
    /// (1.1.868 to 1.1.1045, #215). ChatScrollTests holds the cases this cannot reach.
    func testALongChatShowsItsRowsOnAppleSwiftUI() {
        let app = launchLongChat()
        openChat(app, "topic-t-long")
        atNewest(app, "opened")
        screenshot(app, "long-chat-opened")
        back(app)
        openChat(app, "topic-t-running")
        XCTAssertTrue(app.buttons["chat-actions"].waitForExistence(timeout: 5))
        app.swipeDown(velocity: .fast)
        back(app)
        openChat(app, "topic-t-long")
        atNewest(app, "reopened")
        // Up to its oldest message, older pages loading above as the reader reaches the top.
        for swipe in 0..<20 {
            app.swipeDown(velocity: .fast)
            if swipe % 4 == 3 { showsRows(app, "after \(swipe + 1) swipes up") }
        }
        screenshot(app, "long-chat-top")
    }

    /// A busy chat, as the Master is: messages arrive every 1.5 s, by turns the owner's from
    /// elsewhere and the agent's. Scrolled up, the reader stays where they are; a photo
    /// opened there stays open as they arrive, and closed, the chat is still where it was;
    /// back at the end, it follows them.
    func testABusyChatLeavesAScrolledUpReaderAndAnOpenPhotoInPlace() {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"]
        app.launchEnvironment["MUX_ARRIVALS"] = "t-media"
        app.launch()
        launched = app
        openChat(app, "topic-t-media")
        let photo = element(app, "photo-m-img-plot")
        for _ in 0..<12 where !(photo.exists && photo.isHittable) { app.swipeDown() }
        XCTAssertTrue(photo.isHittable, "scrolled up to the photo")
        let place = photo.frame.minY
        // Two arrivals or more, one the owner's from elsewhere.
        Thread.sleep(forTimeInterval: 4)
        XCTAssertEqual(photo.frame.minY, place, accuracy: 2, "scrolled up, the chat stays put")
        XCTAssertTrue(element(app, "jump-to-latest").exists)
        photo.tap()
        let pager = element(app, "media-pager")
        XCTAssertTrue(pager.waitForExistence(timeout: 5), "the photo opens")
        Thread.sleep(forTimeInterval: 4)
        XCTAssertTrue(pager.exists, "the photo stays open as messages arrive")
        screenshot(app, "busy-chat-photo")
        app.buttons["Done"].tap()
        XCTAssertTrue(photo.waitForExistence(timeout: 5))
        XCTAssertEqual(photo.frame.minY, place, accuracy: 2, "closed, the chat is where it was")
        element(app, "jump-to-latest").tap()
        Thread.sleep(forTimeInterval: 4)
        XCTAssertFalse(element(app, "jump-to-latest").exists, "at the end, the chat follows what arrives")
    }
}
