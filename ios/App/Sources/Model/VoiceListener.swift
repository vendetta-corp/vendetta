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
    private var text = ""

    var heard: Bool { firstWord != nil }

    /// The recognizer's words so far, at `time`; true when they are the turn's first.
    mutating func words(_ words: String, at time: TimeInterval) -> Bool {
        let words = words.trimmingCharacters(in: .whitespacesAndNewlines)
        guard words != text, words.contains(where: { $0.isLetter || $0.isNumber }) else { return false }
        text = words
        lastWord = time
        guard firstWord == nil else { return false }
        firstWord = time
        return true
    }

    func ended(at time: TimeInterval) -> Bool {
        lastWord.map { time - $0 >= Self.endAfter } ?? false
    }

    /// Where the note starts: a little before the first word.
    var start: TimeInterval { max(0, (firstWord ?? 0) - Self.lead) }
}

/// Speech and pauses judged by the microphone level against the room's own,
/// learned while nobody speaks (phones apply gain control, so fixed levels
/// miss both): for where the phone cannot recognize speech.
struct LevelGate {
    enum Event { case none, heard, ended }

    /// Levels are 0 at -50 dB and 1 at 0 dB, so 0.1 is 5 dB.
    static let speechMargin: Float = 0.2
    static let silenceMargin: Float = 0.1
    static let endSilence: TimeInterval = 1.4
    /// The room's background level; nil until the first reading.
    private var floor: Float?
    private var loudSince: TimeInterval?
    private var quietSince: TimeInterval?
    private(set) var heardAt: TimeInterval?

    /// Speech starts when the level stays up; it ends after a quiet stretch.
    mutating func feed(_ level: Float, at time: TimeInterval) -> Event {
        guard let floor else {
            self.floor = level
            return .none
        }
        guard heardAt != nil else {
            if level > max(floor + Self.speechMargin, 0.3) {
                loudSince = loudSince ?? time
                if time - loudSince! > 0.25 {
                    heardAt = time
                    return .heard
                }
            } else {
                loudSince = nil
                // Follow the room slowly; brief noises barely move it.
                self.floor = level < floor ? floor * 0.7 + level * 0.3 : floor * 0.97 + level * 0.03
            }
            return .none
        }
        if level < floor + Self.silenceMargin {
            quietSince = quietSince ?? time
            if time - quietSince! > Self.endSilence { return .ended }
        } else {
            quietSince = nil
        }
        return .none
    }
}

/// The level for the orb: 0 at -50 dB, 1 at 0 dB.
func micLevel(rms: Float) -> Float {
    guard rms > 0 else { return 0 }
    return max(0, min(1, (20 * Float(log10(Double(rms))) + 50) / 50))
}

/// What the microphone's tap shares with the main actor: the tap runs on
/// the audio thread, so everything here is under one lock.
final class MicTap: @unchecked Sendable {
    let rate: Double
    private let lock = NSLock()
    private var samples: [Float] = []
    private var capturing = false
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var rms: Float = 0

    init(rate: Double) { self.rate = rate }

    func take(_ buffer: AVAudioPCMBuffer) {
        guard let channel = buffer.floatChannelData?[0] else { return }
        let count = Int(buffer.frameLength)
        let frames = UnsafeBufferPointer(start: channel, count: count)
        var sum: Float = 0
        for sample in frames { sum += sample * sample }
        lock.lock()
        defer { lock.unlock() }
        rms = count > 0 ? (sum / Float(count)).squareRoot() : 0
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
    var level: Float { micLevel(rms: lock.withLock { rms }) }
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
        guard let tap, let first = turn.firstWord ?? gate?.heardAt else { return 0 }
        return max(0, tap.seconds - first)
    }
    @ObservationIgnored var onHeard: (() -> Void)?
    @ObservationIgnored var onEnded: (() -> Void)?
    @ObservationIgnored var onBargeIn: (() -> Void)?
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
    /// The recognizer keeps failing: the level decides this turn.
    @ObservationIgnored private var gate: LevelGate?
    @ObservationIgnored private var changes: NSObjectProtocol?

