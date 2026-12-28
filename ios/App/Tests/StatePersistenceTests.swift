import AVFoundation
import ShareQueue
import VendettaKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Vendetta

final class StatePersistenceTests: XCTestCase {
    var directory: URL!

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
    }

    func state() -> ChatState {
        var state = ChatState()
        state.epoch = "e1"
        state.upsert(Message(id: "1", topic: "t1", from: .agent, ts: 1, text: "one"))
        state.upsert(Message(id: "2", topic: "t2", from: .agent, ts: 2, text: "two"))
        state.upsert(Message(id: "3", topic: nil, from: .agent, ts: 3, text: "root"))
        return state
    }

    func chats(_ persistence: StatePersistence) -> [String] {
        ((try? FileManager.default.contentsOfDirectory(atPath: persistence.directory.path)) ?? []).sorted()
    }

    func testEachChatIsSavedAndRemovedOnItsOwn() throws {
        let url = directory.appendingPathComponent("state.json")
        var state = state()
        let persistence = StatePersistence(url: url)
        persistence.saveNow(state)
        XCTAssertEqual(chats(persistence).count, 3)
        // The state file holds no messages; each chat has a file of its own.
        let meta = String(decoding: try Data(contentsOf: url), as: UTF8.self)
        XCTAssertFalse(["\"one\"", "\"two\"", "\"root\""].contains { meta.contains($0) }, meta)
        XCTAssertEqual(StatePersistence(url: url).load(), state)

        state.upsert(Message(id: "4", topic: "t1", from: .agent, ts: 4, text: "four"))
        // A message emptied leaves the chat, and an empty chat its file.
        state.upsert(Message(id: "2", topic: "t2", from: .agent, ts: 2, text: ""))
        persistence.save(state)
        persistence.saveNow(state)
        XCTAssertEqual(chats(persistence).count, 2)
        XCTAssertEqual(StatePersistence(url: url).load(), state)
    }

    /// Chats are read side by side: each keeps its own messages, in their order, also beside one that cannot be read.
    func testManyChatsLoadEachWithItsOwnMessages() throws {
        let url = directory.appendingPathComponent("state.json")
        var state = ChatState()
        state.epoch = "e1"
        for n in 1...600 {
            state.upsert(Message(id: "\(n)", topic: "t\(n % 60)", from: .agent, ts: Int64(n), text: "message \(n)"))
        }
        let persistence = StatePersistence(url: url)
        persistence.saveNow(state)
        XCTAssertEqual(StatePersistence(url: url).load(), state)

        let hex = "t7".utf8.map { String(format: "%02x", $0) }.joined()
        try Data("[{".utf8).write(to: persistence.directory.appendingPathComponent("chat-\(hex).json"))
        let restored = try XCTUnwrap(StatePersistence(url: url).load())
        XCTAssertTrue(restored.hasOlder("t7"))
        XCTAssertEqual(restored.messages["t7"] ?? [], [])
        for n in 0..<60 where n != 7 { XCTAssertEqual(restored.messages["t\(n)"], state.messages["t\(n)"]) }
    }

    /// The state is current without it, so Vendetta sends none of it on its own: it is asked for, and its file goes.
    func testAChatWhoseFileCannotBeReadIsAskedForAgain() throws {
        let url = directory.appendingPathComponent("state.json")
        let persistence = StatePersistence(url: url)
        persistence.saveNow(state())
        let files = chats(persistence).map { persistence.directory.appendingPathComponent($0) }
        func file(_ text: String) throws -> URL {
            try XCTUnwrap(files.first { (try? String(contentsOf: $0, encoding: .utf8))?.contains(text) == true })
        }
        let (cut, gone) = (try file("one"), try file("two"))
        try Data(contentsOf: cut).dropLast(9).write(to: cut)
        // One that opens as no file does.
        try FileManager.default.removeItem(at: gone)
        try FileManager.default.createDirectory(at: gone, withIntermediateDirectories: true)
        let opened = StatePersistence(url: url)
        let restored = try XCTUnwrap(opened.load())
        XCTAssertEqual(restored.messages.values.flatMap { $0 }.map(\.text), ["root"])
        XCTAssertTrue(restored.hasOlder("t1") && restored.hasOlder("t2"))
        XCTAssertFalse(restored.hasOlder(nil))
        opened.saveNow(restored)
        XCTAssertEqual(chats(opened).count, 1)
        // Known until it is answered, whatever the launch.
        let again = try XCTUnwrap(StatePersistence(url: url).load())
        XCTAssertTrue(again.hasOlder("t1") && again.hasOlder("t2"))
    }

    /// A chat saved by a build whose kit did not know the tool lines' key marks draws none of them.
    func testAChatSavedWithToolKeyMarksDrawsWithoutThem() throws {
        let url = directory.appendingPathComponent("state.json")
        var state = ChatState()
        var turn = Message(id: "1", topic: "t1", from: .agent, ts: 1, text: "", format: .progress)
        turn.responses = ["Looking.\n\n⏺ Bash(ls)", "⏺ Read(a.rs)"]
        state.upsert(turn)
        let persistence = StatePersistence(url: url)
        persistence.saveNow(state)
        let file = persistence.directory.appendingPathComponent(try XCTUnwrap(chats(persistence).first))
        let mark = MockLiveDiffs.mark
        let saved = String(decoding: try Data(contentsOf: file), as: UTF8.self)
            .replacingOccurrences(of: "Bash(ls)", with: "Bash(ls)\(mark)kone\(mark)")
            .replacingOccurrences(of: "Read(a.rs)", with: "Read(a.rs)\(mark)ktwo\(mark)")
        XCTAssertTrue(saved.contains("kone") && saved.contains("ktwo"))
        try Data(saved.utf8).write(to: file)

        let opened = StatePersistence(url: url)
        var restored = try XCTUnwrap(opened.load())
        // Saved again by this build and opened once more, as after the next launch.
        restored.upsert(Message(id: "2", topic: "t1", from: .agent, ts: 2, text: "Done."))
        opened.saveNow(restored)
        XCTAssertFalse(String(decoding: try Data(contentsOf: file), as: UTF8.self).contains(mark))
        restored = try XCTUnwrap(StatePersistence(url: url).load())
        XCTAssertEqual(restored.messages["t1"]?.count, 2)
        for running in [true, false] {
            for mode in [ViewMode.all, .normal] {
                let shown = restored.rows(
                    "t1", RowsOptions(rows: 60, showThinking: true, showToolCalls: true, showLiveDiffs: true, running: running, mode: mode)
                ).shown
                let parts = shown.flatMap { $0.parts ?? [] }.flatMap { $0.run?.parts ?? [$0] }
                let texts = shown.map(\.text) + parts.map(\.text)
                XCTAssertTrue(texts.contains("⏺ Bash(ls)"), "\(texts)")
                XCTAssertFalse(texts.contains { $0.contains(mark) || $0.contains("kone") || $0.contains("ktwo") }, "\(texts)")
                // The lines still open.
                XCTAssertEqual(parts.compactMap(\.key), ["kone", "ktwo"])
            }
        }
    }

    func testChatsOfAnUnreadableStateAreDropped() throws {
        let url = directory.appendingPathComponent("state.json")
        let persistence = StatePersistence(url: url)
        persistence.saveNow(state())
        try Data("{}".utf8).write(to: url)
        XCTAssertNil(StatePersistence(url: url).load())
        XCTAssertEqual(chats(persistence), [])
        persistence.clear()
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
    }

    /// The state says up to where the chats are current: with a chat that could not be written it stays where it was,
    /// and the owner's messages stay beside it.
    func testAChatThatCannotBeWrittenKeepsTheStateAndTheOwnersMessagesAsTheyWere() throws {
        let url = directory.appendingPathComponent("state.json")
        let sends = directory.appendingPathComponent("state.sends")
        func kept() -> Int { ((try? FileManager.default.contentsOfDirectory(atPath: sends.path)) ?? []).count }
        var state = state()
        let persistence = StatePersistence(url: url)
        persistence.saveNow(state)
        let before = try Data(contentsOf: url)
        // A folder with something in it stands where the chat's file goes.
        let file = persistence.directory.appendingPathComponent("chat-7431.json")
        try FileManager.default.removeItem(at: file)
        try FileManager.default.createDirectory(at: file.appendingPathComponent("in the way"), withIntermediateDirectories: true)
        state.addOutgoing(clientId: "c1", topic: "t1", text: "mine")
        XCTAssertTrue(persistence.keep("c1", message: state.savedSend("c1"), draft: nil))
        state.epoch = "e2"
        persistence.saveNow(state)
        XCTAssertEqual(try Data(contentsOf: url), before)
        XCTAssertEqual(kept(), 1)

        try FileManager.default.removeItem(at: file)
        persistence.saveNow(state)
        XCTAssertNotEqual(try Data(contentsOf: url), before)
        XCTAssertEqual(kept(), 0)
        XCTAssertEqual(StatePersistence(url: url).load(), state)
    }
}

