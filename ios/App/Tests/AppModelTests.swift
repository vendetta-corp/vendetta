import AVFoundation
import VendettaKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Vendetta

/// Every async test also throws: isim's XCTest retains an error argument from
/// each async test's completion, which a non-throwing test never passes, so
/// the run crashed now and then on whatever that register held.
@MainActor
final class AppModelTests: XCTestCase {
    var directory: URL!

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        // Xcode runs every test in one process (isim one each): the mock's projects are
        // made from this test's settings, never kept from an earlier test's.
        MockSocket.resetRecords()
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
    }

    func model(paired: Bool = true, paths: PathSource? = nil) -> AppModel {
        AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(
                paired ? StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d") : nil),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")),
            paths: paths)
    }

    /// A file shared from another app waits for a new chat: one this device
    /// can't read as a video goes as a file, one past the upload limit says why.
    func testASharedFileWaitsForANewChatAndATooLargeOneSaysWhy() async throws {
        let model = model()
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let clip = directory.appendingPathComponent("clip.mp4")
        try Data(repeating: 1, count: 64).write(to: clip)
        model.receiveShared(clip)
        let shared = await wait { model.shared != nil && model.preparing == 0 }
        XCTAssertTrue(shared)
        XCTAssertEqual(model.shared?.count, 1)
        XCTAssertEqual(model.shared?.first?.kind, .document)
        XCTAssertEqual(model.shared?.first?.mime, "video/mp4")
        XCTAssertEqual(model.shared?.first?.fileName, "clip.mp4")
        model.shared = nil
        let huge = directory.appendingPathComponent("huge.pdf")
        FileManager.default.createFile(atPath: huge.path, contents: nil)
        let handle = try FileHandle(forWritingTo: huge)
        try handle.truncate(atOffset: UInt64(FilePreparation.maxBytes + 1))
        try handle.close()
        model.receiveShared(huge)
        let said = await wait { model.toast != nil && model.preparing == 0 }
        XCTAssertTrue(said)
        XCTAssertNil(model.shared)
        XCTAssertEqual(model.toast?.text, "huge.pdf: Attachments must be at most 256 MB.")
    }

    /// The snapshot's harnesses name and draw each agent: a logo is fetched
    /// the first time something draws it, those asked together in one batch,
    /// and kept on disk, where a later start finds it without asking; an id
    /// no harness has is named as itself and has no logo, so it draws the
    /// generic icon; sandboxes offer only harnesses with `sandboxes`.
    func testHarnessLogosAreFetchedWhenDrawnAndCachedAndAnUnknownHarnessIsItsId() async throws {
        MockSocket.logoFetches = 0
        let model = model()
        model.start()
        _ = await wait { !model.harnesses.isEmpty }
        // Nothing drew one yet: nothing is fetched.
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(MockSocket.logoFetches, 0)
        let codex = model.harnesses.harness("codex"), claude = model.harnesses.harness("claude")
        for blob in [HarnessLogos.blob(codex, dark: false), HarnessLogos.blob(codex, dark: true), HarnessLogos.blob(claude, dark: true)] {
            model.logos.want(try XCTUnwrap(blob))
        }
        let loaded = await wait {
            model.logos.image(codex, dark: false) != nil && model.logos.image(codex, dark: true) != nil
                && model.logos.image(claude, dark: false) != nil
        }
        XCTAssertTrue(loaded)
        // Each asked once: codex's two, and claude's one, which dark mode draws too.
        _ = await wait(2) { MockSocket.logoFetches > 3 }
        XCTAssertEqual(MockSocket.logoFetches, 3)
        XCTAssertNotIdentical(model.logos.image(codex, dark: true), model.logos.image(codex, dark: false))
        XCTAssertIdentical(model.logos.image(claude, dark: true), model.logos.image(claude, dark: false))
        XCTAssertEqual(model.logos.menuImage(claude)?.size, CGSize(width: HarnessLogos.menuSide, height: HarnessLogos.menuSide))
        model.logos.want(try XCTUnwrap(HarnessLogos.blob(claude, dark: false)))
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(MockSocket.logoFetches, 3)

        XCTAssertEqual(model.harnessName("claude"), "Claude")
        XCTAssertEqual(model.harnessName("pi-agent"), "pi-agent")
        XCTAssertNil(HarnessLogos.blob(model.harnesses.harness("pi-agent"), dark: false))
        XCTAssertNil(model.logos.menuImage(model.harnesses.harness("pi-agent")))

        XCTAssertEqual(model.sandboxProvider(""), "claude")
        XCTAssertEqual(model.sandboxProvider("codex"), "claude")
        XCTAssertEqual(model.sandboxOnly, "Claude only")

        // A later start reads them from the disk cache when the list arrives, asking for none.
        var asked: [String] = []
        let later = HarnessLogos(cache: model.blobs) { id in
            asked.append(id)
            return nil
        }
        later.list(model.harnesses)
        XCTAssertNotNil(later.image(claude, dark: false))
        XCTAssertNotNil(later.image(codex, dark: true))
        later.want(try XCTUnwrap(HarnessLogos.blob(claude, dark: false)))
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(asked, [])
    }

    /// A network the test changes by hand.
    @MainActor
    final class FakePaths: PathSource {
        var changed: (@MainActor (NetworkPath) -> Void)?
        func start(_ changed: @escaping @MainActor (NetworkPath) -> Void) { self.changed = changed }
    }

    /// The network coming back or moving to another interface replaces the
    /// link at once; the first report and a lost network do not.
    func testANetworkChangeReconnectsAtOnce() async throws {
        let paths = FakePaths()
        let model = model(paths: paths)
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let wifi = NetworkPath(satisfied: true, interfaces: ["en0", "utun3"])
        paths.changed?(wifi)
        let first = try XCTUnwrap(MockSocket.live)
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertTrue(MockSocket.live === first, "the first report only says how things are")
        paths.changed?(NetworkPath(satisfied: false, interfaces: []))
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertTrue(MockSocket.live === first, "nothing to reconnect over")
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["pdp_ip0", "utun3"]))
        let replaced = await wait { MockSocket.live !== first && model.isOnline }
        XCTAssertTrue(replaced, "back on another interface: a fresh link at once")
    }

    func wait(_ timeout: TimeInterval = 30, _ check: @escaping () -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if check() { return true }
            try? await Task.sleep(nanoseconds: 20_000_000)
        }
        return check()
    }

    func testConnectsAndLoadsTheTree() async throws {
        let model = model()
        model.start()
        let online = await wait { model.isOnline && model.synced }
        XCTAssertTrue(online)
        let tree = model.state.tree()
        XCTAssertEqual(tree.master?.id, "t-master")
        XCTAssertEqual(Set(tree.sections.map(\.title)), ["vendetta", "shop", "peak-coach", "groceries", "legacy"])
        // An agent in a sandbox names it; local agents have none.
        XCTAssertEqual(model.state.topics["t-grocery"]?.sandbox, WireAgentSandbox(name: "groceries", state: .running))
        XCTAssertNil(model.state.topics["t-running"]?.sandbox)
        // A running chat carries the tool calls in flight, newest current.
        let running = model.state.topics["t-running"]?.currentTool
        XCTAssertEqual(running?.call, ToolCall(name: "Bash", detail: "cargo test -p scheduler retry -- --test-threads=1"))
        XCTAssertEqual(running?.others, 1)
        // One thinking after a call keeps it, done.
        XCTAssertEqual(model.state.topics["t-thinking"]?.currentTool?.call, ToolCall(name: "Read", detail: "src/cart/totals.ts", done: true))
        XCTAssertNil(model.state.topics["t-master"]?.currentTool)
    }

    /// A drawn picture whose fetch was refused, as while its worker restarted,
    /// is offered again once the chats change, so its row shows it without a reload.
    func testARefusedPictureIsOfferedAgainWhenTheChatsChange() async throws {
        MockSocket.drawsPictures = true
        MockSocket.picturesWithheld = true
        AppModel.fetchAgain = 0
        defer {
            MockSocket.drawsPictures = false
            MockSocket.picturesWithheld = false
            AppModel.fetchAgain = 10
        }
        let model = model()
        model.start()
        let online = await wait { model.isOnline && model.synced }
        XCTAssertTrue(online)
        guard case .generated(let id) = model.state.topics["t-running"]?.picture else { return XCTFail("no drawn picture") }
        let refused = await model.blobURL(id)
        XCTAssertNil(refused)
        model.gaveUpFetch(id)
        XCTAssertNil(model.fetchRounds[id])
        MockSocket.picturesWithheld = false
        // Another chat changes: the picture is offered again, and its fetch now succeeds.
        let removed = await model.setPicture(topic: "t-coach")
        XCTAssertTrue(removed)
        let offered = await wait { model.fetchRounds[id] == 1 }
        XCTAssertTrue(offered)
        let url = await model.blobURL(id)
        XCTAssertNotNil(url)
    }

    /// Pictures Vendetta drew show in rows and are fetched as PNGs; a manager
    /// keeps its team glyph over one, the owner's picture wins over both, and
    /// removing the owner's brings the drawn one back.
    func testDrawnPicturesShowUnlessAManagersGlyphOrTheOwnersPictureWins() async throws {
        MockSocket.drawsPictures = true
        defer { MockSocket.drawsPictures = false }
        let model = model()
        model.start()
        let online = await wait { model.isOnline && model.synced }
        XCTAssertTrue(online)
        let running = try XCTUnwrap(model.state.topics["t-running"])
        guard case .generated(let id) = running.picture else { return XCTFail("\(String(describing: running.picture))") }
        XCTAssertTrue(id.hasPrefix("gen-"))
        XCTAssertEqual(running.rowPicture, running.picture)
        XCTAssertFalse(running.showsTeamGlyph)
        let url = await model.blobURL(id)
        let data = try Data(contentsOf: try XCTUnwrap(url))
        let image = try XCTUnwrap(UIImage(data: data))
        XCTAssertEqual(image.size.width * image.scale, 256)
        XCTAssertEqual(MockSocket.drawnPicture("t-running"), MockSocket.drawnPicture("t-running"), "the same picture each time")

        // Release lead, a manager with only a drawn picture: its team glyph stays.
        let lead = try XCTUnwrap(model.state.topics["t-lead"])
        XCTAssertNotNil(lead.picture)
        XCTAssertTrue(lead.showsTeamGlyph)
        XCTAssertNil(lead.rowPicture)
        // Storefront lead, a manager with the owner's picture: it shows.
        XCTAssertEqual(model.state.topics["t-store"]?.rowPicture, .emoji("🛍️"))
        XCTAssertEqual(model.state.topics["t-store"]?.showsTeamGlyph, false)
        // The Master gets none.
        XCTAssertNil(model.state.topics["t-master"]?.picture)

        // Training coach has both: the owner's shows, and removing it brings the drawn one.
        XCTAssertEqual(model.state.topics["t-coach"]?.picture, .emoji("🏋️"))
        let removed = await model.setPicture(topic: "t-coach")
        XCTAssertTrue(removed)
        let drawn = await wait { model.state.topics["t-coach"]?.picture?.handSet == false }
        XCTAssertTrue(drawn)

        // History: a conversation without a chat has its own drawn picture; one with a chat shows the chat's.
        await model.refreshHistory()
        let tesla = try XCTUnwrap(model.history.first { $0.conversationKey == "conv-tesla" })
        XCTAssertEqual(tesla.picture?.handSet, false)
        XCTAssertNotNil(tesla.picture?.imageId)
        let leadEntry = try XCTUnwrap(model.history.first { $0.topic == "t-lead" })
        XCTAssertEqual(model.shown(leadEntry).picture, model.state.topics["t-lead"]?.picture)
    }

    func testASendRefusedForAStoppedSandboxSaysWhyAndIsNotSentAgain() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.send(text: "Restock coffee", topic: "t-pantry")
        let refused = await wait {
            model.state.messages["t-pantry"]?.contains { $0.text == "Restock coffee" && $0.delivery == .failed } == true
        }
        XCTAssertTrue(refused)
        let message = try XCTUnwrap(model.state.messages["t-pantry"]?.last { $0.text == "Restock coffee" })
        XCTAssertEqual(message.refusal, .stopped)
        XCTAssertEqual(message.error, MockSocket.sandboxStopped)
        XCTAssertFalse(message.offersSendAgain)
        model.resend(message)
        XCTAssertEqual(model.state.messages["t-pantry"]?.filter { $0.text == "Restock coffee" }.count, 1)
    }

    func testSendingConfirmsDeliveryAndShowsTheReply() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.send(text: "hello", topic: "t-running")
        let accepted = await wait {
            model.state.messages["t-running"]?.contains { $0.from == .owner && $0.text == "hello" && $0.delivery == .accepted } == true
        }
        XCTAssertTrue(accepted)
        let replied = await wait { model.state.messages["t-running"]?.contains { $0.text == "Got it: **hello**" } == true }
        XCTAssertTrue(replied)
        XCTAssertEqual(model.state.messages["t-running"]?.filter { $0.text == "hello" }.count, 1)
    }

    /// A chat's rows are worked out again only once its messages or how it shows
    /// them change: another chat's message, or a redraw for its bars, reuses them.
    func testAChatsRowsAreKeptUntilItsMessagesChange() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let feed = model.feed("t-running")
        let options = RowsOptions(rows: 60, showThinking: true, showToolCalls: true, foldResponses: false, running: true)
        var made = 0
        let make = { (options: RowsOptions) -> ChatRows in
            made += 1
            return model.rows("t-running", options)
        }
        let first = feed.rows(options, make: make)
        XCTAssertEqual(feed.rows(options, make: make), first)
        XCTAssertEqual(made, 1)
        model.send(text: "elsewhere", topic: "t-docs")
        _ = await wait { model.state.messages["t-docs"]?.contains { $0.text == "elsewhere" } == true }
        XCTAssertEqual(feed.rows(options, make: make), first)
        XCTAssertEqual(made, 1, "another chat's message keeps this chat's rows")
        var more = options
        more.rows = 120
        _ = feed.rows(more, make: make)
        XCTAssertEqual(made, 2, "more rows shown works them out again")
        model.send(text: "hello", topic: "t-running")
        _ = await wait { model.state.messages["t-running"]?.contains { $0.text == "hello" } == true }
        let next = feed.rows(more, make: make)
        XCTAssertEqual(made, 3, "its own message works them out again")
        XCTAssertTrue(next.shown.contains { $0.text == "hello" })
    }

    /// An edit in one chat, as a streaming reply or a prompt's receipt,
    /// changes that chat's feed and nothing other chats or the lists read, so
    /// only the views showing it redraw.
    func testAnEditChangesOnlyItsChatsFeed() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.send(text: "hello", topic: "t-running")
        let replied = await wait { model.state.messages["t-running"]?.contains { $0.text == "Got it: **hello**" } == true }
        XCTAssertTrue(replied)
        let running = model.feed("t-running")
        XCTAssertEqual(running.messages, model.state.messages["t-running"])
        let summary = ChatSummary(model.state, topic: "t-running")
        XCTAssertEqual(running.latest, summary.latest)
        XCTAssertEqual(running.topic?.id, summary.topic?.id)
        XCTAssertEqual(running.unread, summary.unread)
        XCTAssertEqual(model.listing, Listing(model.state))
        final class Changed: @unchecked Sendable { var names: Set<String> = [] }
        let changed = Changed()
        func watch(_ name: String, _ read: @escaping () -> Void) {
            withObservationTracking(read) { changed.names.insert(name) }
        }
        watch("running") { _ = running.messages }
        for (name, feed) in [("master", model.feed("t-master")), ("root", model.feed(nil))] {
            watch(name) {
                _ = feed.messages
                _ = feed.topic
                _ = feed.latest
                _ = feed.unread
                _ = feed.queued
            }
        }
        watch("listing") { _ = model.listing }
        watch("synced") { _ = model.synced }
        // The prompt's receipt arrives as an edit, 1.5 s after it was sent.
        let read = await wait {
            model.state.messages["t-running"]?.contains { $0.text == "hello" && $0.receipt == .read } == true
        }
        XCTAssertTrue(read)
        XCTAssertEqual(changed.names, ["running"])
        XCTAssertEqual(model.unreadCount, model.state.totalUnread)
        model.markRead("t-question")
        XCTAssertEqual(model.unreadCount, model.state.totalUnread)
        XCTAssertEqual(running.messages, model.state.messages["t-running"])
        XCTAssertEqual(model.listing, Listing(model.state))
    }

    /// Counts the updates that would redraw a view reading what `read`
    /// reads, as SwiftUI tracks a body: once per change, then again.
    @MainActor
    final class Redraws {
        private(set) var count = 0
        private let read: @MainActor () -> Void

        init(_ read: @escaping @MainActor () -> Void) {
            self.read = read
            watch()
        }

        private func watch() {
            withObservationTracking(read) {
                Task { @MainActor [weak self] in
                    self?.count += 1
                    self?.watch()
                }
            }
        }
    }

    /// A working agent's turn redraws its own chat and row, not the chat
    /// list, other rows, or other chats; every view that read the whole
    /// state used to redraw on each of its updates.
    func testAStreamingTurnRedrawsOnlyItsOwnChat() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // The connection's own reads (project files, people, shares, projects, jobs) land before
        // counting starts: once people and shares are in, all were sent, and the mock answers in
        // order, so one more round trip comes back after the rest.
        _ = await wait { model.people != nil && model.shares != nil }
        _ = await model.request("people", "list")
        let running = model.feed("t-running"), master = model.feed("t-master")
        let state = Redraws { _ = model.state }
        // The home list and its menu read only the listing.
        let list = Redraws {
            _ = model.listing.tree()
            _ = model.listing.admin
            _ = model.synced
        }
        let runningRow = Redraws {
            _ = running.latest
            _ = running.unread
            _ = model.rowPreview("t-running", state: .idle)
        }
        let masterRow = Redraws {
            _ = master.latest
            _ = master.unread
            _ = model.rowPreview("t-master", state: .idle)
        }
        func chat(_ feed: ChatFeed) -> Redraws {
            Redraws {
                _ = feed.messages
                _ = feed.topic
                _ = feed.unread
                _ = feed.queued
                _ = model.synced
            }
        }
        let runningChat = chat(running), masterChat = chat(master)
        let tools = Redraws { _ = running.tools }
        let updates = 20
        await MockSocket.live?.streamTurn(in: "t-running", updates: updates)
        let streamed = await wait {
            model.state.messages["t-running"]?.last?.responses?.count == updates
                && model.state.topics["t-running"]?.tools.first?.detail == "cargo test step \(updates - 1)"
        }
        XCTAssertTrue(streamed)
        try? await Task.sleep(nanoseconds: 200_000_000)
        print("redraws over \(updates) updates: state \(state.count), list \(list.count), row \(runningRow.count), other row \(masterRow.count), chat \(runningChat.count), other chat \(masterChat.count), tools \(tools.count)")
        XCTAssertEqual(state.count, 2 * updates)
        // The new turn's first update moves its chat up the list; nothing else does.
        XCTAssertLessThanOrEqual(list.count, 1)
        XCTAssertEqual(masterRow.count, 0)
        XCTAssertEqual(masterChat.count, 0)
        // Each edit changes the row's preview and the chat; tool calls change
        // only the feed's tools, not the chat.
        XCTAssertLessThanOrEqual(runningRow.count, updates)
        XCTAssertGreaterThan(runningRow.count, 0)
        XCTAssertLessThanOrEqual(runningChat.count, updates + 1)
        XCTAssertGreaterThan(runningChat.count, 0)
        XCTAssertLessThanOrEqual(tools.count, 2 * updates)
        XCTAssertEqual(running.messages, model.state.messages["t-running"])
        XCTAssertEqual(model.unreadCount, model.state.totalUnread)
        var topic = model.state.topics["t-running"]
        XCTAssertEqual(running.tools, topic?.tools)
        topic?.tools = []
        XCTAssertEqual(running.topic, topic)
        XCTAssertEqual(model.listing, Listing(model.state))
    }

    /// Keeping a chat or a history entry goes through the worker; the chat's
    /// topic event and the next history read bring it, and a kept stopped
    /// conversation no longer counts down to its deletion.
    func testKeepingAChatOrAHistoryEntryGoesThroughTheWorker() async throws {
        let seeded = MockSocket.kept
        defer { MockSocket.kept = seeded }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // The stopped chat counts down; the live ones and the Master do not.
        let docs = try XCTUnwrap(model.state.topics["t-docs"])
        XCTAssertFalse(docs.kept)
        XCTAssertEqual(deletesIn(docs.deletesMs), "Deletes in 1d")
        XCTAssertNil(model.state.topics["t-running"]?.deletesMs)
        XCTAssertNil(model.state.topics["t-master"]?.deletesMs)
        XCTAssertTrue(ChatAction.menu(for: docs, interrupt: false, pinned: false).joined().contains(.keep))
        XCTAssertFalse(ChatAction.menu(for: model.state.topics["t-master"]!, interrupt: false, pinned: false).joined().contains(.keep))

        await model.setKept(topic: "t-docs", true)
        let kept = await wait { model.state.topics["t-docs"]?.kept == true }
        XCTAssertTrue(kept)
        XCTAssertNil(model.state.topics["t-docs"]?.deletesMs)
        XCTAssertEqual(model.feed("t-docs").topic?.kept, true)
        XCTAssertEqual(model.listing.topics["t-docs"]?.kept, true)
        XCTAssertEqual(model.toast?.text, "Keeping Docs pass")
        XCTAssertTrue(model.keeping.isEmpty)

        // History: the coach is kept already; an entry without a chat keeps by its key.
        await model.refreshHistory()
        let coach = try XCTUnwrap(model.history.first { $0.conversationKey == "conv-coach" })
        XCTAssertTrue(coach.kept)
        XCTAssertNil(coach.deletesMs)
        let tesla = try XCTUnwrap(model.history.first { $0.conversationKey == "conv-tesla" })
        XCTAssertEqual(deletesIn(model.shown(tesla).deletesMs), "Deletes soon")
        await model.setKept(tesla, true)
        XCTAssertEqual(model.toast?.text, "Keeping Tesla news research")
        XCTAssertTrue(MockSocket.kept.contains("conv-tesla"))
        let reread = await wait { model.history.first { $0.conversationKey == "conv-tesla" }?.kept == true }
        XCTAssertTrue(reread)
        await model.setKept(coach, false)
        let unkept = await wait { model.history.first { $0.conversationKey == "conv-coach" }?.deletesMs != nil }
        XCTAssertTrue(unkept)
        XCTAssertEqual(model.toast?.text, "No longer keeping Personal coach")
        // An entry with a chat here keeps through its chat, and shows its chat's newer state.
        let docsEntry = try XCTUnwrap(model.history.first { $0.topic == "t-docs" })
        XCTAssertTrue(model.shown(docsEntry).kept)
        await model.setKept(docsEntry, false)
        let back = await wait { model.state.topics["t-docs"]?.deletesMs != nil }
        XCTAssertTrue(back)
        XCTAssertFalse(model.shown(docsEntry).kept)
    }

    /// History lists muted agents below the rest: entries carry `muted` as the
    /// worker lists it, and follow their chat's newer mute or unmute.
    func testHistoryListsMutedAgentsBelowTheRestFollowingTheirChats() async throws {
        let seeded = MockSocket.muted
        defer { MockSocket.muted = seeded }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshHistory()
        let running = try XCTUnwrap(model.history.first { $0.topic == "t-running" })
        XCTAssertTrue(running.muted, "Fix flaky tests starts muted")
        XCTAssertFalse(try XCTUnwrap(model.history.first { $0.topic == "t-lead" }).muted)
        let sections = HistoryEntry.sections(model.history.map(model.shown))
        XCTAssertTrue(sections.muted.contains { $0.topic == "t-running" })
        XCTAssertFalse(sections.live.contains { $0.topic == "t-running" })
        XCTAssertTrue(sections.live.contains { $0.topic == "t-lead" })
        // Unmuted, its entry moves up at once, before history is read again.
        await model.setMuted(topic: "t-running", false)
        let unmuted = await wait { model.listing.topics["t-running"]?.muted == false }
        XCTAssertTrue(unmuted)
        let moved = HistoryEntry.sections(model.history.map(model.shown))
        XCTAssertTrue(moved.live.contains { $0.topic == "t-running" })
        XCTAssertFalse(moved.muted.contains { $0.topic == "t-running" })
    }

    /// The search lists the chats and projects this device showed last first:
    /// each screen shown is a visit, kept across launches; Cmd+K and the
    /// list's field open it, the field with what was typed.
    func testTheSearchListsTheLastVisitedFirstAndOpensWithWhatWasTyped() async throws {
        let saved = UserDefaults.standard.string(forKey: AppModel.visitsKey)
        defer { UserDefaults.standard.set(saved, forKey: AppModel.visitsKey) }
        UserDefaults.standard.removeObject(forKey: AppModel.visitsKey)
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.noteVisit(.topic("t-lead"), at: Date(timeIntervalSince1970: 10))
        model.noteVisit(.project("shop"), at: Date(timeIntervalSince1970: 20))
        model.noteVisit(.settings, at: Date(timeIntervalSince1970: 30))
        XCTAssertEqual(model.visits, ["chat:t-lead": 10_000, "project:shop": 20_000])
        XCTAssertEqual(AppModel.readVisits(), model.visits)
        let listing = model.listing
        let choices = Switcher.choices(listing.tree(filter: "", exited: true), listing: listing)
        let shown = Switcher.ranked(choices, query: "", visits: model.visits, current: nil).map(\.visit)
        XCTAssertEqual(Array(shown.prefix(2)), ["project:shop", "chat:t-lead"])
        XCTAssertFalse(model.searchOpen)
        model.openSearch("fix")
        XCTAssertTrue(model.searchOpen)
        XCTAssertEqual(model.searchQuery, "fix")
    }

    /// History orders and dates conversations by their activity, which the app
    /// hears of only through chat events: a chat's change of state, such as a
    /// turn's end, has the history held read again; a rename does not.
    func testAChatsTurnEndingReadsHistoryAgain() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshHistory()
        let socket = try XCTUnwrap(MockSocket.live)
        guard case .object(var running) = socket.snapshot()["topics"].array?.first(where: { $0["id"] == "t-running" }) else {
            return XCTFail("no running chat")
        }
        let reads = MockSocket.historyReads
        running["title"] = "Renamed"
        socket.event(["type": "topic", "topic": .object(running)])
        _ = await wait { model.listing.topics["t-running"]?.title == "Renamed" }
        try? await Task.sleep(nanoseconds: 600_000_000)
        XCTAssertEqual(MockSocket.historyReads, reads)
        running["state"] = "idle"
        socket.event(["type": "topic", "topic": .object(running)])
        let reread = await wait(5) { MockSocket.historyReads > reads }
        XCTAssertTrue(reread)
    }

    /// A root-chat alert over another screen says what sounded it in place of
    /// the chat's name; a tapped push opens the chat it names, so an agent's
    /// alert opens the agent's chat.
    func testAnAlertOutsideItsChatNamesItsSourceAndAPushOpensItsChat() async throws {
        MockSocket.liveAlert = "process"
        defer { MockSocket.liveAlert = nil }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let shown = await wait(8) { model.alertNotice != nil }
        XCTAssertTrue(shown)
        XCTAssertEqual(model.alertNotice?.chat, "From bambu-watch-p1p")
        XCTAssertNil(model.alertNotice?.message.topic)
        // The push as the server sends it (plugins/app/src/apns.rs): `topic` beside `aps`.
        model.openPush(["aps": ["alert": ["title": "Training coach", "body": "Rest is over"], "sound": "alert-alarm.wav"], "topic": "t-coach", "message": "1"])
        XCTAssertEqual(model.path, [.topic("t-coach")])
        model.openPush(["aps": ["alert": ["title": "bambu-watch-p1p", "body": "P1P done"]], "message": "2"])
        XCTAssertEqual(model.path, [.topic(nil)])
    }

    /// A push tapped at launch, before its chat is listed, opens it once the snapshot lists it.
    func testAPushTappedBeforeItsChatIsListedOpensItOnceListed() async throws {
        let model = model()
        model.openPush(["aps": ["alert": ["title": "Coach", "body": "Rest is over"]], "topic": "t-coach", "message": "1"])
        XCTAssertEqual(model.path, [])
        model.start()
        let opened = await wait { model.path == [.topic("t-coach")] }
        XCTAssertTrue(opened)
    }

    /// The owner went elsewhere while a tapped push waited for its chat: they stay there.
    func testAPushWaitingForItsChatLeavesAScreenTheOwnerOpenedMeanwhile() async throws {
        let model = model()
        model.openPush(["topic": "t-coach", "message": "1"])
        model.path = [.settings]
        model.start()
        _ = await wait { model.isOnline && model.synced && model.state.topics["t-coach"] != nil }
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(model.path, [.settings])
    }

    /// Prompts the owner did not send arrive with their sender, are never the
    /// owner's to track, and start their own run.
    func testPromptsSomeoneElseSentCarryTheirSender() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let update = try XCTUnwrap(model.state.messages["t-lead"]?.first { $0.origin != nil })
        XCTAssertEqual(update.origin?.title, "Team update")
        XCTAssertEqual(update.format, .markdown)
        XCTAssertNil(update.delivery)
        XCTAssertNil(update.receipt)
        XCTAssertFalse(update.isOwn)
        let brief = try XCTUnwrap(model.state.messages["t-running"]?.first { $0.origin != nil })
        XCTAssertTrue(brief.origin!.label == ("From", "Release lead"))
        XCTAssertEqual(brief.origin?.topic, "t-lead")
        XCTAssertEqual(model.state.messages["t-coach"]?.first { $0.origin != nil }?.origin?.title, "Schedule morning-training")
        XCTAssertEqual(model.state.messages[ChatState.rootKey]?.first { $0.origin != nil && $0.from == .owner }?.origin?.title, "Dictation")
        // A root-chat alert and timer say what sounded them, and draw no origin card.
        let root = model.state.messages[ChatState.rootKey] ?? []
        let alert = try XCTUnwrap(root.first { $0.alert != nil && $0.timer == nil })
        XCTAssertEqual(alert.alertSource, "From bambu-watch-p1p")
        XCTAssertEqual(MessageRow.card(alert), .other)
        XCTAssertEqual(root.first { $0.timer != nil }?.alertSource, "From shortcuts")
        // The owner's own prompt right after is its own run.
        model.send(text: "Hold off until the tests are green", topic: "t-lead")
        let mine = try XCTUnwrap(model.state.messages["t-lead"]?.last { $0.isOwn })
        XCTAssertFalse(ChatView.sameRun(update, mine))
        // Resend shows only for the owner's dropped prompts; this one never has a receipt.
        XCTAssertNil(model.state.messages["t-lead"]?.first { $0.id == update.id }?.receipt)
    }

    /// A turn streams as `progress` events on the revision before; one lost on
    /// the way makes the app ask for the message once, hold the next events,
    /// and end where the server is, touching no other chat's feed.
    func testAStreamedTurnRecoversALostUpdateWithOneRequest() async throws {
        defer { MockSocket.copyRequests = [] }
        MockSocket.copyRequests = []
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let master = Redraws {
            _ = model.feed("t-master").messages
            _ = model.feed("t-master").latest
        }
        let list = Redraws { _ = model.listing }
        let updates = 12
        await MockSocket.live?.streamTurn(in: "t-running", updates: updates, missing: 5)
        let caught = await wait {
            model.state.messages["t-running"]?.last { $0.format == .progress && $0.revision > 0 }?.responses?.count == updates
        }
        XCTAssertTrue(caught)
        let turn = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.format == .progress && $0.revision > 0 })
        // Where the server is: its revision, whatever clock value that is.
        XCTAssertEqual(turn.revision, MockSocket.copies[turn.id]?["rev"].number.map { UInt64($0) })
        XCTAssertEqual(turn.responses?.count, updates)
        XCTAssertEqual(turn.same?.count, updates)
        XCTAssertEqual(MockSocket.copyRequests, [turn.id])
        XCTAssertEqual(model.state.awaitingCopies, 0)
        XCTAssertEqual(model.feed("t-running").messages, model.state.messages["t-running"])
        try? await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(master.count, 0)
        XCTAssertLessThanOrEqual(list.count, 1)
    }

    /// Messages of the pantry chat at `minutes` from the mock's base, `count` of them a minute apart.
    func pantry(from minutes: Double, count: Int) -> [JSON] {
        (0..<count).map { n in
            let ts = MockSocket.base + (minutes + Double(n)) * 60_000
            return [
                "id": .string(String(UInt64(ts) * 1000)), "topic": "t-pantry", "from": "agent", "ts": .number(ts),
                "kind": "text", "format": "plain", "text": .string("Pantry note \(n)"),
            ]
        }
    }

    func testScrollingUpLoadsOlderMessagesAPageAtATime() async throws {
        defer {
            MockSocket.olderHeld = [:]
            MockSocket.olderRequests = []
        }
        MockSocket.olderHeld["t-pantry"] = pantry(from: -700, count: 70)
        MockSocket.olderRequests = []
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let held = model.state.messages["t-pantry"]?.count ?? 0
        XCTAssertTrue(model.hasOlder("t-pantry"))
        model.loadOlder("t-pantry")
        XCTAssertTrue(model.loadingOlder("t-pantry"))
        model.loadOlder("t-pantry")
        let first = await wait { model.state.messages["t-pantry"]?.count == held + 50 }
        XCTAssertTrue(first, "a page of 50 older messages joined the chat")
        XCTAssertEqual(MockSocket.olderRequests.count, 1, "one request while one is on its way")
        XCTAssertFalse(model.loadingOlder("t-pantry"))
        XCTAssertTrue(model.hasOlder("t-pantry"))
        XCTAssertEqual(model.feed("t-pantry").messages, model.state.messages["t-pantry"])
        model.loadOlder("t-pantry")
        let rest = await wait { model.state.messages["t-pantry"]?.count == held + 70 }
        XCTAssertTrue(rest)
        XCTAssertEqual(MockSocket.olderRequests.last?["before"].string, model.state.messages["t-pantry"]?[20].id)
        XCTAssertFalse(model.hasOlder("t-pantry"), "the server holds no more")
        let ids = model.state.messages["t-pantry"]!.map { UInt64($0.id) ?? 0 }
        XCTAssertEqual(ids, ids.sorted())
    }

    func testAReconnectFillsTheGapASnapshotLeft() async throws {
        defer {
            MockSocket.olderHeld = [:]
            MockSocket.windowed = [:]
            MockSocket.olderRequests = []
        }
        MockSocket.olderRequests = []
        let paths = FakePaths()
        let model = model(paths: paths)
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let held = model.state.messages["t-pantry"]?.count ?? 0
        // While away, 80 more came; the restarted server's snapshot carries its 20 newest.
        let away = pantry(from: -500, count: 80)
        MockSocket.olderHeld["t-pantry"] = Array(away.prefix(60))
        MockSocket.windowed["t-pantry"] = Array(away.suffix(20))
        let first = try XCTUnwrap(MockSocket.live)
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["en0"]))
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["pdp_ip0"]))
        _ = await wait { MockSocket.live !== first && model.isOnline }
        let filled = await wait { model.state.messages["t-pantry"]?.count == held + 80 }
        XCTAssertTrue(filled, "every message between what was held and the snapshot")
        XCTAssertEqual(MockSocket.olderRequests.count, 2, "two pages, asked without scrolling")
        XCTAssertFalse(model.loadingOlder("t-pantry"))
    }

    func testOfflineSendsFailAndAreNeverRetriedAutomatically() async throws {
        let model = model()
        model.send(text: "while offline", topic: "t-running")
        let failed = await wait { model.state.messages["t-running"]?.last?.delivery == .failed }
        XCTAssertTrue(failed)
        model.start()
        _ = await wait { model.isOnline && model.synced }
        try? await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(model.state.messages["t-running"]?.filter { $0.text == "while offline" }.count, 1)
        XCTAssertEqual(model.state.messages["t-running"]?.first { $0.text == "while offline" }?.delivery, .failed)
    }

    /// The owner's sends with this client ID that reached the mock, in order.
    func sends(_ client: String?) -> [JSON] { MockSocket.sends.filter { $0["client_id"].string == client } }

    func owned(_ model: AppModel, _ client: String?, in topic: String = "t-running") -> [Message] {
        model.state.messages[topic]?.filter { $0.from == .owner && $0.clientId == client } ?? []
    }

    /// The connection drops after Vendetta ran a send but before its answer:
    /// the app sends it once more under the same ID on the next connection,
    /// and Vendetta answers with the message it made, running nothing again.
    func testASendTheLinkDroppedGoesOnceMoreUnderItsOwnIDAndRunsOnce() async throws {
        defer { MockSocket.cutSends = [] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.cutSends = [.taken]
        model.send(text: "cut after it ran", topic: "t-running")
        let client = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.text == "cut after it ran" }?.clientId)
        let answered = await wait { self.owned(model, client).first?.delivery == .queued }
        XCTAssertTrue(answered)
        XCTAssertEqual(sends(client).count, 2, "sent once more, under the same ID")
        XCTAssertEqual(owned(model, client).count, 1)
        XCTAssertEqual(owned(model, client).first?.id, MockSocket.taken[client], "the message Vendetta made the first time")
        XCTAssertNil(owned(model, client).first?.error)
    }

    /// One unanswered again after it went once more fails as Not confirmed;
    /// Send again sends it under the same ID.
    func testASendUnansweredTwiceWaitsAsNotConfirmedAndSendAgainKeepsItsID() async throws {
        defer { MockSocket.cutSends = [] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.cutSends = [.unheard, .unheard]
        model.send(text: "cut twice", topic: "t-running")
        let client = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.text == "cut twice" }?.clientId)
        let failed = await wait { self.owned(model, client).first?.delivery == .failed }
        XCTAssertTrue(failed)
        let message = try XCTUnwrap(owned(model, client).first)
        XCTAssertEqual(message.error, ChatState.unconfirmed)
        XCTAssertEqual(sends(client).count, 2, "once more, and no more")
        _ = await wait { model.isOnline && model.synced }
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(sends(client).count, 2, "not again on the next connection either")
        model.resend(message)
        let accepted = await wait { self.owned(model, client).first?.delivery == .accepted }
        XCTAssertTrue(accepted)
        XCTAssertEqual(sends(client).count, 3)
        XCTAssertEqual(owned(model, client).count, 1)
    }

    /// A stop whose connection dropped before its answer goes once more
    /// under the same request ID; Vendetta answers with its first result.
    func testAStopTheLinkDroppedGoesOnceMoreUnderItsOwnIDAndRunsOnce() async throws {
        defer {
            MockSocket.cutRequests = []
            MockSocket.stopped.remove("t-thinking")
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.cutRequests = [.taken]
        let before = MockSocket.stopsAndInterrupts.count
        await model.stop(topic: "t-thinking")
        XCTAssertNotEqual(model.toast?.isError, true, "answered, with no error")
        let asked = MockSocket.stopsAndInterrupts.dropFirst(before)
        XCTAssertEqual(asked.count, 2)
        let request = try XCTUnwrap(asked.first?["request"].string)
        XCTAssertEqual(asked.last?["request"].string, request, "the same request again")
        XCTAssertEqual(MockSocket.ran.filter { $0 == request }.count, 1, "run once")
    }

    /// A send Vendetta took and then lost in a restart goes again once under
    /// its own client ID when the server says so, and runs.
    func testASendARestartLostGoesAgainUnderItsOwnID() async throws {
        defer {
            MockSocket.holdsDelivery = false
            MockSocket.lost = []
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.holdsDelivery = true
        model.send(text: "lost in a restart", topic: "t-running")
        let client = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.text == "lost in a restart" }?.clientId)
        let taken = await wait { self.owned(model, client).first?.delivery == .queued }
        XCTAssertTrue(taken)
        let id = try XCTUnwrap(owned(model, client).first?.id)
        // The server restarted before it passed it on: it forgot the send and says so.
        MockSocket.holdsDelivery = false
        MockSocket.taken[client] = nil
        MockSocket.lost = [["client_id": .string(client), "id": .string(id), "topic": "t-running"]]
        let first = try XCTUnwrap(MockSocket.live)
        first.close()
        let accepted = await wait { self.owned(model, client).first?.delivery == .accepted }
        XCTAssertTrue(accepted)
        XCTAssertEqual(sends(client).count, 2)
        XCTAssertEqual(owned(model, client).count, 1, "the stale copy gave way")
        XCTAssertNotEqual(owned(model, client).first?.id, id)
        XCTAssertTrue(MockSocket.lost.isEmpty)
    }

    func testMutingGoesThroughTheWorkerAndLeavesTheBadge() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Release lead started Fix flaky tests, so it started muted: its unread
        // stays in the list but not on the badge.
        XCTAssertEqual(model.state.topics["t-running"]?.muted, true)
        XCTAssertGreaterThan(model.state.unread("t-running"), 0)
        let unmutedUnread = model.state.topics.values.filter { !$0.muted }.reduce(0) { $0 + model.state.unread($1.id) }
        XCTAssertEqual(model.state.totalUnread, unmutedUnread)
        await model.setMuted(topic: "t-running", false)
        let unmuted = await wait { model.state.topics["t-running"]?.muted == false }
        XCTAssertTrue(unmuted)
        XCTAssertEqual(model.state.totalUnread, unmutedUnread + model.state.unread("t-running"))
        XCTAssertTrue(model.muting.isEmpty)
        await model.setMuted(topic: "t-coach", true)
        let muted = await wait { model.state.topics["t-coach"]?.muted == true }
        XCTAssertTrue(muted)
        await model.setMuted(topic: "t-coach", false)
        await model.setMuted(topic: "t-running", true)
    }

    func testAPushWhileOpenShowsInTheAppNeverAsTheSystemBanner() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Its own chat open: nothing at all.
        model.show(.topic("t-lead"))
        XCTAssertEqual(model.presentPush(topic: "t-lead", title: "Lead", body: "Done", alert: false), [])
        XCTAssertNil(model.pushNotice)
        // Another chat's: in the app, with the chat's name.
        XCTAssertEqual(model.presentPush(topic: "t-coach", title: "Coach", body: "Rest is over", alert: false), [])
        XCTAssertEqual(model.pushNotice?.topic, "t-coach")
        XCTAssertEqual(model.pushNotice?.chat, model.state.topics["t-coach"]?.title)
        XCTAssertEqual(model.pushNotice?.text, "Rest is over")
        // An alert already showed through the live connection.
        model.pushNotice = nil
        XCTAssertEqual(model.presentPush(topic: "t-coach", title: "Coach", body: "Alarm", alert: true), [])
        XCTAssertNil(model.pushNotice)
    }

    func testAReferenceOpensItsChatAndTheReplyItNames() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let lead = try XCTUnwrap(model.state.messages["t-lead"]?.first { $0.refs != nil && $0.from == .agent })
        let refs = try XCTUnwrap(lead.refs)
        XCTAssertEqual(refs.count, 3)
        // A reply in a chat the message names: opened over the chat it was tapped in.
        model.show(.topic("t-lead"))
        await model.openReference(try XCTUnwrap(Reference(link: refs[0].link)), refs: refs, from: "t-lead")
        XCTAssertEqual(model.path, [.topic("t-lead"), .topic("t-running")])
        let findings = try XCTUnwrap(model.state.messages["t-running"]?.first { $0.anchor == MockSocket.findingsAnchor })
        XCTAssertEqual(model.referenceTarget?.message, findings.id)
        XCTAssertEqual(model.referenceTarget?.topic, "t-running")
        // A chat only history names, by its conversation's hash.
        await model.openReference(try XCTUnwrap(Reference(link: refs[1].link)), refs: refs, from: "t-running")
        XCTAssertEqual(model.path.last, .topic("t-docs"))
        XCTAssertNil(model.referenceTarget?.message)
        // A reply no longer held opens its chat at the end, and says so.
        model.toast = nil
        model.show(.topic("t-lead"))
        await model.openReference(try XCTUnwrap(Reference(link: refs[2].link)), refs: refs, from: "t-lead")
        XCTAssertEqual(model.path.last, .topic("t-running"))
        XCTAssertNil(model.referenceTarget?.message)
        XCTAssertEqual(model.toast?.isError, true)
        // Already open, the chat stays as it is and scrolls to the reply.
        await model.openReference(try XCTUnwrap(Reference(link: refs[0].link)), refs: refs, from: "t-running")
        XCTAssertEqual(model.path, [.topic("t-lead"), .topic("t-running")])
        XCTAssertEqual(model.referenceTarget?.message, findings.id)
        // From outside the app, the same link opens the chat in place of what shows.
        model.show(.topic("t-coach"))
        await model.openReference(try XCTUnwrap(Reference(link: refs[0].link)))
        XCTAssertEqual(model.path, [.topic("t-running")])
        XCTAssertEqual(model.referenceTarget?.message, findings.id)
        // A conversation no one knows opens nothing.
        model.toast = nil
        await model.openReference(try XCTUnwrap(Reference(hash: String(repeating: "ab", count: 16))))
        XCTAssertEqual(model.path, [.topic("t-running")])
        XCTAssertEqual(model.toast?.text, "That conversation is no longer in Vendetta's history")
    }

    func voiceNote() -> OutgoingAttachment {
        OutgoingAttachment(
            kind: .voice, mime: "audio/mp4", data: Data(repeating: 7, count: 2048), fileName: "voice-note.m4a", duration: 3)
    }

    /// A refused voice note stays outside the caches, through a relaunch and
    /// a cleared cache, so Send again finds it; an accepted one, once its
    /// transcript lands, moves to the caches.
    /// Voice notes run to the limit Vendetta last said, kept across launches.
    func testTheVoiceLimitIsTheServersLastWord() async throws {
        let first = model()
        XCTAssertEqual(first.voiceLimit, 300, "before Vendetta says")
        first.start()
        let said = await wait { first.voiceLimit == 900 }
        XCTAssertTrue(said)
        XCTAssertTrue(first.listing.transcription)
        first.flush()
        XCTAssertEqual(model().voiceLimit, 900, "kept for the next launch")
    }

    func testARefusedVoiceNoteIsKeptUntilAcceptedAndSendsAgainAfterARelaunch() async throws {
        let first = model()
        first.start()
        _ = await wait { first.isOnline && first.synced }
        // Deploy waits on approval: the mock refuses its voice notes, as the router does.
        first.send(text: "", topic: "t-approval", attachments: [voiceNote()])
        let refused = await wait {
            first.state.messages["t-approval"]?.last { $0.kind == .voice }?.delivery == .rejected
        }
        XCTAssertTrue(refused)
        // Why follows in a second outcome, on the message and not as a notice.
        let explained = await wait {
            first.state.messages["t-approval"]?.last { $0.kind == .voice }?.reason?.contains("waiting on an approval") == true
        }
        XCTAssertTrue(explained)
        XCTAssertFalse(first.state.messages["t-approval"]?.contains { $0.from == .agent && $0.text.contains("not submitted") } ?? true)
        let note = try XCTUnwrap(first.state.messages["t-approval"]?.last { $0.kind == .voice })
        let blob = try XCTUnwrap(note.blobs.first?.id)
        XCTAssertFalse(blob.hasPrefix("local-"))
        XCTAssertTrue(first.blobs.isKept(blob), "kept until accepted")
        first.send(text: "", topic: "t-running", attachments: [voiceNote()])
        // Uploaded, sent, and transcribed in turn: on a busy host that takes a while.
        let accepted = await wait(15) {
            first.state.messages["t-running"]?.last { $0.kind == .voice && $0.from == .owner }?.transcript != nil
        }
        XCTAssertTrue(accepted)
        let heard = try XCTUnwrap(first.state.messages["t-running"]?.last { $0.kind == .voice && $0.from == .owner }?.blobs.first?.id)
        XCTAssertNotNil(first.blobs.url(heard), "still on this device to play")
        XCTAssertFalse(first.blobs.isKept(heard), "accepted, so in the caches")
        first.flush()
        try FileManager.default.removeItem(at: directory.appendingPathComponent("blobs"))
        let second = model()
        let kept = try XCTUnwrap(second.state.messages["t-approval"]?.last { $0.kind == .voice })
        XCTAssertEqual(kept.delivery, .rejected)
        second.start()
        _ = await wait { second.isOnline && second.synced }
        second.toast = nil
        second.resend(kept)
        let again = await wait {
            (second.state.messages["t-approval"]?.filter { $0.kind == .voice && $0.from == .owner }.count ?? 0) >= 2
        }
        XCTAssertTrue(again, "sent again from the kept copy")
        XCTAssertNil(second.toast)
    }

    func testAFailedVoiceNoteSurvivesARelaunchAndAClearedCacheAndSendsAgain() async throws {
        let first = model()
        first.send(text: "", topic: "t-running", attachments: [voiceNote()])
        let failed = await wait { first.state.messages["t-running"]?.last?.delivery == .failed }
        XCTAssertTrue(failed)
        first.flush()
        // The system clears the caches while the app is gone.
        try FileManager.default.removeItem(at: directory.appendingPathComponent("blobs"))
        let second = model()
        let note = try XCTUnwrap(second.state.messages["t-running"]?.last)
        XCTAssertEqual(note.kind, .voice)
        XCTAssertEqual(note.delivery, .failed)
        let local = try XCTUnwrap(note.blobs.first?.id)
        XCTAssertNotNil(second.blobs.url(local), "its audio is kept until sent or discarded")
        second.start()
        _ = await wait { second.isOnline && second.synced }
        second.resend(note)
        let sent = await wait {
            second.state.messages["t-running"]?.contains { $0.kind == .voice && $0.from == .owner && $0.delivery == .accepted } == true
        }
        XCTAssertTrue(sent)
        let voices = second.state.messages["t-running"]?.filter { $0.from == .owner && $0.kind == .voice && $0.history != true } ?? []
        XCTAssertEqual(voices.count, 1, "sent once, the failed copy replaced")
        let blob = try XCTUnwrap(voices.first?.blobs.first?.id)
        XCTAssertEqual(try Data(contentsOf: XCTUnwrap(second.blobs.url(blob))), voiceNote().data, "shown from this device's copy")
        XCTAssertNil(second.blobs.url(local), "the kept copy goes once Vendetta has it")
        let kept = try FileManager.default.contentsOfDirectory(atPath: directory.appendingPathComponent("kept").path)
        XCTAssertEqual(kept, [])
    }

    func testDiscardingAFailedVoiceNoteLetsGoOfItsAudio() async throws {
        let model = model()
        model.send(text: "", topic: "t-running", attachments: [voiceNote()])
        _ = await wait { model.state.messages["t-running"]?.last?.delivery == .failed }
        let note = try XCTUnwrap(model.state.messages["t-running"]?.last)
        let local = try XCTUnwrap(note.blobs.first?.id)
        XCTAssertNotNil(model.blobs.url(local))
        model.discard(note)
        XCTAssertNil(model.blobs.url(local))
        XCTAssertFalse(model.state.messages["t-running"]?.contains { $0.clientId == note.clientId } ?? false)
    }

    func testASendTheAppEndedBeforeVendettaAnsweredWaitsAsUnconfirmed() throws {
        var saved = ChatState()
        saved.epoch = "mock"
        saved.addOutgoing(clientId: "c-cut", topic: "t-running", text: "Ship it")
        StatePersistence(url: directory.appendingPathComponent("state.json")).saveNow(saved)
        let model = model()
        let message = try XCTUnwrap(model.state.sent(clientId: "c-cut", in: "t-running"))
        XCTAssertEqual(message.delivery, .failed)
        XCTAssertEqual(message.error, ChatState.unconfirmed)
    }

    func testASchedulePromptsTheSameAgentOnDemandAndOpensIt() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.refreshSchedules()
        _ = await wait { model.schedules != nil }
        // The mock's own: a webhook run replaced a deleted agent with Fix flaky tests.
        let watch = try XCTUnwrap(model.schedules?.schedules.first { $0.id == "flake-watch" })
        XCTAssertTrue(watch.onDemand)
        XCTAssertEqual(watch.target, .reuse)
        XCTAssertNil(watch.nextRun)
        XCTAssertEqual(watch.conversation?.conversationKey, "conv-running")
        await model.refreshHistory()
        XCTAssertEqual(model.history.first { $0.conversationKey == watch.conversation?.conversationKey }?.topic, "t-running")
        guard case .done(let history) = await model.request("schedule", "history", ["id": "flake-watch"]) else {
            return XCTFail("no history")
        }
        let runs = ScheduleRun.list(history)
        XCTAssertEqual(runs.last?.trigger, "webhook ci-failed")
        XCTAssertEqual(runs.last?.replaced?.reason, "deleted")
        // A new one saves as the scheduler takes it: on demand, the same agent.
        var draft = Schedule(id: "standup", onDemand: true, provider: "omp", target: .reuse, cwd: "/w", tmuxSession: "w", prompt: "Go")
        guard case .done = await model.changeSchedule("create", draft.config) else { return XCTFail("refused") }
        _ = await wait { model.schedules?.schedules.contains { $0.id == "standup" } == true }
        let standup = try XCTUnwrap(model.schedules?.schedules.first { $0.id == "standup" })
        XCTAssertTrue(standup.onDemand)
        XCTAssertEqual(standup.target, .reuse)
        XCTAssertNil(standup.conversation, "no agent before its first run")
        // The scheduler refuses the same agent with a provider that cannot resume.
        draft.id = "other"
        draft.provider = "opencode"
        guard case .failed = await model.changeSchedule("create", draft.config) else { return XCTFail("accepted") }
        _ = await model.changeSchedule("delete", ["id": "standup"])
    }

    func testAPromptsReceiptGoesFromWaitingToReadAndADroppedOneResendsAsNew() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // The mock's Cart totals: one read, one dropped, one cancelled, one waiting behind the running turn.
        let cart = model.state.messages["t-thinking"]?.filter { $0.from == .owner } ?? []
        XCTAssertEqual(cart.map(\.receipt), [.read, .dropped, .cancelled, .waiting])
        // Only the waiting one may still be taken back.
        XCTAssertEqual(cart.map(\.cancellable), [nil, nil, nil, true])
        XCTAssertEqual(cart.map { model.canCancel($0) }, [false, false, false, true])
        model.send(text: "Rerun the totals", topic: "t-coach")
        let waiting = await wait { model.state.messages["t-coach"]?.last { $0.from == .owner }?.receipt == .waiting }
        XCTAssertTrue(waiting)
        let read = await wait { model.state.messages["t-coach"]?.last { $0.from == .owner }?.receipt == .read }
        XCTAssertTrue(read)
        // Slash commands are untracked.
        model.send(text: "/status", topic: "t-running")
        _ = await wait { model.state.messages["t-running"]?.contains { $0.text == "/status" && $0.delivery == .accepted } == true }
        XCTAssertNil(model.state.messages["t-running"]?.last { $0.text == "/status" }?.receipt)
        // A dropped prompt resends its text as a new message; the dropped one stays.
        model.send(text: "drop this one", topic: "t-running")
        let dropped = await wait { model.state.messages["t-running"]?.last { $0.from == .owner }?.receipt == .dropped }
        XCTAssertTrue(dropped)
        let note = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.from == .owner })
        XCTAssertTrue(model.canResend(note))
        model.resendDropped(note)
        let again = await wait {
            model.state.messages["t-running"]?.filter { $0.from == .owner && $0.text == "drop this one" }.count == 2
        }
        XCTAssertTrue(again)
        XCTAssertEqual(model.state.find("t-running", id: note.id)?.receipt, .dropped)
        // Not while a question waits, where Vendetta would refuse it.
        var asked = note
        asked.topic = "t-approval"
        XCTAssertFalse(model.canResend(asked))
    }

    func testPressingAChoiceSendsThatExactButton() async throws {
        defer { MockSocket.asked = MockSocket.Asked() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let message = try XCTUnwrap(model.state.messages["t-question"]?.first { $0.format == .question })
        let card = try XCTUnwrap(QuestionCard(message: message))
        model.press(card.options[0].button, on: message)
        // The router took SQLite: the second question's page follows.
        let next = await wait { self.menus(model).count == 2 }
        XCTAssertTrue(next)
        // Under its own ID, so Vendetta runs it once however often it arrives.
        XCTAssertFalse(MockSocket.presses.last?["request"].string?.isEmpty ?? true)
        XCTAssertEqual(model.toast?.text, "Question updated.")
        XCTAssertEqual(menus(model).last.flatMap(QuestionCard.init(message:))?.step, 2)
    }

    /// Deploy's permission dialogs arrive as cards in one run; Allow once
    /// sends that dialog's own button, and the card says in place how it
    /// ended, with no sentence after it.
    func testAnApprovalIsACardAnsweredInPlace() async throws {
        defer { MockSocket.approvalDecisions["deploy"] = nil }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let chat = model.state.messages["t-approval"] ?? []
        let approvals = chat.filter { $0.approval != nil }
        XCTAssertEqual(approvals.count, 4)
        XCTAssertEqual(Approvals.places(approvals), [.first, .middle, .middle, .last])
        let settled = try XCTUnwrap(Approvals.card(approvals[0]))
        XCTAssertEqual(settled.outcome, "Allowed · runs once")
        XCTAssertEqual(settled.title, "List all call/request sites and topics")
        XCTAssertNotNil(settled.codeFolded)
        let edit = try XCTUnwrap(Approvals.card(approvals[2]))
        XCTAssertEqual(edit.kind, .edit)
        XCTAssertEqual(edit.diff.map(\.sign), [" ", "-", "+", " "])
        let open = try XCTUnwrap(approvals.last)
        XCTAssertEqual(Approvals.card(open)?.open, true)
        let allow = try XCTUnwrap(open.buttons.flatMap { $0 }.first { $0.text == "Allow once" })
        let count = chat.count
        model.press(allow, on: open)
        let answered = await wait { model.state.find("t-approval", id: open.id)?.approval?.decision == .allowed }
        XCTAssertTrue(answered)
        let now = try XCTUnwrap(model.state.find("t-approval", id: open.id))
        XCTAssertTrue(now.buttons.isEmpty)
        XCTAssertEqual(Approvals.card(now)?.outcome, "Allowed · runs once")
        XCTAssertEqual(model.state.messages["t-approval"]?.count, count)
    }

    /// The question's menus in Refactor's chat, oldest first.
    func menus(_ model: AppModel) -> [Message] {
        (model.state.messages["t-question"] ?? []).filter { $0.format == .question }
    }

    func testAnAnsweredQuestionIsResolvedMenusAndAnAnswerCard() async throws {
        defer { MockSocket.asked = MockSocket.Asked() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        func current() throws -> (Message, QuestionCard) {
            let menu = try XCTUnwrap(menus(model).last)
            return (menu, try XCTUnwrap(QuestionCard(message: menu)))
        }
        func press(_ text: String) throws {
            let (menu, card) = try current()
            model.press(try XCTUnwrap(card.actions.first { $0.text == text }), on: menu)
        }
        // SQLite on the first question.
        let (first, backend) = try current()
        model.press(backend.options[0].button, on: first)
        _ = await wait { (try? current().1.step) == 2 }
        // Two metrics on the second, then Done and Submit on the review.
        let (second, metrics) = try current()
        model.press(metrics.options[0].button, on: second)
        model.press(metrics.options[2].button, on: second)
        _ = await wait { MockSocket.asked.metrics.count == 2 }
        try press("Done")
        _ = await wait { (try? current().1.review) == true }
        try press("Submit")
        let receipt = await wait { model.state.messages["t-question"]?.last?.answered != nil }
        XCTAssertTrue(receipt)
        // Every menu stays, resolved, and folds into one thread before the answer.
        let messages = model.state.messages["t-question"] ?? []
        XCTAssertTrue(menus(model).allSatisfy { $0.isResolvedQuestion && $0.question?.resolved == true && $0.buttons.isEmpty })
        let drawn = model.rows("t-question", RowsOptions(rows: 1000, showThinking: true, showToolCalls: true, foldResponses: false))
        let (shown, threads) = (drawn.shown, drawn.threads)
        let thread = try XCTUnwrap(threads[try XCTUnwrap(messages.last).id])
        XCTAssertEqual(thread.menus.map(\.id), menus(model).map(\.id))
        XCTAssertEqual(thread.menus.count, 3, "both pages and the review")
        XCTAssertEqual(thread.receipt?.id, messages.last?.id)
        XCTAssertEqual(thread.ending, .answered)
        XCTAssertEqual(thread.titles, ["Backend", "Metrics"])
        XCTAssertFalse(shown.contains { $0.format == .question })
        let answer = try XCTUnwrap(messages.last?.answered)
        XCTAssertEqual(AnsweredQuestion.list(answer).map(\.choices), [["SQLite"], ["Hit rate", "Size on disk"]])
        XCTAssertEqual(model.state.topics["t-question"]?.state, .running)
    }

    /// Other / custom and the note are reply buttons: pressing one posts no
    /// prompt, and the owner's reply to the card is that text.
    func testOtherCustomAndTheNoteAreRepliesToTheCard() async throws {
        defer { MockSocket.asked = MockSocket.Asked() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let menu = try XCTUnwrap(menus(model).last)
        let card = try XCTUnwrap(QuestionCard(message: menu))
        let custom = try XCTUnwrap(card.actions.first { $0.text == "Other / custom" })
        XCTAssertEqual(custom.role, .reply)
        XCTAssertEqual(card.actions.first { $0.text == "Add / edit note" }?.role, .reply)
        XCTAssertEqual(ChoiceRole(custom), .normal)
        let count = model.state.messages["t-question"]?.count
        model.press(custom, on: menu)
        let toasted = await wait { model.toast?.text == "Type your answer below." }
        XCTAssertTrue(toasted)
        XCTAssertEqual(model.state.messages["t-question"]?.count, count, "no prompt message")
        XCTAssertFalse(model.state.messages["t-question"]?.contains { $0.replyPrompt } ?? true)
        model.send(text: "Redis", topic: "t-question", replyTo: menu.id)
        let moved = await wait { self.menus(model).last.flatMap(QuestionCard.init(message:))?.step == 2 }
        XCTAssertTrue(moved)
        XCTAssertEqual(MockSocket.asked.custom, "Redis")
        // A note on the second page, replied to its card.
        let second = try XCTUnwrap(menus(model).last)
        let note = try XCTUnwrap(QuestionCard(message: second)?.actions.first { $0.text == "Add / edit note" })
        model.press(note, on: second)
        _ = await wait { MockSocket.asked.pending?.menu == second.id }
        model.send(text: "Only what the dashboard shows", topic: "t-question", replyTo: second.id)
        let noted = await wait { MockSocket.asked.notes[1] == "Only what the dashboard shows" }
        XCTAssertTrue(noted)
        XCTAssertEqual(menus(model).last.flatMap(QuestionCard.init(message:))?.extras, ["Note: Only what the dashboard shows"])
        // Answered, the replies fold into the question's thread with its menus.
        for text in ["Done", "Submit"] {
            let menu = try XCTUnwrap(menus(model).last)
            let count = menus(model).count
            model.press(try XCTUnwrap(QuestionCard(message: menu)?.actions.first { $0.text == text }), on: menu)
            _ = await wait { self.menus(model).count > count || model.state.messages["t-question"]?.last?.answered != nil }
        }
        let receipt = try XCTUnwrap(model.state.messages["t-question"]?.last)
        let answer = try XCTUnwrap(receipt.answered)
        XCTAssertEqual(AnsweredQuestion.list(answer).map(\.custom), ["Redis", nil])
        XCTAssertEqual(AnsweredQuestion.list(answer).map(\.note), [nil, "Only what the dashboard shows"])
        let drawn = model.rows("t-question", RowsOptions(rows: 1000, showThinking: true, showToolCalls: true, foldResponses: false))
        let thread = try XCTUnwrap(drawn.threads[receipt.id])
        XCTAssertEqual(thread.menus.map(\.id), menus(model).map(\.id))
        XCTAssertEqual(thread.replies.map(\.text), ["Redis", "Only what the dashboard shows"])
        XCTAssertFalse(drawn.shown.contains { $0.text == "Redis" || $0.format == .question })
    }

    /// Claude's own dialog is the chat's one card with no Cancel or other
    /// action: picked at once, a pick sends its option once, and it ends as
    /// an answered card with its buttons gone.
    func testAClaudeDialogIsACardWithoutCancelAnsweredByOnePick() async throws {
        MockSocket.dialog = MockSocket.Dialog()
        let presses = MockSocket.presses.count
        defer { MockSocket.dialog = nil }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let menu = try XCTUnwrap(model.state.messages["t-dialog"]?.first { $0.format == .question })
        let card = try XCTUnwrap(QuestionCard(message: menu))
        XCTAssertEqual(card.actions, [])
        XCTAssertTrue(card.submitsOnPick)
        XCTAssertEqual(card.options.map(\.label), ["How does this work?", "Turn them on", "Not now"])
        XCTAssertEqual(QuestionThread.title(try XCTUnwrap(menu.question)), "Mods")
        // Command mode offers its options, as for any question picked at once.
        let topic = try XCTUnwrap(model.state.topics["t-dialog"])
        XCTAssertEqual(PriorityCard.question(topic, menu)?.options.map(\.text), ["How does this work?", "Turn them on", "Not now"])
        model.press(card.options[2].button, on: menu)
        let answered = await wait { model.state.messages["t-dialog"]?.last?.answered != nil }
        XCTAssertTrue(answered)
        XCTAssertEqual(MockSocket.presses.count - presses, 1)
        XCTAssertEqual(MockSocket.presses.last?["data"].string, "dlg:mods:pick:2")
        XCTAssertEqual(MockSocket.dialog?.presses, 1)
        let now = try XCTUnwrap(model.state.find("t-dialog", id: menu.id))
        XCTAssertTrue(now.isResolvedQuestion)
        XCTAssertNil(QuestionCard(message: now))
        let answer = try XCTUnwrap(model.state.messages["t-dialog"]?.last?.answered)
        XCTAssertEqual(AnsweredQuestion.list(answer).map(\.choices), [["Not now"]])
        let drawn = model.rows("t-dialog", RowsOptions(rows: 1000, showThinking: true, showToolCalls: true, foldResponses: false))
        XCTAssertFalse(drawn.shown.contains { $0.format == .question })
        XCTAssertEqual(drawn.threads.values.first?.ending, .answered)
    }

    /// A reply to a dialog's card picks the option it names.
    func testAReplyToADialogsCardPicksTheOptionItNames() async throws {
        MockSocket.dialog = MockSocket.Dialog()
        defer { MockSocket.dialog = nil }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let menu = try XCTUnwrap(model.state.messages["t-dialog"]?.first { $0.format == .question })
        model.send(text: "turn them on", topic: "t-dialog", replyTo: menu.id)
        let answered = await wait { model.state.messages["t-dialog"]?.last?.answered != nil }
        XCTAssertTrue(answered)
        XCTAssertEqual(MockSocket.dialog?.answer, 1)
        XCTAssertEqual(MockSocket.dialog?.presses, 0)
        XCTAssertTrue(model.state.find("t-dialog", id: menu.id)?.isResolvedQuestion ?? false)
    }

    /// A reply to the open card without pressing anything is its custom answer.
    func testAReplyToTheCardIsItsCustomAnswer() async throws {
        defer { MockSocket.asked = MockSocket.Asked() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let menu = try XCTUnwrap(menus(model).last)
        model.send(text: "Postgres", topic: "t-question", replyTo: menu.id)
        let moved = await wait { self.menus(model).last.flatMap(QuestionCard.init(message:))?.step == 2 }
        XCTAssertTrue(moved)
        XCTAssertEqual(MockSocket.asked.custom, "Postgres")
        XCTAssertTrue(MockSocket.asked.held.isEmpty)
    }

    /// A message sent while the question waits is held, shown waiting beside
    /// the one card, and goes once the question ends.
    func testAMessageSentDuringAQuestionWaitsUntilItEnds() async throws {
        defer { MockSocket.asked = MockSocket.Asked() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let menu = try XCTUnwrap(menus(model).last)
        model.send(text: "Also check evictions", topic: "t-question")
        // The router's copy, shown waiting.
        let shown = await wait {
            let last = model.state.messages["t-question"]?.last
            return last?.text == "Also check evictions" && last?.receipt == .waiting
        }
        XCTAssertTrue(shown)
        let held = try XCTUnwrap(model.state.messages["t-question"]?.last)
        let waiting = await wait { MockSocket.asked.held.count == 1 }
        XCTAssertTrue(waiting)
        // Longer than a sent prompt takes to be read: it stays waiting.
        let read = await wait(3) { model.state.find("t-question", id: held.id)?.receipt != .waiting }
        XCTAssertFalse(read)
        XCTAssertEqual(model.state.find("t-question", id: held.id)?.receipt, .waiting)
        XCTAssertNotEqual(model.state.find("t-question", id: held.id)?.delivery, .rejected)
        XCTAssertEqual(menus(model).map(\.id), [menu.id], "the card is not posted again")
        XCTAssertNotNil(QuestionCard(message: try XCTUnwrap(menus(model).last)))
        // Cancelled, the held message goes.
        let card = try XCTUnwrap(QuestionCard(message: menu))
        model.press(try XCTUnwrap(card.actions.first { $0.text == "Cancel" }), on: menu)
        let went = await wait { model.state.find("t-question", id: held.id)?.receipt == .read }
        XCTAssertTrue(went)
        // The agent's reply is a frame of its own after the receipt's.
        let replied = await wait { model.state.messages["t-question"]?.last?.text == "Got it: **Also check evictions**" }
        XCTAssertTrue(replied, "\(model.state.messages["t-question"]?.last?.text ?? "")")
        XCTAssertTrue(MockSocket.asked.held.isEmpty)
    }

    /// Send now on a prompt waiting mid-turn presses `n:now` on it: the turn
    /// stops, and the prompt goes as the next turn.
    func testSendNowStopsTheTurnSoAWaitingPromptGoesNext() async throws {
        MockSocket.turnSeconds = 60
        defer {
            MockSocket.turnSeconds = 4
            MockSocket.turnRuns = [:]
            MockSocket.midTurn = [:]
            MockSocket.running.remove("t-checklist")
            MockSocket.presses = []
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // As an open chat's composer reads it: which harness each chat runs.
        let listed = await model.refreshHistory()
        XCTAssertTrue(listed)
        model.send(text: "Start on the copy", topic: "t-checklist")
        let running = await wait { model.state.topics["t-checklist"]?.state == .running }
        XCTAssertTrue(running)
        model.send(text: "Actually, shorter please", topic: "t-checklist")
        let waiting = await wait {
            let last = model.state.messages["t-checklist"]?.last
            return last?.text == "Actually, shorter please" && last?.receipt == .waiting
        }
        XCTAssertTrue(waiting)
        let held = try XCTUnwrap(model.state.messages["t-checklist"]?.last)
        XCTAssertTrue(model.canSendNow(held))
        // Not for an agent that runs no turn, nor for a harness without delivers_now.
        var idle = held
        idle.topic = "t-lead"
        XCTAssertFalse(model.canSendNow(idle))
        let harnesses = model.harnesses
        model.harnesses = harnesses.map {
            WireHarness(id: $0.id, name: $0.name, logo: $0.logo, capabilities: $0.capabilities.filter { $0 != "delivers_now" },
                        efforts: $0.efforts, launchable: $0.launchable, running: $0.running)
        }
        XCTAssertFalse(model.canSendNow(held))
        model.harnesses = harnesses
        // The next turn, what waited, ends soon.
        MockSocket.turnSeconds = 0.5
        model.sendNow(held)
        let toasted = await wait { model.toast?.text == "Stopping the turn: your message goes next." }
        XCTAssertTrue(toasted)
        let press = try XCTUnwrap(MockSocket.presses.last)
        XCTAssertEqual(press["data"], "n:now")
        XCTAssertEqual(press["topic"], "t-checklist")
        XCTAssertEqual(press["message"].string, held.id)
        let read = await wait { model.state.find("t-checklist", id: held.id)?.receipt == .read }
        XCTAssertTrue(read)
        XCTAssertFalse(model.canSendNow(try XCTUnwrap(model.state.find("t-checklist", id: held.id))))
        let answered = await wait {
            model.state.messages["t-checklist"]?.contains { $0.text == "Here is my answer to **Actually, shorter please**." } == true
        }
        XCTAssertTrue(answered)
        XCTAssertFalse(model.state.messages["t-checklist"]?.contains { $0.text == "Here is my answer to **Start on the copy**." } ?? true)
        // Pressed again, it no longer waits.
        model.sendNow(held)
        let refused = await wait { model.toast?.text == "That message is no longer waiting." }
        XCTAssertTrue(refused)
    }

    /// Cancel on a prompt Claude holds mid-turn presses `n:cancel` on it: it
    /// is taken back, never sent, and its receipt says cancelled.
    func testCancelTakesBackAPromptWaitingMidTurn() async throws {
        MockSocket.turnSeconds = 60
        defer {
            MockSocket.turnSeconds = 4
            MockSocket.turnRuns = [:]
            MockSocket.midTurn = [:]
            MockSocket.cancelled = []
            MockSocket.running.remove("t-checklist")
            MockSocket.presses = []
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.send(text: "Start on the copy", topic: "t-checklist")
        let running = await wait { model.state.topics["t-checklist"]?.state == .running }
        XCTAssertTrue(running)
        model.send(text: "Actually, shorter please", topic: "t-checklist")
        let waiting = await wait {
            let last = model.state.messages["t-checklist"]?.last
            return last?.text == "Actually, shorter please" && last?.receipt == .waiting && last?.cancellable == true
        }
        XCTAssertTrue(waiting)
        let held = try XCTUnwrap(model.state.messages["t-checklist"]?.last)
        XCTAssertTrue(model.canCancel(held))
        // Not one Vendetta can no longer keep from the agent.
        var taken = held
        taken.cancellable = nil
        XCTAssertFalse(model.canCancel(taken))
        model.cancelWaiting(held)
        let toasted = await wait { model.toast?.text == "Cancelled. It will not be sent." }
        XCTAssertTrue(toasted)
        let press = try XCTUnwrap(MockSocket.presses.last)
        XCTAssertEqual(press["data"], "n:cancel")
        XCTAssertEqual(press["topic"], "t-checklist")
        XCTAssertEqual(press["message"].string, held.id)
        let cancelled = await wait { model.state.find("t-checklist", id: held.id)?.receipt == .cancelled }
        XCTAssertTrue(cancelled)
        let after = try XCTUnwrap(model.state.find("t-checklist", id: held.id))
        XCTAssertNil(after.cancellable)
        XCTAssertFalse(model.canCancel(after))
        XCTAssertFalse(model.canSendNow(after))
        XCTAssertTrue(MockSocket.midTurn["t-checklist"]?.isEmpty ?? true)
        // Pressed again, it is no longer there to take back.
        model.cancelWaiting(held)
        let refused = await wait { model.toast?.text == "It already went to the agent." }
        XCTAssertTrue(refused)
    }

    func testACancelledQuestionSaysSo() async throws {
        defer { MockSocket.asked = MockSocket.Asked() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let menu = try XCTUnwrap(menus(model).last)
        let card = try XCTUnwrap(QuestionCard(message: menu))
        model.press(try XCTUnwrap(card.actions.first { $0.text == "Cancel" }), on: menu)
        let cancelled = await wait { model.state.messages["t-question"]?.last?.answered?.cancelled == true }
        XCTAssertTrue(cancelled)
        XCTAssertNil(QuestionCard(message: try XCTUnwrap(model.state.find("t-question", id: menu.id))))
        let receipt = try XCTUnwrap(model.state.messages["t-question"]?.last)
        let drawn = model.rows("t-question", RowsOptions(rows: 1000, showThinking: true, showToolCalls: true, foldResponses: false))
        XCTAssertEqual(drawn.threads[receipt.id]?.ending, .cancelled)
    }

    func testCreateOpensTheNewChatAtOnceWithItsFirstMessageWaitingUntilItIsReady() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.startScale = nil
        }
        MockSocket.startScale = 0.05
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let project = ProjectSession(name: "shop", cwd: "/home/me/projects/shop")
        model.path = [.project("shop")]
        let started = await model.startAgent(in: project, provider: nil, prompt: "Fix the failing test")
        XCTAssertTrue(started)
        // Open as Create answers, over the project it was started from.
        guard case .topic(let id?) = model.path.last else { return XCTFail("the chat did not open: \(model.path)") }
        XCTAssertEqual(model.path.first, .project("shop"))
        let topic = try XCTUnwrap(model.state.topics[id])
        XCTAssertEqual(topic.startView()?.phase, "launching")
        XCTAssertEqual(topic.startView()?.title, "Starting the agent…")
        let first = try XCTUnwrap(model.state.messages[id]?.first { $0.from == .owner })
        XCTAssertEqual(first.text, "Fix the failing test")
        XCTAssertEqual(first.receipt, .waiting)
        // A send that reaches it while it starts is refused as starting, and queued instead.
        model.send(text: "Also check the docs", topic: id)
        let queued = await wait { model.feed(id).queue?.items.contains { $0.text == "Also check the docs" } == true }
        XCTAssertTrue(queued)
        XCTAssertFalse(model.state.messages[id]?.contains { $0.text == "Also check the docs" } ?? true, "no failed copy is left")
        // It needs the owner in its terminal, then becomes ready, the message read.
        let asked = await wait { model.state.topics[id]?.startView()?.phase == "needs_you" }
        XCTAssertTrue(asked)
        XCTAssertEqual(model.state.topics[id]?.startView()?.detail, MockSocket.trustReason)
        // Open terminal reads it while it starts: the dialog it waits on, in the sheet, not the chat.
        model.inspect(topic: id)
        let read = await wait { model.inspection?.reply?.text.contains("Do you trust the files") == true }
        XCTAssertTrue(read, "\(String(describing: model.inspection))")
        XCTAssertFalse(model.state.messages[id]?.contains { $0.text == "/read" } ?? false)
        model.inspection = nil
        let ready = await wait(10) { model.state.topics[id]?.start == nil && model.state.topics[id]?.state == .running }
        XCTAssertTrue(ready)
        let taken = await wait { model.state.messages[id]?.first { $0.from == .owner }?.receipt == .read }
        XCTAssertTrue(taken)
    }

    func testAFailedStartRetriesInTheSameChatAndSendsQueueMeanwhile() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.startScale = nil
            MockSocket.startScenario = nil
        }
        MockSocket.startScale = 0.05
        MockSocket.startScenario = "failed"
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let project = ProjectSession(name: "shop", cwd: "/home/me/projects/shop")
        let started = await model.startAgent(in: project, provider: nil, prompt: "Fix the failing test")
        XCTAssertTrue(started)
        guard case .topic(let id?) = model.path.last else { return XCTFail("the chat did not open") }
        // While it starts, the composer queues: a send is refused.
        XCTAssertEqual(model.state.topics[id]?.startView()?.queues, true)
        let queued = await model.queue("add", topic: id, text: "Then run the suite")
        XCTAssertTrue(queued)
        let failed = await wait { model.state.topics[id]?.startView()?.failed == true }
        XCTAssertTrue(failed)
        let view = try XCTUnwrap(model.state.topics[id]?.startView())
        XCTAssertEqual(view.title, "The agent didn't start")
        XCTAssertEqual(view.detail, MockSocket.exitedReason)
        XCTAssertTrue(view.retry)
        XCTAssertEqual(model.state.topics[id]?.state, .exited)
        XCTAssertEqual(model.state.messages[id]?.first { $0.from == .owner }?.receipt, .waiting, "it waits for the retry")
        await model.retryStart(topic: id)
        XCTAssertNil(model.toast)
        XCTAssertEqual(model.state.topics[id]?.startView()?.phase, "launching")
        let ready = await wait(10) { model.state.topics[id]?.start == nil }
        XCTAssertTrue(ready)
        // The queue goes after its first turn.
        let went = await wait(10) { model.state.messages[id]?.contains { $0.text == "Then run the suite" } == true }
        XCTAssertTrue(went)
        // A ready chat has no start to retry.
        await model.retryStart(topic: id)
        XCTAssertEqual(model.toast?.isError, true)
    }

    func testAStartingChatCanBeDeleted() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.startScenario = nil
        }
        MockSocket.startScenario = "starting"
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let project = ProjectSession(name: "shop", cwd: "/home/me/projects/shop")
        _ = await model.startAgent(in: project, provider: nil, prompt: "Fix the failing test")
        guard case .topic(let id?) = model.path.last else { return XCTFail("the chat did not open") }
        XCTAssertTrue(model.state.topics[id]?.starting == true)
        let menu = ChatAction.menu(for: try XCTUnwrap(model.state.topics[id]), interrupt: true, pinned: false)
        XCTAssertTrue(menu.joined().contains(.delete))
        XCTAssertFalse(menu.joined().contains(.stop))
        let deleted = await model.delete([.chat(id, title: "New agent")])
        XCTAssertTrue(deleted)
        let gone = await wait { model.state.topics[id] == nil }
        XCTAssertTrue(gone)
    }

    /// A chat in Chats names no project and no folder: the worker gives it a
    /// folder of its own there, and it is listed under Chats.
    func testANewChatInChatsSendsNoProjectOrFolder() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.lastCreate = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        _ = await model.startAgent(in: .chats, provider: nil, prompt: "Plan a weekend trip")
        let sent = try XCTUnwrap(MockSocket.lastCreate)
        XCTAssertNil(sent["project"].string)
        XCTAssertNil(sent["cwd"].string)
        guard case .topic(let id?) = model.path.last else { return XCTFail("the chat did not open") }
        let topic = try XCTUnwrap(model.state.topics[id])
        XCTAssertEqual(model.listing.projectName(topic), Kit.constants.chats)
    }

    /// New Agent in Team: `in_team` names the manager's chat, and the new chat
    /// is beneath it, muted, from its first frame.
    func testANewAgentInATeamNamesItsManagerAndStartsBeneathIt() async throws {
        let teams = MockSocket.teams, muted = MockSocket.muted
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.lastCreate = nil
            MockSocket.teams = teams
            MockSocket.muted = muted
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let project = ProjectSession(name: "vendetta", cwd: "/home/me/projects/vendetta")
        let started = await model.startAgent(in: project, provider: nil, prompt: "Check the HUD", inTeam: "t-lead")
        XCTAssertTrue(started)
        XCTAssertEqual(MockSocket.lastCreate?["in_team"].string, "t-lead")
        guard case .topic(let id?) = model.path.last else { return XCTFail("the chat did not open") }
        let topic = try XCTUnwrap(model.state.topics[id])
        XCTAssertEqual(topic.managers, ["t-lead"])
        XCTAssertTrue(topic.muted)
        // Without it, an agent joins no team.
        _ = await model.startAgent(in: project, provider: nil, prompt: "Alone")
        XCTAssertNil(MockSocket.lastCreate?["in_team"].string)
    }

    func testNewAgentsGetOptionsAndProjectsInTheServersOrderAndRunOnTheChoices() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.lastCreate = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjects()
        XCTAssertEqual(
            model.projects.map(\.name), [Kit.constants.chats] + MockSocket.sessions.map(\.name),
            "Chats, then most recently used first, as the server sends them")
        let options = try XCTUnwrap(model.launchOptions)
        XCTAssertEqual(options.choices(for: "")?.provider, "claude")
        XCTAssertEqual(options.choices(for: "opencode")?.efforts, [])
        let project = ProjectSession(name: "shop", cwd: "/home/me/projects/shop")
        let started = await model.startAgent(in: project, provider: "codex", pick: LaunchPick(model: "gpt-5.5", effort: "high"))
        XCTAssertTrue(started)
        XCTAssertEqual(MockSocket.lastCreate?["model"].string, "gpt-5.5")
        XCTAssertEqual(MockSocket.lastCreate?["effort"].string, "high")
        // Left out, the provider's own; an effort the provider lacks is refused.
        _ = await model.startAgent(in: project, provider: nil)
        XCTAssertNil(MockSocket.lastCreate?["model"].string)
        XCTAssertNil(MockSocket.lastCreate?["effort"].string)
        let refused = await model.startAgent(in: project, provider: "opencode", pick: LaunchPick(effort: "high"))
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.isError, true)
        // A manager runs on its choices too.
        _ = await model.startAgent(in: project, provider: nil, pick: LaunchPick(model: "opus"), manager: true)
        XCTAssertEqual(MockSocket.lastCreate?["manager"], true)
        XCTAssertEqual(MockSocket.lastCreate?["model"].string, "opus")
    }

    /// On a place with placement rules the sheet grays what it refuses and
    /// preselects its default login; a start sends the login picked, and one
    /// the place refuses starts nothing, with why.
    func testPlacementGraysAndTheLoginPickIsSent() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.lastCreate = nil
            MockSocket.createdLogins = [:]
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjects()
        let options = try XCTUnwrap(model.launchOptions)
        let shop = try XCTUnwrap(model.projects.first { $0.name == "shop" })
        let gpu = try XCTUnwrap(shop.place(nil)?.place)
        XCTAssertEqual(options.harnessDenied("codex", place: gpu), "Codex stays off the GPU box")
        XCTAssertNil(options.harnessDenied("codex", place: "host"))
        XCTAssertEqual(options.allowedProvider("codex", place: gpu), "")
        let omp = options.loginRow("omp", place: gpu)
        XCTAssertEqual(
            omp.logins.map(\.label),
            ["Claude · This worker", "Claude · Coordinator", "ChatGPT · Coordinator", "omp's own login"])
        XCTAssertEqual(omp.logins.first?.reason, "The GPU box takes Claude only from the coordinator")
        XCTAssertEqual(omp.preselected?.label, "Claude · Coordinator")
        XCTAssertEqual(options.loginRow("omp", place: "host").preselected?.label, "Claude · This worker")
        XCTAssertEqual(
            options.choices(for: "omp", on: omp.login("codex=coordinator"))?.models.map(\.id), ["openai-codex/gpt-5.5"])

        let started = await model.startAgent(in: shop, provider: "omp", login: omp.login("codex=coordinator")?.wire)
        XCTAssertTrue(started)
        XCTAssertEqual(MockSocket.lastCreate?["login"], ["provider": "codex", "source": "coordinator"])
        let refused = await model.startAgent(in: shop, provider: "omp", login: ["provider": "claude", "source": "own"])
        XCTAssertFalse(refused)
        XCTAssertEqual(
            model.toast?.text,
            "omp's own Claude login may not be used on gpu-box: The GPU box takes Claude only from the coordinator")
        let denied = await model.startAgent(in: shop, provider: "codex")
        XCTAssertFalse(denied)
        XCTAssertEqual(model.toast?.text, "codex may not run on gpu-box: Codex stays off the GPU box")
    }

    /// A record's agent starts by its id on its default place, or the place
    /// picked; a place that refuses starts nothing, with why.
    func testANewAgentStartsOnTheProjectsPlace() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.lastCreate = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjects()
        let shop = try XCTUnwrap(model.projects.first { $0.name == "shop" })
        XCTAssertEqual(shop.defaultPlace, "gpu-box")
        XCTAssertEqual(shop.place(nil)?.clonable, true)
        let started = await model.startAgent(in: shop, provider: nil)
        XCTAssertTrue(started)
        XCTAssertEqual(MockSocket.lastCreate?["project_id"].string, shop.record)
        XCTAssertNil(MockSocket.lastCreate?["place"].string, "the default place goes unnamed")
        XCTAssertNil(MockSocket.lastCreate?["cwd"].string)
        _ = await model.startAgent(in: shop, place: "host", provider: nil)
        XCTAssertEqual(MockSocket.lastCreate?["place"].string, "host")
        let refused = await model.startAgent(in: shop, place: "mac-mini", provider: nil)
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.text, "forge.example does not answer from mac-mini")
        // Its group is its record's.
        XCTAssertEqual(model.listing.groups["g-shop"]?.projectId, shop.record)
        XCTAssertEqual(model.record("shop")?.record, shop.record)
    }

    /// The owner sets a record's name, colour, and default place; the
    /// projects and the group follow, and the screen follows the name.
    func testProjectSettingsChangeTheRecord() async throws {
        let saved = MockSocket.records
        defer {
            MockSocket.records = saved
            MockSocket.groupNames = [:]
            MockSocket.projectColors = [:]
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjects()
        let coach = try XCTUnwrap(model.record("peak-coach"))
        XCTAssertEqual(coach.defaultPlace, "mac-mini")
        model.path = [.project("peak-coach")]
        let ok = await model.setProject(coach, name: "coach", color: 9, defaultPlace: "host")
        XCTAssertTrue(ok)
        model.renamedProject(from: "peak-coach", to: "coach")
        XCTAssertEqual(model.path, [.project("coach")])
        let renamed = try XCTUnwrap(model.projects.first { $0.record == coach.record })
        XCTAssertEqual(renamed.name, "coach")
        XCTAssertEqual(renamed.color, 9)
        XCTAssertEqual(renamed.defaultPlace, "host")
        XCTAssertEqual(renamed.places.first?.place, "host", "the default leads")
        let named = await wait { model.listing.groups["g-coach"]?.name == "coach" }
        XCTAssertTrue(named, "the group is named after its record")
        XCTAssertEqual(model.projectColor("coach"), 9)
        // A name another project has is refused, with why.
        let taken = await model.setProject(renamed, name: "shop")
        XCTAssertFalse(taken)
        XCTAssertEqual(model.toast?.text, "A project is already named shop")
    }

    func testPairingStoresTheIssuedToken() async throws {
        let model = model(paired: false)
        XCTAssertFalse(model.hasCredentials)
        model.pair(try XCTUnwrap(PairingLink(server: "mock.invalid", code: MockServer.code)), deviceName: "Test")
        let paired = await wait { model.hasCredentials && model.isOnline }
        XCTAssertTrue(paired)
        let bad = self.model(paired: false)
        bad.pair(try XCTUnwrap(PairingLink(server: "mock.invalid", code: "ZZZZZZZZZZZZZZZZZZZZ")), deviceName: "Test")
        let refused = await wait { bad.pairingError != nil }
        XCTAssertTrue(refused)
        XCTAssertFalse(bad.hasCredentials)
    }

    /// A device whose token the server refused pairs again from a new link, keeping its history;
    /// a refused code leaves its pairing as it was; another server's link starts afresh.
    func testAPairingLinkPairsADeviceTheServerRefused() async throws {
        let keychain = MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: "revoked", device: "d"))
        let model = AppModel(
            factory: MockServer(), keychain: keychain,
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        let refused = await wait { model.link == .refused(code: "unauthorized", message: "This device is not paired") }
        XCTAssertTrue(refused)
        model.pair(try XCTUnwrap(PairingLink(server: "mock.invalid", code: "ZZZZZZZZZZZZZZZZZZZZ")), deviceName: "Test")
        let toasted = await wait { model.toast?.text == "Invalid pairing code" }
        XCTAssertTrue(toasted)
        XCTAssertTrue(model.hasCredentials)
        XCTAssertEqual(keychain.credentials?.token, "revoked")
        model.pair(try XCTUnwrap(PairingLink(server: "mock.invalid", code: MockServer.code)), deviceName: "Test")
        let paired = await wait { model.isOnline && model.synced && keychain.credentials?.token == MockServer.token }
        XCTAssertTrue(paired)
        XCTAssertFalse(model.state.topics.isEmpty)
        model.pair(try XCTUnwrap(PairingLink(server: "other.invalid", code: MockServer.code)), deviceName: "Test")
        XCTAssertTrue(model.state.topics.isEmpty)
        XCTAssertEqual(model.server?.host(), "other.invalid")
    }

    func testPhotosDownloadThroughTheBlobCache() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let url = await model.blobURL("b-chart")
        XCTAssertNotNil(url.flatMap { UIImage(contentsOfFile: $0.path) })
        XCTAssertNotNil(model.blobs.url("b-chart"))
    }

    func testTasksLoad() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.refreshTasks()
        let loaded = await wait { model.tasks != nil }
        XCTAssertTrue(loaded)
        XCTAssertEqual(model.tasks?.tasks.first?.title, "Renew passport")
        XCTAssertEqual(model.tasks?.tasks.first?.overdue(at: Date()), true)
    }

    func testUnpairClearsCredentialsAndHistory() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.unpair()
        XCTAssertFalse(model.hasCredentials)
        XCTAssertTrue(model.state.topics.isEmpty)
    }

    func testPagesPinToTheirChat() async throws {
        let saved = MockSocket.pins
        defer { MockSocket.pins = saved }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.state.topics["t-coach"]?.pins.map(\.title), ["Training log", "Rest timer"])
        XCTAssertEqual(model.state.topics["t-running"]?.pins.map(\.title), ["Retry race"])
        let retry = PageRef(blob: "page-retry", title: "Retry race", page: nil)
        let pinned = await model.pin(retry, topic: "t-coach")
        XCTAssertTrue(pinned)
        let shown = await wait { model.state.topics["t-coach"]?.pins.count == 3 }
        XCTAssertTrue(shown)
        // Pinning again does nothing.
        _ = await model.pin(retry, topic: "t-coach")
        XCTAssertEqual(model.state.topics["t-coach"]?.pins.map(\.title), ["Training log", "Rest timer", "Retry race"])
        let rest = try XCTUnwrap(model.state.topics["t-coach"]?.pins[1])
        let unpinned = await model.unpin(rest, topic: "t-coach")
        XCTAssertTrue(unpinned)
        let gone = await wait { model.state.topics["t-coach"]?.pins.map(\.title) == ["Training log", "Retry race"] }
        XCTAssertTrue(gone)
        XCTAssertTrue(model.pinning.isEmpty)
    }

    func testAPageSavesAndLoadsItsState() async throws {
        let saved = MockSocket.pageState
        defer { MockSocket.pageState = saved }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let bridge = PageBridge(
            model: model, topic: "t-coach", page: PageRef(blob: "page-training", title: "Training log", page: "2026-10-31-training-log"))
        let stored = await bridge.receive(["vendetta": "save", "id": "1", "value": #"{"sets":[{"kg":62.5,"reps":8}]}"#])
        XCTAssertEqual(stored, PageBridge.Answer(id: "1", ok: true))
        let loaded = await bridge.receive(["vendetta": "load", "id": "2"])
        XCTAssertEqual(loaded, PageBridge.Answer(id: "2", ok: true, value: ["sets": [["kg": .number(62.5), "reps": 8]]]))
        // Neither a value too large nor one that is not JSON reaches the server.
        let large = await bridge.receive(["vendetta": "save", "id": "3", "value": "\"" + String(repeating: "x", count: 300_000) + "\""])
        XCTAssertEqual(large?.ok, false)
        let broken = await bridge.receive(["vendetta": "save", "id": "4", "value": "{"])
        XCTAssertEqual(broken?.ok, false)
        let again = await bridge.receive(["vendetta": "load", "id": "5"])
        XCTAssertEqual(again?.value, ["sets": [["kg": .number(62.5), "reps": 8]]])
    }

    func testAPageSendsOnlyRightAfterATapAndItsAlertArrivesLive() async throws {
        // Silent: tests make no sound.
        let sounds = UserDefaults.standard.object(forKey: AlertPlayer.soundsKey)
        UserDefaults.standard.set(false, forKey: AlertPlayer.soundsKey)
        defer { UserDefaults.standard.set(sounds, forKey: AlertPlayer.soundsKey) }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Alerts in a snapshot are history: no notice, no sound.
        XCTAssertNotNil(model.state.messages["t-coach"]?.first { $0.alert == .alarm })
        XCTAssertNil(model.alertNotice)
        let bridge = PageBridge(
            model: model, topic: "t-coach", page: PageRef(blob: "page-training", title: "Training log", page: "2026-10-31-training-log"))
        var sent: [String] = []
        bridge.onSent = { sent.append($0) }
        let untapped = await bridge.receive(["vendetta": "send", "id": "1", "text": "Dips: 12, 10"])
        XCTAssertEqual(untapped?.ok, false)
        bridge.gesture(at: Date().addingTimeInterval(-6))
        let late = await bridge.receive(["vendetta": "send", "id": "2", "text": "Dips: 12, 10"])
        XCTAssertEqual(late?.ok, false)
        XCTAssertEqual(sent, [])
        XCTAssertFalse(model.state.messages["t-coach"]?.contains { $0.text == "Dips: 12, 10" } ?? true)

        bridge.gesture()
        let accepted = await bridge.receive(["vendetta": "send", "id": "3", "text": "Dips: 12, 10"])
        XCTAssertEqual(accepted, PageBridge.Answer(id: "3", ok: true))
        XCTAssertEqual(sent.count, 1)
        let message = try XCTUnwrap(model.state.sent(clientId: sent[0], in: "t-coach"))
        XCTAssertEqual(message.text, "Dips: 12, 10")
        XCTAssertEqual(message.page, "Training log")
        XCTAssertFalse(message.id.hasPrefix("local-"))

        // The older reply handler sends too, and answers nothing.
        bridge.gesture()
        let reply = await bridge.receive(["reply": "Starting my next set"])
        XCTAssertNil(reply)
        let replied = await wait {
            model.state.messages["t-coach"]?.contains { $0.from == .owner && $0.text == "Starting my next set" && $0.page == "Training log" } == true
        }
        XCTAssertTrue(replied)

        // The agent answers, then its alert arrives live and shows over the chat list.
        let answered = await wait(8) {
            PageReply(model.state.replies(after: message.id, in: "t-coach")).isReply
        }
        XCTAssertTrue(answered)
        let alerted = await wait(12) { model.alertNotice?.message.text == "Rest is over: start your next set." }
        XCTAssertTrue(alerted)
        XCTAssertEqual(model.alertNotice?.message.alert, .alarm)
        XCTAssertEqual(model.alertNotice?.chat, "Training coach")
        // The second message's alert too, so nothing arrives during later tests.
        let both = await wait(8) {
            model.state.messages["t-coach"]?.filter { !$0.isHistory && $0.text == "Rest is over: start your next set." }.count == 2
        }
        XCTAssertTrue(both)
    }

    /// The mock's running timer, due that many seconds after the next snapshot.
    func freshTimer(_ seconds: Double) -> () -> Void {
        let saved = (MockSocket.timerSeconds, MockSocket.timerEnds, MockSocket.timerState)
        let sounds = UserDefaults.standard.object(forKey: AlertPlayer.soundsKey)
        UserDefaults.standard.set(false, forKey: AlertPlayer.soundsKey)
        (MockSocket.timerSeconds, MockSocket.timerEnds, MockSocket.timerState) = (seconds, nil, "running")
        return {
            (MockSocket.timerSeconds, MockSocket.timerEnds, MockSocket.timerState) = saved
            UserDefaults.standard.set(sounds, forKey: AlertPlayer.soundsKey)
        }
    }

    func testATimerRingsWhenDueAndOnlyThen() async throws {
        // Long enough to be still running once connected on a loaded simulator.
        let restore = freshTimer(5)
        defer { restore() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.state.messages["t-coach"]?.compactMap(\.timer).map(\.state), [.cancelled, .done, .running])
        // The one that rang before is history.
        XCTAssertNil(model.alertNotice)
        let rang = await wait(12) { model.alertNotice?.message.text == "Rest before the last set" }
        XCTAssertTrue(rang)
        XCTAssertEqual(model.alertNotice?.message.timer?.state, .done)
        XCTAssertEqual(model.alertNotice?.message.alert, .alarm)
    }

    func testCancellingATimerStopsItQuietly() async throws {
        let restore = freshTimer(60)
        defer { restore() }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let timer = try XCTUnwrap(model.state.messages["t-coach"]?.last { $0.timer?.state == .running }?.timer)
        await model.cancelTimer(timer.id)
        let cancelled = await wait {
            model.state.messages["t-coach"]?.contains { $0.timer?.id == timer.id && $0.timer?.state == .cancelled } == true
        }
        XCTAssertTrue(cancelled)
        XCTAssertTrue(model.cancellingTimers.isEmpty)
        XCTAssertNil(model.alertNotice)
        // Once it ended, another cancel is refused and changes nothing.
        await model.cancelTimer(timer.id)
        XCTAssertEqual(model.toast?.text, "That timer has already ended")
    }

    func testInterruptEndsOnlyARunningTurnWithOneRequest() async throws {
        defer { MockSocket.interrupted = [] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.interrupt(topic: "t-master")
        XCTAssertEqual(model.toast?.text, "The agent isn't working on a turn. Nothing was interrupted.")
        model.toast = nil
        let count = model.state.messages["t-running"]?.count
        // While the first is in flight its item is disabled, and another tap sends nothing.
        let first = Task { await model.interrupt(topic: "t-running") }
        await Task.yield()
        XCTAssertTrue(model.interrupting.contains("t-running"))
        await model.interrupt(topic: "t-running")
        XCTAssertTrue(model.interrupting.contains("t-running"))
        await first.value
        let ready = await wait { model.state.topics["t-running"]?.state == .idle }
        XCTAssertTrue(ready)
        XCTAssertNil(model.toast)
        XCTAssertTrue(model.interrupting.isEmpty)
        XCTAssertEqual(model.state.messages["t-running"]?.count, count)
    }

    func testStopThatRunsOnShowsStoppingThenForceStopEndsIt() async throws {
        defer {
            MockSocket.stopped = []
            MockSocket.stoppingSince = [:]
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let id = MockSocket.stubborn
        XCTAssertNil(model.state.topics[id]?.stoppingMs)
        // Force stop before any Stop reached it is refused, and says so.
        await model.forceStop(topic: id)
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertEqual(model.state.topics[id]?.state, .running)
        model.toast = nil
        // Its agent runs on after Stop: no error, and its chat carries when the Stop reached it.
        await model.stop(topic: id)
        XCTAssertNil(model.toast)
        XCTAssertTrue(model.stopping.isEmpty)
        let stopping = await wait { model.state.topics[id]?.stoppingMs != nil }
        XCTAssertTrue(stopping)
        let topic = try XCTUnwrap(model.state.topics[id])
        XCTAssertEqual(topic.state, .running)
        let since = try XCTUnwrap(topic.stoppingMs)
        let at = { (ms: Int64) in Date(timeIntervalSince1970: Double(since + ms) / 1000) }
        XCTAssertEqual(stopControl(topic, now: at(7_000)).label, "Stopping 0:07")
        XCTAssertNil(stopControl(topic, now: at(7_000)).action)
        XCTAssertEqual(stopControl(topic, now: at(10_000)).phase, "force_stop")
        XCTAssertEqual(stopControl(topic, now: at(10_000)).action, "force_stop")
        // Force stop ends that process: the chat shows it exited, no longer stopping.
        await model.forceStop(topic: id)
        XCTAssertNil(model.toast)
        XCTAssertTrue(model.forceStopping.isEmpty)
        let exited = await wait { model.state.topics[id]?.state == .exited }
        XCTAssertTrue(exited)
        XCTAssertNil(model.state.topics[id]?.stoppingMs)
        XCTAssertEqual(stopControl(model.state.topics[id]).phase, "stop")
        // Exited, its menu offers Delete, and auto-delete counts down.
        let gone = try XCTUnwrap(model.state.topics[id])
        XCTAssertTrue(ChatAction.menu(for: gone, interrupt: false, pinned: false).joined().contains(.delete))
        XCTAssertTrue(deletesIn(gone.deletesMs)?.hasPrefix("Deletes in") == true)
        // Another chat's Stop ends it at once, as before.
        await model.stop(topic: "t-running")
        let ended = await wait { model.state.topics["t-running"]?.state == .exited }
        XCTAssertTrue(ended)
        XCTAssertNil(model.state.topics["t-running"]?.stoppingMs)
    }

    func testAChatWhoseHistoryFailedRetriesAndGetsItsMessages() async throws {
        defer {
            MockSocket.historyFailed = [:]
            MockSocket.historyRetries = []
            MockSocket.historyRetryFails = false
            MockSocket.historyRetryTakes = 1_500_000_000
        }
        MockSocket.historyFailed = ["t-docs": "failed"]
        MockSocket.historyRetries = []
        MockSocket.historyRetryFails = true
        MockSocket.historyRetryTakes = 300_000_000
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Its history could not be read: the topic says so, and it has no messages.
        XCTAssertEqual(model.state.topics["t-docs"]?.history, .failed)
        XCTAssertNil(model.state.topics["t-running"]?.history)
        XCTAssertTrue(model.feed("t-docs").messages.isEmpty)
        // Retry sends `retry_history`; it reads `retrying`, then `failed` again.
        model.retryHistory("t-docs")
        let sent = await wait { MockSocket.historyRetries == ["t-docs"] }
        XCTAssertTrue(sent)
        let tried = await wait { model.state.topics["t-docs"]?.history == .retrying }
        XCTAssertTrue(tried)
        let failedAgain = await wait { model.state.topics["t-docs"]?.history == .failed }
        XCTAssertTrue(failedAgain)
        XCTAssertTrue(model.feed("t-docs").messages.isEmpty)
        // Retried again and read: its messages arrive and `history` goes.
        MockSocket.historyRetryFails = false
        model.retryHistory("t-docs")
        let retrying = await wait { model.state.topics["t-docs"]?.history == .retrying }
        XCTAssertTrue(retrying)
        let read = await wait { model.state.topics["t-docs"]?.history == nil }
        XCTAssertTrue(read)
        XCTAssertFalse(model.feed("t-docs").messages.isEmpty)
        XCTAssertEqual(MockSocket.historyRetries, ["t-docs", "t-docs"])
    }

    func testRestartClearsAnOlderBuildAndAsksBeforeForcingABusyAgent() async throws {
        defer { MockSocket.restarted = [:] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        _ = await model.refreshHistory()
        // Checklist's Claude runs an older build: its chat says which, worded by the kit.
        let stale = try XCTUnwrap(model.state.topics["t-checklist"])
        XCTAssertEqual(stale.staleBuild?.running, "2.1.330")
        XCTAssertEqual(model.updateLine(stale), "Claude 2.1.330 · update available")
        XCTAssertNil(model.updateLine(model.state.topics["t-running"]))
        // A live chat's menu offers Restart before Stop; an exited one neither.
        let menu = ChatAction.menu(for: stale, interrupt: false, pinned: false).joined()
        XCTAssertEqual(Array(menu.suffix(3)), [.restart, .stop, .delete])
        XCTAssertFalse(ChatAction.menu(for: try XCTUnwrap(model.state.topics["t-docs"]), interrupt: false, pinned: false)
            .joined().contains(.restart))
        // Idle, it restarts at once; the older build's line goes with the chat's next topic.
        let asks = await model.restart(topic: "t-checklist")
        XCTAssertFalse(asks)
        XCTAssertTrue(model.restarting.isEmpty)
        XCTAssertEqual(model.toast?.isError, false)
        XCTAssertEqual(MockSocket.restarted["t-checklist"], false)
        let cleared = await wait { model.state.topics["t-checklist"]?.staleBuild == nil }
        XCTAssertTrue(cleared)
        XCTAssertNil(model.updateLine(model.state.topics["t-checklist"]))
        model.toast = nil
        // Working, it is refused as busy: no error shown, the caller asks, and forced it restarts.
        let busy = await model.restart(topic: "t-running")
        XCTAssertTrue(busy)
        XCTAssertNil(model.toast)
        XCTAssertNil(MockSocket.restarted["t-running"])
        XCTAssertFalse(forceRestartPrompt().isEmpty)
        let forcedAsks = await model.restart(topic: "t-running", force: true)
        XCTAssertFalse(forcedAsks)
        XCTAssertEqual(MockSocket.restarted["t-running"], true)
        XCTAssertEqual(model.toast?.isError, false)
        XCTAssertEqual(model.toast?.text, "Restarted Fix flaky tests")
        model.toast = nil
        // Any other refusal shows its words, without a leading code.
        _ = await model.restart(topic: "t-docs")
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertEqual(model.toast?.text, "It is no longer running. Nothing was restarted.")
        XCTAssertEqual(AppModel.refusalWords("busy: It is in a turn."), "It is in a turn.")
        XCTAssertEqual(AppModel.refusalWords("Offline. Nothing was sent."), "Offline. Nothing was sent.")
    }

    func testTeamsNestAndChangeThroughTheWorker() async throws {
        let seeded = (MockSocket.teams, MockSocket.joined)
        defer {
            (MockSocket.teams, MockSocket.joined) = seeded
            MockSocket.created = []
            MockSocket.newGroups = [:]
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Release lead in vendetta leads Fix flaky tests there and Deploy in shop.
        let lead = try XCTUnwrap(model.state.tree().sections.flatMap(\.rows).first { $0.id == "t-lead" })
        XCTAssertTrue(lead.topic.manager)
        XCTAssertEqual(Set(lead.members.map(\.id)), ["t-running", "t-approval", "t-checklist"])
        XCTAssertEqual(lead.team.first { $0.id == "t-approval" }?.elsewhere, true, "beneath its manager Deploy shows shop")
        XCTAssertEqual(lead.team.first { $0.id == "t-running" }?.elsewhere, false)
        // Its only manager runs in vendetta: Deploy heads shop too, managed by Release lead.
        let shop = try XCTUnwrap(model.state.tree().sections.first { $0.title == "shop" })
        XCTAssertEqual(shop.rows.first { $0.id == "t-approval" }?.managedBy, "t-lead")
        XCTAssertNil(shop.rows.first { $0.id == "t-store" }?.managedBy)
        // Adding Refactor to the team: its chat follows.
        let added = await model.assign(["t-question"], to: "t-lead")
        XCTAssertTrue(added)
        let joined = await wait { model.state.topics["t-question"]?.managers == ["t-lead"] }
        XCTAssertTrue(joined)
        // A manager cannot join a team beneath it: refused, and nothing changes.
        let refused = await model.assign(["t-lead"], to: "t-running")
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertEqual(model.state.topics["t-lead"]?.managers, [])
        // A member leaves; then the team ends and the rest are free.
        let left = await model.release(["t-question"])
        XCTAssertTrue(left)
        let free = await wait { model.state.topics["t-question"]?.managers == [] }
        XCTAssertTrue(free)
        let ended = await model.release(["t-lead"])
        XCTAssertTrue(ended)
        let dissolved = await wait {
            model.state.topics["t-lead"]?.manager == false && model.state.topics.values.allSatisfy { !$0.managers.contains("t-lead") }
        }
        XCTAssertTrue(dissolved)
        // A new manager's chat opens at once, starting, and leads the agents it was given.
        let project = ProjectSession(name: "shop", cwd: "/home/me/projects/shop")
        let started = await model.startAgent(in: project, provider: nil, manager: true, members: ["t-thinking"], task: "Ship it")
        XCTAssertTrue(started)
        let manager = try XCTUnwrap(model.state.topics.values.first { $0.manager && $0.id.hasPrefix("t-new-") })
        XCTAssertEqual(model.current, .topic(manager.id))
        XCTAssertEqual(manager.startView()?.title, "Starting the manager…")
        XCTAssertEqual(model.state.topics["t-thinking"]?.managers, [manager.id])
        let briefed = await wait(10) { model.state.topics[manager.id]?.start == nil }
        XCTAssertTrue(briefed)
    }

    func testThreeLevelTeamsNestAndASubManagerLeavesKeepingItsOwn() async throws {
        let seeded = (MockSocket.teams, MockSocket.joined)
        defer { (MockSocket.teams, MockSocket.joined) = seeded }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Storefront lead > Checkout lead > Payment retries and Tax rules.
        let shop = try XCTUnwrap(model.state.tree().sections.first { $0.title == "shop" })
        let store = try XCTUnwrap(shop.rows.first { $0.id == "t-store" })
        XCTAssertEqual(store.team.map(\.id), ["t-checkout", "t-banner"])
        XCTAssertEqual(Set(store.team[0].team.map(\.id)), ["t-payments", "t-tax"])
        XCTAssertEqual(store.lines(folded: FoldedTeams(), searching: false).map(\.depth), [0, 1, 2, 2, 1])
        XCTAssertEqual(store.lines(folded: FoldedTeams("t-checkout"), searching: false).map(\.id), ["t-store", "t-store/t-checkout", "t-store/t-banner"])
        // A sub-manager released leaves its team and keeps its own.
        let left = await model.release(["t-checkout"])
        XCTAssertTrue(left)
        let moved = await wait {
            model.state.topics["t-checkout"]?.managers == [] && model.state.topics["t-checkout"]?.manager == true
        }
        XCTAssertTrue(moved)
        XCTAssertEqual(model.state.topics["t-tax"]?.managers, ["t-checkout"])
        // And joins again: a manager may be another's member.
        let joined = await model.assign(["t-checkout"], to: "t-store")
        XCTAssertTrue(joined)
        let back = await wait { model.state.topics["t-checkout"]?.managers == ["t-store"] }
        XCTAssertTrue(back)
    }

    /// The release checklist is in Release lead's team and the long-named
    /// manager's: it shows beneath each, oldest first. Adding a manager keeps
    /// the others; releasing from one keeps the rest; Managers… sets the
    /// exact set; a cycle is refused, changing nothing.
    func testMarkAsReadMarksAProjectOrATeamWholeAndSaysHowMany() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // A manager covers its team wherever it runs, a member under two managers once.
        let team = model.state.readCovers(chats: ["t-lead"])
        XCTAssertEqual(team.first, "t-lead")
        XCTAssertTrue(team.contains("t-checklist"))
        XCTAssertEqual(team.count, Set(team).count)
        // A project covers what entering it shows, the teams of its managers included.
        let covered = model.state.readCovers(projects: ["vendetta"])
        XCTAssertTrue(covered.contains("t-running") && covered.contains("t-checklist"))
        XCTAssertFalse(covered.contains("t-master"))
        let unread = covered.filter { model.state.unreadUpto($0) != nil }.count
        XCTAssertGreaterThan(unread, 0, "the mock has unread chats here")
        XCTAssertTrue(model.hasUnread(projects: ["vendetta"]))
        XCTAssertEqual(model.markRead(projects: ["vendetta"]), unread)
        XCTAssertEqual(model.toast?.text, unread == 1 ? "Marked 1 chat as read" : "Marked \(unread) chats as read")
        XCTAssertTrue(covered.allSatisfy { model.state.unreadUpto($0) == nil })
        XCTAssertFalse(model.hasUnread(projects: ["vendetta"]))
        XCTAssertEqual(model.markRead(projects: ["vendetta"]), 0)
        XCTAssertEqual(model.toast?.text, "Nothing unread")
    }

    /// Mark all as read marks every unread chat, teams included, in one
    /// `read`, and says how many.
    func testMarkAllAsReadMarksEveryUnreadChatInOneRequest() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let all = model.state.readAll()
        XCTAssertEqual(Set(all), Set(model.state.topics.keys), "every chat, each once")
        XCTAssertEqual(all.count, Set(all).count)
        let unread = all.filter { model.state.unreadUpto($0) != nil }
        XCTAssertGreaterThan(unread.count, 1, "the mock has several unread chats")
        XCTAssertEqual(model.unreadChats, unread.count)
        MockSocket.reads = []
        XCTAssertEqual(model.markAllRead(), unread.count)
        XCTAssertEqual(model.toast?.text, "Marked \(unread.count) chats as read")
        XCTAssertEqual(model.unreadChats, 0)
        XCTAssertTrue(model.state.topics.keys.allSatisfy { model.state.unreadUpto($0) == nil })
        let sent = await wait { !MockSocket.reads.isEmpty }
        XCTAssertTrue(sent)
        XCTAssertEqual(MockSocket.reads.count, 1, "one request")
        XCTAssertEqual(MockSocket.reads[0]["reads"].array?.compactMap { $0["topic"].string }, unread)
        XCTAssertEqual(model.markAllRead(), 0)
        XCTAssertEqual(model.toast?.text, "Nothing unread")
        XCTAssertEqual(MockSocket.reads.count, 1)
    }

    func testDeleteAsksTheServerDirectlyAndShowsItsRefusals() async throws {
        let seeded = (MockSocket.teams, MockSocket.kept, MockSocket.deleted, MockSocket.deletedTopics)
        defer { (MockSocket.teams, MockSocket.kept, MockSocket.deleted, MockSocket.deletedTopics) = seeded }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshHistory()
        // An idle agent's chat goes, with nothing sent into it.
        let audit = AgentDeletion.chat("t-audit", title: "Audit")
        let deleted = await model.delete([audit])
        XCTAssertTrue(deleted)
        XCTAssertEqual(model.toast?.text, "Deleted Audit")
        let gone = await wait { model.state.topics["t-audit"] == nil }
        XCTAssertTrue(gone)
        XCTAssertFalse(model.feed("t-audit").messages.contains { $0.text == "/delete" })
        // The Master, a kept chat, and a manager with members are refused where Delete was chosen.
        for (topic, reason) in [
            ("t-master", "The Master is never deleted; stop it instead. Nothing was deleted."),
            ("t-lead", "It manages a team that still has members; delete or release them first. Nothing was deleted."),
        ] {
            let refused = await model.delete([.chat(topic, title: topic)])
            XCTAssertFalse(refused)
            XCTAssertEqual(model.toast?.text, reason)
            XCTAssertEqual(model.toast?.isError, true)
            XCTAssertNotNil(model.state.topics[topic])
        }
        await model.setKept(topic: "t-coach", true)
        let refusedKept = await model.delete([.chat("t-coach", title: "Coach")])
        XCTAssertFalse(refusedKept)
        XCTAssertEqual(model.toast?.text, "It is kept; stop keeping it first. Nothing was deleted.")
        // Several at once: those that may go go, and the toast says what did not.
        let several = await model.delete([.chat("t-tax", title: "Tax rules"), .chat("t-notes", title: "Release notes")])
        XCTAssertFalse(several)
        XCTAssertEqual(
            model.toast?.text,
            "Deleted 1 of 2; It is working, asking, or waiting on an approval; wait for it, or interrupt it first. Nothing was deleted.")
        let taxGone = await wait { model.state.topics["t-tax"] == nil }
        XCTAssertTrue(taxGone)
        XCTAssertNotNil(model.state.topics["t-notes"])
        // A history entry without a chat goes by its conversation.
        let tesla = try XCTUnwrap(model.history.first { $0.id == "h-4" })
        let entry = await model.delete([AgentDeletion(entry: tesla)])
        XCTAssertTrue(entry)
        XCTAssertFalse(model.history.contains { $0.id == "h-4" })
    }

    func testAMemberOfSeveralManagersShowsBeneathEachAndTheyChange() async throws {
        let seeded = (MockSocket.teams, MockSocket.joined)
        defer { (MockSocket.teams, MockSocket.joined) = seeded }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.state.topics["t-checklist"]?.managers, ["t-lead", "t-boss"])
        let mux = try XCTUnwrap(model.state.tree().sections.first { $0.title == "vendetta" })
        let lines = mux.rows.flatMap { $0.lines(folded: FoldedTeams(), searching: false) }
        let checklist = lines.filter { $0.topic.id == "t-checklist" }
        XCTAssertEqual(Set(checklist.map(\.parent)), ["t-lead", "t-boss"])
        XCTAssertEqual(Set(lines.map(\.id)).count, lines.count)
        XCTAssertEqual(mux.topics.filter { $0.id == "t-checklist" }.count, 1, "counted once")
        for line in checklist {
            guard case .member(let names, also: true) = TeamTag.of(line.topic, in: model.listing.topics, under: line.parent) else {
                return XCTFail("beneath one manager, the tag names the other")
            }
            XCTAssertEqual(names, [model.state.displayName(line.parent == "t-lead" ? "t-boss" : "t-lead")])
        }
        // Adding a manager keeps the others.
        let added = await model.assign(["t-checklist"], to: "t-question")
        XCTAssertTrue(added)
        let three = await wait { model.state.topics["t-checklist"]?.managers == ["t-lead", "t-boss", "t-question"] }
        XCTAssertTrue(three)
        // Releasing from one manager keeps the rest.
        let left = await model.release(["t-checklist"], from: "t-boss")
        XCTAssertTrue(left)
        XCTAssertEqual(model.toast?.text, "Removed from \(model.state.displayName("t-boss"))'s team")
        let two = await wait { model.state.topics["t-checklist"]?.managers == ["t-lead", "t-question"] }
        XCTAssertTrue(two)
        // A cycle is refused, changing nothing: Release lead cannot be managed by its member.
        let refused = await model.setManagers(topic: "t-lead", ["t-checklist"])
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertEqual(model.state.topics["t-lead"]?.managers, [])
        // Managers… sets exactly the set chosen.
        let set = await model.setManagers(topic: "t-checklist", ["t-question", "t-boss"])
        XCTAssertTrue(set)
        let exact = await wait { model.state.topics["t-checklist"]?.managers == ["t-question", "t-boss"] }
        XCTAssertTrue(exact)
        // None: out of every team.
        let none = await model.setManagers(topic: "t-checklist", [])
        XCTAssertTrue(none)
        let free = await wait { model.state.topics["t-checklist"]?.managers == [] }
        XCTAssertTrue(free)
    }

    /// Project files arrive on connecting and follow each decision: a trust of a
    /// file edited since it was shown is refused and the files read again; then
    /// trusting, approving, and starting each change what the app shows.
    func testProjectFilesTrustApproveAndStart() async throws {
        let seeded = MockSocket.projectFiles
        defer { MockSocket.projectFiles = seeded }
        let model = model()
        model.start()
        let listed = await wait { model.projectFiles.files.count == 4 }
        XCTAssertTrue(listed)
        XCTAssertEqual(model.state.topics["t-store"]?.declared?.id, "lead")
        // Shop's lead heads its declared team: a paused, a failed, and an approval-waiting agent with no chat.
        let section = model.projectFiles.placing(
            model.listing.tree(project: "shop").sections.first { $0.title == "shop" }, project: "shop")
        let store = try XCTUnwrap(section?.rows.first { $0.id == "t-store" })
        XCTAssertEqual(store.team.filter(\.topic.isPlaceholder).map(\.topic.title), ["Search index", "Image resizer", "Review moderation"])
        // The blog's file is edited after the app read it.
        let shown = try XCTUnwrap(model.projectFiles.files(in: "blog").first)
        if case .object(var blog) = MockSocket.projectFiles[1] {
            blog["hash"] = "blog-2"
            MockSocket.projectFiles[1] = .object(blog)
        }
        await model.trust(shown)
        XCTAssertEqual(model.toast?.text, Kit.constants.changedMessage)
        XCTAssertEqual(model.projectFiles.files(in: "blog").first?.hash, "blog-2", "read again")
        XCTAssertEqual(model.projectFiles.files(in: "blog").first?.state, .untrusted)
        await model.trust(try XCTUnwrap(model.projectFiles.files(in: "blog").first))
        XCTAssertEqual(model.projectFiles.files(in: "blog").first?.state, .trusted)
        let shop = try XCTUnwrap(model.projectFiles.files(in: "shop").first)
        XCTAssertEqual(shop.runLine(shop.pending[0]), "claude · sonnet · low · in Storefront lead's team")
        await model.approve(try XCTUnwrap(shop.pending.first { $0.id == "reviews" }), in: shop)
        // An untrusted file that doesn't check offers no Trust, and the worker refuses one.
        let broken = try XCTUnwrap(model.projectFiles.files(in: "notes").first)
        XCTAssertFalse(broken.canTrust)
        await model.trust(broken)
        XCTAssertEqual(model.toast?.text.hasPrefix("/home/me/notes's vendetta.toml doesn't check"), true)
        // An invalid file's folder is trusted: Untrust, never Trust.
        let invalid = try XCTUnwrap(model.projectFiles.files(in: "xdealer").first)
        XCTAssertTrue(invalid.canUntrust)
        XCTAssertFalse(invalid.canTrust)
        await model.startDeclared(folder: shop.folder, id: "images")
        let after = try XCTUnwrap(model.projectFiles.files(in: "shop").first)
        XCTAssertEqual(after.pending.map(\.id), ["weekly-digest"])
        XCTAssertEqual(after.agents.map(\.state), [.running, .paused, .starting, .starting])
        // A file's schedule is read-only: the worker refuses deleting it.
        model.refreshSchedules()
        let loaded = await wait { model.schedules?.schedules.contains { $0.readOnly } == true }
        XCTAssertTrue(loaded)
        XCTAssertEqual(model.schedules?.schedules.filter(\.readOnly).map(\.file?.id), ["nightly-review", "restock"])
    }

    /// A reconnect that resumes gets a `welcome` and the missed events, no
    /// snapshot; project files, pushed only as they change, are read again.
    func testAResumedConnectionReadsProjectFilesAgain() async throws {
        let seeded = MockSocket.projectFiles
        let welcomes = MockSocket.welcomes
        defer {
            MockSocket.projectFiles = seeded
            MockSocket.resumes = false
        }
        let paths = FakePaths()
        let model = model(paths: paths)
        model.start()
        let listed = await wait { model.isOnline && model.projectFiles.files.count == 4 }
        XCTAssertTrue(listed)
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["en0"]))
        // Changed while away, with no event the app hears.
        MockSocket.projectFiles = Array(seeded.prefix(2))
        MockSocket.resumes = true
        let first = try XCTUnwrap(MockSocket.live)
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["pdp_ip0"]))
        let reread = await wait { MockSocket.live !== first && model.isOnline && model.projectFiles.files.count == 2 }
        XCTAssertTrue(reread, "read again on a connection that came online with a welcome")
        XCTAssertEqual(MockSocket.welcomes, welcomes + 1, "resumed, not resynced")
    }

    func testANewManagersTeamModelAndEffortGoWithItsCreateOnlyWhenChosen() async throws {
        let seeded = (MockSocket.teams, MockSocket.teamChoices)
        defer {
            (MockSocket.teams, MockSocket.teamChoices) = seeded
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.lastCreate = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjects()
        let project = ProjectSession(name: "shop", cwd: "/home/me/projects/shop")
        // The default provider's team: only the part chosen goes.
        let started = await model.startAgent(in: project, provider: nil, manager: true, team: LaunchPick(effort: "max"))
        XCTAssertTrue(started)
        XCTAssertEqual(MockSocket.lastCreate?["team"], ["claude": ["effort": "max"]])
        let manager = try XCTUnwrap(MockSocket.created.last?.id)
        let saved = await model.teamChoices(topic: manager)
        XCTAssertEqual(try saved.get()["claude"], LaunchPick(effort: "max"), "the new manager keeps its team's choice")
        // Both default: no team at all.
        _ = await model.startAgent(in: project, provider: "codex", manager: true)
        XCTAssertEqual(MockSocket.lastCreate?["manager"], true)
        XCTAssertEqual(MockSocket.lastCreate?["team"], .null)
        // The provider chosen names the team's choice.
        _ = await model.startAgent(in: project, provider: "codex", manager: true, team: LaunchPick(model: "gpt-5.5", effort: "high"))
        XCTAssertEqual(MockSocket.lastCreate?["team"], ["codex": ["model": "gpt-5.5", "effort": "high"]])
        // An agent has no team.
        _ = await model.startAgent(in: project, provider: nil, team: LaunchPick(effort: "max"))
        XCTAssertEqual(MockSocket.lastCreate?["manager"], .null)
        XCTAssertEqual(MockSocket.lastCreate?["team"], .null)
    }

    func testAManagersTeamChoicesChangeOneProviderAtATimeAndARefusalChangesNothing() async throws {
        let seeded = MockSocket.teamChoices
        defer { MockSocket.teamChoices = seeded }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshLaunchOptions()
        // Release lead runs Claude agents on opus; the rest are the config's.
        let loaded = try await model.teamChoices(topic: "t-lead").get()
        XCTAssertEqual(loaded, TeamChoices(["claude": LaunchPick(model: "opus")]))
        // A change sends the whole pair and brings back every choice.
        let (changed, _) = await model.setTeamChoice(topic: "t-lead", provider: "claude", LaunchPick(model: "opus", effort: "max"))
        XCTAssertEqual(changed?["claude"], LaunchPick(model: "opus", effort: "max"))
        XCTAssertEqual(model.toast?.isError, false)
        XCTAssertEqual(model.toast?.text, "Release lead's Claude agents run on opus, max effort")
        let codex = await model.setTeamChoice(topic: "t-lead", provider: "codex", LaunchPick(effort: "high"))
        XCTAssertEqual(codex.0, TeamChoices(["claude": LaunchPick(model: "opus", effort: "max"), "codex": LaunchPick(effort: "high")]))
        XCTAssertEqual(model.toast?.text, "Release lead's Codex agents run on its default model, high effort")
        // Refused: the message shows, and nothing changed.
        let refused = await model.setTeamChoice(topic: "t-lead", provider: "claude", LaunchPick(model: "unknown-model"))
        XCTAssertNil(refused.0)
        XCTAssertFalse(refused.uncertain)
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertEqual(model.toast?.text, "claude has no model unknown-model")
        let after = try await model.teamChoices(topic: "t-lead").get()
        XCTAssertEqual(after["claude"], LaunchPick(model: "opus", effort: "max"))
        // Back to default leaves the provider to the config.
        let cleared = await model.setTeamChoice(topic: "t-lead", provider: "claude", LaunchPick())
        XCTAssertEqual(cleared.0, TeamChoices(["codex": LaunchPick(effort: "high")]))
        XCTAssertEqual(model.toast?.text, "Release lead's Claude agents run on sonnet (default), high effort (default)")
        // Only a manager has a team.
        let none = await model.teamChoices(topic: "t-question")
        guard case .failure(let failure) = none else { return XCTFail("a chat that manages no team has no choices") }
        XCTAssertEqual(failure.message, "That agent manages no team")
    }

    /// Match Project Colors: a chat takes its team's colour, else its
    /// project's; a project's screens the project's; other screens none.
    func testTheAccentFollowsTheChatsTeamOrProject() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshColors()
        let mux = try XCTUnwrap(model.projectColor("vendetta"))
        let lead = try XCTUnwrap(model.listing.topics["t-lead"])
        let team = try XCTUnwrap(model.managerColor(lead))
        XCTAssertNotEqual(team, mux)
        XCTAssertEqual(model.accentContext(.topic("t-running")), team, "a member: its manager's colour")
        XCTAssertEqual(model.accentContext(.topic("t-lead")), team, "the manager: its own")
        XCTAssertEqual(model.accentContext(.topic("t-question")), mux, "in no team: its project's")
        XCTAssertEqual(model.accentContext(.project("vendetta")), mux)
        XCTAssertEqual(model.accentContext(.projectTasks("vendetta")), mux)
        XCTAssertNil(model.accentContext(.topic(nil)))
        XCTAssertNil(model.accentContext(.settings))
        XCTAssertNil(model.accentContext(nil))
    }

    func testMatchProjectColorsOffKeepsTheChosenAccent() {
        let store = AccentStore.shared
        let saved = UserDefaults.standard.object(forKey: AccentStore.matchKey)
        defer {
            UserDefaults.standard.set(saved, forKey: AccentStore.matchKey)
            store.matchProjects = saved as? Bool ?? true
            store.context = nil
        }
        store.matchProjects = true
        store.context = 6
        XCTAssertNotNil(store.contextColor)
        store.matchProjects = false
        XCTAssertNil(store.contextColor, "off: the chosen accent, as before")
        XCTAssertEqual(UserDefaults.standard.object(forKey: AccentStore.matchKey) as? Bool, false)
    }

    func testAProjectTakesTheColorChosenForIt() async throws {
        defer { MockSocket.projectColors = [:] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshColors()
        let shop = try XCTUnwrap(model.projectColor("shop"))
        let other: UInt32 = shop == 7 ? 8 : 7
        let changed = await model.setProjectColor("shop", color: other)
        XCTAssertTrue(changed)
        XCTAssertEqual(model.colors?.color("shop"), other, "the colours read again say so")
        // Any project, one with no live agent too, and only one of the 12.
        _ = await model.setProjectColor("gone", color: 3)
        XCTAssertEqual(MockSocket.projectColors["gone"], 3)
        XCTAssertEqual(model.projectColor("gone"), 3)
        let refused = await model.setProjectColor("shop", color: 12)
        XCTAssertFalse(refused)
        XCTAssertNotNil(model.toast)
    }

    func testHistoryPersistsAcrossLaunches() async throws {
        let first = model()
        first.start()
        _ = await wait { first.isOnline && first.synced }
        first.flush()
        let second = model()
        XCTAssertEqual(second.state.messages["t-running"]?.count, first.state.messages["t-running"]?.count)
    }
}

