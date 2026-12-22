import AVFoundation
import CoreTransferable
import Foundation
import VendettaKit
import Observation
import UIKit
import UniformTypeIdentifiers

enum MediaError: LocalizedError {
    case unreadable
    case tooLarge(String)
    case reason(String)

    var errorDescription: String? {
        switch self {
        case .unreadable: return "That file can't be read."
        case .tooLarge(let limit): return "Attachments must be at most \(limit)."
        case .reason(let reason): return reason
        }
    }
}

/// Converts photos (including HEIC) to JPEG within the server's limits.
enum PhotoPreparation {
    static let maxBytes = 8 * 1024 * 1024
    static let maxDimension: CGFloat = 2560
    /// The message box shows photos at 72 points.
    static let previewDimension: CGFloat = 216

    static func jpeg(from data: Data) throws -> OutgoingAttachment {
        guard let image = UIImage(data: data) else { throw MediaError.unreadable }
        return try jpeg(from: image)
    }

    static func jpeg(from image: UIImage) throws -> OutgoingAttachment {
        var image = image
        var dimension = maxDimension
        var quality: CGFloat = 0.85
        for _ in 0..<8 {
            let resized = resize(image, maxDimension: dimension)
            if let data = resized.jpegData(compressionQuality: quality), data.count <= maxBytes {
                return OutgoingAttachment(
                    kind: .photo, mime: "image/jpeg", data: data, fileName: nil, duration: nil,
                    preview: resize(resized, maxDimension: previewDimension))
            }
            image = resized
            dimension *= 0.75
            quality = max(0.5, quality - 0.1)
        }
        throw MediaError.tooLarge("8 MB")
    }

    /// A chat picture: the photo's middle square, at most `pictureDimension` a side, as JPEG.
    static let pictureDimension: CGFloat = 512

    static func picture(from data: Data) throws -> Data {
        guard let image = UIImage(data: data), image.size.width > 0, image.size.height > 0 else {
            throw MediaError.unreadable
        }
        let side = min(image.size.width, image.size.height)
        let target = min(side, pictureDimension)
        let scale = target / side
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 1
        let square = UIGraphicsImageRenderer(size: CGSize(width: target, height: target), format: format).image { _ in
            let size = CGSize(width: image.size.width * scale, height: image.size.height * scale)
            image.draw(in: CGRect(
                origin: CGPoint(x: (target - size.width) / 2, y: (target - size.height) / 2), size: size))
        }
        guard let jpeg = square.jpegData(compressionQuality: 0.85) else { throw MediaError.unreadable }
        return jpeg
    }

    static func resize(_ image: UIImage, maxDimension: CGFloat) -> UIImage {
        let size = image.size
        let scale = min(1, maxDimension / max(size.width, size.height))
        guard scale < 1 || image.imageOrientation != .up else { return image }
        let target = CGSize(width: floor(size.width * scale), height: floor(size.height * scale))
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 1
        return UIGraphicsImageRenderer(size: target, format: format).image { _ in
            image.draw(in: CGRect(origin: .zero, size: target))
        }
    }
}

/// Documents up to this size go inline; larger ones upload (`FilePreparation`).
enum DocumentPreparation {
    static let maxBytes = Int(AppModel.uploadLimits.maxInline)
}

/// A video picked from Photos, the library's file as it is, copied into a
/// staged folder of its own under its own name.
struct PickedMovie: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .movie) { received in
            let copy = try Staging.folder().appendingPathComponent(received.file.lastPathComponent)
            try FileManager.default.copyItem(at: received.file, to: copy)
            return PickedMovie(url: copy)
        }
    }
}

/// Voice notes as AAC in an M4A container, which the server transcribes as-is.
/// Recording starts asynchronously (permission, audio session); a stop that
/// arrives before it has started abandons it instead of leaving it running.
/// Starting and ending the audio session block for a noticeable moment, longest
/// on Bluetooth routes, so they run on their own queue and a press animates at once.
@MainActor
@Observable
final class VoiceRecorder: NSObject, AVAudioRecorderDelegate {
    static let minDuration: TimeInterval = 0.6
    static let levelCount = 48
    nonisolated(unsafe) static let settings: [String: Any] = [
        AVFormatIDKey: Int(kAudioFormatMPEG4AAC), AVSampleRateKey: 24_000, AVNumberOfChannelsKey: 1,
        AVEncoderAudioQualityKey: AVAudioQuality.high.rawValue, AVEncoderBitRateKey: 48_000,
    ]
    /// Session and recorder work, in order.
    nonisolated private static let audio = DispatchQueue(label: "dev.gngeorgiev.vendetta.voice", qos: .userInitiated)

    #if DEBUG
    /// `MUX_VOICE_NOTE=1`: every recording is a note of seven seconds, for a simulator with no microphone.
    nonisolated(unsafe) static var scripted = ProcessInfo.processInfo.environment["MUX_VOICE_NOTE"] == "1"
    #endif

