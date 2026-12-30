import ShareQueue
import VendettaKit
import XCTest

@testable import Vendetta

/// The computer the app connects to, over the mock's coordinator and its worker desk (`MockFleet`).
@MainActor
final class ComputersTests: XCTestCase {
    private var directory: URL!
    private var keychain: MemoryCredentialStore!
    private var defaults: UserDefaults!
    private var launched: [Computers] = []
    private let suite = "computers-tests"
    private let desk = "00112233aabbccdd"

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        keychain = MemoryCredentialStore(
            StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d"))
        defaults = UserDefaults(suiteName: suite)
        MockSocket.resetRecords()
        MockSocket.sends = []
        MockList.reset()
        MockLog.reset()
        MockFleet.on = true
    }

    override func tearDown() {
        // Left connected, they would come back during a later test.
        launched.forEach { $0.model.leave() }
        launched = []
        MockFleet.on = false
        MockFleet.setDown(false)
        (MockSocket.cutSends, MockSocket.cutRequests) = ([], [])
        MockSocket.uploads.delay = 0
        MockSocket.uploads = MockUploads()
        (MockSocket.showsLive, MockSocket.tokens) = (false, [])
        AppModel.pushMoment = 3_000_000_000
        defaults.removePersistentDomain(forName: suite)
        UserDefaults.standard.removePersistentDomain(forName: "vendetta-computer-\(desk)")
        try? FileManager.default.removeItem(at: directory)
    }