extension PageReply {
    var isReply: Bool {
        if case .reply = self { return true }
        return false
    }
}

/// The project a new chat starts in: the one it was opened from, else
/// Chats; opened from one it cannot start in, none.
final class NewChatProjectTests: XCTestCase {
    let list = ProjectSession.launchable(
        [
            ProjectSession(name: "vendetta", cwd: "/p/vendetta"),
            ProjectSession(name: "shkolo-calendar", cwd: "/p/shkolo-calendar"),
        ], sandboxes: [])

    func testItStartsInTheProjectItWasOpenedFromElseInChats() {
        XCTAssertEqual(NewChatScreen.defaultProject(list, opened: "shkolo-calendar")?.name, "shkolo-calendar")
        XCTAssertEqual(NewChatScreen.defaultProject(list, opened: nil), .chats)
        XCTAssertEqual(NewChatScreen.defaultProject(list, opened: Kit.constants.chats), .chats)
    }

    func testOpenedFromAProjectItCannotStartInItPicksNone() {
        XCTAssertNil(NewChatScreen.defaultProject(list, opened: "aquarium"))
    }
}

/// The mock's coordinator and its worker desk (MockFleet): what the app shows of each chat's
/// worker, and what an endpoint switch keeps, as QA found them on a real fleet.
extension AppModelTests {
    func fleetModel() async -> AppModel {
        setenv("VENDETTA_TEST_FALLBACK_MS", "1000", 1)
        setenv("VENDETTA_TEST_RETRY_MS", "2000", 1)
        MockFleet.on = true
        addTeardownBlock { @MainActor in
            MockFleet.on = false
            MockFleet.setDown(false)
            MockFleet.lateKeys = false
            MockFleet.keysHeld = false
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced && model.state.topics["t-running"]?.worker?.name == "vm" }
        return model
    }

