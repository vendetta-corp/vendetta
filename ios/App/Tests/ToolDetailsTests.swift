import VendettaKit
import XCTest

@testable import Vendetta

/// Expandable tool calls in Run's chat, on the mock (`MockToolDetails`): parts in the order the agent
/// made them, a keyed line asking the worker for its call when expanded, and what the answer shows.
extension AppModelTests {
    func toolDetailsModel() async -> AppModel {
        MockToolDetails.testing = true
        MockLiveDiffs.testing = true
        addTeardownBlock { @MainActor in
            MockToolDetails.testing = false
            MockLiveDiffs.testing = false
            MockToolDetails.requests = []
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        return model
    }

    private func steps(_ model: AppModel, tools: Bool = true, diffs: Bool = true) -> [Message] {
        model.rows(
            "t-running",
            RowsOptions(rows: 1000, showThinking: true, showToolCalls: tools, showLiveDiffs: diffs, running: true)
        ).shown.filter { $0.parts?.isEmpty == false }
    }

    private func outline(_ message: Message) -> [String] {
        (message.parts ?? []).map { "\($0.kind.rawValue):\($0.key ?? "")" }
    }

    func testPartsStandInTheOrderTheAgentMadeThem() async throws {
        let model = await toolDetailsModel()
        let all = steps(model)
        XCTAssertEqual(all.map(outline), [
            ["text:", "tool:kr0", "tool:kc1"],
            ["text:", "tool:kr1", "tool:kg1", "tool:ku1", "edit:ka1", "edit:kb2"],
        ])
    }

    func testWithToolCallsOffNoToolPartRemains() async throws {
        let model = await toolDetailsModel()
        let kinds = steps(model, tools: false).flatMap { $0.parts ?? [] }.map(\.kind)
        XCTAssertFalse(kinds.contains(.tool))
        XCTAssertTrue(kinds.contains(.edit))
    }

    func testExpandingAsksForTheCallAndShowsItsInputOutputAndStatus() async throws {
        let model = await toolDetailsModel()
        model.toggleToolDetail(topic: "t-running", key: "kc1")
        let id = ToolDetails.id("t-running", "kc1")
        XCTAssertEqual(model.toolDetails.entry(id), .loading)
        let loaded = await wait { if case .loaded? = model.toolDetails.entry(id) { return true } else { return false } }
        XCTAssertTrue(loaded)
        guard case .loaded(let detail)? = model.toolDetails.entry(id) else { return XCTFail("a detail") }
        XCTAssertEqual(detail.status, .ok)
        XCTAssertEqual(detail.input.map(\.label), ["command"])
        XCTAssertEqual(detail.input.first?.text, "cargo test -p scheduler -- --test-threads 1")
        XCTAssertTrue(detail.output?.contains("12 passed") == true)
        XCTAssertEqual(detail.output_truncated, true)
        XCTAssertEqual(MockToolDetails.requests, ["kc1"])
        // Closing and opening a finished call asks nothing again.
        model.toggleToolDetail(topic: "t-running", key: "kc1")
        XCTAssertFalse(model.toolDetails.isOpen(id))
        model.toggleToolDetail(topic: "t-running", key: "kc1")
        XCTAssertEqual(model.toolDetails.entry(id), .loaded(detail))
        XCTAssertEqual(MockToolDetails.requests, ["kc1"])
    }

    func testARunningCallIsReadAgainWhenOpenedAgain() async throws {
        let model = await toolDetailsModel()
        let id = ToolDetails.id("t-running", "kr1")
        model.toggleToolDetail(topic: "t-running", key: "kr1")
        _ = await wait { model.toolDetails.entry(id) != .loading }
        guard case .loaded(let first)? = model.toolDetails.entry(id) else { return XCTFail("a detail") }
        XCTAssertEqual(first.status, .running)
        XCTAssertNil(first.output)
        model.toggleToolDetail(topic: "t-running", key: "kr1")
        model.toggleToolDetail(topic: "t-running", key: "kr1")
        _ = await wait { if case .loaded(let d)? = model.toolDetails.entry(id) { return d.status == .ok } else { return false } }
        guard case .loaded(let second)? = model.toolDetails.entry(id) else { return XCTFail("a detail") }
        XCTAssertEqual(second.status, .ok)
        XCTAssertNotNil(second.output)
    }

    func testAFailedCallAndTruncatedInputAreKept() async throws {
        let model = await toolDetailsModel()
        let id = ToolDetails.id("t-running", "kg1")
        model.toggleToolDetail(topic: "t-running", key: "kg1")
        _ = await wait { model.toolDetails.entry(id) != .loading }
        guard case .loaded(let detail)? = model.toolDetails.entry(id) else { return XCTFail("a detail") }
        XCTAssertEqual(detail.status, .failed)
        XCTAssertEqual(detail.input_truncated, true)
    }

    func testACallThatCanNoLongerBeReadIsUnavailable() async throws {
        let model = await toolDetailsModel()
        let id = ToolDetails.id("t-running", "ku1")
        model.toggleToolDetail(topic: "t-running", key: "ku1")
        _ = await wait { model.toolDetails.entry(id) != .loading }
        XCTAssertEqual(model.toolDetails.entry(id), .unavailable)
        XCTAssertTrue(model.toolDetails.isOpen(id))
    }

    /// Whoever opened a line hears of its answer before it shows; closed meanwhile, of none.
    func testAnAnswerIsToldBeforeItShows() async throws {
        let model = await toolDetailsModel()
        let id = ToolDetails.id("t-running", "kc1")
        var told: [ToolDetails.Entry?] = []
        model.toggleToolDetail(topic: "t-running", key: "kg1") { told.append(nil) }
        model.toggleToolDetail(topic: "t-running", key: "kg1")
        model.toggleToolDetail(topic: "t-running", key: "kc1") { told.append(model.toolDetails.entry(id)) }
        _ = await wait { model.toolDetails.entry(id) != .loading }
        XCTAssertEqual(told, [.loading])
    }

    func testAChatsDetailsAreForgottenWhenItCloses() async throws {
        let model = await toolDetailsModel()
        model.toggleToolDetail(topic: "t-running", key: "kc1")
        _ = await wait { model.toolDetails.entry(ToolDetails.id("t-running", "kc1")) != .loading }
        model.toolDetails.clear(topic: "t-running")
        XCTAssertNil(model.toolDetails.entry(ToolDetails.id("t-running", "kc1")))
        XCTAssertFalse(model.toolDetails.isOpen(ToolDetails.id("t-running", "kc1")))
    }
}

/// The chat's view modes, plan bar and queued cards, drawn from the kit on Run's chat.
extension AppModelTests {
    func testViewModeFixesWhatItNames() {
        XCTAssertFalse(ChatViewMode.reply.resolves(true, reply: false, all: true))
        XCTAssertTrue(ChatViewMode.all.resolves(false, reply: false, all: true))
        XCTAssertTrue(ChatViewMode.normal.resolves(true, reply: false, all: true))
        XCTAssertFalse(ChatViewMode.normal.resolves(false, reply: false, all: true))
        XCTAssertEqual(ChatViewMode.reply.kit, .reply)
        XCTAssertEqual(ChatViewMode(rawValue: "nonsense") ?? .normal, .normal)
    }

