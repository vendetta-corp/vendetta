import AVFoundation
import AudioToolbox
import Foundation
import Observation
import Speech
import VendettaKit

/// When the owner's turn begins and ends, in seconds of the turn's audio,
/// from when the phone's speech recognizer last changed its words: noise
/// brings no words, so it never starts a turn, and a pause ends one soon
/// after the last word.
struct WordTurn {
    /// Quiet after the words last changed that ends the turn.
    static let endAfter: TimeInterval = 0.8
    /// Audio kept before the first word, which the recognizer reports late.
    static let lead: TimeInterval = 1.5
    private(set) var firstWord: TimeInterval?
    private(set) var lastWord: TimeInterval?
    /// It ended, and no words came since.
    private(set) var paused = false
    private var text = ""

    var heard: Bool { firstWord != nil }

    /// The recognizer's words so far, at `time`; true when they are the turn's first, or the first after its end.
    mutating func words(_ words: String, at time: TimeInterval) -> Bool {
        let words = words.trimmingCharacters(in: .whitespacesAndNewlines)
        guard words != text, words.contains(where: { $0.isLetter || $0.isNumber }) else { return false }
        text = words
        lastWord = time
        defer { paused = false }
        guard firstWord == nil else { return paused }
        firstWord = time
        return true
    }

    /// True once at each end: words that come later go on with the turn, and it ends again.
    mutating func ended(at time: TimeInterval) -> Bool {
        guard !paused, let lastWord, time - lastWord >= Self.endAfter else { return false }
        paused = true
        return true
    }

    /// It ended before its pause.
    mutating func pause() { paused = true }

    /// Where the note starts: a little before the first word.
    var start: TimeInterval { max(0, (firstWord ?? 0) - Self.lead) }
}

/// What the microphone's tap shares with the main actor: the tap runs on
/// the audio thread, so everything here is under one lock.
final class MicTap: @unchecked Sendable {
    let rate: Double
    private let lock = NSLock()
    private var samples: [Float] = []
    private var capturing = false
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var level: Float = 0

    init(rate: Double) { self.rate = rate }

    func take(_ buffer: AVAudioPCMBuffer) {
        guard let channel = buffer.floatChannelData?[0] else { return }
        let count = Int(buffer.frameLength)
        let frames = UnsafeBufferPointer(start: channel, count: count)
        var sum: Float = 0
        for sample in frames { sum += sample * sample }
        // The level for the orb, worked out here so reading it costs nothing.
        let level = micLevel(rms: count > 0 ? (sum / Float(count)).squareRoot() : 0)
        lock.lock()
        defer { lock.unlock() }
        self.level = level
        guard capturing else { return }
        samples.append(contentsOf: frames)
        request?.append(buffer)
    }

    /// A new turn: what came before is dropped.
    func begin(_ request: SFSpeechAudioBufferRecognitionRequest?) {
        lock.withLock {
            samples = []
            samples.reserveCapacity(Int(rate * 30))
            capturing = true
            self.request = request
        }
    }

    /// The recognizer's next request takes the audio from here on.
    func hand(to request: SFSpeechAudioBufferRecognitionRequest?) {
        lock.withLock { self.request = request }
    }

    /// The turn's audio; capture stops.
    func end() -> [Float] {
        lock.withLock {
            capturing = false
            request?.endAudio()
            request = nil
            defer { samples = [] }
            return samples
        }
    }

    var seconds: TimeInterval { lock.withLock { Double(samples.count) / rate } }
    var currentLevel: Float { lock.withLock { level } }
}

