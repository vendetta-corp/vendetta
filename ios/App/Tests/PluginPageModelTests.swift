import MuxscopeKit
import XCTest

@testable import Muxscope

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
        await model.refreshOverview()
        XCTAssertNotNil(model.uiPages[Self.overviewKey]?.data)
        return model
    }

    func page(_ model: AppModel) throws -> UiPage { try XCTUnwrap(model.uiPages[Self.overviewKey]?.data) }

    /// The lane a card is in, as the page lists it.
    func lane(of card: String, _ model: AppModel) -> String? {
        guard let page = model.uiPages[Self.overviewKey]?.data else { return nil }
        return ["needs", "working", "ready", "ended"].first { page.nodes["lane:\($0)"]?.strings("children").contains("agent:\(card)") == true }
    }

    func testTheNavEntryOpensTheOverviewAsTheWideHome() async throws {
        let model = try await pageModel()
        // The Overview is Advanced's; a new device starts in Simple.
        let simple = UserDefaults.standard.object(forKey: AppModel.simpleKey)
        addTeardownBlock { UserDefaults.standard.set(simple, forKey: AppModel.simpleKey) }
        model.simple = false
        XCTAssertEqual(model.state.pluginUi, 1)
        let nav = model.uiSlot("nav")
        XCTAssertEqual(nav.map(\.label), ["Overview"])
        XCTAssertEqual(nav.first?.on, .page("overview"))
        XCTAssertEqual(nav.first?.badge, model.overview?.wire.attention.count, "the agents needing the owner")
        XCTAssertGreaterThan(nav.first?.badge ?? 0, 0)
        XCTAssertEqual(model.uiHome?.name, "overview")
        model.simple = true
        XCTAssertTrue(model.uiSlot("nav").isEmpty, "Advanced only")
        XCTAssertNil(model.uiHome, "Simple's home is the chat list")
        model.simple = false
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
        XCTAssertEqual(lane(of: "conv-t-lead", model), "ready")
        XCTAssertEqual(lane(of: "conv-docs", model), "ended")
        let page = try page(model)
        XCTAssertEqual(page.nodes["lanes"]?["open"], "lane:needs")
        // What a card shows comes with its agent.
        let running = try XCTUnwrap(page.agents["agent:conv-t-running"])
        XCTAssertEqual(running.todo, WireTodoProgress(done: 1, total: 3))
        XCTAssertTrue(running.cardLineIsCall)
        XCTAssertNotNil(model.projectColor("muxscope"), "colours come with the overview")

        // Filters and search narrow every lane, through the kit.
        let atlas = page.visible(UiFilter(facets: ["project": ["atlas-api"]]))
        let cards = page.agents.keys.filter { !atlas.hidden.contains($0) }
        XCTAssertFalse(cards.isEmpty)
        XCTAssertTrue(cards.allSatisfy { page.agents[$0]?.project == "atlas-api" })
        XCTAssertEqual(atlas.counts["lane:needs"], cards.filter { lane(of: String($0.dropFirst(6)), model) == "needs" }.count)
        let search = page.visible(UiFilter(query: "scheduler"))
        XCTAssertEqual(page.agents.keys.filter { !search.hidden.contains($0) }, ["agent:conv-t-running"])
    }

    func testTeamBadgesComeFromTheChatsAndShowTeamNarrowsToTheWholeTeam() async throws {
        let model = try await pageModel()
        XCTAssertEqual(TeamBadge.of("t-x2", in: model.listing.topics), .manages(3))
        let manager = try XCTUnwrap(model.listing.topics["t-x2"]?.title)
        XCTAssertEqual(TeamBadge.of("t-x4", in: model.listing.topics)?.text, "↳ \(manager)")
        XCTAssertNil(TeamBadge.of("t-coach", in: model.listing.topics))
        // The manager's card carries the plugin's Show team, a filter on the team facet.
        let page = try page(model)
        let action = try XCTUnwrap(page.nodes["agent:conv-t-x2"]?["actions"][0])
        guard case .filter(let picks)? = UiOn(action["on"]) else { return XCTFail("Show team filters") }
        let filter = UiFilter().adding(picks)
        model.setUiFilter("dashboard", "overview", filter)
        XCTAssertEqual(model.uiFilter("dashboard", "overview").picked("team"), ["conv-t-x2"])
        let team = page.visible(filter)
        XCTAssertEqual(
            Set(page.agents.keys.filter { !team.hidden.contains($0) }),
            ["agent:conv-t-x2", "agent:conv-t-x3", "agent:conv-t-x4", "agent:conv-t-x5"])
        // It combines with search.
        let none = page.visible(UiFilter(facets: filter.facets, query: "scheduler"))
        XCTAssertTrue(page.agents.keys.allSatisfy(none.hidden.contains))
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
        XCTAssertTrue(moved, "in Working once the page says so")
        XCTAssertGreaterThan(try page(model).rev, rev, "by a patch")
        XCTAssertNil(model.answerErrors["conv-t-x0"])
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
        XCTAssertTrue(moved)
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
}