    /// A launch, with what this device kept before.
    private func launch() -> Computers {
        let computers = Computers(factory: MockServer(), keychain: keychain, defaults: defaults, paths: { nil }) { [directory, defaults] computer in
            var stores = ComputerStores.at(directory!, computer)
            if computer.isPaired {
                stores.defaults = defaults!
                stores.drafts = DraftAttachments(directory: directory!.appendingPathComponent("drafts"))
            }
            return stores
        }
        launched.append(computers)
        return computers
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

    /// iOS may start the app before the first unlock since a reboot, when neither the pairing nor any file can be read.
    func testStartedBeforeTheFirstUnlockItKeepsEverythingAndOpensItOnceUnlocked() async throws {
        let first = await started()
        await first.model.session?.stop()
        first.model.flush()
        let chats = first.model.state.messages
        XCTAssertFalse(chats.isEmpty)
        first.model.setDraft("half written", for: "t-boss")
        first.model.send(text: "never went", topic: "t-running")
        first.model.saveTask?.cancel()

        let folder = directory!
        func files() throws -> [String: Data] {
            let all = FileManager.default.enumerator(at: folder, includingPropertiesForKeys: [.isRegularFileKey])?.allObjects as? [URL] ?? []
            return Dictionary(uniqueKeysWithValues: try all.filter { try $0.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true }
                .map { ($0.path, try Data(contentsOf: $0)) })
        }
        let before = try files()
        XCTAssertTrue(before.keys.contains { $0.contains("state.sends/") }, "\(before.keys)")
        // Locked, each of them opens as no file does.
        func lock(_ on: Bool) throws {
            keychain.locked = on
            for path in before.keys { try FileManager.default.setAttributes([.posixPermissions: on ? 0 : 0o600], ofItemAtPath: path) }
        }
        try lock(true)
        let again = launch()
        let standIn = again.model
        standIn.launchedInBackground()
        standIn.start()
        standIn.sceneChanged(.background)
        again.unlock()
        XCTAssertTrue(again.model === standIn, "still locked")
        let answered = await again.answer(topic: "t-running", message: "1", data: "yes")
        XCTAssertNotNil(answered)

        try lock(false)
        XCTAssertEqual(try files(), before)
        again.unlock()
        XCTAssertFalse(again.model === standIn)
        XCTAssertFalse(again.model.foreground)
        XCTAssertTrue(again.model.hasCredentials)
        XCTAssertEqual(again.workers.count, 2)
        XCTAssertEqual(again.model.draft("t-boss"), "half written")
        XCTAssertEqual(again.model.state.messages.keys.sorted(), chats.keys.sorted())
        XCTAssertNotNil(message(again.model, "never went"))
        again.model.sceneChanged(.active)
        await online(again)
        await until("it went") { self.message(again.model, "never went")?.delivery == .accepted }
        XCTAssertEqual(sends("never went"), 1)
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

    private func message(_ model: AppModel, _ text: String) -> Message? {
        model.state.messages["t-running"]?.last { $0.from == .owner && $0.text == text }
    }

    private func sends(_ text: String) -> Int { MockSocket.sends.filter { $0["text"].string == text }.count }

    private func clip() throws -> OutgoingAttachment {
        .uploaded(
            kind: .video, file: try Staging.write(Data(repeating: 1, count: 12_288), name: "clip.mov"), mime: "video/quicktime",
            fileName: "clip.mov", durationMs: 4_000)
    }

    /// Not answered, not sent, or still uploading: each waits for the computer it was written to.
    func testMessagesWaitForTheirComputerAndNoneGoesTwice() async throws {
        let computers = await started()
        let home = computers.model
        MockSocket.uploads.chunk = 4096
        MockSocket.uploads.delay = 300
        home.send(text: "failed", topic: "t-running", attachments: [try clip()])
        home.cancelUpload(try XCTUnwrap(message(home, "failed")))
        home.send(text: "with a clip", topic: "t-running", attachments: [try clip()])
        let uploading = try XCTUnwrap(message(home, "with a clip")?.clientId)
        await until("its first piece went") { (home.uploadProgress[uploading] ?? 0) > 0 }
        MockSocket.cutSends = [.unheard]
        home.send(text: "not answered", topic: "t-running")
        await until("it went, and its link dropped") { self.sends("not answered") == 1 && !home.isOnline }
        home.send(text: "no link", topic: "t-running")

        computers.choose(try worker(computers, desk))
        await online(computers)
        for text in ["with a clip", "not answered", "no link", "failed"] {
            XCTAssertNil(message(computers.model, text), "none of desk's")
        }
        for text in ["with a clip", "not answered", "no link"] { XCTAssertEqual(message(home, text)?.delivery, .sending, text) }
        XCTAssertEqual(sends("not answered"), 1, "never sent to desk")

        computers.choose(computers.all[0])
        XCTAssertTrue(computers.model === home)
        await until("all are answered") {
            ["with a clip", "not answered", "no link"].allSatisfy { self.message(home, $0)?.delivery == .accepted }
        }
        XCTAssertEqual(sends("not answered"), 2, "once more")
        XCTAssertEqual(Set(MockSocket.sends.filter { $0["text"] == "not answered" }.map { $0["client_id"].string }).count, 1)
        XCTAssertEqual(sends("with a clip"), 1)
        XCTAssertEqual(sends("no link"), 1)
        let failed = try XCTUnwrap(message(home, "failed"))
        XCTAssertEqual(failed.delivery, .failed)
        XCTAssertEqual(sends("failed"), 0)
        home.resend(failed)
        await until("sent again, with its file") { self.message(home, "failed")?.delivery == .accepted }
    }

    /// Vendetta can't say whether it took a message it would have forgotten since: the owner decides.
    func testAMessageThatMayHaveArrivedWaitsForTheOwner() async throws {
        defer { MockSocket.forgets = false }
        let computers = await started()
        let home = computers.model
        MockSocket.cutSends = [.unheard]
        home.send(text: "long ago", topic: "t-running")
        await until("it went") { self.sends("long ago") == 1 }
        computers.choose(try worker(computers, desk))
        MockSocket.forgets = true
        computers.choose(computers.all[0])
        await until("it says so") { self.message(home, "long ago")?.error == ChatState.unconfirmed }
        XCTAssertEqual(sends("long ago"), 2)
        let failed = try XCTUnwrap(message(home, "long ago"))
        XCTAssertTrue(home.mayRunTwice(failed))
        XCTAssertEqual(home.sendAgainNote(failed), AppModel.words.againTwice)
        await home.session?.reconnect()
        await online(computers)
        XCTAssertEqual(sends("long ago"), 2, "never by itself")
        home.resend(failed)
        await until("taken") { self.message(home, "long ago")?.delivery == .accepted }
        XCTAssertEqual(sends("long ago"), 3)
    }

    private func pairAgain(_ computers: Computers) throws {
        computers.model.pair(try XCTUnwrap(PairingLink(server: "mock.invalid", code: MockServer.code)), deviceName: "Test")
    }

    /// The same server, paired with again, knows this iPhone as another device, and can't say what the last one sent.
    func testAfterPairingAgainWhatWentUnansweredMayHaveArrived() async throws {
        defer { MockSocket.forgets = false }
        let computers = await started()
        let model = computers.model
        MockSocket.cutSends = [.unheard]
        model.send(text: "once only", topic: "t-running")
        await until("it went, and its link dropped") { self.sends("once only") == 1 && !model.isOnline }
        MockSocket.forgets = true
        try pairAgain(computers)
        await until("it says so") { self.message(model, "once only")?.error == ChatState.unconfirmed }
        XCTAssertEqual(keychain.load()?.device, "mock-device")

        // Kept so across a launch.
        model.flush()
        model.leave()
        let again = launch().model
        again.start()
        await until("online again") { again.isOnline && again.synced }
        let failed = try XCTUnwrap(message(again, "once only"))
        XCTAssertEqual(again.sendAgainNote(failed), AppModel.words.againTwice)
        XCTAssertEqual(sends("once only"), 2)
        again.resend(failed)
        await until("taken") { self.message(again, "once only")?.delivery == .accepted }
        XCTAssertEqual(sends("once only"), 3)
    }

    /// Longer than a test takes: a clip goes up until the test sets 0.
    private let held: UInt64 = 600_000

    /// A message with a clip that went and was not answered, its clip on its way up again, for as long as it is `held`.
    private func uploadingAgain(_ computers: Computers, _ text: String) async throws -> String {
        // Chosen, its link comes back to it, and not to another computer.
        computers.choose(computers.all[0])
        await online(computers)
        let model = computers.model
        MockSocket.cutSends = [.unheard]
        MockSocket.uploads.delay = 0
        model.send(text: text, topic: "t-running", attachments: [try clip()])
        await until("it went, and its link dropped") { self.sends(text) == 1 && !model.isOnline }
        MockSocket.uploads.delay = held
        let client = try XCTUnwrap(message(model, text)?.clientId)
        await until("its clip goes up again") { model.isOnline && model.uploadTasks[client] != nil }
        return client
    }

    func testAClipGoingUpAgainAsTheOwnerPairsAgainDoesNotRunItsMessageTwice() async throws {
        defer { MockSocket.forgets = false }
        let computers = await started()
        let model = computers.model
        let client = try await uploadingAgain(computers, "a clip, then paired again")
        // Never written: it goes by itself, once.
        model.send(text: "a clip never written", topic: "t-running", attachments: [try clip()])
        MockSocket.forgets = true
        try pairAgain(computers)
        XCTAssertNotNil(model.uploadTasks[client], "still going up")
        MockSocket.uploads.delay = 0
        await until("it says so") { self.message(model, "a clip, then paired again")?.error == ChatState.unconfirmed }
        await until("the other goes") { self.message(model, "a clip never written")?.delivery == .accepted }
        XCTAssertEqual(sends("a clip, then paired again"), 2)
        XCTAssertEqual(sends("a clip never written"), 1)
        // The owner's own Send again goes, its clip first.
        let failed = try XCTUnwrap(message(model, "a clip, then paired again"))
        XCTAssertTrue(model.mayRunTwice(failed))
        model.resend(failed)
        await until("taken") { self.message(model, "a clip, then paired again")?.delivery == .accepted }
        XCTAssertEqual(sends("a clip, then paired again"), 3)
    }

    /// The IDs Vendetta gave them, by client ID.
    private var shownIds: [String: String] = [:]

    /// The chat shows that Vendetta took the message.
    private func showTaken(_ client: String, _ text: String, outcome: JSON = "accepted") throws {
        let id = shownIds[client] ?? "90000000000000000\(shownIds.count + 1)"
        shownIds[client] = id
        let shown: JSON = [
            "id": .string(id), "topic": "t-running", "from": "owner",
            "ts": .number(Double(Int(Date().timeIntervalSince1970 * 1000))), "kind": "video", "format": "plain", "text": .string(text),
            "client_id": .string(client), "outcome": outcome,
            "blobs": [["id": .string("clip-\(id)"), "mime": "video/quicktime", "size": 12_288, "file_name": "clip.mov", "duration_ms": 4_000]],
        ]
        try XCTUnwrap(MockSocket.live).event(["type": "message", "message": shown])
    }

    func testAMessageTheChatShowsTakenAsItsClipGoesUpAgainStaysTaken() async throws {
        let computers = await started()
        let model = computers.model
        let text = "a clip taken meanwhile"
        let client = try await uploadingAgain(computers, text)
        try pairAgain(computers)
        await until("paired") { self.keychain.load()?.device == "mock-device" }
        await online(computers)
        try showTaken(client, text)
        await until("taken") { self.message(model, text)?.delivery == .accepted }
        XCTAssertNotNil(model.uploadTasks[client], "still going up")
        MockSocket.uploads.delay = 0
        await until("its clip is up") { model.uploadTasks[client] == nil }
        let shown = try XCTUnwrap(message(model, text))
        XCTAssertEqual(shown.delivery, .accepted)
        XCTAssertFalse(shown.offersSendAgain)
        XCTAssertEqual(sends(text), 1)
    }

    /// The owner's stop, or a clip refused, comes too late for a message Vendetta has.
    func testAMessageTakenAsItsClipGoesUpAgainStaysTakenWhenTheUploadIsCancelledOrFails() async throws {
        let computers = await started()
        let model = computers.model
        for cancels in [true, false] {
            let text = cancels ? "taken, then cancelled" : "taken, then refused"
            let client = try await uploadingAgain(computers, text)
            try showTaken(client, text)
            await until("taken") { self.message(model, text)?.delivery == .accepted }
            XCTAssertNotNil(model.uploadTasks[client], "still going up")
            if cancels { model.cancelUpload(try XCTUnwrap(message(model, text))) }
            await until("its upload is over") {
                // Refused once, it goes from its start again; refused again, it is over.
                if !cancels {
                    model.receiveUploadStatus(["type": "upload_status", "upload": .string(AppModel.uploadId(client, 0)), "received": 0, "complete": false, "message": "Refused"])
                }
                return model.uploadTasks[client] == nil
            }
            XCTAssertEqual(message(model, text)?.delivery, .accepted)
            MockSocket.uploads.delay = 0
            await model.session?.reconnect()
            await online(computers)
            XCTAssertEqual(sends(text), 1, "answered: it goes no more")
        }
    }

    private func lost(_ client: String) -> JSON {
        ["client_id": .string(client), "id": shownIds[client].map(JSON.string) ?? .null, "topic": "t-running"]
    }

    /// A message a restart lost as its clip goes up again, the chat still showing the copy that was lost.
    private func lostAsItsClipGoesUp(_ computers: Computers, _ text: String) async throws -> String {
        let model = computers.model
        let client = try await uploadingAgain(computers, text)
        try showTaken(client, text, outcome: .null)
        await until("queued") { self.message(model, text)?.delivery == .queued }
        try XCTUnwrap(MockSocket.live).push(["type": "lost", "sends": [lost(client)]])
        await until("heard") { self.message(model, text)?.delivery == .sending }
        XCTAssertNotNil(model.uploadTasks[client], "still going up")
        return client
    }

    func testAMessageLostAsItsClipGoesUpAgainGoesOnceTheClipIsUp() async throws {
        let computers = await started()
        let model = computers.model
        let text = "a clip lost meanwhile"
        let client = try await lostAsItsClipGoesUp(computers, text)
        MockSocket.uploads.delay = 0
        await until("it went") { self.message(model, text)?.delivery == .accepted }
        XCTAssertEqual(sends(text), 2)
        XCTAssertEqual(model.state.messages["t-running"]?.filter { $0.clientId == client }.count, 1)
    }

    func testAMessageLostAsItsClipGoesUpAgainWaitsForTheOwnerOnceCancelledAndGoesOncePairedAgain() async throws {
        defer { MockSocket.forgets = false }
        let computers = await started()
        let model = computers.model
        _ = try await lostAsItsClipGoesUp(computers, "lost, then cancelled")
        model.cancelUpload(try XCTUnwrap(message(model, "lost, then cancelled")))
        XCTAssertEqual(message(model, "lost, then cancelled")?.delivery, .failed)
        _ = try await lostAsItsClipGoesUp(computers, "lost, then paired again")
        MockSocket.forgets = true
        try pairAgain(computers)
        MockSocket.uploads.delay = 0
        // Vendetta said it never ran: to any device it is new.
        await until("it went") { self.message(model, "lost, then paired again")?.delivery == .accepted }
        XCTAssertEqual(sends("lost, then cancelled"), 1)
        XCTAssertEqual(sends("lost, then paired again"), 2)
    }

    /// Sent again once its clip is up, the lost copy no longer stands for a message Vendetta has.
    func testALostMessageWhoseLinkDropsAsItGoesAgainWaitsForTheOwnerOncePairedAgain() async throws {
        defer { MockSocket.forgets = false }
        let computers = await started()
        let model = computers.model
        let text = "lost, then dropped"
        let client = try await lostAsItsClipGoesUp(computers, text)
        MockSocket.cutSends = [.unheard]
        MockSocket.uploads.delay = 0
        await until("it went, and its link dropped") { self.sends(text) == 2 && !model.isOnline }
        MockSocket.forgets = true
        try pairAgain(computers)
        await until("it says so") { self.message(model, text)?.error == ChatState.unconfirmed }
        let failed = try XCTUnwrap(message(model, text))
        XCTAssertTrue(failed.offersSendAgain)
        XCTAssertEqual(failed.blobs.count, 1)
        XCTAssertEqual(model.state.messages["t-running"]?.filter { $0.clientId == client }.count, 1)
        XCTAssertEqual(sends(text), 3)
        model.resend(failed)
        await until("taken") { self.message(model, text)?.delivery == .accepted }
        XCTAssertEqual(sends(text), 4)
        XCTAssertEqual(MockSocket.sends.last?["attachments"].array?.count, 1, "with its clip")
    }

    /// Vendetta lists a lost message on every connection until it arrives, and a snapshot shows its lost copy again.
    func testALostMessageWhoseUploadTheOwnerCancelledNeverGoesByItself() async throws {
        defer { MockSocket.lost = [] }
        let computers = await started()
        let text = "cancelled for good"
        let client = try await lostAsItsClipGoesUp(computers, text)
        computers.model.cancelUpload(try XCTUnwrap(message(computers.model, text)))
        MockSocket.uploads.delay = 0
        MockSocket.lost = [lost(client)]
        computers.model.flush()
        computers.model.leave()

        // Another launch.
        let model = launch().model
        model.start()
        await until("online again") { model.isOnline && model.synced }
        func listedAgain() async throws {
            try showTaken(client, text, outcome: .null)
            await until("its lost copy shows") { self.message(model, text)?.delivery == .queued }
            try XCTUnwrap(MockSocket.live).push(["type": "lost", "sends": [lost(client)]])
            await until("no longer") { self.message(model, text)?.delivery != .queued }
        }
        try await listedAgain()
        XCTAssertEqual(message(model, text)?.delivery, .failed)
        XCTAssertEqual(message(model, text)?.error, AppModel.uploadCancelled)
        XCTAssertNil(model.uploadTasks[client])
        XCTAssertEqual(sends(text), 1)

        // Discarded, it does not come back either.
        model.discard(try XCTUnwrap(message(model, text)))
        try await listedAgain()
        XCTAssertNil(message(model, text))
        XCTAssertNil(model.uploadTasks[client])
        XCTAssertEqual(sends(text), 1)
    }

    func testAMessageLostAndCancelledGoesOnceTheOwnerSendsItAgain() async throws {
        let computers = await started()
        let model = computers.model
        let client = try await lostAsItsClipGoesUp(computers, "cancelled, then sent")
        model.cancelUpload(try XCTUnwrap(message(model, "cancelled, then sent")))
        MockSocket.uploads.delay = 0
        model.resend(try XCTUnwrap(message(model, "cancelled, then sent")))
        XCTAssertNil(model.uploadSends[client]?.cancelled)
        await until("taken") { self.message(model, "cancelled, then sent")?.delivery == .accepted }
        XCTAssertEqual(sends("cancelled, then sent"), 2)
        XCTAssertEqual(MockSocket.sends.last?["attachments"].array?.count, 1, "with its clip")
    }

    func testAfterPairingAgainAStopThatWentUnansweredIsUncertain() async throws {
        let computers = await started()
        defer { MockSocket.stopped.remove("t-thinking") }
        MockSocket.cutRequests = [.taken]
        let before = MockSocket.stopsAndInterrupts.count
        let model = computers.model
        let stop = Task { await model.stop(topic: "t-thinking") }
        await until("it went, and its link dropped") { MockSocket.cutRequests.isEmpty && !model.isOnline }
        try pairAgain(computers)
        await stop.value
        XCTAssertEqual(model.toast?.isError, true, "it says so")
        await online(computers)
        XCTAssertTrue(model.unansweredRequests.isEmpty)
        XCTAssertEqual(MockSocket.stopsAndInterrupts.count, before + 1, "never by itself")
    }

    /// Every computer knows this iPhone by its pairing with the coordinator.
    func testAfterPairingWithTheCoordinatorAgainEachComputersMessagesWaitForTheOwner() async throws {
        defer { MockSocket.forgets = false }
        let computers = await started()
        let home = computers.model
        MockSocket.cutSends = [.unheard, .unheard]
        home.send(text: "for the coordinator", topic: "t-running")
        await until("it went") { self.sends("for the coordinator") == 1 && !home.isOnline }
        computers.choose(try worker(computers, desk))
        await online(computers)
        let chosen = computers.model
        chosen.send(text: "for desk", topic: "t-running")
        await until("it went too") { self.sends("for desk") == 1 && !chosen.isOnline }
        home.send(text: "never written", topic: "t-running")
        MockSocket.forgets = true
        try pairAgain(computers)
        XCTAssertTrue(computers.model === home)
        await until("it says so") { self.message(home, "for the coordinator")?.error == ChatState.unconfirmed }
        await online(computers)
        await until("it goes") { self.message(home, "never written")?.delivery == .accepted }
        computers.choose(try worker(computers, desk))
        await until("desk's says so too") { self.message(chosen, "for desk")?.error == ChatState.unconfirmed }
        XCTAssertEqual(sends("never written"), 1)
        XCTAssertEqual(sends("for the coordinator"), 2)
        XCTAssertEqual(sends("for desk"), 2)
        XCTAssertTrue(chosen.mayRunTwice(try XCTUnwrap(message(chosen, "for desk"))))
    }

    func testAnUploadsWaitForALinkDoesNotRunOutWhileAnotherComputerIsChosen() async throws {
        let computers = await started()
        let home = computers.model
        computers.choose(try worker(computers, desk))
        let waited = Task { await home.waitOnline(seconds: 0) }
        await online(computers)
        computers.choose(computers.all[0])
        let linked = await waited.value
        XCTAssertTrue(linked)
    }

    /// Each computer numbers its own chats: one's share is no other's.
    func testAShareForAChatWaitsForThatChatsComputer() async throws {
        let computers = await started()
        let home = computers.model
        let queue = ShareQueue(root: directory.appendingPathComponent("Share"))
        computers.shares = { queue }
        MockFleet.setDown(true)
        await until("offline") { !home.isOnline }
        let share = try queue.begin()
        try share.commit(target: .chat(id: "t-running"), caption: "shared words")
        computers.choose(try worker(computers, desk))
        await online(computers)
        computers.model.takeShares(from: queue)
        XCTAssertEqual(queue.pendingShares().count, 1)
        XCTAssertNil(message(computers.model, "shared words"))
        MockFleet.setDown(false)
        computers.choose(computers.all[0])
        await online(computers)
        computers.model.takeShares(from: queue)
        await until("it went") { self.message(home, "shared words")?.delivery == .accepted }
        XCTAssertTrue(queue.pendingShares().isEmpty)
    }

    /// Taken, its files still being prepared as the owner goes elsewhere.
    func testAShareBeingPreparedGoesOnceToItsOwnComputer() async throws {
        let computers = await started()
        let home = computers.model
        let queue = ShareQueue(root: directory.appendingPathComponent("Share"))
        computers.shares = { queue }
        let note = directory.appendingPathComponent("note.txt")
        try Data("notes".utf8).write(to: note)
        let share = try queue.begin()
        try share.add(file: note)
        try share.commit(target: .chat(id: "t-running"), caption: "shared words")
        home.takeShares()
        XCTAssertTrue(queue.pendingShares().isEmpty, "taken")
        XCTAssertNil(message(home, "shared words"), "not sent yet")
        computers.choose(try worker(computers, desk))
        XCTAssertFalse(computers.keepsShare(share.id, from: home))
        XCTAssertTrue(computers.keepsShare(share.id, from: computers.model), "the coordinator's, should the app end now")
        await online(computers)
        computers.model.takeShares()
        await until("prepared") { self.message(home, "shared words") != nil }
        XCTAssertNil(message(computers.model, "shared words"))
        computers.choose(computers.all[0])
        await until("it went") { self.message(home, "shared words")?.delivery == .accepted }
        XCTAssertEqual(sends("shared words"), 1)
        XCTAssertFalse(queue.holds(share.id))
    }

    /// Written with the server away, over a restart of the app: each goes once, in the order written, the clip and the
    /// voice note too, and one cancelled never.
    func testWhatWasWrittenOfflineGoesByItselfOnceInOrder() async throws {
        MockSocket.uploads.chunk = 4096
        let first = await started()
        MockFleet.setDown(true)
        await until("offline") { !first.model.isOnline }
        let voice = OutgoingAttachment(kind: .voice, mime: "audio/mp4", data: Data("speech".utf8), fileName: nil, duration: 2)
        first.model.send(text: "waits one", topic: "t-running", attachments: [try clip()])
        first.model.send(text: "", topic: "t-running", attachments: [voice])
        first.model.send(text: "waits two", topic: "t-running", attachments: [])
        first.model.send(text: "thought better", topic: "t-running", attachments: [])
        first.model.send(text: "waits three", topic: "t-running", attachments: [])
        let texts = ["waits one", "waits two", "thought better", "waits three"]
        await until("they wait") { texts.allSatisfy { self.message(first.model, $0)?.isHeld == true } }
        XCTAssertNil(message(first.model, "waits two")?.error)
        let regretted = try XCTUnwrap(message(first.model, "thought better"))
        XCTAssertTrue(first.model.canCancel(regretted))
        first.model.cancelWaiting(regretted)
        XCTAssertNil(message(first.model, "thought better"))
        let before = MockSocket.sends.count
        XCTAssertEqual(texts.map(sends), [0, 0, 0, 0])
        first.model.leave()

        let again = launch()
        again.model.start()
        await until("kept over the restart") { self.message(again.model, "waits three")?.isHeld == true }
        MockFleet.setDown(false)
        await online(again)
        await until("they went") { self.message(again.model, "waits three")?.delivery == .accepted }
        let went = MockSocket.sends.dropFirst(before)
        XCTAssertEqual(went.map { $0["text"].string ?? "" }, ["waits one", "", "waits two", "waits three"])
        XCTAssertEqual(Set(went.compactMap { $0["client_id"].string }).count, 4)
        XCTAssertTrue(again.model.state.held.isEmpty)
    }

    /// Written as the link dies, before the app knows: the second doesn't pass the first on the next link. The first may
    /// be written before the link is gone: unanswered, it goes again under its ID, and is taken once.
    func testWhatWasWrittenAsTheLinkDiedGoesInOrder() async throws {
        let computers = await started()
        let home = computers.model
        MockFleet.setDown(true)
        let texts = ["dying one", "dying two", "dying three"]
        for text in texts { home.send(text: text, topic: "t-running", attachments: []) }
        await until("the first waits, or went") {
            !home.isOnline && (self.message(home, texts[0])?.isHeld == true || self.sends(texts[0]) == 1)
        }
        MockFleet.setDown(false)
        // What a dead link was to say of it further is lost: that it was taken is known.
        await until("all were taken") {
            texts.allSatisfy { text in
                guard let message = self.message(home, text), let client = message.clientId else { return false }
                return MockSocket.taken[client] == message.id
            }
        }
        var went: [(id: String?, text: String?)] = []
        for send in MockSocket.sends where !went.contains(where: { $0.id == send["client_id"].string }) {
            went.append((send["client_id"].string, send["text"].string))
        }
        XCTAssertEqual(went.map(\.text), texts)
    }

    /// The coordinator answers, but the chat's computer is away: its messages wait on, voice notes' audio kept however many.
    func testWhatWaitsForAComputerThatIsAwayGoesOnceItIsBack() async throws {
        defer { MockFleet.setVmLinked(true) }
        let computers = await started()
        let home = computers.model
        MockFleet.setDown(true)
        await until("offline") { !home.isOnline }
        home.send(text: "for vm", topic: "t-running", attachments: [])
        for _ in 0..<22 {
            let voice = OutgoingAttachment(kind: .voice, mime: "audio/mp4", data: Data("speech".utf8), fileName: nil, duration: 2)
            home.send(text: "", topic: "t-running", attachments: [voice])
        }
        await until("they wait") { home.state.held.count == 23 }
        home.keepVoiceNotesBounded()
        let blobs = home.state.messages["t-running"]?.filter(\.isHeld).flatMap(\.blobs) ?? []
        XCTAssertEqual(blobs.filter { home.blobs.isKept($0.id) }.count, 22)
        MockFleet.setVmLinked(false)
        MockFleet.setDown(false)
        await online(computers)
        await until("vm is away") { home.unreachableWorker(home.state.topics["t-running"]) != nil }
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(sends("for vm"), 0)
        XCTAssertEqual(message(home, "for vm")?.isHeld, true)
        MockFleet.setVmLinked(true)
        await until("they went") { home.state.held.isEmpty && self.message(home, "for vm")?.delivery == .accepted }
        XCTAssertEqual(sends("for vm"), 1)
        await until("the notes too") { MockSocket.sends.filter { $0["text"].string == nil }.count == 22 }
    }

    /// The clip's upload loses its server: it waits, and goes on from there, before what was written after it.
    func testAClipWhoseServerGoesAwayWaitsAndGoesFirst() async throws {
        MockSocket.uploads.chunk = 4096
        let computers = await started()
        let home = computers.model
        MockFleet.setDown(true)
        await until("offline") { !home.isOnline }
        home.send(text: "clip first", topic: "t-running", attachments: [try clip()])
        home.send(text: "then words", topic: "t-running", attachments: [])
        XCTAssertEqual(message(home, "clip first")?.isHeld, true)
        XCTAssertEqual(message(home, "then words")?.isHeld, true, "behind the clip, at once")
        MockFleet.setDown(false)
        await until("both went") { self.message(home, "then words")?.delivery == .accepted }
        XCTAssertEqual(MockSocket.sends.suffix(2).compactMap { $0["text"].string }, ["clip first", "then words"])
        XCTAssertEqual(sends("clip first"), 1)
    }

    /// An answer from the lock screen connects to the coordinator behind the computer on screen, whose shares these are.
    func testALockScreenAnswerLeavesTheSharesToTheComputerOnScreen() async throws {
        let computers = await started()
        let home = computers.model
        computers.choose(try worker(computers, desk))
        await online(computers)
        let queue = ShareQueue(root: directory.appendingPathComponent("Share"))
        computers.shares = { queue }
        computers.model.saveShareTargets()
        let offered = queue.targets()
        XCTAssertFalse(offered.recent.isEmpty)
        let share = try queue.begin()
        try share.commit(target: .chat(id: "t-running"), caption: "for desk")
        let answer = Task { await computers.answer(topic: "t-running", message: "gone", data: "x") }
        await until("connected behind") { home.isOnline }
        XCTAssertEqual(queue.pendingShares().map(\.id), [share.id])
        _ = await answer.value
        XCTAssertNil(home.session)
        XCTAssertEqual(queue.pendingShares().map(\.id), [share.id])
        XCTAssertFalse(computers.keepsShare(share.id, from: computers.model))
        XCTAssertEqual(queue.targets(), offered)
        computers.model.takeShares()
        await until("it went") { self.message(computers.model, "for desk")?.delivery == .accepted }
        XCTAssertNil(message(home, "for desk"))
    }

    /// The first of two answers done leaves the link to the second.
    func testTwoLockScreenAnswersShareTheirLink() async throws {
        let computers = await started()
        let home = computers.model
        computers.choose(try worker(computers, desk))
        await online(computers)
        // Already closed, the first is over as soon as it is connected.
        home.cleared.insert("closed")
        XCTAssertNil(home.session)
        let slow = Task { await computers.answer(topic: "t-running", message: "gone", data: "x") }
        // Both wait for the one connection: asked for once it is up, the second would have it made anew, and end last.
        while home.session == nil { await Task.yield() }
        _ = await computers.answer(topic: "t-running", message: "closed", data: "x")
        XCTAssertNotNil(home.session, "the other still waits for its reply")
        _ = await slow.value
        XCTAssertNil(home.session)
    }

    func testAPushFromAComputerNotListedOpensNoChatByItsNumber() async throws {
        let computers = await started()
        let unknown = "ffeeddccbbaa9988"
        // Before a choice, and after one.
        computers.model.openPush(["topic": "t-lead", "worker": unknown])
        XCTAssertTrue(computers.model.path.isEmpty)
        computers.choose(try worker(computers, desk))
        await online(computers)
        let chosen = computers.model
        chosen.openPush(["topic": "t-lead", "worker": unknown])
        XCTAssertTrue(computers.model === chosen)
        XCTAssertTrue(chosen.path.isEmpty)
        XCTAssertEqual(chosen.toast?.isError, true)
        // Its key finds it wherever it is listed.
        chosen.openPush(["topic": "t-lead", "fleet_key": "fleet-t-coach", "worker": unknown])
        XCTAssertEqual(chosen.path, [.topic("t-coach")])
    }

    /// The coordinator updates the lock screen and notifies, so it hears of new tokens though another computer is on screen.
    func testTheCoordinatorHearsNewTokensWhileAnotherComputerIsChosen() async throws {
        MockSocket.showsLive = true
        let computers = await started()
        let home = computers.model
        MockSocket.cutSends = [.unheard]
        home.send(text: "waits", topic: "t-running")
        await until("it went, and its link dropped") { self.sends("waits") == 1 && !home.isOnline }
        computers.choose(try worker(computers, desk))
        await online(computers)
        await until("told once connected") { computers.reported }
        func told(_ type: String) -> [JSON] { MockSocket.tokens.filter { !$0.worker && $0.frame["type"].string == type }.map(\.frame) }
        MockSocket.tokens = []
        MockFleet.setDown(true)
        computers.model.registerPush(token: Data([0xab, 0xcd]), sandbox: true)
        await until("it says it has not") { !computers.reported }
        XCTAssertTrue(told("push_token").isEmpty)
        MockFleet.setDown(false)
        computers.tokensChanged()
        await until("told") { computers.reported }
        XCTAssertEqual(told("push_token").last?["token"].string, "abcd")
        XCTAssertFalse(told("live").isEmpty)
        XCTAssertFalse(MockSocket.tokens.contains { $0.worker && $0.frame["type"] == "live" }, "desk updates none")
        XCTAssertEqual(home.liveRegistration?.start, true)
        XCTAssertEqual(computers.name, "desk")
        XCTAssertNil(home.session)
        XCTAssertEqual(sends("waits"), 1, "what waits there still waits")
    }

    /// Left just as the link comes up, its welcome is read too late.
    func testAWelcomeAfterLeavingDoesNotUseUpTheResend() async throws {
        let computers = await started()
        let home = computers.model
        MockSocket.cutSends = [.unheard]
        home.send(text: "left early", topic: "t-running")
        await until("it went, and its link dropped") { self.sends("left early") == 1 && !home.isOnline }
        let late = home.sessions
        computers.choose(try worker(computers, desk))
        // On screen again, so only the session tells the late welcome from its own.
        computers.choose(computers.all[0])
        let welcome: JSON = ["type": "welcome", "epoch": "mock", "seq": .number(Double(home.state.seq)), "device": "mock-device"]
        home.take(welcome, text: welcome.serialized(), from: late)
        XCTAssertEqual(sends("left early"), 1)
        await until("it went") { self.message(home, "left early")?.delivery == .accepted }
        XCTAssertEqual(sends("left early"), 2)
    }

    /// One that was online and drops once may only have blinked: nothing is said through its first new try.
    func testABlinkOfTheLinkSaysNothing() async throws {
        let computers = await started()
        let model = computers.model
        MockSocket.cutSends = [.unheard]
        model.send(text: "blinks", topic: "t-running")
        await until("its link dropped") { !model.isOnline }
        var said = false
        await until("back") {
            said = said || computers.unreached != nil
            return model.isOnline
        }
        XCTAssertFalse(said)
    }

    /// Chosen or not, the computer is never left by itself: the app says it can't be reached and offers the others,
    /// and what waits goes to it once, under its own ID.
    func testAComputerOutOfReachIsWaitedForAndTheOthersOffered() async throws {
        for chosen in [false, true] {
            MockSocket.resetRecords()
            let computers = await started()
            if chosen {
                computers.choose(computers.all[0])
                await online(computers)
            }
            XCTAssertNil(computers.unreached)
            let model = computers.model
            let text = "waits, chosen \(chosen)"
            MockSocket.cutSends = [.unheard]
            model.send(text: text, topic: "t-running")
            await until("it went, and its link dropped") { self.sends(text) == 1 && !model.isOnline }
            let client = message(model, text)?.clientId
            MockFleet.setDown(true)
            await until("it says so") { computers.unreached == "Can't reach Coordinator. Choose another" }
            // Through every try.
            for _ in 0..<60 {
                XCTAssertNotNil(computers.unreached)
                try await Task.sleep(nanoseconds: 20_000_000)
            }
            XCTAssertEqual(computers.name, "Coordinator")
            XCTAssertEqual(message(model, text)?.delivery, .sending)
            MockFleet.setDown(false)
            await until("it went") { self.message(model, text)?.delivery == .accepted }
            XCTAssertNil(computers.unreached)
            XCTAssertEqual(MockSocket.sends.filter { $0["text"].string == text }.map { $0["client_id"].string }, [client, client])
            XCTAssertEqual((model.factory as? MockServer)?.live?.worker, false)

            // The owner's choice is what moves it.
            MockFleet.setDown(true)
            await until("offline") { !model.isOnline }
            computers.choose(try worker(computers, desk))
            await online(computers)
            XCTAssertNil(computers.unreached)
            MockFleet.setDown(false)
            computers.model.leave()
            defaults.removePersistentDomain(forName: suite)
        }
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

    /// Before a choice a tapped push chooses nothing.
    func testATappedPushChoosesNoComputerBeforeTheOwnerDid() async throws {
        let computers = await started()
        let model = computers.model
        model.openPush(["topic": "t-new", "worker": desk])
        XCTAssertTrue(computers.model === model)
        XCTAssertNil(model.chosen)
        XCTAssertNotNil(model.pendingPush, "it waits for its chat")
        XCTAssertNil(launch().model.chosen, "none kept")
        model.openPush(["topic": "t-lead", "fleet_key": "fleet-t-lead", "worker": desk])
        XCTAssertEqual(model.path, [.topic("t-lead")])
    }

    /// The chosen computer has a moment to list a chat just started.
    func testAPushForANewChatWaitsAMomentBeforeItSwitches() async throws {
        let computers = await started()
        computers.choose(try worker(computers, desk))
        let chosen = computers.model
        XCTAssertTrue(chosen.state.topics.isEmpty)
        chosen.openPush(["topic": "t-other", "fleet_key": "fleet-t-coach"])
        XCTAssertTrue(computers.model === chosen)
        await until("listed, and open") { chosen.path == [.topic("t-coach")] }
        AppModel.pushMoment = 100_000_000
        chosen.openPush(["topic": "t-lead", "fleet_key": "fleet-t-unlisted"])
        XCTAssertTrue(computers.model === chosen)
        await until("switched") { computers.name == "Coordinator" }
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
        let left = computers.model
        left.log.showList()
        await until("the log's chats") { left.log.list?.chats.isEmpty == false }
        left.log.hideList()
        // Kept on this phone, and once more as the pairing ends.
        let log = LogStore(beside: ComputerStores.at(directory, Computer(id: desk, name: "desk")).persistence)
        await until("kept") { !log.load().isEmpty }
        left.log.showList()
        MockLog.shared.say("c-parity", "One more")
        try await Task.sleep(for: .milliseconds(300))
        left.log.hideList()
        computers.model.unpair()
        XCTAssertNil(left.log.list)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertFalse(FileManager.default.fileExists(atPath: log.url.path))
        XCTAssertNil(keychain.load())
        XCTAssertFalse(computers.model.hasCredentials)
        XCTAssertTrue(computers.workers.isEmpty)
        XCTAssertNil(computers.model.chosen)
        let kept = ComputerStores.at(directory, Computer(id: desk, name: "desk"))
        XCTAssertNil(kept.defaults.dictionary(forKey: AppModel.draftsKey))
        XCTAssertNil(kept.persistence.load())
    }
}
