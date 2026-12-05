import AVFoundation
import Foundation

/// A voice conversation's sound: the microphone as PCM chunks for
/// ElevenLabs, and the voice played as it arrives.
@MainActor
protocol VoiceCallAudioIO: AnyObject {
    /// The microphone, 0 to 1.
    var level: Float { get }
    /// The voice as it plays, 0 to 1.
    var outputLevel: Float { get }
    /// Muted, the microphone sends silence.
    var muted: Bool { get set }
    /// Some of the voice is queued or playing.
    var playing: Bool { get }
    /// About 100 ms of the microphone as 16-bit little-endian mono PCM at the input rate.
    var onChunk: ((Data) -> Void)? { get set }
    /// Starts the microphone and the player; false when the microphone is unavailable.
    func start(input: Double, output: Double) async -> Bool
    /// Queues 16-bit little-endian mono PCM at the output rate.
    func play(_ pcm: Data)
    /// Drops everything queued and stops at once: the owner spoke over it.
    func flush()
    func close()
}

/// True the first time only.
private final class Once: @unchecked Sendable {
    private var done = false
    func first() -> Bool {
        defer { done = true }
        return !done
    }
}

/// What the microphone's tap shares with the main actor: it runs on the
/// audio thread, so everything here is under one lock.
final class CallTap: @unchecked Sendable {
    private let lock = NSLock()
    private let converter: AVAudioConverter?
    private let format: AVAudioFormat
    private let chunkBytes: Int
    private var pending = Data()
    private var rms: Float = 0
    private var silent = false
    private let deliver: @Sendable (Data) -> Void

    init(from input: AVAudioFormat, rate: Double, deliver: @escaping @Sendable (Data) -> Void) {
        format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: rate, channels: 1, interleaved: true)!
        converter = AVAudioConverter(from: input, to: format)
        chunkBytes = Int(rate / 10) * 2
        self.deliver = deliver
    }

    func take(_ buffer: AVAudioPCMBuffer) {
        if let channel = buffer.floatChannelData?[0], buffer.frameLength > 0 {
            var sum: Float = 0
            for index in 0..<Int(buffer.frameLength) { sum += channel[index] * channel[index] }
            lock.withLock { rms = (sum / Float(buffer.frameLength)).squareRoot() }
        }
        guard let converter else { return }
        let silent = lock.withLock { self.silent }
        let ratio = format.sampleRate / buffer.format.sampleRate
        let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 32
        guard let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { return }
        // The converter asks for input until told there is none for now: this buffer, once.
        let once = Once()
        let status = converter.convert(to: out, error: nil) { _, status in
            guard once.first() else {
                status.pointee = .noDataNow
                return nil
            }
            status.pointee = .haveData
            return buffer
        }
        guard status != .error, out.frameLength > 0, let samples = out.int16ChannelData?[0] else { return }
        if silent { samples.update(repeating: 0, count: Int(out.frameLength)) }
        let bytes = Data(bytes: samples, count: Int(out.frameLength) * 2)
        let ready: [Data] = lock.withLock {
            pending.append(bytes)
            var chunks: [Data] = []
            while pending.count >= chunkBytes {
                chunks.append(pending.prefix(chunkBytes))
                pending.removeFirst(chunkBytes)
            }
            return chunks
        }
        ready.forEach(deliver)
    }

    var level: Float { micLevel(rms: lock.withLock { silent ? 0 : rms }) }

    var muted: Bool {
        get { lock.withLock { silent } }
        set { lock.withLock { silent = newValue } }
    }
}

