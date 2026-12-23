import Foundation
import VendettaKit
import XCTest

@testable import Vendetta

/// Command mode's rules through the kit (its cases: `fixtures/kit/command.json`):
/// a reply's agent lines, as the call screen and speech read them.
final class CommandWordTests: XCTestCase {
    func testAReplyLineThatIsOneChatLinkIsAnAgentLine() {
        let a = String(repeating: "a", count: 32)
        let b = String(repeating: "b", count: 32)
        let c = String(repeating: "c", count: 32)
        let markdown = """
            Two agents are working; **Deploy** waits on you.

            [Deploy](vendetta://conversation/\(a))

            vendetta://conversation/\(b)

            - [Docs](vendetta://conversation/\(c))
            - see [Docs](vendetta://conversation/\(c)) too

            [Its reply](vendetta://conversation/\(a)/reply/0123abcd)
            """
        XCTAssertEqual(commandAgentLines(markdown: markdown).map(\.hash), [a, b, c])
        XCTAssertEqual(commandAgentLines(markdown: markdown).first?.label, "Deploy")
        XCTAssertNil(commandAgentLine(text: "See vendetta://conversation/\(a)"))
        // Speech, as the chat reads it, without the lines that show as rows.
        let spoken = "Two agents are working; Deploy waits on you. Deploy. vendetta://conversation/\(b). Docs. see Docs too. Its reply."
        XCTAssertEqual(commandWithoutAgentLines(markdown: markdown, spoken: spoken, only: nil), "Two agents are working; Deploy waits on you. see Docs too. Its reply.")
        // Lines the phone cannot show as rows stay.
        XCTAssertEqual(
            commandWithoutAgentLines(markdown: markdown, spoken: spoken, only: [a]),
            "Two agents are working; Deploy waits on you. vendetta://conversation/\(b). Docs. see Docs too. Its reply.")
    }
}

/// A microphone whose phone recognizes words: `say` is a whole utterance.
@MainActor
final class FakeWordInput: VoiceInput {
    var level: Float = 0
    var onHeard: (() -> Void)?
    var onEnded: (() -> Void)?
    var onBargeIn: (() -> Void)?
    var words = ""
    var recognizes = true
    /// A reading is under way and the line listens over it.
    private(set) var monitoring = false
    var elapsed: TimeInterval = 1
    private(set) var listening = false

    func start(limit: TimeInterval) async -> Bool {
        listening = true
        words = ""
        return true
    }

    func finish() -> OutgoingAttachment? {
        guard listening else { return nil }
        listening = false
        return OutgoingAttachment(kind: .voice, mime: "audio/mp4", data: Data([0, 1, 2, 3]), fileName: "voice-note.m4a", duration: 1)
    }

    func cancel() {
        listening = false
        monitoring = false
    }

    func close() { cancel() }

    func monitor(_ on: Bool) {
        if on {
            guard !listening else { return }
            listening = true
            monitoring = true
        } else if monitoring {
            cancel()
        }
    }

    /// The owner begins to speak; over a reading, only where the line listens over it.
    func begin() {
        guard listening else { return }
        if monitoring {
            monitoring = false
            onBargeIn?()
        } else {
            onHeard?()
        }
    }

    /// The owner says `text`.
    func say(_ text: String) {
        guard listening else { return }
        words = text
        begin()
        onEnded?()
    }
}

/// Command mode against the app's mock: the frames it sends, the Master's
/// reply as rows, and approvals answered by voice.
extension AppModelTests {
    /// `reply`: the Master answers the line's opening, as the mock does, with four agents' links.
    /// `lag`: how long after its first word speech is noticed; as it begins unless given.
    private func commandLine(reply: Bool = false, lag: TimeInterval = 0) async throws -> (AppModel, CommandMode, FakeWordInput) {
        MockSocket.commandFrames = []
        MockSocket.commandReplied = !reply
        CommandMode.speechLag = lag
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let input = FakeWordInput()
        model.enterCommand(input: input)
        let command = try XCTUnwrap(model.command)
        let listening = await wait { input.listening }
        XCTAssertTrue(listening)
        // The microphone opens before the server has heard of the line.
        let told = await wait { !MockSocket.commandFrames.isEmpty }
        XCTAssertTrue(told)
        let seen = await wait { command.shownCard == nil || !command.inSight.isEmpty }
        XCTAssertTrue(seen)
        return (model, command, input)
    }

