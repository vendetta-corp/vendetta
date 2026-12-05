import Foundation
import VendettaKit

#if DEBUG

/// A voice call under the app's mock, end to end: the server's `voice_*` methods and
/// events, the provider's nudges, ElevenLabs' agent WebSocket (`MockElevenLabsLine`), a
/// brain that relays, answers, and speaks progress and the reply by nudge, and the
/// phone's sound (`MockCallAudio`). The owner speaks with `say` and `hold`, as
/// `vendetta://mock-say/TEXT` and `vendetta://mock-hold` do in isim while a call is on.
/// On with `MUX_VOICE_CONVERSATION`; `MUX_VOICE_FIRST=live` makes the first `voice`
/// event `live`, before `voice_started`.
@MainActor
final class MockVoiceCall {
    static let shared = MockVoiceCall()
    nonisolated(unsafe) static var on = ProcessInfo.processInfo.environment["MUX_VOICE_CONVERSATION"] != nil
    nonisolated(unsafe) static var firstLive = ProcessInfo.processInfo.environment["MUX_VOICE_FIRST"] == "live"
    /// How long a relayed turn runs, how often progress is offered, and how long each spoken word plays.
    nonisolated(unsafe) static var turnSeconds = Double(ProcessInfo.processInfo.environment["MUX_VOICE_TURN_SECONDS"] ?? "") ?? 16
    nonisolated(unsafe) static var progressSeconds =
        Double(ProcessInfo.processInfo.environment["MUX_VOICE_PROGRESS_SECONDS"] ?? "") ?? 5
    nonisolated(unsafe) static var wordSeconds = Double(ProcessInfo.processInfo.environment["MUX_VOICE_WORD_SECONDS"] ?? "") ?? 0.3
    /// The progress lines the brain speaks during a turn, in order.
    static let progressLines = ["It's reading the retry code.", "It's running the retry tests now.", "Still on the tests."]
    static let reply = "I found the cause: the retry counter was read before the lock. I fixed it, and the retry tests pass."

    /// Every voice frame the app sent the server, and every message it sent ElevenLabs but audio.
    private(set) var frames: [JSON] = []
    private(set) var lineMessages: [String] = []
    /// What the voice said, whole, in order.
    private(set) var spoken: [String] = []
    private(set) var audioChunks = 0
    private(set) var pongs = 0
    private(set) var session: String?
    private(set) var topic: String?
    private(set) var phase: String?
    weak var socket: MockSocket?
    private(set) var line: MockElevenLabsLine?
    weak var audio: MockCallAudio?
    private var sessions = 0
    /// ElevenLabs' turn counter: every user turn, the owner's or a nudge's, takes the next.
    private var eventId = 0
    /// The turn a barge-in opened: its interruption named it, and the owner's words take it.
    private var bargeTurn: Int?
    /// The response being spoken: its event, words, when it began, and how long it plays.
    private var speaking: (event: Int, words: [String], start: Date, seconds: Double, task: Task<Void, Never>)?
    /// The owner is speaking and has not finished.
    private(set) var holding = false
    private var holdTask: Task<Void, Never>?
    /// Nudges issued and what each will speak, and those the app said it sent.
    private var issued: [String: String] = [:]
    private(set) var nudged: [String] = []
    private var turn: Task<Void, Never>?
    /// The chat the brain works on: the Master's for no topic.
    private var chat: String { topic ?? "t-master" }

    /// A fresh call world, for tests.
    func reset() {
        end(nil)
        frames = []
        lineMessages = []
        spoken = []
        audioChunks = 0
        pongs = 0
        eventId = 0
        issued = [:]
        nudged = []
        phase = nil
    }

    // MARK: The server

