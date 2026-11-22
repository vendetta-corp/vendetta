import Foundation
import VendettaKit
import XCTest

@testable import Vendetta

/// Command mode's rules on their own: the words that always work, which
/// approval "allow" answers, a reply's agent lines, and the feed's cover.
final class CommandWordTests: XCTestCase {
    func testWordsMatchOnlyAWholeShortUtterance() {
        XCTAssertEqual(CommandWord.match("Mute.")?.word, .mute)
        XCTAssertEqual(CommandWord.match("ok, stop please")?.word, .stop)
        XCTAssertEqual(CommandWord.match("Unmute")?.word, .unmute)
        XCTAssertEqual(CommandWord.match("say that again")?.word, .repeatLast)
        XCTAssertEqual(CommandWord.match("hang up")?.word, .end)
        XCTAssertEqual(CommandWord.match("Never mind")?.word, .cancel)
        XCTAssertEqual(CommandWord.match("don’t")?.word, .cancel)
        XCTAssertEqual(CommandWord.match("Allow once")?.word, .allow)
        XCTAssertEqual(CommandWord.match("allow release notes"), .init(word: .allow, rest: "release notes"))
        XCTAssertEqual(CommandWord.match("Deny for deploy staging."), .init(word: .deny, rest: "deploy staging"))
        // "What's new" and anything longer go to the Master.
        XCTAssertNil(CommandWord.match("what's new"))
        XCTAssertNil(CommandWord.match("mute the release notes agent for now please"))
        XCTAssertNil(CommandWord.match("stop the deploy"))
        XCTAssertNil(CommandWord.match("please"))
        XCTAssertNil(CommandWord.match(""))
    }

    struct Card: CommandWaiting {
        var topic: String
        var message: String
        var title: String
    }

    func testAllowAnswersTheNamedTheOpenOrTheOnlyApprovalElseNone() {
        let notes = Card(topic: "t-notes", message: "m1", title: "Release notes")
        let deploy = Card(topic: "t-deploy", message: "m2", title: "Deploy staging")
        XCTAssertEqual(CommandSubject.of([Card](), lookingAt: nil), .none)
        XCTAssertEqual(CommandSubject.of([notes], lookingAt: nil), .one(notes))
        XCTAssertEqual(CommandSubject.of([notes, deploy], lookingAt: nil), .ambiguous([notes, deploy]))
        XCTAssertEqual(CommandSubject.of([notes, deploy], lookingAt: "t-deploy"), .one(deploy))
        XCTAssertEqual(CommandSubject.of([notes, deploy], lookingAt: nil, named: "release"), .one(notes))
        XCTAssertEqual(CommandSubject.of([notes, deploy], lookingAt: "t-deploy", named: "Release Notes!"), .one(notes))
        XCTAssertEqual(CommandSubject.of([notes, deploy], lookingAt: nil, named: "the docs"), .ambiguous([notes, deploy]))
        XCTAssertEqual(
            CommandSubject.ambiguousText([notes, deploy]),
            "2 approvals wait: Release notes and Deploy staging. Say allow or deny with the agent's name, or open its chat.")
    }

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
        XCTAssertEqual(AgentLines.lines(markdown).map(\.hash), [a, b, c])
        XCTAssertEqual(AgentLines.lines(markdown).first?.label, "Deploy")
        XCTAssertNil(AgentLines.hash("See vendetta://conversation/\(a)"))
        // Speech, as the chat reads it, without the lines that show as rows.
        let spoken = "Two agents are working; Deploy waits on you. Deploy. vendetta://conversation/\(b). Docs. see Docs too. Its reply."
        XCTAssertEqual(AgentLines.without(markdown, spoken: spoken), "Two agents are working; Deploy waits on you. see Docs too. Its reply.")
        // Lines the phone cannot show as rows stay.
        XCTAssertEqual(
            AgentLines.without(markdown, spoken: spoken, only: [a]),
            "Two agents are working; Deploy waits on you. vendetta://conversation/\(b). Docs. see Docs too. Its reply.")
    }

    func testTheFeedCoversTopLevelQuestionsAndEveryApprovalNeverTheMaster() {
        let lone = Topic(id: "t-1", title: "Lone", state: .question)
        let member = Topic(id: "t-2", title: "Member", state: .question, managers: ["t-3"])
        let manager = Topic(id: "t-3", title: "Lead", state: .question, manager: true, managers: ["t-4"])
        let master = Topic(id: "t-m", title: "Master", state: .approval, master: true)
        XCTAssertTrue(PriorityCard.covered(lone, .question))
        XCTAssertFalse(PriorityCard.covered(member, .question))
        XCTAssertTrue(PriorityCard.covered(member, .approval))
        XCTAssertTrue(PriorityCard.covered(manager, .question))
        XCTAssertFalse(PriorityCard.covered(master, .approval))
        XCTAssertEqual(PriorityCard.clip("Run the whole release pipeline now", 20), "Run the whole…")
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

    /// The owner says `text`; over a reading, only where the line listens over it.
    func say(_ text: String) {
        guard listening else { return }
        words = text
        if monitoring {
            monitoring = false
            onBargeIn?()
        } else {
            onHeard?()
        }
        onEnded?()
    }
}