    private func endCommand(_ model: AppModel) async {
        await endLine(model)
        CommandMode.cancelSeconds = 3
        CommandMode.speechLag = WordTurn.lead
        MockSocket.approvalDecisions["deploy"] = nil
        MockSocket.commandReplied = false
    }

    /// The reading under way ends, as the speaker says when the last word was heard.
    private func readThrough(_ model: AppModel, _ command: CommandMode, _ input: FakeWordInput) async {
        model.speaker.stop(notify: true)
        let listening = await wait { command.voice.phase == .listening && input.listening }
        XCTAssertTrue(listening, "listening again after the reading")
    }

    func testCommandModeTellsVendettaWhatTheOwnerLooksAtAndEnds() async throws {
        let (model, command, _) = try await commandLine(reply: true)
        XCTAssertEqual(MockSocket.commandFrames.first, ["type": "command", "on": true])
        // The Master's reply names four agents: three rows and one more, its sentence large.
        let replied = await wait { command.reply?.rows.isEmpty == false }
        XCTAssertTrue(replied)
        let reply = try XCTUnwrap(command.reply)
        XCTAssertEqual(reply.text, "Two agents are working; Deploy waits on your approval.")
        XCTAssertEqual(reply.rows.map(\.topic), ["t-approval", "t-running", "t-question"])
        XCTAssertEqual(reply.more, 1)
        // The sheet tells the Master which agent "it" is, and closing it says none.
        command.look(at: .init(topic: "t-running"))
        let looking = await wait { MockSocket.commandFrames.count == 2 }
        XCTAssertTrue(looking)
        XCTAssertEqual(
            MockSocket.commandFrames.last,
            ["type": "command", "on": true, "looking_at": .string(MockSocket.conversationHash("t-running"))])
        XCTAssertTrue(model.isViewing("t-running"))
        command.look(at: nil)
        let closed = await wait { MockSocket.commandFrames.count == 3 }
        XCTAssertTrue(closed)
        XCTAssertEqual(MockSocket.commandFrames.last, ["type": "command", "on": true])
        // End: off, and the line is gone.
        await endCommand(model)
        XCTAssertEqual(MockSocket.commandFrames.last, ["type": "command", "on": false])
        XCTAssertNil(model.command)
    }

    func testAllowByVoiceIsReadBackWaitsWhileTheOwnerSpeaksAndCanBeCancelled() async throws {
        let (model, command, input) = try await commandLine()
        CommandMode.cancelSeconds = 0.5
        let approvals = command.cards.filter { $0.kind == .approval }
        XCTAssertEqual(approvals.map(\.topic), ["t-approval"], "Deploy's open dialog is the only approval")
        XCTAssertEqual(command.shownCard?.topic, approvals.first?.topic, "it takes the screen")
        // "allow": read back, then the countdown, which waits while the owner speaks.
        input.say("Allow.")
        let pending = await wait { command.pending != nil }
        XCTAssertTrue(pending)
        XCTAssertEqual(command.pending?.reading, true)
        XCTAssertTrue(command.voice.read.last?.hasPrefix("readback-") == true)
        await readThrough(model, command, input)
        input.onHeard?()
        try await Task.sleep(nanoseconds: 1_000_000_000)
        XCTAssertNotNil(command.pending, "held while the owner speaks")
        XCTAssertNil(MockSocket.approvalDecisions["deploy"])
        // "cancel": nothing goes.
        input.say("cancel")
        XCTAssertNil(command.pending)
        XCTAssertEqual(command.voice.read.last, "cancelled")
        await readThrough(model, command, input)
        try await Task.sleep(nanoseconds: 700_000_000)
        XCTAssertNil(MockSocket.approvalDecisions["deploy"])
        // Again, left to run out: the dialog's own Allow once goes, and its card goes with it.
        input.say("allow")
        await readThrough(model, command, input)
        let allowed = await wait { MockSocket.approvalDecisions["deploy"] == "allowed" }
        XCTAssertTrue(allowed)
        let gone = await wait { !command.cards.contains { $0.kind == .approval } }
        XCTAssertTrue(gone)
        await endCommand(model)
    }