/// Voice mode's ears: the microphone runs for the whole conversation, so a
/// turn starts the moment a reading ends, and the phone's on-device speech
/// recognizer tells words from noise. A turn starts at the first word and
/// ends 0.8 s after the words stop changing; the note carries the audio from
/// just before the first word to the end, never the noise before it. Where
/// the phone cannot recognize speech on device (no permission, no on-device
/// model, the simulator), the level detector listens instead.
@MainActor
@Observable
final class SpeechListener: VoiceInput {
    private(set) var ownLevel: Float = 0
    var level: Float { fallback?.level ?? ownLevel }
    /// The recognizer's words in this turn so far.
    private(set) var heardWords = ""
    var words: String { fallback == nil ? heardWords : "" }
    var recognizes: Bool { fallback == nil && recognizer != nil && gate == nil }
    var elapsed: TimeInterval {
        if let fallback { return fallback.elapsed }
        guard let tap, let first = turn.firstWord ?? gate?.heardAt() else { return 0 }
        return max(0, tap.seconds - first)
    }
    @ObservationIgnored var onHeard: (() -> Void)?
    @ObservationIgnored var onEnded: (() -> Void)?
    @ObservationIgnored var onBargeIn: (() -> Void)?
    @ObservationIgnored var onLost: (() -> Void)?
    /// The microphone uses the phone's voice processing, which takes the
    /// phone's own playback out of what it hears, for barge-in. Set before the first start.
    @ObservationIgnored var cancelsEcho = false
    /// A turn runs while a reply is read, only to hear the owner speak over it.
    @ObservationIgnored private var monitoring = false
    @ObservationIgnored private var fallback: LevelListener?
    @ObservationIgnored private var recognizer: SFSpeechRecognizer?
    @ObservationIgnored private var engine: AVAudioEngine?
    @ObservationIgnored private var tap: MicTap?
    @ObservationIgnored private var task: SFSpeechRecognitionTask?
    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored private var turn = WordTurn()
    @ObservationIgnored private var inTurn = false
    @ObservationIgnored private var limit = TimeInterval(VoiceLimit.standard)
    /// Bumped by each turn and each recognition task, so late results drop.
    @ObservationIgnored private var attempt = 0
    /// Recognition tasks that ended without a word this turn.
    @ObservationIgnored private var restarts = 0
    /// The words of the turn's recognition tasks before this one.
    @ObservationIgnored private var wordsBefore = ""
    /// The turn reached its longest, and said so.
    @ObservationIgnored private var full = false
    /// The recognizer keeps failing: the level decides this turn.
    @ObservationIgnored private var gate: LevelGate?
    @ObservationIgnored private var changes: NSObjectProtocol?

    /// `AVAudioEngineConfigurationChange` by its name, which the simulator's SDK lacks.
    static let configurationChange = Notification.Name("AVAudioEngineConfigurationChangeNotification")
    /// Nobody spoke this long: the turn starts over, so it never grows large.
    static let idleRestart: TimeInterval = 50
    /// A turn this long sends even without a pause.
    static let longestTurn = voiceLongestTurn()

    /// What a start hears with.
    enum Ears { case words, level, none }

    /// The recognizer on the microphone `open` opens; the level where the phone recognizes no words, or the
    /// microphone does not start for it. Sound the phone does not give now (`session`), as during a call, is no reason to settle for less.
    static func ears(recognizes: Bool, session: () throws -> Void, open: () throws -> Bool) -> Ears {
        guard recognizes else { return .level }
        do { try session() } catch { return .none }
        return (try? open()) == true ? .words : .level
    }

    /// What becomes of a turn or a reading listened over as the microphone's route changes.
    enum Rerouted { case keep, startOver, listenOver, nothing }

    static func rerouted(turning: Bool, monitoring: Bool, ended: Bool) -> Rerouted {
        if monitoring { return .listenOver }
        if !turning { return .nothing }
        return ended ? .keep : .startOver
    }

    func start(limit: TimeInterval) async -> Bool {
        stopTurn()
        self.limit = limit
        // An interruption stops the engine and says nothing.
        if let engine, !engine.isRunning { closeEngine() }
        if fallback == nil, engine == nil {
            guard await AVAudioApplication.requestRecordPermission() else { return false }
            let recognizer = await Self.recognizer()
            // Another start may have opened it meanwhile.
            if fallback == nil, engine == nil {
                switch Self.ears(recognizes: recognizer != nil, session: Self.activateVoiceChat, open: open) {
                case .words:
                    self.recognizer = recognizer
                case .none:
                    return false
                case .level:
                    close()
                    let level = LevelListener()
                    level.onHeard = { [weak self] in self?.onHeard?() }
                    level.onEnded = { [weak self] in self?.onEnded?() }
                    level.onLost = { [weak self] in self?.onLost?() }
                    fallback = level
                }
            }
        }
        if let fallback {
            let started = await fallback.start(limit: limit)
            // The next start may have the recognizer again.
            if !started, self.fallback === fallback { self.fallback = nil }
            return started
        }
        stopTurn()
        beginTurn()
        return true
    }

    func finish() -> OutgoingAttachment? {
        if let fallback { return fallback.finish() }
        guard inTurn, let tap else { return nil }
        let heard = turn.heard
        let start = heard ? turn.start : 0
        stopTurn()
        let samples = tap.end()
        let from = min(samples.count, Int(start * tap.rate))
        let duration = Double(samples.count - from) / tap.rate
        guard duration >= VoiceRecorder.minDuration, let data = Self.encode(samples[from...], rate: tap.rate) else { return nil }
        return OutgoingAttachment(
            kind: .voice, mime: "audio/mp4", data: data, fileName: "voice-note.m4a", duration: max(1, Int(duration.rounded())))
    }

    func cancel() {
        if let fallback { return fallback.cancel() }
        stopTurn()
        _ = tap?.end()
    }