/// What the owner sends is on disk before a screen shows it: the app may end any moment after.
extension AppModelTests {
    /// The app as it starts after ending now: from what is on disk, with nothing the old one would still write.
    private func ended(_ model: AppModel) -> AppModel {
        model.saveTask?.cancel()
        return self.model()
    }

    func testAMessageAndItsFileOutliveTheAppEndingRightAfterSendAndGoOnce() async throws {
        let first = model()
        first.start()
        _ = await wait { first.isOnline && first.synced }
        await first.session?.stop()
        first.flush()

        let offline = ended(first)
        let photo = OutgoingAttachment(kind: .photo, mime: "image/jpeg", data: Data([0xFF, 0xD8, 0xFF, 0xD9]), fileName: nil, duration: nil)
        offline.setDraft("written off", for: "t-running")
        offline.setDraftAttachments([photo], for: "t-running")
        offline.send(text: "written offline", topic: "t-running", attachments: [photo], draft: true)
        let client = try XCTUnwrap(offline.state.messages["t-running"]?.last { $0.text == "written offline" }?.clientId)

        // Nothing awaited since the tap. The draft it was, back as if its going had not reached the disk, goes with it.
        UserDefaults.standard.set(["t-running": "written off", "t-boss": "another"], forKey: AppModel.draftsKey)
        UserDefaults.standard.set(["t-running": 1], forKey: AppModel.draftAttachedKey)
        let again = ended(offline)
        XCTAssertEqual(owned(again, client).count, 1)
        XCTAssertTrue(again.state.isHeld(clientId: client))
        XCTAssertEqual(again.draft("t-running"), "")
        XCTAssertTrue(again.draftAttachments("t-running").isEmpty)
        XCTAssertEqual(again.draft("t-boss"), "another")

        again.start()
        let gone = await wait { self.owned(again, client).first?.delivery == .accepted }
        XCTAssertTrue(gone)
        XCTAssertEqual(sends(client).count, 1)
        XCTAssertEqual(sends(client).first?["attachments"].array?.count, 1)
        await again.session?.stop()
        let later = ended(again)
        later.start()
        _ = await wait { later.isOnline && later.synced }
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(sends(client).count, 1, "never twice")
        XCTAssertLessThanOrEqual(owned(later, client).count, 1)
        await later.session?.stop()
    }