    /// One that can't be seen, under an agent's chat or with the phone locked, comes to the screen to be read first.
    func testAllowByVoiceAnswersOnlyWhatStoodOnScreen() async throws {
        let (model, command, input) = try await commandLine()
        for away in [{ command.look(at: .init(topic: "t-running")) }, { command.setCardsAside() }, { model.foreground = false }] {
            away()
            input.say("allow")
            XCTAssertNil(command.pending)
            XCTAssertNil(command.lookingAt)
            XCTAssertEqual(command.shownCard?.topic, "t-approval")
            XCTAssertTrue(command.voice.read.last?.hasPrefix("unread-") == true)
            model.foreground = true
            await readThrough(model, command, input)
            let seen = await wait { !command.inSight.isEmpty }
            XCTAssertTrue(seen)
            input.say("allow")
            XCTAssertNotNil(command.pending)
            command.cancel()
            await readThrough(model, command, input)
        }
        XCTAssertNil(MockSocket.approvalDecisions["deploy"])
        await endCommand(model)
    }

    /// Words begun before it came to the screen are not for it.
    func testAllowByVoiceAnswersOnlyWhatStoodOnScreenAsItWasSaid() async throws {
        let (model, command, input) = try await commandLine()
        command.look(at: .init(topic: "t-running"))
        input.begin()
        command.look(at: nil)
        let seen = await wait { !command.inSight.isEmpty }
        XCTAssertTrue(seen)
        input.words = "allow"
        input.onEnded?()
        XCTAssertNil(command.pending)
        XCTAssertTrue(command.voice.read.last?.hasPrefix("unread-") == true)
        await readThrough(model, command, input)
        input.say("allow")
        XCTAssertNotNil(command.pending)
        await endCommand(model)
    }

    /// Nor are words the phone noticed only once it stood there: they began before.
    func testAllowByVoiceBeganBeforeThePhoneNoticedIt() async throws {
        let (model, command, input) = try await commandLine(lag: 0.6)
        command.look(at: .init(topic: "t-running"))
        try await Task.sleep(nanoseconds: 500_000_000)
        command.look(at: nil)
        let seen = await wait { !command.inSight.isEmpty }
        XCTAssertTrue(seen)
        input.say("allow")
        XCTAssertNil(command.pending)
        XCTAssertTrue(command.voice.read.last?.hasPrefix("unread-") == true)
        await readThrough(model, command, input)
        try await Task.sleep(nanoseconds: 1_000_000_000)
        input.say("allow")
        XCTAssertNotNil(command.pending)
        await endCommand(model)
    }

    /// Words Vendetta makes out after the owner spoke again are for what stood there as they were said.
    func testWordsMadeOutLateAreForWhatStoodThereAsTheyWereSaid() async throws {
        let (model, command, input) = try await commandLine()
        input.recognizes = false
        MockSocket.heldTranscripts = []
        defer { MockSocket.heldTranscripts = nil }
        command.look(at: .init(topic: "t-running"))
        input.say("allow")
        let asked = await wait { MockSocket.heldTranscripts?.count == 1 }
        XCTAssertTrue(asked)
        command.look(at: nil)
        let seen = await wait { !command.inSight.isEmpty }
        XCTAssertTrue(seen)
        command.voice.say(id: "note", text: "Deploy needs you.")
        input.begin()
        XCTAssertTrue(command.voice.heard)
        MockSocket.heldTranscripts?.first?()
        // Not over what the owner is saying: once they are done.
        let matched = await wait { !command.voice.onWay }
        XCTAssertTrue(matched)
        XCTAssertEqual(command.voice.read.last, "note")
        input.cancel()
        input.onEnded?()
        let unread = await wait { command.voice.read.last?.hasPrefix("unread-") == true }
        XCTAssertTrue(unread)
        XCTAssertNil(command.pending)
        await endCommand(model)
    }

