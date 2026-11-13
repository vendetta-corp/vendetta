import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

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
        let saved = try JSONDecoder().decode(ChatState.self, from: Data(contentsOf: url))
        XCTAssertTrue(saved.messages.isEmpty)
        XCTAssertEqual(StatePersistence(url: url).load(), state)

        state.upsert(Message(id: "4", topic: "t1", from: .agent, ts: 4, text: "four"))
        state.remove("t2") { _ in true }
        persistence.save(state)
        persistence.saveNow(state)
        XCTAssertEqual(chats(persistence).count, 2)
        XCTAssertEqual(StatePersistence(url: url).load(), state)
    }

    func testAStateSavedWholeLoadsAndIsThenSavedByChat() throws {
        let url = directory.appendingPathComponent("state.json")
        let state = state()
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try JSONEncoder().encode(state).write(to: url)
        let persistence = StatePersistence(url: url)
        XCTAssertEqual(persistence.load(), state)
        persistence.saveNow(state)
        XCTAssertEqual(chats(persistence).count, 3)
        XCTAssertEqual(StatePersistence(url: url).load(), state)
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