    enum Phase: Equatable { case idle, starting, recording }

    private(set) var phase: Phase = .idle
    /// Hands-free: the finger is up and the note waits for Send or Delete.
    var locked = false
    /// The limit stopped the recorder; the note is ready to send.
    private(set) var limitReached = false
    /// How long a note may run, from Vendetta; a recording takes it as it starts.
    var limit = TimeInterval(VoiceLimit.standard)
    /// The limit of the recording under way.
    @ObservationIgnored private var recordingLimit = TimeInterval(VoiceLimit.standard)
    /// Seconds left, once the last minute has begun.
    var remaining: Int? { phase == .recording ? VoiceLimit.remaining(elapsed: elapsed, limit: recordingLimit) : nil }
    private(set) var elapsed: TimeInterval = 0
    private(set) var level: Float = 0
    /// Recent levels, oldest first, for the live waveform.
    private(set) var levels: [Float] = Array(repeating: 0, count: VoiceRecorder.levelCount)
    var active: Bool { phase != .idle }
    /// The recorder stopped by itself: its microphone went, or the limit came.
    var stalled: Bool { phase == .recording && recorder?.isRecording == false }
    /// Voice mode keeps the audio session between recordings.
    @ObservationIgnored var keepsSession = false
    @ObservationIgnored private var recorder: AVAudioRecorder?
    @ObservationIgnored private var timer: Timer?
    /// Each recording's number; a start that finds another has begun since drops its own.
    @ObservationIgnored private var attempt = 0
    @ObservationIgnored private var ticks = 0
    /// Asks for the microphone. A unit test answers itself: an unanswered prompt in the test
    /// host is recorded as denied once the simulator shuts down, for every later run.
    @ObservationIgnored var askPermission: @Sendable () async -> Bool = { await AVAudioApplication.requestRecordPermission() }

    /// A started recorder, handed from the audio queue to the main actor.
    private struct Started: @unchecked Sendable {
        let recorder: AVAudioRecorder
    }

    /// Marks a recording as starting, synchronously, so the press shows at once
    /// and a release that comes before `start` finishes still abandons it.
    func prepare() {
        guard phase == .idle else { return }
        AudioUse.hold(self, true)
        phase = .starting
        attempt += 1
        limitReached = false
        elapsed = 0
        levels = Array(repeating: 0, count: Self.levelCount)
    }

    /// Returns false when the microphone is unavailable or permission is denied.
    func start() async -> Bool {
        // The microphone hears the room: whatever plays here pauses first.
        SoundFocus.claim(self) {}
        if phase == .idle { prepare() }
        guard phase == .starting else { return true }
        #if DEBUG
        if Self.scripted { return true }
        #endif
        let attempt = attempt
        let current = { attempt == self.attempt && self.phase == .starting }
        guard await askPermission() else {
            if current() { reset() }
            return false
        }
        guard current() else { return true }
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("voice-note-\(UUID().uuidString).m4a")
        let voiceChat = keepsSession
        let limit = max(Self.minDuration, limit)
        recordingLimit = limit
        let started = await withCheckedContinuation { (done: CheckedContinuation<Started?, Never>) in
            Self.audio.async { done.resume(returning: Self.open(url: url, voiceChat: voiceChat, limit: limit)) }
        }
        guard let started else {
            guard current() else { return true }
            reset()
            return false
        }
        guard current() else {
            // Released, or replaced by another press, while the microphone started.
            Self.audio.async {
                started.recorder.stop()
                started.recorder.deleteRecording()
            }
            if phase == .idle { deactivate() }
            return true
        }
        started.recorder.delegate = self
        recorder = started.recorder
        phase = .recording
        timer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
        return true
    }

    nonisolated private static func open(url: URL, voiceChat: Bool, limit: TimeInterval) -> Started? {
        do {
            let audio = AVAudioSession.sharedInstance()
            try audio.setCategory(
                .playAndRecord, mode: voiceChat ? .voiceChat : .spokenAudio,
                options: [.defaultToSpeaker, .allowBluetooth, .allowBluetoothA2DP])
            try audio.setActive(true)
            try? FileManager.default.removeItem(at: url)
            let recorder = try AVAudioRecorder(url: url, settings: settings)
            recorder.isMeteringEnabled = true
            return recorder.record(forDuration: limit) ? Started(recorder: recorder) : nil
        } catch {
            return nil
        }
    }

    private func tick() {
        guard let recorder else { return }
        recorder.updateMeters()
        // A stopped recorder counts from zero.
        elapsed = max(elapsed, recorder.currentTime)
        let power = recorder.averagePower(forChannel: 0)
        level = max(0, min(1, (power + 50) / 50))
        ticks += 1
        if ticks % 2 == 0 {
            levels.removeFirst()
            levels.append(level)
        }
    }

