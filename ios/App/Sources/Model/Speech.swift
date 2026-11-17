import AVFoundation
import CryptoKit
import VendettaKit
import NaturalLanguage
import Observation

/// Reads responses aloud: with the server's voice service when it has one,
/// otherwise with the phone's own voice. While it speaks, other audio such as
/// music or a podcast pauses, and resumes when it stops.
@MainActor
@Observable
final class Speaker: NSObject, AVSpeechSynthesizerDelegate, AVAudioPlayerDelegate {
    static let rates: [Float] = [1, 1.25, 1.5, 2]

    /// The message being read, in its chat.
    private(set) var current: (id: String, topic: String?, text: String)?
    /// Waiting for the voice service's audio.
    private(set) var loading = false
    private(set) var paused = false
    /// How much of the message has been read, 0 to 1.
    private(set) var progress: Double = 0
    /// Elapsed and total seconds of server audio; nil for the phone's voice.
    private(set) var elapsed: TimeInterval = 0
    private(set) var duration: TimeInterval?
    var rate: Float = 1 {
        didSet {
            UserDefaults.standard.set(rate, forKey: "speechRate")
            players.forEach { $0.rate = rate }
        }
    }
    /// Voice mode keeps the audio session between turns, so other audio does
    /// not resume in the gaps.
    var holdsSession = false
    @ObservationIgnored var onFinish: (() -> Void)?
    /// Asks the server to read text aloud, handing over each piece's audio as
    /// it arrives with the whole reading's estimated length; true once every
    /// piece arrived. Nil without a voice service.
    @ObservationIgnored var narrate: ((String, @escaping @MainActor (Data, TimeInterval?) -> Void) async -> Bool)?
    @ObservationIgnored private let synthesizer = AVSpeechSynthesizer()
    /// The server's reading, one player per piece in order, as they arrive.
    @ObservationIgnored private var players: [AVAudioPlayer] = []
    @ObservationIgnored private var pieces: [Data] = []
    /// The piece playing; past the last while the next has yet to arrive.
    @ObservationIgnored private var index = 0
    /// No more pieces will arrive.
    @ObservationIgnored private var complete = false
    /// The whole reading's length as the server last estimated it; the player
    /// shows it until every piece arrived.
    @ObservationIgnored private var estimate: TimeInterval?
    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored private var spoken = ""
    @ObservationIgnored private var generation = 0

    override init() {
        super.init()
        synthesizer.delegate = self
        if let saved = (UserDefaults.standard.object(forKey: "speechRate") as? NSNumber)?.floatValue,
            Self.rates.contains(saved)
        {
            rate = saved
        }
    }

    var speaking: Bool { current != nil }
    /// Server audio can be scrubbed; the phone's voice cannot.
    var seekable: Bool { !players.isEmpty }

    func isSpeaking(_ id: String) -> Bool { current?.id == id }

    /// Reads a message's response, without code, tables, or markup: `text`,
    /// what the chat state says it reads aloud.
    @discardableResult
    func speak(_ message: Message, text: String) -> Bool {
        guard !text.isEmpty else { return false }
        // The server reads the reply whole, or only its prose; the phone's voice reads the prose.
        let whole = message.responses.map { $0.joined(separator: "\n\n") } ?? message.text
        speak(id: message.id, topic: message.topic, text: text, server: whole)
        return true
    }

    func speak(id: String, topic: String?, text: String, server: String? = nil) {
        let server = server ?? text
        stop(notify: false)
        generation += 1
        let attempt = generation
        current = (id, topic, text)
        // One sound at a time: reading aloud pauses a video or a voice note, and the reverse.
        SoundFocus.claim(self) { [weak self] in self?.stop() }
        activate()
        guard let narrate else {
            speakOnDevice(text)
            return
        }
        loading = true
        if let cached = Self.cached(server) {
            complete = true
            cached.forEach { received($0) }
            if players.isEmpty { fallBack(text) }
            return
        }
        Task {
            let whole = await narrate(server) { [weak self] piece, length in
                guard let self, attempt == self.generation else { return }
                self.received(piece, length: length)
            }
            guard attempt == generation, current?.id == id else { return }
            complete = true
            tick()
            if whole {
                Self.store(pieces, for: server)
            }
            if players.isEmpty {
                fallBack(text)
            } else if index == players.count {
                // Playback waited for a piece that will not come.
                ended()
            }
        }
    }

    /// The voice service failed: the phone's voice still reads it.
    private func fallBack(_ text: String) {
        loading = false
        speakOnDevice(text)
    }

