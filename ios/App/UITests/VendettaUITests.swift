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
        // The project tree, which most tests walk; the By state list is `-homeGrouping state`.
        app.launchEnvironment["MUX_GROUPING"] = "projects"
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

    /// Opens one of the app's screens as a phone does: its tab, or its row in More.
    func goTo(_ app: XCUIApplication, _ screen: String) {
        let tab = app.tabBars.buttons[screen]
        if tab.waitForExistence(timeout: 5) {
            tab.tap()
            return
        }
        app.tabBars.buttons["More"].tap()
        let row = app.buttons[screen]
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        row.tap()
    }

    func startNewAgent(_ app: XCUIApplication) {
        let button = app.buttons["new-agent"]
        XCTAssertTrue(button.waitForExistence(timeout: 5))
        button.tap()
    }

    func screenshot(_ app: XCUIApplication, _ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// Scrolls a list (the home list unless named) until `found` holds: a list draws only the
    /// rows near the screen. Each step drags it up by two fifths of its height and holds, so it
    /// stops there (on the hosted simulator, slow swipes left the home list short of its end).
    /// Half way it starts over from the home list's top: a row listed late can be above by then.
    @discardableResult
    func scroll(_ app: XCUIApplication, in list: XCUIElement? = nil, until found: () -> Bool) -> Bool {
        let home = list == nil
        let list = list ?? app.collectionViews.firstMatch
        for step in 0..<16 {
            if found() { return true }
            if home, step == 8 {
                toTop(app, list)
                continue
            }
            let from = list.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7))
            let to = list.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3))
            from.press(forDuration: 0.01, thenDragTo: to, withVelocity: .default, thenHoldForDuration: 0.1)
        }
        return found()
    }

    /// Whether `element` is laid out on screen. `isHittable` on one a lazy list or chat has
    /// not laid out yet fails the test ("Activation point invalid") instead of answering.
    func onScreen(_ app: XCUIApplication, _ element: XCUIElement) -> Bool {
        guard element.exists else { return false }
        let frame = element.frame
        return !frame.isEmpty && app.windows.firstMatch.frame.contains(CGPoint(x: frame.midX, y: frame.midY))
    }

    /// Whether a member's rows show beneath `count` managers, scrolling the home list from its
    /// top: each names its manager, and its managers may be a screen or more apart.
    func beneath(_ app: XCUIApplication, _ rows: XCUIElementQuery, count: Int) -> Bool {
        let list = app.collectionViews.firstMatch
        toTop(app, list)
        var seen = Set<String>()
        for _ in 0..<15 {
            for row in rows.allElementsBoundByIndex where row.exists { seen.insert(row.label) }
            if seen.count >= count { return true }
            list.swipeUp(velocity: .slow)
        }
        return false
    }

    /// The home list back at its top, where the Master is: a row scrolled away is not drawn,
    /// and asking whether it can be tapped then fails the test.
    func toTop(_ app: XCUIApplication, _ list: XCUIElement) {
        let master = app.buttons["topic-master"]
        for _ in 0..<15 where !(master.exists && master.isHittable) { list.swipeDown(velocity: .fast) }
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
        let row = chat(app, id)
        // Its title can still be under the tab bar.
        if row.frame.minY > app.frame.height - 160 { app.swipeUp(velocity: .slow) }
        row.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0)).withOffset(CGVector(dx: 0, dy: 16)).tap()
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
        screenshot(app, "tree")
        // In the server's order: Refactor above Release lead's team, Fix flaky tests in it.
        let question = app.buttons["topic-t-question"], running = app.buttons["topic-t-running"]
        XCTAssertTrue(scroll(app) { question.exists && running.exists })
        XCTAssertLessThan(question.frame.minY, running.frame.minY)
        // Projects follow in one order below the Master and Chats, a screen or more down:
        // shop comes before peak-coach.
        let shop = element(app, "project-shop"), coach = element(app, "project-peak-coach")
        var seen: [String] = []
        XCTAssertTrue(scroll(app) {
            for (name, header) in [("shop", shop), ("peak-coach", coach)] where !seen.contains(name) && onScreen(app, header) {
                seen.append(name)
            }
            return seen.count == 2
        })
        XCTAssertEqual(seen.first, "shop")
    }

    /// A project's header opens the project and shows its agents; the open project's header, in
    /// the sidebar beside it, hides them. The chevron alone folds, never opens, on a 44×44 pt target.
    func testAProjectHeaderOpensItAndTheOpenOnesHeaderFoldsIt() {
        let app = launch()
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        let chevron = element(app, "project-fold-shop")
        XCTAssertTrue(scroll(app) { onScreen(app, chevron) && chevron.isHittable })
        XCTAssertGreaterThanOrEqual(chevron.frame.width, 44)
        XCTAssertGreaterThanOrEqual(chevron.frame.height, 44)
        // Storefront lead's row, shop's first: in the list and, once shop is open, on its screen too.
        let rows = app.buttons.matching(identifier: "topic-t-store")
        // The fold is remembered between launches: start unfolded.
        if chevron.label.hasPrefix("Show") { chevron.tap() }
        XCTAssertTrue(rows.firstMatch.waitForExistence(timeout: 5))
        chevron.tap()
        XCTAssertTrue(rows.firstMatch.waitForNonExistence(timeout: 5), "the chevron folds")
        XCTAssertFalse(app.buttons["project-actions"].exists, "and never opens the project")
        screenshot(app, "project-folded-by-chevron")
        // The header's button: its parts carry its identifier too, the colour bar beside the chevron's target.
        let header = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'project-shop'")).firstMatch
        header.tap()
        XCTAssertTrue(app.buttons["project-actions"].waitForExistence(timeout: 5), "the header opens the project")
        screenshot(app, "project-opened-by-header")
        if onScreen(app, header) && header.isHittable {
            // The sidebar beside the project: unfolded, then folded by the open project's header.
            expectation(for: NSPredicate(format: "count == 2"), evaluatedWith: rows)
            waitForExpectations(timeout: 5)
            header.tap()
            expectation(for: NSPredicate(format: "count == 1"), evaluatedWith: rows)
            waitForExpectations(timeout: 5)
            XCTAssertTrue(app.buttons["project-actions"].exists, "the project stays open")
            screenshot(app, "open-project-folded-by-header")
        } else {
            // A phone: the project covers the list; back on it, the project is unfolded.
            app.buttons["BackButton"].firstMatch.tap()
            XCTAssertTrue(rows.firstMatch.waitForExistence(timeout: 5), "the header unfolded it")
            screenshot(app, "list-unfolded-after-open")
        }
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

    /// Held sideways a phone has little room above its keyboard: the list an "@" opens has a row between the
    /// chat's title and the text, and the text and its buttons stand over the keyboard.
    func testTheMentionListStaysBelowTheTitleOnItsSide() {
        let app = launch()
        openChat(app, "topic-t-running")
        let composer = app.textViews["composer"]
        XCTAssertTrue(composer.waitForExistence(timeout: 5))
        XCUIDevice.shared.orientation = .landscapeLeft
        addTeardownBlock { @MainActor in XCUIDevice.shared.orientation = .portrait }
        composer.tap()
        composer.typeText("@")
        let list = element(app, "mention-picker"), title = element(app, "chat-title"), send = app.buttons["send"]
        XCTAssertTrue(list.waitForExistence(timeout: 5))
        screenshot(app, "mentions-on-its-side")
        let above = title.frame, room = list.frame, text = composer.frame
        let sideways = app.frame.width > app.frame.height, reachable = title.isHittable && send.isHittable
        // The chat keeps what its box holds: nothing, for the next test to open it.
        composer.typeText(XCUIKeyboardKey.delete.rawValue)
        XCTAssertTrue(list.waitForNonExistence(timeout: 5))
        app.buttons["BackButton"].firstMatch.tap()
        XCTAssertTrue(composer.waitForNonExistence(timeout: 5))
        XCTAssertTrue(sideways)
        XCTAssertTrue(reachable, "the title \(above), the list \(room), the text \(text)")
        XCTAssertGreaterThanOrEqual(room.minY, above.maxY)
        XCTAssertGreaterThanOrEqual(room.height, 44)
        XCTAssertGreaterThanOrEqual(text.minY, room.maxY)
    }

    /// Held sideways an attached photo is a low chip: a tap anywhere on it opens it, and Remove stands beside it.
    /// The strip gives way to it and to the text.
    func testAPhotoOnItsSideOpensWhereverItIsTapped() {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"]
        app.launchEnvironment["MUX_GROUPING"] = "projects"
        app.launchEnvironment["MUX_OPEN_COMPOSER"] = "attached"
        app.launch()
        launched = app
        openChat(app, "topic-t-running")
        let photo = element(app, "attachment-0"), composer = app.textViews["composer"], strip = element(app, "chat-strip")
        XCTAssertTrue(photo.waitForExistence(timeout: 5))
        XCTAssertTrue(strip.isHittable)
        XCUIDevice.shared.orientation = .landscapeLeft
        addTeardownBlock { @MainActor in XCUIDevice.shared.orientation = .portrait }
        composer.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        XCTAssertFalse(strip.isHittable)
        screenshot(app, "photo-on-its-side")
        // Where Remove stands on the chip of a phone held upright.
        photo.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.5)).tap()
        XCTAssertTrue(element(app, "photo-editor").waitForExistence(timeout: 5))
        app.buttons["Cancel"].tap()
        XCTAssertTrue(photo.waitForExistence(timeout: 5))
        // The chat keeps what its box holds: nothing, for the next test to open it.
        app.buttons["Remove attachment"].tap()
        XCTAssertTrue(photo.waitForNonExistence(timeout: 5))
    }

    func testQuestionsAreAnsweredWithNativeChoices() {
        let app = launch()
        openChat(app, "topic-t-question")
        let option = app.buttons["option-1"]
        XCTAssertTrue(option.waitForExistence(timeout: 5))
        XCTAssertEqual(option.label, "SQLite")
        screenshot(app, "question")
        // Two questions: the pick moves to the second, then Done and Submit on the review. Each page's
        // answers take a press once they stood still.
        expectation(for: NSPredicate(format: "isEnabled == true"), evaluatedWith: option)
        waitForExpectations(timeout: 5)
        option.doubleTap()
        let next = app.buttons["Hit rate"]
        XCTAssertTrue(next.waitForExistence(timeout: 5))
        XCTAssertFalse(next.isSelected, "the second tap picks nothing on the next page")
        press(next)
        press(app.buttons["action-Done"].firstMatch)
        press(app.buttons["action-Submit"])
        // One line for the exchange, with what was picked and nothing left to press.
        XCTAssertTrue(app.buttons["answer-receipt"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["option-1"].exists)
        screenshot(app, "question-answered")
        app.buttons["answer-receipt"].tap()
        XCTAssertTrue(app.buttons["answered-questions"].waitForExistence(timeout: 5))
        screenshot(app, "question-answered-opened")
    }

    /// Presses an answer once it takes one.
    private func press(_ answer: XCUIElement) {
        expectation(for: NSPredicate(format: "exists == true AND isEnabled == true"), evaluatedWith: answer)
        waitForExpectations(timeout: 5)
        answer.tap()
    }

    func testAnApprovalIsSaidOnceByItsCard() {
        let app = launch()
        openChat(app, "topic-t-approval")
        XCTAssertTrue(app.buttons["Allow once"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.otherElements["approval-banner"].exists)
        let approve = app.buttons.matching(NSPredicate(format: "label CONTAINS[c] 'approve'"))
        XCTAssertEqual(approve.count, 0)
        screenshot(app, "approval")
        // One that is over opens to its call, whose fold says how much it hides.
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'List all call/request sites'")).firstMatch.tap()
        let fold = app.buttons["approval-fold"].firstMatch
        XCTAssertTrue(fold.waitForExistence(timeout: 5))
        XCTAssertEqual(fold.label, "Show 4 more lines")
        screenshot(app, "approval-opened")
        fold.tap()
        XCTAssertTrue(app.buttons["Show less"].waitForExistence(timeout: 5))
    }

    /// Allowing a call the card does not show whole asks first, and only the dialog's own Allow lets it go.
    func testAllowingAPartialCallAsksFirst() {
        let app = launch()
        app.launchEnvironment["MUX_APPROVAL"] = "partial"
        app.launch()
        openChat(app, "topic-t-approval")
        let allow = app.buttons["approval-Allow once"]
        press(allow)
        let dialog = app.alerts["Allow a request you can't see all of?"]
        XCTAssertTrue(dialog.waitForExistence(timeout: 5))
        screenshot(app, "approval-partial")
        dialog.buttons["Cancel"].firstMatch.tap()
        XCTAssertTrue(dialog.waitForNonExistence(timeout: 5))
        press(allow)
        XCTAssertTrue(dialog.waitForExistence(timeout: 5))
        // Its Allow holds as the card's does.
        Thread.sleep(forTimeInterval: 1)
        dialog.buttons["Allow once"].firstMatch.tap()
        XCTAssertTrue(allow.waitForNonExistence(timeout: 5))
        XCTAssertFalse(dialog.exists)
    }

    func testAStoppedSandboxsCardsTakeNoAnswer() {
        let app = launch()
        app.launchEnvironment["MUX_SANDBOX_DOWN"] = "t-approval,t-question"
        app.launch()
        openChat(app, "topic-t-approval")
        XCTAssertTrue(app.staticTexts["unreachable-composer-note"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Push the release and its tag"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Allow once"].exists)
        XCTAssertFalse(app.otherElements["approval-banner"].exists)
        screenshot(app, "approval-sandbox-stopped")
        app.buttons["BackButton"].firstMatch.tap()
        openChat(app, "topic-t-question")
        XCTAssertTrue(app.buttons["option-1"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["option-1"].isEnabled)
        screenshot(app, "question-sandbox-stopped")
    }

    func testADialogWithoutButtonsSaysWhereToAnswer() {
        let app = launch()
        app.launchEnvironment["MUX_DIALOG_IN_TERMINAL"] = "1"
        app.launch()
        openChat(app, "topic-t-approval")
        XCTAssertTrue(app.otherElements["approval-banner"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Allow once"].exists)
        screenshot(app, "approval-in-terminal")
    }

    func testAnEditedFilesLinesOpenInPlaceAndClose() {
        let app = launch("paired", ["-UITestLiveDiffs"])
        openChat(app, "topic-t-running")
        let lines = app.buttons["live-edit-lines-attempt.rs"]
        XCTAssertTrue(lines.waitForExistence(timeout: 10))
        lines.tap()
        let code = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'let result = attempt'")).firstMatch
        XCTAssertTrue(code.waitForExistence(timeout: 5))
        screenshot(app, "edited-file-open")
        lines.tap()
        XCTAssertTrue(code.waitForNonExistence(timeout: 5))
    }

    /// No published change holds the file: Changes shows the chat's own lines of it.
    func testATappedEditedFileNoChangeHoldsShowsItsLines() {
        let app = launch("paired", ["-UITestLiveDiffs"])
        openChat(app, "topic-t-running")
        let file = app.buttons["live-edit-card-attempt.rs"]
        XCTAssertTrue(file.waitForExistence(timeout: 10))
        file.tap()
        XCTAssertTrue(app.descendants(matching: .any).matching(identifier: "changes-edit").firstMatch.waitForExistence(timeout: 15))
        let code = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'let result = attempt'")).firstMatch
        XCTAssertTrue(code.waitForExistence(timeout: 5))
        screenshot(app, "edited-file-in-changes")
    }

    func testARangeOfADiffIsMarkedWithItsNoteInSight() {
        let app = launch()
        app.open(URL(string: "vendetta://page/diff/change-c7f3a")!)
        let last = app.buttons["diff-line-h:0:0-4"]
        XCTAssertTrue(last.waitForExistence(timeout: 10))
        for _ in 0..<4 where !last.isHittable { app.swipeUp(velocity: .slow) }
        last.tap()
        let note = app.descendants(matching: .any).matching(identifier: "page-note").firstMatch
        XCTAssertTrue(note.waitForExistence(timeout: 5))
        XCTAssertTrue(note.isHittable, "the note shows above the keyboard")
        app.buttons["diff-line-h:0:0-2"].tap()
        let range = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'old 42 to new 42'")).firstMatch
        XCTAssertTrue(range.waitForExistence(timeout: 5))
        XCTAssertTrue(note.isHittable)
        screenshot(app, "diff-range")
    }

    func testVoiceModeKeepsTheStrip() {
        XCUIApplication().resetAuthorizationStatus(for: .microphone)
        let app = launch()
        addUIInterruptionMonitor(withDescription: "Microphone") { alert in
            let allow = alert.buttons["kTCCServiceMicrophone-allow-button"].firstMatch
            (allow.exists ? allow : alert.buttons.element(boundBy: 1)).tap()
            return true
        }
        openChat(app, "topic-t-running")
        XCTAssertTrue(app.buttons["chat-strip"].waitForExistence(timeout: 5))
        app.buttons["chat-title"].tap()
        app.buttons["Voice mode"].tap()
        let orb = app.descendants(matching: .any).matching(identifier: "voice-orb").firstMatch
        if !orb.waitForExistence(timeout: 5) { app.tap() }
        XCTAssertTrue(orb.waitForExistence(timeout: 5))
        let strip = app.buttons["chat-strip"]
        for _ in 0..<3 where !strip.isHittable { app.tap() } // A tap lets the monitor answer the alert.
        XCTAssertTrue(strip.isHittable)
        XCTAssertLessThan(strip.frame.maxY, orb.frame.minY)
        screenshot(app, "voice-strip")
    }

    func testACallKeepsTheStripAndItsButtonsOnOneLine() {
        let app = launch()
        app.launchEnvironment["MUX_VOICE_CONVERSATION"] = "1"
        app.launch()
        openChat(app, "topic-t-running")
        XCTAssertTrue(app.buttons["chat-strip"].waitForExistence(timeout: 5))
        app.buttons["chat-title"].tap()
        app.buttons["Voice mode"].tap()
        let call = element(app, "voice-call")
        XCTAssertTrue(call.waitForExistence(timeout: 5))
        let strip = app.buttons["chat-strip"]
        XCTAssertTrue(strip.isHittable)
        XCTAssertLessThan(strip.frame.maxY, call.frame.minY)
        let (mute, focus, end) = (app.buttons["voice-call-mute"], app.buttons["voice-call-focus"], app.buttons["voice-call-end"])
        XCTAssertEqual(focus.frame.height, mute.frame.height, accuracy: 3)
        XCTAssertEqual(focus.frame.height, end.frame.height, accuracy: 3)
        XCTAssertLessThan(focus.frame.height, 60)
        screenshot(app, "call-strip")
    }

    func testAHostsMenuOffersANewAgentThere() {
        let app = launch()
        app.launchEnvironment["MUX_FLEET_WORKER"] = "1"
        app.launch()
        openChat(app, "topic-t-thinking")
        XCTAssertTrue(app.buttons["chat-title"].waitForExistence(timeout: 10))
        app.buttons["chat-title"].tap()
        app.buttons["Details"].tap()
        let state = app.descendants(matching: .any).matching(identifier: "agent-info-state").firstMatch
        XCTAssertTrue(state.waitForExistence(timeout: 5))
        XCTAssertTrue(state.label.contains("Working"), state.label)
        XCTAssertTrue(app.buttons["agent-info-stop"].label == "Stop agent")
        app.buttons["agent-info-host"].tap()
        let new = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'New shop agent on desk'")).firstMatch
        XCTAssertTrue(new.waitForExistence(timeout: 5))
        screenshot(app, "host-menu")
        XCTAssertTrue(new.isEnabled)
        new.tap()
        XCTAssertTrue(app.buttons["new-chat-project"].waitForExistence(timeout: 5))
        screenshot(app, "host-new-agent")
    }

    func testAHostThatTakesNoAgentSaysSoInItsMenu() {
        let app = launch()
        app.launchEnvironment["MUX_FLEET"] = "1"
        app.launchEnvironment["MUX_VM_REFUSES"] = "1"
        app.launch()
        openChat(app, "topic-t-running")
        XCTAssertTrue(app.buttons["chat-title"].waitForExistence(timeout: 10))
        app.buttons["chat-title"].tap()
        app.buttons["Details"].tap()
        XCTAssertTrue(app.buttons["agent-info-host"].waitForExistence(timeout: 5))
        app.buttons["agent-info-host"].tap()
        let new = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'New vendetta agent on'")).firstMatch
        XCTAssertTrue(new.waitForExistence(timeout: 5))
        XCTAssertFalse(new.isEnabled)
        screenshot(app, "host-refused")
    }

    func testAPluginsDiffFollowsWrapLines() {
        let app = launch()
        app.open(URL(string: "vendetta://page/diff/change-c7f3a")!)
        let wrap = app.buttons["diff-wrap"]
        XCTAssertTrue(wrap.waitForExistence(timeout: 10))
        if !wrap.isSelected { wrap.tap() }
        let line = app.buttons["diff-line-h:0:0-2"]
        for _ in 0..<4 where !line.isHittable { app.swipeUp(velocity: .slow) }
        let wrapped = line.frame.height
        for _ in 0..<4 where !wrap.isHittable { app.swipeDown(velocity: .slow) }
        wrap.tap()
        XCTAssertFalse(wrap.isSelected)
        for _ in 0..<4 where !line.isHittable { app.swipeUp(velocity: .slow) }
        XCTAssertLessThan(line.frame.height, wrapped, "the line stands on one line")
        screenshot(app, "diff-unwrapped")
        for _ in 0..<4 where !wrap.isHittable { app.swipeDown(velocity: .slow) }
        wrap.tap()
        XCTAssertTrue(wrap.isSelected)
    }

    func testVoiceRecordingLocksAndCanBeDeleted() {
        // Asked afresh, whatever an earlier run answered, and allowed here.
        XCUIApplication().resetAuthorizationStatus(for: .microphone)
        let app = launch()
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        app.buttons["topic-master"].tap()
        let record = app.buttons["record"]
        XCTAssertTrue(record.waitForExistence(timeout: 5))
        addUIInterruptionMonitor(withDescription: "Microphone") { alert in
            let allow = alert.buttons["kTCCServiceMicrophone-allow-button"].firstMatch
            (allow.exists ? allow : alert.buttons.element(boundBy: 1)).tap()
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

    /// A voice note being recorded for a new agent as a link closes its form waits there, unsent.
    func testALinkKeepsAVoiceNoteBeingRecorded() {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"]
        app.launchEnvironment["MUX_VOICE_NOTE"] = "1"
        app.launch()
        startNewAgent(app)
        let mic = app.buttons["Record a voice message"]
        XCTAssertTrue(mic.waitForExistence(timeout: 5))
        let at = mic.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        at.press(forDuration: 1, thenDragTo: at.withOffset(CGVector(dx: 0, dy: -160)))
        XCTAssertTrue(app.buttons["Send voice message"].waitForExistence(timeout: 5))
        XCUIDevice.shared.system.open(URL(string: "vendetta://topic/t-coach")!)
        let ask = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Open"]
        if ask.waitForExistence(timeout: 2) { ask.tap() }
        XCTAssertTrue(app.buttons["chat-title"].waitForExistence(timeout: 10))
        app.navigationBars.buttons.firstMatch.tap()
        startNewAgent(app)
        XCTAssertTrue(app.staticTexts["new-chat-voice-note"].waitForExistence(timeout: 5))
        screenshot(app, "link-voice-note-back")
        app.buttons["new-chat-cancel"].tap()
        // One recorded in a chat's message box, small or full, waits there unsent.
        for full in [false, true] {
            openChat(app, "topic-t-coach")
            if full {
                // Two lines offer the full composer; emptied, it takes a voice note.
                app.textViews["composer"].tap()
                app.textViews["composer"].typeText("a\nb")
                XCTAssertTrue(app.buttons["expand-composer"].waitForExistence(timeout: 5))
                app.buttons["expand-composer"].tap()
                let words = app.textViews["full-composer"]
                XCTAssertTrue(words.waitForExistence(timeout: 5))
                words.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 3))
            }
            // The chat behind the full composer has a microphone of the same name.
            let named = app.buttons.matching(NSPredicate(format: "label == 'Record a voice message'"))
            let record = full ? named.element(boundBy: named.count - 1) : app.buttons["record"]
            XCTAssertTrue(record.waitForExistence(timeout: 5))
            let at = record.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            at.press(forDuration: 1, thenDragTo: at.withOffset(CGVector(dx: 0, dy: -160)))
            XCTAssertTrue(app.buttons["Send voice message"].waitForExistence(timeout: 5))
            if !full {
                // A link to the chat it is recorded in leaves it going.
                XCUIDevice.shared.system.open(URL(string: "vendetta://topic/t-coach")!)
                if ask.waitForExistence(timeout: 2) { ask.tap() }
                XCTAssertFalse(app.buttons["Send voice message"].waitForNonExistence(timeout: 3))
            }
            XCUIDevice.shared.system.open(URL(string: "vendetta://topic/t-lead")!)
            if ask.waitForExistence(timeout: 2) { ask.tap() }
            XCTAssertTrue(app.buttons["Send voice message"].waitForNonExistence(timeout: 5))
            app.navigationBars.buttons.firstMatch.tap()
            openChat(app, "topic-t-coach")
            let unsent = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'a link opened while you recorded it'"))
            XCTAssertTrue(unsent.firstMatch.waitForExistence(timeout: 5))
            if full { XCTAssertEqual(unsent.count, 2) }
            screenshot(app, "link-voice-note-unsent")
            app.navigationBars.buttons.firstMatch.tap()
        }
    }

    /// A note half written on a change's line is there when the change is opened again after a link.
    func testALinkKeepsANoteOnAChange() {
        let app = launch()
        func open(_ link: String) {
            XCUIDevice.shared.system.open(URL(string: link)!)
            let ask = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Open"]
            if ask.waitForExistence(timeout: 2) { ask.tap() }
        }
        open("vendetta://page/diff/change-c7f3a")
        let line = app.buttons["diff-line-h:0:0-4"]
        XCTAssertTrue(line.waitForExistence(timeout: 10))
        for _ in 0..<4 where !line.isHittable { app.swipeUp(velocity: .slow) }
        line.tap()
        let note = app.descendants(matching: .any).matching(identifier: "page-note-field").firstMatch
        XCTAssertTrue(note.waitForExistence(timeout: 5))
        note.tap()
        note.typeText("Why twice?")
        open("vendetta://topic/t-coach")
        XCTAssertTrue(app.buttons["chat-title"].waitForExistence(timeout: 10))
        open("vendetta://page/diff/change-c7f3a")
        XCTAssertTrue(line.waitForExistence(timeout: 10))
        for _ in 0..<4 where !note.exists { app.swipeUp(velocity: .slow) }
        XCTAssertEqual(note.value as? String, "Why twice?")
        screenshot(app, "link-note-back")
    }

    /// A link opened from outside closes what stands over the chats; the form it closed has its words again,
    /// also after Cancel.
    func testALinkClosesWhatStandsOverTheChatsAndKeepsADraft() {
        let app = launch()
        let coach = URL(string: "vendetta://topic/t-coach")!
        let lead = URL(string: "vendetta://topic/t-lead")!
        let title = app.buttons["chat-title"]
        // The running app takes it: `app.open` would launch it anew.
        func open(_ url: URL) {
            XCUIDevice.shared.system.open(url)
            let ask = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Open"]
            if ask.waitForExistence(timeout: 2) { ask.tap() }
        }
        open(lead)
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        title.tap()
        app.buttons["Details"].tap()
        let done = app.buttons["Done"]
        XCTAssertTrue(done.waitForExistence(timeout: 5))
        screenshot(app, "link-info-open")
        open(coach)
        XCTAssertTrue(done.waitForNonExistence(timeout: 5))
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        XCTAssertTrue(title.label.contains("Training coach"), title.label)
        screenshot(app, "link-info-closed")
        app.navigationBars.buttons.firstMatch.tap()
        startNewAgent(app)
        let words = app.textViews["full-composer"]
        XCTAssertTrue(words.waitForExistence(timeout: 5))
        words.typeText("Book the flights")
        XCTAssertEqual(words.value as? String, "Book the flights")
        open(lead)
        XCTAssertTrue(words.waitForNonExistence(timeout: 5))
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        XCTAssertFalse(title.label.contains("Training coach"), title.label)
        app.navigationBars.buttons.firstMatch.tap()
        startNewAgent(app)
        XCTAssertTrue(words.waitForExistence(timeout: 5))
        XCTAssertEqual(words.value as? String, "Book the flights")
        screenshot(app, "link-draft-back")
        app.buttons["new-chat-cancel"].tap()
        XCTAssertTrue(words.waitForNonExistence(timeout: 5))
        startNewAgent(app)
        XCTAssertTrue(words.waitForExistence(timeout: 5))
        XCTAssertEqual(words.value as? String, "Book the flights", "kept until its agent starts")
    }

    func testTerminalOpensInASheetAndStaysOutOfTheChat() {
        let app = launch()
        openChat(app, "topic-t-running")
        app.buttons["chat-title"].tap()
        app.buttons["View terminal"].tap()
        XCTAssertTrue(app.staticTexts.containing(NSPredicate(format: "label CONTAINS 'swift test'")).firstMatch.waitForExistence(timeout: 5))
        screenshot(app, "terminal")
        app.buttons["Done"].tap()
        XCTAssertFalse(app.staticTexts.containing(NSPredicate(format: "label BEGINSWITH 'Terminal snapshot'")).firstMatch.exists)
    }

    func testInterruptLeadsTheChatMenuAndEndsARunningTurn() {
        let app = launch()
        openChat(app, "topic-t-running")
        app.buttons["chat-title"].tap()
        let interrupt = app.buttons["Interrupt"]
        XCTAssertTrue(interrupt.waitForExistence(timeout: 5))
        XCTAssertLessThan(interrupt.frame.minY, app.buttons["Voice mode"].frame.minY)
        XCTAssertTrue(interrupt.isEnabled)
        screenshot(app, "interrupt-running")
        interrupt.tap()
        let ready = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier == 'chat-title' AND label CONTAINS 'Ready'")).firstMatch
        XCTAssertTrue(ready.waitForExistence(timeout: 5))
        // A ready agent has no turn to end.
        app.buttons["chat-title"].tap()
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
        startNewAgent(app)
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
        // Over something written the microphone waits, and a tap says why.
        let mic = app.descendants(matching: .any)["Record a voice message"].firstMatch
        XCTAssertTrue(mic.waitForExistence(timeout: 5))
        mic.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        XCTAssertTrue(app.staticTexts["voice-waits"].waitForExistence(timeout: 5))
        screenshot(app, "new-chat-voice-waits")
        app.buttons["send-to-master"].tap()
        XCTAssertTrue(app.staticTexts["Plan the week"].waitForExistence(timeout: 10))
    }

    /// A voice note whose start is refused stays in the form, to be sent again or removed.
    func testARefusedVoiceNoteStaysToBeSentAgain() {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"]
        app.launchEnvironment["MUX_GROUPING"] = "projects"
        app.launchEnvironment["MUX_CREATE_FAILS"] = "1"
        app.launchEnvironment["MUX_VOICE_NOTE"] = "1"
        app.launch()
        launched = app
        startNewAgent(app)
        _ = newChatText(app)
        let mic = app.descendants(matching: .any)["Record a voice message"].firstMatch
        XCTAssertTrue(mic.waitForExistence(timeout: 5))
        let start = mic.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        start.press(forDuration: 0.6, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -120)))
        let send = app.buttons["Send voice message"].firstMatch
        XCTAssertTrue(send.waitForExistence(timeout: 5))
        send.tap()
        XCTAssertTrue(app.staticTexts["new-chat-voice-note"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["new-chat-error"].exists)
        screenshot(app, "new-chat-held-voice-note")
        XCTAssertTrue(app.buttons["start-agent"].isEnabled)
        app.buttons["start-agent"].tap()
        XCTAssertTrue(app.staticTexts["New agent"].waitForExistence(timeout: 10))
    }

    /// The harness a sandbox shows in place of the one picked is a pick once tapped: its host starts it too.
    func testTheHarnessASandboxShowsIsAPickOnceTapped() {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"]
        app.launchEnvironment["MUX_FLEET"] = "1"
        app.launch()
        launched = app
        startNewAgent(app)
        let harness = app.buttons["new-chat-provider"]
        func pick(harness name: String) {
            XCTAssertTrue(harness.waitForExistence(timeout: 5))
            harness.tap()
            app.buttons[name].firstMatch.tap()
        }
        func pick(place: String) {
            app.buttons["new-chat-place"].tap()
            let row = app.buttons["new-chat-place-\(place)"]
            XCTAssertTrue(row.waitForExistence(timeout: 5))
            row.tap()
            XCTAssertTrue(row.waitForNonExistence(timeout: 5))
        }
        pick(harness: "Codex")
        pick(place: "vm/build")
        XCTAssertEqual(harness.value as? String, "Claude")
        pick(place: "desk")
        XCTAssertEqual(harness.value as? String, "Codex")
        pick(place: "vm/build")
        pick(harness: "Claude")
        pick(place: "desk")
        XCTAssertEqual(harness.value as? String, "Claude")
    }

    /// At a large text size the form's name keeps clear of Cancel and the flame, an agent's and a manager's.
    func testANewChatsBarKeepsApartAtLargeText() {
        let app = launch("paired", ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXL"])
        startNewAgent(app)
        let (cancel, kind, flame) = (app.buttons["new-chat-cancel"], app.buttons["new-chat-kind"], app.buttons["new-chat-ephemeral"])
        XCTAssertTrue(kind.waitForExistence(timeout: 5))
        screenshot(app, "new-chat-large")
        kind.tap()
        app.buttons["Manager"].tap()
        XCTAssertTrue(app.buttons["start-manager"].waitForExistence(timeout: 5))
        XCTAssertLessThanOrEqual(cancel.frame.maxX, kind.frame.minX)
        XCTAssertLessThanOrEqual(kind.frame.maxX, flame.frame.minX)
        // Two lines for what the team should do; its choices scroll, so Start stays above the keyboard.
        XCTAssertGreaterThanOrEqual(app.textViews["full-composer"].frame.height, 96)
        XCTAssertTrue(app.buttons["start-manager"].isHittable)
        XCTAssertGreaterThan(cancel.frame.minY, 50)
        screenshot(app, "new-manager-large")
    }

    /// The release checklist is in two teams: it shows beneath each manager;
    /// Managers… adds a third.
    func testAMemberOfTwoManagersShowsBeneathEachAndGainsAManager() {
        let app = launch()
        let rows = app.buttons.matching(identifier: "topic-t-checklist")
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        XCTAssertTrue(beneath(app, rows, count: 2), "beneath each of its two managers")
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
        startNewAgent(app)
        let kind = app.buttons["new-chat-kind"]
        XCTAssertTrue(kind.waitForExistence(timeout: 5))
        kind.tap()
        app.buttons["Manager"].tap()
        // A manager takes files as an agent does, and never goes to the Master.
        XCTAssertTrue(app.buttons["attach"].exists)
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

    /// A file shared from another app joins the manager's request being written, and goes with it;
    /// shared with something else open, it opens a new agent's form.
    func testASharedFileJoinsTheRequestBeingWritten() {
        let app = launch()
        func share(_ name: String) {
            XCUIDevice.shared.system.open(URL(string: "vendetta://mock-share/\(name)")!)
            let ask = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Open"]
            if ask.waitForExistence(timeout: 2) { ask.tap() }
        }
        startNewAgent(app)
        let kind = app.buttons["new-chat-kind"]
        XCTAssertTrue(kind.waitForExistence(timeout: 5))
        kind.tap()
        app.buttons["Manager"].tap()
        newChatText(app).typeText("Ship what the plan says")
        share("plan.txt")
        XCTAssertTrue(app.descendants(matching: .any)["attachment-0"].firstMatch.waitForExistence(timeout: 10))
        XCTAssertEqual(app.textViews["full-composer"].value as? String, "Ship what the plan says")
        screenshot(app, "manager-shared-file")
        app.buttons["start-manager"].tap()
        let title = app.buttons["chat-title"]
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["plan.txt"].firstMatch.waitForExistence(timeout: 10))
        screenshot(app, "manager-started-with-file")
        title.tap()
        app.buttons["Details"].tap()
        let done = app.buttons["Done"]
        XCTAssertTrue(done.waitForExistence(timeout: 5))
        share("notes.txt")
        XCTAssertTrue(done.waitForNonExistence(timeout: 5))
        XCTAssertTrue(kind.waitForExistence(timeout: 5))
        XCTAssertTrue(app.descendants(matching: .any)["attachment-0"].firstMatch.waitForExistence(timeout: 5))
        screenshot(app, "shared-file-new-agent")
    }

    /// Projects another person shares are listed after one's own, each under its owner; New agent on
    /// such a project's screen starts in that one.
    func testAProjectSomeoneSharedStartsAnAgentInTheirs() {
        let app = launch("paired", ["-UITestSharing"])
        startNewAgent(app)
        let project = app.buttons["new-chat-project"]
        XCTAssertTrue(project.waitForExistence(timeout: 5))
        project.tap()
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        search.tap()
        search.typeText("recipes")
        let shared = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Shared by Ana'")).firstMatch
        XCTAssertTrue(shared.waitForExistence(timeout: 5))
        screenshot(app, "new-agent-shared-projects")
        shared.tap()
        XCTAssertEqual(project.value as? String, "recipes")
        let host = app.descendants(matching: .any)["new-chat-place"].firstMatch
        XCTAssertTrue(host.waitForExistence(timeout: 5))
        XCTAssertTrue((host.value as? String ?? "").contains("Ana"), "\(host.value ?? "")")
        screenshot(app, "new-agent-shared-project")
        app.buttons["new-chat-cancel"].tap()
        app.open(URL(string: "vendetta://project/recipes%20%C2%B7%20Ana")!)
        let new = app.buttons["project-new-agent"]
        XCTAssertTrue(new.waitForExistence(timeout: 10))
        screenshot(app, "shared-project")
        new.tap()
        XCTAssertTrue(host.waitForExistence(timeout: 5))
        XCTAssertTrue((host.value as? String ?? "").contains("Ana"), "\(host.value ?? "")")
    }

    func testANewAgentInAProjectStartsThere() {
        let app = launch()
        // A project's header has its own New agent button: shop's, as peak-coach's
        // default place cannot start one. Shop is below vendetta's chats.
        let here = app.buttons["project-new-shop"]
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        XCTAssertTrue(scroll(app) { onScreen(app, here) && here.isHittable })
        here.tap()
        let project = app.buttons["new-chat-project"]
        XCTAssertTrue(project.waitForExistence(timeout: 5))
        XCTAssertEqual(project.value as? String, "shop")
        newChatText(app).typeText("Log today")
        screenshot(app, "new-agent-in-project")
        app.buttons["start-agent"].tap()
        XCTAssertTrue(app.staticTexts["New agent"].waitForExistence(timeout: 10))
    }

    /// The sheet for chosen chats asks in the order the other forms do: the project and its host,
    /// then what it runs on, its default harness by name.
    func testANewManagersSheetAsksWhereBeforeWhatItRunsOn() {
        let app = launch()
        let row = app.buttons["topic-t-media"]
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        app.buttons["home-grouping"].tap()
        let select = app.buttons["Select agents"]
        XCTAssertTrue(select.waitForExistence(timeout: 5))
        select.tap()
        // Tapped by its lower edge, clear of its project's header, which stays at the top, and of the bar over the
        // list's end: either would take the tap.
        let bar = app.staticTexts["selection-count"], header = element(app, "project-fold-shop")
        XCTAssertTrue(bar.waitForExistence(timeout: 5))
        XCTAssertTrue(scroll(app) {
            onScreen(app, row) && row.isHittable && row.frame.maxY < bar.frame.minY && row.frame.maxY - 20 > header.frame.maxY
        })
        row.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 1)).withOffset(CGVector(dx: 0, dy: -10)).tap()
        app.buttons["selection-new-manager"].tap()
        let start = app.buttons["start-manager"]
        XCTAssertTrue(start.waitForExistence(timeout: 5))
        XCTAssertEqual(start.label, "Start the manager in shop")
        app.segmentedControls["new-agent-type"].buttons["Agent"].tap()
        let shop = app.buttons["new-agent-project-shop"]
        XCTAssertTrue(shop.waitForExistence(timeout: 5))
        XCTAssertTrue(shop.label.contains("gpu-box"), "its row says where it starts")
        XCTAssertTrue(shop.label.contains("agents"))
        screenshot(app, "new-agent-sheet")
        let place = app.descendants(matching: .any)["new-agent-place"].firstMatch
        let harness = app.buttons["new-agent-provider"]
        let list = app.collectionViews.containing(NSPredicate(format: "identifier BEGINSWITH 'new-agent-project-'")).firstMatch
        XCTAssertTrue(scroll(app, in: list) { harness.exists && harness.isHittable })
        XCTAssertEqual(harness.value as? String, "Claude")
        XCTAssertGreaterThan(harness.frame.minY, place.frame.minY)
        screenshot(app, "new-agent-sheet-choices")
    }

    /// An agent's window starts another of its project on its own host, not the project's
    /// default; another project picked there starts on its own.
    func testAnotherAgentStartsOnTheHostOfTheOneItWasOpenedFrom() {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"]
        app.launchEnvironment["MUX_GROUPING"] = "projects"
        app.launchEnvironment["MUX_FLEET_WORKER"] = "1"
        app.launch()
        launched = app
        let chat = app.buttons["topic-t-media"]
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        XCTAssertTrue(scroll(app) { onScreen(app, chat) && chat.isHittable })
        chat.tap()
        let title = app.buttons["chat-title"]
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        title.tap()
        app.buttons["Details"].tap()
        let host = app.buttons["agent-info-host"]
        XCTAssertTrue(host.waitForExistence(timeout: 5))
        host.tap()
        let another = app.buttons["New shop agent on desk"]
        XCTAssertTrue(another.waitForExistence(timeout: 5))
        another.tap()
        let place = app.buttons["new-chat-place"]
        XCTAssertTrue(place.waitForExistence(timeout: 5))
        XCTAssertEqual(place.value as? String, "desk")
        app.buttons["new-chat-project"].tap()
        let coach = app.buttons["new-chat-project-peak-coach"]
        XCTAssertTrue(coach.waitForExistence(timeout: 5))
        XCTAssertTrue(coach.label.contains("mac-mini"), "its row says where it starts")
        coach.tap()
        expectation(for: NSPredicate(format: "value == 'mac-mini'"), evaluatedWith: place)
        waitForExpectations(timeout: 5)
        // It cannot start there: Start waits, with why.
        newChatText(app).typeText("Plan a run")
        XCTAssertFalse(app.buttons["start-agent"].isEnabled)
        XCTAssertTrue(app.staticTexts["new-chat-place-note"].exists)
        screenshot(app, "new-agent-other-host")
    }

    /// The phone's places are tabs that stay on screen: Inbox, Tasks, Voice, More; More lists the rest and History opens from it.
    func testTheTabBarStaysAndMoreListsTheRest() {
        let app = launch("paired", ["-homeGrouping", "state"])
        let more = app.tabBars.buttons["More"]
        XCTAssertTrue(more.waitForExistence(timeout: 5))
        XCTAssertTrue(app.tabBars.buttons["Inbox"].exists)
        XCTAssertTrue(app.buttons["new-agent"].exists)
        more.tap()
        for option in ["more-overview", "more-schedules", "more-history", "more-dock-settings"] {
            XCTAssertTrue(app.buttons[option].waitForExistence(timeout: 5), option)
        }
        XCTAssertTrue(app.buttons["more-changes"].exists, "every plugin screen stays one tap away")
        screenshot(app, "more-open")
        app.buttons["more-history"].tap()
        XCTAssertTrue(app.navigationBars["History"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.tabBars.buttons["More"].exists, "the bar stays over History")
        app.tabBars.buttons["Inbox"].tap()
        XCTAssertTrue(app.buttons["home-grouping"].waitForExistence(timeout: 5))
    }

    /// Tasks is a tab with its own screen; Voice talks to Master and leaves the tab where it was.
    func testTasksIsATabAndVoiceStartsVoiceMode() {
        let app = launch("paired", ["-homeGrouping", "state"])
        let tasks = app.tabBars.buttons["Tasks"]
        XCTAssertTrue(tasks.waitForExistence(timeout: 5))
        tasks.tap()
        XCTAssertTrue(app.buttons["tasks-view"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.tabBars.buttons["Voice"].exists)
        app.tabBars.buttons["Inbox"].tap()
        app.tabBars.buttons["Voice"].tap()
        let end = app.buttons["voice-end"].firstMatch
        XCTAssertTrue(end.waitForExistence(timeout: 10), "Voice starts voice mode")
        screenshot(app, "voice-from-the-tab-bar")
        end.tap()
        let inbox = app.tabBars.buttons["Inbox"]
        XCTAssertTrue(inbox.waitForExistence(timeout: 5))
        expectation(for: NSPredicate(format: "isSelected == true"), evaluatedWith: inbox)
        waitForExpectations(timeout: 5) // Voice is an action: the tab stays.
        XCTAssertTrue(app.buttons["home-grouping"].exists)
    }

    /// Settings adds what More lists to the bar, takes places off it and drags them; Reset brings the bar back.
    func testTheBottomBarIsArrangedInSettings() {
        let app = launch("paired", ["-homeGrouping", "state"])
        let bar = app.tabBars.firstMatch
        XCTAssertTrue(app.tabBars.buttons["Tasks"].waitForExistence(timeout: 5))
        func openBar() {
            goTo(app, "Settings")
            let link = app.buttons["bottom-bar"]
            XCTAssertTrue(link.waitForExistence(timeout: 5))
            link.tap()
            XCTAssertTrue(app.navigationBars["Bottom bar"].waitForExistence(timeout: 5))
        }
        func press(_ id: String) {
            let button = app.buttons[id]
            // The list draws only the rows near the screen: looked for from its top.
            if !button.waitForExistence(timeout: 2) || !button.isHittable { app.swipeDown() }
            for _ in 0..<4 where !button.exists || !button.isHittable { app.swipeUp(velocity: .slow) }
            XCTAssertTrue(button.isHittable, id)
            button.tap()
        }
        openBar()
        press("bar-add-overview")
        XCTAssertTrue(app.tabBars.buttons["Overview"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["bar-add-schedules"].isEnabled, "five at most")
        screenshot(app, "bar-settings-full")
        for place in ["Tasks", "Inbox"] {
            press("bar-remove-\(place.lowercased())")
            XCTAssertTrue(app.tabBars.buttons[place].waitForNonExistence(timeout: 5), place)
        }
        press("bar-add-schedules")
        press("bar-add-history")
        XCTAssertTrue(app.tabBars.buttons["History"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.navigationBars["Bottom bar"].exists, "the screen stays as the bar changes under it")
        // History's handle, dragged under More's row.
        app.swipeDown()
        let handles = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Reorder'"))
        XCTAssertTrue(handles.firstMatch.waitForExistence(timeout: 5))
        XCTAssertEqual(handles.count, 5, "only what is on the bar is dragged")
        // Dropped on the lower half of More's row: past the last row the list puts it back.
        let below = handles.element(boundBy: 4).coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.8))
        handles.element(boundBy: 3).coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.5, thenDragTo: below, withVelocity: .slow, thenHoldForDuration: 0.5)
        let history = app.tabBars.buttons["History"], more = app.tabBars.buttons["More"]
        expectation(for: NSPredicate { _, _ in history.frame.minX > more.frame.minX }, evaluatedWith: bar)
        waitForExpectations(timeout: 5)
        screenshot(app, "bar-settings")

        // Each stands on its own tab, and stays there as it opens a screen.
        app.tabBars.buttons["Overview"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["plugin-page-dashboard-overview"].firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(app.tabBars.buttons["Overview"].isSelected)
        screenshot(app, "bar-overview")
        app.tabBars.buttons["Schedules"].tap()
        XCTAssertTrue(app.navigationBars["Schedules"].waitForExistence(timeout: 5))
        screenshot(app, "bar-schedules")
        history.tap()
        XCTAssertTrue(app.navigationBars["History"].waitForExistence(timeout: 5))

        more.tap()
        app.navigationBars["Bottom bar"].buttons.firstMatch.tap()
        app.navigationBars["Settings"].buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["more-tasks"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["more-overview"].exists, "on the bar, so not in More")
        screenshot(app, "bar-more")
        app.buttons["more-tasks"].tap()
        XCTAssertTrue(app.navigationBars["Tasks"].waitForExistence(timeout: 5))
        app.navigationBars["Tasks"].buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["more-inbox"].waitForExistence(timeout: 5))
        app.buttons["more-inbox"].tap()
        XCTAssertTrue(app.buttons["home-grouping"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.tabBars.buttons["Inbox"].isSelected, "marked while it shows")
        XCTAssertEqual(app.tabBars.buttons.count, 5, "in the last one's place, with no More of the system's")
        XCTAssertFalse(history.exists)
        screenshot(app, "bar-inbox-from-more")
        app.tabBars.buttons["More"].tap()
        XCTAssertTrue(app.tabBars.buttons["Inbox"].waitForNonExistence(timeout: 5))
        XCTAssertTrue(history.waitForExistence(timeout: 5))
        openBar()
        press("bar-reset")
        XCTAssertTrue(app.tabBars.buttons["Tasks"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.tabBars.buttons["Inbox"].exists)
        XCTAssertFalse(app.tabBars.buttons["Overview"].exists)
        XCTAssertTrue(app.navigationBars["Bottom bar"].exists, "the screen stays")
        // A chat opens over Inbox, off a full bar, and going back leaves every screen in place.
        press("bar-remove-inbox")
        press("bar-add-overview")
        press("bar-add-schedules")
        app.tabBars.buttons["Overview"].tap()
        let open = app.buttons["Open"].firstMatch
        XCTAssertTrue(open.waitForExistence(timeout: 5))
        open.tap()
        let back = app.buttons["BackButton"].firstMatch
        XCTAssertTrue(back.waitForExistence(timeout: 5))
        back.tap()
        XCTAssertTrue(app.buttons["home-grouping"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.tabBars.buttons["Inbox"].waitForExistence(timeout: 5))
        app.tabBars.buttons["Overview"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["plugin-page-dashboard-overview"].firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(app.tabBars.buttons["Schedules"].waitForExistence(timeout: 5))
        screenshot(app, "bar-after-a-chat")
    }

    /// Calendar and Settings as tabs of their own, and Pins as an action that opens over Inbox.
    func testCalendarSettingsAndPinsWorkFromTheBar() {
        let app = launch("paired", ["-homeGrouping", "state", "-bottomBar", "calendar,pins,command,settings,more"])
        let calendar = app.tabBars.buttons["Calendar"]
        XCTAssertTrue(calendar.waitForExistence(timeout: 10))
        XCTAssertEqual(app.tabBars.buttons.count, 5)
        calendar.tap()
        XCTAssertTrue(app.staticTexts["Calendar"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["tasks-view"].exists, "always the calendar")
        screenshot(app, "bar-calendar")
        app.tabBars.buttons["Settings"].tap()
        XCTAssertTrue(app.buttons["bottom-bar"].waitForExistence(timeout: 5))
        app.buttons["bottom-bar"].tap()
        XCTAssertTrue(app.navigationBars["Bottom bar"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.tabBars.buttons["Settings"].isSelected)
        // Off the bar while it shows, with another in its room, it stays until left.
        app.buttons["bar-remove-settings"].tap()
        XCTAssertTrue(app.buttons["bar-add-inbox"].waitForExistence(timeout: 5))
        app.buttons["bar-add-inbox"].tap()
        XCTAssertTrue(app.buttons["bar-remove-inbox"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.navigationBars["Bottom bar"].exists, "the screen stays as its tab leaves the bar")
        XCTAssertTrue(app.tabBars.buttons["Settings"].isSelected)
        XCTAssertEqual(app.tabBars.buttons.count, 5)
        calendar.tap()
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForNonExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Calendar"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["task-new"].isHittable, "the calendar is drawn, not a blank screen")
        XCTAssertTrue(app.tabBars.buttons["Inbox"].exists)
        app.tabBars.buttons["Pins"].tap()
        XCTAssertTrue(app.navigationBars["Pinned projects"].waitForExistence(timeout: 5))
        screenshot(app, "bar-pins")
    }

    /// The title's menu groups the list by state or by project.
    func testTheGroupingSwitchChangesTheList() {
        // No `-homeGrouping`: an argument outranks what the menu stores. Whichever it starts on, it goes there and back.
        let app = launch()
        let grouping = app.buttons["home-grouping"]
        XCTAssertTrue(grouping.waitForExistence(timeout: 5))
        let start = grouping.value as? String ?? ""
        for menu in start == "By state" ? ["By project", "By state"] : ["By state", "By project"] {
            grouping.tap()
            app.buttons[menu].tap()
            let byState = app.buttons["state-needs_you"], byProject = app.buttons["project-new-vendetta"]
            XCTAssertTrue((menu == "By state" ? byState : byProject).waitForExistence(timeout: 5), menu)
            XCTAssertTrue((menu == "By state" ? byProject : byState).waitForNonExistence(timeout: 5), menu)
        }
    }

    /// A section's label takes a tap a little past its words, though not the row's lines under it.
    func testASectionsLabelFoldsFromJustPastIt() {
        for size in ["compact", "regular"] {
            let app = launch("paired", ["-homeGrouping", "state", "-rowSize", size])
            let label = app.buttons["state-needs_you"], row = app.buttons["topic-t-question"]
            XCTAssertTrue(row.waitForExistence(timeout: 10))
            XCTAssertGreaterThan(label.frame.height, size == "compact" ? 34.9 : 42.9)
            label.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 1)).withOffset(CGVector(dx: 0, dy: -2)).tap()
            XCTAssertTrue(row.waitForNonExistence(timeout: 5), "\(size): the label took the tap")
            XCTAssertTrue(label.exists)
            XCTAssertGreaterThan(label.frame.height, 43.9, "\(size), folded")
            label.tap()
            XCTAssertTrue(row.waitForExistence(timeout: 5))
            row.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0)).withOffset(CGVector(dx: 0, dy: 14)).tap()
            XCTAssertTrue(app.buttons["BackButton"].waitForExistence(timeout: 5), "\(size): the row's title opens its chat")
        }
    }

    /// A chat a notice opens at launch covers the tabs, and Back brings them back.
    func testTheTabsComeBackAfterAChatOpenedAtLaunch() {
        let app = launch()
        app.open(URL(string: "vendetta://mock-push-tap/t-question")!)
        let back = app.buttons["BackButton"].firstMatch, inbox = app.tabBars.buttons["Inbox"]
        XCTAssertTrue(back.waitForExistence(timeout: 10))
        let away = NSPredicate { _, _ in !inbox.exists || !inbox.isHittable }
        expectation(for: away, evaluatedWith: nil)
        waitForExpectations(timeout: 5)
        // The keeper's last look is over 2.1 s after the chat opened: the tabs stay away until then.
        let returned = expectation(for: NSPredicate { _, _ in inbox.exists && inbox.isHittable }, evaluatedWith: nil)
        returned.isInverted = true
        wait(for: [returned], timeout: 3)
        back.tap()
        expectation(for: NSPredicate { _, _ in inbox.exists && inbox.isHittable }, evaluatedWith: nil)
        waitForExpectations(timeout: 5)
    }

    /// A project's heading in the list: its tasks and schedules a tap away, everything else in its menu.
    func testAProjectsHeadingLeadsToItsTasksAndSchedules() {
        let app = launch()
        let tasks = app.buttons["project-tasks-vendetta"]
        XCTAssertTrue(tasks.waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["project-schedules-vendetta"].exists)
        // Frames come back a rounding error off.
        XCTAssertGreaterThan(tasks.frame.height, 43.9)
        screenshot(app, "project-heading")
        app.buttons["project-menu-vendetta"].tap()
        XCTAssertTrue(app.buttons["Project schedules"].waitForExistence(timeout: 5))
        app.buttons["Open project"].tap()
        XCTAssertTrue(app.buttons["project-pin"].waitForExistence(timeout: 5), "Pin is a button of its own")
        app.buttons["project-pin"].tap()
        expectation(for: NSPredicate(format: "label == 'Unpin project'"), evaluatedWith: app.buttons["project-pin"])
        waitForExpectations(timeout: 5)
    }

    /// A project's screen: new agent in its bar, its tasks and schedules as rows.
    func testAProjectScreenHasItsAgentsTasksAndSchedules() {
        let app = launch()
        let bar = app.tabBars.buttons["More"]
        XCTAssertTrue(bar.waitForExistence(timeout: 5))
        // The header opens its project, a screen or more down the list.
        // Its name, clear of the tab bar, tapped where it shows: on the hosted simulator the
        // header's button reads unhittable even mid-screen.
        let coach = app.staticTexts["project-peak-coach"]
        XCTAssertTrue(scroll(app) { onScreen(app, coach) && coach.frame.maxY < bar.frame.minY })
        coach.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        XCTAssertTrue(app.buttons["project-new-agent"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["project-tasks"].exists)
        XCTAssertTrue(app.buttons["project-schedules"].exists)
        screenshot(app, "project")
        app.buttons["project-new-agent"].tap()
        let project = app.buttons["new-chat-project"]
        XCTAssertTrue(project.waitForExistence(timeout: 5))
        XCTAssertEqual(project.value as? String, "peak-coach")
    }

    /// A search on a project's screen shows a match inside a folded team, which folds again once the search clears.
    func testAProjectsSearchOpensAFoldedTeam() {
        let app = launch("paired", ["-foldedTeams", "t-lead"])
        XCTAssertTrue(app.buttons["topic-master"].waitForExistence(timeout: 5))
        app.staticTexts["project-vendetta"].tap()
        XCTAssertTrue(app.buttons["project-new-agent"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["topic-t-lead"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["topic-t-running"].exists)
        let search = app.searchFields.firstMatch
        if !search.waitForExistence(timeout: 2) { app.swipeDown() }
        search.tap()
        search.typeText("flaky")
        XCTAssertTrue(app.buttons["topic-t-running"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["topic-t-lead"].exists)
        screenshot(app, "project-search-folded")
        search.buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["topic-t-running"].waitForNonExistence(timeout: 5))
    }

    /// The title opens the chat's menu: the whole title first, however little of it the bar shows, then Details.
    func testTheTitleOpensAMenuThatBeginsWithTheWholeTitle() {
        let app = launch()
        app.launchEnvironment["MUX_LONG_TITLE"] = "1"
        app.launch()
        openChat(app, "topic-t-grocery")
        let title = app.buttons["chat-title"]
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        XCTAssertGreaterThanOrEqual(title.frame.height, 44)
        title.tap()
        let whole = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Plan the groceries for the whole of next week'")).allElementsBoundByIndex
        let details = app.buttons["Details"]
        XCTAssertTrue(details.waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Copy title"].exists)
        XCTAssertTrue(whole.contains { $0.exists && $0.frame.maxY <= details.frame.minY && $0.frame.height > 30 }, "over its lines, above Details")
        screenshot(app, "title-menu")
        details.tap()
        XCTAssertTrue(app.buttons["Done"].waitForExistence(timeout: 5))
    }

    func testAManagersTeamModelAndEffortChangeFromItsChat() {
        let app = launch()
        openChat(app, "topic-t-lead")
        app.buttons["chat-title"].tap()
        // The menu is longer than the screen.
        let choices = app.buttons["chat-team-choices"]
        XCTAssertTrue(app.buttons["chat-interrupt"].waitForExistence(timeout: 5))
        let low = app.coordinate(withNormalizedOffset: CGVector(dx: 0.6, dy: 0.55))
        for _ in 0..<5 where !choices.exists || !choices.isHittable {
            low.press(forDuration: 0.05, thenDragTo: low.withOffset(CGVector(dx: 0, dy: -260)), withVelocity: .slow, thenHoldForDuration: 0.2)
        }
        choices.tap()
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

    /// A manager's "needs you" on its card takes a tap well past its words, up to the card's own margin.
    func testACardsTeamTakesATapPastItsWords() {
        let app = launch()
        goTo(app, "more-overview")
        let working = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Working'")).firstMatch
        XCTAssertTrue(working.waitForExistence(timeout: 10))
        working.tap()
        let team = app.buttons.matching(NSPredicate(format: "label CONTAINS '. Show the team of'")).firstMatch
        XCTAssertTrue(team.waitForExistence(timeout: 5))
        let tree = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'tree-'")).firstMatch
        XCTAssertGreaterThan(tree.frame.height, 43.9)
        XCTAssertGreaterThan(team.frame.height, 43.9)
        team.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 1)).withOffset(CGVector(dx: 0, dy: -3)).tap()
        // It narrows the page to the team, which the page remembers, and opens no chat.
        let clear = app.buttons["filters-clear"]
        XCTAssertTrue(clear.waitForExistence(timeout: 5))
        clear.tap()
        XCTAssertTrue(clear.waitForNonExistence(timeout: 5))
    }

    /// A card's "Read more" and its team, one over the other, each take a tap on room of their own.
    func testACardsLinkAndTeamShareNoRoom() {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"]
        app.launchEnvironment["MUX_FLEET"] = "1"
        app.launch()
        goTo(app, "more-overview")
        let working = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Working'")).firstMatch
        XCTAssertTrue(working.waitForExistence(timeout: 10))
        working.tap()
        for name in ["Read more", "Show less"] {
            let link = app.buttons[name].firstMatch
            XCTAssertTrue(link.waitForExistence(timeout: 5), name)
            let team = app.buttons.matching(NSPredicate(format: "label ENDSWITH 'Show the team of Release lead'")).firstMatch
            XCTAssertTrue(team.exists)
            XCTAssertLessThanOrEqual(link.frame.maxY, team.frame.minY + 0.5, name)
            XCTAssertGreaterThan(link.frame.height, 43.9, name)
            XCTAssertGreaterThan(team.frame.height, 43.9, name)
            // The lowest of the link's room is still the link's.
            link.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 1)).withOffset(CGVector(dx: 0, dy: -2)).tap()
        }
        XCTAssertTrue(app.buttons["Read more"].firstMatch.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["filters-clear"].exists)
    }

    /// On the Overview, Allow stands only beside all it allows: a longer request offers Show all first.
    func testAnOverviewCardAllowsOnlyWhatItShows() {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"]
        app.launchEnvironment["MUX_APPROVAL"] = "long"
        app.launch()
        goTo(app, "more-overview")
        let whole = app.buttons["Show all"], allow = app.buttons["Allow once"], deny = app.buttons["Deny"]
        XCTAssertTrue(whole.waitForExistence(timeout: 10))
        XCTAssertEqual(app.buttons.matching(NSPredicate(format: "label == 'Show all'")).count, 1)
        XCTAssertFalse(allow.exists)
        XCTAssertTrue(deny.exists)
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: whole)
        waitForExpectations(timeout: 5)
        whole.tap()
        XCTAssertTrue(allow.waitForExistence(timeout: 5))
        XCTAssertFalse(whole.exists)
        XCTAssertTrue(deny.exists)
        app.buttons["Show less"].tap()
        XCTAssertTrue(whole.waitForExistence(timeout: 5))
        XCTAssertFalse(allow.exists)
    }

    /// A project's vendetta.toml is one row: what it waits for, and its details with Untrust.
    func testAProjectsFileOpensItsDetails() {
        let app = launch()
        XCTAssertTrue(app.tabBars.buttons["More"].waitForExistence(timeout: 5))
        app.open(URL(string: "vendetta://project/shop")!)
        let file = app.buttons["project-file"]
        XCTAssertTrue(file.waitForExistence(timeout: 10))
        XCTAssertTrue(file.label.contains("to approve"), file.label)
        XCTAssertTrue(app.buttons["approve-agent-reviews"].exists, "on the agent's own row")
        file.tap()
        XCTAssertTrue(app.buttons["approve-schedule-weekly-digest"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["file-info-untrust"].exists)
        screenshot(app, "project-file")
    }

    func testTheOverviewShowsLanesAndMovesBetweenThem() {
        let app = launch()
        goTo(app, "more-overview")
        XCTAssertTrue(app.otherElements["plugin-page-dashboard-overview"].waitForExistence(timeout: 10))
        // Something needs the owner, so a phone opens on Needs you.
        XCTAssertTrue(app.buttons["lane-tab-needs"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["lane-tab-needs"].isSelected)
        app.buttons["lane-tab-working"].tap()
        XCTAssertTrue(element(app, "card-conv-t-lead").waitForExistence(timeout: 5))
        // Fix flaky tests is muted: hidden under Hide muted, shown under Show muted. The
        // filter is kept between launches, so each is picked here.
        func muted(_ choice: String) {
            app.buttons["ui-filter"].tap()
            XCTAssertTrue(app.buttons[choice].waitForExistence(timeout: 5))
            app.buttons[choice].tap()
            screenshot(app, "overview-filter")
            app.buttons["Done"].tap()
        }
        muted("Hide muted")
        XCTAssertTrue(element(app, "card-conv-t-running").waitForNonExistence(timeout: 5))
        muted("Show muted")
        XCTAssertTrue(element(app, "card-conv-t-running").waitForExistence(timeout: 5))
        screenshot(app, "dashboard-working")
        muted("Hide muted")
        // Projects sits in the phone's bar.
        app.buttons["ui-button-projects_btn"].tap()
        XCTAssertTrue(element(app, "ui-row-project:vendetta").waitForExistence(timeout: 5))
        screenshot(app, "projects")
    }

    func testSearchFindsMessages() {
        let app = launch()
        // The list's header opens the one search over chats, projects, and messages.
        let search = app.buttons["home-search"]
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
        goTo(app, "Tasks")
        // What is late or due today, then the rest by project: a row is a button that reads its title and due date.
        let passport = app.buttons["task-task-passport"]
        XCTAssertTrue(passport.waitForExistence(timeout: 5))
        XCTAssertTrue(passport.label.hasPrefix("Renew passport"), passport.label)
        XCTAssertTrue(passport.label.contains("Due"), passport.label)
        XCTAssertTrue(app.staticTexts["Overdue"].exists)
        XCTAssertTrue(app.staticTexts["Personal"].exists)
        screenshot(app, "tasks")
    }

    func testTasksAreTickedReopenedAndCreated() {
        let app = launch()
        goTo(app, "Tasks")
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

    func testUncertainScheduleRunsWaitForACheck() {
        let app = launch()
        goTo(app, "more-schedules")
        let weekly = app.buttons["schedule-weekly-report"]
        XCTAssertTrue(weekly.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Paused"].exists)
        weekly.tap()
        XCTAssertFalse(app.buttons["Run now"].isEnabled, "blocked until its last run is checked")
        app.buttons["I checked it"].tap()
        app.buttons["Start again"].tap()
        let run = app.buttons["Run now"]
        XCTAssertTrue(run.waitForExistence(timeout: 5))
        XCTAssertTrue(run.isEnabled)
        run.tap()
        app.sheets.buttons["Run now"].tap()
        // The mock's run outcome is uncertain: the schedule pauses again.
        XCTAssertTrue(app.staticTexts["Paused: check the last run"].waitForExistence(timeout: 5))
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
        XCTAssertTrue(app.tabBars.buttons["More"].waitForExistence(timeout: 5), "back on the home list")
        // The home list keeps where it was scrolled to: back to its top, where the Master is.
        toTop(app, app.collectionViews.firstMatch)
    }

    /// The paired mock with a long chat of tall replies, `t-long` (`MUX_LONG_CHAT`), its newest "Status 59",
    /// and the chat's frame probe (`MUX_FRAME_PROBE`).
    func launchLongChat(shape: String = "", _ extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"] + extra
        // By state leaves out a muted agent, whose chat one of the tests opens too.
        app.launchEnvironment["MUX_GROUPING"] = "projects"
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

    /// The chat's frame probe (`PerfProbe.frames`): "away committed N shown M most X".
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
        XCTAssertTrue(app.buttons["chat-title"].waitForExistence(timeout: 5))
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
        for _ in 0..<12 where !onScreen(app, photo) { app.swipeDown() }
        XCTAssertTrue(onScreen(app, photo), "scrolled up to the photo")
        let place = settled(photo)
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

    /// A chat's menus stay as they opened, and where they were scrolled to, while its agent works.
    func testTheTitlesMenuKeepsItsPlaceWhileItsAgentWorks() {
        let app = openWorkingChat("UICTContentSizeCategoryAccessibilityM")
        XCTAssertTrue(app.buttons["Details"].waitForExistence(timeout: 5))
        keepsItsPlace(app, last: app.buttons["chat-delete"], by: -260)
        screenshot(app, "title-menu-end")
    }

    func testTheModelMenuKeepsItsPlaceWhileItsAgentWorks() {
        let app = openWorkingChat("UICTContentSizeCategoryAccessibilityXXXL")
        let details = app.buttons["Details"], pick = app.buttons["usage-model"]
        XCTAssertTrue(details.waitForExistence(timeout: 5))
        details.tap()
        XCTAssertTrue(pick.waitForExistence(timeout: 10))
        for _ in 0..<4 where !pick.isHittable { app.swipeUp(velocity: .slow) }
        // Under the sheet's bar, which would take the tap, it reads hittable too.
        let under = app.buttons["Done"].frame.maxY + 8 - settled(pick)
        if under > 0 {
            let low = app.coordinate(withNormalizedOffset: CGVector(dx: 0.6, dy: 0.6))
            low.press(forDuration: 0.05, thenDragTo: low.withOffset(CGVector(dx: 0, dy: under + 20)), withVelocity: .slow, thenHoldForDuration: 0.2)
        }
        pick.tap()
        XCTAssertTrue(app.buttons["Other…"].waitForExistence(timeout: 5))
        keepsItsPlace(app, last: app.buttons["Other…"], by: -150)
    }

    /// The menu of a chat whose agent works, in type so large that no menu fits the screen.
    private func openWorkingChat(_ category: String) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired", "-UIPreferredContentSizeCategoryName", category]
        app.launchEnvironment["MUX_GROUPING"] = "projects"
        app.launchEnvironment["MUX_ARRIVALS"] = "t-lead"
        app.launchEnvironment["MUX_ARRIVALS_MS"] = "300"
        app.launch()
        launched = app
        let row = app.buttons["topic-t-lead"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        XCTAssertTrue(app.buttons["chat-title"].waitForExistence(timeout: 10))
        app.buttons["chat-title"].tap()
        return app
    }

    private func keepsItsPlace(_ app: XCUIApplication, last: XCUIElement, by: CGFloat) {
        let low = app.coordinate(withNormalizedOffset: CGVector(dx: 0.6, dy: 0.55))
        for _ in 0..<8 where !last.exists || !last.isHittable {
            low.press(forDuration: 0.05, thenDragTo: low.withOffset(CGVector(dx: 0, dy: by)), withVelocity: .fast, thenHoldForDuration: 0)
        }
        XCTAssertTrue(last.isHittable, "scrolled to its end")
        let place = settled(last)
        for _ in 0..<6 {
            Thread.sleep(forTimeInterval: 0.5)
            XCTAssertTrue(last.isHittable, "still at its end")
            XCTAssertEqual(last.frame.minY, place, accuracy: 2, "it stays where it was scrolled")
        }
    }

    /// Holding a link in a message shows the link's own menu, wherever the link sits; holding
    /// other words shows the message's. The screenshots show what lifts, in light and dark mode.
    func testHoldingALinkInAMessage() {
        for mode in ["light", "dark"] {
            // The app's own setting: set through `XCUIDevice.appearance`, the hosted simulator stayed light.
            let app = launchLongChat(shape: "links", ["-appearance", mode])
            openChat(app, "topic-t-long")
            /// Holds the text starting with `words`, `dx` and `dy` into it, and closes the menu again.
            func hold(_ words: String, dx: CGFloat = 24, dy: CGFloat = 10, link: Bool, _ shot: String) {
                let text = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", words)).firstMatch
                XCTAssertTrue(text.waitForExistence(timeout: 10), words)
                text.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: dx, dy: dy)).press(forDuration: 1)
                let own = app.buttons[link ? "Open" : "Reply"]
                XCTAssertTrue(own.waitForExistence(timeout: 5), "\(words): its menu")
                XCTAssertFalse(app.buttons[link ? "Reply" : "Open"].exists, "\(words): only its menu")
                screenshot(app, "held-\(shot)-\(mode)")
                app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.97)).tap()
                XCTAssertTrue(own.waitForNonExistence(timeout: 5), "\(words): its menu closes")
            }
            XCTAssertTrue(app.staticTexts["Checklist for the release day"].waitForExistence(timeout: 10))
            XCTAssertEqual(isDark(app.screenshot()), mode == "dark", "the chat is \(mode)")
            hold("Release notes", link: true, "link")
            // On its second line.
            hold("Before the build", dy: 32, link: true, "wrapped-link")
            hold("Checklist", link: true, "list-link")
            hold("Run 12", link: true, "table-link")
            hold("Nothing else", link: false, "message")
        }
    }

    /// Whether a screen is dark on average.
    func isDark(_ screen: XCUIScreenshot) -> Bool {
        guard let image = screen.image.cgImage, let context = CGContext(
            data: nil, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceGray(),
            bitmapInfo: CGImageAlphaInfo.none.rawValue)
        else {
            XCTFail("the screenshot is not drawn")
            return false
        }
        context.interpolationQuality = .medium
        context.draw(image, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        return context.data.map { $0.load(as: UInt8.self) < 128 } ?? false
    }

    /// Where `element` comes to rest once a scroll's deceleration ends.
    func settled(_ element: XCUIElement) -> CGFloat {
        var last = element.frame.minY
        for _ in 0..<20 {
            Thread.sleep(forTimeInterval: 0.25)
            let now = element.frame.minY
            if abs(now - last) < 0.5 { return now }
            last = now
        }
        return last
    }
}
