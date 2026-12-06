import Foundation
import VendettaKit

// The `elevenlabs-websocket` transport: ElevenLabs' agent WebSocket at the signed URL the
// provider minted, the phone's sound, and nudges, the provider's way to speak first. A
// nudge is a `user_message` with the provider's nonce, sent only when it can't take a
// turn's place.

/// What ElevenLabs' agent WebSocket sends the app during a call.
enum ElevenLabsEvent: Equatable {
    /// The conversation began: the audio formats each way, as `pcm_16000`.
    case metadata(output: String?, input: String?)
    /// A piece of the voice, 16-bit little-endian PCM, under the response it belongs to.
    case audio(Data, event: Int)
    /// The owner spoke over the voice: what is queued before `event` is dropped.
    case interruption(event: Int)
    case ping(event: Int)
    /// What ElevenLabs heard the owner say in one finished turn.
    case userTranscript(String)
    /// The words the voice speaks, and what it actually spoke once cut short.
    case agentResponse(String)
    case agentCorrection(String)
    /// How likely the owner is speaking now, 0 to 1.
    case vad(Double)
    case other

    static func parse(_ text: String) -> ElevenLabsEvent? {
        guard let json = try? JSON.parse(text) else { return nil }
        switch json["type"].string {
        case "conversation_initiation_metadata":
            let event = json["conversation_initiation_metadata_event"]
            return .metadata(output: event["agent_output_audio_format"].string, input: event["user_input_audio_format"].string)
        case "audio":
            let event = json["audio_event"]
            guard let base64 = event["audio_base_64"].string, let data = Data(base64Encoded: base64) else { return .other }
            return .audio(data, event: event["event_id"].int ?? 0)
        case "interruption":
            return .interruption(event: json["interruption_event"]["event_id"].int ?? 0)
        case "ping":
            return .ping(event: json["ping_event"]["event_id"].int ?? 0)
        case "user_transcript":
            return .userTranscript(json["user_transcription_event"]["user_transcript"].string ?? "")
        case "agent_response":
            return .agentResponse(json["agent_response_event"]["agent_response"].string ?? "")
        case "agent_response_correction":
            return .agentCorrection(json["agent_response_correction_event"]["corrected_agent_response"].string ?? "")
        case "vad_score":
            return .vad(json["vad_score_event"]["vad_score"].number ?? 0)
        default:
            return .other
        }
    }

    /// The sample rate of a `pcm_RATE` format; 16 kHz for anything else.
    static func rate(_ format: String?) -> Double {
        guard let format, format.hasPrefix("pcm_"), let rate = Double(format.dropFirst(4)), rate > 0 else { return 16_000 }
        return rate
    }
}

/// What the app sends ElevenLabs.
enum ElevenLabsMessage {
    /// Starts the conversation with the agent's own settings.
    static let initiation = JSON.object(["type": "conversation_initiation_client_data"]).serialized()

    /// The microphone's audio since the last chunk, as base64 PCM.
    static func audio(_ pcm: Data) -> String {
        JSON.object(["user_audio_chunk": .string(pcm.base64EncodedString())]).serialized()
    }

    static func userMessage(_ text: String) -> String {
        JSON.object(["type": "user_message", "text": .string(text)]).serialized()
    }

    static func pong(_ event: Int) -> String {
        JSON.object(["type": "pong", "event_id": .number(Double(event))]).serialized()
    }

    /// The text a nudge sends: `⟦vt NONCE⟧`.
    static func nudge(_ nonce: String) -> String { "⟦vt \(nonce)⟧" }

    /// A transcript of a nudge, which nobody said.
    static func isNudge(_ text: String) -> Bool {
        text.range(of: "⟦vt [0-9a-f]{32}⟧", options: .regularExpression) != nil
    }

    /// A nonce is 32 lowercase hex characters.
    static func validNonce(_ nonce: String) -> Bool {
        nonce.range(of: "^[0-9a-f]{32}$", options: .regularExpression) != nil
    }
}

/// The line to ElevenLabs for one call.
@MainActor
protocol ElevenLabsLine: AnyObject {
    var onEvent: ((ElevenLabsEvent) -> Void)? { get set }
    /// The line closed, from either end or on an error; heard once.
    var onClose: (() -> Void)? { get set }
    func open(_ url: URL)
    func send(_ text: String)
    func close()
}

/// ElevenLabs' agent WebSocket on `URLSessionWebSocketTask`.
@MainActor
final class ElevenLabsSocket: ElevenLabsLine {
    var onEvent: ((ElevenLabsEvent) -> Void)?
    var onClose: (() -> Void)?
    private var task: URLSessionWebSocketTask?
    private var closed = false

