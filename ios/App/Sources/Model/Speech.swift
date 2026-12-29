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
    /// The phone played nothing: whether something else, as a call, has the sound, and the reading comes again.
    /// Where nothing has, the phone's voice reads it. Without this the reading waits, paused.
    @ObservationIgnored var onRefused: (() -> Bool)?
    /// Asks the server to read text aloud, handing over each piece's audio as
    /// it arrives with the whole reading's estimated length; true once every
    /// piece arrived. Nil without a voice service.
    @ObservationIgnored var narrate: ((String, @escaping @MainActor (Data, TimeInterval?) -> Void) async -> Bool)?
    /// Why the server's voice service is off right now (its computer is away): stops without falling back to the phone's voice.
    @ObservationIgnored var away: (() -> String?)?
    /// Tells the owner when a reading was refused because its computer is away.
    @ObservationIgnored var onAway: ((String) -> Void)?
    /// The phone's voice; tests put a silent one here.
    @ObservationIgnored var synthesizer = AVSpeechSynthesizer() {
        didSet { synthesizer.delegate = self }
    }
    /// What the phone's voice reads now: one it was stopped for may still report its end.
    @ObservationIgnored private var utterance: AVSpeechUtterance?
    /// The server's reading, one player per piece in order, as they arrive.
    @ObservationIgnored private var players: [AVAudioPlayer] = []
    @ObservationIgnored private var pieces: [Data] = []
    /// Where the reading is across its pieces, as the kit follows it.
    @ObservationIgnored private var timeline = ReadTimeline()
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

    /// The player of the piece playing; nil while the next has yet to arrive.
    private var playing: AVAudioPlayer? { timeline.piece().map { players[Int($0)] } }

    /// Reads a message's response, without code, tables, or markup: `text`,
    /// what the chat state says it reads aloud; `server`, what the server's
    /// voice reads of it (`ChatState.narrationText`).
    @discardableResult
    func speak(_ message: Message, text: String, server: String) -> Bool {
        if let reason = away?() {
            stop(notify: false)
            onAway?(reason)
            return true
        }
        guard !text.isEmpty else { return false }
        speak(id: message.id, topic: message.topic, text: text, server: server.isEmpty ? text : server)
        return true
    }

    func speak(id: String, topic: String?, text: String, server: String? = nil) {
        if let reason = away?() {
            stop(notify: false)
            onAway?(reason)
            return
        }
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
            cached.forEach { received($0) }
            step(timeline.done(), text: text)
            return
        }
        Task {
            let whole = await narrate(server) { [weak self] piece, length in
                guard let self, attempt == self.generation else { return }
                self.received(piece, length: length)
            }
            guard attempt == generation, current?.id == id else { return }
            if whole {
                Self.store(pieces, for: server)
            }
            step(timeline.done(), text: text)
        }
    }

    /// A piece of the server's reading: plays at once when it is the first, or
    /// when playback was waiting for it.
    private func received(_ piece: Data, length: TimeInterval? = nil) {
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
        step(timeline.received(duration: player.duration, estimate: length))
    }

    /// Does what the timeline says: plays a piece, waits for the next, ends,
    /// or has the phone's voice read `text`.
    private func step(_ step: ReadStep, text: String = "") {
        switch step {
        case .play(let piece, let offset):
            for (index, player) in players.enumerated() where index != Int(piece) { player.pause() }
            let player = players[Int(piece)]
            player.currentTime = offset
            if !paused, !player.play() { refused() }
        case .wait:
            // At the end of what came, for the next piece.
            players.forEach { $0.pause() }
            if let last = players.last { last.currentTime = last.duration }
        case .finish:
            return ended()
        case .fallBack:
            // The voice service failed: if its computer is away, stop without falling back to the phone's voice.
            loading = false
            if let reason = away?() {
                onAway?(reason)
                return ended()
            }
            return speakOnDevice(text)
        case .stay:
            break
        }
        tick()
    }

    func refused() {
        guard let onRefused else {
            paused = true
            return
        }
        let attempt = generation
        Task {
            guard attempt == generation, !onRefused(), attempt == generation, let reading = current else { return }
            // What came of the server's reading, and what still comes of it, goes.
            stop(notify: false)
            generation += 1
            current = reading
            SoundFocus.claim(self) { [weak self] in self?.stop() }
            activate()
            speakOnDevice(reading.text)
        }
    }

    private func activate() {
        AudioUse.hold(self, true)
        let audio = AVAudioSession.sharedInstance()
        if !holdsSession {
            // Not mixed with others: music and podcasts pause while the agent speaks.
            try? audio.setCategory(.playback, mode: .spokenAudio)
        }
        SessionTurns.take()
        try? audio.setActive(true)
    }

    private func tick() {
        guard !players.isEmpty else { return }
        let at = timeline.position(current: playing?.currentTime ?? 0)
        duration = at.duration
        elapsed = at.elapsed
        progress = at.progress
    }

    private func speakOnDevice(_ text: String) {
        let utterance = AVSpeechUtterance(string: text)
        utterance.voice = Self.voice(for: text)
        utterance.rate = min(AVSpeechUtteranceMaximumSpeechRate, AVSpeechUtteranceDefaultSpeechRate * rate)
        spoken = text
        paused = false
        progress = 0
        duration = nil
        self.utterance = utterance
        synthesizer.speak(utterance)
    }

    func togglePause() {
        if paused, current != nil { SoundFocus.claim(self) { [weak self] in self?.stop() } }
        if !players.isEmpty {
            if let playing {
                if paused { playing.play() } else { playing.pause() }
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
            step(timeline.seek(seconds: 0))
        } else if let current {
            speak(id: current.id, topic: current.topic, text: current.text)
        }
    }

    func skip(_ seconds: TimeInterval) {
        guard !players.isEmpty else { return }
        step(timeline.skip(delta: seconds, current: playing?.currentTime ?? 0))
    }

    func seek(to fraction: Double) {
        guard !players.isEmpty else { return }
        step(timeline.seekFraction(fraction: fraction, current: playing?.currentTime ?? 0))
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
        timeline = ReadTimeline()
        utterance = nil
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
        timeline = ReadTimeline()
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
            guard let index = self.players.firstIndex(where: { $0 === player }) else { return }
            self.step(self.timeline.ended(piece: UInt32(index)))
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
        spoke(utterance, heard: true)
    }

    /// The phone stopped its voice itself: what `stop` and a new rate stop is no longer `self.utterance`.
    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) {
        spoke(utterance, heard: false)
    }

    /// The phone's voice is done with `utterance`, held until compared so that no later one takes its address.
    private nonisolated func spoke(_ utterance: AVSpeechUtterance, heard: Bool) {
        nonisolated(unsafe) let utterance = utterance
        Task { @MainActor in
            guard self.current != nil, self.utterance === utterance else { return }
            guard heard else {
                // A call can cancel it before its own notice: then the reading comes again, not heard.
                let again = self.onRefused?() == true
                if self.utterance === utterance { self.stop(notify: !again) }
                return
            }
            self.utterance = nil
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
