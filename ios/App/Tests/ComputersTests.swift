import VendettaKit
import XCTest

@testable import Vendetta

/// The computer the app connects to, over the mock's coordinator and its worker desk (`MockFleet`).
@MainActor
final class ComputersTests: XCTestCase {
    private var directory: URL!
    private var keychain: MemoryCredentialStore!
    private var defaults: UserDefaults!
    private let suite = "computers-tests"
    private let desk = "00112233aabbccdd"

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        keychain = MemoryCredentialStore(
            StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d"))
        defaults = UserDefaults(suiteName: suite)
        MockSocket.resetRecords()
        MockList.reset()
        setenv("VENDETTA_TEST_FALLBACK_MS", "300", 1)
        setenv("VENDETTA_TEST_RETRY_MS", "600", 1)
        MockFleet.on = true
    }

    override func tearDown() {
        MockFleet.on = false
        MockFleet.setDown(false)
        defaults.removePersistentDomain(forName: suite)
        UserDefaults.standard.removePersistentDomain(forName: "vendetta-computer-\(desk)")
        try? FileManager.default.removeItem(at: directory)
    }

    /// A launch, with what this device kept before.
    private func launch() -> Computers {
        Computers(factory: MockServer(), keychain: keychain, defaults: defaults, paths: { nil }) { [directory, defaults] computer in
            var stores = ComputerStores.at(directory!, computer)
            if computer.isPaired {
                stores.defaults = defaults!
                stores.drafts = DraftAttachments(directory: directory!.appendingPathComponent("drafts"))
            }
            return stores
        }
    }

    private func until(_ what: String, _ check: () -> Bool) async {
        for _ in 0..<1000 where !check() { try? await Task.sleep(nanoseconds: 20_000_000) }
        XCTAssertTrue(check(), what)
    }

    private func online(_ computers: Computers) async {
        await until("online on \(computers.name)") { computers.model.isOnline && computers.model.synced }
    }

    private func started() async -> Computers {
        let computers = launch()
        computers.model.start()
        await online(computers)
        await until("the coordinator's workers") { computers.workers.count == 2 }
        return computers
    }

    private func worker(_ computers: Computers, _ id: String) throws -> Computer {
        try XCTUnwrap(computers.workers.first { $0.id == id })
    }

    func testTheCoordinatorComesFirstAndAChoiceStaysAcrossLaunches() async throws {
        let computers = await started()
        XCTAssertEqual(computers.all.map(\.name), ["Coordinator", "desk", "vm"])
        XCTAssertEqual(computers.name, "Coordinator")
        computers.choose(try worker(computers, desk))
        await online(computers)
        XCTAssertEqual(computers.name, "desk")
        XCTAssertEqual(computers.model.server?.host(), "desk.mock.invalid")
        XCTAssertEqual(keychain.load()?.server.host(), "mock.invalid", "the pairing stays")
        computers.model.leave()

        let again = launch()
        XCTAssertEqual(again.name, "desk")
        XCTAssertEqual(again.all.map(\.name), ["Coordinator", "desk", "vm"])
        again.model.start()
        await online(again)
        XCTAssertEqual(again.model.server?.host(), "desk.mock.invalid")
    }

    func testChatsDraftsAndUnsentFilesAreEachComputersOwn() async throws {
        let computers = await started()
        let home = computers.model
        home.setDraft("for the coordinator", for: "t-running")
        let note = OutgoingAttachment(kind: .document, mime: "text/plain", data: Data("notes".utf8), fileName: "a.txt", duration: nil)
        home.setDraftAttachments([note], for: "t-running")
        computers.choose(try worker(computers, desk))
        let chosen = computers.model
        XCTAssertFalse(chosen === home)
        XCTAssertNil(home.session, "the one left is disconnected")
        XCTAssertTrue(chosen.state.topics.isEmpty, "no chat of the coordinator's")
        XCTAssertNil(chosen.drafts["t-running"])
        XCTAssertTrue(chosen.draftAttachments("t-running").isEmpty)
        await online(computers)
        chosen.setDraft("for desk", for: "t-running")
        chosen.leave()

        // Kept so across a launch, and on the way back.
        let again = launch()
        XCTAssertEqual(again.model.drafts["t-running"], "for desk")
        again.choose(again.all[0])
        XCTAssertEqual(again.model.drafts["t-running"], "for the coordinator")
        XCTAssertEqual(again.model.draftAttachments("t-running").count, 1)
        again.model.leave()
    }

