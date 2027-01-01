import AVFoundation
import VendettaKit
import Observation
import ShareQueue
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
        MockList.reset()
        MockSocket.said = [:]
        UserDefaults.standard.removeObject(forKey: BarLayout.storageKey)
        UserDefaults.standard.removeObject(forKey: NavPage.storageKey)
        [AppModel.draftsKey, AppModel.draftAttachedKey, AppModel.newAgentDraftKey].forEach(UserDefaults.standard.removeObject)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        UserDefaults.standard.removeObject(forKey: BarLayout.storageKey)
        UserDefaults.standard.removeObject(forKey: NavPage.storageKey)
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
        // Every project home shows, as the server lists them: those only history or a project file knows too.
        XCTAssertEqual(
            Set(tree.sections.map(\.title)),
            ["Chats", "vendetta", "shop", "peak-coach", "groceries", "legacy", "notes", "blog", "xdealer"])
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

    /// A picture given up on is offered again after a pause, then after a longer one, on the
    /// same connection; past those it waits for a reconnect, and once Vendetta has it, it shows.
    func testAGivenUpPictureIsOfferedAgainAfterPausesWithoutAReconnect() async throws {
        MockSocket.drawsPictures = true
        MockSocket.picturesWithheld = true
        let pause = AppModel.fetchAgainPause
        AppModel.fetchAgainPause = 0.2
        defer {
            MockSocket.drawsPictures = false
            MockSocket.picturesWithheld = false
            AppModel.fetchAgainPause = pause
        }
        let model = model()
        model.start()
        let online = await wait { model.isOnline && model.synced }
        XCTAssertTrue(online)
        guard case .generated(let id) = model.state.topics["t-running"]?.picture else { return XCTFail("no drawn picture") }
        let refused = await model.blobURL(id)
        XCTAssertNil(refused)
        model.gaveUpFetch(id)
        let first = await wait { model.fetchRounds[id] == 1 }
        XCTAssertTrue(first)
        model.gaveUpFetch(id)
        let second = await wait { model.fetchRounds[id] == 2 }
        XCTAssertTrue(second)
        // Past both pauses it waits for a reconnect.
        model.gaveUpFetch(id)
        try await Task.sleep(nanoseconds: 1_500_000_000)
        XCTAssertEqual(model.fetchRounds[id], 2)
        MockSocket.picturesWithheld = false
        let url = await model.blobURL(id)
        XCTAssertNotNil(url)
    }

    /// A drawn picture whose fetch was refused stays failed across ordinary chat
    /// changes and is offered again on reconnect (or a new blob ID) before its first pause ends.
    func testARefusedPictureStaysFailedUntilReconnect() async throws {
        MockSocket.drawsPictures = true
        MockSocket.picturesWithheld = true
        // Removing Training coach's picture below changes the mock's world: the next test gets it back.
        let pictures = (MockSocket.pictures, MockSocket.ownerRemoved)
        defer {
            MockSocket.drawsPictures = false
            MockSocket.picturesWithheld = false
            MockSocket.resumes = false
            (MockSocket.pictures, MockSocket.ownerRemoved) = pictures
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
        // Ordinary chat changes do not re-request failed pictures.
        let removed = await model.setPicture(topic: "t-coach")
        XCTAssertTrue(removed)
        XCTAssertNil(model.fetchRounds[id])
        // Reconnect (a fresh welcome) offers the failed picture again: a new network replaces the link.
        model.pathChanged(NetworkPath(satisfied: true, interfaces: ["en0"]))
        MockSocket.resumes = true
        model.pathChanged(NetworkPath(satisfied: true, interfaces: ["pdp_ip0"]))
        let offered = await wait { model.fetchRounds[id] == 1 }
        XCTAssertTrue(offered)
        let url = await model.blobURL(id)
        XCTAssertNotNil(url)
    }

    /// Pictures Vendetta drew show in rows and are fetched as PNGs; a manager shows its
    /// own, drawn or the owner's, under its team badge, and removing the owner's brings the
    /// drawn one back.
    func testDrawnPicturesShowAndTheOwnersPictureWins() async throws {
        MockSocket.drawsPictures = true
        defer { MockSocket.drawsPictures = false }
        let model = model()
        model.start()
        let online = await wait { model.isOnline && model.synced }
        XCTAssertTrue(online)
        let running = try XCTUnwrap(model.state.topics["t-running"])
        guard case .generated(let id) = running.picture else { return XCTFail("\(String(describing: running.picture))") }
        XCTAssertTrue(id.hasPrefix("gen-"))
        let url = await model.blobURL(id)
        let data = try Data(contentsOf: try XCTUnwrap(url))
        let image = try XCTUnwrap(UIImage(data: data))
        XCTAssertEqual(image.size.width * image.scale, 256)
        XCTAssertEqual(MockSocket.drawnPicture("t-running"), MockSocket.drawnPicture("t-running"), "the same picture each time")

        // Release lead, a manager with only a drawn picture: its avatar draws it.
        let lead = try XCTUnwrap(model.state.topics["t-lead"])
        XCTAssertTrue(lead.manager)
        guard case .generated = lead.picture else { return XCTFail("\(String(describing: lead.picture))") }
        // Storefront lead, a manager with the owner's picture: it shows.
        XCTAssertEqual(model.state.topics["t-store"]?.picture, .emoji("🛍️"))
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
        let options = RowsOptions(rows: 60, showThinking: true, showToolCalls: true, running: true)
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
        // New messages move the list's order within a second (`AppModel.activityEvery`).
        let listed = await wait { model.listing == Listing(model.state) }
        XCTAssertTrue(listed)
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

    /// New messages in other chats only move when chats were last active: covered by a
    /// chat, as on a phone, the home list never redraws for them, and shows them once it
    /// shows again; showing, it redraws for a burst of them at most once a second.
    func testNewMessagesElsewhereRedrawTheHomeListOnlyWhenItShows() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        _ = await model.request("agents", "project_colors")
        func arrive(_ topic: String, _ n: Int) {
            guard let socket = MockSocket.live else { return XCTFail("no connection") }
            socket.event([
                "type": "message",
                "message": [
                    "id": .string(socket.next()), "topic": .string(topic), "from": "agent", "ts": socket.now(),
                    "kind": "text", "format": "plain", "text": .string("Update \(n)"),
                ],
            ])
        }
        model.homeCovered = true
        let list = Redraws { _ = model.homeListing.tree() }
        // A row and the home screen's Mark All Read, as they read their chats' feeds, and a project's heading.
        let rows = Redraws {
            _ = model.feed("t-coach").homeUnread
            _ = model.hasUnread(chats: ["t-docs"])
            _ = model.hasHomeUnreadChats
            _ = model.colorTarget("shop", group: nil, in: model.homeListing)
            _ = model.homeListing.pins.pinned(project: "shop")
            _ = model.pins.pinned(agent: "t-coach")
            _ = model.homeListing.groups["shop"]?.shared
            _ = model.summaries["shop"]
            _ = model.feed("t-lead").topic?.title
        }
        let before = model.homeListing
        for n in 0..<6 {
            arrive(n % 2 == 0 ? "t-docs" : "t-coach", n)
            try? await Task.sleep(nanoseconds: 300_000_000)
        }
        let arrived = await wait { model.state.messages["t-coach"]?.last?.text == "Update 5" }
        XCTAssertTrue(arrived)
        try? await Task.sleep(nanoseconds: 1_200_000_000)
        XCTAssertEqual(list.count, 0, "covered, the list never redraws for new messages")
        XCTAssertEqual(rows.count, 0, "covered, its rows never redraw for new messages")
        XCTAssertGreaterThan(model.feed("t-coach").unread, model.feed("t-coach").homeUnread)
        XCTAssertEqual(model.homeListing, before)
        XCTAssertEqual(model.listing, Listing(model.state), "the screens over it say when a chat was last active as it is")
        model.homeCovered = false
        let redrawn = await wait(5) { list.count == 1 }
        XCTAssertTrue(redrawn)
        XCTAssertEqual(model.homeListing, Listing(model.state), "shown again, it holds every new message")
        XCTAssertEqual(model.feed("t-coach").homeUnread, model.feed("t-coach").unread)
        XCTAssertTrue(model.hasUnread(chats: ["t-docs"]))
        XCTAssertGreaterThan(rows.count, 0)
        // Showing: a burst within a second redraws it at most twice, and it ends current.
        let shown = list.count
        for n in 6..<16 {
            arrive("t-docs", n)
            try? await Task.sleep(nanoseconds: 50_000_000)
        }
        let burst = await wait { model.state.messages["t-docs"]?.last?.text == "Update 15" }
        XCTAssertTrue(burst)
        try? await Task.sleep(nanoseconds: 1_300_000_000)
        XCTAssertLessThanOrEqual(list.count - shown, 2)
        XCTAssertGreaterThanOrEqual(list.count - shown, 1)
        XCTAssertEqual(model.listing, Listing(model.state))
    }

    /// A manager's routine team updates leave when it was last active, on every screen that says it.
    func testEveryScreenSaysAManagerWasLastActiveBeforeItsRoutineUpdates() async throws {
        setenv("MUX_ROUTINE", "1", 1)
        addTeardownBlock { unsetenv("MUX_ROUTINE") }
        let model = model()
        model.start()
        let synced = await wait { model.isOnline && model.synced && model.listing.topics["t-boss"] != nil }
        XCTAssertTrue(synced)
        let messages = try XCTUnwrap(model.state.messages["t-boss"])
        let spoke = try XCTUnwrap(messages.first { $0.text.hasPrefix("The Video manager") }).ts
        XCTAssertTrue(messages.contains { $0.routine == true && $0.ts > spoke }, "routine replies came after it")
        let boss = try XCTUnwrap(model.listing.topics["t-boss"])
        XCTAssertEqual(model.listing.lastActive(boss), spoke, "the search, the info window, the Overview and History")
        XCTAssertEqual(model.state.activity(boss), spoke)
        XCTAssertEqual(model.feed("t-boss").lines.sinceMs, spoke, "its row")
        let read = await model.refreshHistory()
        XCTAssertTrue(read)
        var entry = try XCTUnwrap(model.history.first { $0.topic == "t-lead" })
        entry.topic = "t-boss"
        XCTAssertEqual(model.active(entry), Date(timeIntervalSince1970: Double(spoke) / 1000), "History")
    }

    /// The rows' times move while any screen listing chats shows: a project's opens before the list under it goes.
    func testTheRowsTimesMoveWhileAnyScreenListsChats() {
        let clock = MinuteClock()
        var worded = 0
        clock.tick = { worded += 1 }
        let (home, project) = (UUID(), UUID())
        clock.show(home, true)
        clock.show(project, true)
        clock.show(home, false)
        XCTAssertEqual(worded, 2, "each screen words them as it shows")
        XCTAssertTrue(clock.running)
        clock.show(project, false)
        XCTAssertFalse(clock.running)
    }

    /// A working agent's turn redraws its own chat and row, not the chat
    /// list, other rows, or other chats; every view that read the whole
    /// state used to redraw on each of its updates.
    func testAStreamingTurnRedrawsOnlyItsOwnChat() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        _ = await model.request("agents", "project_colors")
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
            _ = running.words
        }
        let masterRow = Redraws {
            _ = master.latest
            _ = master.unread
            _ = master.words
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
        let listed = await wait { model.listing == Listing(model.state) }
        XCTAssertTrue(listed, "the list's order catches up within a second")
    }

    /// A reply's quote follows its turn as the turn's responses grow, and only
    /// then: other messages in the chat leave the composer's quote alone.
    func testAReplysQuoteFollowsItsGrowingTurn() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let running = model.feed("t-running")
        let before = running.messages.count
        let updates = 12
        let stream = Task { await MockSocket.live?.streamTurn(in: "t-running", updates: updates, every: 0.05) }
        let began = await wait { running.messages.count > before && running.messages.last?.responses?.isEmpty == false }
        XCTAssertTrue(began)
        let turn = try XCTUnwrap(running.messages.last?.id)
        let composer = UUID()
        running.reply(to: turn, by: composer, model.state)
        let first = try XCTUnwrap(running.replyQuote)
        let quote = Redraws { _ = running.replyQuote }
        await stream.value
        let grown = await wait { model.state.messages["t-running"]?.last?.responses?.count == updates }
        XCTAssertTrue(grown)
        let last = try XCTUnwrap(model.state.quote("t-running", id: turn))
        XCTAssertNotEqual(first.text, last.text)
        XCTAssertEqual(running.replyQuote, QuoteLine(text: last.text, from: last.from))
        XCTAssertGreaterThan(quote.count, 0)
        let followed = quote.count
        MockSocket.live?.emitMessage(topic: "t-running", from: "owner", text: "Unrelated.")
        let arrived = await wait { running.messages.last?.text == "Unrelated." }
        XCTAssertTrue(arrived)
        try? await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(quote.count, followed)
        running.reply(to: nil, by: composer, model.state)
        XCTAssertNil(running.replyQuote)
    }

    /// A request's reply that changes no chat, such as the project files read,
    /// redraws no view of the whole state, however late it lands.
    func testARequestsReplyRedrawsNoViewOfTheState() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjectFiles()
        let state = Redraws { _ = model.state }
        await model.refreshProjectFiles()
        await model.refreshColors()
        try await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(state.count, 0)
        // A chat's new message does.
        MockSocket.live?.emitMessage(topic: "t-running", from: "owner", text: "Counted.")
        let counted = await wait { state.count > 0 }
        XCTAssertTrue(counted)
    }

    /// A reply left pending stops its chat quoting once its composer goes, but not
    /// when another composer for the chat already took it over.
    func testAReplysQuoteGoesWithItsComposer() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let feed = model.feed("t-running")
        let message = try XCTUnwrap(feed.messages.last { model.state.quote("t-running", id: $0.id) != nil })
        final class Box { var reply: Message? }
        let box = Box()
        box.reply = message
        let reply = Binding<Message?>(get: { box.reply }, set: { box.reply = $0 })
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let host = UIHostingController(rootView: AnyView(
            Composer(topic: "t-running", replyTo: reply, replyItem: .constant(nil)).environment(model).environment(AudioPlayback())))
        window.rootViewController = host
        window.makeKeyAndVisible()
        func settle() {
            for _ in 0..<4 {
                host.view.layoutIfNeeded()
                RunLoop.main.run(until: Date().addingTimeInterval(0.05))
            }
        }
        settle()
        let quoting = await wait { feed.replyQuote != nil }
        XCTAssertTrue(quoting, "the composer's reply quotes")
        host.rootView = AnyView(EmptyView())
        settle()
        let gone = await wait { feed.replyQuote == nil }
        XCTAssertTrue(gone, "its composer went, so the chat no longer quotes")
        // Another composer took the reply over before the first went: it stays.
        let first = UUID(), second = UUID()
        feed.reply(to: message.id, by: first, model.state)
        feed.reply(to: message.id, by: second, model.state)
        feed.composerGone(first, model.state)
        XCTAssertNotNil(feed.replyQuote)
        feed.composerGone(second, model.state)
        XCTAssertNil(feed.replyQuote)
    }

    /// iOS may end the app as soon as it leaves the screen: the draft is saved by then, not once typing pauses.
    func testTheLastLettersAreSavedAsTheAppLeavesTheScreen() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        func composer(_ phase: ScenePhase) -> AnyView {
            AnyView(Composer(topic: "t-running", replyTo: .constant(nil), replyItem: .constant(nil))
                .environment(model).environment(AudioPlayback()).environment(\.scenePhase, phase))
        }
        func field(_ view: UIView) -> UITextView? {
            (view as? UITextView) ?? view.subviews.lazy.compactMap(field).first
        }
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let host = UIHostingController(rootView: composer(.active))
        window.rootViewController = host
        window.makeKeyAndVisible()
        _ = await wait { host.view.layoutIfNeeded(); return field(host.view) != nil }
        let box = try XCTUnwrap(field(host.view))
        box.becomeFirstResponder()
        box.insertText("the last letters")
        XCTAssertEqual(model.draft("t-running"), "", "typing hasn't paused")
        host.rootView = composer(.inactive)
        host.view.layoutIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        XCTAssertEqual(model.draft("t-running"), "the last letters")
    }

    /// Queue keeps the words in the box and as the draft until the server took them: a refusal
    /// changes nothing, and what the owner typed meanwhile stays either way.
    func testQueuedWordsStayInTheBoxUntilTheServerTookThem() async throws {
        let saved = MockSocket.queues
        defer { (MockSocket.queues, MockSocket.heldQueued) = (saved, nil) }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        func field(_ view: UIView) -> UITextView? {
            (view as? UITextView) ?? view.subviews.lazy.compactMap(field).first
        }
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        func composer() -> AnyView {
            AnyView(Composer(topic: "t-running", replyTo: .constant(nil), replyItem: .constant(nil), running: true)
                .environment(model).environment(AudioPlayback()))
        }
        var host = UIHostingController(rootView: composer())
        window.rootViewController = host
        window.makeKeyAndVisible()
        _ = await wait { host.view.layoutIfNeeded(); return field(host.view) != nil }
        func shows(_ text: String) async -> Bool {
            await wait { host.view.layoutIfNeeded(); return field(host.view)?.text == text }
        }
        /// Queues `text` and waits until the server has it, unanswered.
        func queue(_ text: String) async -> Task<Void, Never> {
            MockSocket.heldQueued = []
            let queued = Task { await model.queueDraft(text, topic: "t-running") }
            let asked = await wait { MockSocket.heldQueued?.count == 1 }
            XCTAssertTrue(asked)
            return queued
        }

        // Refused, with more typed since: all of it stays.
        let box = try XCTUnwrap(field(host.view))
        box.becomeFirstResponder()
        box.insertText("after this")
        var queued = await queue("after this")
        XCTAssertEqual(box.text, "after this", "not answered yet")
        XCTAssertEqual(model.draft("t-running"), "after this", "kept if the app ends now")
        box.insertText(" and that")
        MockSocket.live?.answerQueued(refusal: "The queue is full")
        await queued.value
        XCTAssertEqual(model.toast?.text, "The queue is full")
        host.view.layoutIfNeeded()
        XCTAssertEqual(box.text, "after this and that")

        // Refused while the saved draft lags behind the box, as after a cut and a paste: still there.
        queued = await queue("after this and that")
        model.setDraft("", for: "t-running")
        MockSocket.live?.answerQueued(refusal: "The queue is full")
        await queued.value
        try await Task.sleep(nanoseconds: 100_000_000)
        host.view.layoutIfNeeded()
        XCTAssertEqual(box.text, "after this and that")

        // Taken, with more typed since: that stays too.
        queued = await queue("after this and that")
        box.insertText("!")
        MockSocket.live?.answerQueued()
        await queued.value
        host.view.layoutIfNeeded()
        XCTAssertEqual(box.text, "after this and that!")

        // Taken as it stands: the box empties.
        queued = await queue("after this and that!")
        MockSocket.live?.answerQueued()
        await queued.value
        let emptied = await shows("")
        XCTAssertTrue(emptied)
        XCTAssertEqual(model.draft("t-running"), "")

        // The same where the chat was left and opened again before the answer.
        box.insertText("then this")
        queued = await queue("then this")
        host = UIHostingController(rootView: composer())
        window.rootViewController = host
        let again = await shows("then this")
        XCTAssertTrue(again)
        MockSocket.live?.answerQueued()
        await queued.value
        let emptiedAgain = await shows("")
        XCTAssertTrue(emptiedAgain)
        XCTAssertEqual(model.draft("t-running"), "")
        XCTAssertEqual(
            MockSocket.queues["t-running"]?.suffix(3).map { $0["text"]?.string },
            ["after this and that", "after this and that!", "then this"], "each once")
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
        XCTAssertTrue(ChatAction.menu(for: docs, interrupt: false).joined().contains(.keep))
        XCTAssertFalse(ChatAction.menu(for: model.state.topics["t-master"]!, interrupt: false).joined().contains(.keep))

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
        let sections = model.historySections("")
        XCTAssertTrue(sections.muted.contains { $0.topic == "t-running" })
        XCTAssertFalse(sections.live.contains { $0.topic == "t-running" })
        XCTAssertTrue(sections.live.contains { $0.topic == "t-lead" })
        // Unmuted, its entry moves up at once, before history is read again.
        await model.setMuted(topic: "t-running", false)
        let unmuted = await wait { model.listing.topics["t-running"]?.muted == false }
        XCTAssertTrue(unmuted)
        for part in [sections.live, sections.ended, sections.muted] {
            // One without a time is only starting, and leads.
            let times = part.map(model.active).map { $0.timeIntervalSince1970 == 0 ? .distantFuture : $0 }
            XCTAssertEqual(times, times.sorted(by: >), "each newest first by the time its rows show")
        }
        let moved = model.historySections("")
        XCTAssertTrue(moved.live.contains { $0.topic == "t-running" })
        XCTAssertFalse(moved.muted.contains { $0.topic == "t-running" })
    }

    /// A manager's menu offers Notify on team updates, then Quiet team updates once they notify;
    /// the global setting reads and writes through the app, and a chat's own follows the topic event.
    func testAManagersTeamUpdatesSettingIsTheGlobalOneOrItsOwn() async throws {
        let seeded = (MockSocket.teamUpdates, MockSocket.teamUpdatesOwn)
        defer { (MockSocket.teamUpdates, MockSocket.teamUpdatesOwn) = seeded }
        MockSocket.teamUpdates = false
        MockSocket.teamUpdatesOwn = [:]
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let titles = { (id: String) in
            ChatAction.items(.row, for: model.listing.topics[id]).flatMap { $0 }.filter { [.teamUpdatesOn, .teamUpdatesOff].contains($0.action) }.map(\.title)
        }
        XCTAssertEqual(titles("t-lead"), ["Notify on team updates"])
        XCTAssertEqual(titles("t-running"), [], "a member leads no team")
        await model.setTeamUpdates(topic: "t-lead", true)
        let on = await wait { titles("t-lead") == ["Quiet team updates"] }
        XCTAssertTrue(on)
        let global = await model.teamUpdatesSetting()
        XCTAssertEqual(global, false)
        let set = await model.setTeamUpdatesSetting(true)
        XCTAssertEqual(set, true)
        let read = await model.teamUpdatesSetting()
        XCTAssertEqual(read, true)
        XCTAssertEqual(MockSocket.teamUpdatesOwn["t-lead"], true, "a manager's own setting stays when the global one changes")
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
        XCTAssertEqual(model.path, [.notices("2")])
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

    /// So does a link, as the lock screen's activity opens the app with.
    func testALinkToAChatNotListedYetOpensItOnceListed() async throws {
        let model = model()
        try model.openLink(XCTUnwrap(Route(url: XCTUnwrap(URL(string: "vendetta://topic/t-coach")))))
        XCTAssertEqual(model.path, [])
        model.start()
        let opened = await wait { model.path == [.topic("t-coach")] }
        XCTAssertTrue(opened)
    }

    /// A voice link at launch talks once the server has said how, a call where it takes them: in the
    /// agent's chat, and to the Master from wherever the owner is.
    func testAVoiceLinkAtLaunchTalksOnceTheServerAnswers() async throws {
        MockVoiceCall.on = true
        defer { MockVoiceCall.on = false }
        for topic in ["t-coach", nil] {
            let model = model()
            model.voiceTransports = [ElevenLabsModule(make: { (MockElevenLabsLine(), MockCallAudio()) })]
            model.openVoice(topic: topic)
            XCTAssertNil(model.voiceCall)
            XCTAssertNil(model.voiceMode)
            model.start()
            let talks = await wait { model.voiceCall != nil }
            XCTAssertTrue(talks)
            XCTAssertEqual(model.voiceCall?.topic, topic)
            XCTAssertNil(model.voiceMode)
            XCTAssertEqual(model.path, topic.map { [.topic($0)] } ?? [])
            model.endVoiceMode()
        }
    }

    /// The owner went elsewhere while a voice link waited, on its tab or another, its chat is not one here, or nobody
    /// hears in it: nothing listens.
    func testAVoiceLinkWhoseChatDoesNotShowHearsNothing() async throws {
        MockVoiceCall.on = true
        MockSocket.stoppedSandboxes = ["t-approval"]
        MockSocket.ended = ["t-legacy"]
        defer {
            MockVoiceCall.on = false
            MockSocket.stoppedSandboxes = []
            MockSocket.ended = []
        }
        let cases: [(topic: String, leave: (AppModel) -> Void, path: [Route], unheard: Bool)] = [
            ("t-coach", { $0.path = [.settings] }, [.settings], false),
            ("t-coach", { $0.tab = .tasks }, [], false),
            ("t-coach", { ($0.tab, $0.morePath) = (.more, [.settings]) }, [], false),
            ("t-nowhere", { _ in }, [], false),
            ("t-approval", { _ in }, [.topic("t-approval")], true),
            ("t-legacy", { _ in }, [.topic("t-legacy")], true),
        ]
        for (index, (topic, leave, path, unheard)) in cases.enumerated() {
            let model = model()
            model.voiceTransports = [ElevenLabsModule(make: { (MockElevenLabsLine(), MockCallAudio()) })]
            model.openVoice(topic: topic)
            leave(model)
            model.start()
            let known = await wait { model.offersKnown && model.synced }
            XCTAssertTrue(known)
            XCTAssertNil(model.voiceCall, "\(index)")
            XCTAssertNil(model.voiceMode, "\(index)")
            XCTAssertNil(model.asked, "\(index)")
            XCTAssertEqual(model.path, path, "\(index)")
            XCTAssertEqual(model.toast?.text.hasSuffix(" can't hear you now") == true, unheard, "\(index)")
        }
    }

    /// What was asked for starts only on screen: a phone locked, or in another app, as the server answers listens once
    /// the app is back, and a chat left for another tab meanwhile not at all.
    func testAVoiceLinkWaitsForTheAppToBeOnScreen() async throws {
        MockVoiceCall.on = true
        defer { MockVoiceCall.on = false }
        for leaves in [false, true] {
            let model = model()
            model.voiceTransports = [ElevenLabsModule(make: { (MockElevenLabsLine(), MockCallAudio()) })]
            model.openVoice(topic: "t-coach")
            model.setForeground(false)
            model.start()
            let known = await wait { model.offersKnown && model.synced && model.path == [.topic("t-coach")] }
            XCTAssertTrue(known)
            XCTAssertNil(model.voiceCall)
            XCTAssertNotNil(model.asked)
            if leaves { model.tab = .tasks }
            model.setForeground(true)
            XCTAssertNil(model.asked)
            XCTAssertEqual(model.voiceCall == nil, leaves)
            model.endVoiceMode()
        }
    }

    /// Beneath a sheet nobody would see the microphone start: what was asked for closes those that stand, and starts
    /// once one the owner opened since closes, or not at all when that takes too long.
    func testNothingStartsToListenBeneathASheet() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.lazy.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        let screen = UIViewController()
        window.rootViewController = screen
        window.makeKeyAndVisible()
        let limit = AppModel.pushWaitLimit
        defer {
            AppModel.pushWaitLimit = limit
            window.isHidden = true
        }
        MockSocket.commandFrames = []
        let asks: [(AppModel) -> Void] = [{ $0.openVoice(topic: nil, input: FakeVoiceInput()) }, { $0.openCommand(input: FakeWordInput()) }]
        for (index, ask) in asks.enumerated() {
            for inTime in [true, false] {
                AppModel.pushWaitLimit = inTime ? limit : 400_000_000
                let model = model()
                model.start()
                let known = await wait { model.offersKnown && model.synced }
                XCTAssertTrue(known)
                let listens = { model.voiceMode != nil || model.command != nil }
                model.offersKnown = false
                ask(model)
                screen.present(UIViewController(), animated: false, completion: nil)
                model.offersKnown = true
                XCTAssertNotNil(model.asked, "\(index)")
                if !inTime {
                    let over = await wait { model.asked == nil }
                    XCTAssertTrue(over, "\(index)")
                }
                XCTAssertFalse(listens(), "\(index)")
                screen.dismiss(animated: false, completion: nil)
                let closed = await wait { screen.presentedViewController == nil }
                XCTAssertTrue(closed, "\(index)")
                if inTime {
                    let starts = await wait { listens() }
                    XCTAssertTrue(starts, "\(index)")
                } else {
                    XCTAssertFalse(listens(), "\(index)")
                }
                XCTAssertNil(model.toast, "\(index)")
                if model.command == nil { model.endVoiceMode() } else { await endLine(model) }
            }
        }
    }

    /// What listens ends as something else is asked for, though the server does not answer yet: what is said next is
    /// meant for another.
    func testWhatListensEndsAsSomethingElseIsAskedFor() async throws {
        let model = model()
        model.start()
        _ = await wait { model.offersKnown && model.synced }
        MockSocket.commandFrames = []
        model.startVoiceMode(topic: "t-coach", input: FakeVoiceInput())
        XCTAssertEqual(model.voiceMode?.topic, "t-coach")
        // Reconnecting.
        model.offersKnown = false
        model.openCommand(input: FakeWordInput())
        XCTAssertNotNil(model.asked)
        XCTAssertNil(model.voiceMode)
        model.enterCommand(input: FakeWordInput())
        XCTAssertNotNil(model.command)
        model.openVoice(topic: nil, input: FakeVoiceInput())
        XCTAssertNotNil(model.asked)
        XCTAssertNil(model.command)
        await endLine(model)
        model.forgetAsked()
    }

    /// A server that does not answer in time is said, on screen alone, and nothing starts once it does.
    func testAVoiceLinkSaysWhenVendettaCannotBeReached() async throws {
        let limit = AppModel.pushWaitLimit
        AppModel.pushWaitLimit = 200_000_000
        defer { AppModel.pushWaitLimit = limit }
        for shown in [true, false] {
            let model = model()
            model.openVoice(topic: nil, input: FakeVoiceInput())
            if !shown { model.setForeground(false) }
            let over = await wait { model.asked == nil }
            XCTAssertTrue(over)
            XCTAssertEqual(model.toast?.text, shown ? "Couldn't reach Vendetta to start listening" : nil)
            model.start()
            _ = await wait { model.offersKnown && model.synced }
            XCTAssertNil(model.voiceMode)
        }
    }

    /// Whatever the owner starts or ends themselves takes the place of what a link asked for; an open line is not
    /// asked for again.
    func testWhatTheOwnerStartsThemselvesReplacesAWaitingLink() async throws {
        let model = model()
        for own in [{ model.startVoiceMode(topic: "t-coach", input: FakeVoiceInput()) }, { model.endVoiceMode() }] {
            model.openCommand(input: FakeWordInput())
            XCTAssertNotNil(model.asked)
            own()
            XCTAssertNil(model.asked)
        }
        model.start()
        _ = await wait { model.offersKnown && model.synced }
        XCTAssertNil(model.command)
        MockSocket.commandFrames = []
        model.enterCommand(input: FakeWordInput())
        XCTAssertNotNil(model.command)
        model.offersKnown = false
        model.openCommand(input: FakeWordInput())
        XCTAssertNil(model.asked)
        await endLine(model)
    }

    /// Command mode asked for at launch, by its link or Siri, opens once the server answers.
    func testCommandModeAskedForAtLaunchOpensOnceTheServerAnswers() async throws {
        let model = model()
        MockSocket.commandFrames = []
        model.openCommand(input: FakeWordInput())
        XCTAssertNil(model.command)
        XCTAssertNil(model.toast)
        model.start()
        let open = await wait { model.command != nil }
        XCTAssertTrue(open)
        XCTAssertNil(model.toast)
        await endLine(model)
    }

    /// Ends the line, and hears the server told, so its frame is no part of the next test.
    func endLine(_ model: AppModel) async {
        model.leaveCommand()
        let told = await wait { MockSocket.commandFrames.last?["on"] == false }
        XCTAssertTrue(told)
    }

    /// The owner went elsewhere while a tapped push waited for its chat: they stay there.
    func testAPushWaitingForItsChatLeavesAScreenTheOwnerOpenedMeanwhile() async throws {
        for (tab, path, more) in [(HomeTabID.inbox, [Route.settings], []), (.tasks, [], []), (.more, [], [Route.settings])] {
            let model = model()
            model.openPush(["topic": "t-coach", "message": "1"])
            (model.tab, model.path, model.morePath) = (tab, path, more)
            model.start()
            _ = await wait { model.isOnline && model.synced && model.state.topics["t-coach"] != nil && model.pendingPush == nil }
            XCTAssertEqual(model.place, AppModel.Place(tab: tab, path: path, stacks: more.isEmpty ? [:] : [.more: more], selection: nil))
        }
    }

    /// A phone turned on its side, or an iPad's window resized, while it waits is no place the owner went to.
    func testAPushWaitingForItsChatOpensItAfterTheLayoutChanged() async throws {
        for wide in [true, false] {
            let model = model()
            model.wide = !wide
            model.show(.settings)
            model.openPush(["topic": "t-coach", "message": "1"])
            model.wide = wide
            XCTAssertEqual(model.current, .settings)
            model.start()
            let opened = await wait { model.current == .topic("t-coach") }
            XCTAssertTrue(opened, "\(wide)")
        }
    }

    /// The mock's own answers cost no kit calls after the first, however late they come to a test that counts them.
    func testTheMockAsksTheKitOnceForWhatItRepeats() {
        let socket = MockSocket()
        KitCalls.counting = true
        defer { KitCalls.counting = false }
        // The counter counts.
        let start = KitCalls.count
        _ = MockSocket.hash("never asked before \(UUID())")
        XCTAssertGreaterThan(KitCalls.count, start)
        let first = socket.contributions()
        let asked = KitCalls.count
        XCTAssertEqual(socket.contributions(), first)
        _ = socket.overview()
        XCTAssertEqual(KitCalls.count, asked, KitCalls.since(asked))
    }

    /// The list's rows, a team's members beneath their manager, a stopping
    /// agent and a starting one among them, history's rows and chat headers,
    /// ask the kit for nothing as they draw, the first time too, nor as their
    /// clocks tick: menus, swipes, Stop, starts, tags and spans come with the
    /// chats' models and the listing, and what else a row reads of the kit
    /// (places, harness names, manager colours, workers' reach) is asked once
    /// for each value as the model gets it. `KitCalls` counts every call the
    /// main thread makes into the kit, where the generated bindings cross into Rust.
    func testListedChatsAskTheKitNothingAsTheyDraw() async throws {
        let member = "t-approval"
        MockSocket.stoppingSince[member] = (Date().timeIntervalSince1970 * 1000).rounded()
        MockSocket.startScenario = "starting"
        defer {
            MockSocket.stoppingSince = [:]
            MockSocket.startScenario = nil
            MockSocket.created = []
            MockSocket.newGroups = [:]
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        _ = await model.startAgent(in: ProjectSession(name: "shop", cwd: "/home/me/projects/shop"), provider: nil, prompt: "Fix the failing test")
        guard case .topic(let starting?) = model.path.last else { return XCTFail("the chat did not open") }
        model.path = []
        let refreshed = await model.refreshHistory()
        XCTAssertTrue(refreshed)
        XCTAssertFalse(model.history.isEmpty)
        let topics = model.listing.topics.values.sorted { $0.id < $1.id }
        XCTAssertGreaterThan(topics.count, 5)
        XCTAssertTrue(model.state.topics[starting]?.starting == true)
        XCTAssertNotNil(model.state.topics[member]?.stoppingMs)
        XCTAssertEqual(model.state.topics[member]?.managers.first, "t-lead")
        let ticked = await wait { model.feed(member).menu.stop?.phase == "stopping" }
        XCTAssertTrue(ticked, "a stopping agent's row counts its Stop")
        // The harnesses' logos are on disk, as after the app's first draw of them.
        model.logos.want(model.harnesses, dark: false)
        model.logos.want(model.harnesses, dark: true)
        KitCalls.counting = true
        defer { KitCalls.counting = false }
        // The mock says no more, and what it had said settles first.
        MockSocket.generation += 1
        func settle(_ still: Int) async throws {
            let from = KitCalls.count
            var quiet = 0
            for _ in 0..<160 where quiet < still {
                let start = KitCalls.count
                try await Task.sleep(nanoseconds: 50_000_000)
                quiet = KitCalls.count == start ? quiet + 1 : 0
            }
            XCTAssertEqual(quiet, still, "the model settles: \(KitCalls.since(from))")
        }
        try await settle(12)
        // The counter counts: a call the main thread makes is seen.
        let counting = KitCalls.count
        _ = model.state.quote(member, id: "none")
        XCTAssertGreaterThan(KitCalls.count, counting)
        let headers = [member, starting, "t-lead"].compactMap { model.listing.topics[$0] }
        var window: UIWindow?
        func draw() -> Int {
            let start = KitCalls.count
            let list = List {
                ForEach(topics, id: \.id) { topic in
                    ChatListRow(
                        topic: topic, title: topic.title, depth: topic.managers.isEmpty ? 0 : 1,
                        ancestors: Array(topic.managers.prefix(1)), siblings: { [topic.id] }
                    ) { _ in }
                }
                ForEach(model.history.prefix(12)) { entry in HistoryRow(entry: entry) }
                ForEach(headers, id: \.id) { topic in ChatTitle(topic: topic.id, title: topic.title, width: 300) { [] } }
            }
            let host = UIHostingController(rootView: NavigationStack { list }.environment(model).environment(AudioPlayback()))
            window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844 * 6))
            window?.rootViewController = host
            window?.makeKeyAndVisible()
            for _ in 0..<4 {
                host.view.layoutIfNeeded()
                RunLoop.main.run(until: Date().addingTimeInterval(0.05))
            }
            return KitCalls.count - start
        }
        XCTAssertEqual(draw(), 0, "rows, headers, menus, swipes, Stop and starts come with the chats' models")
        XCTAssertEqual(draw(), 0)
        // Their clocks tick: a start is worded again every 2 s, and Stop counts each second, on a chat
        // told only now to stop, as it counts for 10 s; from 5 s on, so what the frame brought settles first.
        let stopping = MockSocket.stubborn
        MockSocket.stoppingSince[stopping] = (Date().timeIntervalSince1970 * 1000).rounded() + 5000
        let told = try XCTUnwrap(MockSocket().snapshot()["topics"].array?.first { $0["id"].string == stopping })
        model.change { $0.applying(["type": "topic", "seq": .number(Double($0.seq + 1)), "topic": told]).changes }
        let counts = await wait { model.feed(stopping).menu.stop?.phase == "stopping" }
        XCTAssertTrue(counts, "the frame reached the chat")
        try await settle(4)
        // Three changes take 2 s at least. Awaited: a run loop run here would keep the main actor from counting.
        var labels = Set<String?>()
        let before = KitCalls.count
        let counted = await wait {
            labels.insert(model.feed(stopping).menu.stop?.label)
            return labels.count > 3
        }
        XCTAssertEqual(KitCalls.count - before, 0, "ticking asked the kit: \(KitCalls.since(before))")
        XCTAssertTrue(counted, "Stop counted meanwhile: \(labels)")
        // A row's menu is the kit's, as its chat's model holds it, its member's sections per manager.
        let lead = try XCTUnwrap(topics.first { $0.id == "t-lead" })
        XCTAssertEqual(model.feed(lead.id).menu.sections(under: nil), ChatAction.items(for: lead, voice: model.listing.transcription, voiceMode: model.voiceModeOn, unread: model.hasUnread(chats: [lead.id]), pinned: model.pins.pinned(agent: lead.id), harnessHeadless: lead.provider.map { model.harnesses.has($0, "headless") } ?? false, restartHeadless: model.listing.restartHeadless))
        XCTAssertFalse(model.feed(member).menu.sections(under: "t-lead").isEmpty)
    }

    /// The open chat's rows stay worked out while the list's peek at the same
    /// chat asks with options of its own.
    func testAChatsRowsSurviveItsPeekAsking() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let feed = model.feed("t-lead")
        let chat = RowsOptions(rows: 60, showThinking: false, showToolCalls: true)
        let peek = RowsOptions(rows: 12, showThinking: true, showToolCalls: true)
        var made = 0
        let make = { (options: RowsOptions) -> ChatRows in
            made += 1
            return model.rows("t-lead", options)
        }
        _ = feed.rows(chat, make: make)
        _ = feed.rows(peek, make: make)
        _ = feed.rows(chat, make: make)
        _ = feed.rows(peek, make: make)
        XCTAssertEqual(made, 2)
        // Another zone's days are other rows.
        var abroad = chat
        abroad.zone = "Pacific/Kiritimati"
        _ = feed.rows(abroad, make: make)
        XCTAssertEqual(made, 3)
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
        let options = RowsOptions(rows: 1000, showThinking: true, showToolCalls: true)
        XCTAssertEqual(model.rows(nil, options).looks[alert.id]?.kind, .alert)
        XCTAssertEqual(root.first { $0.timer != nil }?.alertSource, "From shortcuts")
        // The owner's own prompt and a team update right after it are runs of their own.
        model.send(text: "Hold off until the tests are green", topic: "t-lead")
        MockSocket.live?.emitMessage(
            topic: "t-lead", from: "owner", text: "Deploy is green.",
            extra: ["origin": ["kind": "worker", "name": "Team update"]])
        let arrived = { model.state.messages["t-lead"]?.last { $0.text == "Deploy is green." } }
        _ = await wait { arrived() != nil }
        let next = try XCTUnwrap(arrived())
        // As Vendetta took it: its copy replaces the one sent.
        let mine = try XCTUnwrap(model.state.messages["t-lead"]?.last { $0.isOwn && $0.text == "Hold off until the tests are green" })
        let looks = model.rows("t-lead", options).looks
        XCTAssertEqual(looks[mine.id]?.last, true)
        XCTAssertEqual(looks[next.id]?.first, true)
        XCTAssertEqual(looks[update.id]?.first, true)
        XCTAssertEqual(looks[update.id]?.last, true)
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
        XCTAssertTrue(model.feed("t-pantry").hasOlder)
        model.loadOlder("t-pantry")
        XCTAssertTrue(model.feed("t-pantry").loadingOlder)
        model.loadOlder("t-pantry")
        let first = await wait { model.state.messages["t-pantry"]?.count == held + 50 }
        XCTAssertTrue(first, "a page of 50 older messages joined the chat")
        XCTAssertEqual(MockSocket.olderRequests.count, 1, "one request while one is on its way")
        XCTAssertFalse(model.feed("t-pantry").loadingOlder)
        XCTAssertTrue(model.feed("t-pantry").hasOlder)
        XCTAssertEqual(model.feed("t-pantry").messages, model.state.messages["t-pantry"])
        model.loadOlder("t-pantry")
        let rest = await wait { model.state.messages["t-pantry"]?.count == held + 70 }
        XCTAssertTrue(rest)
        XCTAssertEqual(MockSocket.olderRequests.last?["before"].string, model.state.messages["t-pantry"]?[20].id)
        XCTAssertFalse(model.feed("t-pantry").hasOlder, "the server holds no more")
        let ids = model.state.messages["t-pantry"]!.map { UInt64($0.id) ?? 0 }
        XCTAssertEqual(ids, ids.sorted())
    }

    /// The pantry chat on screen, holding none of its messages while Vendetta has them, its page held back.
    @MainActor
    final class OpenedEmpty {
        let model: AppModel
        private let window: UIWindow

        init(_ model: AppModel) throws {
            self.model = model
            window = UIWindow(windowScene: try XCTUnwrap(UIApplication.shared.connectedScenes.lazy.compactMap { $0 as? UIWindowScene }.first))
            window.frame = CGRect(x: 0, y: 0, width: 402, height: 800)
            window.rootViewController = UIHostingController(
                rootView: NavigationStack { ChatView(topic: "t-pantry") }.environment(model).environment(AudioPlayback()))
            window.makeKeyAndVisible()
        }

        func close() {
            window.rootViewController = nil
            window.isHidden = true
            MockSocket.unsent = []
            MockSocket.olderHeld = [:]
            MockSocket.olderRequests = []
            MockSocket.holdsOlder = false
            MockSocket.olderWaiting = []
        }

        private func list(_ view: UIView) -> ChatCollectionView? {
            view as? ChatCollectionView ?? view.subviews.lazy.compactMap(list).first
        }

        /// The chat's entries, by ID, with what those that are no message show.
        /// Reading them lays the window out, which the test's window waits for to redraw.
        var shown: [String: String] {
            window.layoutIfNeeded()
            let items = list(window)?.scroll?.items ?? []
            return Dictionary(items.map { item in
                if case .line(let line) = item.look { return (item.id, line) }
                return (item.id, "")
            }) { a, _ in a }
        }

        func answer() {
            let waiting = MockSocket.olderWaiting
            MockSocket.olderWaiting = []
            waiting.forEach { $0() }
        }
    }

    /// Opens it; `held` false: Vendetta turns out to hold no message of it either.
    func openedEmpty(paths: PathSource? = nil, held: Bool = true) async throws -> OpenedEmpty {
        MockSocket.unsent = ["t-pantry"]
        MockSocket.olderRequests = []
        MockSocket.holdsOlder = true
        let model = model(paths: paths)
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertNil(model.state.messages["t-pantry"])
        if !held { MockSocket.olderHeld["t-pantry"] = [] }
        let chat = try OpenedEmpty(model)
        let asked = await wait { !chat.shown.isEmpty && !MockSocket.olderWaiting.isEmpty }
        XCTAssertTrue(asked, "asked with no scroll: \(chat.shown)")
        XCTAssertEqual(MockSocket.olderRequests.map { $0["before"].string }, [""])
        XCTAssertEqual(chat.shown, ["~empty": "loading"])
        return chat
    }

    /// Nothing scrolls in a chat without a row: it asks as it opens, and never reads as empty meanwhile.
    func testAChatHoldingNoneOfItsMessagesAsksForThemAsItOpens() async throws {
        let chat = try await openedEmpty()
        defer { chat.close() }
        chat.answer()
        let read = await wait { chat.shown.values.filter(\.isEmpty).count == 2 }
        XCTAssertTrue(read, "its two messages: \(chat.shown)")
        XCTAssertNil(chat.shown["~empty"])
        XCTAssertEqual(MockSocket.olderRequests.count, 1)
    }

    /// An answer with no messages changes none, and still ends the loading.
    func testAnEmptyAnswerShowsTheChatEmpty() async throws {
        let chat = try await openedEmpty(held: false)
        defer { chat.close() }
        chat.answer()
        let empty = await wait { chat.shown["~empty"]?.hasPrefix("none") == true }
        XCTAssertTrue(empty, "no messages yet: \(chat.shown)")
        XCTAssertEqual(MockSocket.olderRequests.count, 1)
    }

    /// The page asked for on a link that dropped never comes: the next link, resumed, asks again, once.
    func testALinkThatDropsWhileAChatAsksForItsMessagesAsksAgain() async throws {
        defer { MockSocket.resumes = false }
        let paths = FakePaths()
        let chat = try await openedEmpty(paths: paths)
        defer { chat.close() }
        MockSocket.olderWaiting = []
        MockSocket.resumes = true
        let (first, welcomes) = (try XCTUnwrap(MockSocket.live), MockSocket.welcomes)
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["en0"]))
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["pdp_ip0"]))
        // Without reading the screen: laying it out all the while holds the link up in isim.
        let back = await wait { MockSocket.live !== first && chat.model.isOnline }
        XCTAssertTrue(back)
        let again = await wait { !chat.shown.isEmpty && !MockSocket.olderWaiting.isEmpty }
        XCTAssertTrue(again, "asked on the new link: \(chat.shown)")
        XCTAssertEqual(MockSocket.welcomes, welcomes + 1, "resumed, not resynced")
        XCTAssertEqual(chat.shown, ["~empty": "loading"])
        chat.answer()
        let read = await wait { chat.shown.values.filter(\.isEmpty).count == 2 }
        XCTAssertTrue(read, "its two messages: \(chat.shown)")
        XCTAssertEqual(MockSocket.olderRequests.map { $0["before"].string }, ["", ""])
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
        XCTAssertFalse(model.feed("t-pantry").loadingOlder)
    }

    func testASendMadeOfflineWaitsAndGoesOnceConnected() async throws {
        let model = model()
        model.send(text: "while offline", topic: "t-running")
        let waits = await wait { model.state.messages["t-running"]?.last?.isHeld == true }
        XCTAssertTrue(waits)
        let client = model.state.messages["t-running"]?.last?.clientId
        model.start()
        let went = await wait { self.owned(model, client).first?.delivery == .accepted }
        XCTAssertTrue(went)
        XCTAssertEqual(owned(model, client).count, 1)
        XCTAssertEqual(sends(client).count, 1)
    }

    /// The owner's sends with this client ID that reached the mock, in order.
    func sends(_ client: String?) -> [JSON] { MockSocket.sends.filter { $0["client_id"].string == client } }

    /// The connection that serves this model, none between two.
    func connection(of model: AppModel) -> MockSocket? { (model.factory as? MockServer)?.live }

    func owned(_ model: AppModel, _ client: String?, in topic: String = "t-running") -> [Message] {
        model.state.messages[topic]?.filter { $0.from == .owner && $0.clientId == client } ?? []
    }

    /// The connection drops after Vendetta ran a send but before its answer:
    /// the app sends it again under the same ID on the next connection,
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
        XCTAssertNil(sends(client).first?["ago_ms"].number)
        XCTAssertNotNil(sends(client).last?["ago_ms"].number, "it says how long ago it first went")
        XCTAssertEqual(owned(model, client).count, 1)
        XCTAssertEqual(owned(model, client).first?.id, MockSocket.taken[client], "the message Vendetta made the first time")
        XCTAssertNil(owned(model, client).first?.error)
    }

    /// However often its connection drops, it goes on the next, and shows as on its way until then.
    func testASendGoesAtEachConnectionUntilItIsTaken() async throws {
        defer { MockSocket.cutSends = [] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.cutSends = [.unheard, .unheard]
        model.send(text: "cut twice", topic: "t-running")
        let client = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.text == "cut twice" }?.clientId)
        var failed = false
        let accepted = await wait {
            failed = failed || self.owned(model, client).first?.delivery == .failed
            return self.owned(model, client).first?.delivery == .accepted
        }
        XCTAssertTrue(accepted)
        XCTAssertFalse(failed)
        XCTAssertEqual(sends(client).count, 3)
        XCTAssertEqual(owned(model, client).count, 1)
        await model.session?.reconnect()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(sends(client).count, 3, "seen to have arrived, it goes no more")
    }

    /// It may be what ends them: after three it waits for the owner, those behind it go, and Send again goes once.
    func testASendThatEndsEachConnectionWaitsForTheOwnerAfterThree() async throws {
        defer { MockSocket.cutSends = [] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.cutSends = [.unheard, .unheard, .unheard]
        model.send(text: "too much", topic: "t-running")
        let client = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.text == "too much" }?.clientId)
        let failed = await wait { self.owned(model, client).first?.delivery == .failed }
        XCTAssertTrue(failed)
        XCTAssertEqual(owned(model, client).first?.error, ChatState.unconfirmed)
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(sends(client).count, 3)
        model.send(text: "after it", topic: "t-running")
        let next = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.text == "after it" }?.clientId)
        let went = await wait { self.owned(model, next).first?.delivery == .accepted }
        XCTAssertTrue(went)
        let message = try XCTUnwrap(owned(model, client).first)
        XCTAssertFalse(model.mayRunTwice(message), "its server knows when it first went")
        model.resend(message)
        let accepted = await wait { self.owned(model, client).first?.delivery == .accepted }
        XCTAssertTrue(accepted)
        XCTAssertEqual(sends(client).count, 4)
    }

    /// The app ends after Vendetta ran a send and before it heard so: the next launch sends it again, and it is there once.
    func testASendTheAppEndedBeforeItSawItArriveIsThereOnce() async throws {
        defer { MockSocket.cutSends = [] }
        let first = model()
        first.start()
        _ = await wait { first.isOnline && first.synced }
        MockSocket.cutSends = [.taken]
        first.send(text: "ended after it ran", topic: "t-running")
        let client = try XCTUnwrap(first.state.messages["t-running"]?.last { $0.text == "ended after it ran" }?.clientId)
        _ = await wait { self.sends(client).count == 1 }
        first.leave()
        let second = model()
        second.start()
        let known = await wait { self.sends(client).count == 2 && self.owned(second, client).first?.id == MockSocket.taken[client] }
        XCTAssertTrue(known)
        XCTAssertNotNil(sends(client).last?["ago_ms"].number)
        XCTAssertEqual(owned(second, client).count, 1)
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
        await model.session?.reconnect()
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
        // Release lead started Fix flaky tests, so it started muted: its messages
        // count unread nowhere, in its row or on the badge.
        XCTAssertEqual(model.state.topics["t-running"]?.muted, true)
        XCTAssertEqual(model.state.unread("t-running"), 0)
        let unmutedUnread = model.state.topics.values.filter { !$0.muted }.reduce(0) { $0 + model.state.unread($1.id) }
        XCTAssertEqual(model.state.totalUnread, unmutedUnread)
        await model.setMuted(topic: "t-running", false)
        let unmuted = await wait { model.state.topics["t-running"]?.muted == false }
        XCTAssertTrue(unmuted)
        XCTAssertGreaterThan(model.state.unread("t-running"), 0)
        XCTAssertEqual(model.state.totalUnread, unmutedUnread + model.state.unread("t-running"))
        // Every event brings the badge up to date: from the counts held, never by counting messages again.
        KitCalls.counting = true
        defer { KitCalls.counting = false }
        let before = KitCalls.count
        let badge = model.unreadCount
        XCTAssertEqual(KitCalls.count, before)
        KitCalls.counting = false
        XCTAssertEqual(badge, model.state.totalUnread)
        XCTAssertTrue(model.muting.isEmpty)
        await model.setMuted(topic: "t-coach", true)
        let muted = await wait { model.state.topics["t-coach"]?.muted == true }
        XCTAssertTrue(muted)
        XCTAssertEqual(model.unreadCount, model.state.totalUnread)
        await model.setMuted(topic: "t-coach", false)
        await model.setMuted(topic: "t-running", true)
    }

    /// Pins are the server's, the same on every device: pinning a chat lifts it
    /// to the top of its project; a project pins before another; a refusal
    /// puts back what was shown.
    func testPinsGoThroughTheServerAndARefusalPutsThemBack() async throws {
        MockSocket.pinned = Pins(projects: ["shop"])
        MockSocket.pinRefusal = nil
        defer {
            MockSocket.pinned = Pins()
            MockSocket.pinRefusal = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.pins, Pins(projects: ["shop"]))
        func vendetta() -> [TreeRow] {
            model.listing.tree().sections.first { $0.title == "vendetta" }?.rows ?? []
        }
        XCTAssertNotEqual(vendetta().first?.id, "t-docs")
        await model.setPinned(topic: "t-docs", true)
        XCTAssertEqual(model.pins.agents, ["t-docs"])
        // Exited, yet pinned: on top.
        XCTAssertEqual(vendetta().first?.id, "t-docs")
        XCTAssertEqual(vendetta().first?.pinned, true)
        XCTAssertEqual(MockSocket.pinned.agents, ["t-docs"])
        await model.setPinned(project: "vendetta", true, before: "shop")
        XCTAssertEqual(model.pins.projects, ["vendetta", "shop"])
        // Dragged last in the pinned projects.
        await model.movePinnedProject(model.pins.projects, from: [0], to: 2)
        XCTAssertEqual(model.pins.projects, ["shop", "vendetta"])
        XCTAssertEqual(MockSocket.pinned.projects, ["shop", "vendetta"])
        MockSocket.pinRefusal = "Pinning past 256 agents is refused"
        await model.setPinned(topic: "t-lead", true)
        XCTAssertEqual(model.pins.agents, ["t-docs"])
        XCTAssertEqual(model.toast?.text, "Pinning past 256 agents is refused")
        await model.setPinned(project: "shop", false)
        XCTAssertEqual(model.pins.projects, ["shop", "vendetta"])
        MockSocket.pinRefusal = nil
        await model.setPinned(topic: "t-docs", false)
        XCTAssertEqual(model.pins.agents, [])
        XCTAssertNotEqual(vendetta().first?.id, "t-docs")
    }

    /// The app shows the server's list as it comes, in an order no sort of
    /// its own would make: Chats last, a project of only an exited chat
    /// first, an exited chat above a running one, a member at the top; the
    /// project's page shows that section the same, and a `list` event's
    /// order replaces it whole.
    func testTheListShowsInTheServersOrderVerbatim() async throws {
        func row(_ topic: String, _ band: String, depth: Int = 0) -> JSON {
            ["topic": .string(topic), "depth": .number(Double(depth)), "band": .string(band)]
        }
        MockList.fixed = [
            "master": "t-master",
            "sections": [
                ["id": "g-legacy", "title": "legacy", "rows": [row("t-legacy", "exited")]],
                ["id": "g-mux", "title": "vendetta", "rows": [
                    row("t-docs", "live"), row("t-checklist", "live"), row("t-audit", "live", depth: 1), row("t-running", "live"),
                ]],
                ["id": "g-master", "title": "Chats", "rows": []],
            ],
        ]
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let order = ["# legacy", "t-legacy", "# vendetta", "t-docs", "t-checklist", " t-audit", "t-running", "# Chats"]
        XCTAssertEqual(model.listing.tree().written, order)
        XCTAssertEqual(model.listing.tree().master?.id, "t-master")
        XCTAssertEqual(model.listing.home().written, order)
        XCTAssertEqual(
            model.listing.tree(project: "vendetta").written, ["# vendetta", "t-docs", "t-checklist", " t-audit", "t-running"])
        // Hiding exited chats drops their rows in place, but one with unread
        // replies, as Docs pass has; every section stays.
        XCTAssertEqual(
            model.listing.tree(exited: false).written, ["# legacy", "# vendetta", "t-docs", "t-checklist", " t-audit", "t-running", "# Chats"])
        MockList.fixed = ["master": "t-master", "sections": [["id": "g-mux", "title": "vendetta", "rows": [row("t-running", "live"), row("t-docs", "exited")]]]]
        MockSocket.live?.pushList()
        let moved = await wait { model.listing.tree().written == ["# vendetta", "t-running", "t-docs"] }
        XCTAssertTrue(moved, "\(model.listing.tree().written)")
    }

    /// A manual reorder shows at once and stays: the server's list, sent
    /// before its reply, has the rows where the owner put them.
    func testAReorderShowsAtOnceAndTheServersListKeepsIt() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        func vendetta() -> [String] {
            model.listing.tree().sections.first { $0.title == "vendetta" }?.rows.map(\.id) ?? []
        }
        let rows = try XCTUnwrap(model.listing.tree().sections.first { $0.title == "vendetta" }?.rows)
        let lines = rows.flatMap { $0.lines(folded: FoldedTeams()) }
        let run = try XCTUnwrap(lines.indices.map { TreeSection.siblings(lines, at: $0) }.first { $0.count > 2 })
        let moved = Array(run.reversed())
        let others = vendetta().filter { !run.contains($0) }
        await model.reorderAgents(moved)
        XCTAssertEqual(vendetta().filter(run.contains), moved)
        XCTAssertEqual(vendetta().filter { !run.contains($0) }, others, "nothing else moved")
        XCTAssertNil(model.toast)
        XCTAssertEqual(Listing(model.state).list, model.listing.list, "the server's own list, nothing held")
    }

    /// A dragged row lands before a sibling on its top half and after it on its bottom half;
    /// beside itself, beside a row that is not its sibling (its own member), or where it already
    /// is, it does not move.
    func testADraggedRowLandsOnlyAmongItsSiblings() {
        let drag = RowDrag(id: "lead", siblings: ["a", "lead", "b", "c"])
        XCTAssertEqual(drag.order(dropping: "c", .after), ["a", "b", "c", "lead"])
        XCTAssertEqual(drag.order(dropping: "a", .before), ["lead", "a", "b", "c"])
        XCTAssertEqual(drag.order(dropping: "c", .before), ["a", "b", "lead", "c"])
        XCTAssertNil(drag.order(dropping: "b", .before), "where it already is")
        XCTAssertNil(drag.order(dropping: "a", .after), "where it already is")
        XCTAssertNil(drag.order(dropping: "lead", .after), "beside itself")
        XCTAssertNil(drag.order(dropping: "member", .after), "among its own members")
        XCTAssertFalse(drag.takes("member"))
        XCTAssertTrue(drag.takes("b"))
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
        // A chat the message's refs do not name, by its conversation's hash.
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
        // One written before links read the same everywhere: the server finds its chat.
        model.toast = nil
        await model.openReference(try XCTUnwrap(Reference.named(hash: MockSocket.oldHash("t-coach"))))
        XCTAssertEqual(model.path, [.topic("t-coach")])
        XCTAssertNil(model.toast)
        model.show(.topic("t-running"))
        // A deleted conversation says it was; one the server cannot find is never called gone.
        MockSocket.deletedTopics.insert("t-gone")
        defer { MockSocket.deletedTopics.remove("t-gone") }
        await model.openReference(try XCTUnwrap(Reference.named(hash: MockSocket.conversationHash("t-gone"))))
        XCTAssertEqual(model.toast?.text, "That conversation was deleted")
        model.toast = nil
        await model.openReference(try XCTUnwrap(Reference.named(hash: String(repeating: "ab", count: 16))))
        XCTAssertEqual(model.path, [.topic("t-running")])
        XCTAssertEqual(model.toast?.text, "Vendetta can't find that conversation")
        // An older server refuses to look: said in its words at once, not asked again.
        MockSocket.unsupported = ["conversation"]
        defer { MockSocket.unsupported = [] }
        let began = Date()
        await model.openReference(try XCTUnwrap(Reference.named(hash: MockSocket.oldHash("t-coach"))))
        XCTAssertEqual(model.path, [.topic("t-running")])
        XCTAssertEqual(model.toast?.text, "Unsupported agent action")
        XCTAssertLessThan(Date().timeIntervalSince(began), 20)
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
        // Deploy waits on approval: the mock refuses its voice notes.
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

    func testAVoiceNoteThatWaitsSurvivesARelaunchAndAClearedCacheAndGoes() async throws {
        let first = model()
        first.send(text: "", topic: "t-running", attachments: [voiceNote()])
        let waits = await wait { first.state.messages["t-running"]?.last?.isHeld == true }
        XCTAssertTrue(waits)
        first.flush()
        // The system clears the caches while the app is gone.
        try FileManager.default.removeItem(at: directory.appendingPathComponent("blobs"))
        let second = model()
        let note = try XCTUnwrap(second.state.messages["t-running"]?.last)
        XCTAssertEqual(note.kind, .voice)
        XCTAssertTrue(note.isHeld)
        let local = try XCTUnwrap(note.blobs.first?.id)
        XCTAssertNotNil(second.blobs.url(local), "its audio is kept until sent or discarded")
        second.start()
        let sent = await wait {
            second.state.messages["t-running"]?.contains { $0.kind == .voice && $0.from == .owner && $0.delivery == .accepted } == true
        }
        XCTAssertTrue(sent)
        let voices = second.state.messages["t-running"]?.filter { $0.from == .owner && $0.kind == .voice && $0.history != true } ?? []
        XCTAssertEqual(voices.count, 1, "sent once, in its place")
        let blob = try XCTUnwrap(voices.first?.blobs.first?.id)
        XCTAssertEqual(try Data(contentsOf: XCTUnwrap(second.blobs.url(blob))), voiceNote().data, "shown from this device's copy")
        XCTAssertNil(second.blobs.url(local), "the kept copy goes once Vendetta has it")
        let kept = try FileManager.default.contentsOfDirectory(atPath: directory.appendingPathComponent("kept").path)
        XCTAssertEqual(kept, [])
    }

    func testCancellingAVoiceNoteThatWaitsLetsGoOfItsAudio() async throws {
        let model = model()
        model.send(text: "", topic: "t-running", attachments: [voiceNote()])
        _ = await wait { model.state.messages["t-running"]?.last?.isHeld == true }
        let note = try XCTUnwrap(model.state.messages["t-running"]?.last)
        let local = try XCTUnwrap(note.blobs.first?.id)
        XCTAssertNotNil(model.blobs.url(local))
        model.discard(note)
        XCTAssertNil(model.blobs.url(local))
        XCTAssertFalse(model.state.messages["t-running"]?.contains { $0.clientId == note.clientId } ?? false)
    }

    /// An earlier version kept no `send` of it.
    func testASendAnEarlierVersionLeftUnansweredWaitsAsUnconfirmed() throws {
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
        let settled = try XCTUnwrap(Approvals.card(approvals[0]))
        XCTAssertEqual(settled.outcome, "Allowed · runs once")
        XCTAssertEqual(settled.title, "List all call/request sites and topics")
        // Sixteen lines fold to twelve, and the fold says how many it hides.
        XCTAssertEqual(ApprovalCode.lines(try XCTUnwrap(settled.code)) - ApprovalCode.lines(try XCTUnwrap(settled.codeFolded)), 4)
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

    /// Each subagent's dialog has a card naming it, answered on its own while the others stay open.
    func testSubagentsApprovalsAreEachAnsweredOnTheirOwn() async throws {
        MockSocket.openApproval = "subagents"
        defer { MockSocket.openApproval = nil; MockSocket.approvalDecisions["review"] = nil }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        func open() -> [Message] {
            (model.state.messages["t-approval"] ?? []).filter { $0.approval != nil && $0.approval?.decision == nil }
        }
        XCTAssertEqual(open().map { Approvals.card($0)?.agent }, [nil, "Release notes review", "Link check"])
        XCTAssertTrue(open().allSatisfy { !$0.buttons.isEmpty && Approvals.card($0)?.note == nil })
        let review = open()[1]
        model.press(try XCTUnwrap(review.buttons.flatMap { $0 }.first { $0.text == "Allow once" }), on: review)
        let answered = await wait { model.state.find("t-approval", id: review.id)?.approval?.decision == .allowed }
        XCTAssertTrue(answered)
        XCTAssertEqual(open().map { Approvals.card($0)?.agent }, [nil, "Link check"])
    }

    /// A dialog only the terminal answers says who asks and what for, takes no answer here, and needs no banner over the chat.
    func testAnApprovalOfTheTerminalsIsToldAndNeverAnsweredHere() async throws {
        MockSocket.openApproval = "terminal"
        defer { MockSocket.openApproval = nil }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let chat = model.state.messages["t-approval"] ?? []
        let open = try XCTUnwrap(chat.last { $0.approval != nil })
        let card = try XCTUnwrap(Approvals.card(open))
        XCTAssertEqual(card.agent, "Release notes review")
        XCTAssertEqual(card.code, "mkdir -p notes && ls notes")
        XCTAssertTrue(card.note?.hasPrefix("Answer it in the agent's terminal.") == true)
        XCTAssertTrue(open.buttons.isEmpty)
        XCTAssertTrue(Approvals.told(in: chat, answers: { _ in false }))
        // Without it nothing in the chat says what waits.
        XCTAssertFalse(Approvals.told(in: chat.filter { $0.id != open.id }, answers: { _ in true }))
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
        // Its new state comes as an event of its own.
        let running = await wait { model.state.topics["t-question"]?.state == .running }
        XCTAssertTrue(running)
        // Every menu stays, resolved, and folds into one thread before the answer.
        let messages = model.state.messages["t-question"] ?? []
        XCTAssertTrue(menus(model).allSatisfy { $0.isResolvedQuestion && $0.question?.resolved == true && $0.buttons.isEmpty })
        let drawn = model.rows("t-question", RowsOptions(rows: 1000, showThinking: true, showToolCalls: true))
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
        // The server has it before the card that shows it arrives.
        let shown = await wait { self.menus(model).last.flatMap(QuestionCard.init(message:))?.extras == ["Note: Only what the dashboard shows"] }
        XCTAssertTrue(shown)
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
        let drawn = model.rows("t-question", RowsOptions(rows: 1000, showThinking: true, showToolCalls: true))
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
        // Command mode offers its options, as for any question picked at once.
        XCTAssertEqual(
            model.state.priorityCards().first { $0.message == menu.id }?.options.map(\.text),
            ["How does this work?", "Turn them on", "Not now"])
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
        let drawn = model.rows("t-dialog", RowsOptions(rows: 1000, showThinking: true, showToolCalls: true))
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

    /// Vendetta restarted while messages waited (issue 879): one it still follows by its ID stays
    /// queued, with Cancel; one nobody follows counts no more, and never shows as read.
    func testARestartLeavesQueuedOnlyWhatStillWaits() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let socket = try XCTUnwrap(connection(of: model))
        let ids = ["8790000000000000001", "8790000000000000002"]
        let queued = { ids.filter { id in model.feed("t-coach").cards?.cards.contains { $0.id == id } == true } }
        for id in ids {
            let message: JSON = [
                "id": .string(id), "topic": "t-coach", "from": "owner", "ts": .number(MockSocket.base), "kind": "text",
                "format": "plain", "text": .string("waits \(id)"), "outcome": "accepted", "receipt": "waiting", "cancellable": true,
            ]
            socket.event(["type": "message", "message": message])
        }
        let both = await wait { queued() == ids }
        XCTAssertTrue(both)
        guard case .object(var snapshot) = socket.snapshot() else { return XCTFail("a snapshot") }
        snapshot["epoch"] = "restarted"
        snapshot["waiting"] = [["topic": "t-coach", "id": .string(ids[0]), "receipt": "waiting", "cancellable": true]]
        socket.push(.object(snapshot))
        let one = await wait { queued() == [ids[0]] }
        XCTAssertTrue(one)
        XCTAssertTrue(model.canCancel(try XCTUnwrap(model.state.find("t-coach", id: ids[0]))))
        let forgotten = try XCTUnwrap(model.state.find("t-coach", id: ids[1]), "it stays in the chat")
        XCTAssertNil(forgotten.receipt)
        XCTAssertFalse(model.canCancel(forgotten))
        // A press from a card still on screen: nobody follows the other either, and its card goes.
        socket.event(["type": "buttons_cleared", "topic": "t-coach", "id": .string(ids[0])])
        let none = await wait { queued().isEmpty }
        XCTAssertTrue(none)
        XCTAssertNil(model.state.find("t-coach", id: ids[0])?.receipt)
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
        // Without a terminal every agent takes it, whatever its harness does in one.
        let told = try XCTUnwrap(MockSocket().snapshot()["topics"].array?.first { $0["id"].string == "t-checklist" })
        guard case .object(var kept) = told else { return XCTFail("the chat is no object") }
        kept["headless"] = true
        model.change { $0.applying(["type": "topic", "seq": .number(Double($0.seq + 1)), "topic": .object(kept)]).changes }
        XCTAssertTrue(model.canSendNow(held))
        kept["headless"] = false
        model.change { $0.applying(["type": "topic", "seq": .number(Double($0.seq + 1)), "topic": .object(kept)]).changes }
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
        let drawn = model.rows("t-question", RowsOptions(rows: 1000, showThinking: true, showToolCalls: true))
        XCTAssertEqual(drawn.threads[receipt.id]?.ending, .cancelled)
    }

    func testCreateOpensTheNewChatAtOnceWithItsFirstMessageWaitingUntilItIsReady() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.startScale = nil
            MockSocket.startScenario = nil
        }
        // Each phase holds until the test plays the next.
        MockSocket.startScale = 0.05
        MockSocket.startScenario = "starting"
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
        // What is written while it starts waits on this iPhone, and says so.
        model.send(text: "Also check the docs", topic: id)
        let waits = await wait { model.feed(id).cards?.cards.contains { $0.text == "Also check the docs" && $0.waits == .device } == true }
        XCTAssertTrue(waits)
        // It needs the owner in its terminal, then becomes ready, the message read.
        try XCTUnwrap(MockSocket.live).playStart(id, MockSocket.steps("needs_you", manager: false))
        let asked = await wait { model.state.topics[id]?.startView()?.phase == "needs_you" }
        XCTAssertTrue(asked)
        XCTAssertEqual(model.state.topics[id]?.startView()?.detail, MockSocket.trustReason)
        // Open terminal reads it while it starts: the dialog it waits on, in the sheet, not the chat.
        model.inspect(topic: id)
        let read = await wait { model.inspection?.reply?.text.contains("Do you trust the files") == true }
        XCTAssertTrue(read, "\(String(describing: model.inspection))")
        // Typed, it does the same; neither it nor the screen is ever in the chat.
        model.inspection = nil
        model.send(text: " /read ", topic: id)
        let again = await wait { model.inspection?.reply != nil }
        XCTAssertTrue(again)
        XCTAssertFalse(model.state.messages[id]?.contains { $0.text.contains("/read") || $0.text.hasPrefix(AppModel.terminalPrefix) } ?? false)
        model.inspection = nil
        try XCTUnwrap(MockSocket.live).playStart(id, [MockSocket.StartStep(after: 0, phase: "ready")])
        MockSocket.startScale = 60  // Its first turn outlasts the test.
        let ready = await wait(10) { model.state.topics[id]?.start == nil && model.state.topics[id]?.state == .running }
        XCTAssertTrue(ready)
        let taken = await wait { model.state.messages[id]?.first { $0.from == .owner }?.receipt == .read }
        XCTAssertTrue(taken)
    }

    func testAFailedStartRetriesInTheSameChatAndSendsWaitMeanwhile() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.startScale = nil
            MockSocket.startScenario = nil
        }
        // Each phase holds until the test plays the next.
        MockSocket.startScale = 0.05
        MockSocket.startScenario = "starting"
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let project = ProjectSession(name: "shop", cwd: "/home/me/projects/shop")
        let started = await model.startAgent(in: project, provider: nil, prompt: "Fix the failing test")
        XCTAssertTrue(started)
        guard case .topic(let id?) = model.path.last else { return XCTFail("the chat did not open") }
        let alone = Self.drawn(WorkEdge(topic: id).environment(model)).height
        model.send(text: "Then run the suite", topic: id)
        // What waits stands under the start, over a call too.
        let waits = await wait { model.feed(id).cards != nil }
        XCTAssertTrue(waits)
        XCTAssertGreaterThan(Self.drawn(WorkEdge(topic: id).environment(model)).height, alone + 30)
        XCTAssertGreaterThan(Self.drawn(WorkEdge(topic: id, alone: true).environment(model)).height, alone + 30)
        try XCTUnwrap(MockSocket.live).playStart(id, MockSocket.steps("failed", manager: false))
        let failed = await wait { model.state.topics[id]?.startView()?.failed == true }
        XCTAssertTrue(failed)
        let view = try XCTUnwrap(model.state.topics[id]?.startView())
        XCTAssertEqual(view.title, "The agent didn't start")
        XCTAssertEqual(view.detail, MockSocket.exitedReason)
        XCTAssertTrue(view.retry)
        XCTAssertEqual(model.state.topics[id]?.state, .exited)
        XCTAssertEqual(model.state.messages[id]?.first { $0.from == .owner }?.receipt, .waiting, "it waits for the retry")
        MockSocket.startScale = 60
        await model.retryStart(topic: id)
        XCTAssertNil(model.toast)
        XCTAssertEqual(model.state.topics[id]?.startView()?.phase, "launching")
        MockSocket.startScale = 0.05
        try XCTUnwrap(MockSocket.live).playStart(id, MockSocket.steps("retried", manager: false))
        let ready = await wait(10) { model.state.topics[id]?.start == nil }
        XCTAssertTrue(ready)
        // It goes by itself once the agent is ready.
        let went = await wait(10) { model.state.messages[id]?.contains { $0.text == "Then run the suite" && $0.delivery != .sending } == true }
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
        let menu = ChatAction.menu(for: try XCTUnwrap(model.state.topics[id]), interrupt: true)
        XCTAssertTrue(menu.joined().contains(.delete))
        XCTAssertFalse(menu.joined().contains(.stop))
        model.setDraft("typed there", for: id)
        let deleted = await model.delete([.chat(id, title: "New agent")])
        // Its message box closes with the words still in it.
        model.setDraft("typed there", for: id)
        XCTAssertEqual(model.draft(id), "", "what was typed went with the chat")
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

    /// A manager's request goes with its files, and the chat shows them.
    func testAManagersRequestCarriesItsFiles() async throws {
        defer {
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.lastCreate = nil
            MockSocket.firstMessages = [:]
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let plan = OutgoingAttachment(kind: .document, mime: "text/plain", data: Data("Plan".utf8), fileName: "plan.txt")
        let project = ProjectSession(name: "vendetta", cwd: "/home/me/projects/vendetta")
        let started = await model.startAgent(in: project, provider: nil, manager: true, task: "Ship it", attachments: [plan])
        XCTAssertTrue(started)
        let sent = try XCTUnwrap(MockSocket.lastCreate)
        XCTAssertEqual(sent["task"].string, "Ship it")
        XCTAssertNil(sent["prompt"].string)
        XCTAssertEqual(sent["attachments"].array?.first?["file_name"].string, "plan.txt")
        guard case .topic(let id?) = model.path.last else { return XCTFail("the chat did not open") }
        let shown = await wait { model.state.latest(id)?.text == "Ship it" }
        XCTAssertTrue(shown)
    }

    /// A file opened in Vendetta is kept on disk until its form is done with it: the app may end first.
    func testAnOpenedFileIsKeptUntilItsFormIsDone() async throws {
        let model = model()
        let queue = ShareQueue(root: directory.appendingPathComponent("Share"))
        let notes = directory.appendingPathComponent("notes.txt")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try Data("Plan".utf8).write(to: notes)
        model.receiveShared(notes, queue: queue)
        let shared = await wait { model.shared != nil && model.preparing == 0 }
        XCTAssertTrue(shared)
        XCTAssertEqual(model.shared?.map(\.fileName), ["notes.txt"])
        XCTAssertEqual(model.sharedTaken.count, 1)
        // As the next launch finds it, had this one ended.
        queue.restore()
        let kept = try XCTUnwrap(queue.pendingShares().first)
        XCTAssertEqual(kept.files.map(\.name), ["notes.txt"])
        XCTAssertEqual(kept.target, .newChat(project: nil))
    }

    /// A form takes what one message has room for; the rest waits for the next.
    func testWhatAMessageHasNoRoomForWaits() {
        let model = model()
        func file(_ index: Int) -> OutgoingAttachment {
            OutgoingAttachment(kind: .document, mime: "text/plain", data: Data("x".utf8), fileName: "\(index).txt")
        }
        model.shared = (0..<12).map(file)
        XCTAssertEqual(model.takeShared(room: 9, bytes: 0).map(\.fileName), (0..<9).map { "\($0).txt" })
        XCTAssertEqual(model.shared?.count, 3)
        XCTAssertEqual(model.takeShared(room: 0, bytes: 0), [])
        XCTAssertEqual(model.takeShared(room: 10, bytes: 0).count, 3)
        XCTAssertNil(model.shared)
    }

    /// A link that waits for the server goes before what was shared, whose form comes once the link opened its
    /// screen or gave up.
    func testWhatIsSharedWaitsForALinkThatWaits() async throws {
        let limit = AppModel.pushWaitLimit
        defer { AppModel.pushWaitLimit = limit }
        for (topic, waits, path) in [("t-coach", limit, [Route.topic("t-coach")]), ("t-nowhere", 200_000_000, [])] {
            AppModel.pushWaitLimit = waits
            let model = model()
            model.openPush(["topic": topic, "message": "1"])
            model.shared = []
            model.openShared()
            XCTAssertNil(model.newAgentAsk, topic)
            XCTAssertNotNil(model.pendingPush, topic)
            model.start()
            let asked = await wait { model.newAgentAsk != nil }
            XCTAssertTrue(asked, topic)
            XCTAssertNil(model.pendingPush, topic)
            XCTAssertEqual(model.path, path, topic)
        }
        AppModel.pushWaitLimit = limit
        let model = model()
        model.openVoice(topic: nil)
        model.shared = []
        model.forms.letStanding()
        model.openShared()
        XCTAssertNil(model.newAgentAsk)
        model.forgetAsked()
        let asked = await wait { model.newAgentAsk != nil }
        XCTAssertTrue(asked)
    }

    /// A push tapped while a sheet closes for the form of what was shared still opens its chat, and then the form comes.
    func testAPushTappedAsASheetClosesForWhatIsSharedGoesFirst() async throws {
        let model = model()
        model.openSearch()
        model.shared = []
        model.openShared()
        model.openPush(["topic": "t-coach", "message": "1"])
        let closed = await wait { !model.forms.moving }
        XCTAssertTrue(closed)
        XCTAssertNil(model.newAgentAsk)
        model.start()
        let asked = await wait { model.newAgentAsk != nil }
        XCTAssertTrue(asked)
        XCTAssertEqual(model.path, [.topic("t-coach")])
    }

    /// The form of what was shared never covers voice a link started: it comes once that ends.
    func testWhatIsSharedWaitsUntilALinksVoiceEnds() async throws {
        MockVoiceCall.on = true
        defer { MockVoiceCall.on = false }
        for topic in ["t-coach", nil] {
            let model = model()
            model.voiceTransports = [ElevenLabsModule(make: { (MockElevenLabsLine(), MockCallAudio()) })]
            model.shared = []
            model.openVoice(topic: topic)
            model.start()
            let talks = await wait { model.voiceCall != nil && !model.forms.moving }
            XCTAssertTrue(talks)
            try? await Task.sleep(for: .milliseconds(100))
            XCTAssertNil(model.newAgentAsk)
            model.endVoiceMode()
            let asked = await wait { model.newAgentAsk != nil }
            XCTAssertTrue(asked)
        }
    }

    /// What another app shares opens the new agent form, unless one is being filled in: that takes it.
    func testWhatIsSharedOpensAFormUnlessOneStands() async throws {
        let model = model()
        let form = UUID()
        model.forms.opened(form, FormDrafts.newAgent) { nil }
        model.shared = []
        model.sharedProject = "shop"
        model.openShared()
        XCTAssertNil(model.newAgentAsk)
        // One being sent takes nothing more, and nothing is lost.
        let going = model.forms.send(FormDrafts.newAgent)
        XCTAssertFalse(model.forms.takes(FormDrafts.newAgent))
        model.forms.settle(going, taken: true)
        model.openShared()
        XCTAssertEqual(model.newAgentAsk?.project, "shop")
        XCTAssertNotNil(model.shared)
        // However long that one takes to come up, it is not closed for another.
        model.forms.closed(form)
        model.forms.letStanding()
        let closings = model.coverings
        model.openShared()
        XCTAssertEqual(model.coverings, closings)
    }

    /// New agent in team: `in_team` names the manager's chat, and the new chat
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
        // Left out, what the form shows; an effort the provider lacks is not sent, and refused if it were.
        _ = await model.startAgent(in: project, provider: nil)
        XCTAssertEqual(MockSocket.lastCreate?["model"].string, "claude-opus-5-5")
        XCTAssertEqual(MockSocket.lastCreate?["effort"].string, "medium")
        _ = await model.startAgent(in: project, provider: "opencode", pick: LaunchPick(effort: "high"))
        XCTAssertEqual(MockSocket.lastCreate?["provider"].string, "opencode")
        XCTAssertNil(MockSocket.lastCreate?["effort"].string)
        let refused = await model.startAgent(["provider": "opencode", "project": "shop", "effort": "high"])
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.isError, true)
        // A manager runs on its choices too.
        _ = await model.startAgent(in: project, provider: nil, pick: LaunchPick(model: "opus"), manager: true)
        XCTAssertEqual(MockSocket.lastCreate?["manager"], true)
        XCTAssertEqual(MockSocket.lastCreate?["model"].string, "opus")
    }

    /// An untouched start names what the form showed as `shown`. A harness that only now runs says what it
    /// starts with, so the options are asked again.
    func testANewAgentShowsWhatItStartsWithAndAsksAgainOnceAHarnessRuns() async throws {
        let options = MockSocket.launchOptions
        addTeardownBlock { @MainActor in
            MockSocket.launchOptions = options
            MockSocket.created = []
            MockSocket.lastCreate = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced && model.launchOptions != nil }
        await model.refreshProjects()
        var form = NewAgentForm(opened: "vendetta")
        form.know(model.newAgentKnown)
        XCTAssertEqual(form.models(try XCTUnwrap(form.choices))?.value, "Opus 5.5")
        XCTAssertEqual(form.efforts()?.value, "medium")
        _ = await model.startAgent(form.create)
        XCTAssertEqual(MockSocket.lastCreate?["model"], "claude-opus-5-5")
        XCTAssertEqual(MockSocket.lastCreate?["effort"], "medium")

        form.pick(provider: "codex")
        XCTAssertEqual(form.models(try XCTUnwrap(form.choices))?.value, "GPT-5.5")
        func list(codexRuns: Bool) -> JSON {
            .array((MockSocket.harnesses.array ?? []).map { harness in
                guard harness["id"].string == "codex", case .object(var fields) = harness else { return harness }
                fields["running"] = .bool(codexRuns)
                return .object(fields)
            })
        }
        let socket = try XCTUnwrap((model.factory as? MockServer)?.live)
        socket.push(["type": "harnesses", "harnesses": list(codexRuns: false)])
        let stopped = await wait { model.harnesses.harness("codex")?.running == false }
        XCTAssertTrue(stopped)
        guard case .object(var said) = options, case .object(var places)? = said["defaults"], case .object(var host)? = places["host"] else {
            return XCTFail("no defaults")
        }
        host["codex"] = [["model": "gpt-5.5-mini", "name": "GPT-5.5 mini", "effort": "low"]]
        places["host"] = .object(host)
        said["defaults"] = .object(places)
        MockSocket.launchOptions = .object(said)
        socket.push(["type": "harnesses", "harnesses": list(codexRuns: true)])
        let told = await wait {
            form.know(model.newAgentKnown)
            return form.choices.flatMap { form.models($0)?.value } == "GPT-5.5 mini"
        }
        XCTAssertTrue(told, form.choices.flatMap { form.models($0)?.value } ?? "")
        XCTAssertEqual(form.efforts()?.value, "low")
    }

    /// On a place with placement rules the form grays what it refuses and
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
        var form = NewAgentForm(opened: "shop")
        form.know(model.newAgentKnown)
        XCTAssertEqual(form.shown.harnesses.first { $0.id == "codex" }?.reason, "Codex stays off the GPU box")
        form.pick(provider: "codex")
        XCTAssertEqual(form.shown.provider, "")
        form.pick(provider: "omp")
        XCTAssertEqual(
            form.shown.logins.map(\.label),
            ["Claude on gpu-box", "Claude on the coordinator", "Codex on the coordinator", "omp's own login"])
        XCTAssertEqual(form.shown.logins.first?.reason, "The GPU box takes Claude only from the coordinator")
        XCTAssertEqual(form.takenLogin?.label, "Claude on the coordinator")
        form.pick(login: "codex=coordinator")
        XCTAssertEqual(form.choices?.models.map(\.id), ["openai-codex/gpt-5.5"])

        let started = await model.startAgent(form.create)
        XCTAssertTrue(started)
        XCTAssertEqual(MockSocket.lastCreate?["login"], ["provider": "codex", "source": "coordinator"])
        var args = form.create
        args["login"] = ["provider": "claude", "source": "own"]
        let refused = await model.startAgent(args)
        XCTAssertFalse(refused)
        XCTAssertEqual(
            model.toast?.text,
            "omp's own Claude login may not be used on gpu-box: The GPU box takes Claude only from the coordinator")
        args["login"] = nil
        args["provider"] = "codex"
        let denied = await model.startAgent(args)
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
        XCTAssertEqual(MockSocket.lastCreate?["place"].string, "gpu-box", "the place shown is named, the default too")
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

    /// With several computers an agent starts on Auto, which names no login, until the owner
    /// sets the project's computer; Auto again ends that.
    func testANewAgentStartsOnAutoUntilTheProjectHasAPlace() async throws {
        let saved = MockSocket.records
        MockSocket.autoPlaces = true
        defer {
            MockSocket.autoPlaces = false
            MockSocket.records = saved
            MockSocket.created = []
            MockSocket.newGroups = [:]
            MockSocket.lastCreate = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjects()
        func shop() throws -> ProjectSession { try XCTUnwrap(model.projects.first { $0.name == "shop" }) }
        XCTAssertEqual(try shop().defaultPlace, "auto")
        XCTAssertEqual(try shop().placeViews.first?.name, "Auto")
        let started = await model.startAgent(in: try shop(), provider: nil)
        XCTAssertTrue(started)
        XCTAssertEqual(MockSocket.lastCreate?["place"].string, "auto")
        XCTAssertNil(MockSocket.lastCreate?["login"].object)
        let set = await model.setProject(try shop(), defaultPlace: "host")
        XCTAssertTrue(set)
        XCTAssertEqual(try shop().defaultPlace, "host")
        XCTAssertEqual(try shop().placeViews.first?.name, "Auto", "still offered")
        let back = await model.setProject(try shop(), defaultPlace: "auto")
        XCTAssertTrue(back)
        XCTAssertEqual(try shop().defaultPlace, "auto")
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
        // Ordered once when they arrive, for the calendar to draw without the kit.
        XCTAssertEqual(model.tasksOrdered.map(\.id), model.tasks?.ordered(at: Date()).map(\.id))
        model.tasks = nil
        XCTAssertTrue(model.tasksOrdered.isEmpty)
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
        XCTAssertTrue(ChatAction.menu(for: gone, interrupt: false).joined().contains(.delete))
        XCTAssertTrue(deletesIn(gone.deletesMs)?.hasPrefix("Deletes in") == true)
        // Another chat's Stop ends it at once, as before.
        await model.stop(topic: "t-running")
        let ended = await wait { model.state.topics["t-running"]?.state == .exited }
        XCTAssertTrue(ended)
        XCTAssertNil(model.state.topics["t-running"]?.stoppingMs)
    }

    /// A chat the message log has nothing of says why, beside the messages it has, and nothing once it is there.
    func testAChatTheLogLacksSaysWhy() async throws {
        defer {
            MockSocket.historyLacks = [:]
            MockSocket.historyKept = 0
        }
        MockSocket.historyLacks = ["t-docs": "unsaved", "t-pantry": "away"]
        MockSocket.historyKept = 1
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.state.topics["t-docs"]?.whyLacks, "This chat's history isn't saved yet")
        let away = try XCTUnwrap(model.state.topics["t-pantry"])
        XCTAssertEqual(away.whyLacks, "This chat's history can't be known while \(away.worker?.name ?? "its computer") is away")
        XCTAssertEqual(model.feed("t-pantry").messages.map(\.text), ["Rice, olive oil, and coffee are running low."])
        XCTAssertNil(model.state.topics["t-running"]?.whyLacks)
    }

    /// A chat deleted while its computer is off stays, says what it waits for, and is taken back.
    func testADeletionWaitsForItsComputerAndIsTakenBack() async throws {
        addTeardownBlock { @MainActor in
            MockFleet.vmLinked = true
            MockSocket.deletions = [:]
        }
        let model = await fleetModel()
        MockFleet.setVmLinked(false)
        let away = await wait { model.unreachableWorker(model.state.topics["t-coach"]) != nil }
        XCTAssertTrue(away)
        let menu = { () -> [ChatAction] in
            let topic = model.state.topics["t-coach"]
            return ChatAction.menu(for: topic!, interrupt: false, unreachable: true, hostAway: model.unreachableWorker(topic) != nil)
                .joined().map { $0 }
        }
        XCTAssertTrue(menu().contains(.delete))
        let title = model.state.displayName("t-coach")
        model.setDraft("typed there", for: "t-coach")
        let deleted = await model.delete([.chat("t-coach", title: title)])
        XCTAssertEqual(model.draft("t-coach"), "typed there", "the chat stays, and what was typed")
        XCTAssertTrue(deleted)
        XCTAssertEqual(model.toast?.text, "\(title) will be deleted when vm is back")
        XCTAssertEqual(model.toast?.isError, false)
        let waits = await wait { model.state.topics["t-coach"]?.deletion != nil }
        XCTAssertTrue(waits, "the chat stays")
        let note = try XCTUnwrap(model.state.topics["t-coach"]?.deletion)
        XCTAssertEqual([note.state, note.text, note.button], ["waits", "Will be deleted when vm is back", "Take back"])
        XCTAssertTrue(note.instead)
        XCTAssertTrue(menu().contains(.takeBack) && !menu().contains(.delete))
        let marked = await wait { model.feed("t-coach").look.mark == .deletes("Will be deleted when vm is back") }
        XCTAssertTrue(marked, "its row says so")

        await model.takeBackDeletion(topic: "t-coach")
        XCTAssertEqual(model.toast?.text, "\(title) stays")
        let back = await wait { model.state.topics["t-coach"]?.deletion == nil }
        XCTAssertTrue(back)
        XCTAssertTrue(model.takingBack.isEmpty)
    }

    /// One its computer kept says why over the message field, until OK.
    func testARefusedDeletionSaysWhyUntilOK() async throws {
        defer { MockSocket.deletions = [:] }
        MockSocket.deletions = ["t-docs": ["state": "refused", "computer": "mini", "reason": "It is kept; stop keeping it first"]]
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let note = try XCTUnwrap(model.state.topics["t-docs"]?.deletion)
        XCTAssertEqual(note.text, "Not deleted: it is kept; stop keeping it first")
        XCTAssertEqual(note.button, "OK")
        XCTAssertFalse(note.instead)
        model.toast = nil
        await model.takeBackDeletion(topic: "t-docs")
        XCTAssertNil(model.toast)
        let gone = await wait { model.state.topics["t-docs"]?.deletion == nil }
        XCTAssertTrue(gone)
    }

    /// Details → Host dropdown eligibility, unavailable host reasons, host status,
    /// confirmation wording, refusal decisions, and moving banner.
    func testMoveMenuEligibilityAndBanner() async throws {
        let workers = [
            WireWorkerAddress(id: "w1", name: "desk", os: "linux", icon: nil, run: nil, url: nil, state: .linked, needs_update: false, no_agents: nil),
            WireWorkerAddress(id: "w2", name: "mini", os: "macos", icon: nil, run: nil, url: nil, state: .linked, needs_update: false, no_agents: nil),
            WireWorkerAddress(id: "w3", name: "away", os: "linux", icon: nil, run: nil, url: nil, state: .unreachable, needs_update: false, no_agents: nil),
            WireWorkerAddress(id: "w4", name: "old", os: "linux", icon: nil, run: nil, url: nil, state: .unreachable, needs_update: true, no_agents: nil),
        ]
        let harnesses = [
            WireHarness(id: "claude", name: "Claude", logo: nil, capabilities: ["launch", "moves"], efforts: [], launchable: true, running: true),
            WireHarness(id: "plain", name: "Plain", logo: nil, capabilities: ["launch"], efforts: [], launchable: true, running: true),
        ]
        XCTAssertTrue(ChatMove.canMoveChat(
            workers: workers, harnesses: harnesses, provider: "claude", topicWorkerId: "w1", selfWorker: "w1",
            master: false, hasSandbox: false, declared: false, shared: false, starting: false, moveUnsupported: false, moving: false))
        XCTAssertFalse(ChatMove.canMoveChat(
            workers: workers, harnesses: harnesses, provider: "claude", topicWorkerId: "w1", selfWorker: "w1",
            master: true, hasSandbox: false, declared: false, shared: false, starting: false, moveUnsupported: false, moving: false))
        XCTAssertFalse(ChatMove.canMoveChat(
            workers: workers, harnesses: harnesses, provider: "plain", topicWorkerId: "w1", selfWorker: "w1",
            master: false, hasSandbox: false, declared: false, shared: false, starting: false, moveUnsupported: false, moving: false))

        let opts = ChatMove.hostOptions(
            workers: workers, topicWorkerId: "w1", selfWorker: "w1", movingTo: nil, projectId: nil, projectPlaces: nil)
        XCTAssertEqual(opts.map(\.name), ["desk", "mini", "away", "old"])
        XCTAssertTrue(opts[0].current)
        XCTAssertNil(opts[1].reason)
        XCTAssertEqual(opts[2].reason, "Offline")
        XCTAssertEqual(opts[3].reason, "Needs an update")

        XCTAssertEqual(ChatMove.hostStatus(state: "waiting", waiting: "turn"), "when this turn ends")
        XCTAssertEqual(ChatMove.hostStatus(state: "waiting", waiting: "background"), "when background work ends")
        XCTAssertEqual(ChatMove.hostStatus(state: "moving", waiting: nil), "Moving…")

        // Banner and refusal decisions.
        XCTAssertEqual(
            ChatMove.confirmSentence(to: "mini", inTurn: false),
            "Work that was not pushed and what runs in the background stay behind.")
        XCTAssertEqual(
            ChatMove.confirmSentence(to: "mini", inTurn: true),
            "Moves to mini when this turn ends. Move now stops this turn first. Work that was not pushed and what runs in the background stay behind.")
        let banner = ChatMove.banner(to: "mini", from: "desk", state: "moving", trouble: "mini is away")
        XCTAssertEqual(banner.title, "Moving to mini…")
        XCTAssertEqual(banner.trouble, "mini is away")
        XCTAssertEqual(banner.cancel, "Stay on desk")
        let waiting = ChatMove.banner(to: "mini", from: "desk", state: "waiting", waiting: "turn")
        XCTAssertEqual(waiting.title, "Moves to mini when this turn ends")
        let bg = ChatMove.banner(to: "mini", from: "desk", state: "waiting", waiting: "background")
        XCTAssertEqual(bg.title, "Moves to mini when background work ends")
        XCTAssertEqual(ChatMove.decide(reason: "copy_lacks", message: "lacks 1 file").kind, "confirmCopy")
        XCTAssertEqual(ChatMove.decide(reason: "project_unknown", message: "name it").kind, "pickProject")
    }

    func testRestartClearsAnOlderBuildAndAsksBeforeForcingABusyAgent() async throws {
        defer {
            MockSocket.restarted = [:]
            MockSocket.restartedHeadless = [:]
        }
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
        let menu = ChatAction.menu(for: stale, interrupt: false).joined()
        XCTAssertEqual(Array(menu.suffix(3)), [.restart, .stop, .delete])
        XCTAssertFalse(ChatAction.menu(for: try XCTUnwrap(model.state.topics["t-docs"]), interrupt: false)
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
        XCTAssertEqual(agentRefusalWords(message: "busy: It is in a turn."), "It is in a turn.")
        XCTAssertEqual(agentRefusalWords(message: "Offline. Nothing was sent."), "Offline. Nothing was sent.")
        // Switching between headless and a terminal sends headless: true / false through restart.
        XCTAssertTrue(model.feed("t-checklist").menu.sections(under: nil).joined().map(\.action).contains(.goHeadless))
        model.inspect(topic: "t-checklist")
        XCTAssertEqual(model.inspection?.topic, "t-checklist")
        let headlessAsks = await model.restart(topic: "t-checklist", headless: true)
        XCTAssertFalse(headlessAsks)
        XCTAssertEqual(MockSocket.restartedHeadless["t-checklist"], true)
        XCTAssertEqual(model.toast?.text.hasSuffix(" goes on headless"), true)
        // Without a terminal there is none to look at.
        let closed = await wait { model.inspection == nil }
        XCTAssertTrue(closed)
        let terminalAsks = await model.restart(topic: "t-checklist", headless: false)
        XCTAssertFalse(terminalAsks)
        XCTAssertEqual(MockSocket.restartedHeadless["t-checklist"], false)
        XCTAssertTrue(forceSwitchPrompt(headless: true).contains("without a terminal"))
        XCTAssertTrue(forceSwitchPrompt(headless: false).contains("in a terminal"))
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

    /// A project header's tap opens the project and unfolds it; on the open project it folds it.
    func testAProjectHeaderOpensAndUnfoldsThenFoldsTheOpenOne() {
        let folded = ProjectHeaderTap(project: "shop", open: .topic("t-coach"), collapsed: ["shop", "blog"])
        XCTAssertEqual(folded, ProjectHeaderTap(project: "shop", open: nil, collapsed: ["shop", "blog"]))
        XCTAssertTrue(folded.opens)
        XCTAssertEqual(folded.collapsed, ["blog"])
        let again = ProjectHeaderTap(project: "shop", open: .project("shop"), collapsed: folded.collapsed)
        XCTAssertFalse(again.opens, "the project is open already")
        XCTAssertEqual(again.collapsed, ["blog", "shop"])
        // Another project open beside it: this one opens, unfolded.
        let other = ProjectHeaderTap(project: "shop", open: .project("blog"), collapsed: ["shop"])
        XCTAssertTrue(other.opens)
        XCTAssertEqual(other.collapsed, [])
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
        // In the server's order: Checkout lead, then Holiday banner.
        XCTAssertEqual(store.team.map(\.id), ["t-checkout", "t-banner"])
        XCTAssertEqual(Set(store.team[0].team.map(\.id)), ["t-payments", "t-tax"])
        XCTAssertEqual(store.lines(folded: FoldedTeams()).map(\.depth), [0, 1, 2, 2, 1])
        XCTAssertEqual(store.lines(folded: FoldedTeams("t-checkout")).map(\.id), ["t-store", "t-store/t-checkout", "t-store/t-banner"])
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
        let rootUnread = model.state.isMarkable(nil) ? 1 : 0
        let expected = unread.count + rootUnread
        XCTAssertTrue(model.hasHomeUnreadChats)
        MockSocket.reads = []
        XCTAssertEqual(model.markAllRead(), expected)
        XCTAssertEqual(model.toast?.text, "Marked \(expected) chats as read")
        XCTAssertFalse(model.hasHomeUnreadChats)
        XCTAssertTrue(model.state.topics.keys.allSatisfy { model.state.unreadUpto($0) == nil })
        XCTAssertTrue(model.notices.items.allSatisfy { !$0.unread })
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
            "Deleted 1 of 2. Release notes was not deleted: It is working, asking, or waiting on an approval; wait for it, or interrupt it first.")
        let taxGone = await wait { model.state.topics["t-tax"] == nil }
        XCTAssertTrue(taxGone)
        XCTAssertNotNil(model.state.topics["t-notes"])
        // A history entry without a chat goes by its conversation.
        let tesla = try XCTUnwrap(model.history.first { $0.id == "h-4" })
        let entry = await model.delete([AgentDeletion(entry: tesla)])
        XCTAssertTrue(entry)
        XCTAssertFalse(model.history.contains { $0.id == "h-4" })
    }

    /// A deleted agent's turn may go on in another terminal: the toast says why, as Restart's does.
    func testDeleteSaysWhenItsTurnGoesOn() async throws {
        let seeded = (MockSocket.teams, MockSocket.deleted, MockSocket.deletedTopics)
        defer {
            (MockSocket.teams, MockSocket.deleted, MockSocket.deletedTopics) = seeded
            MockSocket.continues = [:]
        }
        MockSocket.continues = ["t-audit": "Its turn may go on.", "t-tax": "Its turn may go on."]
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshHistory()
        let deleted = await model.delete([.chat("t-audit", title: "Audit")])
        XCTAssertTrue(deleted)
        XCTAssertEqual(model.toast?.text, "Deleted Audit. Its turn may go on.")
        XCTAssertEqual(model.toast?.isWarning, true)
        XCTAssertEqual(model.toast?.isError, false)
        // Among several, the chat whose turn goes on is named.
        let tesla = try XCTUnwrap(model.history.first { $0.id == "h-4" })
        let several = await model.delete([.chat("t-tax", title: "Tax rules"), AgentDeletion(entry: tesla)])
        XCTAssertTrue(several)
        XCTAssertEqual(model.toast?.text, "Deleted 2 chats. Tax rules: Its turn may go on.")
        XCTAssertEqual(model.toast?.isWarning, true)
    }

    /// A partly refused deletion keeps the error's colour, and stays as long as a warning when it
    /// says whose turn goes on; one without a reason goes as soon as any error.
    func testARefusalWithAReasonStaysAsLongAsAWarning() async throws {
        let seeded = (MockSocket.teams, MockSocket.deleted, MockSocket.deletedTopics)
        defer {
            (MockSocket.teams, MockSocket.deleted, MockSocket.deletedTopics) = seeded
            MockSocket.continues = [:]
        }
        let warning = AppModel.Toast(text: "", isWarning: true).shownFor
        let error = AppModel.Toast(text: "", isError: true).shownFor
        XCTAssertGreaterThan(warning, error)
        MockSocket.continues = ["t-tax": "Its turn may go on."]
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let refused = await model.delete([.chat("t-notes", title: "Release notes")])
        XCTAssertFalse(refused)
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertEqual(model.toast?.shownFor, error)
        let several = await model.delete([.chat("t-tax", title: "Tax rules"), .chat("t-notes", title: "Release notes")])
        XCTAssertFalse(several)
        XCTAssertEqual(model.toast?.text.hasSuffix(" Tax rules: Its turn may go on."), true, model.toast?.text ?? "")
        XCTAssertEqual(model.toast?.isError, true)
        XCTAssertEqual(model.toast?.shownFor, warning)
    }

    func testAMemberOfSeveralManagersShowsBeneathEachAndTheyChange() async throws {
        let seeded = (MockSocket.teams, MockSocket.joined)
        defer { (MockSocket.teams, MockSocket.joined) = seeded }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.state.topics["t-checklist"]?.managers, ["t-lead", "t-boss"])
        let mux = try XCTUnwrap(model.state.tree().sections.first { $0.title == "vendetta" })
        let lines = mux.rows.flatMap { $0.lines(folded: FoldedTeams()) }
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

    /// An exited chat this device resumes draws as starting at once, as its history
    /// entry does, until the server lists it live or the resume ends.
    func testAResumedExitedChatsRowShowsStarting() async throws {
        let model = model()
        model.start()
        let listed = await wait { model.listing.topics["t-docs"]?.state == .exited }
        XCTAssertTrue(listed)
        XCTAssertEqual(model.feed("t-docs").look.state, .exited)
        model.resumingTopics.insert("t-docs")
        XCTAssertEqual(model.feed("t-docs").look.state, .starting)
        XCTAssertTrue(model.feed("t-docs").look.spoken.hasPrefix("Starting"), model.feed("t-docs").look.spoken)
        model.resumingTopics.remove("t-docs")
        XCTAssertEqual(model.feed("t-docs").look.state, .exited)
    }

    /// A screen pushed over the home list from launch, as a project's on a phone, still
    /// draws each row as its chat is: its state, and the home list's unread count.
    func testRowsLookAsTheirChatsWhileTheHomeListIsCovered() async throws {
        let model = model()
        model.homeCovered = true
        model.start()
        let synced = await wait { model.synced && !model.listing.topics.isEmpty }
        XCTAssertTrue(synced)
        var unread = 0
        for (id, topic) in model.listing.topics {
            let feed = model.feed(id)
            XCTAssertEqual(feed.look.state, topic.state, id)
            XCTAssertEqual(feed.look.unread, feed.homeUnread > 0, id)
            if feed.homeUnread > 0 { unread += 1 }
        }
        XCTAssertGreaterThan(unread, 0, "the mock's chats hold unread messages")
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
        // The model holds it placed, its team strip worded, before any screen asks.
        XCTAssertEqual(model.placed["shop"], section)
        XCTAssertEqual(model.placed["shop"]?.teams["t-store"]?(folded: false).summary, "\(store.members.count) members")
        // A row's look follows what is on its way to its chat, worked out by the model.
        XCTAssertNil(model.feed("t-store").look.mark)
        model.deletingAgents.insert("t-store")
        XCTAssertEqual(model.feed("t-store").look.mark, .busy("Deleting"))
        model.deletingAgents.remove("t-store")
        XCTAssertNil(model.feed("t-store").look.mark)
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
        await model.startDeclared(
            WireDeclared(folder: shop.folder, worker: nil, id: "images", paused: false, idle_stopped: false, failed: "crash_loop"))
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
        XCTAssertEqual(model.toast?.text, "Release lead's Codex agents run on GPT-5.5 (default), high effort")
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

    /// Match project colors: a chat takes its team's colour, else its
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

extension AppModel {
    /// Starts an agent as the form does with these picked in `project`.
    @discardableResult
    func startAgent(
        in project: ProjectSession, place: String? = nil, provider: String?, pick: LaunchPick = LaunchPick(), manager: Bool = false,
        members: [String] = [], task: String = "", team: LaunchPick = LaunchPick(), prompt: String = "", inTeam: String? = nil,
        attachments: [OutgoingAttachment] = []
    ) async -> Bool {
        var known = newAgentKnown
        known.projects = [project]
        var form = NewAgentForm(opened: project.name, place: place)
        form.manager = manager
        form.know(known)
        if let provider { form.pick(provider: provider) }
        form.agentPick = pick
        form.teamPick = team
        return await startAgent(form.create, manager: manager, members: members, task: task, prompt: prompt, attachments: attachments, inTeam: inTeam)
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
        ])

    func testItStartsInTheProjectItWasOpenedFromElseInChats() {
        XCTAssertEqual(NewAgentForm.first(list, opened: "shkolo-calendar")?.name, "shkolo-calendar")
        XCTAssertEqual(NewAgentForm.first(list, opened: nil), .chats)
        XCTAssertEqual(NewAgentForm.first(list, opened: Kit.constants.chats), .chats)
    }

    func testOpenedFromAProjectItCannotStartInItPicksNone() {
        XCTAssertNil(NewAgentForm.first(list, opened: "aquarium"))
    }
}

/// The mock's coordinator and its worker desk (MockFleet): what the app shows of each chat's
/// worker, and what stays while the server is away.
extension AppModelTests {
    func fleetModel(vm: String = "vm", before: (AppModel) -> Void = { _ in }) async -> AppModel {
        MockFleet.on = true
        addTeardownBlock { @MainActor in
            MockFleet.on = false
            MockFleet.setDown(false)
            MockFleet.lateKeys = false
            MockFleet.keysHeld = false
            UserDefaults.standard.removeObject(forKey: AppModel.endpointsKey)
        }
        let model = model()
        addTeardownBlock { @MainActor in model.leave() }
        before(model)
        model.start()
        _ = await wait { model.isOnline && model.synced && model.state.topics["t-running"]?.worker?.name == vm }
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

    /// A chat's cards, queue, note and info window all ask this: its host, its sandbox or the share, as its shown state.
    func testAChatIsOutOfReachWithItsHostItsSandboxOrItsShare() async throws {
        MockSocket.stoppedSandboxes = ["t-approval", "t-master"]
        addTeardownBlock { @MainActor in MockSocket.stoppedSandboxes = [] }
        let model = try await sharedModel()
        func gone(_ id: String) throws -> OutOfReach? { model.outOfReach(try XCTUnwrap(model.state.topics[id])) }
        let stopped = try XCTUnwrap(gone("t-approval"))
        XCTAssertEqual(stopped, .sandbox(name: "home"))
        XCTAssertEqual(model.note(stopped), "This chat is read-only until home runs again.")
        // Read-only in its row's menu too: nothing its agent would have to do.
        func offers(_ id: String) -> Set<ChatAction> { Set(model.feed(id).menu.sections(under: nil).joined().map(\.action)) }
        let acts: Set<ChatAction> = [.restart, .stop, .terminal, .delete]
        XCTAssertTrue(acts.isSubset(of: offers("t-question")))
        XCTAssertTrue(acts.isDisjoint(with: offers("t-approval")), "\(offers("t-approval"))")
        XCTAssertTrue(offers("t-approval").contains(.mute))
        // Nobody knows what it waits on now: neither its state nor its words ask.
        XCTAssertEqual(model.headState(try XCTUnwrap(model.state.topics["t-approval"])), .unknown)
        XCTAssertNil(model.feed("t-approval").words.ask)
        XCTAssertEqual(try gone("ts3"), .share(note: "Boris's Vendetta is not reachable. What shows is the last it sent."))
        XCTAssertNil(try gone("ts1"), "Ana's answers")
        XCTAssertNil(try gone("t-question"))
        // An ended one runs nowhere: a message starts it again, whatever its sandbox does.
        XCTAssertEqual(model.state.topics["t-pantry"]?.sandbox?.state, .stopped)
        XCTAssertNil(try gone("t-pantry"))
    }

    /// A row's last words are the kit's, whatever tool the agent has open.
    func testARowsLastWordsAreTheKits() async throws {
        MockSocket.stoppedSandboxes = ["t-master"]
        addTeardownBlock { @MainActor in MockSocket.stoppedSandboxes = [] }
        let model = model()
        model.start()
        let ready = await wait { model.isOnline && model.synced && model.feed("t-master").words.last != nil }
        XCTAssertTrue(ready)
        var compared = 0
        for (id, topic) in model.state.topics {
            guard let last = model.feed(id).words.last else { continue }
            compared += 1
            XCTAssertEqual(last, model.state.rowPreview(id, state: topic.state), id)
        }
        XCTAssertGreaterThan(compared, 0)
    }

    /// A tapped alert names its agent's chat by `fleet_key`: that copy of its session opens from
    /// the chats held, with no answer from Vendetta.
    func testATappedAlertOpensItsChatFromThoseHeld() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let socket = try XCTUnwrap(MockSocket.live)
        let keys = ["t-host": String(repeating: "b", count: 32), "t-boxed": String(repeating: "c", count: 32)]
        for (id, key) in keys {
            guard case .object(var topic) = MockSocket.topic(id, id, "idle", group: "g-mux") else { return XCTFail("a topic") }
            topic["conversation"] = .string(MockSocket.conversationHash("t-running"))
            topic["fleet_key"] = .string(key)
            socket.event(["type": "topic", "topic": .object(topic)])
        }
        let told = await wait { keys.keys.allSatisfy { model.state.topics[$0] != nil } }
        XCTAssertTrue(told)
        MockSocket.unsupported = ["conversation"]
        defer { MockSocket.unsupported = [] }
        for (id, key) in keys {
            await model.openReference(try XCTUnwrap(Reference.named(hash: key)))
            XCTAssertEqual(model.path, [.topic(id)])
        }
        XCTAssertNil(model.toast)
    }

    /// The server away, the app stays on it with what it had. Back, naming no chat's `fleet_key` until its worker
    /// lists them again, the open chat and its draft stay, and stay once it names them.
    func testTheOpenChatAndItsDraftStayWhileTheServerIsAwayAndOnceItIsBack() async throws {
        let model = await fleetModel()
        MockFleet.lateKeys = true
        model.path = [.topic("t-thinking")]
        model.setDraft("Kept", for: "t-thinking")
        let chats = Set(model.state.topics.keys)
        MockFleet.setDown(true)
        let away = await wait { !model.isOnline }
        XCTAssertTrue(away)
        XCTAssertEqual(Set(model.state.topics.keys), chats)
        XCTAssertNil(model.unreachableWorker(model.state.topics["t-running"]))
        MockFleet.setDown(false)
        let back = await wait { model.isOnline && model.synced && model.state.topics["t-thinking"]?.fleetKey == nil }
        XCTAssertTrue(back, "its chats named by no fleet_key yet")
        XCTAssertEqual(model.path, [.topic("t-thinking")], "the open chat stays open")
        XCTAssertEqual(model.draft("t-thinking"), "Kept")
        MockFleet.releaseKeys()
        let named = await wait { model.state.topics.values.allSatisfy { $0.fleetKey != nil } }
        XCTAssertTrue(named)
        XCTAssertEqual(model.path, [.topic("t-thinking")])
        XCTAssertEqual(model.draft("t-thinking"), "Kept")
        XCTAssertEqual(connection(of: model)?.worker, false)
    }

    /// One written and not answered, whose chat the server lists no more: over the list, and it goes nowhere else
    /// until the owner says so.
    func testAWrittenMessageWhoseChatIsGoneShowsOverTheList() async throws {
        var left = ChatState()
        guard case .object(var topic) = MockSocket.topic("d2", "Plan", "idle", group: "g-mux") else { return XCTFail() }
        topic["fleet_key"] = "fleet-gone"
        _ = left.apply(["type": "snapshot", "epoch": "desk", "seq": 7, "groups": [], "topics": [.object(topic)], "messages": []])
        left.addOutgoing(clientId: "c-wrote", topic: "d2", text: "on its way", now: Date(timeIntervalSince1970: 1000))
        left.keepSend(clientId: "c-wrote", frame: ["type": "send", "client_id": "c-wrote", "topic": "d2", "text": "on its way"])
        left.wentTo(clientId: "c-wrote")
        let chats = Dictionary(uniqueKeysWithValues: left.messages.keys.map { ($0, left.savedChat($0)) })
        let saved = try XCTUnwrap(ChatState(meta: left.savedMeta(), chats: chats))
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        StatePersistence(url: directory.appendingPathComponent("state.json")).saveNow(saved)
        let model = await fleetModel()
        let shown = await wait { model.unplaced.map(\.message.text) == ["on its way"] }
        XCTAssertTrue(shown)
        model.place(try XCTUnwrap(model.unplaced.first).message, in: "t-thinking")
        let put = try XCTUnwrap(model.state.messages["t-thinking"]?.first { $0.text == "on its way" })
        XCTAssertEqual(put.delivery, .failed)
        XCTAssertTrue(model.mayRunTwice(put), "asks first")
        XCTAssertEqual(sends("c-wrote").count + sends(try XCTUnwrap(put.clientId)).count, 0)
    }

    /// What an app that switched servers left behind: messages written on desk, whose chats the coordinator lists by
    /// other ids, or not at all. None goes by itself; each shows in its chat, or over the list, where the owner puts
    /// it in a chat or discards it.
    func testMessagesLeftForAnotherServersChatsShowAndGoOnlyWhereTheOwnerPutsThem() async throws {
        var left = ChatState()
        func desk(_ id: String, _ key: String) -> JSON {
            guard case .object(var topic) = MockSocket.topic(id, "Plan", "idle", group: "g-mux") else { return .null }
            topic["fleet_key"] = .string(key)
            return .object(topic)
        }
        _ = left.apply([
            "type": "snapshot", "epoch": "desk", "seq": 7, "groups": [],
            "topics": [desk("d1", "fleet-t-thinking"), desk("d2", "fleet-gone")],
            "messages": [],
        ])
        for (at, (client, text, topic)) in [
            ("c-listed", "in a chat it lists", "d1"), ("c-put", "to put in a chat", "d2"), ("c-drop", "to discard", "d2"),
        ].enumerated() {
            left.addOutgoing(clientId: client, topic: topic, text: text, now: Date(timeIntervalSince1970: Double(1000 + at)))
            left.wentTo(clientId: client)
        }
        left.failUnconfirmed()
        // The earlier version wrote which server it had moved to.
        let chats = Dictionary(uniqueKeysWithValues: left.messages.keys.map { key in
            (key, left.savedChat(key).replacingOccurrences(of: #""went_to":[""]"#, with: #""went_to":["00112233aabbccdd"]"#))
        })
        XCTAssertEqual(chats.values.filter { $0.contains("00112233aabbccdd") }.count, 2)
        let saved = try XCTUnwrap(ChatState(meta: left.savedMeta(), chats: chats))
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        StatePersistence(url: directory.appendingPathComponent("state.json")).saveNow(saved)
        let model = await fleetModel()
        let shown = await wait { model.unplaced.count == 2 && !self.owned(model, "c-listed", in: "t-thinking").isEmpty }
        XCTAssertTrue(shown)
        XCTAssertEqual(model.unplaced.map(\.message.text), ["to put in a chat", "to discard"])
        let listed = try XCTUnwrap(self.owned(model, "c-listed", in: "t-thinking").first)
        XCTAssertEqual(listed.delivery, .failed)
        XCTAssertTrue(model.mayRunTwice(listed))
        let all = { ["c-listed", "c-put", "c-drop"].reduce(0) { $0 + self.sends($1).count } }
        XCTAssertEqual(all(), 0, "none by itself")

        model.discard(model.unplaced[1].message)
        model.place(model.unplaced[0].message, in: "t-thinking")
        XCTAssertTrue(model.unplaced.isEmpty)
        // A new message there: the coordinator took the old ID in the other chat, and would only say so again.
        MockSocket.taken["c-put"] = "9000"
        defer { MockSocket.taken["c-put"] = nil }
        let put = try XCTUnwrap(model.state.messages["t-thinking"]?.first { $0.text == "to put in a chat" })
        let next = try XCTUnwrap(put.clientId)
        XCTAssertNotEqual(next, "c-put")
        XCTAssertEqual(put.delivery, .failed)
        XCTAssertTrue(model.mayRunTwice(put), "asks first")
        XCTAssertEqual(all(), 0, "still none")
        model.resend(put)
        let went = await wait { self.owned(model, next, in: "t-thinking").first?.delivery == .accepted }
        XCTAssertTrue(went)
        XCTAssertEqual(all(), 0, "not under its old ID")
        XCTAssertEqual(sends(next).map { $0["topic"] }, ["t-thinking"])
    }

    /// What an earlier version typed on another server is kept under that server's ids. A chat listed here by its
    /// conversation's name gets its draft as the server lists it; one that isn't shows over the list, to put in a
    /// chat or discard, with its files.
    func testDraftsLeftForAnotherServersChatsShowAgain() async throws {
        var left = ChatState()
        func desk(_ id: String, _ key: String) -> JSON {
            guard case .object(var topic) = MockSocket.topic(id, "Plan", "idle", group: "g-mux") else { return .null }
            topic["fleet_key"] = .string(key)
            return .object(topic)
        }
        _ = left.apply([
            "type": "snapshot", "epoch": "desk", "seq": 7, "groups": [], "messages": [],
            "topics": [desk("d1", "fleet-t-thinking"), desk("d2", "fleet-gone"), desk("d3", "fleet-t-coach")],
        ])
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        StatePersistence(url: directory.appendingPathComponent("state.json")).saveNow(left)
        let model = await fleetModel { model in
            model.draftStore = DraftAttachments(directory: self.directory.appendingPathComponent("drafts"))
            for (id, text) in [("d1", "for its chat"), ("d2", "with a file"), ("d3", "beside another"), ("t-coach", "its own"), ("t-boss", "listed")] {
                model.setDraft(text, for: id)
            }
            let note = OutgoingAttachment(kind: .document, mime: "text/plain", data: Data("notes".utf8), fileName: "a.txt", duration: nil)
            model.setDraftAttachments([note], for: "d2")
        }
        let shown = await wait { model.isOnline && model.draft("t-thinking") == "for its chat" }
        XCTAssertTrue(shown)
        XCTAssertEqual(model.draft("t-coach"), "its own", "never written over")
        XCTAssertEqual(
            model.lostDrafts,
            [.init(id: "d2", text: "with a file", files: 1), .init(id: "d3", text: "beside another", files: 0)])

        model.place(draft: "d2", in: "t-thinking")
        XCTAssertEqual(model.draft("t-thinking"), "for its chat\n\nwith a file")
        XCTAssertEqual(model.draftAttachments("t-thinking").map(\.data), [Data("notes".utf8)])
        XCTAssertEqual(model.path, [.topic("t-thinking")])
        model.discard(draft: "d3")
        XCTAssertTrue(model.lostDrafts.isEmpty)
        XCTAssertEqual(model.draft("t-boss"), "listed")
    }

    /// The notice of messages whose chat isn't listed is there again after the app restarts, and one put in a chat
    /// goes with its files.
    func testMessagesLeftOverShowAfterARelaunchAndGoWithTheirFiles() async throws {
        var left = ChatState()
        _ = left.apply([
            "type": "snapshot", "epoch": "mock", "seq": 1, "groups": [],
            "topics": [MockSocket.topic("t-gone", "Plan", "idle", group: "g-mux")], "messages": [],
        ])
        let photo = Blob(id: "local-c-photo-0", mime: "image/png", size: 5)
        left.addOutgoing(clientId: "c-photo", topic: "t-gone", text: "Look", kind: .image, blobs: [photo])
        left.wentTo(clientId: "c-photo")
        left.failUnconfirmed()
        _ = left.apply(["type": "snapshot", "epoch": "mock", "seq": 2, "groups": [], "topics": [], "messages": []])
        XCTAssertEqual(left.unplaced.count, 1)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        StatePersistence(url: directory.appendingPathComponent("state.json")).saveNow(left)

        let model = model()
        model.start()
        let shown = await wait { model.unplaced.map(\.message.text) == ["Look"] && model.isOnline && model.synced }
        XCTAssertTrue(shown)
        model.blobs.store(id: photo.id, data: Data("photo".utf8), mime: photo.mime, keep: true)
        MockSocket.taken["c-photo"] = "9001"
        defer { MockSocket.taken["c-photo"] = nil }
        model.place(model.unplaced[0].message, in: "t-thinking")
        let put = try XCTUnwrap(model.state.messages["t-thinking"]?.first { $0.text == "Look" })
        XCTAssertFalse(model.blobs.has(photo.id))
        XCTAssertTrue(model.mayRunTwice(put), "asks first")
        model.resend(put)
        let next = try XCTUnwrap(put.clientId)
        let went = await wait { self.sends(next).count == 1 }
        XCTAssertTrue(went)
        XCTAssertEqual(sends(next).first?["attachments"].array?.first?["data"].string, Data("photo".utf8).base64EncodedString())
    }

    /// Marks sent from a page as its server went go once more to it, under the same ID, and the page hears they arrived.
    func testPageMarksWhoseServerWentGoOnceMoreToItOnceItIsBack() async throws {
        defer { MockSocket.diffThreads = [:] }
        let model = await fleetModel()
        // The coordinator takes them, and its answer goes nowhere: this connection says no more.
        MockSocket.generation += 1
        let mark = WirePageMark(
            number: 1, plugin: "diff", page: "change-\(MockSocket.diffChange)", node: "f:0", line: nil, end_line: nil, note: "Cap it at 30 s")
        let client = model.postPageMarks([mark], shown: [], text: "Fix these", topic: "t-thinking")
        let taken = { MockSocket.pageMarkSends.filter { $0["client_id"].string == client }.count }
        let went = await wait { taken() == 1 }
        XCTAssertTrue(went)
        MockFleet.setDown(true)
        let away = await wait { !model.isOnline }
        XCTAssertTrue(away)
        MockFleet.setDown(false)
        let again = await wait { taken() == 2 }
        XCTAssertTrue(again)
    }

    /// What was on its way as the owner unpaired never goes to the next server paired.
    func testNothingOnItsWayGoesToTheNextServerPaired() async throws {
        defer { MockSocket.cutSends = [] }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.cutSends = [.unheard]
        model.send(text: "for the first server", topic: "t-running")
        let client = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.text == "for the first server" }?.clientId)
        let cut = await wait { self.sends(client).count == 1 }
        XCTAssertTrue(cut)
        model.unpair()
        XCTAssertTrue(model.unansweredRequests.isEmpty)
        model.pair(try XCTUnwrap(PairingLink(server: "mock.invalid", code: MockServer.code)), deviceName: "Test")
        let paired = await wait { model.isOnline && model.state.topics["t-running"] != nil }
        XCTAssertTrue(paired)
        // One sent now is heard after whatever the link sent as it came up.
        model.send(text: "for the next one", topic: "t-running")
        let next = try XCTUnwrap(model.state.messages["t-running"]?.last { $0.text == "for the next one" }?.clientId)
        let heard = await wait { self.sends(next).count == 1 }
        XCTAssertTrue(heard)
        XCTAssertEqual(sends(client).count, 1)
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
        XCTAssertEqual(feed.subagents.first?.model, "Sonnet 5.5")
        XCTAssertEqual(feed.subagents[1].status, .waiting)
        XCTAssertEqual(feed.subagents.last?.currentTool?.done, true)
        XCTAssertNotNil(feed.subagents.first?.started)
        // Kept apart, so their changes redraw only the strip.
        XCTAssertEqual(feed.topic?.subagents, [])
        XCTAssertEqual(model.listing.topics["t-thinking"]?.subagents, [])
        XCTAssertEqual(model.feed("t-running").subagents, [])
        // The strip says how many; a chat with none, no plan and nothing queued draws no strip.
        XCTAssertEqual(feed.words.subagents, "3 subagents")
        let none = Self.drawn(ChatStrip(topic: "t-docs-none").environment(model)).height
        XCTAssertGreaterThan(Self.drawn(ChatStrip(topic: "t-thinking").environment(model)).height, none + 40)
    }
}

/// What the isim scenarios once drove on screen, read from the model the screens draw from.
extension AppModelTests {
    /// A project someone shares says its name once, though its sandbox is named so too, and whose it is.
    func testASharedProjectIsNamedOnceAndWithWhoSharesIt() async throws {
        let model = try await sharedModel()
        _ = await wait { model.feed("ts2").place.count > 1 }
        XCTAssertEqual(model.feed("ts2").place.map(\.text), ["recipes", "Ana"])
        let ended = PlacePart.of(
            sandbox: WireAgentSandbox(name: "recipes", state: .running), project: "recipes", shared: WireSharedFrom(by: "Ana", state: .linked))
        XCTAssertEqual(ended.map(\.text), ["recipes", "Ana"])
    }

    /// Through the coordinator each project header names its chats' workers and each row its own (#381). Down, the app
    /// stays on it, and what it had stays as it was.
    func testTheFleetMarksEachChatsWorkerAndStaysSoWhileItsCoordinatorIsAway() async throws {
        let model = await fleetModel()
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
            ChatAction.menu(for: topic, interrupt: false, unreachable: model.unreachableWorker(topic) != nil).joined()
        }
        XCTAssertTrue(menu(running).contains(.stop))
        MockFleet.setDown(true)
        let away = await wait { !model.isOnline }
        XCTAssertTrue(away)
        XCTAssertEqual(model.place(of: running)?.short, "vm")
        XCTAssertNil(model.unreachableWorker(running), "nothing says vm is unlinked")
        MockFleet.setDown(false)
        let back = await wait { model.isOnline }
        XCTAssertTrue(back)
        XCTAssertEqual(Set(model.state.tree().sections.flatMap { model.workerNames($0.topics) }), ["desk", "vm"])
        XCTAssertEqual(connection(of: model)?.worker, false, "never desk's own app")
    }

    /// A picture `side` pixels square, base64.
    private static func picture(_ side: CGFloat, jpeg: Bool = false) -> String {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let image = UIGraphicsImageRenderer(size: CGSize(width: side, height: side), format: format).image { $0.cgContext.fillEllipse(in: $0.format.bounds) }
        return ((jpeg ? image.jpegData(compressionQuality: 1) : image.pngData()) ?? Data()).base64EncodedString()
    }

    private static let acme: JSON = ["kind": "acme", "name": "Acme run", "glyph": "A", "svg": "<svg/>", "png": .string(picture(96))]

    /// A chat on a run says the run's name behind its kind's mark, from the workers list, and a new agent's form knows it
    /// for one.
    func testAChatOnARunCarriesItsNameAndItsKindsMark() async throws {
        let model = await fleetModel()
        let feed = model.feed("t-running")
        XCTAssertEqual(feed.place.first, PlacePart(kind: .host, text: "vm"))
        guard case .object(var vm) = MockFleet.other else { return XCTFail("no worker vm") }
        vm["run"] = Self.acme
        MockFleet.pushWorkers([MockFleet.worker, .object(vm)])
        let marked = await wait { feed.place.first?.run?.kind == "acme" }
        XCTAssertTrue(marked)
        XCTAssertEqual(feed.place.first?.text, "vm")
        XCTAssertNil(model.feed("t-thinking").place.first?.run, "desk is no run")
        XCTAssertEqual(model.newAgentKnown.runWorkers, ["vm"])
        MockFleet.toldWorkers()
        let plain = await wait { feed.place.first?.run == nil }
        XCTAssertTrue(plain)
    }

    /// While its run is made a chat says where its agent will run, not where it was asked for, and the step it is at; failed,
    /// it says why with Retry and keeps the run's name.
    func testAStartNamesItsRunAndTheStepItIsAt() async throws {
        let model = await fleetModel()
        let feed = model.feed("t-thinking")
        XCTAssertEqual(feed.place.first?.text, "desk")
        let socket = try XCTUnwrap(MockSocket.live)
        guard case .object(var topic) = socket.snapshot()["topics"].array?.first(where: { $0["id"] == "t-thinking" }) else {
            return XCTFail("no such chat")
        }
        func tell(_ state: JSON, _ start: [String: JSON]) {
            var start = start
            (start["since_ms"], start["run"]) = (.number(MockSocket.nowMs()), Self.acme)
            (topic["state"], topic["start"]) = (state, .object(start))
            socket.event(["type": "topic", "topic": .object(topic)])
        }
        let steps: JSON = ["create", "enroll", "linked"]
        tell("starting", ["phase": "launching", "step": "create", "steps": steps])
        let asked = await wait { feed.place.first?.text == "Acme run" }
        XCTAssertTrue(asked)
        XCTAssertEqual(feed.place.first?.run?.kind, "acme")
        XCTAssertEqual(feed.start?.view().title, "Starting the Acme run…")
        XCTAssertEqual(feed.start?.view().detail, "Step 1 of 3")
        tell("starting", ["phase": "launching", "step": "enroll", "steps": steps, "place": "acme-login"])
        let named = await wait { feed.place.first?.text == "acme-login" }
        XCTAssertTrue(named)
        XCTAssertEqual(feed.start?.view().title, "Waiting for acme-login…")
        XCTAssertEqual(feed.start?.view().detail, "Step 2 of 3")
        tell("exited", ["phase": "failed", "place": "acme-login", "reason": "acme-login ended before its worker linked", "retry": true])
        let failed = await wait { feed.start?.view().failed == true }
        XCTAssertTrue(failed)
        XCTAssertEqual(feed.start?.view().detail, "acme-login ended before its worker linked")
        XCTAssertEqual(feed.start?.view().retry, true)
        XCTAssertEqual(feed.place.first?.text, "acme-login")
        XCTAssertEqual(feed.place.first?.run?.kind, "acme")
    }

    /// A chat whose start is under way or failed claims no sandbox state until the server says one.
    func testAStartingChatsInfoClaimsNoSandboxState() async throws {
        let model = await fleetModel()
        let feed = model.feed("t-thinking")
        let socket = try XCTUnwrap(MockSocket.live)
        guard case .object(var topic) = socket.snapshot()["topics"].array?.first(where: { $0["id"] == "t-thinking" }) else {
            return XCTFail("no such chat")
        }
        topic["sandbox"] = nil
        func tell(_ state: JSON, _ start: JSON) {
            (topic["state"], topic["start"]) = (state, start)
            socket.event(["type": "topic", "topic": .object(topic)])
        }
        let since: JSON = .number(MockSocket.nowMs())
        tell("starting", ["phase": "launching", "step": "create", "place": "desk/shop-box", "since_ms": since])
        let making = await wait { feed.place.map(\.text).starts(with: ["desk", "shop-box"]) }
        XCTAssertTrue(making)
        XCTAssertNil(model.sandboxState(try XCTUnwrap(feed.topic)))
        tell("exited", ["phase": "failed", "place": "desk/shop-box", "reason": "No room", "retry": true, "since_ms": since])
        let failed = await wait { feed.start?.view().failed == true }
        XCTAssertTrue(failed)
        XCTAssertNil(model.sandboxState(try XCTUnwrap(feed.topic)))
        topic["sandbox"] = ["name": "shop-box", "state": "running"]
        topic["start"] = nil
        socket.event(["type": "topic", "topic": .object(topic)])
        let runs = await wait { feed.topic?.sandbox != nil }
        XCTAssertTrue(runs)
        XCTAssertEqual(model.sandboxState(try XCTUnwrap(feed.topic)), "running")
    }

    /// A run's mark is drawn only from a PNG of a mark's size: nothing else a plugin sends is read as a picture.
    func testARunsMarkIsAPngOfAMarksSize() {
        func drawn(_ png: String) -> Bool {
            RunMark.image(WireRunKind(kind: "acme", name: "Acme run", glyph: "A", svg: "<svg/>", png: png)) != nil
        }
        XCTAssertTrue(drawn(Self.picture(96)))
        XCTAssertFalse(drawn(""))
        XCTAssertFalse(drawn("not base64"))
        XCTAssertFalse(drawn(Data("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1 1\"/>".utf8).base64EncodedString()))
        XCTAssertFalse(drawn(Self.picture(96, jpeg: true)))
        XCTAssertFalse(drawn(Self.picture(300)))
    }

    /// The app of one computer lists that computer's chats alone: a chat it lacks may be another's, whose draft of marks
    /// stays until the chat is deleted. On the coordinator, which lists every chat, one it lacks is gone.
    func testADraftOfAChatOnAnotherComputerStaysUntilTheChatIsDeleted() async throws {
        MockFleet.pairedWorker = true
        addTeardownBlock { @MainActor in
            MockFleet.pairedWorker = false
            for key in [AppModel.endpointsKey, AppModel.workersKey, AppModel.markDraftsKey] { UserDefaults.standard.removeObject(forKey: key) }
        }
        let model = await fleetModel()
        XCTAssertNotNil(model.pairedWorker)
        let draft = MarkDraft(message: "g-other", topic: "t-of-another", blobs: ["photo"])
        model.markDrafts["g-other"] = draft
        model.pruneMarkDrafts()
        XCTAssertNotNil(model.markDrafts["g-other"])
        MockSocket.live?.event(["type": "topic_deleted", "topic": "t-of-another"])
        let gone = await wait { model.markDrafts["g-other"] == nil }
        XCTAssertTrue(gone)
        model.pairedWorker = nil
        model.markDrafts["g-other"] = draft
        model.pruneMarkDrafts()
        XCTAssertNil(model.markDrafts["g-other"])
    }

    /// Paired with one computer, whose app lists its own agents' chats alone: a push of the coordinator's about
    /// another computer's chat says where that is, soon, and never that the chat is gone.
    func testAPushForAnotherComputersChatSaysItIsOnTheCoordinator() async throws {
        MockFleet.pairedWorker = true
        let moment = AppModel.pushMoment
        addTeardownBlock { @MainActor in
            MockFleet.pairedWorker = false
            AppModel.pushMoment = moment
            UserDefaults.standard.removeObject(forKey: AppModel.endpointsKey)
            UserDefaults.standard.removeObject(forKey: AppModel.workersKey)
        }
        let model = await fleetModel()
        AppModel.pushMoment = 100_000_000
        model.openPush(["topic": "t-of-another", "fleet_key": "fleet-t-of-another", "message": "1"])
        let said = await wait { model.toast != nil }
        XCTAssertTrue(said)
        XCTAssertEqual(
            model.toast?.text,
            "This app is connected to desk alone. Chats with agents on other computers are on the coordinator: https://web.example")
        XCTAssertTrue(model.path.isEmpty)
    }

    /// Paired with worker desk (`self_worker`), vm's chats take input while the coordinator hears it, and once it
    /// does not, they are read-only: no send, no answer.
    func testAWorkersPairingReachesOtherWorkersChats() async throws {
        MockFleet.pairedWorker = true
        addTeardownBlock { @MainActor in
            MockFleet.pairedWorker = false
            MockFleet.vmLinked = true
            UserDefaults.standard.removeObject(forKey: AppModel.endpointsKey)
            UserDefaults.standard.removeObject(forKey: AppModel.workersKey)
        }
        let model = await fleetModel()
        let paired = await wait { model.pairedWorker == "00112233aabbccdd" }
        XCTAssertTrue(paired)
        let running = try XCTUnwrap(model.state.topics["t-running"])
        XCTAssertNil(model.unreachableWorker(running), "vm's chat takes input through desk")
        let sent = model.state.messages["t-running"]?.count ?? 0
        model.send(text: "Through desk", topic: "t-running")
        XCTAssertGreaterThan(model.state.messages["t-running"]?.count ?? 0, sent)
        XCTAssertNil(model.toast)

        MockFleet.setVmLinked(false)
        let away = await wait { model.unreachableWorker(model.state.topics["t-running"]) != nil }
        XCTAssertTrue(away)
        XCTAssertEqual(model.unreachableWorker(running)?.name, "vm")
        XCTAssertNil(model.unreachableWorker(model.state.topics["t-thinking"]), "desk's own chats take input")
        let note = workerUnreachableNote(name: "vm", cutOff: nil)
        XCTAssertEqual(model.unreachableNote("vm"), note)
        XCTAssertEqual(model.place(of: running)?.full, "vm")
        XCTAssertEqual(model.place(of: running)?.icon, "apple")
        XCTAssertEqual(model.workerIcon("8899aabbccddeeff"), "apple")
        XCTAssertEqual(model.workerIcon("00112233aabbccdd"), "linux")

        let before = model.state.messages["t-running"]?.count ?? 0
        model.send(text: "Not from here", topic: "t-running")
        XCTAssertEqual(model.state.messages["t-running"]?.count ?? 0, before)
        XCTAssertEqual(model.toast?.text, note)
        model.toast = nil
        let message = Message(id: "m-ask", topic: "t-running", from: .agent, ts: 1, kind: .text, text: "Which?")
        model.press(Choice(text: "Yes", data: "y"), on: message)
        XCTAssertEqual(model.toast?.isError, true, "an answer in a read-only chat is refused here")
        model.toast = nil
        let cleared = await model.queue("clear", topic: "t-running")
        XCTAssertFalse(cleared, "its queue is shown, never changed")
        XCTAssertEqual(model.toast?.text, note)
    }

    /// Setting `knownWorkerNames` after `pairedWorker` refreshes chat menus so "Go on headless"
    /// appears for chats on the paired worker whose host capabilities are keyed under `"host"`.
    func testKnownWorkerNamesRefreshesHeadlessMenuForPairedWorker() async throws {
        MockFleet.pairedWorker = true
        addTeardownBlock { @MainActor in
            MockFleet.pairedWorker = false
            UserDefaults.standard.removeObject(forKey: AppModel.endpointsKey)
            UserDefaults.standard.removeObject(forKey: AppModel.workersKey)
        }
        let model = await fleetModel()
        let ready = await wait { model.pairedWorker == "00112233aabbccdd" && model.launchOptions != nil }
        XCTAssertTrue(ready)
        // Simulate pairedWorker set before workers populated knownWorkerNames.
        model.knownWorkerNames = [:]
        let feed = model.feed("t-thinking")
        let hadBefore = feed.menu.sections(under: nil).joined().contains { $0.action == .goHeadless }
        XCTAssertFalse(hadBefore, "without ownWorkerName, desk does not match host in launchOptions.headless")

        // When workers arrives and fills knownWorkerNames, menus refresh automatically.
        model.knownWorkerNames["00112233aabbccdd"] = "desk"
        let hasAfter = feed.menu.sections(under: nil).joined().contains { $0.action == .goHeadless }
        XCTAssertTrue(hasAfter, "knownWorkerNames.didSet must refresh menus so Go on headless appears")
    }

    /// When a previously offline worker comes back linked, launchOptions is refreshed once per
    /// change (not on repeated or offline workers events).
    func testWorkerComingBackOnlineRefreshesLaunchOptionsOncePerChange() async throws {
        func settle(_ ticks: Int) async throws {
            for _ in 0..<ticks { try await Task.sleep(nanoseconds: 50_000_000) }
        }
        MockFleet.vmLinked = false
        addTeardownBlock { @MainActor in
            MockFleet.vmLinked = true
            UserDefaults.standard.removeObject(forKey: AppModel.workersKey)
        }
        let model = await fleetModel()
        let server = try XCTUnwrap(model.factory as? MockServer)
        let ready = await wait { model.isOnline && model.synced && model.launchOptions != nil }
        XCTAssertTrue(ready)
        try await settle(4)
        let afterConnect = server.launchOptionsRequests
        XCTAssertGreaterThanOrEqual(afterConnect, 1)

        // vm comes back online: refreshes launchOptions once.
        MockFleet.setVmLinked(true)
        let refreshed = await wait { server.launchOptionsRequests == afterConnect + 1 }
        XCTAssertTrue(refreshed, "coming back online must refresh launchOptions once")
        try await settle(4)
        XCTAssertEqual(server.launchOptionsRequests, afterConnect + 1)

        // Going offline does not refresh.
        MockFleet.setVmLinked(false)
        let away = await wait { model.workerLinks["8899aabbccddeeff"] == false }
        XCTAssertTrue(away)
        try await settle(4)
        XCTAssertEqual(server.launchOptionsRequests, afterConnect + 1)
    }

    /// Each worker's icon defaults to its OS's.
    func testAWorkersIconDefaultsToItsOs() async throws {
        addTeardownBlock { @MainActor in
            UserDefaults.standard.removeObject(forKey: AppModel.workersKey)
        }
        let model = await fleetModel()
        let listed = await wait { model.workers.count == 2 }
        XCTAssertTrue(listed)
        XCTAssertEqual(model.workerIcon("00112233aabbccdd"), "linux")
        XCTAssertEqual(model.workerIcon("8899aabbccddeeff"), "apple")
        XCTAssertEqual(model.workerIcon("unknown"), "linux")
    }

    /// Every built-in icon has an SF Symbol and its words here.
    func testEveryBuiltInWorkerIconHasASymbolAndWords() {
        for icon in ["linux", "apple", "desktop", "laptop", "server", "raspberry-pi", "cloud"] {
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
        XCTAssertTrue(model.unreachableNote("vm").hasPrefix("vm isn't linked to the coordinator"))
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
        UserDefaults.standard.removeObject(forKey: AppModel.workersKey)
        let model = await fleetModel()
        XCTAssertEqual(Set(model.state.tree().sections.flatMap { model.workerNames($0.topics) }), ["desk", "vm"])
        XCTAssertNotNil(model.state.tree().master)
        // With no icon to draw, a worker reads by its name.
        XCTAssertTrue(model.state.tree().sections.flatMap { model.workerMarks($0.topics) }.allSatisfy { $0.icon == nil })
        let running = try XCTUnwrap(model.state.topics["t-running"])
        XCTAssertNil(model.place(of: running)?.icon)
        XCTAssertEqual(model.place(of: running)?.short, "vm")
    }

    /// Paired with desk, which names vm's chats' worker by its id: the marks say vm, never the id.
    func testAWorkerNamedByItsIdReadsByItsListedName() async throws {
        setenv("MUX_FLEET_ID_NAMES", "1", 1)
        MockFleet.pairedWorker = true
        addTeardownBlock { @MainActor in
            unsetenv("MUX_FLEET_ID_NAMES")
            MockFleet.pairedWorker = false
            UserDefaults.standard.removeObject(forKey: AppModel.workersKey)
        }
        let model = await fleetModel(vm: "8899aabbccddeeff")
        let running = try XCTUnwrap(model.state.topics["t-running"])
        XCTAssertEqual(running.worker?.name, "8899aabbccddeeff")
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
        XCTAssertEqual(chats.view(place).host, "desk")
        let offered = chats.places.filter { chats.view($0).starts }.map(\.place)
        XCTAssertEqual(offered, ["desk", "vm", "vm/build"])
        let build = chats.view(try XCTUnwrap(chats.place("vm/build")))
        XCTAssertEqual([build.host, build.sandboxName], ["vm", "build"])
    }

    /// Every project's row says the host it starts on, with its folder or what stands in for it.
    func testAProjectsRowSaysItsHost() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshProjects()
        var form = NewAgentForm()
        form.know(model.newAgentKnown)
        let said = form.rows.mapValues(\.line)
        XCTAssertEqual(said["Chats"], "This computer · A new folder for each chat")
        XCTAssertEqual(said["shop"], "gpu-box · Clones it there first")
        XCTAssertEqual(said["peak-coach"], "mac-mini · forge.example does not answer from mac-mini")
        XCTAssertEqual(said["vendetta"], "This computer · ~/projects/vendetta")
    }

    /// Its projects never read, a new chat says why where its place goes, and Try again reads them.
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
        XCTAssertEqual(chats.view(try XCTUnwrap(chats.place(nil))).host, "desk")
    }

    func launchable(_ model: AppModel) -> [ProjectSession] {
        ProjectSession.launchable(model.projects)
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

    /// Taken as an answer, so the details sheet reads the agent again.
    func testASwitchTheAgentHasNotFinishedIsInformationNotAFailure() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let taken = await model.setAgentChoice(topic: "t-running", LaunchPick(model: "slow-switch"))
        XCTAssertTrue(taken)
        XCTAssertEqual(model.toast?.isError, false)
        XCTAssertEqual(model.toast?.isWarning, false)
        XCTAssertEqual(model.toast?.text, "The agent is still switching; its details show the new model once it has.")
    }

    /// A model picked before a newer list drops it keeps its name once the app asks again.
    func testAModelANewerListDropsKeepsItsNameInTheApp() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.launchOptions = LaunchOptions([
            "default_provider": "claude", "ephemeral_after_ms": 1_800_000,
            "providers": [["provider": "claude", "models": [["id": "claude-opus-5-0", "name": "Opus 5.0"]], "team": [:]]],
        ])
        await model.refreshLaunchOptions()
        let choices = try XCTUnwrap(model.launchOptions?.choices(for: "claude"))
        XCTAssertFalse(choices.suggests("claude-opus-5-0"))
        XCTAssertEqual(choices.name("claude-opus-5-0"), "Opus 5.0")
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
        // Its thread's note, as its last menu's look says it.
        let rows = model.state.rows("t-question", RowsOptions(rows: 10_000, showThinking: true, showToolCalls: true, running: false))
        let note = rows.threads.values.first { $0.menus.contains { $0.id == menu.id } }?.note ?? rows.looks[menu.id]?.askedNote
        XCTAssertEqual(note, "The agent exited. Send a message to continue its conversation.")
        XCTAssertNil(QuestionCard(message: closed)?.actions.first { $0.text == "Cancel" })
        MockSocket.unanswerable = "restarted"
        let open = try XCTUnwrap(model.state.messages["t-approval"]?.last { $0.approval != nil })
        let allow = try XCTUnwrap(open.buttons.flatMap { $0 }.first { $0.text == "Allow once" })
        model.press(allow, on: open)
        let refused = await wait { model.state.find("t-approval", id: open.id)?.buttons.isEmpty == true }
        XCTAssertTrue(refused)
        let now = try XCTUnwrap(model.state.find("t-approval", id: open.id))
        XCTAssertEqual(Approvals.card(now)?.note, "No longer answerable: the agent restarted.")
    }

    /// The composer's buttons: a running turn with text typed shows Queue beside Send, and
    /// queued, Stop again; attachments go by Send alone.
    func testTheComposerQueuesWhileATurnRuns() async throws {
        let typed = ComposerButtons(
            recording: false, running: true, drafted: true, canSend: true, attached: false, note: false,
            transcription: true)
        XCTAssertEqual(typed, [.queue, .send])
        let queued = ComposerButtons(
            recording: false, running: true, drafted: false, canSend: false, attached: false, note: false,
            transcription: true)
        XCTAssertEqual(queued, [.stop, .voice])
        XCTAssertEqual(ComposerButtons(
            recording: false, running: true, drafted: true, canSend: true, attached: true, note: false,
            transcription: true), [.send])
        XCTAssertEqual(ComposerButtons(
            recording: false, running: false, drafted: false, canSend: false, attached: false, note: false,
            transcription: false), [.send], "no transcription: Send stands in for the voice button")
        XCTAssertEqual(ComposerButtons(
            recording: true, running: true, drafted: false, canSend: false, attached: false, note: false,
            transcription: true), [.voice])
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
        XCTAssertEqual(model.feed("t-running").queueWords, "3 queued")
        XCTAssertFalse(model.feed("t-running").queueStopped)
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
        XCTAssertEqual(limitResets(tax.limitResetsMs)?.hasPrefix("Resets in 2h"), true)
        // The info sheet leads with the strip's words.
        XCTAssertEqual(model.feed("t-tax").headline, model.feed("t-tax").strip)
        XCTAssertEqual(model.feed("t-tax").headline?.text.contains("resets in 2h"), true)
        XCTAssertEqual(model.feed("t-store").headline, StripLine(state: .running, text: "Checkout lead and 1 more are working", opens: "t-checkout"))
        // One that waits for the owner comes before those at work, and a tap opens it.
        XCTAssertEqual(model.feed("t-lead").strip, StripLine(state: .approval, text: "Deploy needs your approval", opens: "t-approval"))
        // At work it says that; the step in hand is the strip's.
        XCTAssertEqual(model.feed("t-running").headline?.text, "Working")
        XCTAssertNotEqual(model.feed("t-running").strip?.text, "Working")
        // Cart totals' newest call is done: the strip names none.
        XCTAssertEqual(model.state.topics["t-thinking"]?.currentTool?.call.done, true)
        XCTAssertEqual(model.feed("t-thinking").strip?.text, "Working")
    }

    /// A turn whose harness says no start counts from one moment wherever its time shows, however it streams.
    func testATurnHasOneBeginning() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let feed = model.feed("t-running")
        XCTAssertNil(feed.topic?.turnStartedMs)
        let from = try XCTUnwrap(feed.strip?.sinceMs)
        XCTAssertEqual(feed.headline?.sinceMs, from)
        XCTAssertLessThanOrEqual(from, Int64(Date().timeIntervalSince1970 * 1000))
        try await Task.sleep(for: .milliseconds(30))
        feed.update(model.state, messages: true)
        model.refreshWords(["t-running"])
        XCTAssertEqual(feed.strip?.sinceMs, from)
        XCTAssertNil(model.feed("t-lead").turnSinceMs)
    }

    /// A share's colour goes by the percent as written, in the kit's bands.
    func testUsageColoursFollowTheKitsBands() {
        XCTAssertEqual([0.5, 0.794, 0.795, 0.8, 0.944, 0.945, 1.2].map { UsageBand($0) }, [.calm, .calm, .amber, .amber, .amber, .red, .red])
    }

    /// A row's buttons share the room over; with too little, the longest shortens and the others stay whole.
    func testARowsLongestButtonShortensFirst() {
        XCTAssertEqual(SharedRow.widths([80, 110, 80], in: 300), [90, 120, 90])
        XCTAssertEqual(SharedRow.widths([80, 110, 80], in: 250), [80, 90, 80])
        XCTAssertEqual(SharedRow.widths([80, 110, 80], in: 210), [70, 70, 70])
    }

    /// A manager's team counts everyone under it, those of a manager in it too, and nobody twice.
    func testATeamsStatesReachThroughItsManagers() {
        let model = model()
        var state = ChatState()
        func put(_ id: String, _ status: String, under managers: [String] = []) {
            _ = state.apply(["type": "topic", "seq": .number(Double(state.seq + 1)), "topic": [
                "id": .string(id), "title": .string(id), "state": .string(status), "group": "g", "master": false,
                "manager": .bool(id == "boss" || id == "lead"), "managers": .array(managers.map(JSON.string)), "read": "0", "created_ms": 0, "muted": false, "kept": false,
                "ephemeral": false, "reload_pending": false,
            ]])
        }
        put("boss", "team_working")
        put("lead", "exited", under: ["boss"])
        put("a", "running", under: ["lead", "boss"])
        put("b", "idle", under: ["lead"])
        put("gone", "exited", under: ["lead"])
        put("other", "running")
        model.replace(state)
        XCTAssertEqual(model.listing.topics["a"]?.managers, ["lead", "boss"])
        XCTAssertEqual(model.teamStates("boss"), ["idle", "running"])
        XCTAssertEqual(model.teamStates("lead"), ["idle", "running"])
        XCTAssertEqual(model.teamStates("other"), [])
        put("b", "question", under: ["lead"])
        model.replace(state)
        XCTAssertEqual(model.teamStates("boss"), ["question", "running"])
    }

    /// A manager's ring has the dot while anyone beneath it works, at any depth and in its own turn too, and loses it as they end.
    func testAManagersMarkFollowsItsTeam() {
        let model = model()
        var state = ChatState()
        func put(_ id: String, _ status: String, under managers: [String] = []) {
            _ = state.apply(["type": "topic", "seq": .number(Double(state.seq + 1)), "topic": [
                "id": .string(id), "title": .string(id), "state": .string(status), "group": "g", "master": false,
                "manager": .bool(id == "boss" || id == "lead"), "managers": .array(managers.map(JSON.string)), "read": "0", "created_ms": 0, "muted": false, "kept": false,
                "ephemeral": false, "reload_pending": false,
            ]])
            model.replace(state)
        }
        func dots() -> [String] { ["boss", "lead", "a"].filter { model.feed($0).look.team } }
        put("boss", "running")
        put("lead", "running", under: ["boss"])
        put("a", "idle", under: ["lead"])
        XCTAssertEqual(dots(), ["boss"])
        put("a", "running", under: ["lead"])
        XCTAssertEqual(dots(), ["boss", "lead"])
        put("lead", "team_working", under: ["boss"])
        XCTAssertEqual(dots(), ["boss", "lead"])
        put("a", "idle", under: ["lead"])
        put("lead", "idle", under: ["boss"])
        XCTAssertEqual(dots(), [])
        put("boss", "running", under: ["lead"])
        XCTAssertEqual(dots(), [], "managers of each other: a chat isn't in its own team")
    }

    /// With lines kept on one line, a hunk is as wide as what is drawn: a tab up to the next fourth place, wide scripts as they are.
    func testALinesWidthIsWhatIsDrawn() {
        let one = Code.width("0")
        XCTAssertEqual(Code.width("\tlet a = 1"), Code.width("    let a = 1"), accuracy: 0.01)
        XCTAssertEqual(Code.width("  \tlet a = 1"), Code.width("    let a = 1"), accuracy: 0.01)
        XCTAssertEqual(Code.width("a\tb"), one * 5, accuracy: 0.01)
        XCTAssertGreaterThan(Code.width("漢字漢字"), one * 5)
        XCTAssertEqual(Code.split("a\tb").rest, "a   b")
        XCTAssertEqual(Code.split("\t  id\t\tname").indent, "      ")
        XCTAssertEqual(Code.split("\t  id\t\tname").rest, "id" + String(repeating: " ", count: 8) + "name", "from the eighth place to the sixteenth")
    }

    /// An edited file opens in the work not committed, else this turn, else the branch, once those before it are read.
    func testAnEditedFileOpensInOneViewOnceItIsKnown() {
        XCTAssertNil(ChangesScreen.first(holding: [:], of: [.uncommitted, .turn]))
        XCTAssertNil(ChangesScreen.first(holding: [.turn: true], of: [.uncommitted, .turn]), "uncommitted goes first")
        XCTAssertEqual(ChangesScreen.first(holding: [.uncommitted: true], of: [.uncommitted, .turn]), .uncommitted)
        XCTAssertEqual(ChangesScreen.first(holding: [.uncommitted: false, .turn: true], of: [.uncommitted, .turn]), .turn)
        XCTAssertEqual(ChangesScreen.first(holding: [.uncommitted: false, .turn: false], of: [.uncommitted, .turn]), .branch)
    }

    /// A tapped file is the one with its whole path, else the longest that matches from the end; under the chat's
    /// checkout, never another of the same name.
    func testATappedFileIsFoundByItsPath() {
        let paths = ["README.md", "web/README.md", "web/src/main.ts"]
        func found(_ file: String, _ paths: [String], root: String? = "/repo") -> Int? { ChangedFile.index(of: file, in: paths, root: root) }
        XCTAssertEqual(found("/repo/web/README.md", paths), 1)
        XCTAssertEqual(found("/repo/README.md", paths), 0)
        XCTAssertNil(found("/repo/web/README.md", ["README.md"]), "another file of its name")
        XCTAssertEqual(found("/elsewhere/web/README.md", paths), 1)
        XCTAssertEqual(found("/elsewhere/web/README.md", paths, root: nil), 1)
        XCTAssertEqual(found("web/README.md", paths), 1)
        XCTAssertEqual(found("main.ts", paths), 2)
        XCTAssertNil(found("/tmp/notes.md", paths))
        XCTAssertNil(found("/tmp/notes.md", []))
        // In a work tree nested in the checkout; the root's file of its name is another.
        XCTAssertEqual(found("/repo/.claude/worktrees/x/web/README.md", paths), 1)
        XCTAssertEqual(found("/repo/.worktrees/x/web/src/main.ts", paths), 2)
        XCTAssertNil(found("/repo/.claude/worktrees/x/web/README.md", ["README.md"]))
        XCTAssertNil(found("/repo/worktrees/README.md", ["README.md"]))
        XCTAssertEqual(found("/repo/.claude/worktrees/x/a.rs", ["a.rs", ".claude/worktrees/x/a.rs"]), 1, "its exact path goes first")
    }

    /// A change that comes after the page opened shows, unless a file was picked meanwhile.
    func testAMissingFileIsLookedForWithEachRevision() {
        var landing = ChangeLanding()
        landing.look(for: "/repo/a.rs", in: ["b.rs"], root: "/repo")
        XCTAssertEqual(landing.missing, "/repo/a.rs")
        landing.look(for: "/repo/a.rs", in: ["b.rs", "b.rs", "a.rs"], root: "/repo")
        XCTAssertNil(landing.missing)
        XCTAssertEqual(landing.at, 2)
        landing.look(for: "/repo/c.rs", in: ["b.rs"], root: "/repo")
        landing.pick(0)
        XCTAssertNil(landing.missing)
    }

    /// A file's header in a diff is heard with why it starts closed and its counts.
    func testAFilesHeaderSaysItsReasonAndCounts() {
        let node: JSON = ["add": 1204, "del": 3]
        XCTAssertEqual(
            DiffFileHeader.spoken(node, path: "web/bun.lock", old: nil, note: "lockfile", open: false),
            "Expand web/bun.lock, lockfile, 1204 added, 3 removed")
        XCTAssertEqual(
            DiffFileHeader.spoken(node, path: "b.rs", old: "a.rs", note: nil, open: true), "Collapse b.rs, from a.rs, 1204 added, 3 removed")
    }

    /// A time moves each second of its first minute, then as each minute is full.
    func testARunningTimeMovesWithItsWords() {
        let since = Date(timeIntervalSince1970: 1_000_000)
        let schedule = RunningSchedule(since: since)
        XCTAssertEqual(schedule.after(since).timeIntervalSince(since), 1, accuracy: 0.01)
        XCTAssertEqual(schedule.after(since.addingTimeInterval(12.4)).timeIntervalSince(since), 13, accuracy: 0.01)
        XCTAssertEqual(schedule.after(since.addingTimeInterval(59.5)).timeIntervalSince(since), 60, accuracy: 0.01)
        XCTAssertEqual(schedule.after(since.addingTimeInterval(75)).timeIntervalSince(since), 120, accuracy: 0.01)
        let start = since.addingTimeInterval(57.5)
        let next = Array(schedule.entries(from: start, mode: .normal).prefix(6)).map { $0.timeIntervalSince(since) }
        for (at, wanted) in zip(next, [57.5, 58, 59, 60, 120, 180]) { XCTAssertEqual(at, wanted, accuracy: 0.01) }
    }

    /// The message box names the mode that isn't the default, and always how full a known context is.
    func testTheMessageBoxNamesTheModeAndHowFullTheContextIs() {
        XCTAssertNil(ComposerSettings.words(nil))
        XCTAssertNil(ComposerSettings.words("default"))
        XCTAssertNotNil(ComposerSettings.words("bypassPermissions"))
        XCTAssertNil(ComposerSettings.context(nil))
        let some = ComposerSettings.context(0.42)
        XCTAssertEqual(some?.figure, "42%")
        XCTAssertEqual(some?.label, "42% of the context used")
        XCTAssertEqual([0.42, 0.79, 0.8, 0.95].map { ComposerSettings.context($0)?.band }, [.calm, .calm, .amber, .red])
        // Where it gets narrow the mode goes first, then the effort.
        XCTAssertEqual(
            ComposerSettings.fits(name: "Opus 5.6", effort: "high", mode: "bypass"),
            ["Opus 5.6 · high · bypass", "Opus 5.6 · high", "Opus 5.6"])
        XCTAssertEqual(ComposerSettings.fits(name: "Opus 5.6", effort: nil, mode: nil), ["Opus 5.6"])
    }

    /// A hunk of thousands of lines on one row each builds those near the screen, and is as tall and wide as all of them.
    func testALongHunkBuildsTheLinesNearTheScreen() {
        final class Built { var lines: Set<Int> = [] }
        let count = 4000
        let lines: [JSON] = (0..<count).map { [.string($0 % 3 == 0 ? "+" : " "), .string("let line\($0) = \($0)")] }
        let hunk: JSON = ["kind": "diff_hunk", "old_start": 1, "new_start": 1, "lines": .array(lines)]
        let page = UiPage(rev: 1, title: "T", root: "h", nodes: ["h": hunk])
        let doc = DiffDocument(plugin: "diff", pageID: "p", page: page)
        let wraps = UserDefaults.standard.object(forKey: WrapSwitch.key)
        UserDefaults.standard.set(false, forKey: WrapSwitch.key)
        defer { UserDefaults.standard.set(wraps, forKey: WrapSwitch.key) }
        let built = Built()
        let view = ScrollView {
            HunkLines(doc: doc, hunk: "h") { index in
                let _ = built.lines.insert(index)
                UnifiedLine(doc: doc, hunk: "h", index: index, marks: false)
            }
        }
        let host = UIHostingController(rootView: view.environment(model()))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = host
        window.isHidden = false
        defer { window.isHidden = true }
        host.view.layoutIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))
        XCTAssertTrue(built.lines.contains(0))
        XCTAssertLessThan(built.lines.count, 400)
        func scrolls(_ view: UIView) -> [UIScrollView] { [view as? UIScrollView].compactMap { $0 } + view.subviews.flatMap(scrolls) }
        // 21 points a line, built or not.
        let tall = scrolls(host.view).map(\.contentSize.height).max() ?? 0
        XCTAssertEqual(tall, CGFloat(count) * 21, accuracy: CGFloat(count) * 0.5)
        XCTAssertEqual(doc.width("h"), Code.width("let line3999 = 3999"), accuracy: 0.01)
    }

    /// Lines scrolled away keep the height they were built at, until what they show changes.
    func testLinesScrolledAwayDropAHeightThatNoLongerHolds() {
        func page(_ look: LineLook) -> some View {
            ScrollView {
                VStack(spacing: 0) {
                    LinePart(lines: 40..<80, look: look) { _ in Color.clear.frame(height: 50) }
                    Color.clear.frame(height: 20_000)
                }
            }
        }
        let host = UIHostingController(rootView: page(LineLook(scale: 1, rev: 1)))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = host
        window.isHidden = false
        defer { window.isHidden = true }
        func scroll(_ view: UIView) -> UIScrollView? { view as? UIScrollView ?? view.subviews.lazy.compactMap(scroll).first }
        /// The list's height once it is `wanted`, else what it settled at.
        func tall(_ wanted: CGFloat) -> CGFloat {
            for _ in 0..<30 {
                host.view.setNeedsLayout()
                host.view.layoutIfNeeded()
                RunLoop.main.run(until: Date().addingTimeInterval(0.05))
                if abs((scroll(host.view)?.contentSize.height ?? 0) - wanted) < 1 { break }
            }
            return scroll(host.view)?.contentSize.height ?? 0
        }
        XCTAssertEqual(tall(22_000), 22_000, accuracy: 1)
        scroll(host.view)?.setContentOffset(CGPoint(x: 0, y: 15_000), animated: false)
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))
        XCTAssertEqual(tall(22_000), 22_000, accuracy: 1, "as tall as it was built")
        host.rootView = page(LineLook(scale: 2, rev: 1))
        XCTAssertEqual(tall(21_680), 21_680, accuracy: 1, "40 lines of 21 points, twice as large")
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
        XCTAssertEqual(Spans.background(work), "Background · 2 jobs · 12m")
        XCTAssertNil(running.turnStartedMs)
        let thinking = try XCTUnwrap(model.state.topics["t-thinking"])
        let started = try XCTUnwrap(thinking.turnStartedMs)
        XCTAssertEqual(Double(started) / 1000, Date().timeIntervalSince1970 - 15 * 60, accuracy: 60)
    }

    /// A chat whose agent compacts its conversation says so in its strip, from when it began.
    func testACompactionIsSaidInTheStrip() async throws {
        setenv("MUX_COMPACTING", "t-running", 1)
        addTeardownBlock { unsetenv("MUX_COMPACTING") }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let since = try XCTUnwrap(model.state.topics["t-running"]?.compactingMs)
        _ = await wait { model.feed("t-running").strip?.text == "Compacting…" }
        XCTAssertEqual(model.feed("t-running").strip, StripLine(state: .running, text: "Compacting…", sinceMs: since))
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

    /// The Apps page is in More only where the worker runs the apps plugin, and
    /// lists the app in use and the marketplace's.
    func testTheAppsPageIsAPlaceWhereItsPluginRunsAndListsItsApps() async throws {
        let plain = model()
        plain.start()
        _ = await wait { plain.isOnline && plain.synced }
        XCTAssertFalse(plain.uiSlot("nav").contains { $0.label == "Apps" })
        let model = await appsModel()
        let apps = await wait { model.uiSlot("nav").contains { $0.label == "Apps" } }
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
        XCTAssertEqual(shop.view(gpu).host, "gpu-box")
        XCTAssertEqual(shop.view(gpu).note, "Clones shop there first")
        let coach = try XCTUnwrap(projects.first { $0.name == "peak-coach" })
        let mini = try XCTUnwrap(coach.place(nil))
        XCTAssertEqual(coach.view(mini).host, "mac-mini")
        XCTAssertFalse(coach.view(mini).starts)
        XCTAssertEqual(coach.view(mini).note, "Can't start here: forge.example does not answer from mac-mini")
        let mac = try XCTUnwrap(shop.place("mac"))
        XCTAssertEqual(shop.view(mac).host, "mac")
        XCTAssertEqual(shop.view(mac).note, "Clones shop there first")
        let edge = try XCTUnwrap(shop.place("edge"))
        XCTAssertFalse(shop.view(edge).starts)
        XCTAssertEqual(shop.view(edge).note, "edge is unreachable")
        let sandbox = try XCTUnwrap(shop.placeViews.first(where: \.sandbox))
        XCTAssertEqual(sandbox.note, "Makes a sandbox for shop first")
    }

    func testHomeListingFreezesWhileCoveredWithoutExtraRedraws() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let socket = try XCTUnwrap(MockSocket.live)
        guard case .object(var running) = socket.snapshot()["topics"].array?.first(where: { $0["id"] == "t-running" }) else {
            return XCTFail("no running chat")
        }
        let initialListing = model.homeListing
        model.homeCovered = true
        let homeReads = Redraws {
            _ = model.homeListing
        }

        running["title"] = "Covered Update"
        socket.event(["type": "topic", "topic": .object(running)])

        let liveUpdated = await wait { model.listing.topics["t-running"]?.title == "Covered Update" }
        XCTAssertTrue(liveUpdated)
        try? await Task.sleep(nanoseconds: 250_000_000)
        XCTAssertEqual(model.homeListing, initialListing)
        XCTAssertEqual(homeReads.count, 0)

        model.homeCovered = false
        let caughtUp = await wait { model.homeListing == model.listing && homeReads.count > 0 }
        XCTAssertTrue(caughtUp)
    }

    /// A chat over the list holds the list still, never the Inbox tab's number.
    func testTheInboxNumberMovesWhileAChatCoversTheList() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced && model.needsYou > 0 }
        let socket = try XCTUnwrap(MockSocket.live)
        guard case .object(var coach) = socket.snapshot()["topics"].array?.first(where: { $0["id"] == "t-coach" }) else {
            return XCTFail("no coach")
        }
        let before = model.needsYou, shown = model.stateGroups
        model.homeCovered = true
        coach["state"] = "question"
        socket.event(["type": "topic", "topic": .object(coach)])
        let counted = await wait { model.needsYou == before + 1 }
        XCTAssertTrue(counted, "\(before) then \(model.needsYou)")
        XCTAssertEqual(model.stateGroups, shown, "the covered list stays")
        model.homeCovered = false
        let caughtUp = await wait { model.stateGroups == model.liveGroups }
        XCTAssertTrue(caughtUp)
    }

    /// A snoozed chat's row rests on its title, and says the rest again as its snooze ends.
    func testARowChangesAsItsSnoozeEnds() async throws {
        MockSocket.snoozed = ["t-coach": (Date().timeIntervalSince1970 * 1000).rounded() + 3000]
        defer { MockSocket.snoozed = [:] }
        let model = model()
        model.start()
        let rested = await wait { model.isOnline && model.synced && model.feed("t-coach").words.rests == true }
        XCTAssertTrue(rested)
        let woke = await wait(6) { model.feed("t-coach").words.rests != true }
        XCTAssertTrue(woke)
    }

    func testHistoryProviderIndexTracksHistoryAndClearsOnUnpair() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let refreshed = await model.refreshHistory()
        XCTAssertTrue(refreshed)
        XCTAssertTrue(model.historyLoaded)
        let sample = try XCTUnwrap(model.history.first { $0.topic != nil && !$0.provider.isEmpty })
        let topic = try XCTUnwrap(sample.topic)
        XCTAssertEqual(model.historyProvider(for: topic), sample.provider)

        model.unpair()
        XCTAssertFalse(model.historyLoaded)
        XCTAssertNil(model.historyProvider(for: topic))
    }

    func testScenePhaseAndForegroundPresence() async throws {
        XCTAssertTrue(VendettaApp.isForeground(.active))
        XCTAssertFalse(VendettaApp.isForeground(.inactive))
        XCTAssertFalse(VendettaApp.isForeground(.background))

        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.presences.removeAll()

        model.setForeground(false)
        XCTAssertFalse(model.foreground)
        let bg = await wait {
            MockSocket.presences.contains { $0["foreground"].bool == false }
        }
        XCTAssertTrue(bg)

        MockSocket.presences.removeAll()
        model.setForeground(true)
        XCTAssertTrue(model.foreground)
        let fg = await wait {
            MockSocket.presences.contains { $0["foreground"].bool == true }
        }
        XCTAssertTrue(fg)
        model.setForeground(false)
    }

    /// The scene passes inactive on its way back from the background: the time away still counts, and the link left
    /// is replaced. A look at the notifications, inactive alone, leaves the link as it is.
    func testBackFromTheBackgroundTheLinkIsReplaced() async throws {
        let fresh = AppModel.freshLink
        AppModel.freshLink = 0
        defer { AppModel.freshLink = fresh }
        let model = model()
        model.start()
        let online = await wait { model.isOnline && model.synced }
        XCTAssertTrue(online)
        let before = model.onlineCount
        model.sceneChanged(.inactive)
        XCTAssertNil(model.backgrounded)
        model.sceneChanged(.active)
        model.sceneChanged(.inactive)
        model.sceneChanged(.background)
        XCTAssertNotNil(model.backgrounded)
        XCTAssertEqual(model.onlineCount, before)
        let left = Date().addingTimeInterval(-60)
        model.backgrounded = left
        model.sceneChanged(.inactive)
        XCTAssertEqual(model.backgrounded, left)
        model.sceneChanged(.active)
        XCTAssertNil(model.backgrounded)
        let replaced = await wait { model.onlineCount == before + 1 && model.isOnline }
        XCTAssertTrue(replaced)
        model.setForeground(false)
    }

    /// A call goes on while the phone is locked, on the app's own link: back on screen the link answers a ping
    /// and stays, and the call with it.
    func testBackDuringACallTheLinkAndTheCallStay() async throws {
        MockVoiceCall.on = true
        let fresh = AppModel.freshLink
        AppModel.freshLink = 0
        defer {
            MockVoiceCall.on = false
            AppModel.freshLink = fresh
        }
        let model = model()
        model.voiceTransports = [ElevenLabsModule(make: { (MockElevenLabsLine(), MockCallAudio()) })]
        model.openVoice(topic: "t-coach")
        model.start()
        let talks = await wait { model.voiceCall != nil && model.isOnline && model.offersKnown }
        XCTAssertTrue(talks)
        let call = try XCTUnwrap(model.voiceCall)
        let before = model.onlineCount
        model.sceneChanged(.inactive)
        model.sceneChanged(.background)
        model.backgrounded = Date().addingTimeInterval(-60)
        model.sceneChanged(.inactive)
        model.sceneChanged(.active)
        XCTAssertFalse(model.offersKnown)
        let checked = await wait { model.offersKnown }
        XCTAssertTrue(checked)
        XCTAssertEqual(model.onlineCount, before)
        XCTAssertTrue(model.voiceCall === call)
        model.endVoiceMode()
        model.endVoiceCall()
        model.setForeground(false)
    }

    func testColdLaunchStartsPresenceRenewalWhenOnline() async throws {
        let model = model()
        model.presenceRenewalInterval = .milliseconds(50)
        MockSocket.presences.removeAll()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        // Even without setForeground(true) or scenePhase changing, .online with
        // foreground == true starts the renewal loop so claims don't expire after 90 s.
        let renewed = await wait(2) {
            MockSocket.presences.filter { $0["foreground"].bool == true }.count >= 2
        }
        XCTAssertTrue(renewed, "cold launch must renew foreground presence while online")
        model.setForeground(false)
    }
}


