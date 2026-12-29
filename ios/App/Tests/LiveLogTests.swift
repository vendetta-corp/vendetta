import SwiftUI
import UIKit
import VendettaKit
import XCTest

@testable import Vendetta

/// An app's chat drawn from the message log (docs/app-protocol.md, "A live chat from the log"), against `MockLog`: its
/// rows and what comes live as one chat, the list, reading and replying. What is drawn when is the kit's
/// (crates/kit/src/live_log_tests.rs).
@MainActor
final class LiveLogTests: XCTestCase {
    private let topic = "t-audit", chat = "c-parity"
    private var directory: URL!
    private let muted = MockSocket.muted
    private var log: MockLog { MockLog.shared }
    private let rows = ["Bring the web client level", "⏺ Bash\n\n⏺ Bash\n\n⏺ Read", "It is **level** now."]

    override func setUp() async throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        MockSocket.resetRecords()
        MockSocket.reads = []
        MockSocket.liveTexts = []
        // Muted, it would have nothing unread.
        MockSocket.muted.remove(topic)
        MockList.reset()
        MockLog.reset()
        LogReader.now = { Date() }
    }

    override func tearDown() async throws {
        MockFleet.setDown(false)
        MockSocket.muted = muted
        MockLog.reset()
        LogReader.now = { Date() }
        try? FileManager.default.removeItem(at: directory)
    }

    /// The app, connected: the same phone again each time.
    private func start(online: Bool = true) async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(
                StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        // Offline, it would connect during a later test and be its `MockSocket.live`.
        addTeardownBlock { @MainActor in model.leave() }
        model.start()
        if online { await wait("online") { model.isOnline && model.synced } }
        return model
    }

    /// The app with the chat open, drawn from the log.
    private func opened(_ chat: String? = nil) async -> AppModel {
        log.live(topic, chat ?? self.chat)
        let model = await start()
        model.log.follow(topic)
        await wait("read") { model.feed(self.topic).isRead && !self.shown(model).isEmpty }
        return model
    }

    private func wait(_ what: String, line: UInt = #line, _ check: () -> Bool) async {
        let end = Date().addingTimeInterval(30)
        while !check(), Date() < end { try? await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(check(), what, line: line)
    }

    /// The connection ends, and none opens until the server is up again.
    private func cut() {
        MockFleet.setDown(true)
        MockSocket.live?.close()
    }

    /// What was asked and drawn so far is done: the reader answers one more `changes`.
    private func settle(_ model: AppModel, line: UInt = #line) async {
        let asked = log.asks("changes").count, drawn = model.feed(topic).drawings
        log.row(chat, "notice", nil, ["name": "follow_up"])
        await wait("settled", line: line) { self.log.asks("changes").count > asked && model.feed(self.topic).drawings > drawn }
    }

    private func drawn(_ model: AppModel) -> ChatRows {
        model.feed(topic).rows(RowsOptions(rows: 200, showThinking: true, showToolCalls: true)) { model.rows(self.topic, $0) }
    }

    /// What the chat shows, in order: its messages and the quiet lines between them.
    private func shown(_ model: AppModel) -> [String] {
        let drawn = drawn(model)
        let quiet = { (after: String) in (drawn.lines[after] ?? []).map { $0.what.isEmpty ? $0.lead : "\($0.lead): \($0.what)" } }
        return quiet("") + drawn.rows.flatMap { row in row.messages.map(\.text) + quiet(row.id) }
    }

    private func unlogged(_ model: AppModel) -> [String] { drawn(model).shown.filter(\.unlogged).map(\.text) }

    /// A message comes live, which the log gets as the rows `sources`.
    private func say(_ text: String, _ source: String, from: String = "agent") {
        let now = JSON.number((Date().timeIntervalSince1970 * 1000).rounded())
        MockSocket.live?.emitMessage(topic: topic, from: from, text: text, extra: [
            "format": from == "agent" ? "markdown" : "plain", "log_chat": .string(chat), "sources": [.string(source)], "said": [now],
        ])
    }

    /// The chat without its `log`, with a message of before.
    private func plain() async -> AppModel {
        let model = await start()
        model.log.follow(topic)
        MockSocket.live?.emitMessage(topic: topic, from: "agent", text: "Before.", extra: ["history": true])
        await wait("its message") { self.shown(model) == ["Before."] }
        return model
    }

    /// Events a test sends go to its own app, though an earlier test's connects again after it.
    func testAnEarlierTestsConnectionIsNotTheLiveOne() async throws {
        let (url, earlier, server) = (URL(string: "wss://mock.invalid/v1")!, MockServer(), MockServer())
        let own = try await server.connect(url)
        let late = try await earlier.connect(url)
        XCTAssertTrue(MockSocket.live === own as AnyObject)
        let again = try await server.connect(url)
        XCTAssertTrue(MockSocket.live === again as AnyObject)
        withExtendedLifetime(late) {}
    }

    func testDrawsItsRowsAndWhatCameLiveUntilItsRowTakesItsPlace() async throws {
        let model = await opened()
        // None of what its messages held before: those have rows.
        XCTAssertEqual(shown(model), rows)
        say("One more thing.", "a/9")
        await wait("live") { self.shown(model) == self.rows + ["One more thing."] }
        let id = drawn(model).shown.last?.id
        log.row(chat, "reply", "One more thing.", ["source": "a/9"])
        log.row(chat, "notice", nil, ["name": "follow_up"])
        await wait("its row") { self.shown(model) == self.rows + ["One more thing.", "Background work ended"] }
        XCTAssertEqual(drawn(model).shown.last?.id, id, "the same entry: nothing moves")
        XCTAssertEqual(drawn(model).shown.last?.replyID, "\(chat).6")
        XCTAssertEqual(unlogged(model), [])
        // Without `log`, from its messages.
        log.live(topic, nil)
        await wait("its messages") { !model.feed(self.topic).isLogged && !self.shown(model).contains("Background work ended") }
        XCTAssertFalse(shown(model).isEmpty)
        XCTAssertNil(model.feed(topic).log)
    }

    func testWithoutALogTheChatIsDrawnFromItsMessagesAndTheLogIsNotAsked() async throws {
        let model = await plain()
        let feed = model.feed(topic)
        MockSocket.live?.emitMessage(topic: topic, from: "agent", text: "Plain.")
        await wait("the message") { self.shown(model) == ["Before.", "Plain."] }
        XCTAssertFalse(feed.isLogged)
        XCTAssertNil(feed.log)
        XCTAssertEqual(feed.drawings, 0)
        XCTAssertEqual(log.asks().count, 0)
        model.markRead(topic)
        await wait("read") { !MockSocket.reads.isEmpty }
        XCTAssertNil(MockSocket.reads.last?["n"].number)
        XCTAssertNil(MockSocket.reads.last?["log_chat"].string)
        XCTAssertEqual(MockSocket.reads.last?["upto"].string, model.state.messages[topic]?.last?.id)
    }

    func testAChatThatGetsItsLogWhileOpenKeepsItsMessagesUntilItsRowsAreRead() async throws {
        let model = await plain()
        log.hold(["page"])
        log.live(topic, chat)
        await wait("asked") { !self.log.asks("page").isEmpty }
        XCTAssertEqual(shown(model), ["Before."])
        say("Said meanwhile.", "a/9")
        await wait("still its messages") { self.shown(model) == ["Before.", "Said meanwhile."] }
        log.hold([])
        MockSocket.live?.close()
        await wait("its rows") { self.shown(model) == self.rows + ["Said meanwhile."] }
    }

    func testOpensFromThisPhoneWithoutAConnectionAndSaysWhatItWaitsForWithNothingKept() async throws {
        log.live(topic, chat)
        log.hold(["page"])
        let first = await start()
        first.log.follow(topic)
        let feed = first.feed(topic)
        await wait("waiting") { feed.log?.live?.says.instead?.title == "Loading the chat" }
        XCTAssertFalse(feed.isRead)
        XCTAssertEqual(shown(first), [])
        // Nothing of it was seen: it stays unread.
        log.say(of: topic, unread: 2)
        await wait("counted") { feed.unread == 2 }
        let reads = MockSocket.reads.count
        first.markRead(topic)
        XCTAssertEqual(MockSocket.reads.count, reads)
        XCTAssertEqual(feed.unread, 2)
        log.hold([])
        MockSocket.live?.close()
        await wait("read") { self.shown(first) == self.rows }
        first.log.unfollow(topic)
        XCTAssertNil(feed.log)
        first.flush()
        // The next start is another process: what this one still writes is written.
        await wait("kept") { FileManager.default.fileExists(atPath: self.directory.appendingPathComponent("state.log").path) }
        cut()
        let model = await start(online: false)
        await wait("loaded") { model.state.topics[self.topic]?.log != nil }
        model.log.follow(topic)
        await wait("from this phone") { self.shown(model) == self.rows }
    }

    func testMarksWhatNeverGotItsRowOnlyOnceThatIsSure() async throws {
        let model = await opened()
        say("A lost reply.", "a/1")
        await wait("live") { self.shown(model).last == "A lost reply." }
        await settle(model)
        XCTAssertEqual(unlogged(model), [])
        // A row of one after it is here: it gets none.
        say("Next.", "a/2")
        log.row(chat, "reply", "Next.", ["source": "a/2"])
        await wait("marked") { self.unlogged(model) == ["A lost reply."] }
        // It comes after all, and takes its place.
        log.row(chat, "reply", "A lost reply.", ["source": "a/1"])
        await wait("its row") { self.unlogged(model) == [] }
        XCTAssertEqual(shown(model).filter { $0 == "A lost reply." }.count, 1)
    }

    /// Offline, or while the phone slept, no row could come: a reply is not said to have none, and its minute starts anew.
    func testNothingIsMarkedForTheTimeOfflineOrAsleep() async throws {
        let model = await opened()
        say("On its way.", "a/1")
        await wait("live") { self.shown(model).last == "On its way." }
        cut()
        await wait("offline") { !model.isOnline }
        let redraw = { (after: TimeInterval) in
            LogReader.now = { Date().addingTimeInterval(after) }
            let drawings = model.feed(self.topic).drawings
            model.log.changed(messages: [self.topic], topics: [])
            await self.wait("drawn") { model.feed(self.topic).drawings > drawings }
        }
        await redraw(600)
        XCTAssertEqual(unlogged(model), [])
        let asked = log.asks("changes").count
        MockFleet.setDown(false)
        await wait("back") { model.isOnline && self.log.asks("changes").count > asked }
        await settle(model)
        XCTAssertEqual(unlogged(model), [])
        // Asleep an hour with the connection held.
        await redraw(3_600)
        XCTAssertEqual(unlogged(model), [])
        await redraw(3_630)
        XCTAssertEqual(unlogged(model), [])
        // Its row comes to a phone that is awake, once.
        log.row(chat, "reply", "On its way.", ["source": "a/1"])
        await wait("its row") { self.drawn(model).shown.last { $0.text == "On its way." }?.row != nil }
        XCTAssertEqual(shown(model).filter { $0 == "On its way." }.count, 1)
        // One that is still without a row a minute awake and connected has none.
        say("Lost.", "a/2")
        await wait("live") { self.shown(model).last == "Lost." }
        for awake in stride(from: 3_634.0, through: 3_700, by: 4) { await redraw(awake) }
        XCTAssertEqual(unlogged(model), ["Lost."])
    }

    /// Before its row has a place, a question its agent has stands above the reply; and a reply's picture, which comes
    /// live and then on the reply's row, shows once.
    func testAQuestionStandsAboveItsReplyAndTheReplysPictureShowsOnce() async throws {
        let model = await opened()
        let now = JSON.number((Date().timeIntervalSince1970 * 1000).rounded())
        let mine: [String: JSON] = ["log_chat": .string(chat), "sources": ["u/9"], "said": [now], "receipt": "read", "client_id": "p9"]
        MockSocket.live?.emitMessage(topic: topic, from: "owner", text: "And this?", extra: mine)
        log.row(chat, "message", "And this?", ["source": "u/9", "request": "p9", "state": "given", "n": .null])
        await wait("asked") { self.shown(model) == self.rows + ["And this?"] }
        try await Task.sleep(for: .milliseconds(2))
        say("Here.", "a/9")
        await wait("above") { self.shown(model) == self.rows + ["And this?", "Here."] }
        log.edit(chat, 6, ["n": 6, "state": .null])
        log.row(chat, "reply", "Here.", ["source": "a/9"])
        await wait("their rows") { self.drawn(model).shown.suffix(2).map(\.replyID) == ["\(self.chat).6", "\(self.chat).7"] }
        XCTAssertEqual(shown(model), rows + ["And this?", "Here."])

        let picture: [String: JSON] = ["same": ["r9"], "blobs": [["id": "b9", "mime": "image/png", "size": 5]]]
        let pictures = { self.drawn(model).shown.flatMap { message in message.blobs.map { "\(message.replyID) \($0.id)" } } }
        MockSocket.live?.emitMessage(topic: topic, from: "agent", text: "", extra: picture.merging(["kind": "image"]) { $1 })
        await wait("live") { pictures().count == 1 && !pictures()[0].hasPrefix(self.chat) }
        log.edit(chat, 7, keepsRev: true, ["message": .object(picture)])
        await wait("on the row") { pictures() == ["\(self.chat).7 b9"] }
    }

    /// Its row says that nobody knows whether it arrived: under its ID it runs no more, so Send again sends it as a new
    /// message, with its picture, and nothing of the old one comes back.
    func testAMessageWhoseRowMayHaveArrivedGoesAsANewOneInItsPlace() async throws {
        defer { MockSocket.forgets = false }
        let model = await opened()
        let text = "Is it there?"
        let own = { (model: AppModel) in model.state.messages[self.topic]?.filter { $0.from == .owner && $0.text == text } ?? [] }
        let photo = OutgoingAttachment(kind: .photo, mime: "image/jpeg", data: Data([0xFF, 0xD8, 0xFF, 0xD9]), fileName: nil, duration: nil)
        (MockSocket.cutSends, MockSocket.forgets) = ([.unheard], true)
        model.send(text: text, topic: topic, attachments: [photo])
        await wait("not confirmed") { own(model).first?.error == ChatState.unconfirmed }
        let old = try XCTUnwrap(own(model).first?.clientId)
        XCTAssertFalse(model.state.goesAnew(clientId: old))
        log.row(chat, "message", text, ["source": "u/9", "request": .string(old), "state": "may_have_arrived"])
        await wait("its row") { model.state.goesAnew(clientId: old) }
        let row = try XCTUnwrap(drawn(model).shown.first { $0.text == text })
        XCTAssertEqual(row.error, ChatState.unconfirmed)
        XCTAssertEqual(model.sendAgainNote(row), AppModel.words.againTwice)

        model.resend(row)
        await wait("taken") { own(model).last?.delivery == .accepted }
        let sends = MockSocket.sends.filter { $0["text"].string == text }
        let new = try XCTUnwrap(sends.last?["client_id"].string)
        XCTAssertNotEqual(new, old)
        XCTAssertEqual(sends.last?["attachments"], sends.first?["attachments"])
        XCTAssertEqual(own(model).map(\.clientId), [new])
        await wait("no longer in doubt") { !self.drawn(model).shown.contains { $0.error == ChatState.unconfirmed } }

        model.flush()
        model.leave()
        let again = await start()
        XCTAssertFalse(own(again).contains { $0.clientId == old })
    }

    func testReadsUpToTheNewestRowInTheChatAndFromTheList() async throws {
        let model = await opened()
        XCTAssertEqual(MockSocket.reads.filter { $0["n"].number != nil }.count, 0)
        log.row(chat, "reply", "Unread.", ["source": "a/3"])
        await wait("drawn") { self.shown(model).last == "Unread." }
        log.say(of: topic, unread: 1, preview: "Unread.")
        await wait("counted") { model.feed(self.topic).unread == 1 && model.feed(self.topic).lines.said == "Unread." }
        model.markRead(topic)
        await wait("told") { MockSocket.reads.last?["n"].int == 6 }
        XCTAssertEqual(MockSocket.reads.last?["log_chat"].string, chat)
        XCTAssertEqual(model.feed(topic).unread, 0)
        let count = MockSocket.reads.count
        model.markRead(topic)
        // While it is not open: also what this phone has yet to show.
        model.log.unfollow(topic)
        log.row(chat, "reply", "While away.", ["source": "a/4"])
        log.say(of: topic, unread: 2)
        await wait("counted again") { model.feed(self.topic).markable && model.feed(self.topic).unread == 2 }
        XCTAssertEqual(MockSocket.reads.count, count, "once")
        XCTAssertEqual(model.markRead(chats: [topic]), 1)
        await wait("told again") { MockSocket.reads.last?["reads"][0]["n"].int == 7 }
        await wait("read") { !model.feed(self.topic).markable }
    }

    func testWhatCameToTheOpenChatWhileAwayIsReadAsTheAppComesBack() async throws {
        let model = await opened()
        model.path = [.topic(topic)]
        model.setForeground(false)
        log.row(chat, "reply", "While away.", ["source": "a/3"])
        await wait("drawn") { self.shown(model).last == "While away." }
        log.say(of: topic, unread: 1, preview: "While away.")
        await wait("counted") { model.feed(self.topic).unread == 1 && model.feed(self.topic).lines.said == "While away." }
        XCTAssertNil(MockSocket.reads.last?["n"].int)
        model.setForeground(true)
        XCTAssertEqual(model.feed(topic).unread, 0)
        await wait("told") { MockSocket.reads.last?["n"].int == 6 }
    }

    func testAReplyNamesTheRowAndASendShowsOnce() async throws {
        let model = await opened()
        let message = try XCTUnwrap(drawn(model).shown.last)
        XCTAssertEqual(message.replyID, "\(chat).5")
        model.send(text: "Thanks", topic: topic, replyTo: message.replyID)
        await wait("sent") { MockSocket.sends.last?["reply_to"].string == "\(self.chat).5" }
        await wait("shown") { self.shown(model).contains("Thanks") }
        XCTAssertEqual(shown(model).filter { $0 == "Thanks" }.count, 1)
    }

    func testEarlierRowsThatCantBeReadAreSaidAboveTheChatAndNotInAToast() async throws {
        log.refuse("older", "No")
        let model = await opened("c-long")
        let feed = model.feed(topic)
        XCTAssertEqual(shown(model).count, 50)
        XCTAssertTrue(feed.hasOlder)
        model.loadOlder(topic)
        XCTAssertTrue(feed.loadingOlder)
        await wait("refused") { feed.olderRefused }
        XCTAssertFalse(feed.loadingOlder || feed.hasOlder)
        XCTAssertNil(model.toast)
        log.refuse("older", nil)
        model.loadOlder(topic)
        await wait("the page before") { self.shown(model).count == 100 && feed.hasOlder }
        XCTAssertEqual(MockSocket.olderRequests.count, 0)
    }

    /// The screen: it opens at its end, says what has no row, loads older rows at its top and leaves the place held.
    func testTheChatsScreen() async throws {
        log.live(topic, "c-long")
        let model = await start()
        model.show(.topic(topic))
        let window = UIWindow(windowScene: try XCTUnwrap(UIApplication.shared.connectedScenes.lazy.compactMap { $0 as? UIWindowScene }.first))
        window.rootViewController = UIHostingController(
            rootView: NavigationStack { ChatView(topic: topic) }.environment(model).environment(AudioPlayback()))
        window.makeKeyAndVisible()
        defer { (window.isHidden, window.rootViewController) = (true, nil) }
        func list(_ view: UIView) -> ChatCollectionView? { view as? ChatCollectionView ?? view.subviews.lazy.compactMap(list).first }
        func ids() -> [String] { (list(window)?.collectionViewLayout as? ChatLayout)?.ids ?? [] }
        await wait("drawn") { ids().count >= 50 }
        let view = try XCTUnwrap(list(window))
        func atEnd() -> Bool { view.contentSize.height + view.adjustedContentInset.bottom - view.bounds.maxY < 2 }
        await wait("at its end") { atEnd() }
        XCTAssertEqual(ids().last, "c-long.120")
        log.row("c-long", "notice", nil, ["name": "follow_up"])
        await wait("a line of the log") { ids().last == "~line c-long.121" && atEnd() }
        let height = view.contentSize.height
        view.setContentOffset(CGPoint(x: 0, y: -view.adjustedContentInset.top), animated: false)
        await wait("earlier ones") { ids().contains("c-long.30") && view.contentSize.height > height + 500 }
        XCTAssertGreaterThan(view.contentOffset.y, 300, "what was read stays in place under the new ones")
        window.rootViewController = nil
        await wait("closed") { model.feed(self.topic).log == nil }
    }

    func testDrawsAChatSomeoneSharesFromTheirLogAndKeepsNothingOfIt() async throws {
        log.share(true)
        let model = await opened("c-ana")
        XCTAssertEqual(shown(model), ["This is the garden", "Plant the beans in May."])
        let blob = try XCTUnwrap(drawn(model).rows.flatMap(\.messages).flatMap(\.blobs).first)
        let url = await model.blobURL(blob.id)
        XCTAssertNotNil(UIImage(data: try Data(contentsOf: XCTUnwrap(url))))
        XCTAssertEqual(log.asks("file").first?["args"]["chat"].string, "c-ana")
        // Beside it, an own chat's rows are kept.
        let own = model.log.show(LogName(worker: MockLog.desk, chat: chat), RowsOptions(rows: .max, showThinking: true, showToolCalls: true))
        await wait("the own chat") { own.drawn?.rows.shown.isEmpty == false }
        model.flush()
        let kept = LogStore(beside: model.persistence).load()
        XCTAssertTrue(kept.contains("It is **level** now."))
        for its in [MockLog.ana, "Garden plan", "This is the garden", "Plant the beans"] { XCTAssertFalse(kept.contains(its), its) }

        // They share it no longer: its rows go from the screen.
        log.share(false)
        await wait("no longer shared") {
            model.feed(self.topic).log?.live?.says.instead?.title == "This chat is no longer shared with you"
        }
        XCTAssertEqual(shown(model), [])
        // The app's next start has no picture of it.
        let next = BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept"))
        XCTAssertNil(next.url(blob.id))
    }

    func testLiveTextAsksGrowsBecomesRowAndLeavesOtherChatsAlone() async throws {
        let model = await opened()
        model.setForeground(true)
        await wait("asked live_text") {
            MockSocket.liveTexts.last == ["type": "live_text", "topic": .string(self.topic)]
        }

        // Backgrounding stops asking; foregrounding asks again.
        model.setForeground(false)
        await wait("stopped live_text in background") {
            MockSocket.liveTexts.last == ["type": "live_text"]
        }
        model.setForeground(true)
        await wait("resumed live_text in foreground") {
            MockSocket.liveTexts.last == ["type": "live_text", "topic": .string(self.topic)]
        }

        // A reply grows without rebuilding the listing or redrawing other chats.
        let listingBefore = model.listing
        MockSocket.live?.push([
            "type": "reply_text", "topic": .string(topic), "reset": true,
            "blocks": [["block": "k.1", "at": 0, "text": "Looking at"]],
        ])
        await wait("writing block shown") {
            self.drawn(model).shown.last?.id == "written~k.1"
                && self.drawn(model).shown.last?.writing == true
        }
        XCTAssertEqual(model.listing, listingBefore)

        MockSocket.live?.push([
            "type": "reply_text", "topic": .string(topic),
            "blocks": [["block": "k.1", "at": 10, "text": " the limiter."]],
        ])
        await wait("writing block grew") {
            self.drawn(model).shown.last?.text == "Looking at the limiter."
                && self.drawn(model).shown.last?.writing == true
        }
        XCTAssertEqual(model.listing, listingBefore)

        // Its row takes its place under the same ID and is no longer writing.
        MockSocket.live?.push([
            "type": "reply_text", "topic": .string(topic),
            "blocks": [["block": "k.1", "at": 23, "text": "", "source": "s1"]],
        ])
        log.row(chat, "reply", "Looking at the limiter.", ["source": "s1"])
        await wait("row replaced writing block") {
            self.drawn(model).shown.last?.id == "written~k.1"
                && self.drawn(model).shown.last?.writing == false
        }

        // Another block starts writing; disconnect drops it via unlinked(), reconnect asks again.
        MockSocket.live?.push([
            "type": "reply_text", "topic": .string(topic),
            "blocks": [["block": "k.2", "at": 0, "text": "More text"]],
        ])
        await wait("second block shown") { self.drawn(model).shown.last?.id == "written~k.2" }
        let beforeCut = MockSocket.liveTexts.count
        cut()
        await wait("cleared on disconnect") {
            !model.isOnline && self.drawn(model).shown.last?.id != "written~k.2"
        }
        MockFleet.setDown(false)
        model.reconnectNow()
        await wait("asked again on reconnect") {
            model.isOnline && MockSocket.liveTexts.count > beforeCut
                && MockSocket.liveTexts.last == ["type": "live_text", "topic": .string(self.topic)]
        }

        // Leaving the chat stops asking.
        model.log.unfollow(topic)
        await wait("stopped on unfollow") { MockSocket.liveTexts.last == ["type": "live_text"] }
    }
}
