import SwiftUI
import UIKit
import VendettaKit
import XCTest

@testable import Vendetta

/// The chats read from the message log, against the mock's two computers (`MockLog`): the list, reading one, a computer
/// that can't be reached, catching up, and what this phone keeps.
@MainActor
final class LogTests: XCTestCase {
    private var directory: URL!
    private var log: MockLog { MockLog.shared }
    private let parity = LogName(worker: MockLog.desk, chat: "c-parity")
    private let long = LogName(worker: MockLog.desk, chat: "c-long")
    private let boiler = LogName(worker: MockLog.attic, chat: "c-attic")
    private let paritySays = ["Bring the web client level", "3 tool calls: Bash ×2, Read · 1 failed", "It is **level** now."]
    private let options = RowsOptions(rows: .max, showThinking: true, showToolCalls: true)

    override func setUp() async throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        MockSocket.resetRecords()
        MockList.reset()
        MockLog.reset()
    }

    override func tearDown() async throws { try? FileManager.default.removeItem(at: directory) }

    /// The app, connected: the same phone again each time, or another computer's model by its folder.
    private func start(_ computer: String? = nil) async -> AppModel {
        // `self.` by name: without it Xcode 26.6 never ends compiling this file.
        let directory: URL = computer.map { self.directory.appendingPathComponent($0) } ?? self.directory
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(
                StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        await wait("online") { model.isOnline && model.synced }
        return model
    }

    private func wait(_ what: String, line: UInt = #line, _ check: () -> Bool) async {
        let end = Date().addingTimeInterval(30)
        while !check(), Date() < end { try? await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(check(), what, line: line)
    }

    /// What a chat shows, in order: its messages and the quiet lines between them.
    private func shown(_ view: LogView) -> [String] {
        guard let drawn = view.drawn else { return [] }
        let texts = Dictionary(uniqueKeysWithValues: drawn.rows.shown.map { ($0.id, $0.text) })
        return LogItems.of(drawn, olderLoading: view.loadingOlder, olderRefused: view.olderRefused).compactMap { item in
            if let line = LogItems.line(item.id, drawn.rows.lines) { return line.what.isEmpty ? line.lead : "\(line.lead): \(line.what)" }
            return texts[item.id]
        }
    }

    func testListsEveryComputersChatsTheLastActiveFirstAndFindsOne() async throws {
        let model = await start()
        XCTAssertEqual(log.asks().count, 0, "nothing is asked before the list is looked at")
        model.log.showList()
        await wait("listed") { model.log.list?.chats.count == 3 }
        let chats = try XCTUnwrap(model.log.list?.chats)
        XCTAssertEqual(chats.map(\.title), ["Web client parity", "Boiler schedule", "Spring migration"])
        XCTAssertEqual(chats.map { $0.place.map(\.text) }, [["desk", "vendetta"], ["attic offline", "house"], ["desk", "billing"]])
        XCTAssertEqual(chats.map { $0.asOf != nil }, [false, true, false])
        model.log.query = " BILL"
        await wait("found") { model.log.list?.chats.map(\.title) == ["Spring migration"] }
        model.log.query = "cellar"
        await wait("none found") { model.log.list?.instead?.title == "No matches" }
        XCTAssertTrue(log.asks("page").allSatisfy { ($0["args"]["limit"].int ?? 50) <= 50 })
    }

    func testReadsAChatInTheLogsOrderAndAsksNothingOnceClosed() async throws {
        let model = await start()
        let view = model.log.show(parity, options)
        await wait("read") { self.shown(view) == self.paritySays }
        XCTAssertEqual(view.drawn?.says.title, "Web client parity")
        let chat = try XCTUnwrap(view.drawn?.says.chat)
        XCTAssertNil(model.liveChat(chat), "no live chat has its conversation")
        guard case .object(var live) = MockSocket.topic("t-parity", "Web client parity", "idle", group: "g-mux") else { return XCTFail("a topic") }
        live["fleet_key"] = "fleet-t-running"
        try XCTUnwrap(MockSocket.live).event(["type": "topic", "topic": .object(live)])
        await wait("its live chat opens from it") { model.liveChat(chat) == "t-parity" }
        // Nothing offers to be listened to: that reads a chat the app follows.
        let rows = LogItems.of(view.drawn, olderLoading: false, olderRefused: false).compactMap { item -> [Message]? in
            guard case .row(let look) = item.look else { return nil }
            return look.row.messages
        }
        XCTAssertEqual(rows.joined().map(\.mayBeSpoken), [false, false])
        // A reply written meanwhile comes by itself.
        log.say("c-parity", "And the tests pass.")
        await wait("the reply") { self.shown(view).last == "And the tests pass." }
        await wait("asked to be told again") { self.log.asks("changes").last?["args"]["at"]["rev"].int ?? 0 > 0 }
        model.log.hide(parity)
        let before = log.asks().count
        log.say("c-parity", "Unseen")
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(log.asks().count, before, "closed, it is asked about no more")
    }

    func testShowsALongChatsNewestPageThenTheEarlierOnes() async throws {
        let model = await start()
        let view = model.log.show(long, options)
        await wait("the newest page") { self.shown(view).count == 50 }
        XCTAssertEqual(shown(view).first, "Migration step 71")
        XCTAssertEqual(log.asks("page").count { $0["args"]["chat"].string == "c-long" }, 1, "no more than the newest page by itself")
        model.log.older(view)
        XCTAssertTrue(view.loadingOlder)
        await wait("the page before") { self.shown(view).count == 100 && !view.loadingOlder }
        // One that is refused says so, and can be asked for again.
        log.refuse("page", "No")
        model.log.older(view)
        await wait("refused") { view.olderRefused }
        XCTAssertFalse(view.loadingOlder)
        XCTAssertEqual(model.toast?.text, "Earlier messages couldn't be read")
        log.refuse("page", nil)
        model.log.older(view)
        await wait("the first page") { self.shown(view).count == 120 }
        XCTAssertEqual(shown(view).first, "Migration step 1")
        XCTAssertEqual(view.drawn?.more, false)
        XCTAssertFalse(view.olderRefused)
    }

    func testSaysAsOfWhenItShowsAChatWhoseComputerCantBeReachedWithItsPicture() async throws {
        let model = await start()
        let view = model.log.show(boiler, options)
        await wait("read") { self.shown(view) == ["This is the dial", "Set it to 19 degrees."] }
        await wait("as of") { view.drawn?.says.above.first?.title.hasPrefix("attic can't be reached. This is the chat as of ") == true }
        let blob = try XCTUnwrap(view.drawn?.rows.shown.first?.blobs.first)
        let url = await model.blobURL(blob.id)
        let data = try Data(contentsOf: XCTUnwrap(url))
        XCTAssertNotNil(UIImage(data: data))
        XCTAssertEqual(log.asks("file").map { $0["args"]["offset"].int }, [0, 40, 70])
        // Once here, it is not asked for again.
        _ = await model.blobURL(blob.id)
        XCTAssertEqual(log.asks("file").count, 3)
        log.reach(MockLog.attic, asOf: nil)
        await wait("reached") { view.drawn?.says.above.isEmpty == true }
    }

    func testSaysItIsCatchingUpWhileTheServerHasYetToComeAsFar() async throws {
        let model = await start()
        let view = model.log.show(parity, options)
        await wait("read") { self.shown(view) == self.paritySays && view.drawn?.says.above.isEmpty == true }
        log.behind(MockLog.desk, true)
        await wait("catching up") { view.drawn?.says.above.map(\.title) == ["Catching up"] }
        XCTAssertEqual(shown(view), paritySays, "what is there stays")
        log.behind(MockLog.desk, false)
        await wait("caught up") { view.drawn?.says.above.isEmpty == true }
    }

    func testOpensAChatFromThisPhoneBeforeTheServerAnswersAndUnpairingRemovesIt() async throws {
        let first = await start()
        let read = first.log.show(parity, options), picture = first.log.show(boiler, options)
        await wait("read") { self.shown(read) == self.paritySays && self.shown(picture).count == 2 }
        let blob = try XCTUnwrap(picture.drawn?.rows.shown.first?.blobs.first)
        _ = await first.blobURL(blob.id)
        first.flush()
        let kept = LogStore(beside: first.persistence)
        XCTAssertTrue(kept.load().contains("It is **level** now."))

        log.hold(["computers", "chats", "changes", "page"])
        let model = await start()
        let view = model.log.show(parity, options)
        model.log.showList()
        await wait("from this phone") { self.shown(view) == self.paritySays && model.log.list?.chats.count == 3 }
        XCTAssertEqual(view.drawn?.says.title, "Web client parity")
        XCTAssertNotNil(model.blobs.url(blob.id))

        model.unpair()
        XCTAssertNil(model.log.list)
        XCTAssertNil(view.drawn)
        XCTAssertFalse(FileManager.default.fileExists(atPath: kept.url.path))
        XCTAssertNil(model.blobs.url(blob.id))
        // Nor does the app leaving the foreground write it again.
        model.flush()
        XCTAssertFalse(FileManager.default.fileExists(atPath: kept.url.path))
    }

    func testTellsADeletedChatAndOneThatCantBeRead() async throws {
        log.refuse("page", "No")
        let model = await start()
        let view = model.log.show(parity, options)
        await wait("unread") { view.drawn?.says.instead?.title == "This chat couldn't be read" }
        XCTAssertEqual(view.drawn?.says.instead?.again, true)
        log.refuse("page", nil)
        model.log.retry(view)
        await wait("read") { self.shown(view) == self.paritySays }
        model.flush()
        log.delete("c-parity")
        await wait("deleted") { view.drawn?.says.instead?.title == "This chat was deleted" }
        XCTAssertEqual(shown(view), [])
        model.log.showList()
        await wait("off the list") { model.log.list?.chats.count == 2 }
        model.flush()
        XCTAssertFalse(LogStore(beside: model.persistence).load().contains("It is **level** now."))
    }

    func testCallsAChatBegunSinceDeletedOnlyWhenTheListSaysSo() async throws {
        let first = await start()
        first.log.showList()
        await wait("listed") { first.log.list?.chats.count == 3 }
        first.flush()
        for action in ["computers", "changes", "page", "chats"] { log.refuse(action, "No") }
        let model = await start()
        let view = model.log.show(LogName(worker: MockLog.desk, chat: "c-new"), options)
        await wait("unread") { view.drawn?.says.instead?.title == "This chat couldn't be read" }
        for action in ["computers", "changes", "chats"] { log.refuse(action, nil) }
        model.log.retry(view)
        await wait("deleted") { view.drawn?.says.instead?.title == "This chat was deleted" }
    }

    func testADeletedChatsPicturesGoFromThisPhoneToo() async throws {
        let first = await start()
        let view = first.log.show(boiler, options)
        await wait("read") { self.shown(view).count == 2 }
        let blob = try XCTUnwrap(view.drawn?.rows.shown.first?.blobs.first)
        _ = await first.blobURL(blob.id)
        first.blobs.store(id: "m-1", data: Data([1]), mime: "image/png")
        first.log.showList()
        await wait("listed") { first.log.list?.chats.count == 3 }
        first.flush()
        first.log.hide(boiler)
        first.log.hideList()
        // Deleted while no app looked, in a log that tells of none, and not open as it learns of it.
        log.delete("c-attic", anew: true)
        let model = await start()
        XCTAssertNotNil(model.blobs.url(blob.id))
        model.log.showList()
        await wait("gone") { model.blobs.url(blob.id) == nil }
        XCTAssertNotNil(model.blobs.url("m-1"))
    }

    func testClosingAChatAndUnpairingAtOnceWritesNothingBack() async throws {
        let model = await start()
        let view = model.log.show(parity, options)
        await wait("read") { self.shown(view) == self.paritySays }
        model.log.hide(parity)
        model.unpair()
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertFalse(FileManager.default.fileExists(atPath: LogStore(beside: model.persistence).url.path))
    }

    func testTellsAChatDeletedWhereTheLogIsReadAnew() async throws {
        let model = await start()
        let view = model.log.show(parity, options)
        await wait("read") { self.shown(view) == self.paritySays }
        log.delete("c-parity", anew: true)
        await wait("deleted") { view.drawn?.says.instead?.title == "This chat was deleted" }
    }

    func testOffersToTryAgainWhereTheChatsCantBeListed() async throws {
        log.refuse("computers", "The log is away")
        let model = await start()
        model.log.showList()
        await wait("refused") { model.log.list?.instead?.hint == "The log is away" }
        XCTAssertEqual(model.log.list?.instead?.again, true)
        log.refuse("computers", nil)
        model.log.refresh()
        await wait("listed") { model.log.list?.chats.count == 3 }
    }

    func testAsksAgainByItselfForWhatIsNewOnceARefusalIsOver() async throws {
        let model = await start()
        let view = model.log.show(parity, options)
        await wait("read") { self.shown(view) == self.paritySays }
        log.refuse("changes", "No")
        log.say("c-parity", "Said meanwhile")
        await wait("refused") { view.drawn?.says.above.first?.again == true }
        log.refuse("changes", nil)
        await wait("read again") { self.shown(view).last == "Said meanwhile" && view.drawn?.says.above.isEmpty == true }
    }

    func testNamesAComputerWhoseChatsCantBeReadUntilTheyCan() async throws {
        log.fail(MockLog.desk, true)
        let model = await start()
        model.log.showList()
        await wait("named") {
            model.log.list?.above?.title == "The chats on desk can't be read right now. Newer ones may be missing here."
        }
        XCTAssertEqual(model.log.list?.chats.map(\.title), ["Boiler schedule"])
        log.fail(MockLog.desk, false)
        await wait("read again") { model.log.list?.above == nil && model.log.list?.chats.count == 3 }
        // It breaks while the list is on screen, and nothing says that computers came or went.
        log.fail(MockLog.desk, true)
        await wait("named again") { model.log.list?.above?.title.hasPrefix("The chats on desk can't be read") == true }
        XCTAssertEqual(model.log.list?.chats.count, 3)
        log.fail(MockLog.desk, false)
        await wait("read once more") { model.log.list?.above == nil }
    }

    /// Someone reading further up stays there while the chat is read again; too far behind, it goes to its newest messages.
    func testAChatReadAgainKeepsTheReadersPlaceUntilTooMuchIsNew() async throws {
        let model = await start()
        let view = model.log.show(long, options)
        let (window, chat) = try await screen(long, model)
        defer { (window.isHidden, window.rootViewController) = (true, nil) }
        chat.setContentOffset(CGPoint(x: 0, y: chat.contentSize.height * 0.6), animated: false)
        chat.layoutIfNeeded()
        let row = try XCTUnwrap(view.drawn?.rows.rows.map(\.id).first { self.top(of: $0, chat) ?? -1 > 200 })
        let place = try XCTUnwrap(top(of: row, chat))
        log.say("c-long", "More", times: 80, anew: true)
        await wait("read again") { self.shown(view).count { $0 == "More" } == 80 && chat.numberOfItems(inSection: 0) > 130 }
        chat.layoutIfNeeded()
        XCTAssertEqual(try XCTUnwrap(top(of: row, chat)), place, accuracy: 1)
        XCTAssertEqual(view.drawn?.jumped, 0)

        let much = Array(repeating: "Much more", count: 40).joined(separator: " ")
        log.say("c-long", much, times: 2001, anew: true)
        let moved = "So much is new here that the chat moved to its newest messages."
        await wait("moved") { view.drawn?.says.above.map(\.title) == [moved] && self.atEnd(chat) }
        XCTAssertEqual(shown(view), Array(repeating: much, count: 50))
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(view.drawn?.says.above.map(\.title), [moved], "it asked for no older ones by itself")
        XCTAssertTrue(atEnd(chat))
        // So again while the last is still told.
        chat.setContentOffset(CGPoint(x: 0, y: chat.contentSize.height * 0.5), animated: false)
        chat.layoutIfNeeded()
        XCTAssertFalse(atEnd(chat))
        log.say("c-long", "And more", times: 2001, anew: true)
        await wait("moved again") { self.shown(view).last == "And more" && self.atEnd(chat) }
        XCTAssertEqual(view.drawn?.says.above.map(\.title), [moved])
        chat.setContentOffset(CGPoint(x: 0, y: -chat.adjustedContentInset.top), animated: false)
        await wait("older ones") { self.shown(view).count > 50 && view.drawn?.says.above.isEmpty == true }
    }

    /// A chat's own screen, drawn and at its end.
    private func screen(_ name: LogName, _ model: AppModel) async throws -> (UIWindow, ChatCollectionView) {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let window = UIWindow(windowScene: scene)
        window.rootViewController = UIHostingController(
            rootView: NavigationStack { LogChatView(name: name) }.environment(model).environment(AudioPlayback()))
        window.makeKeyAndVisible()
        func list(_ view: UIView) -> ChatCollectionView? { view as? ChatCollectionView ?? view.subviews.lazy.compactMap(list).first }
        await wait("drawn") { list(window).map { $0.numberOfItems(inSection: 0) > 50 && self.atEnd($0) } == true }
        return (window, try XCTUnwrap(list(window)))
    }

    private func atEnd(_ list: UICollectionView) -> Bool {
        list.contentSize.height > list.bounds.height && list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.maxY < 2
    }

    /// Where a row starts on the screen.
    private func top(of id: String, _ list: ChatCollectionView) -> CGFloat? {
        let index = (list.collectionViewLayout as? ChatLayout)?.ids.firstIndex(of: id)
        return index.flatMap { list.layoutAttributesForItem(at: IndexPath(item: $0, section: 0)) }.map { $0.frame.minY - list.contentOffset.y }
    }

    /// As the app's root does when a notification leads to another computer.
    struct Switching: View {
        @Observable @MainActor final class Shown {
            var model: AppModel
            init(_ model: AppModel) { self.model = model }
        }
        let shown: Shown
        let old: AppModel
        let chat: LogName

        var body: some View {
            Group {
                if shown.model === old {
                    NavigationStack { LogListView(query: "") }.overlay { LogChatView(name: chat) }
                } else {
                    Color.clear
                }
            }
            .id(ObjectIdentifier(shown.model))
            .environment(shown.model)
            .environment(AudioPlayback())
        }
    }

    func testMovingToAnotherComputerClosesTheScreensOfTheOneLeft() async throws {
        let (old, new) = (await start(), await start("other"))
        let shown = Switching.Shown(old)
        let window = UIWindow(windowScene: try XCTUnwrap(UIApplication.shared.connectedScenes.lazy.compactMap { $0 as? UIWindowScene }.first))
        window.rootViewController = UIHostingController(rootView: Switching(shown: shown, old: old, chat: parity))
        window.makeKeyAndVisible()
        defer { (window.isHidden, window.rootViewController) = (true, nil) }
        await wait("listed and read") { old.log.list?.chats.count == 3 && self.log.asks("page").count == 1 }
        shown.model = new
        await wait("left") {
            // Closed there, it is read anew.
            defer { old.log.hide(self.parity) }
            return old.log.show(self.parity, self.options).drawn == nil
        }
        new.log.showList()
        await wait("listed on the other") { new.log.list?.chats.count == 3 }
    }

    /// The screens themselves: the chat at its end, and older messages by themselves at its top, the place held.
    func testTheChatOpensAtItsEndAndReadsTheEarlierOnesAtItsTop() async throws {
        let model = await start()
        let (window, chat) = try await screen(long, model)
        defer { (window.isHidden, window.rootViewController) = (true, nil) }
        func pages() -> Int { log.asks("page").count { $0["args"]["chat"].string == "c-long" } }
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(pages(), 1, "read to its end, it asks for no more")
        let height = chat.contentSize.height
        chat.setContentOffset(CGPoint(x: 0, y: -chat.adjustedContentInset.top), animated: false)
        await wait("earlier ones") { pages() >= 2 && chat.contentSize.height > height + 500 }
        XCTAssertGreaterThan(chat.contentOffset.y, 300, "what was read stays in place under the new ones")
    }
}