    /// The coordinator pushes with its own ids, which a worker's chats don't share: the push's
    /// `fleet_key` finds its chat, tapped or shown in the app.
    func testAPushFromAnotherEndpointOpensItsChatByItsFleetKey() async throws {
        let model = await fleetModel()
        let coach = try XCTUnwrap(model.state.topics["t-coach"]?.fleetKey)
        model.openPush(["topic": "t-other-endpoint-7", "fleet_key": coach, "message": "1"])
        XCTAssertEqual(model.path, [.topic("t-coach")])
        model.path = []
        XCTAssertEqual(
            model.presentPush(topic: "t-other-endpoint-7", fleetKey: coach, title: "Coach", body: "Rest is over", alert: false), [])
        XCTAssertEqual(model.pushNotice?.topic, "t-coach")
        XCTAssertEqual(model.pushNotice?.chat, model.state.topics["t-coach"]?.title)
        // Its id here naming another chat does not open that one.
        model.openPush(["topic": "t-lead", "fleet_key": coach, "message": "1"])
        XCTAssertEqual(model.path, [.topic("t-coach")])
    }

    /// Direct to desk, whose app names no other worker's chat, vm's chat is still vm's: out of
    /// reach, and a send there is refused where the owner sees it, never shown as sent.
    func testDirectToDeskAVmChatIsOutOfReachAndASendThereIsRefused() async throws {
        let model = await fleetModel()
        MockFleet.setDown(true)
        let direct = await wait { model.direct?.name == "desk" && model.isOnline && model.state.topics["t-running"]?.worker == nil }
        XCTAssertTrue(direct, "direct to desk, which names no worker for vm's chat")
        let topic = try XCTUnwrap(model.state.topics["t-running"])
        XCTAssertEqual(model.unreachableWorker(topic)?.name, "vm")
        XCTAssertEqual(model.worker(of: topic)?.name, "vm")
        // desk's own chats are its own: none out of reach.
        XCTAssertNil(model.unreachableWorker(model.state.topics["t-thinking"]))
        let before = model.state.messages["t-running"]?.count ?? 0
        model.send(text: "Lost on the way", topic: "t-running")
        XCTAssertFalse(model.state.messages["t-running"]?.contains { $0.text == "Lost on the way" } == true)
        XCTAssertEqual(model.state.messages["t-running"]?.count ?? 0, before)
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertEqual(model.toast?.text, workerUnreachableNote(name: "vm", direct: true))
    }