    /// What listening over a reading takes.
    enum Monitoring: Equatable {
        case ignore, begin
        /// The microphone went, with what listened over the reading.
        case reopen

        static func next(inTurn: Bool, monitoring: Bool, running: Bool) -> Monitoring {
            // A finished turn waits for `finish`.
            if inTurn, !monitoring { return .ignore }
            if !running { return .reopen }
            return monitoring ? .ignore : .begin
        }
    }

    /// While a reply is read, the recognizer listens for words: noise and
    /// the phone's own voice, which echo cancellation removes, bring none.
    func monitor(_ on: Bool) {
        guard fallback == nil, recognizer != nil else { return }
        if on {
            switch Monitoring.next(inTurn: inTurn, monitoring: monitoring, running: engine?.isRunning == true) {
            case .ignore: return
            case .begin: break
            case .reopen:
                stopTurn()
                closeEngine()
                guard (try? open()) == true else { return }
            }
            beginTurn()
            monitoring = true
        } else if monitoring {
            stopTurn()
            _ = tap?.end()
        }
    }

    func close() {
        fallback?.close()
        stopTurn()
        _ = tap?.end()
        closeEngine()
        tap = nil
        VoiceRecorder.deactivateSession()
    }

    /// The microphone goes; the tap keeps what it heard.
    private func closeEngine() {
        if let changes { NotificationCenter.default.removeObserver(changes) }
        changes = nil
        engine?.inputNode.removeTap(onBus: 0)
        engine?.stop()
        engine = nil
        ownLevel = 0
    }

    /// The session a conversation holds: recording and playing at once,
    /// out of the speaker unless headphones are on.
    static func activateVoiceChat() throws {
        let audio = AVAudioSession.sharedInstance()
        try audio.setCategory(
            .playAndRecord, mode: .voiceChat, options: [.defaultToSpeaker, .allowBluetooth, .allowBluetoothA2DP])
        SessionTurns.take()
        try audio.setActive(true)
    }

    static func usable(_ format: AVAudioFormat) -> Bool {
        format.sampleRate > 0 && format.channelCount > 0 && format.commonFormat == .pcmFormatFloat32
    }

    /// The phone's voice processing on the microphone, which takes its own
    /// playback out of what it hears; off again where it leaves no usable format.
    static func cancelEcho(_ input: AVAudioInputNode) {
        #if !targetEnvironment(simulator)
            try? input.setVoiceProcessingEnabled(true)
            if !usable(input.outputFormat(forBus: 0)) { try? input.setVoiceProcessingEnabled(false) }
        #endif
    }

    /// The on-device recognizer, in the phone's language, else in English:
    /// only whether words were said matters, not which. Nil without
    /// permission or an on-device model.
    private static func recognizer() async -> SFSpeechRecognizer? {
        var status = SFSpeechRecognizer.authorizationStatus()
        if status == .notDetermined {
            status = await withCheckedContinuation { done in
                SFSpeechRecognizer.requestAuthorization { done.resume(returning: $0) }
            }
        }
        guard status == .authorized else { return nil }
        for locale in [Locale.current, Locale(identifier: "en-US")] {
            if let recognizer = SFSpeechRecognizer(locale: locale), recognizer.supportsOnDeviceRecognition,
                recognizer.isAvailable
            {
                return recognizer
            }
        }
        return nil
    }

