import VendettaKit
import XCTest

@testable import Vendetta

/// Settings → Plugins on a joined worker, as the worker builds it (`MockPluginsPage`,
/// from `src/plugins/install/page.rs`): the fleet's installs with each worker's state
/// and their Install ask, this worker's Waiting for you and Failed with Retry, and
/// installed plugins' sources.
extension AppModelTests {
    func testThePluginsPageDrawsFleetInstallsWaitsAndSources() async throws {
        MockPlugins.testing = true
        MockPlugins.calls = []
        addTeardownBlock { @MainActor in
            MockPlugins.testing = false
            MockPlugins.calls = []
            MockSocket.uiSent = [:]
            MockSocket.uiOwner = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let key = AppModel.uiKey("vendetta", "plugins")
        model.openUiPage("vendetta", "plugins")
        defer { model.closeUiPage("vendetta", "plugins") }
        _ = await wait { model.uiPages[key]?.data != nil }
        let page = try XCTUnwrap(model.uiPages[key]?.data)
        func row(_ node: String) throws -> UiToggleRow { try XCTUnwrap(page.nodes[node].map(UiToggleRow.init), node) }
        XCTAssertEqual(page.nodes["fleet"]?["title"].string, "For all your workers")

        let waiting = try row("fleet:4")
        XCTAssertEqual(waiting.status, "Confirm it in the app paired with your coordinator.")
        XCTAssertEqual(waiting.detail, "a: installs it · b: installs it · mac: can't: no macOS build")
        XCTAssertFalse(waiting.switchable)
        XCTAssertEqual(waiting.actions.map(\.label), ["Install"])
        let ask = try XCTUnwrap(waiting.actions.first?.ask)
        XCTAssertEqual(ask.title, "Install alert-log on a and b?")
        XCTAssertTrue(ask.message.contains("It asks for: Runs `./alert-log` as you; Serves: alerts"), ask.message)
        XCTAssertTrue(ask.message.contains("Workers that turn it on later install it too."), ask.message)
        XCTAssertEqual(ask.choices.map(\.label), ["Install"])

        let going = try row("fleet:5")
        XCTAssertEqual(going.status, "Installing")
        XCTAssertEqual(going.detail, "a: installed · b: installing")
        XCTAssertEqual(going.actions, [])

        XCTAssertEqual(try row("want:alert-log").status, "Waiting for you")
        let failed = try row("want:radio")
        XCTAssertEqual(failed.status, "Failed")
        XCTAssertEqual(failed.detail, "mac: no macOS build")
        XCTAssertEqual(failed.actions.map(\.label), ["Retry"])
        XCTAssertNil(failed.actions.first?.ask, "Retry runs at once")

        XCTAssertEqual(try row("installed:notes").sourceLabel, "From coordinator")
        XCTAssertEqual(try row("installed:notes").actions.map(\.label), ["Update", "Remove", "Override here"])
        XCTAssertEqual(try row("installed:pager").sourceLabel, "Set here")
        XCTAssertEqual(try row("installed:pager").actions.last?.label, "Reset to shared")

        // A worker's own page refuses the fleet's Install, as the worker does.
        let installed = await model.uiAction("vendetta", node: "fleet:4", page: "plugins", item: 0, choice: 0)
        XCTAssertFalse(installed)
        XCTAssertEqual(model.toast?.text, "Confirm it in the app paired with your coordinator.")
        XCTAssertEqual(MockPlugins.calls.last?["action"].string, "fleet_install")
        XCTAssertEqual(MockPlugins.calls.last?["args"]["id"].int, 4)
        let retried = await model.uiAction("vendetta", node: "want:radio", page: "plugins", item: 0)
        XCTAssertTrue(retried)
        XCTAssertEqual(MockPlugins.calls.last?["action"].string, "retry")
    }
}

/// The mock's `uiOwner`, claimed on sockets' threads while tests read it.
extension AppModelTests {
    /// Sockets claiming and dropping the owner on many threads while others
    /// read it: an unguarded weak reference frees its side table twice and
    /// crashes the test host.
    func testTheMockUiOwnerIsSafeAcrossThreads() {
        addTeardownBlock { @MainActor in MockSocket.uiOwner = nil }
        DispatchQueue.concurrentPerform(iterations: 20_000, execute: Self.churnUiOwner)
        let socket = MockSocket()
        socket.claimUi()
        XCTAssertTrue(MockSocket.uiOwner === socket, "the newest socket claims it")
    }

    /// One thread's turn: claim, set or clear, or read the owner.
    nonisolated static func churnUiOwner(_ index: Int) {
        switch index % 3 {
        case 0: MockSocket().claimUi()
        case 1: MockSocket.uiOwner = index % 2 == 0 ? MockSocket() : nil
        default: _ = MockSocket.uiOwner?.generation
        }
    }
}