    /// Said while Vendetta still makes out the turn before, a turn goes right after it, once; one the owner went on
    /// with after its pause goes whole.
    func testATurnThatEndsWhileTheOneBeforeIsMadeOutGoesRightAfterIt() async throws {
        let (model, command, input) = try await commandLine()
        input.recognizes = false
        MockSocket.heldTranscripts = []
        MockSocket.transcript = "check the build"
        defer {
            MockSocket.heldTranscripts = nil
            MockSocket.transcript = "allow"
        }
        func mine() -> [Message] { (model.state.messages["t-master"] ?? []).filter { $0.from == .owner } }
        let before = mine().count
        input.say("check the build")
        let asked = await wait { MockSocket.heldTranscripts?.count == 1 }
        XCTAssertTrue(asked)
        command.voice.say(id: "note", text: "Deploy needs you.")
        input.elapsed = 8
        input.begin()
        input.onEnded?()
        XCTAssertTrue(command.voice.onWay)
        input.onHeard?()
        MockSocket.heldTranscripts?.first?()
        let first = await wait { mine().count == before + 1 }
        XCTAssertTrue(first)
        XCTAssertTrue(input.listening, "the owner went on: still recorded")
        input.onEnded?()
        let second = await wait { mine().count == before + 2 }
        XCTAssertTrue(second)
        XCTAssertEqual(mine().suffix(2).map(\.kind), [.text, .voice])
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(mine().count, before + 2)
        await endCommand(model)
    }

    /// In its own chat, one that has just come to stand, or is under a sheet, comes to the screen to be read first.
    func testAllowByVoiceInAChatWaitsForItsAnswers() async throws {
        let (model, command, input) = try await commandLine()
        let approval = try XCTUnwrap(command.cards.first { $0.topic == "t-approval" })
        for covered in [false, true] {
            command.look(at: .init(topic: "t-approval"))
            let chat = ChatScrollTests.Chat(rows: 3)
            chat.asks = [approval.message]
            chat.append(approval.message, height: 200)
            command.opened("t-approval", chat.scroll)
            if covered {
                let seen = await wait {
                    chat.view.layoutIfNeeded()
                    return command.inSight == [approval.message]
                }
                XCTAssertTrue(seen)
                chat.window.rootViewController?.present(UIViewController(), animated: false, completion: nil)
                chat.settle()
            }
            input.say("allow")
            XCTAssertNil(command.pending)
            XCTAssertNil(command.lookingAt)
            XCTAssertTrue(command.voice.read.last?.hasPrefix("unread-") == true)
            await readThrough(model, command, input)
        }
        XCTAssertNil(MockSocket.approvalDecisions["deploy"])
        await endCommand(model)
    }

    /// An approval's card shows its call; one that is not whole has no Allow, on the screen or by voice.
    func testAnApprovalNotShownWholeIsOnlyDeniedOrOpened() async throws {
        MockSocket.openApproval = "partial"
        defer { MockSocket.openApproval = nil }
        let (model, command, input) = try await commandLine()
        let card = try XCTUnwrap(command.cards.first { $0.kind == .approval })
        XCTAssertNotNil(card.call?.partial)
        XCTAssertNil(card.allow)
        XCTAssertNotNil(card.deny)
        XCTAssertEqual(card.sayHint(alone: true), "Say deny, or open its chat.")
        input.say("allow")
        XCTAssertNil(command.pending)
        XCTAssertFalse(command.answer(card, allow: true))
        await readThrough(model, command, input)
        input.say("deny")
        XCTAssertEqual(command.pending?.allow, false)
        XCTAssertNil(MockSocket.approvalDecisions["deploy"])
        await endCommand(model)
    }

    /// An edit's lines are on its card, so it is allowed there.
    func testAnEditIsAllowedUnderItsLines() async throws {
        MockSocket.openApproval = "edit"
        defer { MockSocket.openApproval = nil }
        let (model, command, _) = try await commandLine()
        let card = try XCTUnwrap(command.cards.first { $0.kind == .approval })
        XCTAssertEqual(card.call?.diff.count, 40)
        XCTAssertEqual(card.call?.args, "replace_all: true")
        XCTAssertNotNil(card.allow)
        XCTAssertEqual(card.sayHint(alone: true), "Say allow or deny.")
        XCTAssertEqual(card.sayHint(alone: false), "Say allow or deny with its name.")
        await endCommand(model)
    }