    func handle(_ frame: JSON, _ socket: MockSocket) -> Bool {
        guard let type = frame["type"].string, type.hasPrefix("voice_") else { return false }
        frames.append(frame)
        self.socket = socket
        let request = frame["request"]
        switch type {
        case "voice_start":
            guard Self.on else {
                socket.push(["type": "voice_started", "request": request, "ok": false, "message": "Voice conversation isn't set up."])
                break
            }
            guard frame["transports"].array?.contains(.string(ElevenLabsModule.kind)) == true else {
                socket.push(["type": "voice_started", "request": request, "ok": false, "message": "No transport in common."])
                break
            }
            if session != nil { end("replaced") }
            sessions += 1
            session = "vs-\(sessions)"
            topic = frame["topic"].string
            // The first event may come before the reply, and may already be live.
            if Self.firstLive { setPhase("live") }
            socket.push([
                "type": "voice_started", "request": request, "ok": true, "session": .string(session ?? ""),
                "transport": [
                    "kind": .string(ElevenLabsModule.kind),
                    "url": "wss://mock.invalid/v1/convai/conversation?agent_id=seng_mock&conversation_signature=mock",
                ],
                "expires_ms": 120_000,
            ])
            if !Self.firstLive { setPhase("connecting") }
        case "voice_focus" where frame["session"].string == session:
            topic = frame["topic"].string
            setPhase("live")
        case "voice_provider" where frame["session"].string == session:
            if frame["event"]["kind"] == "nudged", let nonce = frame["event"]["nonce"].string { nudged.append(nonce) }
        case "voice_stop" where frame["session"].string == session:
            end("stopped")
        default:
            break
        }
        return true
    }

    private func setPhase(_ phase: String, reason: String? = nil) {
        guard let session, let socket else { return }
        self.phase = phase
        var frame: [String: JSON] = ["type": "voice", "session": .string(session), "phase": .string(phase)]
        if let topic { frame["topic"] = .string(topic) }
        if let agent = socket.topicJSON(chat)?["state"].string { frame["agent"] = .string(agent) }
        if let reason { frame["reason"] = .string(reason) }
        socket.push(.object(frame))
    }

    /// The call ends on the server: the app hears why, and the line closes.
    func end(_ reason: String?) {
        if let reason { setPhase("ended", reason: reason) }
        speaking?.task.cancel()
        speaking = nil
        turn?.cancel()
        turn = nil
        holdTask?.cancel()
        holding = false
        session = nil
        line?.remoteClose()
        line = nil
    }

    /// The brain speaks first: the provider's nudge; `text` is spoken when its turn comes.
    func nudge(_ text: String) {
        guard let session, let socket else { return }
        let nonce = (0..<32).map { _ in String("0123456789abcdef".randomElement()!) }.joined()
        issued[nonce] = text
        socket.push([
            "type": "voice_provider", "session": .string(session), "event": ["kind": "nudge", "nonce": .string(nonce)],
        ])
    }

    // MARK: ElevenLabs

    func connected(_ line: MockElevenLabsLine) {
        self.line = line
    }

