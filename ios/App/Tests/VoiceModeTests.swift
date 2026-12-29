import AVFoundation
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
    var onLost: (() -> Void)?
    /// The microphone opens.
    var works = true
    private(set) var listening = false
    private(set) var starts = 0

    func start(limit: TimeInterval) async -> Bool {
        starts += 1
        listening = works
        return works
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
        let accepted = await wait { voice.noteId.flatMap { model.state.sent(clientId: $0, in: "t-master") }?.delivery == .accepted }
        XCTAssertTrue(accepted)
        XCTAssertEqual(voice.phase, .waiting)
        return try XCTUnwrap(voice.noteId.flatMap { model.state.sent(clientId: $0, in: "t-master") })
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

    /// Headphones coming off take the microphone and what it recorded: the turn starts over on the
    /// next one, and with none the line says so instead of looking as if it listens.
    func testAMicrophoneThatGoesStartsTheTurnOver() async throws {
        let (model, voice, input, _) = try await voiceChat()
        input.onHeard?()
        XCTAssertTrue(voice.heard)
        input.cancel()
        input.onLost?()
        let again = await wait { input.listening }
        XCTAssertTrue(again)
        XCTAssertFalse(voice.heard)
        XCTAssertNil(voice.noteId, "nothing silent was sent")
        input.works = false
        input.onLost?()
        let paused = await wait { voice.phase == .paused }
        XCTAssertTrue(paused)
        XCTAssertEqual(model.toast?.isError, true)
        model.endVoiceMode()
    }

    /// A phone call or Siri takes the microphone and the voice: the line is muted until it gives them
    /// back, unless the owner had muted it or took it back themselves.
    func testAPhoneCallMutesTheLineUntilItEnds() async throws {
        let (model, voice, input, _) = try await voiceChat()
        defer { done(model) }
        // An app that is not in front goes on only where the phone says it may.
        XCTAssertEqual(VoiceMode.Interruption([AVAudioSessionInterruptionTypeKey: UInt(0)]), .ended(resume: false))
        XCTAssertEqual(
            VoiceMode.Interruption([AVAudioSessionInterruptionTypeKey: UInt(0), AVAudioSessionInterruptionOptionKey: UInt(1)]), .ended(resume: true))
        XCTAssertNil(VoiceMode.Interruption([:]))
        func call(_ type: AVAudioSession.InterruptionType) {
            NotificationCenter.default.post(
                name: AVAudioSession.interruptionNotification, object: nil, userInfo: [AVAudioSessionInterruptionTypeKey: type.rawValue])
        }
        call(.began)
        let muted = await wait { voice.phase == .muted && !input.listening }
        XCTAssertTrue(muted)
        call(.ended)
        let back = await wait { voice.phase == .listening && input.listening }
        XCTAssertTrue(back)
        voice.setMuted(true)
        call(.began)
        call(.ended)
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(voice.phase, .muted, "the owner's own mute stays")
        // One that ends without a word: back in the app, the line is the owner's.
        voice.setMuted(false)
        call(.began)
        NotificationCenter.default.post(name: UIApplication.didBecomeActiveNotification, object: nil)
        let front = await wait { voice.phase == .listening && input.listening }
        XCTAssertTrue(front)
    }

    /// The phone's voice, reading nothing aloud and never done by itself: a simulator's may end at once.
    private final class SilentVoice: AVSpeechSynthesizer {
        var utterances: [AVSpeechUtterance] = []
        var asked: [String] { utterances.map(\.speechString) }
        override func speak(_ utterance: AVSpeechUtterance) { utterances.append(utterance) }
    }

    /// A reading the phone cancels ends, as one it finished does; what another reading or a new rate replaced ends nothing.
    func testAReadingThePhoneCancelsEnds() async throws {
        let rate = UserDefaults.standard.object(forKey: "speechRate")
        defer { UserDefaults.standard.set(rate, forKey: "speechRate") }
        let speaker = Speaker()
        let phone = SilentVoice()
        speaker.synthesizer = phone
        var ends = 0
        speaker.onFinish = { ends += 1 }
        speaker.speak(id: "one", topic: nil, text: "First.")
        speaker.speak(id: "two", topic: nil, text: "Second.")
        speaker.cycleRate()
        XCTAssertEqual(phone.asked, ["First.", "Second.", "Second."])
        for replaced in phone.utterances.prefix(2) { speaker.speechSynthesizer(phone, didCancel: replaced) }
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertTrue(speaker.isSpeaking("two"))
        XCTAssertEqual(ends, 0)
        speaker.speechSynthesizer(phone, didCancel: phone.utterances[2])
        let ended = await wait { !speaker.speaking }
        XCTAssertTrue(ended)
        XCTAssertEqual(ends, 1)
        // One a call cancels before its own notice comes again: it was not heard.
        var asked = 0
        speaker.onRefused = {
            asked += 1
            return true
        }
        speaker.speak(id: "three", topic: nil, text: "Third.")
        speaker.speechSynthesizer(phone, didCancel: phone.utterances[3])
        let refused = await wait { asked == 1 && !speaker.speaking }
        XCTAssertTrue(refused)
        XCTAssertEqual(ends, 1)
    }

    /// A reading a call stops is read again once the call has ended, not as the owner opens the app
    /// during it; one that stops with the headphones is read again at once.
    func testAReadingTheCallStoppedIsReadAfterIt() async throws {
        let (model, voice, input, socket) = try await voiceChat()
        defer { done(model) }
        var free = false
        voice.soundIsFree = { free }
        // Each reading has reached the phone's voice before the next thing happens to it: until then it waits to
        // hear that there is no voice service.
        let phone = SilentVoice()
        model.speaker.synthesizer = phone
        _ = try await speak(model, voice, input)
        agent(socket, running: true)
        reply(socket, "The build is green.")
        let reading = await wait { voice.phase == .speaking && model.speaker.speaking && phone.asked.count == 1 }
        XCTAssertTrue(reading)
        let first = voice.read
        func says(_ reason: UInt?, _ type: UInt = 1) {
            var info: [AnyHashable: Any] = [AVAudioSessionInterruptionTypeKey: type]
            info[AVAudioSessionInterruptionReasonKey] = reason
            NotificationCenter.default.post(name: AVAudioSession.interruptionNotification, object: nil, userInfo: info)
        }
        let gone = AVAudioSession.InterruptionReason.routeDisconnected.rawValue
        XCTAssertEqual(
            VoiceMode.Interruption([AVAudioSessionInterruptionTypeKey: UInt(1), AVAudioSessionInterruptionReasonKey: gone]), .routeGone)
        says(gone)
        let again = await wait { voice.read.count == first.count + 1 && model.speaker.speaking && phone.asked.count == 2 }
        XCTAssertTrue(again, "read again on the speaker")
        // A player that fails with no call about: the phone's voice reads on, and the line is not muted.
        free = true
        model.speaker.refused()
        let on = await wait { phone.asked.count == 3 }
        XCTAssertTrue(on)
        // The end of something it read before is not this reading's.
        model.speaker.speechSynthesizer(phone, didFinish: AVSpeechUtterance(string: "Before."))
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(voice.phase, .speaking)
        XCTAssertTrue(model.speaker.speaking)
        XCTAssertFalse(model.speaker.seekable)
        free = false
        // A call the player hears of before the app does.
        model.speaker.refused()
        let muted = await wait { voice.phase == .muted && !model.speaker.speaking }
        XCTAssertTrue(muted)
        NotificationCenter.default.post(name: UIApplication.didBecomeActiveNotification, object: nil)
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(voice.phase, .muted, "the call still has the sound")
        free = true
        NotificationCenter.default.post(name: UIApplication.didBecomeActiveNotification, object: nil)
        let back = await wait { voice.phase == .speaking && model.speaker.speaking }
        XCTAssertTrue(back)
        XCTAssertEqual(Set(voice.read), Set(first))
    }

    /// A microphone a call holds is no phone without speech recognition; and what a route change leaves of a turn.
    func testWhatVoiceModeHearsWithAndWhatARouteChangeLeaves() {
        struct Held: Error {}
        XCTAssertEqual(SpeechListener.ears(recognizes: true, session: {}, open: { true }), .words)
        XCTAssertEqual(SpeechListener.ears(recognizes: true, session: {}, open: { false }), .level)
        XCTAssertEqual(SpeechListener.ears(recognizes: true, session: {}, open: { throw Held() }), .level)
        XCTAssertEqual(SpeechListener.ears(recognizes: true, session: { throw Held() }, open: { XCTFail("not opened"); return true }), .none)
        XCTAssertEqual(SpeechListener.ears(recognizes: false, session: { XCTFail("not asked") }, open: { XCTFail("not opened"); return true }), .level)
        XCTAssertEqual(SpeechListener.rerouted(turning: true, monitoring: false, ended: true), .keep)
        XCTAssertEqual(SpeechListener.rerouted(turning: true, monitoring: false, ended: false), .startOver)
        XCTAssertEqual(SpeechListener.rerouted(turning: true, monitoring: true, ended: false), .listenOver)
        XCTAssertEqual(SpeechListener.rerouted(turning: false, monitoring: false, ended: false), .nothing)
    }

    /// Starts that overlap, as a mute and an unmute at once, leave nothing recording once cancelled.
    func testTwoOverlappingStartsOfTheLevelDetectorLeaveOne() async throws {
        let input = LevelListener()
        input.recorder.askPermission = { true }
        async let first = input.start(limit: 60)
        async let second = input.start(limit: 60)
        _ = await (first, second)
        input.cancel()
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertFalse(input.recorder.active)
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
        for message in [older, .object(copy)] { socket.event(["type": "message", "message": message]) }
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

    /// Started while the agent waits, voice mode says so in its own audio session, before any microphone has set it up.
    func testVoiceModeStartedWhileTheAgentWaitsHasItsAudioSession() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        XCTAssertEqual(model.state.topics["t-approval"]?.state, .approval)
        let audio = AVAudioSession.sharedInstance()
        try audio.setCategory(.ambient)
        let input = FakeVoiceInput()
        model.startVoiceMode(topic: "t-approval", input: input)
        let voice = try XCTUnwrap(model.voiceMode)
        XCTAssertEqual(voice.phase, .needsScreen)
        XCTAssertEqual(audio.category, .playAndRecord)
        XCTAssertEqual(input.starts, 0)
        done(model)
    }

    /// The end of one voice mode, still queued, leaves the session to the one that starts right after it.
    func testAnEndOfTheAudioSessionStandsUntilSomethingTakesIt() throws {
        let asked = SessionTurns.now()
        XCTAssertTrue(SessionTurns.stands(asked))
        try SpeechListener.activateVoiceChat()
        XCTAssertFalse(SessionTurns.stands(asked))
        XCTAssertTrue(SessionTurns.stands(SessionTurns.now()))
    }

    /// Listening over a reading begins, begins again where the microphone went, or leaves a turn alone.
    func testListeningOverAReadingOpensAMicrophoneThatWent() {
        let next = SpeechListener.Monitoring.next
        for running in [true, false] {
            XCTAssertEqual(next(true, false, running), .ignore, "a finished turn waits for its end")
        }
        XCTAssertEqual(next(false, false, true), .begin)
        XCTAssertEqual(next(true, true, true), .ignore)
        XCTAssertEqual(next(false, true, true), .ignore)
        for (inTurn, monitoring) in [(false, false), (true, true), (false, true)] {
            XCTAssertEqual(next(inTurn, monitoring, false), .reopen)
        }
    }

    /// When voice's computer is away, Listen, voice mode, and command mode say so by name and never fall back to device speech.
    func testAwayVoiceRefusesListenAndMicrophoneWithoutDeviceSpeech() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let socket = try XCTUnwrap(MockSocket.live)
        let away = "Voice runs on studio, which is off"
        socket.event([
            "type": "features",
            "features": [
                "personal_hub": true,
                "narration": false,
                "narration_away": .string(away),
                "narration_rewrite": false,
                "transcription": false,
                "transcription_away": .string(away),
                "voice_max_seconds": 900,
            ],
        ])
        let updated = await wait { model.state.narrationAway == away && model.state.transcriptionAway == away }
        XCTAssertTrue(updated)
        XCTAssertEqual(model.listing.transcriptionAway, away)
        XCTAssertTrue(model.voiceModeOn)
        XCTAssertTrue(model.offers(.voice))
        XCTAssertEqual(model.away(.voice), away)
        XCTAssertEqual(model.away(.command), away)

        model.speaker.speak(id: "m1", topic: "t-master", text: "Hello there")
        XCTAssertFalse(model.speaker.speaking, "must not start device speech when voice's computer is away")
        XCTAssertNil(model.speaker.current)
        XCTAssertEqual(model.toast?.text, away)
        XCTAssertEqual(model.toast?.isError, true)

        model.toast = nil
        let input = FakeVoiceInput()
        model.startVoiceMode(topic: "t-master", input: input)
        XCTAssertNil(model.voiceMode)
        XCTAssertEqual(input.starts, 0)
        XCTAssertEqual(model.toast?.text, away)
        XCTAssertEqual(model.toast?.isError, true)

        model.toast = nil
        model.enterCommand(input: input)
        XCTAssertNil(model.command)
        XCTAssertEqual(model.toast?.text, away)
        XCTAssertEqual(model.toast?.isError, true)
        done(model)
    }
}
