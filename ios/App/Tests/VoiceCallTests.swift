import Foundation
import VendettaKit
import XCTest

@testable import Vendetta

/// ElevenLabs' socket as a test plays it: what the app sent, and events the test emits.
@MainActor
final class FakeElevenLabsLine: ElevenLabsLine {
    var onEvent: ((ElevenLabsEvent) -> Void)?
    var onClose: (() -> Void)?
    private(set) var url: URL?
    private(set) var sent: [String] = []
    private(set) var closed = false

    func open(_ url: URL) { self.url = url }
    func send(_ text: String) { sent.append(text) }
    func close() { closed = true }

    func emit(_ json: JSON) {
        if let event = ElevenLabsEvent.parse(json.serialized()) { onEvent?(event) }
    }

    func remoteClose() {
        closed = true
        onClose?()
    }

    /// The user messages sent, which are nudges.
    var userMessages: [String] {
        sent.compactMap { (try? JSON.parse($0)).flatMap { $0["type"] == "user_message" ? $0["text"].string : nil } }
    }
}

/// The phone's sound as a test sets it.
@MainActor
final class FakeCallAudio: VoiceCallAudioIO {
    var onChunk: ((Data) -> Void)?
    var muted = false
    var level: Float = 0
    var outputLevel: Float = 0
    var playing = false
    var available = true
    private(set) var started = false
    private(set) var played: [Data] = []
    private(set) var flushes = 0
    private(set) var closed = false

    func start(input: Double, output: Double) async -> Bool {
        started = available
        return available
    }

    func play(_ pcm: Data) {
        played.append(pcm)
        playing = true
    }

    func flush() {
        flushes += 1
        playing = false
    }

    func close() { closed = true }
}

/// A call against a fake host, ElevenLabs socket, and sound, on the test's clock.
@MainActor
final class CallHarness {
    nonisolated static let nonce = "0123456789abcdef0123456789abcdef"
    nonisolated static let other = "fedcba9876543210fedcba9876543210"
    nonisolated static let url = "wss://example.invalid/v1/convai/conversation?conversation_signature=x"

    var clock: TimeInterval = 1000
    var frames: [JSON] = []
    var requests: [[String: JSON]] = []
    var toasts: [String] = []
    var endedCalls = 0
    let line = FakeElevenLabsLine()
    let audio = FakeCallAudio()
    var reply: AppModel.RequestOutcome
    var call: VoiceCall!

    nonisolated static func started(_ transport: JSON = ["kind": "elevenlabs-websocket", "url": .string(url)]) -> AppModel.RequestOutcome {
        .done(["type": "voice_started", "request": "r", "ok": true, "session": "s1", "transport": transport, "expires_ms": 1])
    }

    init(reply: AppModel.RequestOutcome = CallHarness.started(), topic: String? = nil) {
        self.reply = reply
        let module = ElevenLabsModule(make: { [unowned self] in (self.line, self.audio) }, clock: { [unowned self] in self.clock })
        let host = VoiceCallHost(
            request: { [unowned self] fields in
                self.requests.append(fields)
                return self.reply
            },
            send: { [unowned self] in self.frames.append($0) },
            toast: { [unowned self] text, _ in self.toasts.append(text) },
            ended: { [unowned self] _ in self.endedCalls += 1 })
        call = VoiceCall(topic: topic, host: host, modules: [module], clock: { [unowned self] in self.clock }, ticks: false)
        call.closeGrace = 0.05
    }

    /// Starts the call and lets ElevenLabs begin the conversation.
    func connect(live: Bool = true) async {
        await call.start()
        line.emit([
            "type": "conversation_initiation_metadata",
            "conversation_initiation_metadata_event": ["agent_output_audio_format": "pcm_16000", "user_input_audio_format": "pcm_16000"],
        ])
        await settle()
        if live { voice("live") }
    }

    func settle() async {
        for _ in 0..<10 { await Task.yield() }
    }

    func voice(_ phase: String, session: String = "s1", topic: String? = nil, agent: String? = nil, reason: String? = nil) {
        var fields: [String: JSON] = ["session": .string(session), "phase": .string(phase)]
        if let topic { fields["topic"] = .string(topic) }
        if let agent { fields["agent"] = .string(agent) }
        if let reason { fields["reason"] = .string(reason) }
        call.voice(try! JSON.object(fields).decode(WireVoiceCall.self))
    }

    func nudge(_ nonce: String = CallHarness.nonce, session: String = "s1", continues: Bool = false) {
        var event: [String: JSON] = ["kind": "nudge", "nonce": .string(nonce)]
        if continues { event["continue"] = .bool(true) }
        call.provider(WireVoiceCallProvider(session: session, event: event))
    }