extension Tree {
    /// Each section's title, then its rows at any depth by chat ID, each indented a space per level.
    fileprivate var written: [String] {
        func lines(_ rows: [TreeRow], _ depth: Int) -> [String] {
            rows.flatMap { [String(repeating: " ", count: depth) + $0.id] + lines($0.team, depth + 1) }
        }
        return sections.flatMap { ["# \($0.title)"] + lines($0.rows, 0) }
    }
}

extension AppModelTests {
    /// The By state sections and each row's second line come from the model, never from drawing: a question and an
    /// approval wait in Needs you, with the question or the command as their line.
    func testTheHomeListGroupsByStateAndSaysWhatEachChatWaitsOn() async throws {
        let model = model()
        model.start()
        let ready = await wait { model.feed("t-question").words.ask?.contains("Which storage backend") == true }
        XCTAssertTrue(ready)
        XCTAssertTrue(model.feed("t-approval").words.ask?.contains("git push origin main") == true)
        let grouped = await wait { model.stateGroups.first?.id == "needs_you" }
        // A project's screen counts by those sections, of its own chats.
        XCTAssertEqual(model.standing(["t-question", "t-lead"]), "1 needs you · 1 working")
        XCTAssertEqual(model.standing(["t-running"]), "", "a muted one is in no section")
        XCTAssertEqual(model.standing(["t-question", "t-approval"]), "2 need you")
        XCTAssertEqual(model.standing([]), "")
        XCTAssertTrue(grouped)
        let needs = try XCTUnwrap(model.stateGroups.first)
        XCTAssertTrue(needs.topics.contains("t-question") && needs.topics.contains("t-approval"))
        XCTAssertFalse(model.stateGroups.flatMap(\.topics).contains { model.listing.topics[$0]?.master == true })
    }