    /// Stop and return the note, or nil when cancelled, too short, or not yet started.
    func finish(cancel: Bool = false) -> OutgoingAttachment? {
        guard let recorder else {
            #if DEBUG
            if Self.scripted, phase == .starting, !cancel {
                reset()
                return OutgoingAttachment(kind: .voice, mime: "audio/mp4", data: Data([0, 1, 2, 3]), fileName: "voice-note.m4a", duration: 7)
            }
            #endif
            // A start still on its way drops what it opens.
            if phase == .starting { reset() }
            return nil
        }
        let duration = limitReached ? recordingLimit : max(elapsed, recorder.currentTime)
        recorder.stop()
        reset()
        let url = recorder.url
        defer { try? FileManager.default.removeItem(at: url) }
        guard !cancel, duration >= Self.minDuration, let data = try? Data(contentsOf: url) else { return nil }
        return OutgoingAttachment(
            kind: .voice, mime: "audio/mp4", data: data, fileName: "voice-note.m4a",
            duration: max(1, Int(duration.rounded())))
    }

    private func reset() {
        timer?.invalidate()
        timer = nil
        recorder = nil
        phase = .idle
        locked = false
        level = 0
        ticks = 0
        AudioUse.hold(self, false)
        SoundFocus.release(self)
        if !keepsSession { deactivate() }
    }

    /// Ends the audio session after any session work still queued, unless something took it meanwhile.
    nonisolated static func deactivateSession() {
        let asked = SessionTurns.now()
        audio.async {
            guard SessionTurns.stands(asked) else { return }
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
            // Taken in that very moment.
            if !SessionTurns.stands(asked) { try? AVAudioSession.sharedInstance().setActive(true) }
        }
    }

    private func deactivate() { Self.deactivateSession() }

    nonisolated func audioRecorderDidFinishRecording(_ recorder: AVAudioRecorder, successfully flag: Bool) {
        Task { @MainActor in
            if self.recorder === recorder, self.phase == .recording { self.limitReached = true }
        }
    }
}

/// Counts who took the audio session at once, outside the recorder's queue, so an end queued before that leaves it on.
enum SessionTurns {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var turns = 0

    static func now() -> Int { lock.withLock { turns } }
    /// Whether nothing took it since `now` said `asked`.
    static func stands(_ asked: Int) -> Bool { now() == asked }
    static func take() { lock.withLock { turns += 1 } }
}

/// One sound at a time: whatever starts playing pauses whatever played
/// before, be it a video, an audio file, a voice note, or a spoken reply.
@MainActor
enum SoundFocus {
    private static var holder: (owner: ObjectIdentifier, pause: () -> Void)?

    /// `owner` starts making sound; the one before it pauses.
    static func claim(_ owner: AnyObject, pause: @escaping () -> Void) {
        let id = ObjectIdentifier(owner)
        if let holder, holder.owner != id {
            Self.holder = nil
            holder.pause()
        }
        holder = (id, pause)
    }

    /// `owner` went quiet.
    static func release(_ owner: AnyObject) {
        if holder?.owner == ObjectIdentifier(owner) { holder = nil }
    }
}

/// One shared player so starting a message stops the previous one.
@MainActor
@Observable
final class AudioPlayback: NSObject, AVAudioPlayerDelegate {
    private(set) var playing: String?
    private(set) var progress: Double = 0
    @ObservationIgnored private var player: AVAudioPlayer?
    @ObservationIgnored private var timer: Timer?

    func toggle(id: String, url: URL) {
        if playing == id {
            stop()
            return
        }
        stop()
        do {
            try AVAudioSession.sharedInstance().setCategory(.playback, mode: .spokenAudio)
            SessionTurns.take()
            try AVAudioSession.sharedInstance().setActive(true)
            let player = try AVAudioPlayer(contentsOf: url)
            player.delegate = self
            player.play()
            self.player = player
            playing = id
            SoundFocus.claim(self) { [weak self] in self?.stop() }
            AudioUse.hold(self, true)
            timer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
                Task { @MainActor in
                    guard let self, let player = self.player, player.duration > 0 else { return }
                    self.progress = player.currentTime / player.duration
                }
            }
        } catch {
            stop()
        }
    }

    func stop() {
        player?.stop()
        player = nil
        timer?.invalidate()
        timer = nil
        playing = nil
        progress = 0
        AudioUse.hold(self, false)
        SoundFocus.release(self)
    }

    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        Task { @MainActor in self.stop() }
    }

    static func duration(_ url: URL) -> TimeInterval? {
        (try? AVAudioPlayer(contentsOf: url))?.duration
    }
}

enum Haptics {
    @MainActor static func send() { UIImpactFeedbackGenerator(style: .light).impactOccurred() }
    @MainActor static func select() { UISelectionFeedbackGenerator().selectionChanged() }
    @MainActor static func error() { UINotificationFeedbackGenerator().notificationOccurred(.error) }
    @MainActor static func attention() { UINotificationFeedbackGenerator().notificationOccurred(.warning) }
    @MainActor static func success() { UINotificationFeedbackGenerator().notificationOccurred(.success) }
}