    /// A piece of the server's reading: plays at once when it is the first, or
    /// when playback was waiting for it.
    private func received(_ piece: Data, length: TimeInterval? = nil) {
        if let length { estimate = length }
        guard let player = try? AVAudioPlayer(data: piece, fileTypeHint: AVFileType.mp3.rawValue) else { return }
        player.delegate = self
        player.enableRate = true
        player.rate = rate
        player.prepareToPlay()
        pieces.append(piece)
        players.append(player)
        if players.count == 1 {
            loading = false
            paused = false
            timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.tick() }
            }
        }
        if index == players.count - 1, !paused {
            player.play()
        }
        tick()
    }

    private func activate() {
        AudioUse.hold(self, true)
        let audio = AVAudioSession.sharedInstance()
        if !holdsSession {
            // Not mixed with others: music and podcasts pause while the agent speaks.
            try? audio.setCategory(.playback, mode: .spokenAudio)
        }
        try? audio.setActive(true)
    }

    /// Where each piece starts in the whole reading.
    private var starts: [TimeInterval] {
        players.reduce(into: [0]) { $0.append($0.last! + $1.duration) }
    }

    private func tick() {
        guard !players.isEmpty else { return }
        let starts = starts
        let loaded = starts.last ?? 0
        // Until every piece arrived, the estimate stands for the whole reading.
        let total = complete ? loaded : max(loaded, estimate ?? loaded)
        duration = total
        elapsed = index < players.count ? starts[index] + players[index].currentTime : loaded
        progress = total > 0 ? elapsed / total : 0
    }

    private func speakOnDevice(_ text: String) {
        let utterance = AVSpeechUtterance(string: text)
        utterance.voice = Self.voice(for: text)
        utterance.rate = min(AVSpeechUtteranceMaximumSpeechRate, AVSpeechUtteranceDefaultSpeechRate * rate)
        spoken = text
        paused = false
        progress = 0
        duration = nil
        synthesizer.speak(utterance)
    }

    func togglePause() {
        if paused, current != nil { SoundFocus.claim(self) { [weak self] in self?.stop() } }
        if !players.isEmpty {
            if index < players.count {
                if paused { players[index].play() } else { players[index].pause() }
            }
        } else if paused {
            synthesizer.continueSpeaking()
        } else {
            synthesizer.pauseSpeaking(at: .word)
        }
        paused.toggle()
    }

    /// From the start again.
    func replay() {
        if !players.isEmpty {
            if paused { paused = false }
            seek(seconds: 0)
        } else if let current {
            speak(id: current.id, topic: current.topic, text: current.text)
        }
    }

    func skip(_ seconds: TimeInterval) {
        guard !players.isEmpty else { return }
        seek(seconds: elapsed + seconds)
    }

    func seek(to fraction: Double) {
        guard let duration else { return }
        seek(seconds: duration * min(max(fraction, 0), 1))
    }

    /// Moves to a time in the whole reading, across pieces; no further than
    /// the audio arrived so far.
    private func seek(seconds: TimeInterval) {
        guard !players.isEmpty else { return }
        let starts = starts
        let target = min(max(seconds, 0), starts.last ?? 0)
        let piece = min(starts.lastIndex { $0 <= target } ?? 0, players.count - 1)
        if piece != index, index < players.count {
            players[index].pause()
        }
        index = piece
        players[piece].currentTime = target - starts[piece]
        if !paused { players[piece].play() }
        tick()
    }

    func cycleRate() {
        let index = Self.rates.firstIndex(of: rate) ?? 0
        rate = Self.rates[(index + 1) % Self.rates.count]
        // The phone's voice applies a new rate from the current word.
        if players.isEmpty, !loading, let current, !paused {
            let offset = spoken.index(spoken.startIndex, offsetBy: Int(Double(spoken.count) * progress))
            let start = progress
            synthesizer.stopSpeaking(at: .immediate)
            speakOnDevice(String(spoken[offset...]))
            self.current = current
            spoken = current.text
            progress = start
        }
    }

    func stop(notify: Bool = false) {
        let wasSpeaking = current != nil
        generation += 1
        current = nil
        loading = false
        paused = false
        progress = 0
        elapsed = 0
        duration = nil
        timer?.invalidate()
        timer = nil
        players.forEach { $0.stop() }
        players = []
        pieces = []
        index = 0
        complete = false
        estimate = nil
        if synthesizer.isSpeaking { synthesizer.stopSpeaking(at: .immediate) }
        SoundFocus.release(self)
        if wasSpeaking { finished(notify: notify) }
    }

    /// The whole reading was heard.
    private func ended() {
        timer?.invalidate()
        timer = nil
        players = []
        pieces = []
        index = 0
        current = nil
        progress = 0
        finished(notify: true)
    }

    private func finished(notify: Bool) {
        AudioUse.hold(self, false)
        if !holdsSession {
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        }
        if notify { onFinish?() }
    }

    // MARK: Narration cache

    /// Narrated audio on this device by text, one file per piece, so a replay
    /// never asks again.
    static func directory(for text: String) -> URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("narration", isDirectory: true)
            .appendingPathComponent(SHA256Hex.of(text), isDirectory: true)
    }

    static func cached(_ text: String) -> [Data]? {
        let directory = directory(for: text)
        guard let count = try? FileManager.default.contentsOfDirectory(atPath: directory.path).count, count > 0
        else { return nil }
        let pieces = (0..<count).compactMap { try? Data(contentsOf: directory.appendingPathComponent("\($0).mp3")) }
        return pieces.count == count ? pieces : nil
    }

    /// Written aside and moved in whole, so a cached reading is never partial.
    static func store(_ pieces: [Data], for text: String) {
        let directory = directory(for: text)
        let staging = directory.deletingLastPathComponent().appendingPathComponent(UUID().uuidString, isDirectory: true)
        do {
            try FileManager.default.createDirectory(at: staging, withIntermediateDirectories: true)
            for (index, piece) in pieces.enumerated() {
                try piece.write(to: staging.appendingPathComponent("\(index).mp3"))
            }
            try? FileManager.default.removeItem(at: directory)
            try FileManager.default.moveItem(at: staging, to: directory)
        } catch {
            try? FileManager.default.removeItem(at: staging)
        }
    }

    /// The best installed voice for the text's language; enhanced and premium
    /// voices downloaded in Settings win.
    static func voice(for text: String) -> AVSpeechSynthesisVoice? {
        let language = NLLanguageRecognizer.dominantLanguage(for: text)?.rawValue ?? "en"
        let voices = AVSpeechSynthesisVoice.speechVoices().filter { $0.language.hasPrefix(language) }
        let preferred = voices.filter { $0.language == Locale.current.identifier.replacingOccurrences(of: "_", with: "-") }
        return (preferred.isEmpty ? voices : preferred).max { $0.quality.rawValue < $1.quality.rawValue }
            ?? AVSpeechSynthesisVoice(language: language)
    }

    /// A piece ended: the next plays, or the reading waits for it, or ends.
    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        Task { @MainActor in
            guard self.index < self.players.count, self.players[self.index] === player else { return }
            self.index += 1
            if self.index < self.players.count {
                self.players[self.index].play()
                self.tick()
            } else if self.complete {
                self.ended()
            }
        }
    }

    nonisolated func speechSynthesizer(
        _ synthesizer: AVSpeechSynthesizer, willSpeakRangeOfSpeechString range: NSRange, utterance: AVSpeechUtterance
    ) {
        let length = utterance.speechString.utf16.count
        Task { @MainActor in
            guard let current = self.current, length > 0 else { return }
            // A rate change restarts mid-text; count from where it began.
            let total = current.text.utf16.count
            let done = total - length + range.location + range.length
            self.progress = min(1, Double(done) / Double(max(total, 1)))
        }
    }

    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
        Task { @MainActor in
            guard self.current != nil, self.players.isEmpty, !synthesizer.isSpeaking else { return }
            self.current = nil
            self.progress = 0
            self.finished(notify: true)
        }
    }
}