/// Command mode against the app's mock: the frames it sends, the Master's
/// reply as rows, and approvals answered by voice.
extension AppModelTests {
    /// `reply`: the Master answers the line's opening, as the mock does, with four agents' links.
    private func commandLine(reply: Bool = false) async throws -> (AppModel, CommandMode, FakeWordInput) {
        MockSocket.commandFrames = []
        MockSocket.commandReplied = !reply
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let input = FakeWordInput()
        model.enterCommand(input: input)
        let command = try XCTUnwrap(model.command)
        let listening = await wait { input.listening }
        XCTAssertTrue(listening)
        return (model, command, input)
    }

    private func endCommand(_ model: AppModel) {
        model.leaveCommand()
        CommandMode.cancelSeconds = 3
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
        let replied = await wait { command.lastReply(in: model.state)?.rows.isEmpty == false }
        XCTAssertTrue(replied)
        let reply = try XCTUnwrap(command.lastReply(in: model.state))
        XCTAssertEqual(reply.text, "Two agents are working; Deploy waits on your approval.")
        XCTAssertEqual(reply.rows.map(\.topic), ["t-approval", "t-running", "t-question"])
        XCTAssertEqual(reply.more, 1)
        // The sheet tells the Master which agent "it" is, and closing it says none.
        command.look(at: .init(topic: "t-running", hash: reply.rows[1].hash))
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
        endCommand(model)
        let off = await wait { MockSocket.commandFrames.last == ["type": "command", "on": false] }
        XCTAssertTrue(off)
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
        endCommand(model)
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
        endCommand(model)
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
        let sent = await wait { command.voice.turn.note != nil && input.listening }
        XCTAssertTrue(sent, "sent, and overheard while the Master works")
        input.say("end")
        XCTAssertNil(model.command)
        endCommand(model)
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
        endCommand(model)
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
        endCommand(model)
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
        endCommand(model)
    }

    func testWhileMutedOnlyUnmuteSaidAloudIsHeardAndNothingIsSent() async throws {
        let (model, command, input) = try await commandLine()
        command.setMuted(true)
        let listening = await wait { input.listening }
        XCTAssertTrue(listening, "muted, the phone still recognizes words")
        input.say("tell the deploy agent to wait")
        XCTAssertEqual(command.voice.phase, .muted)
        XCTAssertNil(command.voice.turn.note, "nothing is sent")
        let again = await wait { input.listening }
        XCTAssertTrue(again)
        input.say("unmute")
        XCTAssertNotEqual(command.voice.phase, .muted)
        endCommand(model)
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
        endCommand(model)
    }
}
