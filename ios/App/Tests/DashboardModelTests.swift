import MuxscopeKit
import XCTest

@testable import Muxscope

/// The dashboard against the mock worker with six more agents: lanes, what
/// cards show, team badges, and cards answered in place collapsing out of
/// Needs you until the overview moves them.
extension AppModelTests {
    func dashboardModel() async throws -> AppModel {
        MockSocket.extraAgents = 6
        MockSocket.extraStates = [:]
        UserDefaults.standard.removeObject(forKey: AppModel.dashboardFilterKey)
        addTeardownBlock { @MainActor in
            UserDefaults.standard.removeObject(forKey: AppModel.dashboardFilterKey)
            MockSocket.extraAgents = 0
            MockSocket.extraStates = [:]
            MockSocket.teams["t-x2"] = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshOverview()
        XCTAssertNotNil(model.overview)
        return model
    }

    func testTheDashboardReadsEveryAgentIntoItsLane() async throws {
        let model = try await dashboardModel()
        let dashboard = model.dashboard(DashboardFilter())
        let needs = dashboard.cards(.needs).map(\.key)
        XCTAssertTrue(needs.contains("conv-t-approval"))
        XCTAssertTrue(needs.contains("conv-t-x0"), "a question")
        XCTAssertTrue(needs.contains("conv-t-x1"), "a permission dialog")
        let working = dashboard.cards(.working).map(\.key)
        XCTAssertTrue(working.contains("conv-t-running"))
        XCTAssertTrue(["conv-t-x2", "conv-t-x3", "conv-t-x4", "conv-t-x5"].allSatisfy(working.contains))
        XCTAssertTrue(dashboard.cards(.ready).map(\.key).contains("conv-t-lead"))
        XCTAssertTrue(dashboard.cards(.ended).map(\.key).contains("conv-docs"))
        XCTAssertEqual(dashboard.opening, .needs)
        // Laid out once for an overview and a filter.
        XCTAssertEqual(model.dashboard(DashboardFilter()), dashboard)

        // What a card shows comes with its agent.
        let wire = try XCTUnwrap(model.overview?.wire)
        let running = try XCTUnwrap(dashboard.cards(.working).first { $0.key == "conv-t-running" }.flatMap(wire.agent))
        XCTAssertEqual(running.todo, WireTodoProgress(done: 1, total: 3))
        XCTAssertTrue(running.cardLineIsCall)
        XCTAssertNotNil(model.projectColor("muxscope"), "colours come with the overview")
        XCTAssertNotNil(model.projectColor("atlas-api"))

        // Filters and search narrow every lane.
        let atlas = model.dashboard(DashboardFilter(projects: ["atlas-api"]))
        XCTAssertTrue(atlas.lanes.flatMap(\.cards).allSatisfy { wire.agent($0)?.project == "atlas-api" })
        XCTAssertFalse(atlas.cards(.needs).isEmpty)
        XCTAssertTrue(dashboard.projects.contains("atlas-api"))
        let search = model.dashboard(DashboardFilter(query: "scheduler"))
        XCTAssertEqual(search.cards(.working).map(\.key), ["conv-t-running"])
    }

    func testTeamBadgesComeFromTheChats() async throws {
        let model = try await dashboardModel()
        XCTAssertEqual(TeamBadge.of("t-x2", in: model.listing.topics), .manages(3))
        let manager = try XCTUnwrap(model.listing.topics["t-x2"]?.title)
        XCTAssertEqual(TeamBadge.of("t-x4", in: model.listing.topics)?.text, "↳ \(manager)")
        XCTAssertEqual(TeamBadge.of("t-lead", in: model.listing.topics), .manages(3))
        XCTAssertNil(TeamBadge.of("t-coach", in: model.listing.topics))
    }

    func testAnAnsweredQuestionCollapsesOutOfNeedsYouAndMovesToWorking() async throws {
        let model = try await dashboardModel()
        let wire = try XCTUnwrap(model.overview?.wire)
        let asking = try XCTUnwrap(wire.attention.first { $0.cardKey == "conv-t-x0" })
        guard case .options(let message, _, let options)? = model.cardAnswer(asking) else {
            return XCTFail("one question answers in place")
        }
        XCTAssertEqual(options.count, 3)
        XCTAssertTrue(options[0].recommended, "the recommended first")
        // While its press waits for the overview, the card is out of Needs you.
        model.answered["conv-t-x0"] = DashboardAnswer(message: message.id, at: .now)
        XCTAssertFalse(model.shown(.needs, in: model.dashboard(DashboardFilter())).contains { $0.key == "conv-t-x0" })
        model.answered["conv-t-x0"] = nil
        XCTAssertTrue(model.shown(.needs, in: model.dashboard(DashboardFilter())).contains { $0.key == "conv-t-x0" })
        // The press itself: sent, then in Working once the overview says so.
        await model.answer("conv-t-x0", options[0].button, on: message)
        let moved = await wait {
            model.dashboard(DashboardFilter()).lane(of: "conv-t-x0") == .working && model.answered["conv-t-x0"] == nil
        }
        XCTAssertTrue(moved, "in Working once the overview says so")
        XCTAssertNil(model.answerErrors["conv-t-x0"])
    }

    func testADeniedDialogGoesToReady() async throws {
        // Deploy's dialog closed in its terminal: none of its approvals answers here.
        MockSocket.approvalDecisions["deploy"] = "closed"
        defer { MockSocket.approvalDecisions["deploy"] = nil }
        let model = try await dashboardModel()
        let wire = try XCTUnwrap(model.overview?.wire)
        let waiting = try XCTUnwrap(wire.attention.first { $0.cardKey == "conv-t-x1" })
        guard case .approval(let message, _, let deny)? = model.cardAnswer(waiting) else {
            return XCTFail("a permission dialog answers in place")
        }
        await model.answer("conv-t-x1", deny, on: message)
        let moved = await wait { model.dashboard(DashboardFilter()).lane(of: "conv-t-x1") == .ready }
        XCTAssertTrue(moved)
        // An approval only the terminal answers opens the chat instead.
        let deploy = try XCTUnwrap(model.overview?.wire.attention.first { $0.cardKey == "conv-t-approval" })
        XCTAssertNil(model.cardAnswer(deploy))
    }

    func testAnAnswerNotTakenComesBackSayingSo() async throws {
        let model = try await dashboardModel()
        let wire = try XCTUnwrap(model.overview?.wire)
        let asking = try XCTUnwrap(wire.attention.first { $0.cardKey == "conv-t-x0" })
        let open = try XCTUnwrap(model.cardAnswer(asking))
        // As if pressed long ago, and the question is still open.
        model.answered["conv-t-x0"] = DashboardAnswer(message: open.message.id, at: .now.addingTimeInterval(-AppModel.answerPatience - 1))
        XCTAssertFalse(model.shown(.needs, in: model.dashboard(DashboardFilter())).contains { $0.key == "conv-t-x0" })
        model.settleAnswers()
        XCTAssertNil(model.answered["conv-t-x0"])
        XCTAssertNotNil(model.answerErrors["conv-t-x0"])
        XCTAssertTrue(model.shown(.needs, in: model.dashboard(DashboardFilter())).contains { $0.key == "conv-t-x0" })
        // One just pressed stays out while the overview catches up.
        model.answerErrors = [:]
        model.answered["conv-t-x0"] = DashboardAnswer(message: open.message.id, at: .now)
        model.settleAnswers()
        XCTAssertNotNil(model.answered["conv-t-x0"])
    }

    func testShowTeamNarrowsToTheManagerAndItsWholeTeam() async throws {
        let model = try await dashboardModel()
        XCTAssertTrue(model.dashboard(DashboardFilter()).managers.contains("t-x2"), "the team menu offers it")
        model.showTeam("t-x2")
        XCTAssertEqual(model.dashboardFilter.managers, ["t-x2"])
        model.showTeam("t-x2")
        XCTAssertEqual(model.dashboardFilter.managers, ["t-x2"], "once")
        let team = model.dashboard(model.dashboardFilter)
        XCTAssertEqual(Set(team.lanes.flatMap(\.cards).map(\.key)), ["conv-t-x2", "conv-t-x3", "conv-t-x4", "conv-t-x5"])
        XCTAssertEqual(model.dashboardFilter.chips, [.team("t-x2")])
        XCTAssertEqual(model.teamName("t-x2"), model.listing.topics["t-x2"]?.title)
        // It combines with search and the other picks.
        model.dashboardFilter.query = "scheduler"
        XCTAssertTrue(model.dashboard(model.dashboardFilter).lanes.allSatisfy(\.cards.isEmpty))
        model.removeFilter(.search("scheduler"))
        model.dashboardFilter.providers = ["codex"]
        XCTAssertTrue(model.dashboard(model.dashboardFilter).lanes.flatMap(\.cards).allSatisfy {
            model.overview?.wire.agent($0)?.provider == "codex"
        })
        model.removeFilter(.team("t-x2"))
        XCTAssertEqual(model.dashboardFilter, DashboardFilter(providers: ["codex"]))
        model.clearFilters()
        XCTAssertTrue(model.dashboardFilter.isEmpty)
    }

    func testTheFilterIsKeptOnThisDevice() async throws {
        let first = try await dashboardModel()
        first.dashboardFilter = DashboardFilter(projects: ["atlas-api"], providers: ["omp"], query: "cache", managers: ["t-x2"])
        let second = model()
        XCTAssertEqual(second.dashboardFilter, DashboardFilter(projects: ["atlas-api"], providers: ["omp"], managers: ["t-x2"]),
            "the picks, not the search")
        first.clearFilters()
        XCTAssertTrue(model().dashboardFilter.isEmpty)
    }
}