    /// The `nudged` events told to the provider.
    var nudged: [String] {
        frames.filter { $0["type"] == "voice_provider" && $0["event"]["kind"] == "nudged" }.compactMap { $0["event"]["nonce"].string }
    }

    var types: [String] { frames.compactMap { $0["type"].string } }

    /// Moves the clock in 100 ms ticks, as the call's timer would.
    func advance(_ seconds: TimeInterval) {
        for _ in 0..<Int((seconds * 10).rounded()) {
            clock += 0.1
            call.tick()
        }
    }

    func transcript(_ text: String) {
        line.emit(["type": "user_transcript", "user_transcription_event": ["user_transcript": .string(text)]])
    }

    func response(_ text: String) {
        line.emit(["type": "agent_response", "agent_response_event": ["agent_response": .string(text)]])
    }

    func audioEvent(_ event: Int) {
        line.emit(["type": "audio", "audio_event": ["audio_base_64": .string(Data([1, 0, 2, 0]).base64EncodedString()), "event_id": .number(Double(event))]])
    }
}

@MainActor
final class VoiceCallTests: XCTestCase {
    func testOffersItsTransportsThenConnectsToTheSignedURL() async {
        let h = CallHarness(topic: "t-1")
        await h.connect()
        XCTAssertEqual(h.requests.first?["type"], "voice_start")
        XCTAssertEqual(h.requests.first?["topic"], "t-1")
        XCTAssertEqual(h.requests.first?["transports"], ["elevenlabs-websocket"])
        XCTAssertEqual(h.line.url?.absoluteString, CallHarness.url)
        XCTAssertEqual(h.line.sent.first, ElevenLabsMessage.initiation)
        XCTAssertTrue(h.audio.started)
        XCTAssertEqual(h.call.phase, .listening)
    }

    func testAsksForTheMasterWithoutATopic() async {
        let h = CallHarness()
        await h.call.start()
        XCTAssertNil(h.requests.first?["topic"])
    }

    func testTakesAFirstEventThatIsAlreadyLiveOrThinking() async {
        for phase in ["live", "thinking"] {
            let h = CallHarness()
            // Before the start's reply.
            h.voice(phase)
            await h.connect(live: false)
            XCTAssertEqual(h.call.server.rawValue, phase)
            XCTAssertEqual(h.call.phase, phase == "live" ? .listening : .thinking)
        }
    }

    func testSaysWhyARefusedStartFailedAndEnds() async {
        let h = CallHarness(reply: .failed("Voice conversation isn't set up."))
        await h.call.start()
        XCTAssertEqual(h.call.phase, .ended)
        XCTAssertEqual(h.toasts, ["Voice conversation isn't set up."])
        XCTAssertEqual(h.endedCalls, 1)
    }

    func testEndsWhenTheProviderPickedAKindItHasNoModuleFor() async {
        let h = CallHarness(reply: CallHarness.started(["kind": "other", "url": .string(CallHarness.url)]))
        await h.call.start()
        XCTAssertEqual(h.call.ending, .failed)
        XCTAssertNil(h.line.url)
        XCTAssertEqual(h.endedCalls, 1)
    }

    func testFollowsTheServerAndIgnoresAnotherSession() async {
        let h = CallHarness()
        await h.connect()
        h.voice("thinking", topic: "t-2", agent: "running")
        XCTAssertEqual(h.call.phase, .thinking)
        XCTAssertEqual(h.call.topic, "t-2")
        XCTAssertEqual(h.call.agent, .running)
        h.voice("ended", session: "s0", reason: "limit")
        XCTAssertNil(h.call.ending)
    }

    func testPlaysAndHearsOverTheServersPhase() async {
        let h = CallHarness()
        await h.connect()
        h.audioEvent(1)
        XCTAssertEqual(h.call.phase, .speaking)
        h.audio.playing = false
        h.advance(0.1)
        XCTAssertEqual(h.call.phase, .listening)
        h.line.emit(["type": "vad_score", "vad_score_event": ["vad_score": .number(0.9)]])
        h.advance(0.1)
        XCTAssertEqual(h.call.phase, .hearing)
        h.advance(0.5)
        XCTAssertEqual(h.call.phase, .listening)
    }