    func testMoreKeepsItsOwnScreensAndPinsOpensOnInboxsList() {
        let model = model()
        model.tab = .more
        model.push(.schedules)
        XCTAssertEqual(model.morePath, [.schedules])
        XCTAssertEqual(model.tab, .more)
        XCTAssertTrue(model.path.isEmpty)
        model.tab = .inbox
        model.path = [.history]
        model.perform(.pins)
        XCTAssertEqual(model.homeAction, .editPins)
        XCTAssertTrue(model.path.isEmpty)
        XCTAssertEqual(model.tab, .inbox)
    }

    func testTheBarIsKeptAsTheOwnerArrangedIt() {
        var bar = BarLayout()
        XCTAssertEqual(bar.stored, "inbox,tasks,voice,more")
        bar.remove(.tasks)
        bar.remove(.more)
        XCTAssertTrue(bar.shows(.more), "More always stays")
        bar.add(.plugin("dashboard/overview"))
        bar.add(.plugin("odd/a,b%"))
        XCTAssertEqual(bar.shown, [.inbox, .voice, .plugin("dashboard/overview"), .plugin("odd/a,b%"), .more], "added before More")
        // With no Voice on offer the screen leaves it out; it keeps its slot.
        bar.move([.inbox, .plugin("dashboard/overview"), .plugin("odd/a,b%"), .more], from: [3], to: 0)
        XCTAssertEqual(bar.shown, [.more, .voice, .inbox, .plugin("dashboard/overview"), .plugin("odd/a,b%")])
        XCTAssertEqual(BarLayout(stored: bar.stored), bar)
        bar.add(.history)
        XCTAssertEqual(bar.shown.last, .history, "More is not last: added at the end")
        XCTAssertEqual(BarLayout(stored: ""), BarLayout())
        XCTAssertEqual(BarLayout(stored: "nowhere,tasks,tasks").shown, [.tasks, .more])
        for place in HomeTabID.leading + HomeTabID.trailing + [.more, .plugin("a/b")] { XCTAssertEqual(HomeTabID(name: place.name), place) }
    }