    func open(_ url: URL) {
        let task = URLSession.shared.webSocketTask(with: url)
        task.maximumMessageSize = 4 * 1024 * 1024
        self.task = task
        task.resume()
        receive(task)
    }

    private func receive(_ task: URLSessionWebSocketTask) {
        task.receive { [weak self] result in
            Task { @MainActor in
                guard let self, self.task === task, !self.closed else { return }
                switch result {
                case .success(let message):
                    let text: String? =
                        switch message {
                        case .string(let text): text
                        case .data(let data): String(data: data, encoding: .utf8)
                        @unknown default: nil
                        }
                    if let text, let event = ElevenLabsEvent.parse(text) { self.onEvent?(event) }
                    self.receive(task)
                case .failure:
                    self.finish()
                }
            }
        }
    }

    func send(_ text: String) {
        guard let task, !closed else { return }
        task.send(.string(text)) { [weak self] error in
            guard error != nil else { return }
            Task { @MainActor in self?.finish() }
        }
    }

    func close() {
        guard !closed else { return }
        closed = true
        task?.cancel(with: .normalClosure, reason: nil)
        task = nil
    }

    private func finish() {
        guard !closed else { return }
        close()
        onClose?()
    }
}

/// Whether the owner is speaking now: ElevenLabs' voice activity when it
/// sends any, else the microphone's level against the room's own.
struct OwnerSpeech {
    static let vadOn = 0.5
    /// How long one high reading counts; `VENDETTA_TEST_VOICE_HOLD_MS` in a debug build, as
    /// isim's slow frames space readings out past it.
    static let hold: TimeInterval = {
        #if DEBUG
            if let ms = ProcessInfo.processInfo.environment["VENDETTA_TEST_VOICE_HOLD_MS"].flatMap(Double.init) { return ms / 1000 }
        #endif
        return 0.4
    }()
    private var vadAt: TimeInterval?
    private var hasVad = false
    private var gate = LevelGate()
    private var loud = false

    mutating func vad(_ score: Double, at now: TimeInterval) {
        hasVad = true
        if score >= Self.vadOn { vadAt = now }
    }

    mutating func level(_ level: Float, at now: TimeInterval) {
        guard !hasVad else { return }
        switch gate.feed(level, at: now) {
        case .heard: loud = true
        case .ended:
            loud = false
            gate = LevelGate()
        case .none: break
        }
    }

    func speaking(at now: TimeInterval) -> Bool {
        hasVad ? vadAt.map { now - $0 <= Self.hold } ?? false : loud
    }
}

/// The `elevenlabs-websocket` module: `line` and `audio` stand in for tests and the mock.
struct ElevenLabsModule: VoiceTransportModule {
    static let kind = "elevenlabs-websocket"
    var kind: String { Self.kind }
    var make: @MainActor () -> (any ElevenLabsLine, any VoiceCallAudioIO) = { (ElevenLabsSocket(), VoiceCallAudio()) }
    var clock: @MainActor () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }

    struct NoURL: Error {}

    func open(_ fields: [String: JSON], events: VoiceTransportEvents) async throws -> any VoiceTransport {
        guard let text = fields["url"]?.string, let url = URL(string: text), ["wss", "ws"].contains(url.scheme ?? "") else {
            throw NoURL()
        }
        let (line, audio) = make()
        let transport = ElevenLabsTransport(line: line, audio: audio, events: events, clock: clock)
        line.open(url)
        // The conversation starts with the agent's own settings.
        line.send(ElevenLabsMessage.initiation)
        return transport
    }
}

@MainActor
final class ElevenLabsTransport: VoiceTransport {
    /// A nudge waits for this much quiet on both sides; a continuation's only for its piece to end.
    static let nudgeQuiet: TimeInterval = 0.5
    /// A nudge older than this is dropped.
    static let nudgeMaxAge: TimeInterval = 30
    /// After a turn (the owner's or a nudge's), a nudge waits for its answer to start, or this long.
    static let nudgeAnswer: TimeInterval = 6

    let line: any ElevenLabsLine
    let audio: any VoiceCallAudioIO
    /// For tests: the nudges sent, in order.
    private(set) var nudged: [String] = []
    private var nudges: [(nonce: String, at: TimeInterval, continues: Bool)] = []
    private let events: VoiceTransportEvents
    private let clock: () -> TimeInterval
    private var playing = false
    private var quietSince: TimeInterval?
    /// A turn waits for its answer until then; 0 once it started.
    private var answerBy: TimeInterval = 0
    private var speech = OwnerSpeech()
    /// The last interruption's event: it names the owner's new turn, so audio of
    /// older responses still arriving is dropped and that turn's answer plays.
    private var cutBefore = 0
    private var audioStarted = false
    private var ended = false