/// Hex SHA-256 for cache names.
enum SHA256Hex {
    static func of(_ text: String) -> String { of(Data(text.utf8)) }

    static func of(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }
}

/// Hands-free conversation with one agent: listen, send what was said as a
/// voice note, then read the agent's reply aloud and listen again.
@MainActor
@Observable
final class VoiceMode {
    enum Phase: Equatable {
        case listening, sending, waiting, speaking, paused
        /// The agent asks a question or needs approval, which takes the screen.
        case needsScreen
    }

    let topic: String?
    private(set) var phase: Phase = .listening
    /// Whether speech has begun in the current recording.
    private(set) var heard = false
    let recorder = VoiceRecorder()
    @ObservationIgnored private weak var model: AppModel?
    @ObservationIgnored private let speaker: Speaker
    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored private var loudSince: Date?
    @ObservationIgnored private var quietSince: Date?
    @ObservationIgnored private var listeningSince = Date()
    @ObservationIgnored private var heardSince = Date()
    /// The room's background level; nil until the first readings.
    @ObservationIgnored private var floor: Float?
    /// The agent started on the last voice note, so its going quiet means done.
    @ObservationIgnored private var sawRunning = false

    /// Speech and pauses are judged against the room's own level, learned while
    /// nobody speaks: phones apply gain control, so fixed levels miss both.
    /// Levels are 0 at -50 dB and 1 at 0 dB, so 0.1 is 5 dB.
    static let speechMargin: Float = 0.2
    static let silenceMargin: Float = 0.1
    /// A turn this long sends even without a pause.
    static let longestTurn: TimeInterval = 90
    static let endSilence: TimeInterval = 1.4
    static let idleRestart: TimeInterval = 60