    func testTheBarHoldsWhatIsShownOfferedAndOnScreen() {
        var bar = BarLayout()
        let few: (HomeTabID) -> Bool = { ![.tasks, .voice].contains($0) }
        XCTAssertEqual(bar.places(offered: few), [.inbox, .more], "the server offers no tasks or voice")
        bar.remove(.inbox)
        XCTAssertEqual(bar.places(offered: few), [.more])
        XCTAssertEqual(bar.places(on: .inbox, offered: few), [.inbox, .more], "a chat opened by a push marks where it is")
        XCTAssertEqual(bar.places(on: .tasks, offered: few), [.tasks, .more], "no longer offered, it stays until left")
        XCTAssertEqual(bar.places(on: .settings, offered: few), [.settings, .more])
        XCTAssertEqual(bar.start { _ in true }, .tasks)
        XCTAssertEqual(bar.start { _ in false }, .more)
        XCTAssertEqual(BarLayout().start { _ in true }, .inbox)
    }

    /// An iPhone gives a sixth tab a More of its own: never more than five, whatever is on screen or comes back on offer.
    func testTheBarNeverHoldsMoreThanFive() {
        var bar = BarLayout(stored: "schedules,history,tasks,more,settings")
        XCTAssertEqual(bar.places { _ in true }, [.schedules, .history, .tasks, .more, .settings])
        XCTAssertEqual(bar.places(on: .inbox) { _ in true }, [.schedules, .history, .tasks, .more, .inbox], "Inbox stands in the last one's place")
        XCTAssertEqual(bar.places(on: .settings) { _ in true }.count, 5)
        bar.add(.plugin("a/b"))
        XCTAssertEqual(bar.places { _ in true }, [.schedules, .history, .tasks, .more, .settings])
        XCTAssertEqual(bar.places(on: .plugin("a/b")) { _ in true }, [.schedules, .history, .tasks, .more, .plugin("a/b")])
        XCTAssertEqual(bar.places(on: .schedules) { $0 != .schedules }, [.history, .tasks, .more, .settings, .schedules], "one the server stopped offering")
    }

