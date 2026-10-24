import AVFoundation
import CryptoKit
import MuxscopeKit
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
            player?.rate = rate
        }
    }
    /// Voice mode keeps the audio session between turns, so other audio does
    /// not resume in the gaps.
    var holdsSession = false
    @ObservationIgnored var onFinish: (() -> Void)?
    /// Asks the server to read text aloud; nil when it has no voice service.
    @ObservationIgnored var narrate: ((String) async -> Data?)?
    /// The server rewrites replies for listening and wants them whole.
    @ObservationIgnored var serverRewrites: () -> Bool = { false }
    @ObservationIgnored private let synthesizer = AVSpeechSynthesizer()
    @ObservationIgnored private var player: AVAudioPlayer?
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
    var seekable: Bool { player != nil }

    func isSpeaking(_ id: String) -> Bool { current?.id == id }

    /// Reads a message's response, without code, tables, or markup.
    @discardableResult
    func speak(_ message: Message) -> Bool {
        let text = Speakable.text(message.text)
        guard !text.isEmpty else { return false }
        // A rewriting server reads the reply whole, tables included; the
        // phone's voice gets the cleaned-up text.
        let whole = message.text.replacingOccurrences(of: "\u{2029}", with: "\n\n")
        speak(id: message.id, topic: message.topic, text: text, server: serverRewrites() ? whole : text)
        return true
    }

    func speak(id: String, topic: String?, text: String, server: String? = nil) {
        let server = server ?? text
        stop(notify: false)
        generation += 1
        let attempt = generation
        current = (id, topic, text)
        activate()
        guard let narrate else {
            speakOnDevice(text)
            return
        }
        loading = true
        Task {
            var audio = await Self.cached(server)
            if audio == nil, let data = await narrate(server) {
                audio = Self.store(data, for: server)
            }
            guard attempt == generation, current?.id == id else { return }
            loading = false
            if let audio, play(audio) { return }
            // The voice service failed: the phone's voice still reads it.
            speakOnDevice(text)
        }
    }

    private func activate() {
        let audio = AVAudioSession.sharedInstance()
        if !holdsSession {
            // Not mixed with others: music and podcasts pause while the agent speaks.
            try? audio.setCategory(.playback, mode: .spokenAudio)
        }
        try? audio.setActive(true)
    }

    private func play(_ url: URL) -> Bool {
        guard let player = try? AVAudioPlayer(contentsOf: url) else { return false }
        player.delegate = self
        player.enableRate = true
        player.rate = rate
        guard player.play() else { return false }
        self.player = player
        duration = player.duration
        paused = false
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
        return true
    }

    private func tick() {
        guard let player else { return }
        elapsed = player.currentTime
        progress = player.duration > 0 ? player.currentTime / player.duration : 0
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
        if let player {
            if paused { player.play() } else { player.pause() }
        } else if paused {
            synthesizer.continueSpeaking()
        } else {
            synthesizer.pauseSpeaking(at: .word)
        }
        paused.toggle()
    }

    /// From the start again.
    func replay() {
        if let player {
            player.currentTime = 0
            if paused { togglePause() }
            tick()
        } else if let current {
            speak(id: current.id, topic: current.topic, text: current.text)
        }
    }

    func skip(_ seconds: TimeInterval) {
        guard let player else { return }
        player.currentTime = min(max(0, player.currentTime + seconds), player.duration)
        tick()
    }

    func seek(to fraction: Double) {
        guard let player else { return }
        player.currentTime = player.duration * min(max(fraction, 0), 1)
        tick()
    }

    func cycleRate() {
        let index = Self.rates.firstIndex(of: rate) ?? 0
        rate = Self.rates[(index + 1) % Self.rates.count]
        // The phone's voice applies a new rate from the current word.
        if player == nil, let current, !paused {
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
        player?.stop()
        player = nil
        if synthesizer.isSpeaking { synthesizer.stopSpeaking(at: .immediate) }
        if wasSpeaking { finished(notify: notify) }
    }

    private func finished(notify: Bool) {
        if !holdsSession {
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        }
        if notify { onFinish?() }
    }

    // MARK: Narration cache

    /// Narrated audio on this device by text, so a replay never asks again.
    static func file(for text: String) -> URL {
        let directory = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("narration", isDirectory: true)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let name = SHA256Hex.of(text)
        return directory.appendingPathComponent("\(name).mp3")
    }

    static func cached(_ text: String) async -> URL? {
        let url = file(for: text)
        return FileManager.default.fileExists(atPath: url.path) ? url : nil
    }

    static func store(_ audio: Data, for text: String) -> URL? {
        let url = file(for: text)
        return (try? audio.write(to: url, options: .atomic)) == nil ? nil : url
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

    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        Task { @MainActor in
            guard self.player === player else { return }
            self.timer?.invalidate()
            self.timer = nil
            self.player = nil
            self.current = nil
            self.progress = 0
            self.finished(notify: true)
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
            guard self.current != nil, self.player == nil, !synthesizer.isSpeaking else { return }
            self.current = nil
            self.progress = 0
            self.finished(notify: true)
        }
    }
}

/// Hex SHA-256 for cache names.
enum SHA256Hex {
    static func of(_ text: String) -> String {
        SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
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
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    private func listen() {
        phase = .listening
        heard = false
        loudSince = nil
        quietSince = nil
        floor = nil
        listeningSince = Date()
        recorder.keepsSession = true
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
            guard phase == .waiting || phase == .speaking, speaker.speak(message) else { return }
            phase = .speaking
        case .progress:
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
