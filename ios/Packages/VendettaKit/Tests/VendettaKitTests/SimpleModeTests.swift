import XCTest

@testable import VendettaKit

/// Simple mode: chats grouped by project and nothing more, and menus without
/// what only Advanced offers.
final class SimpleModeTests: XCTestCase {
    func testAManagersTeamIsFlatAndEveryChatIsNewestFirstLiveOrNot() {
        let lead = Topic(id: "lead", title: "Lead", state: .running, group: "g", manager: true, createdMs: 5)
        let member = Topic(id: "m", title: "Member", state: .idle, group: "g", managers: ["lead"], createdMs: 3)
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
        XCTAssertEqual(sections[0].chats.map(\.id), ["new", "lead", "m", "old"])
        // A container project with no chats stays, with its machine.
        XCTAssertTrue(sections[1].chats.isEmpty)
        XCTAssertEqual(sections[1].section.status, .running)
    }

    func testAProjectShowsSixChatsButNeverHidesOneWorkingOrNeedingThePerson() {
        var chats = (0..<9).map { Topic(id: "c\($0)", title: "C\($0)", state: $0 % 2 == 0 ? .idle : .exited, group: "g", createdMs: Int64(100 - $0)) }
        chats[7].state = .question
        chats[8].state = .starting
        let section = SimpleHome.sections(Tree(master: nil, sections: [TreeSection(id: "g", title: "p", topics: chats)])) {
            $0.createdMs
        }[0]
        XCTAssertEqual(section.shown(expanded: false).map(\.id), ["c0", "c1", "c2", "c3", "c7", "c8"])
        XCTAssertEqual(section.hidden(expanded: false), 3)
        XCTAssertEqual(section.shown(expanded: true).count, 9)
        XCTAssertEqual(section.hidden(expanded: true), 0)
    }

    func testSimpleShowsWorkingOrNeedingThePersonAndIdleAndExitedAlike() {
        XCTAssertEqual(SimpleState.shown(.running), .running)
        XCTAssertEqual(SimpleState.shown(.starting), .running)
        XCTAssertEqual(SimpleState.shown(.question), .question)
        XCTAssertEqual(SimpleState.shown(.approval), .approval)
        for state in [AgentState.idle, .exited, .unknown] { XCTAssertEqual(SimpleState.shown(state), .idle) }
    }

    func testTheWorkingLineShowsWhileAMessageResumesAnExitedChat() throws {
        func message(_ from: String, _ ts: Int64) throws -> Message {
            try XCTUnwrap(Message(json: wire(["id": .string("\(ts)"), "topic": "t", "from": .string(from), "ts": .number(Double(ts)), "text": "x"])))
        }
        let now = Date(timeIntervalSince1970: 1_000)
        let sent = try message("owner", 950_000)
        XCTAssertTrue(SimpleState.working(state: .running, messages: [], now: now))
        XCTAssertTrue(SimpleState.working(state: .starting, messages: [], now: now))
        XCTAssertTrue(SimpleState.working(state: .exited, messages: [sent], now: now))
        // Not once the agent answered, nor long after, nor while idle.
        XCTAssertFalse(SimpleState.working(state: .exited, messages: [sent, try message("agent", 960_000)], now: now))
        XCTAssertFalse(SimpleState.working(state: .exited, messages: [sent], now: now.addingTimeInterval(200)))
        XCTAssertFalse(SimpleState.working(state: .idle, messages: [sent], now: now))
        XCTAssertFalse(SimpleState.working(state: .exited, messages: [], now: now))
        // A refused or failed message starts nothing.
        for delivery in [Delivery.rejected, .failed] {
            var refused = sent
            refused.delivery = delivery
            XCTAssertFalse(SimpleState.working(state: .exited, messages: [refused], now: now))
        }
    }

    func testMarkAsReadLeadsTheMenuOnlyWithSomethingUnread() {
        let chat = Topic(id: "lead", title: "Lead", state: .idle, manager: true)
        for simple in [false, true] {
            XCTAssertFalse(ChatAction.menu(for: chat, interrupt: true, pinned: false, simple: simple).joined().contains(.read))
            let menu = ChatAction.menu(for: chat, interrupt: true, pinned: false, simple: simple, unread: true)
            // Right after the voice note.
            XCTAssertEqual(Array(menu.last?.prefix(2) ?? []), [.voiceNote, .read], "\(simple): \(menu)")
        }
    }

    func testSimpleMenusLeaveAdvancedActionsOut() {
        let chats = [
            Topic(id: "own", title: "Own", state: .running),
            Topic(id: "lead", title: "Lead", state: .idle, manager: true),
            Topic(id: "member", title: "Member", state: .idle, managers: ["lead"]),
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
        XCTAssertTrue(full.contains(.interrupt) && full.contains(.teamChoices) && full.contains(.terminal))
        // Simple keeps what a person needs: voice note, rename, ephemeral, stop while working, delete.
        let simple = ChatAction.menu(for: chats[0], interrupt: true, pinned: false, simple: true).joined()
        XCTAssertEqual(Set(simple), [.voiceNote, .mute, .rename, .ephemeral, .stop, .delete])
        for state in [AgentState.idle, .exited, .question, .approval] {
            let quiet = Topic(id: "q", title: "Q", state: state)
            let menu = ChatAction.menu(for: quiet, interrupt: true, pinned: false, simple: true).joined()
            XCTAssertFalse(menu.contains(.stop), "\(state)")
            XCTAssertTrue(menu.contains(.delete), "\(state)")
        }
        let starting = Topic(id: "s", title: "S", state: .starting)
        XCTAssertTrue(ChatAction.menu(for: starting, interrupt: false, pinned: false, simple: true).joined().contains(.stop))
        // No Start for a declared agent in Simple.
        var declared = Topic(id: "d", title: "D", state: .exited)
        declared.declared = WireDeclared(folder: "/p", id: "d", paused: true, idle_stopped: false, failed: nil)
        XCTAssertFalse(ChatAction.menu(for: declared, interrupt: false, pinned: false, simple: true).joined().contains(.start))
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

    func testAFailedCreateSaysWhatWentWrongPlainly() {
        let unreachable = "That repository wasn't found, or you can't reach it."
        for log in [
            "== qa-badclone: clone ==\nfatal: repository 'http://vendetta-git/x.git/' not found",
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