    /// What More lists goes on the bar, a plugin's page too, and what stands there More leaves out.
    func testWhatMoreListsGoesOnTheBar() async throws {
        let model = model()
        model.start()
        let listed = await wait { model.navKnown && model.synced && model.homeListing.personalHub && model.homeListing.transcription }
        XCTAssertTrue(listed)
        let overview = HomeTabID.plugin("dashboard/overview")
        XCTAssertEqual(
            model.morePlaces.filter { if case .plugin = $0 { false } else { true } },
            [.calendar, .schedules, .history, .pins, .command, .settings])
        XCTAssertEqual(model.morePlaces.filter { if case .plugin = $0 { true } else { false } }, model.uiSlot("nav").map { .plugin($0.id) })
        XCTAssertTrue(model.morePlaces.contains(overview))
        XCTAssertEqual([.voice, .pins, .command, .schedules, overview].map(model.acts), [true, true, true, false, false])
        model.bar.add(overview)
        XCTAssertEqual(model.barPlaces(), [.inbox, .tasks, .voice, overview, .more])
        XCTAssertFalse(model.morePlaces.contains(overview))
        XCTAssertEqual(model.title(overview), "Overview")
        // Over the five, it stays in More.
        model.bar.add(.schedules)
        XCTAssertTrue(model.barPlaces().count == 5 && model.morePlaces.contains(.schedules))
        model.bar.remove(.schedules)

        // Calendar from More opens every task's, not a project's left open on Tasks.
        model.tab = .tasks
        model.push(.projectTasks("shop"))
        model.tab = .more
        model.perform(.calendar)
        UserDefaults.standard.removeObject(forKey: "tasksCalendar")
        XCTAssertEqual(model.tab, .tasks)
        XCTAssertTrue(model.stacks.isEmpty)

        // A screen opened from a place on the bar stays there; a chat opens on Inbox.
        model.tab = overview
        model.push(.schedules)
        XCTAssertEqual(model.tab, overview)
        XCTAssertEqual(model.stacks, [overview: [.schedules]])
        model.push(.topic("t-coach"))
        XCTAssertEqual(model.tab, .inbox)

        // The next launch starts there and draws it before the server says anything.
        model.bar.remove(.inbox)
        let next = self.model()
        XCTAssertEqual(next.tab, overview)
        XCTAssertTrue(next.barPlaces().contains(overview))
        XCTAssertTrue(BarLayout.most > next.barPlaces().count && next.allPlaces.contains(overview))
        // A server still starting lists no plugin yet.
        next.takeUi(["type": "ui", "contributions": []])
        XCTAssertTrue(next.barPlaces().contains(overview))
        XCTAssertFalse(NavPage.kept().isEmpty)
        XCTAssertEqual(next.title(overview), "Overview")
        XCTAssertEqual(next.route(overview), .plugin(plugin: "dashboard", page: "overview"))
        // The plugin went: its tab stays until left.
        next.takeUi(["type": "ui", "contributions": [["plugin": "p", "id": "q", "slot": "nav", "label": "Q", "on": ["page": "r"]]]])
        XCTAssertFalse(next.barPlaces().contains(overview))
        XCTAssertTrue(next.tabs.contains { $0.place == overview && $0.id == overview })
        XCTAssertEqual(next.title(overview), "Overview")
        // Another server's app starts afresh.
        next.push(.schedules)
        next.unpair()
        XCTAssertEqual(next.tab, .more)
        XCTAssertTrue(next.stacks.isEmpty && next.navPages.isEmpty)
    }

