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
        // The Overview is Advanced's; a new device starts in Simple.
        let simple = UserDefaults.standard.object(forKey: AppModel.simpleKey)
        addTeardownBlock { UserDefaults.standard.set(simple, forKey: AppModel.simpleKey) }
        model.simple = false
        let nav = model.uiSlot("nav")
        // The diff plugin's Changes follows it, then the forges plugin's Issues, as the real plugins order them.
        XCTAssertEqual(nav.map(\.label), ["Overview", "Changes", "Issues"])
        XCTAssertEqual(nav.first?.on, .page("overview"))
        XCTAssertEqual(nav.first?.badge, MockSocket.uiOwner?.overview()["attention"].array?.count, "the agents needing the owner")
        XCTAssertGreaterThan(nav.first?.badge ?? 0, 0)
        XCTAssertEqual(model.uiHome?.name, "overview")
        model.simple = true
        // Issues shows in both modes (docs/dev/forges-pages.md); the Overview and Changes are Advanced's.
        XCTAssertEqual(model.uiSlot("nav").map(\.label), ["Issues"], "Overview and Changes are Advanced only")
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
        XCTAssertTrue(running.cardLineIsCall)
        XCTAssertNotNil(model.projectColor("vendetta"), "colours come with the overview")

        // Filters and search narrow every lane, through the kit.
        let atlas = page.visible(UiFilter(facets: ["project": ["atlas-api"]]))
        let cards = page.agents.keys.filter { !atlas.hidden.contains($0) }
        XCTAssertFalse(cards.isEmpty)
        XCTAssertTrue(cards.allSatisfy { page.agents[$0]?.project == "atlas-api" })
        XCTAssertEqual(atlas.counts["lane:needs"], cards.filter { lane(of: String($0.dropFirst(6)), model) == "needs" }.count)
        let search = page.visible(UiFilter(query: "scheduler"))
        XCTAssertEqual(page.agents.keys.filter { !search.hidden.contains($0) }, ["agent:conv-t-running"])
        // Top level: members leave the lanes for their managers' trees.
        let top = page.visible(UiFilter(facets: ["level": ["top"]]))
        XCTAssertTrue(top.hidden.contains("agent:conv-t-running"))
        XCTAssertFalse(top.hidden.contains("team:conv-t-lead:conv-t-running"))
        XCTAssertEqual(top.trees["agent:conv-t-lead"]?.shown, true)
        XCTAssertEqual(top.trees["agent:conv-t-lead"]?.working, 1)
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
        XCTAssertTrue(moved, "in Working once the page says so: \(uiState("conv-t-x0", model))")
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

    // MARK: Providers on plugin UI slots

    /// The mock's providers (and, with `sharing`, People's pickers) on, online.
    func providersModel(sharing: Bool = false) async throws -> AppModel {
        MockProviders.testing = true
        MockProviders.shared.reset()
        MockSharing.testing = sharing
        MockSharedItems.shared.reset()
        MockGiven.shared.reset()
        addTeardownBlock { @MainActor in
            MockProviders.testing = false
            MockSharing.testing = false
            MockProviders.shared.reset()
            MockSharedItems.shared.reset()
            MockGiven.shared.reset()
            MockSocket.uiSent = [:]
            MockSocket.uiOwner = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced && !model.uiSlot("connections").isEmpty }
        return model
    }

    func provider(_ model: AppModel, _ plugin: String, _ page: String) -> UiProvider? {
        model.uiPages[AppModel.uiKey(plugin, page)]?.data?.nodes["provider"].flatMap(UiProvider.init)
    }

    func testConnectionsAreEachContributionsPageAndActionsNameTheirItem() async throws {
        let model = try await providersModel()
        XCTAssertEqual(
            model.uiSlot("connections").map(\.id),
            ["lantern/lantern", "quill/quill", "orbit/orbit", "beacon/beacon", "vendetta/relay", "vendetta/chorus", "tide/tide",
             "vendetta/shared-tools"])
        model.openUiPage("quill", "quill")
        _ = await wait { self.provider(model, "quill", "quill") != nil }
        let quill = try XCTUnwrap(provider(model, "quill", "quill"))
        XCTAssertEqual(quill.buttons, [.connect])
        let connected = await model.providerAction(quill, .connect, plugin: "quill", page: "quill", key: "provider")
        XCTAssertTrue(connected)
        _ = await wait { self.provider(model, "quill", "quill")?.state == .connecting }
        let asking = try XCTUnwrap(provider(model, "quill", "quill"))
        XCTAssertEqual(asking.flow, .secret(label: "API token", placeholder: "qk_…", helpURL: URL(string: "https://quill.example/settings/tokens")))
        XCTAssertEqual(asking.item(.submit), 1, "submit is the second action")
        // The secret goes as `context.secret`: the mock refuses "bad".
        let refused = await model.providerAction(asking, .submit, plugin: "quill", page: "quill", key: "provider", context: ["secret": "bad"])
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.text, "Quill refused that token.")
        let taken = await model.providerAction(asking, .submit, plugin: "quill", page: "quill", key: "provider", context: ["secret": "qk_1"])
        XCTAssertTrue(taken)
        _ = await wait { self.provider(model, "quill", "quill")?.state == .connected }
        XCTAssertEqual(provider(model, "quill", "quill")?.statusLine, "Connected as georgi · Token expires in 90 days")
        XCTAssertTrue(model.providerBusy.isEmpty)
        model.closeUiPage("quill", "quill")
        XCTAssertNil(model.uiOpen[AppModel.uiKey("quill", "quill")], "the page closes with the screen")

        // The admin's: status alone, from the worker's plugin.
        model.openUiPage("vendetta", "relay")
        _ = await wait { self.provider(model, "vendetta", "relay") != nil }
        let relay = try XCTUnwrap(provider(model, "vendetta", "relay"))
        XCTAssertTrue(relay.fromAdmin)
        XCTAssertEqual(relay.buttons, [])
    }

    func testNewProjectSourcesListThroughTheirContribution() async throws {
        let model = try await providersModel()
        let sources = model.uiSlot("new_project")
        XCTAssertEqual(sources.map(\.id), ["beacon/beacon-source"], "only connected providers offer a source")
        XCTAssertEqual(sources.first?.label, "Copy from Beacon")
        let source = try XCTUnwrap(sources.first)
        let found = try await model.sourceItems(source, query: " work ").get()
        XCTAssertEqual(found.items.map(\.title), ["workspace-notes"])
        XCTAssertEqual(found.items.first?.source, .clone("https://beacon.example/georgi/workspace-notes.git", name: nil))
        XCTAssertEqual(MockProviders.shared.calls.last?["context"], ["query": "work"])
        let none = try await model.sourceItems(source, query: "zzz").get()
        XCTAssertTrue(none.items.isEmpty)

        // Lantern connects, and its source joins New project.
        model.openUiPage("lantern", "lantern")
        _ = await wait { self.provider(model, "lantern", "lantern") != nil }
        MockProviders.shared.providers[0]["state"] = ["status": "connected", "account": "ana-lee"]
        MockSocket.uiOwner?.refreshUi()
        _ = await wait { model.uiSlot("new_project").count == 2 }
        XCTAssertEqual(model.uiSlot("new_project").map(\.name), ["lantern-source", "beacon-source"])
    }

    func testThePeoplePickerTogglesThroughAsksAndRowActions() async throws {
        let model = try await providersModel(sharing: true)
        let people = model.peoplePages
        XCTAssertEqual(people.map(\.contribution.id), ["vendetta/given", "claude-proxy/shared-tools"])
        XCTAssertEqual(people.map(\.contribution.inline), [true, false])
        XCTAssertEqual(people.last?.prefix, "share")
        let key = AppModel.uiKey("claude-proxy", "share-ana")
        model.openUiPage("claude-proxy", "share-ana")
        _ = await wait { model.uiPages[key]?.data != nil }
        let page = try XCTUnwrap(model.uiPages[key]?.data)
        XCTAssertEqual(page.first("header")?.node["trailing"], ["reload"])
        let shelf = UiToggleRow(try XCTUnwrap(page.nodes["item:mcp:shelf-scanner"]))
        XCTAssertFalse(shelf.value)
        let ask = try XCTUnwrap(shelf.ask, "a server asks whether to reload")
        XCTAssertEqual(ask.choices.map(\.label), ["Later", "Reload now"])
        XCTAssertFalse(UiToggleRow(try XCTUnwrap(page.nodes["item:mcp:old-bridge"])).switchable, "unavailable: no switch")

        // Reload now: the switch's ask's second choice.
        let reloaded = await model.uiChoice(ask.choices[1], plugin: "claude-proxy", node: "item:mcp:shelf-scanner", page: "share-ana")
        XCTAssertTrue(reloaded)
        XCTAssertTrue(MockSharedItems.shared.picked["ana"]?.contains("mcp:shelf-scanner") == true)
        XCTAssertEqual(MockSharedItems.shared.stale["ana"], 0, "reloaded with it")
        _ = await wait { model.uiPages[key]?.data?.nodes["item:mcp:shelf-scanner"]?["value"] == true }

        // Everyone: the row's first action, after its ask.
        let meal = UiToggleRow(try XCTUnwrap(model.uiPages[key]?.data?.nodes["item:skill:meal-planner"]))
        let everyone = try XCTUnwrap(meal.actions.first)
        XCTAssertEqual(everyone.aria, "Share meal-planner with everyone")
        let choice = try XCTUnwrap(everyone.ask?.choices.first)
        let shared = await model.uiChoice(choice, plugin: "claude-proxy", node: "item:skill:meal-planner", page: "share-ana", item: everyone.item)
        XCTAssertTrue(shared)
        XCTAssertTrue(MockSharedItems.shared.everyone.contains("skill:meal-planner"))
        _ = await wait { model.uiPages[key]?.data?.nodes["item:skill:meal-planner"]?["locked"] == true }

        // A plain flip runs the row's own `on`.
        let flipped = await model.uiAction("claude-proxy", node: "item:skill:trip-packer", page: "share-ana")
        XCTAssertTrue(flipped)
        XCTAssertTrue(MockSharedItems.shared.picked["ana"]?.contains("skill:trip-packer") == true)
        model.closeUiPage("claude-proxy", "share-ana")
    }

    /// The worker's switches: `people-NAME` per person (empty for the
    /// container projects), each capability a switch with its note, the
    /// Master's asking before off; a flip starts a titled update job, during
    /// which the switches are busy.
    func testPeoplesSwitchesComeFromTheWorkersPageAndAFlipStartsATitledJob() async throws {
        let model = try await providersModel(sharing: true)
        let key = AppModel.uiKey("vendetta", "people-ana")
        model.openUiPage("vendetta", "people-ana")
        model.openUiPage("vendetta", "people-_machines")
        _ = await wait { model.inlinePage("vendetta", "people-ana") != nil }
        XCTAssertNil(model.inlinePage("vendetta", "people-_machines"), "an empty page draws nothing")
        let page = try XCTUnwrap(model.uiPages[key]?.data)
        XCTAssertEqual(page.keys(page.nodes[page.root] ?? .null), ["caption", "claude-login", "git-proxy", "services", "master", "own:0", "own:1"])
        let master = UiToggleRow(try XCTUnwrap(page.nodes["master"]))
        XCTAssertTrue(master.value)
        XCTAssertNotNil(master.confirmOff)
        XCTAssertFalse(master.busy)
        XCTAssertEqual(UiToggleRow(try XCTUnwrap(page.nodes["git-proxy"])).status, "Pending update")
        XCTAssertEqual(UiToggleRow(try XCTUnwrap(page.nodes["services"])).status, "Not set up on your side")
        XCTAssertEqual(page.nodes["own:1"]?["text"], "Quill: Token expired")

        let flipped = await model.uiAction("vendetta", node: "master", page: "people-ana")
        XCTAssertTrue(flipped)
        _ = await wait { model.uiPages[key]?.data?.nodes["master"]?["busy"] == true }
        _ = await wait { model.jobs.all.contains { $0.kind == .instanceUpdate && $0.target == "ana" } }
        let job = try XCTUnwrap(model.jobs.all.first { $0.kind == .instanceUpdate && $0.target == "ana" })
        XCTAssertEqual(model.jobs.title(job), "Turning Master off for Ana")
        _ = await wait { model.uiPages[key]?.data?.nodes["master"]?["value"] == false }
        XCTAssertFalse(model.uiPages[key]?.data?.nodes["master"]?["busy"] == true, "not busy once the job ended")
        model.closeUiPage("vendetta", "people-ana")
        model.closeUiPage("vendetta", "people-_machines")
    }
}