/// The phone's side of a voice conversation: one `AVAudioEngine` whose
/// microphone has the phone's voice processing, so the voice it plays is
/// taken out of what ElevenLabs hears and the owner can speak over it, and
/// whose player node is flushed when they do. The session is voice mode's own.
@MainActor
final class VoiceCallAudio: VoiceCallAudioIO {
    var onChunk: ((Data) -> Void)?
    private var engine: AVAudioEngine?
    private var player: AVAudioPlayerNode?
    private var tap: CallTap?
    private var playFormat: AVAudioFormat?
    private var rates = (input: 16_000.0, output: 16_000.0)
    /// Buffers scheduled and not yet played.
    private var queued = 0
    /// Bumped by each flush, so buffers dropped then are not counted again.
    private var generation = 0
    private var changes: NSObjectProtocol?
    /// The level of each buffer scheduled, in order, for the orb while it plays.
    private var levels: [Float] = []
    var muted = false {
        didSet { tap?.muted = muted }
    }
    var outputLevel: Float { levels.first ?? 0 }

    var level: Float { tap?.level ?? 0 }
    var playing: Bool { queued > 0 }

    func start(input: Double, output: Double) async -> Bool {
        guard await AVAudioApplication.requestRecordPermission() else { return false }
        rates = (input, output)
        AudioUse.hold(self, true)
        guard open() else {
            close()
            return false
        }
        return true
    }

    private func open() -> Bool {
        do {
            try SpeechListener.activateVoiceChat()
            let engine = AVAudioEngine()
            let input = engine.inputNode
            SpeechListener.cancelEcho(input)
            let format = input.outputFormat(forBus: 0)
            guard SpeechListener.usable(format) else { return false }
            let tap = CallTap(from: format, rate: rates.input) { [weak self] chunk in
                Task { @MainActor in self?.onChunk?(chunk) }
            }
            tap.muted = muted
            input.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in tap.take(buffer) }
            let player = AVAudioPlayerNode()
            let playFormat = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: rates.output, channels: 1, interleaved: false)!
            engine.attach(player)
            engine.connect(player, to: engine.mainMixerNode, format: playFormat)
            engine.prepare()
            try engine.start()
            player.play()
            self.engine = engine
            self.player = player
            self.tap = tap
            self.playFormat = playFormat
            // A new route (headphones, Bluetooth) stops the engine: it starts again on the new one.
            changes = NotificationCenter.default.addObserver(
                forName: SpeechListener.configurationChange, object: engine, queue: .main
            ) { [weak self] _ in
                Task { @MainActor in self?.reopen() }
            }
            return true
        } catch {
            return false
        }
    }

    private func reopen() {
        teardown()
        _ = open()
    }

    func play(_ pcm: Data) {
        guard let player, let playFormat, pcm.count >= 2,
            let buffer = AVAudioPCMBuffer(pcmFormat: playFormat, frameCapacity: AVAudioFrameCount(pcm.count / 2)),
            let channel = buffer.floatChannelData?[0]
        else { return }
        let frames = pcm.count / 2
        var sum: Float = 0
        pcm.withUnsafeBytes { raw in
            for index in 0..<frames {
                let sample = Int16(littleEndian: raw.loadUnaligned(fromByteOffset: index * 2, as: Int16.self))
                channel[index] = Float(sample) / 32_768
                sum += channel[index] * channel[index]
            }
        }
        levels.append(micLevel(rms: (sum / Float(frames)).squareRoot()))
        buffer.frameLength = AVAudioFrameCount(frames)
        queued += 1
        let generation = generation
        player.scheduleBuffer(buffer, at: nil, options: [], completionCallbackType: .dataPlayedBack) { [weak self] _ in
            Task { @MainActor in
                guard let self, self.generation == generation else { return }
                self.queued = max(0, self.queued - 1)
                if !self.levels.isEmpty { self.levels.removeFirst() }
            }
        }
        if !player.isPlaying { player.play() }
    }

    func flush() {
        generation += 1
        queued = 0
        levels = []
        // Stopping drops every scheduled buffer; playing again takes the next ones.
        player?.stop()
        player?.play()
    }

    private func teardown() {
        if let changes { NotificationCenter.default.removeObserver(changes) }
        changes = nil
        generation += 1
        queued = 0
        levels = []
        player?.stop()
        engine?.inputNode.removeTap(onBus: 0)
        engine?.stop()
        engine = nil
        player = nil
        tap = nil
    }

    func close() {
        teardown()
        AudioUse.hold(self, false)
        VoiceRecorder.deactivateSession()
    }
}