    /// Back on a coordinator that names no chat's `fleet_key` until its worker lists them again,
    /// the open chat and its draft stay, and stay once it names them.
    func testBackOnTheCoordinatorTheOpenChatAndItsDraftStayUntilItNamesThem() async throws {
        let model = await fleetModel()
        MockFleet.lateKeys = true
        model.path = [.topic("t-thinking")]
        model.setDraft("Kept across the switch", for: "t-thinking")
        MockFleet.setDown(true)
        let direct = await wait { model.direct != nil && model.isOnline && model.state.topics["t-running"]?.worker == nil }
        XCTAssertTrue(direct)
        XCTAssertEqual(model.path, [.topic("t-thinking")])
        MockFleet.setDown(false)
        let back = await wait {
            model.direct == nil && model.isOnline && model.state.topics["t-running"]?.worker?.name == "vm"
                && model.state.topics["t-thinking"]?.fleetKey == nil
        }
        XCTAssertTrue(back, "on the coordinator, its chats named by no fleet_key yet")
        XCTAssertEqual(model.path, [.topic("t-thinking")], "the open chat stays open")
        XCTAssertEqual(model.draft("t-thinking"), "Kept across the switch")
        MockFleet.releaseKeys()
        let named = await wait { model.state.topics.values.allSatisfy { $0.fleetKey != nil } }
        XCTAssertTrue(named)
        XCTAssertEqual(model.path, [.topic("t-thinking")])
        XCTAssertEqual(model.draft("t-thinking"), "Kept across the switch")
    }