    func testAChosenCoordinatorIsNeverLeftByItselfAndSaysItCantBeReached() async throws {
        let computers = await started()
        computers.choose(computers.all[0])
        await online(computers)
        XCTAssertNil(computers.unreached)
        MockFleet.setDown(true)
        await until("it says so") { computers.unreached == "Can't reach Coordinator. Choose another" }
        // Well past the time after which it moved before a choice.
        for _ in 0..<60 {
            XCTAssertNil(computers.model.direct)
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTAssertFalse(computers.model.isOnline)
        computers.choose(try worker(computers, desk))
        await online(computers)
        XCTAssertNil(computers.unreached)
    }

    func testWithoutAChoiceItStillMovesByItself() async throws {
        let computers = await started()
        MockFleet.setDown(true)
        await until("direct to desk") { computers.model.direct?.name == "desk" && computers.model.isOnline }
        XCTAssertEqual(computers.name, "desk")
        // Choosing the coordinator then waits for it, in the same chats.
        let model = computers.model
        computers.choose(computers.all[0])
        XCTAssertTrue(computers.model === model)
        XCTAssertEqual(computers.name, "Coordinator")
        MockFleet.setDown(false)
        model.reconnectNow()
        await online(computers)
        XCTAssertNil(model.direct)
    }

    func testAPushOpensItsChatOnTheComputerItCameFrom() async throws {
        let computers = await started()
        computers.choose(try worker(computers, desk))
        await online(computers)
        let chosen = computers.model
        // Listed here by its key: no move.
        chosen.openPush(["topic": "t-other", "fleet_key": "fleet-t-coach"])
        XCTAssertTrue(computers.model === chosen)
        XCTAssertEqual(chosen.path, [.topic("t-coach")])
        // From desk itself, by its own id.
        chosen.openPush(["topic": "t-lead", "worker": desk])
        XCTAssertTrue(computers.model === chosen)
        XCTAssertEqual(chosen.path.last, .topic("t-lead"))
        // The coordinator's id is no id of desk's, though desk has a chat by that name.
        XCTAssertEqual(chosen.presentPush(topic: "t-lead", sender: .paired, title: "Lead", body: "Done", alert: false), [])
        XCTAssertNil(try XCTUnwrap(chosen.pushNotice).topic)
        chosen.openPush(["topic": "t-lead"])
        XCTAssertFalse(computers.model === chosen)
        XCTAssertEqual(computers.name, "Coordinator")
        XCTAssertEqual(computers.model.path, [.topic("t-lead")])
        XCTAssertEqual(computers.model.toast?.text, "Switched to Coordinator to open this chat")
    }

    func testAChosenComputerThatRefusesKeepsThePairing() async throws {
        let computers = await started()
        MockFleet.refuses = true
        addTeardownBlock { @MainActor in MockFleet.refuses = false }
        computers.choose(try worker(computers, desk))
        await until("refused") { if case .refused = computers.model.link { true } else { false } }
        XCTAssertEqual(computers.name, "desk")
        XCTAssertNil(computers.model.pairingError)
        XCTAssertNotNil(computers.unreached)
        XCTAssertNotNil(keychain.load())
    }

    func testUnpairingLeavesNothingOfAnyComputer() async throws {
        let computers = await started()
        computers.choose(try worker(computers, desk))
        await online(computers)
        computers.model.setDraft("for desk", for: "t-running")
        computers.model.unpair()
        XCTAssertNil(keychain.load())
        XCTAssertFalse(computers.model.hasCredentials)
        XCTAssertTrue(computers.workers.isEmpty)
        XCTAssertNil(computers.model.chosen)
        let kept = ComputerStores.at(directory, Computer(id: desk, name: "desk"))
        XCTAssertNil(kept.defaults.dictionary(forKey: AppModel.draftsKey))
        XCTAssertNil(kept.persistence.load())
    }
}