    func received(_ text: String, from line: MockElevenLabsLine) {
        guard line === self.line, let json = try? JSON.parse(text) else { return }
        if json["user_audio_chunk"].string != nil {
            audioChunks += 1
            return
        }
        lineMessages.append(text)
        switch json["type"].string {
        case "conversation_initiation_client_data":
            line.emit([
                "type": "conversation_initiation_metadata",
                "conversation_initiation_metadata_event": [
                    "conversation_id": .string("conv_mock_\(sessions)"), "agent_output_audio_format": "pcm_16000",
                    "user_input_audio_format": "pcm_16000",
                ],
            ])
            setPhase("live")
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: 200_000_000)
                line.emit(["type": "ping", "ping_event": ["event_id": 1, "ping_ms": 40]])
            }
        case "pong": pongs += 1
        case "user_message": userMessage(json["text"].string ?? "")
        default: break
        }
    }

    /// The owner begins speaking and goes on: over the voice, it stops (barge-in).
    func hold() {
        guard let line, session != nil else { return }
        holding = true
        cut()
        holdTask?.cancel()
        holdTask = Task { @MainActor [weak self] in
            while !Task.isCancelled, self?.holding == true {
                line.emit(["type": "vad_score", "vad_score_event": ["vad_score": .number(0.95)]])
                try? await Task.sleep(nanoseconds: 150_000_000)
            }
        }
    }

    /// The owner says `text`, a whole turn.
    func say(_ text: String) {
        guard let line, session != nil else { return }
        hold()
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 300_000_000)
            self.holding = false
            self.holdTask?.cancel()
            line.emit(["type": "vad_score", "vad_score_event": ["vad_score": .number(0.05)]])
            if self.bargeTurn == nil { self.eventId += 1 }
            self.bargeTurn = nil
            line.emit(["type": "user_transcript", "user_transcription_event": ["user_transcript": .string(text)]])
            self.talk(text, event: self.eventId)
        }
    }

    /// The voice stops where it got to, as ElevenLabs does when the owner speaks over it.
    private func cut() {
        guard let speaking, let line else { return }
        speaking.task.cancel()
        self.speaking = nil
        // The interruption names the owner's new turn; the cut response is older.
        eventId += 1
        bargeTurn = eventId
        line.emit(["type": "interruption", "interruption_event": ["event_id": .number(Double(eventId))]])
        // A piece of the cut response still on its way, which the app must not play.
        line.emit([
            "type": "audio",
            "audio_event": [
                "audio_base_64": .string(MockCallAudio.tone(seconds: 0.5).base64EncodedString()),
                "event_id": .number(Double(speaking.event)),
            ],
        ])
        let part = min(1, Date().timeIntervalSince(speaking.start) / speaking.seconds)
        let heard = speaking.words.prefix(max(1, Int(Double(speaking.words.count) * part))).joined(separator: " ")
        line.emit([
            "type": "agent_response_correction",
            "agent_response_correction_event": [
                "original_agent_response": .string(speaking.words.joined(separator: " ")),
                "corrected_agent_response": .string(heard.trimmingCharacters(in: .punctuationCharacters) + "…"),
            ],
        ])
    }

    /// A nudge's turn: ElevenLabs reports it back as the owner's words, which the app
    /// hides, and the brain speaks what it held.
    private func userMessage(_ text: String) {
        guard let line else { return }
        eventId += 1
        bargeTurn = nil
        let event = eventId
        line.emit(["type": "user_transcript", "user_transcription_event": ["user_transcript": .string(text)]])
        let nonce = text.replacingOccurrences(of: "⟦vt ", with: "").replacingOccurrences(of: "⟧", with: "")
        guard let words = issued.removeValue(forKey: nonce) else { return }
        speak(words, event: event)
    }

    /// ElevenLabs speaks `text` for `event`: its words, then the audio, faster than it plays.
    private func speak(_ text: String, event: Int) {
        guard let line, event == eventId else { return }
        speaking?.task.cancel()
        spoken.append(text)
        line.emit(["type": "agent_response", "agent_response_event": ["agent_response": .string(text)]])
        let words = text.split(separator: " ").map(String.init)
        let seconds = max(0.5, Double(words.count) * Self.wordSeconds)
        let piece = MockCallAudio.tone(seconds: 0.5).base64EncodedString()
        for _ in 0..<Int((seconds / 0.5).rounded(.up)) {
            line.emit(["type": "audio", "audio_event": ["audio_base_64": .string(piece), "event_id": .number(Double(event))]])
        }
        // The turn is answered.
        if phase == "thinking" { setPhase("live") }
        let task = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(seconds * 1e9))
            guard !Task.isCancelled, let self, self.speaking?.event == event else { return }
            self.speaking = nil
        }
        speaking = (event, words, Date(), seconds, task)
    }

    // MARK: The brain

    private func talk(_ text: String, event: Int) {
        guard let socket else { return }
        setPhase("thinking")
        let words = text.lowercased()
        let running = MockSocket.running.contains(chat)
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 400_000_000)
            guard self.session != nil else { return }
            if words.contains("stop") || words.contains("wait") {
                self.turn?.cancel()
                self.finishTurn(socket, reply: nil)
                self.speak("Okay, I stopped it.", event: event)
            } else if words.contains("doing") {
                self.speak(running ? Self.progressLines[0] : "It's waiting for you.", event: event)
            } else {
                // `send`: the instruction reaches the agent as Voice's.
                socket.emitMessage(
                    topic: self.chat, from: "owner", text: text,
                    extra: ["origin": ["kind": "plugin", "name": "Voice"]])
                self.speak("Got it. I've passed that on, and I'll tell you how it goes.", event: event)
                self.run(socket)
            }
        }
    }

    /// The agent's turn: running, a progress line offered every `progressSeconds`,
    /// then its reply, read by nudge.
    private func run(_ socket: MockSocket) {
        turn?.cancel()
        MockSocket.running.insert(chat)
        if let topic = socket.topicJSON(chat) { socket.event(["type": "topic", "topic": topic]) }
        turn = Task { @MainActor [weak self] in
            let started = Date()
            var line = 0
            while Date().timeIntervalSince(started) < Self.turnSeconds {
                try? await Task.sleep(nanoseconds: UInt64(Self.progressSeconds * 1e9))
                guard !Task.isCancelled, let self else { return }
                if Date().timeIntervalSince(started) >= Self.turnSeconds { break }
                self.nudge(Self.progressLines[min(line, Self.progressLines.count - 1)])
                line += 1
            }
            guard !Task.isCancelled, let self else { return }
            self.finishTurn(socket, reply: Self.reply)
            self.nudge("It's done. \(Self.reply)")
        }
    }

    private func finishTurn(_ socket: MockSocket, reply: String?) {
        MockSocket.running.remove(chat)
        if let reply { socket.emitMessage(topic: chat, from: "agent", text: reply, extra: ["format": "markdown"]) }
        if let topic = socket.topicJSON(chat) { socket.event(["type": "topic", "topic": topic]) }
    }
}

