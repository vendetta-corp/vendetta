import Foundation
import VendettaKit
import XCTest

@testable import Vendetta

/// The microphone, as a test plays the owner: `say()` is speech, then a pause.
@MainActor
final class FakeVoiceInput: VoiceInput {
    var level: Float = 0
    var onHeard: (() -> Void)?
    var onEnded: (() -> Void)?
    private(set) var listening = false
    private(set) var starts = 0

    func start(limit: TimeInterval) async -> Bool {
        starts += 1
        listening = true
        return true
    }

    func finish() -> OutgoingAttachment? {
        guard listening else { return nil }
        listening = false
        return OutgoingAttachment(kind: .voice, mime: "audio/mp4", data: Data([0, 1, 2, 3]), fileName: "voice-note.m4a", duration: 3)
    }

    func cancel() { listening = false }
    func close() { listening = false }

    func say() {
        onHeard?()
        onEnded?()
    }
}

/// Voice mode against the app's own frames in the order the router sends
/// them: the note's echo, accepted, and transcript come from the mock, and
/// each test plays the Master's turn.
extension AppModelTests {
    private func voiceChat() async throws -> (AppModel, VoiceMode, FakeVoiceInput, MockSocket) {
        MockSocket.scriptedAgents = ["t-master"]
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let input = FakeVoiceInput()
        model.startVoiceMode(topic: "t-master", input: input)
        let voice = try XCTUnwrap(model.voiceMode)
        let listening = await wait { input.listening }
        XCTAssertTrue(listening)
        return (model, voice, input, try XCTUnwrap(MockSocket.live))
    }

    /// The owner speaks; the note is sent and the mock accepts it.
    private func speak(_ model: AppModel, _ voice: VoiceMode, _ input: FakeVoiceInput) async throws -> Message {
        input.say()
        let accepted = await wait { voice.turn.noteMessage(in: model.state, topic: "t-master")?.delivery == .accepted }
        XCTAssertTrue(accepted)
        XCTAssertEqual(voice.phase, .waiting)
        return try XCTUnwrap(voice.turn.noteMessage(in: model.state, topic: "t-master"))
    }

    /// The Master's state, as the router's rename of its chat brings it.
    private func agent(_ socket: MockSocket, running: Bool) {
        if running { MockSocket.running.insert("t-master") } else { MockSocket.running.remove("t-master") }
        if let topic = socket.topicJSON("t-master") { socket.event(["type": "topic", "topic": topic]) }
    }

    private func reply(_ socket: MockSocket, _ text: String) {
        socket.emitMessage(topic: "t-master", from: "agent", text: text, extra: ["format": "markdown"])
    }

    /// The reading ended, as the speaker says when the last word was heard.
    private func heard(_ model: AppModel, _ voice: VoiceMode, _ input: FakeVoiceInput) async {
        model.speaker.stop(notify: true)
        let listening = await wait { voice.phase == .listening && input.listening }
        XCTAssertTrue(listening)
    }

    private func done(_ model: AppModel) {
        model.endVoiceMode()
        MockSocket.scriptedAgents = []
        MockSocket.running.remove("t-master")
    }

    /// As the router sends a turn's end: the chat's rename to idle comes
    /// before the final reply it drains from the transcript. Voice mode
    /// goes back to listening at idle, and the reply that follows is still
    /// read, before the owner says anything.
    func testVoiceModeReadsAReplyThatComesAfterTheAgentWentIdle() async throws {
        let (model, voice, input, socket) = try await voiceChat()
        _ = try await speak(model, voice, input)
        agent(socket, running: true)
        // The turn's in-between response, never read.
        socket.event(["type": "message", "message": [
            "id": .string(socket.next()), "topic": "t-master", "from": "agent", "ts": socket.now(), "kind": "text",
            "format": "progress", "text": "", "responses": ["Looking at the agents."], "same": ["progress-0"], "rev": 1,
        ]])
        agent(socket, running: false)
        let idle = await wait { voice.phase == .listening && input.listening }
        XCTAssertTrue(idle, "nothing to read yet: listening again")
        reply(socket, "Two agents need you: **Deploy** and **Docs**.")
        let read = await wait { voice.read.count == 1 }
        XCTAssertTrue(read, "the reply after idle is read")
        XCTAssertFalse(input.listening, "the microphone stops while it reads")
        await heard(model, voice, input)
        XCTAssertTrue(input.listening)
        XCTAssertEqual(voice.read.count, 1)
        done(model)
    }

    /// A reply can land before the app sees the agent running; it is read
    /// once, and the running and idle that follow change nothing.
    func testVoiceModeReadsAReplyThatComesBeforeTheAgentRuns() async throws {
        let (model, voice, input, socket) = try await voiceChat()
        _ = try await speak(model, voice, input)
        reply(socket, "Done.")
        let read = await wait { voice.read.count == 1 }
        XCTAssertTrue(read)
        agent(socket, running: true)
        agent(socket, running: false)
        _ = await wait { model.state.topics["t-master"]?.state == .idle }
        await heard(model, voice, input)
        XCTAssertEqual(voice.read.count, 1)
        done(model)
    }

    /// A reply the router edits afterwards, as when its references resolve,
    /// is read once, and so is one a history refresh brings again; older
    /// transcript it brings is not read at all.
    func testVoiceModeReadsAnEditedReplyOnceAndNotAgainOnRefresh() async throws {
        let (model, voice, input, socket) = try await voiceChat()
        let note = try await speak(model, voice, input)
        agent(socket, running: true)
        let id = socket.next()
        var message: [String: JSON] = [
            "id": .string(id), "topic": "t-master", "from": "agent", "ts": socket.now(), "kind": "text",
            "format": "markdown", "text": "Deploy is waiting on **approval**.",
        ]
        socket.event(["type": "message", "message": .object(message)])
        let read = await wait { voice.read == [id] }
        XCTAssertTrue(read)
        message["text"] = "Deploy is waiting on **approval** in its terminal."
        socket.event(["type": "edit", "message": .object(message)])
        var copy = message
        copy["history"] = true
        let older: JSON = [
            "id": "1000", "topic": "t-master", "from": "agent", "ts": .number(Double(note.ts - 60_000)), "kind": "text",
            "format": "markdown", "text": "An older reply.", "history": true,
        ]
        socket.event(["type": "messages", "messages": [older, .object(copy)]])
        agent(socket, running: false)
        _ = await wait { model.state.find("t-master", id: "1000") != nil && model.state.topics["t-master"]?.state == .idle }
        await heard(model, voice, input)
        XCTAssertEqual(voice.read, [id])
        done(model)
    }

    /// A note Vendetta refuses, as when its transcription failed, is said
    /// so, and voice mode listens again.
    func testVoiceModeSaysARefusedNoteAndListensAgain() async throws {
        let (model, voice, input, socket) = try await voiceChat()
        let note = try await speak(model, voice, input)
        socket.refuse("t-master", note.id, "Transcribing your voice note failed.")
        let said = await wait { voice.read.count == 1 }
        XCTAssertTrue(said)
        XCTAssertEqual(model.speaker.current?.text, VoiceMode.refusedNotice)
        await heard(model, voice, input)
        XCTAssertTrue(input.listening)
        done(model)
    }
}