    func testAMessageCancelledStaysCancelledThoughTheAppEndsAtOnce() async throws {
        let first = model()
        first.start()
        _ = await wait { first.isOnline && first.synced }
        await first.session?.stop()
        first.flush()
        let offline = ended(first)
        offline.send(text: "not after all", topic: "t-running")
        let client = try XCTUnwrap(offline.state.messages["t-running"]?.last { $0.text == "not after all" }?.clientId)
        let waits = await wait { offline.state.isHeld(clientId: client) }
        XCTAssertTrue(waits)
        // Saved with its chat, as it is while it waits.
        offline.flush()
        offline.discard(try XCTUnwrap(owned(offline, client).first))
        XCTAssertTrue(owned(ended(offline), client).isEmpty)
    }

    /// Agents at work send something all the time: what came is saved all the same.
    func testChatsAreSavedWhileEventsKeepComing() async throws {
        let limit = AppModel.saveLimit
        AppModel.saveLimit = 1.5
        defer { AppModel.saveLimit = limit }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        model.flush()
        let connection = try XCTUnwrap(connection(of: model))
        var saved = false
        for n in 1...60 where !saved {
            connection.emitMessage(topic: "t-docs", from: "agent", text: "event \(n)")
            try await Task.sleep(nanoseconds: 100_000_000)
            let kept = StatePersistence(url: directory.appendingPathComponent("state.json")).load()
            saved = kept?.messages["t-docs"]?.contains { $0.text == "event 1" } == true
        }
        XCTAssertTrue(saved, "within the limit, not once they pause")
        await model.session?.stop()
    }