    /// Starts the microphone for the conversation; false when its sound cannot be used.
    private func open() throws -> Bool {
        try Self.activateVoiceChat()
        let engine = AVAudioEngine()
        let input = engine.inputNode
        if cancelsEcho { Self.cancelEcho(input) }
        let format = input.outputFormat(forBus: 0)
        guard Self.usable(format) else { return false }
        let tap = MicTap(rate: format.sampleRate)
        input.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in tap.take(buffer) }
        engine.prepare()
        try engine.start()
        self.engine = engine
        self.tap = tap
        // A new route (headphones, Bluetooth) stops the engine: it starts
        // again on the new one, and a turn under way starts over (`onLost`).
        changes = NotificationCenter.default.addObserver(
            forName: Self.configurationChange, object: engine, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.reopen() }
        }
        return true
    }

    private func reopen() {
        let next = Self.rerouted(turning: inTurn, monitoring: monitoring, ended: turn.paused || full || gate?.paused() == true)
        stopTurn()
        closeEngine()
        if next == .keep {
            // The owner had finished: the turn waits for `finish`, and the next start opens the microphone.
            inTurn = true
            onLost?()
            return
        }
        _ = tap?.end()
        tap = nil
        let opened = (try? open()) == true
        if next == .listenOver, opened {
            monitor(true)
        } else if next == .startOver {
            // Where it did not open, the next start tries again, and says so when it cannot.
            onLost?()
        }
    }

    private func beginTurn() {
        turn = WordTurn()
        heardWords = ""
        gate = nil
        restarts = 0
        wordsBefore = ""
        full = false
        inTurn = true
        attempt += 1
        tap?.begin(nil)
        recognize()
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
    }

    private func stopTurn() {
        timer?.invalidate()
        timer = nil
        task?.cancel()
        task = nil
        inTurn = false
        monitoring = false
        attempt += 1
    }

    /// A recognition task for the audio from now on.
    private func recognize() {
        guard let recognizer, let tap else { return }
        let request = SFSpeechAudioBufferRecognitionRequest()
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        request.taskHint = .dictation
        request.addsPunctuation = false
        attempt += 1
        let attempt = attempt
        task?.cancel()
        task = recognizer.recognitionTask(with: request) { [weak self] result, error in
            let text = result?.bestTranscription.formattedString
            let over = (result?.isFinal ?? false) || error != nil
            Task { @MainActor in self?.recognized(text, over: over, attempt: attempt) }
        }
        tap.hand(to: request)
    }

    private func recognized(_ text: String?, over: Bool, attempt: Int) {
        guard attempt == self.attempt, inTurn, let tap else { return }
        let text = text.map { wordsBefore.isEmpty || $0.isEmpty ? $0 : "\(wordsBefore) \($0)" }
        if let text, !text.isEmpty, text != heardWords { heardWords = text }
        if let text, turn.words(text, at: tap.seconds) {
            if monitoring {
                monitoring = false
                onBargeIn?()
            } else {
                onHeard?()
            }
        }
        guard over else { return }
        // On device, a task ends after a while without speech: another
        // listens on, unless they keep failing at once.
        restarts += 1
        if turn.heard {
            if !turn.paused {
                turn.pause()
                onEnded?()
            }
            // Still recording: the turn waits its turn, and hears the owner go on.
            guard inTurn, attempt == self.attempt, restarts <= 5 else { return }
            wordsBefore = heardWords
            recognize()
        } else {
            // While a reply is read the level would hear the phone itself: words only.
            if restarts > 5, !monitoring { gate = LevelGate() } else { recognize() }
        }
    }

    private func tick() {
        guard inTurn, let tap else { return }
        let now = tap.seconds
        ownLevel = tap.currentLevel
        if let gate {
            switch gate.feed(level: ownLevel, time: now) {
            case .heard: onHeard?()
            case .ended: onEnded?()
            case nil: if let heardAt = gate.heardAt() { endLongest(from: heardAt, now) }
            }
            if gate.heardAt() != nil { return }
        } else if let first = turn.firstWord {
            if turn.ended(at: now) { onEnded?() } else if !turn.paused { endLongest(from: first, now) }
            return
        }
        if !turn.heard, now > min(Self.idleRestart, limit) {
            beginTurn()
        }
    }

    /// A turn this long, or at the note's limit, ends without a pause, once.
    private func endLongest(from heard: TimeInterval, _ now: TimeInterval) {
        guard !full, now - heard > Self.longestTurn || now >= limit else { return }
        full = true
        onEnded?()
    }

    /// AAC in an M4A container, as voice notes are.
    static func encode(_ samples: ArraySlice<Float>, rate: Double) -> Data? {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("voice-turn-\(UUID().uuidString).m4a")
        defer { try? FileManager.default.removeItem(at: url) }
        let settings: [String: Any] = [
            AVFormatIDKey: Int(kAudioFormatMPEG4AAC), AVSampleRateKey: rate, AVNumberOfChannelsKey: 1,
            AVEncoderBitRateKey: 48_000,
        ]
        do {
            let file = try AVAudioFile(
                forWriting: url, settings: settings, commonFormat: .pcmFormatFloat32, interleaved: false)
            let chunk = 8192
            var index = samples.startIndex
            while index < samples.endIndex {
                let count = min(chunk, samples.endIndex - index)
                guard let buffer = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(count)),
                    let channel = buffer.floatChannelData?[0]
                else { return nil }
                samples[index..<index + count].withUnsafeBufferPointer { channel.update(from: $0.baseAddress!, count: count) }
                buffer.frameLength = AVAudioFrameCount(count)
                try file.write(from: buffer)
                index += count
            }
            if #available(iOS 18, *) { file.close() }
        } catch {
            return nil
        }
        return try? Data(contentsOf: url)
    }
}

/// Voice mode's sound as it takes the owner's turn: the system's own end of
/// recording.
enum VoiceCue {
    static func turnTaken() { AudioServicesPlaySystemSound(1114) }
}
