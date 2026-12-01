import AVFoundation
import VendettaKit
import UIKit

/// What in the app plays or records right now. An alert borrows the audio
/// session only while nothing else holds it, and gives it back.
@MainActor
enum AudioUse {
    private static var holders: Set<ObjectIdentifier> = []

    static var busy: Bool { !holders.isEmpty }

    static func hold(_ holder: AnyObject, _ holding: Bool) {
        if holding {
            holders.insert(ObjectIdentifier(holder))
        } else {
            holders.remove(ObjectIdentifier(holder))
        }
    }
}

/// An agent's alert shown over another screen, with its chat's name.
struct AlertNotice: Identifiable, Equatable {
    let id = UUID()
    var message: Message
    var chat: String
}

/// A push for another chat that came while the app was open, shown in the
/// app in place of the system's banner.
struct PushNotice: Identifiable, Equatable {
    let id = UUID()
    var topic: String?
    /// What the push named, which a tap opens.
    var target: PushTarget
    var chat: String
    var text: String
}

/// Sounds an agent's alert aloud, even with the ring switch on silent, and
/// buzzes. Narration, voice mode, and voice notes keep their own session: an
/// alert plays within it. Otherwise it takes the session as playback, ducking
/// other apps' audio, and puts the previous one back once it ends.
@MainActor
final class AlertPlayer: NSObject, AVAudioPlayerDelegate {
    static let soundsKey = "alertSounds"

    private var player: AVAudioPlayer?
    /// The session as it was before this alert took it.
    private var previous: (category: AVAudioSession.Category, mode: AVAudioSession.Mode, options: AVAudioSession.CategoryOptions)?

    /// Alert Sounds in Settings, on unless turned off.
    static var soundsOn: Bool { UserDefaults.standard.object(forKey: soundsKey) as? Bool ?? true }

    static func url(_ sound: AlertSound) -> URL? {
        Bundle.main.url(forResource: sound.file, withExtension: "wav")
    }

    /// The alert as it arrives: its sound when Alert Sounds is on, and a buzz.
    func announce(_ sound: AlertSound) {
        if Self.soundsOn { play(sound) }
        Self.buzz(sound)
    }

    /// Plays a sound once, as when the owner taps an alert to hear it again.
    func play(_ sound: AlertSound) {
        guard let url = Self.url(sound), let next = try? AVAudioPlayer(contentsOf: url) else { return }
        player?.stop()
        player = nil
        let audio = AVAudioSession.sharedInstance()
        if previous == nil && !AudioUse.busy {
            previous = (audio.category, audio.mode, audio.categoryOptions)
            try? audio.setCategory(.playback, mode: .default, options: [.duckOthers])
        }
        try? audio.setActive(true)
        next.delegate = self
        next.volume = 1
        next.prepareToPlay()
        guard next.play() else { return finished() }
        player = next
    }

    private func finished() {
        player = nil
        guard let previous else { return }
        self.previous = nil
        let audio = AVAudioSession.sharedInstance()
        // Narration or a recording that started meanwhile keeps the session it set.
        guard !AudioUse.busy, audio.category == .playback, audio.mode == .default else { return }
        try? audio.setActive(false, options: .notifyOthersOnDeactivation)
        try? audio.setCategory(previous.category, mode: previous.mode, options: previous.options)
    }

    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        Task { @MainActor in
            if self.player === player { self.finished() }
        }
    }

    nonisolated func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: Error?) {
        Task { @MainActor in
            if self.player === player { self.finished() }
        }
    }

    /// A warning buzz; the alarm buzzes three times.
    static func buzz(_ sound: AlertSound) {
        Haptics.attention()
        guard sound == .alarm else { return }
        Task { @MainActor in
            for _ in 0..<2 {
                try? await Task.sleep(nanoseconds: 350_000_000)
                Haptics.attention()
            }
        }
    }
}