    /// Simple mode's project header names the workers its chats run on, as the full one does:
    /// a project on one worker marks none of its rows, so the header is where it shows.
    func testSimpleProjectHeadersNameTheirWorkers() async throws {
        let model = await fleetModel()
        let section = try XCTUnwrap(model.state.tree().sections.first { model.workerNames($0.topics) == ["vm"] })
        // The same header with no chats names no worker: the mark is what it adds.
        var bare = section
        bare.rows = []
        let mark = Self.drawn(WorkerMark(names: ["vm"]).environment(model)).width
        XCTAssertGreaterThan(mark, 10)
        let named = Self.drawn(SimpleProjectHeader(section: section).environment(model)).width
        let unnamed = Self.drawn(SimpleProjectHeader(section: bare).environment(model)).width
        XCTAssertEqual(named - unnamed, mark + 6, accuracy: 1, "the header draws the worker mark")
    }

    /// The size a view draws at, as it would take it with all the room it wants.
    /// (Real iOS builds no accessibility tree for a test's hosting view, so tests
    /// read what drew from sizes, never identifiers.)
    static func drawn(_ view: some View) -> CGSize {
        let host = UIHostingController(rootView: view.fixedSize())
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        window.rootViewController = host
        window.makeKeyAndVisible()
        host.view.layoutIfNeeded()
        return host.sizeThatFits(in: CGSize(width: 2000, height: 2000))
    }

