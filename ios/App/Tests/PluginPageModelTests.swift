import VendettaKit
import XCTest

@testable import Vendetta

/// The dashboard plugin's Overview page against the mock worker with six
/// more agents: the nav entry, lanes, filters, team badges, patches, and
/// cards answered in place collapsing out of Needs you until the page moves them.
extension AppModelTests {
    static let overviewKey = AppModel.uiKey("dashboard", "overview")

    func pageModel() async throws -> AppModel {
        MockSocket.extraAgents = 6
        MockSocket.extraStates = [:]
        UserDefaults.standard.removeObject(forKey: "ui:\(Self.overviewKey)")
        addTeardownBlock { @MainActor in
            UserDefaults.standard.removeObject(forKey: "ui:\(Self.overviewKey)")
            MockSocket.extraAgents = 0
            MockSocket.extraStates = [:]
            MockSocket.teams["t-x2"] = nil
            MockSocket.uiSent = [:]
            MockSocket.uiOwner = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.openUiPage("dashboard", "overview")
        _ = await wait { model.uiPages[Self.overviewKey]?.data != nil }
        await model.refreshColors()
        XCTAssertNotNil(model.uiPages[Self.overviewKey]?.data)
        return model
    }

    func page(_ model: AppModel) throws -> UiPage { try XCTUnwrap(model.uiPages[Self.overviewKey]?.data) }

    /// The lane a card is in, as the page lists it.
    /// What the mock's plugin pages and this card stood at, for a failure to say.
    func uiState(_ card: String, _ model: AppModel) -> String {
        "lane \(lane(of: card, model) ?? "none"), rev \(model.uiPages[Self.overviewKey]?.data.map { "\($0.rev)" } ?? "none"), "
            + "owner \(MockSocket.uiOwner == nil ? "none" : "set"), pending \(MockSocket.uiPending), "
            + "sent \(MockSocket.uiSent.keys.sorted()), states \(MockSocket.extraStates)"
    }

    func lane(of card: String, _ model: AppModel) -> String? {
        guard let page = model.uiPages[Self.overviewKey]?.data else { return nil }
        return ["needs", "working", "ready", "ended"].first { page.nodes["lane:\($0)"]?.strings("children").contains("agent:\(card)") == true }
    }

    func testTheNavEntryOpensTheOverviewAsTheWideHome() async throws {
        let model = try await pageModel()
        let nav = model.uiSlot("nav")
        // The diff plugin's Changes follows it, then the forges plugin's Issues, as the real plugins order them.
        XCTAssertEqual(nav.map(\.label), ["Overview", "Changes", "Issues"])
        XCTAssertEqual(nav.first?.on, .page("overview"))
        let page = try page(model), needing = page.nodes["lane:needs"]?.strings("children") ?? []
        XCTAssertEqual(nav.first?.badge, needing.count { page.nodes[$0]?["only"] == .null }, "the agents needing the owner, muted ones left out")
        XCTAssertGreaterThan(nav.first?.badge ?? 0, 0)
        XCTAssertEqual(model.uiHome?.name, "overview")
        model.run(try XCTUnwrap(nav.first))
        XCTAssertEqual(model.current, .plugin(plugin: "dashboard", page: "overview"))
        XCTAssertEqual(Route(path: "p/dashboard/overview"), .plugin(plugin: "dashboard", page: "overview"))
    }

    func testThePageHasEveryAgentInItsLaneAndFiltersNarrowThem() async throws {
        let model = try await pageModel()
        XCTAssertEqual(lane(of: "conv-t-approval", model), "needs")
        XCTAssertEqual(lane(of: "conv-t-x0", model), "needs", "a question")
        XCTAssertEqual(lane(of: "conv-t-x1", model), "needs", "a permission dialog")
        XCTAssertEqual(lane(of: "conv-t-running", model), "working")
        for key in ["conv-t-x2", "conv-t-x3", "conv-t-x4", "conv-t-x5"] { XCTAssertEqual(lane(of: key, model), "working", key) }
        // Idle while Fix flaky tests, its member, runs: Team working, in Working.
        XCTAssertEqual(lane(of: "conv-t-lead", model), "working")
        XCTAssertEqual(model.listing.topics["t-lead"]?.state, .teamWorking)
        XCTAssertEqual(lane(of: "conv-t-coach", model), "ready")
        XCTAssertEqual(lane(of: "conv-docs", model), "ended")
        let page = try page(model)
        XCTAssertEqual(page.nodes["lanes"]?["open"], "lane:needs")
        // What a card shows comes with its agent.
        let running = try XCTUnwrap(page.agents["agent:conv-t-running"])
        XCTAssertEqual(running.todo, WireTodoProgress(done: 1, total: 3))
        XCTAssertEqual(model.feed("t-running").strip?.state, .running, "its line is what it is doing")
        XCTAssertNotNil(model.projectColor("vendetta"), "colours come with the overview")
        // Its notices and next run name their project, as the plugin sends them.
        XCTAssertEqual(page.nodes["notice:schedule:weekly-report"]?["project"]["name"], "vendetta")
        XCTAssertEqual(page.nodes["notice:schedule:weekly-report"]?["kicker"], "Paused")
        XCTAssertEqual(page.nodes["strip:next"]?["spans"].array?.contains { $0["text"] == "dot" }, true)

        // Filters and search narrow every lane, through the kit.
        let atlas = page.layouts(UiFilter(facets: ["project": ["atlas-api"]])).wide
        let cards = page.agents.keys.filter { !atlas.hidden.contains($0) }
        XCTAssertFalse(cards.isEmpty)
        XCTAssertTrue(cards.allSatisfy { page.agents[$0]?.project == "atlas-api" })
        XCTAssertEqual(atlas.counts["lane:needs"], cards.filter { lane(of: String($0.dropFirst(6)), model) == "needs" }.count)
        // Fix flaky tests (t-running) is muted: hidden by default, its card and its tree copy shown with Show muted.
        let showMuted = UiFilter(facets: ["muted": ["show"]])
        let search = page.layouts(UiFilter(facets: showMuted.facets, query: "scheduler")).wide
        XCTAssertEqual(
            Set(page.agents.keys.filter { !search.hidden.contains($0) }),
            ["agent:conv-t-running", "team:conv-t-lead:conv-t-running"])
        let defaultVis = page.layouts(UiFilter()).wide
        XCTAssertTrue(defaultVis.hidden.contains("agent:conv-t-running"))
        XCTAssertTrue(defaultVis.hidden.contains("team:conv-t-lead:conv-t-running"))
        XCTAssertFalse(defaultVis.hidden.contains("team:conv-t-lead:conv-t-approval"), "unmuted members stay in the tree")
        XCTAssertEqual(defaultVis.trees["agent:conv-t-lead"]?.shown, true)
        let shown = page.layouts(showMuted).wide
        XCTAssertFalse(shown.hidden.contains("agent:conv-t-running"))
        XCTAssertFalse(shown.hidden.contains("team:conv-t-lead:conv-t-running"))
        XCTAssertEqual(shown.trees["agent:conv-t-lead"]?.working, 1)
        model.setUiFilter("dashboard", "overview", UiFilter(facets: ["level": ["top"]]))
        model.pruneUiFilter("dashboard", "overview", known: ["muted", "project", "provider", "team"])
        XCTAssertEqual(model.uiFilter("dashboard", "overview"), UiFilter())
    }

    /// A phone's Overview has no header of its own: Projects goes in the bar, New agent (wide only) does not.
    func testAPhonesOverviewBarOpensProjects() async throws {
        let model = try await pageModel()
        let page = try page(model)
        let head = try XCTUnwrap(page.layouts(UiFilter()).narrow.header.flatMap { page.nodes[$0] })
        XCTAssertNotNil(page.layouts(UiFilter()).wide.lanes)
        XCTAssertEqual(PhoneHeader.buttons(page, head, page.layouts(UiFilter()).narrow), ["projects_btn"])
        model.follow(try XCTUnwrap(UiOn(page.nodes["projects_btn"]?["on"] ?? .null)), plugin: "dashboard")
        XCTAssertEqual(model.current, .plugin(plugin: "dashboard", page: "projects"))
    }

    /// A card's line and its Read more come from the same reply: the overview's peek follows the chat.
    func testACardsPeekIsItsChatsNewestReply() async throws {
        let model = try await pageModel()
        let coach = try XCTUnwrap(try page(model).agents["agent:conv-t-coach"])
        let newest = try XCTUnwrap(model.state.messages["t-coach"]?.last { $0.from == .agent && $0.kind == .text && !$0.text.isEmpty })
        XCTAssertEqual(coach.peek?.last { !$0.owner }?.text, newest.text)
        // A reply sent later moves both.
        model.send(text: "Overhead press: 40 kg × 8", topic: "t-coach")
        let moved = await wait {
            (try? self.page(model).agents["agent:conv-t-coach"]?.peek?.last { !$0.owner }?.text) == "Logged: **Overhead press: 40 kg × 8**. Rest 90 seconds; I'll ping you when it's time."
        }
        XCTAssertTrue(moved, "the peek follows the coach's reply")
    }

    func testACardSaysItsChatsTeamAndShowTeamNarrowsToTheWholeTeam() async throws {
        let model = try await pageModel()
        let words = try XCTUnwrap(model.feed("t-x2").words.team?.text)
        XCTAssertTrue(words.contains("of 3"), words)
        let manager = try XCTUnwrap(model.listing.topics["t-x2"]?.title)
        XCTAssertEqual(model.feed("t-x4").place.last, PlacePart(kind: .manager, text: "under \(manager)"))
        XCTAssertNil(model.feed("t-coach").words.team)
        // The manager's card carries the plugin's Show team, a filter on the team facet.
        let page = try page(model)
        let action = try XCTUnwrap(page.nodes["agent:conv-t-x2"]?["actions"][0])
        guard case .filter(let picks)? = UiOn(action["on"]) else { return XCTFail("Show team filters") }
        let filter = UiFilter().setting(picks)
        model.setUiFilter("dashboard", "overview", filter)
        XCTAssertEqual(model.uiFilter("dashboard", "overview").picked("team"), ["conv-t-x2"])
        let team = page.layouts(filter).wide
        XCTAssertEqual(
            Set(page.agents.keys.filter { $0.hasPrefix("agent:") && !team.hidden.contains($0) }),
            ["agent:conv-t-x2", "agent:conv-t-x3", "agent:conv-t-x4", "agent:conv-t-x5"], "the team's lane cards")
        // It combines with search.
        let none = page.layouts(UiFilter(facets: filter.facets, query: "scheduler")).wide
        XCTAssertTrue(page.agents.keys.allSatisfy(none.hidden.contains))
    }

    /// A chat put away leaves the lanes, the counts and the badge, behind a line that shows it;
    /// a snoozed one is back by itself when its time comes.
    func testAChatPutAwayLeavesTheOverviewUntilAskedForOrAwake() async throws {
        let model = try await pageModel()
        addTeardownBlock { @MainActor in
            MockSocket.snoozed = [:]
            MockSocket.settledChats = []
        }
        func shows(_ card: String, _ filter: UiFilter = UiFilter()) -> Bool {
            (try? self.page(model).layouts(filter).narrow.hidden.contains("agent:\(card)")) == false
        }
        func line(_ filter: UiFilter = UiFilter()) -> String? {
            guard let page = try? page(model) else { return nil }
            let layout = page.layouts(filter).narrow
            return layout.hidden.contains("away:line") ? nil : page.node("away:line", in: layout)["title"].string
        }
        func pressed(_ filter: UiFilter) throws -> UiFilter {
            let page = try page(model)
            guard case .filter(let picks)? = page.read("away:line", in: page.layouts(filter).narrow).on else {
                XCTFail("the line filters")
                return filter
            }
            return filter.setting(picks)
        }
        XCTAssertTrue(shows("conv-t-x0"))
        XCTAssertNil(line())
        let badge = try XCTUnwrap(model.uiSlot("nav").first?.badge)

        await model.setSettled(topic: "t-coach", true)
        let settled = await wait { !shows("conv-t-coach") }
        XCTAssertTrue(settled, "settled, it leaves Ready")
        XCTAssertEqual(line(), "Show 1 settled chat")
        XCTAssertNil(line(UiFilter(facets: ["project": ["shop"]])), "none of the cards the filter leaves is put away")
        let until = Date().timeIntervalSince1970 * 1000 + 2500
        await model.setSnoozed(topic: "t-x0", until: Date(timeIntervalSince1970: until / 1000))
        let snoozed = await wait { !shows("conv-t-x0") }
        XCTAssertTrue(snoozed, "snoozed, it leaves Needs you")
        XCTAssertEqual(line(), "Show 1 snoozed and 1 settled chats")
        let counted = await wait { model.uiSlot("nav").first?.badge == badge - 1 }
        XCTAssertTrue(counted, "the badge counts the others")

        let shown = try pressed(UiFilter())
        XCTAssertTrue(shows("conv-t-coach", shown) && shows("conv-t-x0", shown))
        XCTAssertEqual(line(shown), "Hide 1 snoozed and 1 settled chats")
        XCTAssertEqual(try pressed(shown), UiFilter())

        let awake = await wait(8) { shows("conv-t-x0") }
        XCTAssertTrue(awake, "back when its snooze ends")
        XCTAssertGreaterThanOrEqual(Date().timeIntervalSince1970 * 1000, until)
        XCTAssertEqual(line(), "Show 1 settled chat")
        let whole = await wait { model.uiSlot("nav").first?.badge == badge }
        XCTAssertTrue(whole)
    }

    /// The bar and its sheet leave out what the page's own rows pick, and Clear keeps it.
    func testALineIsNoFilterOfTheBars() {
        let line = UiFacet(["id": "away", "label": "Put away", "style": "line", "options": [["value": "show", "label": "Shown"]]])
        let menu = UiFacet(["id": "project", "label": "Project", "style": "menu", "options": []])
        XCTAssertTrue(line.keeps)
        XCTAssertFalse(menu.keeps)
        XCTAssertFalse(UiFacet.barOnPhone([line, menu]))
    }

    func testAnAnsweredQuestionCollapsesOutOfNeedsYouAndMovesToWorking() async throws {
        let model = try await pageModel()
        let asking = try XCTUnwrap(try page(model).agents["agent:conv-t-x0"])
        guard case .options(let message, _, let options)? = model.cardAnswer(asking) else {
            return XCTFail("one question answers in place")
        }
        XCTAssertEqual(options.count, 3)
        XCTAssertTrue(options[0].recommended, "the recommended first")
        // The press: sent, collapsed, then in Working once the page's patch says so.
        let rev = try page(model).rev
        await model.answer("conv-t-x0", options[0].button, on: message)
        XCTAssertNotNil(model.answered["conv-t-x0"])
        let moved = await wait { self.lane(of: "conv-t-x0", model) == "working" && model.answered["conv-t-x0"] == nil }
        XCTAssertTrue(moved, "in Working once the page says so: \(uiState("conv-t-x0", model))")
        XCTAssertGreaterThan(try page(model).rev, rev, "by a patch")
        XCTAssertNil(model.answerErrors["conv-t-x0"])
    }

    /// What a card says it asks and what its buttons answer are one request, whatever came after it.
    func testACardAnswersTheRequestItsWordsName() async throws {
        let model = try await pageModel()
        let socket = try XCTUnwrap(MockSocket.live)
        let card = try XCTUnwrap(try page(model).agents["agent:conv-t-x1"])
        let feed = model.feed("t-x1")
        let push = "Wants to run git push origin \(card.project)-release"
        let first = try XCTUnwrap(model.cardAnswer(card)).message.id
        XCTAssertEqual(feed.words.ask, push)
        func send(_ id: String, _ fields: [String: JSON]) {
            var message: [String: JSON] = ["id": .string(id), "topic": "t-x1", "from": "agent", "ts": socket.now(), "kind": "text", "format": "plain"]
            message.merge(fields) { _, new in new }
            socket.event(["type": "message", "message": .object(message)])
        }
        // A newer message asks nothing: the dialog under it still does.
        send(socket.next(), ["text": "By the way"])
        let said = await wait { feed.latest?.text == "By the way" }
        XCTAssertTrue(said)
        XCTAssertEqual(feed.words.ask, push)
        XCTAssertEqual(model.cardAnswer(card)?.message.id, first)
        // A subagent's, opened after it, takes neither from under a finger: it has both once the first is answered.
        let second = socket.next()
        send(second, [
            "text": "Approval needed", "approval": ["tool": "Bash", "code": "rm -r dist", "agent": "Clean up"],
            "buttons": [[["text": "Allow", "data": "a:second:allow"], ["text": "Deny", "data": "a:second:deny"]]],
        ])
        let asked = await wait { feed.words.ask == "2 approvals · \(push)" }
        XCTAssertTrue(asked)
        XCTAssertEqual(model.cardAnswer(card)?.message.id, first)
        send(first, ["text": "Approval needed", "approval": ["tool": "Bash", "code": "git push", "decision": "allowed"], "buttons": []])
        // Its row keeps to the call; its card names who asks.
        let next = await wait { feed.words.ask == "Subagent wants to run rm -r dist" }
        XCTAssertTrue(next)
        XCTAssertEqual(feed.cardWords.ask, "Subagent “Clean up” wants to run rm -r dist")
        XCTAssertEqual(model.cardAnswer(card)?.message.id, second)
    }

    /// A request its line doesn't say all of is answered in its chat: an edit's, and one not shown whole.
    func testACardAllowsOnlyWhatItsLineSaysWhole() async throws {
        let model = try await pageModel()
        let socket = try XCTUnwrap(MockSocket.live)
        let card = try XCTUnwrap(try page(model).agents["agent:conv-t-x1"])
        let feed = model.feed("t-x1")
        let first = try XCTUnwrap(model.cardAnswer(card)).message.id
        for (name, approval) in [
            ("edit", ["tool": "Edit", "path": "/a.toml", "old": "a", "new": "b"]), ("part", ["tool": "Bash", "code": "curl", "partial": true]),
            ("terminal", ["tool": "Bash", "code": "mkdir exp", "terminal": true]),
        ] as [(String, JSON)] {
            let id = socket.next()
            func send(_ approval: JSON, _ buttons: JSON, id: String) {
                socket.event([
                    "type": "message",
                    "message": [
                        "id": .string(id), "topic": "t-x1", "from": "agent", "ts": socket.now(), "kind": "text", "format": "plain",
                        "text": "Approval needed", "approval": approval, "buttons": buttons,
                    ],
                ])
            }
            // Answered, its card is put away, and comes back with the chat's word of the next alone.
            model.answered["conv-t-x1"] = DashboardAnswer(message: first, at: .now)
            send(["tool": "Bash", "decision": "denied"], [], id: first)
            let terminal = name == "terminal"
            let answers: JSON = [[["text": "Allow once", "data": "a:part:allow"], ["text": "Deny", "data": "a:part:deny", "role": "cancel"]]]
            send(approval, terminal ? [] : answers, id: id)
            let asked = await wait { feed.asking == (terminal ? nil : id) && feed.asksText != nil }
            XCTAssertTrue(asked, name)
            XCTAssertNil(model.cardAnswer(card), name)
            XCTAssertEqual(AnswerShown(model.cardAnswer(card)), .open)
            XCTAssertNil(model.answered["conv-t-x1"], name)
            send(["tool": "Bash", "decision": "denied"], [], id: id)
            let over = await wait { feed.asksText == nil }
            XCTAssertTrue(over, name)
        }
    }

    func testADeniedDialogGoesToReady() async throws {
        MockSocket.approvalDecisions["deploy"] = "closed"
        defer { MockSocket.approvalDecisions["deploy"] = nil }
        let model = try await pageModel()
        let waiting = try XCTUnwrap(try page(model).agents["agent:conv-t-x1"])
        guard case .approval(let message, _, let deny)? = model.cardAnswer(waiting) else {
            return XCTFail("a permission dialog answers in place")
        }
        await model.answer("conv-t-x1", deny, on: message)
        let moved = await wait { self.lane(of: "conv-t-x1", model) == "ready" }
        XCTAssertTrue(moved, uiState("conv-t-x1", model))
        // An approval only the terminal answers opens the chat instead.
        let deploy = try XCTUnwrap(try page(model).agents["agent:conv-t-approval"])
        XCTAssertNil(model.cardAnswer(deploy))
    }

    func testAnAnswerNotTakenComesBackSayingSo() async throws {
        let model = try await pageModel()
        let asking = try XCTUnwrap(try page(model).agents["agent:conv-t-x0"])
        let open = try XCTUnwrap(model.cardAnswer(asking))
        // As if pressed long ago, and the question is still open.
        model.answered["conv-t-x0"] = DashboardAnswer(message: open.message.id, at: .now.addingTimeInterval(-AppModel.answerPatience - 1))
        model.settleAnswers()
        XCTAssertNil(model.answered["conv-t-x0"])
        XCTAssertNotNil(model.answerErrors["conv-t-x0"])
        // One just pressed stays out while the page catches up.
        model.answerErrors = [:]
        model.answered["conv-t-x0"] = DashboardAnswer(message: open.message.id, at: .now)
        model.settleAnswers()
        XCTAssertNotNil(model.answered["conv-t-x0"])
    }

    func testAPatchThatSkipsARevisionAsksForThePageAgain() async throws {
        let model = try await pageModel()
        let rev = try page(model).rev
        let asked = model.uiAsked[Self.overviewKey]
        model.takeUi(["type": "ui_patch", "plugin": "dashboard", "page": "overview", "rev": .number(Double(rev + 2)), "set": [:]])
        XCTAssertEqual(try page(model).rev, rev, "not applied")
        XCTAssertNotEqual(model.uiAsked[Self.overviewKey], asked, "asked again")
        // An old reply, overtaken by that ask, is dropped.
        model.takeUi([
            "type": "ui_page", "request": .string(asked ?? ""), "plugin": "dashboard", "page": "overview", "rev": 1, "title": "Old",
            "root": "top", "nodes": [:],
        ])
        XCTAssertNotEqual(try page(model).title, "Old")
        // Closed, it takes no more patches.
        model.closeUiPage("dashboard", "overview")
        model.takeUi(["type": "ui_patch", "plugin": "dashboard", "page": "overview", "rev": .number(Double(try page(model).rev + 1)), "set": ["x": ["kind": "text"]]])
        XCTAssertNil(try page(model).nodes["x"])
    }

    func testTheFilterIsKeptOnThisDevice() async throws {
        let first = try await pageModel()
        first.setUiFilter("dashboard", "overview", UiFilter(facets: ["project": ["atlas-api"], "team": ["conv-t-x2"]], query: "cache"))
        XCTAssertEqual(first.uiFilter("dashboard", "overview").query, "cache")
        // Another launch reads what this device kept (one more model: each costs isim a lot of memory).
        let second = model()
        XCTAssertEqual(
            second.uiFilter("dashboard", "overview"), UiFilter(facets: ["project": ["atlas-api"], "team": ["conv-t-x2"]]),
            "the picks, not the search")
        first.setUiFilter("dashboard", "overview", UiFilter())
        XCTAssertEqual(second.uiFilter("dashboard", "overview"), UiFilter(), "cleared, it keeps nothing")
    }

    /// A plugin whose computer is away stays in nav and chat menus with its away message and refuses open/run with those words.
    func testAnAwayPluginStaysListedAndRefusesOpenWithItsComputerName() async throws {
        let model = try await pageModel()
        let away = "Board runs on studio, which is off"
        model.takeUi([
            "type": "ui",
            "contributions": [
                [
                    "plugin": "board", "id": "board", "slot": "nav", "label": "Board", "icon": "grid",
                    "on": ["page": "board"], "away": .string(away),
                ],
                [
                    "plugin": "board", "id": "send", "slot": "chat_menu", "label": "Send to board", "icon": "forward",
                    "on": ["action": "send"], "away": .string(away),
                ],
            ],
        ])
        let nav = try XCTUnwrap(model.uiSlot("nav").first { $0.id == "board/board" })
        XCTAssertEqual(nav.away, away)
        let place = HomeTabID.plugin("board/board")
        XCTAssertTrue(model.offers(place))
        XCTAssertEqual(model.away(place), away)
        XCTAssertTrue(model.acts(place), "tapping an away tab reports it instead of switching to an empty screen")

        model.toast = nil
        model.perform(place)
        XCTAssertEqual(model.toast?.text, away)
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertNotEqual(model.current, .plugin(plugin: "board", page: "board"))

        let menu = try XCTUnwrap(model.uiSlot("chat_menu").first { $0.id == "board/send" })
        XCTAssertEqual(menu.away, away)
        model.toast = nil
        model.run(menu, context: ["topic": "t-running"])
        XCTAssertEqual(model.toast?.text, away)
        XCTAssertEqual(model.toast?.isError, true)
    }
}
