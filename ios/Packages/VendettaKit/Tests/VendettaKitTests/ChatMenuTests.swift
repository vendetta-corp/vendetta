import XCTest

@testable import VendettaKit

// What a menu holds is the kit's (fixtures/kit/chat_menu.json); these check the Swift side reads it.

/// A chat as the engine holds it, from its wire JSON: its menus read it as the
/// kit does (`KitTopic.menu`), never as Swift would.
func engineTopic(_ topic: JSON) -> Topic {
    var state = ChatState()
    _ = state.apply([
        "type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": [:], "groups": [], "topics": [topic],
        "messages": [], "root_read": "0", "queues": [],
    ])
    return state.topics[topic["id"].string ?? ""]!
}

/// The same, from a few of its wire fields.
func engineTopic(_ id: String, _ title: String, _ state: String, _ fields: [String: JSON] = [:]) -> Topic {
    guard case .object(var object) = topic(id, title, state) else { fatalError() }
    for (key, value) in fields { object[key] = value }
    return engineTopic(.object(object))
}
final class ChatMenuTests: XCTestCase {
    func testTheKitsMenuReadsAsActionsWithTheirTitlesAndStates() {
        let running = engineTopic("t", "Fix", "running")
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: true, open: true),
            [[.open, .voiceNote], [.interrupt],
             [.pin, .mute, .keep, .ephemeral, .usage, .terminal, .rename, .picture, .snooze, .settle, .managers, .restart, .stop, .delete]])
        let items = ChatAction.items(for: running, interrupt: true, pending: [.interrupt]).joined()
        XCTAssertEqual(items.first { $0.action == .interrupt }?.enabled, false)
        XCTAssertEqual(items.first { $0.action == .open }, nil)
        XCTAssertEqual(items.filter(\.destructive).map(\.action), [.stop, .delete])
        XCTAssertEqual(items.first { $0.action == .terminal }?.title, "View terminal")
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: true, unread: true, unreachable: true), [[.read, .mute, .snooze, .settle]])
    }

    func testTheKitsSwipesAndBarMenuRead() {
        let idle = engineTopic("t", "Fix", "idle")
        let sides = ChatAction.items(.swipes, for: idle, unread: true, pinned: true)
        XCTAssertEqual(sides.map { $0.map(\.action) }, [[.read], [.delete, .stop, .unpin, .snooze, .settle, .voiceNote]])
        XCTAssertEqual(sides[1].map(\.title), ["Delete", "Stop", "Unpin", "Snooze…", "Settle", "Voice note"])
        let bar = ChatAction.items(.bar, for: nil)
        XCTAssertEqual(bar.map { $0.map(\.action) }, [[.photos, .refresh, .search, .agents]])
    }

    func testHeadlessChatOmitsViewTerminal() {
        let headless = engineTopic("t", "Fix", "idle", ["headless": .bool(true)])
        XCTAssertTrue(headless.headless)
        XCTAssertFalse(ChatAction.menu(for: headless, interrupt: false).joined().contains(.terminal))
        XCTAssertFalse(ChatAction.items(.bar, for: headless).joined().map(\.action).contains(.terminal))
    }

    func testSwitchHeadlessShowsBesideRestartWhenAllowed() {
        let regular = engineTopic("t", "Fix", "idle")
        let headless = engineTopic("t", "Fix", "idle", ["headless": .bool(true)])
        let regItems = ChatAction.items(.row, for: regular, harnessHeadless: true, restartHeadless: true).joined()
        XCTAssertEqual(regItems.first { $0.action == .goHeadless }?.title, "Go on headless")
        let headItems = ChatAction.items(.bar, for: headless, harnessHeadless: true, restartHeadless: true).joined()
        XCTAssertEqual(headItems.first { $0.action == .goTerminal }?.title, "Go on in a terminal")
        // Hidden when server or harness lacks support, or for excluded chats.
        XCTAssertFalse(ChatAction.menu(for: regular, interrupt: false, harnessHeadless: true, restartHeadless: false).joined().contains(.goHeadless))
        XCTAssertFalse(ChatAction.menu(for: regular, interrupt: false, harnessHeadless: false, restartHeadless: true).joined().contains(.goHeadless))
        let sandbox = engineTopic("s", "Box", "idle", ["sandbox": ["name": "box", "state": "running"]])
        XCTAssertFalse(ChatAction.menu(for: sandbox, interrupt: false, harnessHeadless: true, restartHeadless: true).joined().contains(.goHeadless))
        let master = engineTopic("m", "Master", "idle", ["master": .bool(true)])
        XCTAssertFalse(ChatAction.menu(for: master, interrupt: false, harnessHeadless: true, restartHeadless: true).joined().contains(.goHeadless))
    }
}