    /// A chat's working subagents are its feed's own, apart from the chat and
    /// the lists, and the strip above its composer shows them, idle or not.
    func testAChatsSubagentsShowAboveItsComposer() async throws {
        let model = model()
        model.start()
        let online = await wait { model.isOnline && model.synced }
        XCTAssertTrue(online)
        let feed = model.feed("t-thinking")
        XCTAssertEqual(feed.subagents.map(\.id), ["a-totals", "a-tax", "a-review"])
        XCTAssertEqual(feed.subagents.first?.currentTool, ToolCall(name: "Read", detail: "src/cart/totals.ts"))
        XCTAssertEqual(feed.subagents.first?.model, "claude-sonnet-5-5")
        XCTAssertEqual(feed.subagents[1].status, .waiting)
        XCTAssertEqual(feed.subagents.last?.currentTool?.done, true)
        XCTAssertNotNil(feed.subagents.first?.started)
        // Kept apart, so their changes redraw only the strip.
        XCTAssertEqual(feed.topic?.subagents, [])
        XCTAssertEqual(model.listing.topics["t-thinking"]?.subagents, [])
        XCTAssertEqual(model.feed("t-running").subagents, [])
        // The strip draws its header and three rows; a chat with none draws nothing. A phone's
        // hosting view adds the window's safe area to both (54 points above).
        let none = Self.drawn(SubagentsBar(feed: model.feed("t-running")).environment(model)).height
        XCTAssertGreaterThan(Self.drawn(SubagentsBar(feed: feed).environment(model)).height, none + 100)
    }
}

