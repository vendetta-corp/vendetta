import AVFoundation
import Foundation
import Observation
import UIKit
import UniformTypeIdentifiers

enum MediaError: LocalizedError {
    case unreadable
    case tooLarge(String)

    var errorDescription: String? {
        switch self {
        case .unreadable: return "That file can't be read."
        case .tooLarge(let limit): return "Attachments must be at most \(limit)."
        }
    }
}

/// Converts photos (including HEIC) to JPEG within the server's limits.
enum PhotoPreparation {
    static let maxBytes = 8 * 1024 * 1024
    static let maxDimension: CGFloat = 2560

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
                return OutgoingAttachment(kind: .photo, mime: "image/jpeg", data: data, fileName: nil, duration: nil)
            }
            image = resized
            dimension *= 0.75
            quality = max(0.5, quality - 0.1)
        }
        throw MediaError.tooLarge("8 MB")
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

enum DocumentPreparation {
    static let maxBytes = 20 * 1024 * 1024

    static func attachment(at url: URL) throws -> OutgoingAttachment {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let data = try Data(contentsOf: url)
        guard data.count <= maxBytes else { throw MediaError.tooLarge("20 MB") }
        guard !data.isEmpty else { throw MediaError.unreadable }
        let type = UTType(filenameExtension: url.pathExtension)
        if let type, type.conforms(to: .image), let photo = try? PhotoPreparation.jpeg(from: data) {
            return photo
        }
        return OutgoingAttachment(
            kind: .document, mime: type?.preferredMIMEType ?? "application/octet-stream", data: data,
            fileName: url.lastPathComponent, duration: nil)
    }
}

/// Voice notes as AAC in an M4A container, which the server transcribes as-is.
/// Recording starts asynchronously (permission, audio session); a stop that
/// arrives before it has started abandons it instead of leaving it running.
@MainActor
@Observable
final class VoiceRecorder: NSObject, AVAudioRecorderDelegate {
    static let maxDuration: TimeInterval = 300
    static let minDuration: TimeInterval = 0.6
    static let levelCount = 48
    static let settings: [String: Any] = [
        AVFormatIDKey: Int(kAudioFormatMPEG4AAC), AVSampleRateKey: 24_000, AVNumberOfChannelsKey: 1,
        AVEncoderAudioQualityKey: AVAudioQuality.high.rawValue, AVEncoderBitRateKey: 48_000,
    ]

    enum Phase: Equatable { case idle, starting, recording }

    private(set) var phase: Phase = .idle
    /// Hands-free: the finger is up and the note waits for Send or Delete.
    var locked = false
    /// The 5-minute limit stopped the recorder; the note is ready to send.
    private(set) var limitReached = false
    private(set) var elapsed: TimeInterval = 0
    private(set) var level: Float = 0
    /// Recent levels, oldest first, for the live waveform.
    private(set) var levels: [Float] = Array(repeating: 0, count: VoiceRecorder.levelCount)
    var active: Bool { phase != .idle }
    /// Voice mode keeps the audio session between recordings.
    @ObservationIgnored var keepsSession = false
    @ObservationIgnored private var recorder: AVAudioRecorder?
    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored private var abandoned = false
    @ObservationIgnored private var ticks = 0

    var url: URL { FileManager.default.temporaryDirectory.appendingPathComponent("voice-note.m4a") }

    /// Marks a recording as starting, synchronously, so a release that comes
    /// before `start` runs still abandons it.
    func prepare() {
        guard phase == .idle else { return }
        phase = .starting
        abandoned = false
        limitReached = false
        elapsed = 0
        levels = Array(repeating: 0, count: Self.levelCount)
    }

    /// Returns false when the microphone is unavailable or permission is denied.
    func start() async -> Bool {
        if phase == .idle { prepare() }
        guard phase == .starting, !abandoned else {
            reset()
            return true
        }
        guard await AVAudioApplication.requestRecordPermission(), !abandoned else {
            reset()
            return abandoned
        }
        do {
            let audio = AVAudioSession.sharedInstance()
            try audio.setCategory(
                .playAndRecord, mode: keepsSession ? .voiceChat : .spokenAudio,
                options: [.defaultToSpeaker, .allowBluetooth, .allowBluetoothA2DP])
            try audio.setActive(true)
            try? FileManager.default.removeItem(at: url)
            let recorder = try AVAudioRecorder(url: url, settings: Self.settings)
            recorder.isMeteringEnabled = true
            recorder.delegate = self
            guard !abandoned, recorder.record(forDuration: Self.maxDuration) else {
                reset()
                return abandoned
            }
            self.recorder = recorder
            phase = .recording
            timer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.tick() }
            }
            return true
        } catch {
            reset()
            return false
        }
    }

    private func tick() {
        guard let recorder else { return }
        recorder.updateMeters()
        elapsed = recorder.currentTime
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
            if phase == .starting { abandoned = true }
            return nil
        }
        let duration = limitReached ? Self.maxDuration : recorder.currentTime
        recorder.stop()
        reset()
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
        if !keepsSession {
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        }
    }

    nonisolated func audioRecorderDidFinishRecording(_ recorder: AVAudioRecorder, successfully flag: Bool) {
        Task { @MainActor in
            if self.recorder === recorder, self.phase == .recording { self.limitReached = true }
        }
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
            try AVAudioSession.sharedInstance().setActive(true)
            let player = try AVAudioPlayer(contentsOf: url)
            player.delegate = self
            player.play()
            self.player = player
            playing = id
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