    init(topic: String?, model: AppModel, speaker: Speaker) {
        self.topic = topic
        self.model = model
        self.speaker = speaker
    }

    func start() {
        AudioUse.hold(self, true)
        speaker.holdsSession = true
        speaker.onFinish = { [weak self] in self?.spoke() }
        listen()
    }

    func end() {
        timer?.invalidate()
        timer = nil
        _ = recorder.finish(cancel: true)
        speaker.onFinish = nil
        speaker.holdsSession = false
        speaker.stop()
        VoiceRecorder.deactivateSession()
        AudioUse.hold(self, false)
    }

    private func listen() {
        phase = .listening
        heard = false
        loudSince = nil
        quietSince = nil
        floor = nil
        listeningSince = Date()
        recorder.keepsSession = true
        if let model { recorder.limit = TimeInterval(model.voiceLimit) }
        Task {
            guard await recorder.start() else {
                phase = .paused
                model?.toast = .init(text: "Allow the microphone in Settings to talk to agents.", isError: true)
                return
            }
            timer?.invalidate()
            timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.watch() }
            }
        }
    }

    /// Speech starts when the level stays up; it ends after a quiet stretch.
    private func watch() {
        guard phase == .listening, recorder.phase == .recording else { return }
        let now = Date()
        let level = recorder.level
        guard let floor else {
            self.floor = level
            return
        }
        if !heard {
            if level > max(floor + Self.speechMargin, 0.3) {
                loudSince = loudSince ?? now
                if now.timeIntervalSince(loudSince!) > 0.25 {
                    heard = true
                    heardSince = now
                    Haptics.select()
                }
            } else {
                loudSince = nil
                // Follow the room slowly; brief noises barely move it.
                self.floor = level < floor ? floor * 0.7 + level * 0.3 : floor * 0.97 + level * 0.03
                // A long silence restarts the recording so it never grows large.
                if now.timeIntervalSince(listeningSince) > Self.idleRestart {
                    _ = recorder.finish(cancel: true)
                    listen()
                }
            }
            return
        }
        if level < floor + Self.silenceMargin {
            quietSince = quietSince ?? now
            if now.timeIntervalSince(quietSince!) > Self.endSilence { send() }
        } else {
            quietSince = nil
        }
        if now.timeIntervalSince(heardSince) > Self.longestTurn { send() }
    }

    /// Sends what was said so far without waiting for a pause.
    func sendNow() {
        guard phase == .listening, recorder.elapsed >= VoiceRecorder.minDuration else { return }
        send()
    }

    private func send() {
        timer?.invalidate()
        guard let note = recorder.finish(), let model else {
            listen()
            return
        }
        phase = .sending
        Haptics.send()
        sawRunning = false
        model.send(text: "", topic: topic, attachments: [note])
        phase = .waiting
    }

    /// Called for every new message; reads the agent's replies to this chat.
    func received(_ message: Message) {
        // Only replies that arrive while waiting or speaking, never history.
        guard message.topic == topic, message.from == .agent, !message.isHistory else { return }
        switch message.format {
        case .question:
            speaker.speak(id: message.id, topic: topic, text: "The agent has a question for you on screen.")
            phase = .needsScreen
        case .markdown, .plain, .styled:
            let text = model?.state.spokenText(message) ?? ""
            guard phase == .waiting || phase == .speaking, speaker.speak(message, text: text) else { return }
            phase = .speaking
        case .progress, .progressCard, .progressUpdate:
            break
        }
    }

    /// After a reply, listen again unless the agent is still working.
    private func spoke() {
        guard phase == .speaking else { return }
        let state = topic.flatMap { model?.state.topics[$0]?.state }
        if state == .running {
            phase = .waiting
        } else {
            listen()
        }
    }

    /// The agent stopped working; listen again if nothing is being read.
    func agentState(_ state: AgentState) {
        if state == .running { sawRunning = true }
        if state == .approval && phase != .needsScreen {
            phase = .needsScreen
            speaker.speak(id: "voice-approval", topic: topic, text: "The agent needs your approval in its terminal.")
        } else if phase == .waiting && sawRunning && state != .running {
            listen()
        }
    }
}