    func testNormalFoldsToolCallsIntoARunAndReplyDropsThem() async {
        let model = await toolDetailsModel()
        func parts(_ mode: ViewMode) -> [WirePart] {
            model.rows(
                "t-running",
                RowsOptions(
                    rows: 1000, showThinking: true, showToolCalls: true, showLiveDiffs: true, running: true,
                    mode: mode)
            ).shown.flatMap { $0.parts ?? [] }
        }
        XCTAssertTrue(parts(.normal).contains { $0.kind == .run })
        XCTAssertFalse(parts(.all).contains { $0.kind == .run })
        XCTAssertTrue(parts(.reply).allSatisfy { $0.kind == .text })
    }

    func testPlanBarAndQueuedCardsComeFromTheKit() async {
        let model = await toolDetailsModel()
        let bar = model.state.planBar("t-running")
        XCTAssertEqual(bar?.total, 4)
        XCTAssertEqual(bar?.done, 1)
        let queued = model.state.queued("t-running", running: true, deliversNow: false)
        XCTAssertEqual(queued.cards.count, 2)
        XCTAssertEqual(queued.cards.first?.actions, [.edit, .remove])
        XCTAssertTrue(model.state.queued("t-docs", running: false, deliversNow: false).cards.isEmpty)
    }

    func testChangeCommentsCountAcrossItsPages() async {
        let model = await toolDetailsModel()
        let pages = ["change-x1", "work-x1"]
        defer { for id in pages { model.setPageMarks("diff", id, PageMarkDrafts()) } }
        XCTAssertEqual(model.markCount("diff", pages: pages), 0)
        model.setPageMarks("diff", "change-x1", PageMarkDrafts(marks: [PageMarkDraft(node: "a", line: 1, endLine: nil, note: "one")]))
        model.setPageMarks("diff", "work-x1", PageMarkDrafts(marks: [PageMarkDraft(node: "b", line: 2, endLine: nil, note: "two")]))
        XCTAssertEqual(model.markCount("diff", pages: pages), 2)
    }

    func testCallsOpenedTogetherSettleAsOneChange() async {
        let model = await toolDetailsModel()
        let keys = ["kc1", "kg1", "ku1"]
        for key in keys { model.toggleToolDetail(topic: "t-running", key: key) }
        let opened = model.toolDetails.version
        let settled = await wait {
            keys.allSatisfy { if case .loading? = model.toolDetails.entry(ToolDetails.id("t-running", $0)) { false } else { true } }
        }
        XCTAssertTrue(settled)
        XCTAssertEqual(model.toolDetails.version, opened + 1, "every answer showed in one change")
    }
}