    /// The tab on screen keeps its identity whatever changes on the bar, and no two share one: a new identity draws its
    /// screen again, or blank.
    func testTheTabOnScreenKeepsItsPlaceAsTheBarChanges() {
        let model = model()
        func ids() -> [HomeTabID] { model.tabs.map(\.id) }
        func places() -> [HomeTabID] { model.tabs.map(\.place) }
        model.bar = BarLayout(stored: "pins,schedules,history,settings,more")
        model.tab = .settings
        // Settings leaves the bar while it shows, and another takes its room.
        model.bar.remove(.settings)
        XCTAssertEqual(ids(), [.pins, .schedules, .history, .settings, .more])
        model.takeUi(["type": "ui", "contributions": [["plugin": "p", "id": "q", "slot": "nav", "label": "Q", "on": ["page": "r"]]]])
        model.bar.add(.plugin("p/q"))
        XCTAssertEqual(places(), [.pins, .schedules, .history, .settings, .more])
        XCTAssertEqual(ids(), places())
        model.tab = .more
        XCTAssertEqual(places(), [.pins, .schedules, .history, .plugin("p/q"), .more])
        XCTAssertEqual(ids(), places())
        // Inbox takes the last one's place, and holds it as another goes and comes.
        model.tab = .inbox
        XCTAssertEqual(places(), [.pins, .schedules, .history, .inbox, .more])
        XCTAssertEqual(ids(), [.pins, .schedules, .history, .plugin("p/q"), .more])
        model.bar.remove(.pins)
        XCTAssertEqual(places(), [.schedules, .history, .inbox, .more])
        XCTAssertEqual(ids(), [.schedules, .history, .plugin("p/q"), .more])
        model.bar.add(.inbox)
        XCTAssertEqual(places(), [.schedules, .history, .inbox, .more])
        XCTAssertEqual(ids(), [.schedules, .history, .plugin("p/q"), .more])
        // An action's moment moves nothing.
        model.tab = .pins
        XCTAssertEqual(places(), [.schedules, .history, .inbox, .more])
        model.tab = .inbox
        XCTAssertEqual(ids(), [.schedules, .history, .plugin("p/q"), .more])
        model.tab = .schedules
        XCTAssertEqual(places(), [.schedules, .history, .plugin("p/q"), .inbox, .more])
        XCTAssertEqual(ids(), places())
        // From one off the bar straight to another, the tab stays and shows the next.
        model.bar = BarLayout(stored: "pins,schedules,history,settings,more")
        model.tab = .settings
        model.bar.remove(.settings)
        model.bar.add(.plugin("p/q"))
        model.tab = .inbox
        XCTAssertEqual(places(), [.pins, .schedules, .history, .inbox, .more])
        XCTAssertEqual(model.shownTab, ShownTab(place: .inbox, id: .settings))
        XCTAssertEqual(ids(), [.pins, .schedules, .history, .settings, .more])
    }

