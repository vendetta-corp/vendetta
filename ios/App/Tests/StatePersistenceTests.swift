import AVFoundation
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
}