    func testSendsANudgeAfterHalfASecondOfQuietAndTellsTheProvider() async {
        let h = CallHarness()
        await h.connect()
        h.nudge()
        h.advance(0.4)
        XCTAssertTrue(h.line.userMessages.isEmpty)
        h.advance(0.2)
        XCTAssertEqual(h.line.userMessages, ["⟦vt \(CallHarness.nonce)⟧"])
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testIgnoresUnknownEventsAMalformedNonceAndARepeatedOne() async {
        let h = CallHarness()
        await h.connect()
        h.call.provider(WireVoiceCallProvider(session: "s1", event: ["kind": "other", "nonce": .string(CallHarness.nonce)]))
        h.nudge("not-a-nonce")
        h.nudge()
        h.nudge()
        h.advance(1)
        h.response("Ok.")
        h.advance(7)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testHoldsANudgeWhileTheVoicePlaysOrTheOwnerSpeaks() async {
        let h = CallHarness()
        await h.connect()
        h.nudge()
        h.audioEvent(1)
        h.advance(1)
        XCTAssertTrue(h.nudged.isEmpty)
        h.audio.playing = false
        h.line.emit(["type": "vad_score", "vad_score_event": ["vad_score": .number(0.9)]])
        h.advance(0.3)
        XCTAssertTrue(h.nudged.isEmpty)
        h.advance(1)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testSendsAContinuationAsSoonAsThePieceBeforeItEnds() async {
        let h = CallHarness()
        await h.connect()
        h.response("The first piece.")
        h.audioEvent(1)
        h.nudge(continues: true)
        h.advance(1)
        XCTAssertTrue(h.nudged.isEmpty)
        h.audio.playing = false
        h.advance(0.1)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testAHeldNudgeBecomesAContinuationWhenItsNonceComesAgainMarked() async {
        let h = CallHarness()
        await h.connect()
        h.response("The first piece.")
        h.audioEvent(1)
        h.nudge()
        h.nudge(continues: true)
        h.advance(1)
        h.audio.playing = false
        h.advance(0.1)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testStopsWaitingForAnAnswerTheProviderSaysWillNotCome() async {
        let h = CallHarness()
        await h.connect()
        h.transcript("go ahead")
        h.nudge(continues: true)
        h.advance(1)
        XCTAssertTrue(h.nudged.isEmpty)
        h.call.provider(WireVoiceCallProvider(session: "s1", event: ["kind": "unanswered"]))
        h.advance(0.1)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testHoldsAContinuationWhileTheOwnerSpeaks() async {
        let h = CallHarness()
        await h.connect()
        h.nudge(continues: true)
        h.line.emit(["type": "vad_score", "vad_score_event": ["vad_score": .number(0.9)]])
        h.advance(0.3)
        XCTAssertTrue(h.nudged.isEmpty)
        h.advance(1)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testHoldsANudgeWhileATurnIsThinking() async {
        let h = CallHarness()
        await h.connect()
        h.nudge()
        h.voice("thinking")
        h.advance(2)
        XCTAssertTrue(h.nudged.isEmpty)
        h.voice("live")
        h.advance(0.6)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testHoldsANudgeUntilTheOwnersTurnStartsBeingAnswered() async {
        let h = CallHarness()
        await h.connect()
        h.transcript("How is it going?")
        h.nudge()
        h.advance(2)
        XCTAssertTrue(h.nudged.isEmpty)
        h.response("It's on the tests.")
        h.advance(0.6)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testHoldsANudgeAfterTheOwnersTurnForAtMostTheAnswerWait() async {
        let h = CallHarness()
        await h.connect()
        h.transcript("How is it going?")
        h.nudge()
        h.advance(5.5)
        XCTAssertTrue(h.nudged.isEmpty)
        h.advance(1)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testANudgesOwnTranscriptNeitherWaitsNorShows() async {
        let h = CallHarness()
        await h.connect()
        h.transcript("⟦vt \(CallHarness.other)⟧")
        XCTAssertNil(h.call.said)
        h.nudge()
        h.advance(0.6)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testSendsTheNextNudgeOnlyAfterTheLastOnesAnswerPlayed() async {
        let h = CallHarness()
        await h.connect()
        h.nudge()
        h.nudge(CallHarness.other)
        h.advance(0.6)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
        h.advance(1)
        XCTAssertEqual(h.nudged.count, 1)
        h.audioEvent(2)
        h.advance(1)
        h.audio.playing = false
        h.advance(0.6)
        XCTAssertEqual(h.nudged, [CallHarness.nonce, CallHarness.other])
    }

    func testDropsANudgeOlderThan30Seconds() async {
        let h = CallHarness()
        await h.connect()
        h.nudge()
        h.voice("thinking")
        h.advance(31)
        h.voice("live")
        h.advance(1)
        XCTAssertTrue(h.nudged.isEmpty)
    }

    func testTakesNudgesAndEventsThatArriveBeforeTheStartsReply() async {
        let h = CallHarness()
        h.voice("live")
        h.nudge()
        await h.connect(live: false)
        h.advance(0.6)
        XCTAssertEqual(h.nudged, [CallHarness.nonce])
    }

    func testBargeInDropsTheCutResponsesAudio() async {
        let h = CallHarness()
        await h.connect()
        h.audioEvent(1)
        h.line.emit(["type": "interruption", "interruption_event": ["event_id": 2]])
        XCTAssertEqual(h.audio.flushes, 1)
        XCTAssertEqual(h.call.interruptions, 1)
        let played = h.audio.played.count
        h.audioEvent(1)
        XCTAssertEqual(h.audio.played.count, played)
        h.audioEvent(2)
        XCTAssertEqual(h.audio.played.count, played + 1)
    }

    func testAnswersPings() async {
        let h = CallHarness()
        await h.connect()
        h.line.emit(["type": "ping", "ping_event": ["event_id": 7]])
        XCTAssertTrue(h.line.sent.contains(ElevenLabsMessage.pong(7)))
    }

    func testMovesToAnotherAgentWithVoiceFocus() async {
        let h = CallHarness()
        await h.connect()
        h.call.focus("t-3")
        XCTAssertEqual(h.frames.last, ["type": "voice_focus", "session": "s1", "topic": "t-3"])
        h.call.focus(nil)
        XCTAssertEqual(h.frames.last, ["type": "voice_focus", "session": "s1"])
    }

    func testMutesTheMicrophoneAndHearsNothingWhileMuted() async {
        let h = CallHarness()
        await h.connect()
        h.call.setMuted(true)
        XCTAssertTrue(h.audio.muted)
        h.line.emit(["type": "vad_score", "vad_score_event": ["vad_score": .number(0.9)]])
        h.advance(0.1)
        XCTAssertEqual(h.call.phase, .muted)
        h.call.setMuted(false)
        XCTAssertFalse(h.audio.muted)
    }

    func testStopsWithVoiceStopAndClosesTheSocket() async {
        let h = CallHarness()
        await h.connect()
        h.call.stop()
        XCTAssertEqual(h.frames.last, ["type": "voice_stop", "session": "s1"])
        XCTAssertTrue(h.line.closed)
        XCTAssertTrue(h.audio.closed)
        XCTAssertTrue(h.toasts.isEmpty)
        XCTAssertEqual(h.endedCalls, 1)
    }

    func testEndsWhenTheServerEndsItSayingWhy() async {
        let h = CallHarness()
        await h.connect()
        h.voice("ended", reason: "limit")
        XCTAssertEqual(h.call.ending, .server(.limit))
        XCTAssertEqual(h.toasts, ["The conversation reached its time limit."])
        XCTAssertFalse(h.types.contains("voice_stop"))
        XCTAssertTrue(h.line.closed)
    }

    func testEndsQuietlyWhenTheVoiceHungUp() async {
        let h = CallHarness()
        await h.connect()
        h.voice("ended", reason: "hangup")
        XCTAssertEqual(h.call.ending, .server(.hangup))
        XCTAssertTrue(h.toasts.isEmpty)
    }

    func testEndsBothSidesWhenTheSocketCloses() async throws {
        let h = CallHarness()
        await h.connect()
        h.line.remoteClose()
        XCTAssertNil(h.call.ending)
        try await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(h.call.ending, .server(.connection))
        XCTAssertEqual(h.frames.last, ["type": "voice_stop", "session": "s1"])
    }

    func testTakesTheServersReasonWhenItFollowsTheSocketClosing() async throws {
        let h = CallHarness()
        await h.connect()
        h.line.remoteClose()
        h.voice("ended", reason: "provider")
        try await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(h.call.ending, .server(.provider))
        XCTAssertFalse(h.types.contains("voice_stop"))
    }

    func testEndsWhenTheAppsConnectionDrops() async {
        let h = CallHarness()
        await h.connect()
        h.call.dropped()
        XCTAssertEqual(h.call.ending, .server(.connection))
        XCTAssertFalse(h.types.contains("voice_stop"))
    }

    func testEndsWhenTheMicrophoneIsUnavailable() async {
        let h = CallHarness()
        h.audio.available = false
        await h.connect(live: false)
        XCTAssertEqual(h.call.ending, .failed)
        XCTAssertEqual(h.toasts, ["The microphone is unavailable."])
        XCTAssertEqual(h.frames.last, ["type": "voice_stop", "session": "s1"])
    }

    func testClosesASocketThatConnectsAfterTheOwnerEnded() async {
        let h = CallHarness()
        h.voice("live")
        let start = Task { await h.call.start() }
        h.call.stop()
        await start.value
        XCTAssertNil(h.line.url)
        XCTAssertEqual(h.endedCalls, 1)
    }
}