    /// A screen open on a tab follows the window as it widens, and is on its tab again as it narrows.
    func testATabsScreenIsKeptAcrossTheLayouts() {
        let model = model()
        model.tab = .tasks
        model.push(.project("shop"))
        XCTAssertEqual(model.onScreen, .project("shop"))
        model.wide = true
        model.renamedProject(from: "shop", to: "store")
        XCTAssertEqual(model.selection, .project("store"))
        model.wide = false
        XCTAssertEqual(model.tab, .tasks)
        XCTAssertEqual(model.stacks, [.tasks: [.project("store")]])
        XCTAssertTrue(model.path.isEmpty)
    }

    /// Beside a chat a place on the bar opens in the detail, and Calendar opens Tasks in its calendar.
    func testAPlaceOpensBesideTheListOnAWideScreen() {
        let model = model()
        model.wide = true
        model.perform(.schedules)
        XCTAssertEqual(model.selection, .schedules)
        model.takeUi(["type": "ui", "contributions": [["plugin": "p", "id": "q", "slot": "nav", "label": "Q", "on": ["page": "r"]]]])
        model.perform(.plugin("p/q"))
        XCTAssertEqual(model.selection, .plugin(plugin: "p", page: "r"))
        model.perform(.calendar)
        XCTAssertEqual(model.selection, .tasks)
        XCTAssertTrue(UserDefaults.standard.bool(forKey: "tasksCalendar"))
        UserDefaults.standard.removeObject(forKey: "tasksCalendar")
        XCTAssertFalse(model.morePlaces.contains(.inbox))
    }