/// What the isim scenarios once drove on screen, read from the model the screens draw from.
extension AppModelTests {
    /// Through the coordinator each project header names its chats' workers and each row its
    /// own (#381); it goes down and the app moves to desk, saying so, where vm's chats are out of
    /// reach with no terminal or stop; back up, the app moves back and they take input again.
    func testTheFleetFallsBackToDeskAndBackMarkingVmsChats() async throws {
        let model = await fleetModel()
        XCTAssertNil(model.direct, "on the coordinator: no banner")
        let sections = model.state.tree().sections
        let names = Set(sections.flatMap { model.workerNames($0.topics) })
        XCTAssertEqual(names, ["desk", "vm"])
        XCTAssertTrue(sections.contains { model.workerNames($0.topics) == ["desk", "vm"] }, "a project on both names both")
        let running = try XCTUnwrap(model.state.topics["t-running"])
        let thinking = try XCTUnwrap(model.state.topics["t-thinking"])
        XCTAssertEqual(model.place(of: running)?.short, "vm")
        XCTAssertEqual(model.place(of: thinking)?.short, "desk")
        XCTAssertNil(model.unreachableWorker(running))
        let menu = { (topic: Topic) in
            ChatAction.menu(for: topic, interrupt: false, pinned: false, unreachable: model.unreachableWorker(topic) != nil).joined()
        }
        XCTAssertTrue(menu(running).contains(.stop))
        MockFleet.setDown(true)
        let direct = await wait { model.direct?.name == "desk" && model.isOnline && model.unreachableWorker(model.state.topics["t-running"]) != nil }
        XCTAssertTrue(direct, "direct to desk")
        XCTAssertTrue(model.unreachableDirect)
        let away = try XCTUnwrap(model.state.topics["t-running"])
        XCTAssertEqual(model.unreachableWorker(away)?.name, "vm")
        XCTAssertTrue(workerUnreachableNote(name: "vm", direct: true).hasPrefix("vm can't be reached while the coordinator is down."))
        XCTAssertEqual(model.place(of: try XCTUnwrap(model.state.topics["t-thinking"]))?.short, "desk")
        XCTAssertFalse(menu(away).contains(.terminal))
        XCTAssertFalse(menu(away).contains(.stop))
        XCTAssertFalse(menu(away).contains(.restart))
        MockFleet.setDown(false)
        let back = await wait { model.direct == nil && model.isOnline && model.unreachableWorker(model.state.topics["t-running"]) == nil }
        XCTAssertTrue(back, "back on the coordinator")
        // Desk's own snapshot named no fleet, so its workers went; the coordinator's names them again.
        let marked = await wait { Set(model.state.tree().sections.flatMap { model.workerNames($0.topics) }) == ["desk", "vm"] }
        XCTAssertTrue(marked, "both workers marked again")
    }

    /// Paired with worker desk (`self_worker`), the app never moves to another worker, even
    /// while desk is down, and vm's chats stay listed but read-only: no send, no answer.
    func testAWorkersPairingNeverFallsBackAndReadsOtherWorkersChatsReadOnly() async throws {
        MockFleet.pairedWorker = true
        addTeardownBlock { @MainActor in
            MockFleet.pairedWorker = false
            UserDefaults.standard.removeObject(forKey: AppModel.endpointsKey)
            UserDefaults.standard.removeObject(forKey: AppModel.workersKey)
        }
        let model = await fleetModel()
        let paired = await wait { model.pairedWorker == "00112233aabbccdd" }
        XCTAssertTrue(paired)
        let running = try XCTUnwrap(model.state.topics["t-running"])
        XCTAssertEqual(model.unreachableWorker(running)?.name, "vm")
        XCTAssertNil(model.unreachableWorker(model.state.topics["t-thinking"]), "desk's own chats take input")
        XCTAssertEqual(model.unreachableNote("vm"), "vm can't be reached from here, so this chat is read-only.")
        XCTAssertEqual(model.iconWorker(of: running)?.name, "vm")
        XCTAssertEqual(model.workerIcon("8899aabbccddeeff"), "apple")
        XCTAssertEqual(model.workerIcon("00112233aabbccdd"), "linux")

        let before = model.state.messages["t-running"]?.count ?? 0
        model.send(text: "Not from here", topic: "t-running")
        XCTAssertEqual(model.state.messages["t-running"]?.count ?? 0, before)
        XCTAssertEqual(model.toast?.text, "vm can't be reached from here, so this chat is read-only.")
        model.toast = nil
        let message = Message(id: "m-ask", topic: "t-running", from: .agent, ts: 1, kind: .text, text: "Which?")
        model.press(Choice(text: "Yes", data: "y"), on: message)
        XCTAssertEqual(model.toast?.isError, true, "an answer in a read-only chat is refused here")
        model.toast = nil
        let cleared = await model.queue("clear", topic: "t-running")
        XCTAssertFalse(cleared, "its queue is shown, never changed")
        XCTAssertEqual(model.toast?.text, "vm can't be reached from here, so this chat is read-only.")

        // Desk goes down: the app waits for it, never moving to another worker.
        MockFleet.setDown(true)
        let offline = await wait { !model.isOnline }
        XCTAssertTrue(offline)
        try await Task.sleep(nanoseconds: 2_500_000_000)
        XCTAssertNil(model.direct)
        MockFleet.setDown(false)
        let back = await wait { model.isOnline && model.direct == nil }
        XCTAssertTrue(back)
        XCTAssertEqual(model.pairedWorker, "00112233aabbccdd")
    }