    /// No word tells one agent's approvals apart: each is answered on its card, and named with its subagent there.
    func testNoWordIsOfferedForOneOfAnAgentsSeveralApprovals() async throws {
        MockSocket.openApproval = "subagents"
        defer { MockSocket.openApproval = nil }
        let (model, command, _) = try await commandLine()
        let cards = command.cards.filter { $0.kind == .approval }
        XCTAssertEqual(cards.count, 3)
        XCTAssertTrue(cards.allSatisfy { $0.beside && $0.sayHint(alone: false) == nil })
        let links = try XCTUnwrap(cards.first { $0.call?.agent == "Link check" })
        XCTAssertEqual(links.who, "subagent “Link check” of \(links.title)")
        await endCommand(model)
    }

    func testAllowWithSeveralApprovalsSaysWhichAndAnswersNone() async throws {
        let (model, command, input) = try await commandLine()
        let socket = try XCTUnwrap(MockSocket.live)
        socket.emitMessage(
            topic: "t-thinking", from: "agent", text: "Approval needed",
            extra: [
                "approval": ["tool": "Bash", "title": "Clear the cart cache", "code": "rm -rf cache/carts"],
                "buttons": [[["text": "Allow once", "data": "a:carts:allow"], ["text": "Deny", "data": "a:carts:deny", "role": "cancel"]]],
            ])
        let two = await wait { command.cards.filter { $0.kind == .approval }.count == 2 }
        XCTAssertTrue(two)
        // The new one is announced after a tone, as an agent needing the owner.
        let announced = await wait { command.voice.read.contains { $0.hasPrefix("priority-") } }
        XCTAssertTrue(announced)
        await readThrough(model, command, input)
        input.say("allow")
        XCTAssertNil(command.pending, "ambiguous: nothing is answered")
        XCTAssertTrue(command.voice.read.last?.hasPrefix("ambiguous-") == true)
        await readThrough(model, command, input)
        // Named, it is one.
        input.say("deny cart totals")
        XCTAssertEqual(command.pending?.card.topic, "t-thinking")
        XCTAssertEqual(command.pending?.allow, false)
        await endCommand(model)
    }

    func testCommandWordsMuteRepeatAndEndTheLine() async throws {
        let (model, command, input) = try await commandLine()
        input.say("mute")
        XCTAssertEqual(command.voice.phase, .muted)
        XCTAssertEqual(command.line, .muted(waiting: 0))
        command.setMuted(false)
        let listening = await wait { input.listening }
        XCTAssertTrue(listening)
        input.say("what's new")
        // Not a word: it goes to the Master as the owner's words.
        let sent = await wait { command.voice.noteId != nil && input.listening }
        XCTAssertTrue(sent, "sent, and overheard while the Master works")
        input.say("end")
        XCTAssertNil(model.command)
        await endCommand(model)
        XCTAssertNil(model.command)
    }

    func testSpeakingOverTheReadBackStopsItAndCancelIsHeard() async throws {
        let (model, command, input) = try await commandLine()
        input.say("allow")
        let reading = await wait { command.pending?.reading == true && input.monitoring }
        XCTAssertTrue(reading, "the read-back is read, and the line listens over it")
        // Barge-in: the owner's word stops the reading and is heard.
        input.say("cancel")
        XCTAssertNil(command.pending)
        XCTAssertEqual(command.voice.read.last, "cancelled")
        XCTAssertNil(MockSocket.approvalDecisions["deploy"])
        await endCommand(model)
    }

    func testTalkOverRepliesOffKeepsTheReadingGoing() async throws {
        UserDefaults.standard.set(false, forKey: VoiceMode.bargeInKey)
        defer { UserDefaults.standard.removeObject(forKey: VoiceMode.bargeInKey) }
        let (model, command, input) = try await commandLine()
        input.say("allow")
        let reading = await wait { command.pending?.reading == true }
        XCTAssertTrue(reading)
        XCTAssertFalse(input.listening, "nobody listens over the reading")
        input.say("cancel")
        XCTAssertEqual(command.pending?.reading, true, "the read-back goes on")
        await endCommand(model)
    }