    /// Refused as its agent still starts, it is in the chat's queue: not in the chat too.
    func testARefusedMessageIsAsItWasRefusedThoughTheAppEndsAtOnce() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let queues = MockSocket.queues
        defer {
            MockSocket.starts["t-running"] = nil
            MockSocket.queues = queues
        }
        MockSocket.starts["t-running"] = ["phase": "launching"]
        for starting in [true, false] {
            let topic = starting ? "t-running" : "t-pantry"
            let text = starting ? "refused as it starts" : "refused as it is stopped"
            model.send(text: text, topic: topic)
            let client = try XCTUnwrap(model.state.messages[topic]?.last { $0.text == text }?.clientId)
            // Saved with its chat as it goes.
            model.flush()
            let told = await wait { self.owned(model, client, in: topic).first?.delivery != .sending }
            XCTAssertTrue(told)
            XCTAssertEqual(sends(client).count, 1)
            XCTAssertEqual(owned(ended(model), client, in: topic).map(\.error), starting ? [] : [MockSocket.sandboxStopped])
        }
        // It reaches the mock's queue before that is put back.
        let queued = await wait { MockSocket.queues["t-running"]?.contains { $0["text"] == "refused as it starts" } == true }
        XCTAssertTrue(queued)
        await model.session?.stop()
    }

    func testAShareSentAsTheAppEndedGoesOnce() async throws {
        let queue = ShareQueue(root: directory.appendingPathComponent("Share"))
        let share = try queue.begin()
        try share.commit(target: .chat(id: "t-running"), caption: "shared once")
        let pending = queue.root.appendingPathComponent("pending/\(share.id)"), copy = directory.appendingPathComponent("copy")
        try FileManager.default.copyItem(at: pending, to: copy)
        func went() -> [JSON] { MockSocket.sends.filter { $0["text"].string == "shared once" } }
        let first = model()
        first.start()
        _ = await wait { first.isOnline && first.synced }
        first.takeShares(from: queue)
        let sent = await wait { self.owned(first, share.id).first?.delivery == .accepted }
        XCTAssertTrue(sent)
        await first.session?.stop()

        // Ended before the share was finished with: it is put back, as `restore` does.
        try FileManager.default.copyItem(at: copy, to: pending)
        let again = ended(first)
        again.start()
        _ = await wait { again.isOnline && again.synced }
        again.takeShares(from: queue)
        let finished = await wait { !queue.holds(share.id) }
        XCTAssertTrue(finished)
        try await Task.sleep(nanoseconds: 300_000_000)
        // Not seen to have arrived by the copy that was saved, it goes again: the same message, which runs once.
        XCTAssertEqual(Set(went().map { $0["client_id"].string }), [share.id])
        XCTAssertTrue(went().dropFirst().allSatisfy { $0["ago_ms"].number != nil })
        XCTAssertEqual(again.state.messages["t-running"]?.filter { $0.text == "shared once" }.count, 1)
        await again.session?.stop()
    }
}