    /// Each worker's icon is its OS's until the admin picks one; `workers set_icon` sets it,
    /// a `workers` event shows it, and a refusal says why plainly.
    func testAWorkersIconFollowsTheListAndTheAdminSetsIt() async throws {
        addTeardownBlock { @MainActor in
            MockFleet.icons = [:]
            MockFleet.iconRefusal = nil
            UserDefaults.standard.removeObject(forKey: AppModel.workersKey)
        }
        let model = await fleetModel()
        let listed = await wait { model.workers.count == 2 }
        XCTAssertTrue(listed)
        XCTAssertEqual(model.workerIcon("00112233aabbccdd"), "linux")
        XCTAssertEqual(model.workerIcon("8899aabbccddeeff"), "apple")
        XCTAssertEqual(model.workerIcon("unknown"), "linux")

        let crab = await model.setWorkerIcon("00112233aabbccdd", icon: "🦀")
        XCTAssertNil(crab)
        let shown = await wait { model.workerIcon("00112233aabbccdd") == "🦀" }
        XCTAssertTrue(shown)
        let cloud = await model.setWorkerIcon("8899aabbccddeeff", icon: "cloud")
        XCTAssertNil(cloud)
        let clouded = await wait { model.workerIcon("8899aabbccddeeff") == "cloud" }
        XCTAssertTrue(clouded)
        // Back to its OS's.
        let reset = await model.setWorkerIcon("00112233aabbccdd", icon: nil)
        XCTAssertNil(reset)
        let linux = await wait { model.workerIcon("00112233aabbccdd") == "linux" }
        XCTAssertTrue(linux)

        let word = await model.setWorkerIcon("00112233aabbccdd", icon: "rocket")
        XCTAssertEqual(word, "Pick one of the icons or a single emoji.")
        MockFleet.iconRefusal = "coordinator_unreachable"
        let down = await model.setWorkerIcon("00112233aabbccdd", icon: "server")
        XCTAssertEqual(down, "The coordinator can't be reached, so icons can't change until it is back.")
        MockFleet.iconRefusal = "admin_only"
        let notAdmin = await model.setWorkerIcon("00112233aabbccdd", icon: "server")
        XCTAssertEqual(notAdmin, "Only the admin's devices can do this.")
        XCTAssertEqual(model.workerIcon("00112233aabbccdd"), "linux")
    }

    /// Every built-in icon the kit names has an SF Symbol and its words here.
    func testEveryBuiltInWorkerIconHasASymbolAndWords() {
        for icon in VendettaKit.workerIcons() {
            XCTAssertNotNil(WorkerGlyph.symbol(icon), icon)
            XCTAssertNotEqual(WorkerGlyph.title(icon), icon, icon)
        }
    }

    /// Unpairing forgets the fleet: Settings shows no Workers, and none is kept for the next run.
    func testUnpairingForgetsTheWorkers() async throws {
        addTeardownBlock { @MainActor in UserDefaults.standard.removeObject(forKey: AppModel.workersKey) }
        let model = await fleetModel()
        let listed = await wait { model.workers.count == 2 }
        XCTAssertTrue(listed)
        XCTAssertNotNil(UserDefaults.standard.object(forKey: AppModel.workersKey))
        model.unpair()
        XCTAssertTrue(model.workers.isEmpty)
        XCTAssertTrue(model.fleetWorkerNames.isEmpty)
        XCTAssertNil(UserDefaults.standard.object(forKey: AppModel.workersKey))
    }

    /// An empty `workers` list is no fleet, and a worker's pairing whose server names no
    /// `self_worker` any more left its coordinator: either way its workers go.
    func testAnEmptyListOrAWorkerLeavingItsCoordinatorForgetsTheWorkers() async throws {
        MockFleet.pairedWorker = true
        addTeardownBlock { @MainActor in
            MockFleet.pairedWorker = false
            UserDefaults.standard.removeObject(forKey: AppModel.endpointsKey)
            UserDefaults.standard.removeObject(forKey: AppModel.workersKey)
        }
        let model = await fleetModel()
        let listed = await wait { model.pairedWorker != nil && model.workers.count == 2 }
        XCTAssertTrue(listed)
        MockFleet.pushWorkers(.array([]))
        let emptied = await wait { model.workers.isEmpty }
        XCTAssertTrue(emptied, "an empty list is taken as empty")
        XCTAssertNil(UserDefaults.standard.object(forKey: AppModel.workersKey))
        MockFleet.toldWorkers()
        let again = await wait { model.workers.count == 2 }
        XCTAssertTrue(again)

        // Desk leaves its coordinator: back up, it names no `self_worker` and no workers.
        MockFleet.setDown(true)
        let offline = await wait { !model.isOnline }
        XCTAssertTrue(offline)
        MockFleet.pairedWorker = false
        MockFleet.on = false
        MockFleet.setDown(false)
        let left = await wait { model.isOnline && model.pairedWorker == nil }
        XCTAssertTrue(left)
        XCTAssertTrue(model.workers.isEmpty)
        XCTAssertNil(UserDefaults.standard.object(forKey: AppModel.workersKey))
    }

    /// With the coordinator up, a `workers` event that says it no longer hears vm puts vm's
    /// chats out of reach the same way, the note saying vm isn't linked; linked again, back.
    func testAWorkerTheCoordinatorNoLongerHearsIsOutOfReach() async throws {
        let model = await fleetModel()
        addTeardownBlock { @MainActor in MockFleet.vmLinked = true }
        MockFleet.setVmLinked(false)
        let off = await wait { model.unreachableWorker(model.state.topics["t-running"]) != nil }
        XCTAssertTrue(off)
        XCTAssertNil(model.direct)
        XCTAssertFalse(model.unreachableDirect)
        XCTAssertTrue(workerUnreachableNote(name: "vm", direct: false).hasPrefix("vm isn't linked to the coordinator"))
        XCTAssertNil(model.unreachableWorker(model.state.topics["t-thinking"]))
        MockFleet.setVmLinked(true)
        let on = await wait { model.unreachableWorker(model.state.topics["t-running"]) == nil }
        XCTAssertTrue(on)
    }

    /// A coordinator whose snapshot lists no workers, its chats on two: the marks count the
    /// chats' workers, not its list.
    func testACoordinatorListingNoWorkersStillMarksTheChatsWorkers() async throws {
        setenv("MUX_FLEET_UNLISTED", "1", 1)
        addTeardownBlock { unsetenv("MUX_FLEET_UNLISTED") }
        let model = await fleetModel()
        XCTAssertEqual(Set(model.state.tree().sections.flatMap { model.workerNames($0.topics) }), ["desk", "vm"])
        XCTAssertNotNil(model.state.tree().master)
    }

    /// Direct to desk, which names vm's chats' worker by its id: the marks say vm, never the id.
    func testAWorkerNamedByItsIdReadsByTheCoordinatorsName() async throws {
        setenv("MUX_FLEET_ID_NAMES", "1", 1)
        addTeardownBlock { unsetenv("MUX_FLEET_ID_NAMES") }
        let model = await fleetModel()
        MockFleet.setDown(true)
        let direct = await wait { model.direct != nil && model.isOnline && model.state.topics["t-running"]?.worker?.name == "8899aabbccddeeff" }
        XCTAssertTrue(direct)
        let running = try XCTUnwrap(model.state.topics["t-running"])
        XCTAssertEqual(model.unreachableWorker(running)?.name, "vm")
        XCTAssertEqual(model.place(of: running)?.short, "vm")
        XCTAssertFalse(model.state.tree().sections.flatMap { model.workerNames($0.topics) }.contains("8899aabbccddeeff"))
    }

    /// A new chat in Chats through the coordinator picks among the workers that take one: desk
    /// by default, vm, and build on vm; a place it does not know is not offered.
    func testANewChatInChatsPicksAmongTheCoordinatorsWorkers() async throws {
        let model = await fleetModel()
        await model.refreshProjects()
        let chats = try XCTUnwrap(launchable(model).first(where: \.isChats))
        XCTAssertTrue(chats.picksPlace)
        let place = try XCTUnwrap(chats.place(nil))
        XCTAssertEqual(ProjectPlace.chip(place, project: chats.name), "On desk")
        let offered = chats.places.filter { ProjectPlace.starts($0, chats: true) }.map(\.place)
        XCTAssertEqual(offered, ["desk", "vm", "vm/build"])
        XCTAssertEqual(ProjectPlace.chip(try XCTUnwrap(chats.place("vm/build")), project: chats.name), "On build on vm")
    }

    /// Its projects never read, a new chat says why where its place goes, and Try Again reads them.
    func testANewChatWhoseProjectsFailedSaysWhyAndReadsThemAgain() async throws {
        MockSocket.projectsFailing = 1
        MockSocket.projectReads = 0
        addTeardownBlock { @MainActor in MockSocket.projectsFailing = 0 }
        let model = await fleetModel()
        await model.refreshProjects()
        XCTAssertFalse(model.projectsLoaded)
        XCTAssertEqual(model.projectsError, "Vendetta couldn't read the projects.")
        await model.refreshProjects()
        XCTAssertTrue(model.projectsLoaded)
        XCTAssertNil(model.projectsError)
        let chats = try XCTUnwrap(launchable(model).first(where: \.isChats))
        XCTAssertEqual(ProjectPlace.chip(try XCTUnwrap(chats.place(nil)), project: chats.name), "On desk")
    }

    func launchable(_ model: AppModel) -> [ProjectSession] {
        ProjectSession.launchable(model.projects, sandboxes: model.sandboxProjects[""] ?? [], jobs: model.jobs)
    }

    /// A running Claude chat's Switch model lists models by name, never an id, and a pick says
    /// which by its name.
    func testSwitchModelListsClaudesModelsByNameAndAPickSaysItsName() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshLaunchOptions()
        let topic = try XCTUnwrap(model.listing.topics["t-running"])
        let choices = try XCTUnwrap(model.launchOptions?.choices(for: "claude"))
        XCTAssertTrue(AgentChoice.offered(topic, choices))
        let names = choices.models.map(\.name)
        for name in ["Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5", "Fable 5.2 (1M context)"] {
            XCTAssertTrue(names.contains(name), name)
        }
        XCTAssertFalse(names.contains { $0.hasPrefix("claude-") })
        let long = try XCTUnwrap(choices.models.first { $0.name == "Fable 5.2 (1M context)" })
        let taken = await model.setAgentChoice(topic: "t-running", LaunchPick(model: long.id), choices: choices)
        XCTAssertTrue(taken)
        XCTAssertEqual(model.toast?.isError, false)
        XCTAssertTrue(model.toast?.text.contains("Switches to Fable 5.2 (1M context)") == true, model.toast?.text ?? "")
        XCTAssertFalse(model.toast?.text.contains("claude-") == true)
        guard case .success(let info) = await model.agentInfo(topic: "t-running") else { return XCTFail("no info") }
        XCTAssertEqual(info.model?.name, "Fable 5.2 (1M context)")
    }

    /// A press on a question or approval that can no longer be answered is refused: the card
    /// loses its buttons and says why, a message for an exited agent, none for a restarted one.
    func testAPressThatCanNoLongerBeAnsweredSaysWhyOnItsCard() async throws {
        defer {
            MockSocket.unanswerable = nil
            MockSocket.asked = MockSocket.Asked()
            MockSocket.approvalDecisions["deploy"] = nil
        }
        MockSocket.unanswerable = "exited"
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let menu = try XCTUnwrap(menus(model).last)
        let card = try XCTUnwrap(QuestionCard(message: menu))
        model.press(card.options[1].button, on: menu)
        let cleared = await wait { model.state.find("t-question", id: menu.id)?.buttons.isEmpty == true }
        XCTAssertTrue(cleared)
        let closed = try XCTUnwrap(model.state.find("t-question", id: menu.id))
        XCTAssertEqual(
            Approvals.note(closed.question?.answerable), "The agent exited. Send a message to continue its conversation.")
        XCTAssertNil(QuestionCard(message: closed)?.actions.first { $0.text == "Cancel" })
        MockSocket.unanswerable = "restarted"
        let open = try XCTUnwrap(model.state.messages["t-approval"]?.last { $0.approval != nil })
        let allow = try XCTUnwrap(open.buttons.flatMap { $0 }.first { $0.text == "Allow once" })
        model.press(allow, on: open)
        let refused = await wait { model.state.find("t-approval", id: open.id)?.buttons.isEmpty == true }
        XCTAssertTrue(refused)
        let now = try XCTUnwrap(model.state.find("t-approval", id: open.id))
        XCTAssertEqual(Approvals.note(now.approval?.answerable), "No longer answerable: the agent restarted.")
    }

    /// The composer's buttons: a running turn with text typed shows Queue beside Send, and
    /// queued, Stop again; Simple mode never queues; attachments go by Send alone.
    func testTheComposerQueuesWhileATurnRunsButNotInSimpleMode() async throws {
        let typed = ComposerButtons(
            recording: false, running: true, drafted: true, canSend: true, attached: false, simple: false, note: false,
            queues: false, transcription: true)
        XCTAssertEqual(typed, [.queue, .send])
        let queued = ComposerButtons(
            recording: false, running: true, drafted: false, canSend: false, attached: false, simple: false, note: false,
            queues: false, transcription: true)
        XCTAssertEqual(queued, [.stop, .voice])
        XCTAssertEqual(ComposerButtons(
            recording: false, running: true, drafted: true, canSend: true, attached: false, simple: true, note: false,
            queues: false, transcription: true), [.send])
        XCTAssertEqual(ComposerButtons(
            recording: false, running: true, drafted: true, canSend: true, attached: true, simple: false, note: false,
            queues: false, transcription: true), [.send])
        XCTAssertEqual(ComposerButtons(
            recording: false, running: false, drafted: false, canSend: false, attached: false, simple: false, note: false,
            queues: false, transcription: false), [.send], "no transcription: Send stands in for the voice button")
        XCTAssertEqual(ComposerButtons(
            recording: true, running: true, drafted: false, canSend: false, attached: false, simple: false, note: false,
            queues: false, transcription: true), [.voice])
        // Queued, the text goes after the two the mock starts with.
        let saved = MockSocket.queues
        defer { MockSocket.queues = saved }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.feed("t-running").queue?.items.first?.text, "Then run the full suite on CI")
        let added = await model.queue("add", topic: "t-running", text: "after this")
        XCTAssertTrue(added)
        let listed = await wait { model.feed("t-running").queue?.items.last?.text == "after this" }
        XCTAssertTrue(listed)
        XCTAssertEqual(model.feed("t-running").queue?.items.count, 3)
        XCTAssertEqual(QueueCount.summary(model.feed("t-running").queue, dropped: 0), "3 queued")
        XCTAssertEqual(QueueCount.summary(nil, dropped: 0), "Sending the last queued message")
    }

    /// Deploy (shop) is on Release lead's team (vendetta): shop's list has it at its top
    /// managed by Release lead, vendetta's beneath Release lead marked with its own project.
    func testAMemberWhoseManagerRunsInAnotherProjectShowsInBoth() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let tree = model.state.tree()
        let shop = try XCTUnwrap(tree.sections.first { $0.title == "shop" })
        let deploy = try XCTUnwrap(shop.rows.first { $0.id == "t-approval" })
        XCTAssertEqual(deploy.managedBy, "t-lead")
        XCTAssertEqual(model.state.displayName("t-lead"), "Release lead")
        XCTAssertTrue(shop.topics.contains { $0.id == "t-store" })
        let vendetta = try XCTUnwrap(tree.sections.first { $0.title == "vendetta" })
        let lead = try XCTUnwrap(vendetta.rows.first { $0.id == "t-lead" })
        let member = try XCTUnwrap(lead.team.first { $0.id == "t-approval" })
        XCTAssertTrue(member.elsewhere)
    }

    /// The chat list says a manager whose team works is Team working, and a limited agent when it resets.
    func testATeamWorkingAndALimitedAgentSayWhatTheyAre() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.shownState(try XCTUnwrap(model.state.topics["t-store"])), .teamWorking)
        let tax = try XCTUnwrap(model.state.topics["t-tax"])
        XCTAssertEqual(tax.state, .limited)
        XCTAssertTrue(limitedLine(tax.limitResetsMs).hasPrefix("Usage limit · Resets in 2h"), limitedLine(tax.limitResetsMs))
    }

    /// A running chat whose turn ended with background jobs says so in place of a turn's timer;
    /// one whose turn the worker says began fifteen minutes ago counts from then.
    func testBackgroundJobsAndATurnsStartComeFromTheWorker() async throws {
        setenv("MUX_BACKGROUND", "t-running", 1)
        setenv("MUX_TURN_STARTED", "t-thinking", 1)
        addTeardownBlock {
            unsetenv("MUX_BACKGROUND")
            unsetenv("MUX_TURN_STARTED")
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let running = try XCTUnwrap(model.state.topics["t-running"])
        let work = try XCTUnwrap(running.background)
        XCTAssertEqual(backgroundLine(work), "Background · 2 jobs · 12m")
        XCTAssertNil(running.turnStartedMs)
        let thinking = try XCTUnwrap(model.state.topics["t-thinking"])
        let started = try XCTUnwrap(thinking.turnStartedMs)
        XCTAssertEqual(Double(started) / 1000, Date().timeIntervalSince1970 - 15 * 60, accuracy: 60)
    }

    /// A chat whose history failed while its newest message was kept shows that one alone, and a
    /// Retry that fails again says so again.
    func testAFailedHistoryKeepsItsNewestMessageAndFailsAgainOnRetry() async throws {
        defer {
            MockSocket.historyFailed = [:]
            MockSocket.historyKept = 0
            MockSocket.historyRetries = []
            MockSocket.historyRetryFails = false
            MockSocket.historyRetryTakes = 1_500_000_000
        }
        MockSocket.historyFailed = ["t-pantry": "failed"]
        MockSocket.historyKept = 1
        MockSocket.historyRetryFails = true
        MockSocket.historyRetryTakes = 300_000_000
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.state.topics["t-pantry"]?.history, .failed)
        XCTAssertEqual(model.feed("t-pantry").messages.map(\.text), ["Rice, olive oil, and coffee are running low."])
        model.retryHistory("t-pantry")
        let retrying = await wait { model.state.topics["t-pantry"]?.history == .retrying }
        XCTAssertTrue(retrying)
        let again = await wait { model.state.topics["t-pantry"]?.history == .failed }
        XCTAssertTrue(again)
    }

    /// An exited chat whose saved conversation is gone says so in the composer's place.
    func testAnEndedChatSaysItsConversationIsGone() async throws {
        MockSocket.ended = ["t-legacy"]
        defer { MockSocket.ended = [] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let ended = try XCTUnwrap(model.state.topics["t-legacy"]?.ended)
        XCTAssertTrue(ended.contains("its saved conversation is gone"))
        XCTAssertNil(model.state.topics["t-running"]?.ended)
    }

    /// The Apps page is in the home's places only where the worker runs the apps plugin, and
    /// lists the app in use and the marketplace's.
    func testTheAppsPageIsAPlaceWhereItsPluginRunsAndListsItsApps() async throws {
        let plain = model()
        plain.start()
        _ = await wait { plain.isOnline && plain.synced }
        XCTAssertFalse(HomePlaces.items(plain).contains { $0.label == "Apps" })
        let model = await appsModel()
        let apps = await wait { HomePlaces.items(model).contains { $0.label == "Apps" } }
        XCTAssertTrue(apps)
        model.openUiPage("apps", "apps")
        let key = AppModel.uiKey("apps", "apps")
        _ = await wait { model.uiPages[key]?.data != nil }
        let nodes = try XCTUnwrap(model.uiPages[key]?.data?.nodes)
        XCTAssertNotNil(nodes["u:\(MockApps.instance)"])
        XCTAssertNotNil(nodes["a:vendetta/gym-log"])
        XCTAssertNotNil(nodes["a:local/stretches"])
    }

    /// A project's place as a new agent's sheet words it: shop starts on gpu-box, cloning there
    /// first; peak-coach's default refuses, saying why; a worker linked to a coordinator lists
    /// the fleet's other workers (mac clones, edge not linked now) and a sandbox not made yet.
    func testANewAgentsPlaceSaysWhatStartingThereDoes() async throws {
        setenv("MUX_FLEET_PLACES", "1", 1)
        addTeardownBlock { unsetenv("MUX_FLEET_PLACES") }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjects()
        let projects = launchable(model)
        let shop = try XCTUnwrap(projects.first { $0.name == "shop" })
        let gpu = try XCTUnwrap(shop.place(nil))
        XCTAssertEqual(ProjectPlace.chip(gpu, project: "shop"), "On gpu-box")
        XCTAssertEqual(ProjectPlace.note(gpu, project: "shop"), "Clones shop there first")
        let coach = try XCTUnwrap(projects.first { $0.name == "peak-coach" })
        let mini = try XCTUnwrap(coach.place(nil))
        XCTAssertEqual(ProjectPlace.chip(mini, project: "peak-coach"), "On mac-mini")
        XCTAssertFalse(ProjectPlace.starts(mini))
        XCTAssertEqual(ProjectPlace.note(mini, project: "peak-coach"), "Can't start here: forge.example does not answer from mac-mini")
        let mac = try XCTUnwrap(shop.place("mac"))
        XCTAssertEqual(ProjectPlace.chip(mac, project: "shop"), "On mac")
        XCTAssertEqual(ProjectPlace.note(mac, project: "shop"), "Clones shop there first")
        let edge = try XCTUnwrap(shop.place("edge"))
        XCTAssertFalse(ProjectPlace.starts(edge))
        XCTAssertTrue(ProjectPlace.note(edge, project: "shop").contains("Not linked to the coordinator now"))
        let groups = ProjectPlace.groups(shop.places)
        let sandbox = try XCTUnwrap(groups.sandboxes.first)
        XCTAssertEqual(ProjectPlace.note(sandbox, project: "shop"), "Makes a sandbox for shop on this host first")
    }
}