    func testTheTickPlaysWhileTheMasterThinksUntilStop() async throws {
        CommandMode.tickSeconds = 0.05
        // The Master thinks until the test says otherwise.
        MockSocket.scriptedAgents = ["t-master"]
        defer {
            CommandMode.tickSeconds = 2.5
            MockSocket.scriptedAgents = []
        }
        let (model, command, input) = try await commandLine()
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(command.ticks, 0, "no tick while listening")
        input.say("what's new")
        let ticking = await wait { command.ticks >= 2 }
        XCTAssertTrue(ticking, "it ticks while the Master thinks")
        command.stopMaster()
        let stopped = command.ticks
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(command.ticks, stopped, "Stop ends it")
        await endCommand(model)
    }

    func testWhileMutedOnlyUnmuteSaidAloudIsHeardAndNothingIsSent() async throws {
        let (model, command, input) = try await commandLine()
        command.setMuted(true)
        let listening = await wait { input.listening }
        XCTAssertTrue(listening, "muted, the phone still recognizes words")
        input.say("tell the deploy agent to wait")
        XCTAssertEqual(command.voice.phase, .muted)
        XCTAssertNil(command.voice.noteId, "nothing is sent")
        let again = await wait { input.listening }
        XCTAssertTrue(again)
        input.say("unmute")
        XCTAssertNotEqual(command.voice.phase, .muted)
        await endCommand(model)
    }

    /// The Master names an agent whose chat comes a moment later: its row shows once the chat does.
    func testAReplysAgentRowShowsOnceItsChatArrives() async throws {
        let (model, command, _) = try await commandLine()
        let socket = try XCTUnwrap(MockSocket.live)
        let link = "vendetta://conversation/\(MockSocket.conversationHash("t-later"))"
        socket.emitMessage(
            topic: "t-master", from: "agent", text: "Started one more.\n\n[Docs](\(link))",
            extra: ["format": "markdown", "refs": [["link": .string(link), "topic": "t-later"]]])
        let replied = await wait { command.reply?.text.hasPrefix("Started one more") == true }
        XCTAssertTrue(replied)
        XCTAssertEqual(command.reply?.rows.map(\.topic), [])
        socket.event(["type": "topic", "topic": MockSocket.topic("t-later", "Docs", "running", group: "g-mux")])
        let row = await wait { command.reply?.rows.map(\.topic) == ["t-later"] }
        XCTAssertTrue(row)
        XCTAssertEqual(command.reply?.text, "Started one more.")
        await endCommand(model)
    }

    /// The Master acts on the chat on screen, never its session's copy elsewhere.
    func testLookingAtNamesTheVeryChatByItsOwnKey() async throws {
        let (model, command, _) = try await commandLine()
        let socket = try XCTUnwrap(MockSocket.live)
        let shared = MockSocket.conversationHash("t-running")
        for (id, key) in [("t-host", "b"), ("t-boxed", "c")] {
            guard case .object(var topic) = MockSocket.topic(id, id, "idle", group: "g-mux") else { return XCTFail("a topic") }
            topic["conversation"] = .string(shared)
            topic["fleet_key"] = .string(String(repeating: key, count: 32))
            socket.event(["type": "topic", "topic": .object(topic)])
            let told = await wait { model.state.topics[id] != nil }
            XCTAssertTrue(told)
            let before = MockSocket.commandFrames.count
            command.look(at: .init(topic: id))
            let sent = await wait { MockSocket.commandFrames.count == before + 1 }
            XCTAssertTrue(sent)
            XCTAssertEqual(MockSocket.commandFrames.last?["looking_at"].string, String(repeating: key, count: 32))
        }
        await endCommand(model)
    }

    func testACardsAgentOpensByItsChatsOwnConversationHash() async throws {
        let (model, command, _) = try await commandLine()
        let hash = MockSocket.conversationHash("t-approval")
        XCTAssertEqual(model.state.topics["t-approval"]?.conversation, hash)
        // No message links to Deploy: its own hash names it.
        let card = try XCTUnwrap(command.cards.first { $0.topic == "t-approval" })
        command.open(card)
        let sent = await wait { MockSocket.commandFrames.count == 2 }
        XCTAssertTrue(sent)
        XCTAssertEqual(MockSocket.commandFrames.last, ["type": "command", "on": true, "looking_at": .string(hash)])
        XCTAssertEqual(command.lookingAt?.topic, "t-approval")
        await endCommand(model)
    }
}