    init(line: any ElevenLabsLine, audio: any VoiceCallAudioIO, events: VoiceTransportEvents, clock: @escaping () -> TimeInterval) {
        self.line = line
        self.audio = audio
        self.events = events
        self.clock = clock
        line.onEvent = { [weak self] in self?.received($0) }
        line.onClose = { [weak self] in
            guard let self, !self.ended else { return }
            self.events.closed()
        }
        audio.onChunk = { [weak self] chunk in
            guard let self, !self.ended else { return }
            self.line.send(ElevenLabsMessage.audio(chunk))
        }
    }

    /// Nudges held for quiet.
    var held: Int { nudges.count }

    private func received(_ event: ElevenLabsEvent) {
        guard !ended else { return }
        switch event {
        case .metadata(let output, let input):
            guard !audioStarted else { return }
            audioStarted = true
            Task {
                let ok = await audio.start(input: ElevenLabsEvent.rate(input), output: ElevenLabsEvent.rate(output))
                // Ended while the microphone was asked for: it goes again.
                if ok, ended { audio.close() }
                if !ok, !ended {
                    end()
                    events.failed("The microphone is unavailable.")
                }
            }
        case .audio(let pcm, let event):
            guard event >= cutBefore else { return }
            audio.play(pcm)
            setPlaying(true)
        case .interruption(let event):
            // Barge-in: the voice stops here at once; the agent goes on.
            cutBefore = max(cutBefore, event)
            audio.flush()
            playing = false
            events.interrupted()
        case .ping(let event):
            line.send(ElevenLabsMessage.pong(event))
        case .userTranscript(let text):
            if ElevenLabsMessage.isNudge(text) { return }
            // The owner's turn waits for its answer: a nudge now would take its place.
            answerBy = clock() + Self.nudgeAnswer
            events.transcript(true, text)
        case .agentResponse(let text), .agentCorrection(let text):
            answerBy = 0
            events.transcript(false, text)
        case .vad(let score):
            speech.vad(score, at: clock())
        case .other:
            break
        }
    }

    private func setPlaying(_ on: Bool) {
        guard on != playing else { return }
        playing = on
        // The answer is playing: the next nudge may follow once it ends.
        if on { answerBy = 0 }
        events.speaking(on)
    }

    func event(_ event: [String: JSON]) {
        // The last turn closed without a word: no answer to wait for.
        if event["kind"]?.string == "unanswered" {
            answerBy = 0
            return
        }
        guard event["kind"]?.string == "nudge", let nonce = event["nonce"]?.string, ElevenLabsMessage.validNonce(nonce)
        else { return }
        let continues = event["continue"]?.bool == true
        // A held nonce again, marked: it became a continuation.
        if let held = nudges.firstIndex(where: { $0.nonce == nonce }) {
            if continues { nudges[held].continues = true }
            return
        }
        nudges.append((nonce, clock(), continues))
    }

    /// Follows the player, then sends a held nudge once both sides were quiet long enough and no turn waits.
    func tick(_ call: any VoiceCallView) {
        guard !ended else { return }
        let now = clock()
        speech.level(audio.level, at: now)
        setPlaying(audio.playing)
        nudges.removeAll { now - $0.at > Self.nudgeMaxAge }
        // Thinking is a turn being answered: a nudge would replace it.
        if playing || call.playing || call.hearing || call.thinking {
            quietSince = nil
            return
        }
        let since = quietSince ?? now
        quietSince = since
        // A hair under, so ticks summed in floating point still reach it.
        guard let next = nudges.first, audioStarted, now - since >= (next.continues ? 0 : Self.nudgeQuiet) - 0.001,
            now >= answerBy
        else { return }
        let nonce = nudges.removeFirst().nonce
        line.send(ElevenLabsMessage.userMessage(ElevenLabsMessage.nudge(nonce)))
        events.send(["kind": "nudged", "nonce": .string(nonce)])
        nudged.append(nonce)
        answerBy = now + Self.nudgeAnswer
        quietSince = nil
    }

    func setMuted(_ muted: Bool) { audio.muted = muted }

    var inputLevel: Float { audio.muted ? 0 : audio.level }
    var outputLevel: Float { audio.outputLevel }

    func ownerSpeaking(at now: TimeInterval) -> Bool { speech.speaking(at: now) }

    func end() {
        guard !ended else { return }
        ended = true
        nudges = []
        line.close()
        audio.close()
    }
}