    func testAPlaceOffTheBarOpensFromMore() {
        let model = model()
        model.bar.remove(.inbox)
        model.bar.remove(.tasks)
        model.tab = .more
        UserDefaults.standard.set(true, forKey: "tasksCalendar")
        model.perform(.tasks)
        XCTAssertEqual(model.morePath, [.tasks])
        XCTAssertEqual(model.tab, .more)
        XCTAssertFalse(UserDefaults.standard.bool(forKey: "tasksCalendar"), "Tasks opens in its list")
        model.morePath = []
        model.perform(.calendar)
        XCTAssertEqual(model.morePath, [.tasks])
        XCTAssertTrue(UserDefaults.standard.bool(forKey: "tasksCalendar"))
        UserDefaults.standard.removeObject(forKey: "tasksCalendar")
        model.path = [.history]
        model.perform(.inbox)
        XCTAssertEqual(model.tab, .inbox)
        XCTAssertTrue(model.path.isEmpty, "Inbox opens on its list")
        // A chat open beside the list stays on screen as the window narrows.
        model.tab = .more
        model.wide = true
        model.selection = .history
        model.wide = false
        XCTAssertEqual(model.path, [.history])
        XCTAssertEqual(model.tab, .inbox)
        XCTAssertEqual(self.model().tab, .more, "a launch with Inbox off the bar starts elsewhere")
    }

    func testASectionStaysAsTheOwnerFoldedIt() {
        let review = StateGroup(id: "review", title: "Review", topics: ["a"], folds: false)
        let settled = StateGroup(id: "settled", title: "Settled", topics: ["b"], folds: true)
        var folds = SectionFolds("")
        XCTAssertTrue(folds.open(review))
        XCTAssertFalse(folds.open(settled))
        folds.toggle(review)
        folds.toggle(settled)
        let kept = SectionFolds(folds.raw)
        XCTAssertFalse(kept.open(review))
        XCTAssertTrue(kept.open(settled))
        folds.toggle(review)
        XCTAssertTrue(folds.open(review))
    }

    func testTheKitSectionsFoldSnoozedAndSettledAndSnoozeOffersItsChoices() async throws {
        MockSocket.snoozed = ["t-pantry": MockSocket.base + 3_600_000]
        MockSocket.settledChats = ["t-docs"]
        defer {
            MockSocket.snoozed = [:]
            MockSocket.settledChats = []
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let grouped = await wait { model.stateGroups.contains { $0.id == "snoozed" } }
        XCTAssertNotNil(model.homeListing.topics["t-pantry"]?.snoozedUntilMs, "the topic carries its snooze")
        XCTAssertTrue(grouped, "\(model.stateGroups.map { "\($0.id)=\($0.topics)" })")
        let groups = model.stateGroups
        XCTAssertEqual(groups.first { $0.topics.contains("t-pantry") }?.id, "snoozed")
        XCTAssertEqual(groups.first { $0.topics.contains("t-docs") }?.id, "settled")
        XCTAssertTrue(groups.filter { $0.id == "snoozed" || $0.id == "settled" }.allSatisfy(\.folds))
        XCTAssertFalse(groups.filter { $0.id != "snoozed" && $0.id != "settled" }.contains { $0.folds })
        model.askSnooze("t-pantry")
        XCTAssertEqual(model.snoozing?.choices.first?.id, "hour")
        XCTAssertEqual(model.snoozing?.choices.last?.id, "custom")
        await model.setSnoozed(topic: "t-pantry", until: nil)
        let back = await wait { !(model.stateGroups.first { $0.id == "snoozed" }?.topics.contains("t-pantry") ?? false) }
        XCTAssertTrue(back)
    }

    func testByProjectFoldsSnoozedAndSettledOutOfTheirProjectsAndCountsTheRest() async throws {
        MockSocket.snoozed = ["t-pantry": MockSocket.base + 3_600_000]
        MockSocket.settledChats = ["t-docs"]
        defer {
            MockSocket.snoozed = [:]
            MockSocket.settledChats = []
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let away = await wait { model.projectLayout.away.contains { $0.id == "snoozed" } }
        XCTAssertTrue(away, "\(model.projectLayout.away.map { "\($0.id)=\($0.topics)" })")
        let layout = model.projectLayout
        XCTAssertEqual(layout.away.first { $0.id == "snoozed" }?.topics, ["t-pantry"])
        XCTAssertEqual(layout.away.first { $0.id == "settled" }?.topics, ["t-docs"])
        XCTAssertTrue(layout.away.allSatisfy(\.folds))
        let shown = layout.tree.sections.flatMap { $0.topics.map(\.id) }
        XCTAssertFalse(shown.contains("t-pantry"))
        XCTAssertFalse(shown.contains("t-docs"))
        // A project's chat count is what it shows.
        for section in layout.tree.sections {
            XCTAssertEqual(model.summaries[section.title]?.chats.count, section.topics.count, section.title)
        }
    }
}

extension AppModelTests {
    /// A new agent's chat opens before the agent is bound: its model comes without leaving the chat.
    func testANewChatsModelIsReadAgainAsTheAgentIsBound() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        var info = Topic(id: "t-running", title: "New")
        let unbound = ChatFacts.Moment(topic: info.id, info: info, running: true)
        info.conversation = "hash"
        XCTAssertNotEqual(unbound, ChatFacts.Moment(topic: info.id, info: info, running: true), "bound alone reads")

        // Asked again while a read that fails is out: it goes once more.
        MockSocket.unbound = [info.id: 1]
        addTeardownBlock { @MainActor in MockSocket.unbound = [:] }
        let facts = ChatFacts()
        facts.read(model, topic: info.id)
        facts.progressed(model, topic: info.id)
        let read = await wait { facts.modelName != nil }
        XCTAssertTrue(read)
        XCTAssertEqual(MockSocket.unbound[info.id], 0)
        // A tool call is progress too, off the feed of a running chat.
        let working = model.state.topics.values.first { !$0.tools.isEmpty }
        let feed = model.feed(try XCTUnwrap(working, "the mock has a chat at work").id)
        XCTAssertNotNil(ChatFacts.Progress(feed).tool)
    }

    /// `/model` and `/effort` run no turn: the server's word that the choice changed reads it again.
    func testAModelSwitchedByAMessageShowsByItself() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let topic = "t-lead"
        addTeardownBlock { @MainActor in
            MockSocket.agentChoices[topic] = nil
            MockSocket.choiceMs[topic] = nil
        }
        func moment() -> ChatFacts.Moment { .init(topic: topic, info: model.state.topics[topic], running: false) }
        let facts = ChatFacts()
        facts.read(model, topic: topic)
        let read = await wait { facts.modelName != nil }
        XCTAssertTrue(read)
        XCTAssertNotEqual(facts.modelName, "Sonnet 5")

        // Each alone moves the moment the chips read at.
        let first = moment()
        model.send(text: "/model Sonnet 5", topic: topic)
        let toldModel = await wait { moment() != first }
        XCTAssertTrue(toldModel)
        facts.read(model, topic: topic)
        let newModel = await wait { facts.modelName == "Sonnet 5" }
        XCTAssertTrue(newModel)

        let second = moment()
        model.send(text: "/effort low", topic: topic)
        let toldEffort = await wait { moment() != second }
        XCTAssertTrue(toldEffort)
        facts.read(model, topic: topic)
        let newEffort = await wait { facts.effort == "low" }
        XCTAssertTrue(newEffort)
    }

    /// An agent's details list the logins it can go on with; another restarts it, asking first while it works.
    func testAnotherLoginRestartsTheAgent() async throws {
        let own: JSON = [["provider": "claude", "source": "own"]]
        MockSocket.createdLogins = ["t-checklist": own, "t-running": own]
        addTeardownBlock { @MainActor in
            MockSocket.createdLogins = [:]
            MockSocket.restarted = [:]
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        await model.refreshLaunchOptions()
        func logins(_ id: String) async -> AgentLogins {
            let reader = AgentInfoReader(topic: id)
            await reader.read(model, asked: false)
            return AgentLogins(.init(model, model.state.topics[id], reader.info))
        }
        let before = await logins("t-checklist")
        XCTAssertEqual(before.entries.map(\.source), ["own", "coordinator"])
        XCTAssertEqual(before.current?.source, "own")
        XCTAssertFalse(before.note.isEmpty)
        let coordinator = try XCTUnwrap(before.entries.last)
        let asks = await model.restart(topic: "t-checklist", login: coordinator)
        XCTAssertFalse(asks)
        XCTAssertEqual(model.toast?.text.hasSuffix(" goes on with \(coordinator.label)"), true, model.toast?.text ?? "")
        let after = await logins("t-checklist")
        XCTAssertEqual(after.current?.source, "coordinator")
        // Working, it is asked about first, and nothing changed.
        let busy = await model.restart(topic: "t-running", login: coordinator)
        XCTAssertTrue(busy)
        XCTAssertEqual(MockSocket.createdLogins["t-running"], own)
        XCTAssertTrue(restartQuestion(name: "Docs", headless: nil, login: coordinator.label).contains(coordinator.label))
        // A server that takes none shows it in words.
        var asked = AgentLogins.Asked(model, model.state.topics["t-checklist"], AgentInfoReader(topic: "t-checklist").info)
        asked.restartLogin = false
        XCTAssertTrue(AgentLogins(asked).entries.isEmpty)
    }

    /// The info sheet's read out as the choice changes may be from before it: another follows, never joined to that one.
    func testAChoiceChangedDuringTheInfoSheetsReadIsReadAgain() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        addTeardownBlock { @MainActor in MockSocket.unbound = [:] }
        for _ in 0..<10 {
            MockSocket.unbound = ["t-lead": 1]
            let reader = AgentInfoReader(topic: "t-lead")
            let first = Task(priority: .background) { await reader.read(model, asked: false) }
            while MockSocket.unbound["t-lead"] == 1 { await Task.yield() }
            await Task(priority: .userInitiated) { await reader.changed(model) }.value
            await first.value
            XCTAssertNotNil(reader.info, "the second read's")
        }
    }

    /// While a turn runs its figures are read again by themselves; nothing else tells of them then.
    func testARunningTurnsFiguresAreReadAgain() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let topic = "t-lead"
        let facts = ChatFacts()
        let usual = ChatFacts.rereadNanoseconds
        ChatFacts.rereadNanoseconds = 50_000_000
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 370, height: 400))
        let reader = FactsReader(facts: facts, topic: topic, info: model.state.topics[topic], running: true)
        window.rootViewController = UIHostingController(rootView: Color.clear.modifier(reader).environment(model))
        window.makeKeyAndVisible()
        addTeardownBlock { @MainActor in
            window.isHidden = true
            ChatFacts.rereadNanoseconds = usual
            MockSocket.agentChoices[topic] = nil
        }
        let opened = await wait { facts.modelName != nil }
        XCTAssertTrue(opened)
        MockSocket.agentChoices[topic] = (name: "Sonnet 5", effort: "low")
        let again = await wait { facts.modelName == "Sonnet 5" }
        XCTAssertTrue(again)
    }

    /// The chat's screen reads again by itself: as the server tells of a switch, and back online
    /// after a read the connection took with it.
    func testAReadLostToADisconnectIsRepeatedOnceOnline() async throws {
        let paths = FakePaths()
        let model = model(paths: paths)
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let topic = "t-lead"
        let facts = ChatFacts()
        struct Chat: View {
            @Environment(AppModel.self) private var model
            let facts: ChatFacts
            let topic: String

            var body: some View {
                Color.clear.modifier(FactsReader(facts: facts, topic: topic, info: model.state.topics[topic], running: false))
            }
        }
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 370, height: 400))
        window.rootViewController = UIHostingController(rootView: Chat(facts: facts, topic: topic).environment(model))
        window.makeKeyAndVisible()
        addTeardownBlock { @MainActor in
            window.isHidden = true
            MockSocket.agentChoices[topic] = nil
            MockSocket.choiceMs[topic] = nil
            MockSocket.unanswered = [:]
        }
        let opened = await wait { facts.modelName != nil }
        XCTAssertTrue(opened)
        model.send(text: "/effort low", topic: topic)
        let told = await wait { facts.effort == "low" }
        XCTAssertTrue(told, "read as the server tells of it")

        MockSocket.unanswered[topic] = 1
        model.send(text: "/model Sonnet 5", topic: topic)
        let lost = await wait { MockSocket.unanswered[topic] == 0 }
        XCTAssertTrue(lost)
        XCTAssertNotEqual(facts.modelName, "Sonnet 5")
        let first = try XCTUnwrap(MockSocket.live)
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["en0"]))
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["pdp_ip0"]))
        let back = await wait { MockSocket.live !== first && model.isOnline }
        XCTAssertTrue(back)
        let read = await wait { facts.modelName == "Sonnet 5" }
        XCTAssertTrue(read)
    }
}
