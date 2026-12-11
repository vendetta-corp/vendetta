import XCTest

@testable import VendettaKit

final class ChatMenuTests: XCTestCase {
    func testAWindowsMenuPutsInterruptFirstThenTheChatListsActions() {
        let running = Topic(id: "t", title: "Fix", state: .running)
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: true, pinned: false),
            [[.interrupt], [.voiceNote, .pin, .mute, .keep, .ephemeral, .terminal, .rename, .picture, .managers, .restart, .stop, .delete]])
        XCTAssertTrue(ChatAction.enabled(.interrupt, topic: running, interrupting: false))
        // Only once until the server answers.
        XCTAssertFalse(ChatAction.enabled(.interrupt, topic: running, interrupting: true))
        // The chat list has no Interrupt.
        XCTAssertEqual(ChatAction.menu(for: running, interrupt: false, pinned: true).first?.first, .voiceNote)
        // A board window's menu opens its chat or records a voice note first, then
        // the rest in their order, each once.
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: true, pinned: false, open: true),
            [[.open, .voiceNote], [.interrupt], [.pin, .mute, .keep, .ephemeral, .terminal, .rename, .picture, .managers, .restart, .stop, .delete]])
        XCTAssertEqual(
            ChatAction.menu(for: Topic(id: "m", title: "Master", state: .idle, master: true), interrupt: true, pinned: true, open: true),
            [[.open, .voiceNote], [.interrupt], [.unpin, .mute, .terminal, .picture, .restart, .stop]])
        XCTAssertTrue(ChatAction.enabled(.open, topic: running, interrupting: true))
        XCTAssertTrue(ChatAction.enabled(.voiceNote, topic: running, interrupting: true))
    }

    func testAnUnreachableWorkersChatIsReadOnly() {
        let running = Topic(id: "t", title: "Fix", state: .running)
        // Reading it, and the owner's own pin, mute, and read marker: nothing that sends or changes it.
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: true, pinned: false, unread: true, unreachable: true),
            [[.read, .pin, .mute]])
        XCTAssertEqual(
            ChatAction.menu(for: running, interrupt: true, pinned: true, open: true, unreachable: true),
            [[.open], [.unpin, .mute]])
        XCTAssertEqual(ChatAction.unreachableKept, [.open, .read, .pin, .unpin, .mute, .unmute])
    }

    func testAnIdleWindowCannotBeInterruptedAndTheMasterIsNeverRenamedOrDeleted() {
        let idle = Topic(id: "m", title: "Master", state: .idle, master: true)
        let menu = ChatAction.menu(for: idle, interrupt: true, pinned: true)
        XCTAssertEqual(menu, [[.interrupt], [.voiceNote, .unpin, .mute, .terminal, .picture, .restart, .stop]])
        XCTAssertFalse(ChatAction.enabled(.interrupt, topic: idle, interrupting: false))
        XCTAssertTrue(menu.joined().filter { $0 != .interrupt }.allSatisfy { ChatAction.enabled($0, topic: idle, interrupting: false) })
        // An exited agent is neither stopped nor restarted.
        let exited = Topic(id: "x", title: "Done", state: .exited)
        XCTAssertFalse(ChatAction.menu(for: exited, interrupt: true, pinned: false).joined().contains(.stop))
        XCTAssertFalse(ChatAction.menu(for: exited, interrupt: true, pinned: false).joined().contains(.restart))
        XCTAssertEqual(ChatAction.allCases.filter(\.destructive), [.pause, .stop, .delete])
    }
}
