import XCTest

@testable import MuxscopeKit

/// Simple mode: chats grouped by project and nothing more, and menus without
/// what only Advanced offers.
final class SimpleModeTests: XCTestCase {
    func testAManagersTeamIsFlatAndEndedChatsFollowNewestFirst() {
        let lead = Topic(id: "lead", title: "Lead", state: .running, group: "g", manager: true)
        let member = Topic(id: "m", title: "Member", state: .idle, group: "g", managedBy: "lead")
        let old = Topic(id: "old", title: "Old", state: .exited, group: "g", createdMs: 1)
        let new = Topic(id: "new", title: "New", state: .exited, group: "g", createdMs: 9)
        let tree = Tree(
            master: nil,
            sections: [
                TreeSection(id: "g", title: "shop", rows: [TreeRow(topic: lead, members: [member]), TreeRow(topic: old), TreeRow(topic: new)]),
                TreeSection(id: "container:soup", title: "soup", rows: [], status: .running),
            ])
        let sections = SimpleHome.sections(tree) { $0.createdMs }
        XCTAssertEqual(sections.map(\.title), ["shop", "soup"])
        XCTAssertEqual(sections[0].live.map(\.id), ["lead", "m"])
        XCTAssertEqual(sections[0].ended.map(\.id), ["new", "old"])
        // A container project with no chats stays, with its machine.
        XCTAssertTrue(sections[1].live.isEmpty && sections[1].ended.isEmpty)
        XCTAssertEqual(sections[1].section.status, .running)
    }

    func testEndedChatsShowTheNewestThreeUntilAskedForMore() {
        let ended = (0..<5).map { Topic(id: "e\($0)", title: "E\($0)", state: .exited, group: "g", createdMs: Int64($0)) }
        let section = SimpleHome.sections(Tree(master: nil, sections: [TreeSection(id: "g", title: "p", topics: ended)])) {
            $0.createdMs
        }[0]
        XCTAssertEqual(section.shownEnded(expanded: false).map(\.id), ["e4", "e3", "e2"])
        XCTAssertEqual(section.hiddenEnded(expanded: false), 2)
        XCTAssertEqual(section.shownEnded(expanded: true).count, 5)
        XCTAssertEqual(section.hiddenEnded(expanded: true), 0)
    }

    func testSimpleMenusLeaveAdvancedActionsOut() {
        let chats = [
            Topic(id: "own", title: "Own", state: .running),
            Topic(id: "lead", title: "Lead", state: .idle, manager: true),
            Topic(id: "member", title: "Member", state: .idle, managedBy: "lead"),
            Topic(id: "master", title: "Master", state: .idle, master: true),
        ]
        for chat in chats {
            for pinned in [false, true] {
                let menu = ChatAction.menu(for: chat, interrupt: true, pinned: pinned, simple: true).joined()
                XCTAssertTrue(ChatAction.simpleHidden.isDisjoint(with: menu), "\(chat.id): \(menu)")
                XCTAssertTrue(menu.contains(chat.muted ? .unmute : .mute), chat.id)
            }
        }
        // Advanced keeps them.
        let full = ChatAction.menu(for: chats[1], interrupt: true, pinned: false).joined()
        XCTAssertTrue(full.contains(.interrupt) && full.contains(.teamChoices) && full.contains(.status))
        // Simple keeps what a person needs: voice note, rename, stop, delete.
        let simple = ChatAction.menu(for: chats[0], interrupt: true, pinned: false, simple: true).joined()
        XCTAssertEqual(Set(simple), [.voiceNote, .mute, .rename, .stop, .delete])
    }

    func testContainerProjectsAlwaysWearTheirMarkAndSayTheirStateOnlyWhenNotRunning() {
        XCTAssertNil(SimpleHome.machineMark(status: nil, machine: nil))
        XCTAssertEqual(SimpleHome.machineMark(status: .running, machine: nil), SimpleMachineMark(word: nil))
        XCTAssertEqual(SimpleHome.machineMark(status: .failed, machine: nil)?.word, "not finished")
        XCTAssertEqual(SimpleHome.machineMark(status: .building, machine: nil)?.word, "building")
        let running = WireAgentMachine(name: "shop", state: .running)
        XCTAssertEqual(SimpleHome.machineMark(status: nil, machine: running), SimpleMachineMark(word: nil))
        XCTAssertEqual(SimpleHome.machineMark(status: nil, machine: WireAgentMachine(name: "shop", state: .stopped))?.word, "stopped")
        // A listed status says more than the group's last machine report.
        XCTAssertEqual(SimpleHome.machineMark(status: .stopped, machine: running)?.word, "stopped")
    }

    func testEndedChatsSayEndedFirst() {
        XCTAssertEqual(SimpleHome.endedLine(preview: nil), "Ended")
        XCTAssertEqual(SimpleHome.endedLine(preview: "  "), "Ended")
        XCTAssertEqual(SimpleHome.endedLine(preview: "All nodes are healthy."), "Ended · All nodes are healthy.")
    }

    func testAFailedCreateSaysWhatWentWrongPlainly() {
        let unreachable = "That repository wasn't found, or you can't reach it."
        for log in [
            "== qa-badclone: clone ==\nfatal: repository 'http://muxscope-git/x.git/' not found",
            "remote: Repository not found.", "fatal: could not read Username for 'https://github.com'",
            "fatal: Authentication failed for 'https://host/x.git/'", "The requested URL returned error: 403",
            "The requested URL returned error: 401",
        ] {
            XCTAssertEqual(plainJobFailure(kind: .projectCreate, error: log), unreachable, log)
        }
        XCTAssertEqual(plainJobFailure(kind: .projectCreate, error: "shop already exists"), "A project with that name already exists.")
        XCTAssertEqual(plainJobFailure(kind: .projectCreate, error: "write: No space left on device"), "This computer is out of disk space.")
        XCTAssertEqual(plainJobFailure(kind: .projectCreate, error: "podman: exit 125"), "Making the project didn't work.")
        XCTAssertEqual(plainJobFailure(kind: .projectCreate, error: nil), "Making the project didn't work.")
    }

    func testUpdatingAMachineIsConfirmedInPlainWords() {
        let stopped = MachineUpdateConfirm(project: "my-shop", running: false)
        XCTAssertEqual(stopped.title, "Update my-shop?")
        XCTAssertEqual(stopped.message, "It starts again with the new version, keeping its conversations and files.")
        XCTAssertEqual(stopped.button, "Update")
        let running = MachineUpdateConfirm(project: "my-shop", running: true)
        XCTAssertEqual(running.message, "It stops first, so its agents end. It starts again with the new version, keeping its conversations and files.")
        XCTAssertEqual(running.button, "Stop and Update")
    }
}