extension MockSocket {
    /// The voice call's frames; true when it was one.
    func handleVoiceCall(_ frame: JSON) -> Bool {
        MainActor.assumeIsolated { MockVoiceCall.shared.handle(frame, self) }
    }
}

/// ElevenLabs' agent WebSocket under the mock: what it sends goes through the real parser.
@MainActor
final class MockElevenLabsLine: ElevenLabsLine {
    var onEvent: ((ElevenLabsEvent) -> Void)?
    var onClose: (() -> Void)?
    private(set) var url: URL?
    private(set) var closed = false

    func open(_ url: URL) {
        self.url = url
        MockVoiceCall.shared.connected(self)
    }

    func send(_ text: String) {
        guard !closed else { return }
        MockVoiceCall.shared.received(text, from: self)
    }

    func close() { closed = true }

    func emit(_ json: JSON) {
        guard !closed, let event = ElevenLabsEvent.parse(json.serialized()) else { return }
        onEvent?(event)
    }

    /// ElevenLabs closed the line.
    func remoteClose() {
        guard !closed else { return }
        closed = true
        onClose?()
    }
}

/// The phone's sound under the mock: the voice "plays" for as long as its PCM lasts, a
/// flush ends it at once, and the microphone sends a chunk every 100 ms, loud while the
/// owner holds.
@MainActor
final class MockCallAudio: VoiceCallAudioIO {
    var onChunk: ((Data) -> Void)?
    var muted = false
    private(set) var started = false
    private(set) var flushes = 0
    private(set) var played = 0
    private var until = Date.distantPast
    private var output = 16_000.0
    private var timer: Timer?

    var level: Float { MockVoiceCall.shared.holding && !muted ? 0.8 : 0.05 }
    var outputLevel: Float { playing ? 0.5 : 0 }
    var playing: Bool { Date() < until }

    func start(input: Double, output: Double) async -> Bool {
        started = true
        self.output = output
        MockVoiceCall.shared.audio = self
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.onChunk?(MockCallAudio.tone(seconds: 0.1, amplitude: 0)) }
        }
        return true
    }

    func play(_ pcm: Data) {
        played += 1
        until = max(until, Date()).addingTimeInterval(Double(pcm.count / 2) / output)
    }

    func flush() {
        flushes += 1
        until = .distantPast
    }

    func close() {
        timer?.invalidate()
        timer = nil
        until = .distantPast
    }

    /// 16-bit PCM at 16 kHz: a soft 220 Hz tone.
    static func tone(seconds: Double, amplitude: Double = 0.05) -> Data {
        let count = Int(16_000 * seconds)
        var data = Data(capacity: count * 2)
        for index in 0..<count {
            let value = Int16(amplitude * 32_767 * sin(2 * .pi * 220 * Double(index) / 16_000))
            withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) }
        }
        return data
    }
}

#endif