    /// `AVAudioEngineConfigurationChange` by its name, which the simulator's SDK lacks.
    static let configurationChange = Notification.Name("AVAudioEngineConfigurationChangeNotification")
    /// Nobody spoke this long: the turn starts over, so it never grows large.
    static let idleRestart: TimeInterval = 50

    func start(limit: TimeInterval) async -> Bool {
        stopTurn()
        self.limit = limit
        if let fallback {
            return await fallback.start(limit: limit)
        }
        if engine == nil {
            guard await AVAudioApplication.requestRecordPermission() else { return false }
            if let recognizer = await Self.recognizer(), open() {
                self.recognizer = recognizer
            } else {
                close()
                let level = LevelListener()
                level.onHeard = { [weak self] in self?.onHeard?() }
                level.onEnded = { [weak self] in self?.onEnded?() }
                fallback = level
                return await level.start(limit: limit)
            }
        }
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

    /// While a reply is read, the recognizer listens for words: noise and
    /// the phone's own voice, which echo cancellation removes, bring none.
    func monitor(_ on: Bool) {
        guard fallback == nil, recognizer != nil else { return }
        if on {
            guard !inTurn else { return }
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
        if let changes { NotificationCenter.default.removeObserver(changes) }
        changes = nil
        engine?.inputNode.removeTap(onBus: 0)
        engine?.stop()
        engine = nil
        tap = nil
        ownLevel = 0
        VoiceRecorder.deactivateSession()
    }

    /// The session a conversation holds: recording and playing at once,
    /// out of the speaker unless headphones are on.
    static func activateVoiceChat() throws {
        let audio = AVAudioSession.sharedInstance()
        try audio.setCategory(
            .playAndRecord, mode: .voiceChat, options: [.defaultToSpeaker, .allowBluetooth, .allowBluetoothA2DP])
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

    /// Starts the microphone for the conversation; false when it cannot.
    private func open() -> Bool {
        do {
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
            // again on the new one, and a turn under way starts over.
            changes = NotificationCenter.default.addObserver(
                forName: Self.configurationChange, object: engine, queue: .main
            ) { [weak self] _ in
                Task { @MainActor in self?.reopen() }
            }
            return true
        } catch {
            return false
        }
    }

    private func reopen() {
        let turning = inTurn
        stopTurn()
        _ = tap?.end()
        if let changes { NotificationCenter.default.removeObserver(changes) }
        engine?.inputNode.removeTap(onBus: 0)
        engine?.stop()
        engine = nil
        guard open() else { return }
        if turning { beginTurn() }
    }

    private func beginTurn() {
        turn = WordTurn()
        heardWords = ""
        gate = nil
        restarts = 0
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
        if turn.heard {
            end()
        } else {
            // On device, a task ends after a while without speech: another
            // listens on, unless they keep failing at once.
            restarts += 1
            // While a reply is read the level would hear the phone itself: words only.
            if restarts > 5, !monitoring { gate = LevelGate() } else { recognize() }
        }
    }

    private func tick() {
        guard inTurn, let tap else { return }
        let now = tap.seconds
        ownLevel = tap.level
        if var gate {
            let event = gate.feed(ownLevel, at: now)
            self.gate = gate
            switch event {
            case .heard: onHeard?()
            case .ended: return end()
            case .none: break
            }
            if let heardAt = gate.heardAt, now - heardAt > VoiceMode.longestTurn || now >= limit { return end() }
        } else if let first = turn.firstWord {
            if turn.ended(at: now) || now - first > VoiceMode.longestTurn || now >= limit { end() }
            return
        }
        if gate?.heardAt == nil, !turn.heard, now > min(Self.idleRestart, limit) {
            beginTurn()
        }
    }

    private func end() {
        timer?.invalidate()
        timer = nil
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
