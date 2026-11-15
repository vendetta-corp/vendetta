import AVFoundation
import AVKit
import Foundation
import MuxscopeKit
import Observation
import UIKit

// MARK: Media URLs

extension AppModel {
    static let mediaPrefix = "media:"
    /// A grant is asked for again this long before it expires.
    static let mediaMargin: TimeInterval = 300

    /// A URL to stream a video from: the one this device holds while it has
    /// five minutes left, else a new one. `fresh` asks again regardless, as
    /// after a refused request.
    func media(_ blob: String, fresh: Bool = false) async -> MediaGrant {
        switch mediaGrants[blob] {
        case .gone(let message)?: return .gone(message)
        case .url(_, let expires)? where !fresh && expires.timeIntervalSinceNow > Self.mediaMargin: return mediaGrants[blob]!
        default: break
        }
        guard isOnline else { return .refused("Offline") }
        return await withCheckedContinuation { continuation in
            let first = mediaWaiters[blob] == nil
            mediaWaiters[blob, default: []].append(continuation)
            guard first else { return }
            let task = send(["type": "media", "request": .string(Self.mediaPrefix + blob), "blob": .string(blob)])
            Task { [weak self] in
                if await task.value == false {
                    self?.settleMedia(Self.mediaPrefix + blob, .refused("Offline"))
                    return
                }
                try? await Task.sleep(nanoseconds: Self.fetchTimeout)
                self?.settleMedia(Self.mediaPrefix + blob, .refused("Muxscope didn't answer."))
            }
        }
    }

    func settleMedia(_ request: String, _ grant: MediaGrant) {
        guard request.hasPrefix(Self.mediaPrefix) else { return }
        let blob = String(request.dropFirst(Self.mediaPrefix.count))
        guard let waiters = mediaWaiters.removeValue(forKey: blob) else { return }
        switch grant {
        case .url, .gone: mediaGrants[blob] = grant
        case .refused: mediaGrants[blob] = nil
        }
        waiters.forEach { $0.resume(returning: grant) }
    }

    func failMedia() {
        for blob in Array(mediaWaiters.keys) { settleMedia(Self.mediaPrefix + blob, .refused("Offline")) }
    }

    /// Where a video plays from: its kept copy once there is one, with no
    /// request, else the stream Muxscope grants.
    func videoURL(_ blob: Blob) async -> URL? {
        if let file = videoCache.file(blob) { return file }
        return await media(blob.id).url
    }

    /// Whether a blob can be read now: online, or offline from a copy on this device.
    func canRead(_ blob: Blob) -> Bool {
        isOnline || (blob.isVideo || blob.isAudioFile ? videoCache.file(blob) != nil : blobs.url(blob.id) != nil)
    }

    /// Forgets a grant the server no longer honors (a 404), so the next ask is fresh.
    func dropGrant(_ blob: String) {
        if case .url? = mediaGrants[blob] { mediaGrants[blob] = nil }
    }

    // MARK: Mark drafts

    static func loadMarkDrafts() -> [String: MarkDraft] {
        guard let data = UserDefaults.standard.object(forKey: markDraftsKey) as? Data,
            let drafts = try? JSONDecoder().decode([String: MarkDraft].self, from: data)
        else { return [:] }
        return drafts
    }

    /// A marked send Muxscope has: its draft and recordings go.
    func settleMarkDraft(_ key: String) {
        guard let draft = markDrafts[key] else { return }
        for clip in draft.clips { blobs.release(clip.id) }
        setMarkDraft(nil, for: key)
    }

    /// Keeps a recording on this device, outside the caches, until its send is settled.
    func keepClip(_ attachment: OutgoingAttachment) -> Blob {
        let id = "local-voice-\(UUID().uuidString)"
        blobs.store(id: id, data: attachment.data, mime: attachment.mime, keep: true)
        return Blob(id: id, mime: attachment.mime, size: attachment.data.count, duration: attachment.duration)
    }

    func setMarkDraft(_ draft: MarkDraft?, for message: String) {
        let value = draft?.isEmpty == true ? nil : draft
        guard markDrafts[message] != value else { return }
        markDrafts[message] = value
        saveMarkDrafts()
    }

    private func saveMarkDrafts() {
        if markDrafts.isEmpty {
            UserDefaults.standard.removeObject(forKey: Self.markDraftsKey)
        } else if let data = try? JSONEncoder().encode(markDrafts) {
            UserDefaults.standard.set(data, forKey: Self.markDraftsKey)
        }
    }

    /// Drops drafts whose message or chat was deleted: the chat is gone, or
    /// it holds messages from before and after the draft's and not it.
    func pruneMarkDrafts() {
        var changed = false
        for (id, draft) in markDrafts {
            if let topic = draft.topic, state.topics[topic] == nil, synced {
                for clip in draft.clips { blobs.release(clip.id) }
                markDrafts[id] = nil
                changed = true
                continue
            }
            let list = state.messages[ChatState.key(draft.topic)] ?? []
            guard let number = UInt64(id), !list.contains(where: { $0.id == id }) else { continue }
            let numbers = list.compactMap { UInt64($0.id) }
            if let oldest = numbers.min(), let newest = numbers.max(), oldest < number, number < newest {
                for clip in draft.clips { blobs.release(clip.id) }
                markDrafts[id] = nil
                changed = true
            }
        }
        if changed { saveMarkDrafts() }
    }
}

// MARK: Playback

/// One video's player: streams from its grant, asks again quietly when the
/// grant runs out or the server forgets it, and resumes where it was.
@MainActor
@Observable
final class VideoPlayback {
    enum Phase: Equatable {
        case loading
        case ready
        /// Removed from Muxscope: it never comes back.
        case gone(String)
        case failed(String)
    }

    let blob: Blob
    @ObservationIgnored let player = AVPlayer()
    private(set) var phase: Phase = .loading
    /// Seconds.
    private(set) var time: Double = 0
    private(set) var duration: Double
    private(set) var playing = false
    private(set) var rate: Float = 1
    var muted = false {
        didSet { player.isMuted = muted }
    }
    /// Frames per second, once the video is loaded.
    private(set) var fps: Double = 30
    private(set) var asset: AVURLAsset?

    @ObservationIgnored private weak var model: AppModel?
    @ObservationIgnored private var observer: Any?
    @ObservationIgnored private var refresh: Task<Void, Never>?
    @ObservationIgnored private var status: NSKeyValueObservation?
    @ObservationIgnored private var waiting: NSKeyValueObservation?
    @ObservationIgnored private var ended: NSObjectProtocol?
    @ObservationIgnored private var retries = 0
    @ObservationIgnored private var loading: Task<Void, Never>?
    /// One more each stop: a load begun before a stop never lands after it.
    @ObservationIgnored private var generation = 0
    /// The URL it streams from, while it isn't playing a kept copy.
    @ObservationIgnored private(set) var streaming: URL?
    /// Playing a kept copy, which the cache then keeps.
    @ObservationIgnored private var playsCopy = false
    /// Whether a load gives the player its item, or only reads the asset until it plays.
    @ObservationIgnored private var wantsItem = false
    /// How many times it asked for its video: tests read it.
    @ObservationIgnored private(set) var loads = 0
    /// Held while the owner drags the scrubber, so the time doesn't jump back.
    @ObservationIgnored var scrubbing = false
    /// A seek asked before the item could take one, the latest only: a
    /// seek before an item is ready is refused by the player.
    @ObservationIgnored private(set) var pendingSeek: (seconds: Double, exact: Bool)?

    private var ready: Bool { player.currentItem?.status == .readyToPlay }

    init(blob: Blob, muted: Bool = false) {
        self.blob = blob
        self.duration = Double(blob.durationMs ?? 0) / 1000
        self.muted = muted
        player.isMuted = muted
        player.actionAtItemEnd = .pause
    }

    /// Watches the time of the item just set: an observer added before there
    /// was one does not fire everywhere.
    private func observe() {
        if let observer { player.removeTimeObserver(observer) }
        observer = player.addPeriodicTimeObserver(forInterval: CMTime(value: 1, timescale: 30), queue: .main) { [weak self] time in
            MainActor.assumeIsolated { self?.tick(time) }
        }
    }

    /// Lets go of the player when its view goes.
    /// Lets go of the item, its observers, and its refresh; `start` loads it again.
    func stop() {
        generation += 1
        loading = nil
        refresh?.cancel()
        refresh = nil
        player.pause()
        playing = false
        SoundFocus.release(self)
        if let ended { NotificationCenter.default.removeObserver(ended) }
        ended = nil
        if let observer { player.removeTimeObserver(observer) }
        observer = nil
        status = nil
        waiting = nil
        if streaming != nil, model?.videoCache.isHeld(blob.id) == true { model?.videoCache.hold(blob.id, false) }
        pendingSeek = nil
        player.replaceCurrentItem(with: nil)
        asset = nil
        streaming = nil
        if playsCopy { model?.videoCache.closed(blob.id) }
        playsCopy = false
        wantsItem = false
        phase = .loading
    }

    var durationMs: Int { Int((duration * 1000).rounded()) }
    var timeMs: Int { Int((time * 1000).rounded()) }

    /// Loads the video and, with `play`, starts it at `at` seconds. Without
    /// `item` only its asset loads, for frames: the player gets its item when it plays.
    func start(model: AppModel, at: Double = 0, play: Bool = false, item: Bool = true) async {
        self.model = model
        if item { wantsItem = true }
        // Loaded, or loading for someone else (an inline tile just tapped): join it, never ask again.
        if asset == nil, let loading {
            await loading.value
        }
        guard asset == nil else {
            if play { self.play() }
            return
        }
        // Asked to play: said now, so a sound started while the URL comes pauses
        // this one, and it doesn't start over it when the URL arrives.
        if play { self.play() }
        let task = Task { await load(at: at, play: play, fresh: false) }
        loading = task
        await task.value
        loading = nil
    }

    /// The owner's Try Again: a fresh start, whatever failed before.
    func retry(model: AppModel) async {
        let at = time
        let wasPlaying = playing
        stop()
        retries = 0
        await start(model: model, at: at, play: wasPlaying)
    }

    private func load(at: Double, play: Bool, fresh: Bool) async {
        loads += 1
        let generation = self.generation
        guard let model else { return }
        // Kept whole on this device: no request, no stream.
        if !fresh, let file = model.videoCache.file(blob) {
            if streaming != nil, model.videoCache.isHeld(blob.id) { model.videoCache.hold(blob.id, false) }
            streaming = nil
            if !playsCopy { model.videoCache.opened(blob.id) }
            playsCopy = true
            open(AVURLAsset(url: file), at: at, play: play)
            return
        }
        let grant = await model.media(blob.id, fresh: fresh)
        guard generation == self.generation else { return }
        switch grant {
        case .gone(let message):
            phase = .gone(message)
            player.replaceCurrentItem(with: nil)
            return
        case .refused(let message):
            if phase == .loading || asset == nil { phase = .failed(message) }
            return
        case .url(let url, let expires):
            streaming = url
            open(AVURLAsset(url: url), at: at, play: play)
            scheduleRefresh(expires)
        }
    }

    /// Played: kept whole for next time, downloaded beside the stream. A
    /// player already open goes on streaming; the next one plays the copy.
    private func keepCopy() {
        guard playing, let streaming, let model else { return }
        let id = blob.id
        model.videoCache.keep(blob, from: streaming) { [weak model] in await model?.media(id, fresh: true).url }
    }

    /// Whether the stream is short of data: the copy's download waits meanwhile.
    private func starving(_ waiting: Bool) {
        guard streaming != nil, let model else { return }
        if waiting != model.videoCache.isHeld(blob.id) { model.videoCache.hold(blob.id, waiting) }
    }

    private func open(_ asset: AVURLAsset, at: Double, play: Bool) {
        self.asset = asset
        // Asked to play before its URL came.
        keepCopy()
        // Plays only if it still means to: another sound may have paused it meanwhile.
        if wantsItem || playing || player.currentItem != nil {
            attach(asset, at: at)
        } else {
            time = at
        }
        if playing { self.play() }
        Task { [weak self] in
            if let seconds = try? await asset.load(.duration).seconds, seconds.isFinite, seconds > 0 {
                self?.duration = seconds
            }
            if let track = try? await asset.loadTracks(withMediaType: .video).first,
                let rate = try? await track.load(.nominalFrameRate), rate > 0
            {
                self?.fps = Double(rate)
            }
        }
    }

    /// Gives the player an item over the asset, at `at` seconds.
    private func attach(_ asset: AVURLAsset, at: Double) {
        wantsItem = true
        let item = AVPlayerItem(asset: asset)
        watch(item)
        player.replaceCurrentItem(with: item)
        observe()
        awaitReady(item)
        if at > 0 { seek(to: at, exact: true) }
    }

    private func watch(_ item: AVPlayerItem) {
        waiting = player.observe(\.timeControlStatus, options: [.new]) { [weak self] player, _ in
            let waiting = player.timeControlStatus == .waitingToPlayAtSpecifiedRate
            Task { @MainActor in self?.starving(waiting) }
        }
        status = item.observe(\.status, options: [.new]) { [weak self] item, _ in
            let failed = item.status == .failed
            let ready = item.status == .readyToPlay
            Task { @MainActor in
                guard let self, self.player.currentItem === item else { return }
                if ready {
                    self.phase = .ready
                    self.retries = 0
                } else if failed {
                    await self.recover()
                }
            }
        }
        if let ended { NotificationCenter.default.removeObserver(ended) }
        ended = NotificationCenter.default.addObserver(forName: AVPlayerItem.didPlayToEndTimeNotification, object: item, queue: .main) {
            [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.playing = false
                SoundFocus.release(self)
            }
        }
    }

    /// Marks the item ready, and starts it if the owner asked to play, once
    /// it can: a paused player's time observer is quiet until then.
    private func awaitReady(_ item: AVPlayerItem) {
        Task { [weak self] in
            for _ in 0..<600 {
                guard let self, self.player.currentItem === item else { return }
                switch item.status {
                case .readyToPlay:
                    self.becameReady()
                    return
                case .failed:
                    await self.recover()
                    return
                default:
                    try? await Task.sleep(nanoseconds: 100_000_000)
                }
            }
        }
    }

    /// The item can take seeks and play: the seek asked meanwhile, then play if asked.
    private func becameReady() {
        if phase == .loading { phase = .ready }
        retries = 0
        if let pending = pendingSeek {
            pendingSeek = nil
            let tolerance = pending.exact ? CMTime.zero : CMTime(seconds: 0.25, preferredTimescale: 600)
            player.seek(to: VideoFrames.time(pending.seconds), toleranceBefore: tolerance, toleranceAfter: tolerance) { _ in }
        }
        if playing, !atEnd {
            player.play()
            if rate != 1 { player.rate = rate }
        }
    }

    /// A refused or expired URL: ask again quietly and go on where it was.
    private func recover() async {
        guard retries < 3 else {
            phase = .failed("This video can't be played right now.")
            return
        }
        retries += 1
        let resume = time
        let wasPlaying = playing
        // A kept copy that won't play goes; the stream takes over.
        if streaming == nil, asset?.url.isFileURL == true { model?.videoCache.drop(blob.id) }
        model?.dropGrant(blob.id)
        await load(at: resume, play: wasPlaying, fresh: true)
    }

    private func scheduleRefresh(_ expires: Date) {
        refresh?.cancel()
        let wait = max(1, expires.timeIntervalSinceNow - AppModel.mediaMargin)
        refresh = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(wait * 1_000_000_000))
            guard !Task.isCancelled, let self else { return }
            await self.load(at: self.time, play: self.playing, fresh: true)
        }
    }

    private func tick(_: CMTime) {
        // The player's own time: the observer's argument is not always it.
        let now = player.currentTime().seconds
        // Until a waiting seek lands, the time is where it goes.
        if !scrubbing, pendingSeek == nil, now.isFinite { self.time = now }
        if phase == .loading, ready { becameReady() }
        if playing, atEnd, player.timeControlStatus == .paused { playing = false }
        // Playing is the owner's intent: a player asked before it was ready starts once it is.
        if playing, player.timeControlStatus == .paused, player.currentItem?.status == .readyToPlay, !atEnd {
            player.play()
            if rate != 1 { player.rate = rate }
        }
        if player.currentItem?.status == .failed, phase != .loading { Task { await recover() } }
    }

    private var atEnd: Bool { duration > 0 && time >= duration - 0.05 }

    func play() {
        // Gone: nothing to play, and nothing else should pause for it.
        if case .gone = phase { return }
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .moviePlayback)
        if atEnd { seek(to: 0, exact: true) }
        // Loaded for its frames only: the item comes now.
        if player.currentItem == nil, let asset { attach(asset, at: time) }
        playing = true
        SoundFocus.claim(self) { [weak self] in self?.pause() }
        keepCopy()
        // Until the item is ready, the next tick starts it.
        guard player.currentItem?.status == .readyToPlay else { return }
        player.play()
        if rate != 1 { player.rate = rate }
    }

    func pause() {
        player.pause()
        playing = false
        SoundFocus.release(self)
    }

    func toggle() { playing ? pause() : play() }

    func setRate(_ rate: Float) {
        self.rate = rate
        if playing { player.rate = rate }
    }

    /// Seeks to seconds; `exact` lands on that frame, else the nearest key frame
    /// while dragging.
    func seek(to seconds: Double, exact: Bool) {
        let target = min(max(0, seconds), duration > 0 ? duration : seconds)
        time = target
        guard ready else {
            pendingSeek = (target, exact)
            return
        }
        pendingSeek = nil
        let cm = VideoFrames.time(target)
        let tolerance = exact ? CMTime.zero : CMTime(seconds: 0.25, preferredTimescale: 600)
        player.seek(to: cm, toleranceBefore: tolerance, toleranceAfter: tolerance) { _ in }
    }

    /// One frame forward or back, paused.
    func step(_ frames: Int) {
        pause()
        if ready, let item = player.currentItem, frames > 0 ? item.canStepForward : item.canStepBackward {
            item.step(byCount: frames)
            Task { [weak self] in
                try? await Task.sleep(nanoseconds: 80_000_000)
                guard let self else { return }
                let now = self.player.currentTime().seconds
                if now.isFinite { self.time = now }
            }
        } else {
            seek(to: time + Double(frames) / fps, exact: true)
        }
    }
}

/// The marks editor's playing. It plays the video shown from where the
/// owner stands, and pauses on the frame showing, read exactly before
/// anything marks it: a mark lands on the picture the owner sees.
@MainActor
@Observable
final class EditorPlayer {
    /// Playing here, until a pause has landed on its frame.
    private(set) var live = false
    /// Pausing: the frame shown is being read.
    private(set) var settling = false
    /// The owner turned the sound off; else it plays with sound, as in the chat.
    var soundOff = false
    @ObservationIgnored private var landing: Task<Void, Never>?

    /// Moving: the player's picture shows and the time follows it.
    var playing: Bool { live && !settling }

    /// Plays from `time`, or from the start once on the last frame.
    @discardableResult
    func play(_ playback: VideoPlayback, from time: Double) -> Bool {
        guard playback.asset != nil, !settling else { return false }
        let start = VideoFrames.playStart(time, duration: playback.duration, durationMs: playback.blob.durationMs, fps: playback.fps)
        // Already there: no seek. With no item yet, the item comes at the
        // player's last place, so it always goes where the owner stands.
        let at = playback.player.currentItem == nil ? nil : playback.player.currentTime().seconds
        if let at, at.isFinite, abs(at - start) <= 0.5 / max(playback.fps, 1) {} else { playback.seek(to: start, exact: true) }
        live = true
        playback.muted = soundOff
        playback.play()
        return true
    }

    func toggleSound(_ playback: VideoPlayback) {
        soundOff.toggle()
        playback.muted = soundOff
    }

    /// Where a paused player stands: the start of the frame showing.
    static func standing(_ playback: VideoPlayback) -> Double {
        // Until the item can take it, a seek only waits: the player's own clock still reads 0.
        let ready = playback.player.currentItem?.status == .readyToPlay
        let now = playback.pendingSeek?.seconds ?? (ready ? playback.player.currentTime().seconds : playback.time)
        return VideoFrames.paused(
            at: now.isFinite ? now : playback.time, duration: playback.duration, durationMs: playback.blob.durationMs, fps: playback.fps)
    }

    /// Pauses on the frame showing and hands its time to `land`, which reads
    /// that frame; done once it has. A second pause meanwhile waits for the first.
    func pause(_ playback: VideoPlayback, land: @escaping @MainActor (Double) async -> Void) async {
        if let landing { return await landing.value }
        guard live else { return }
        let task = Task { @MainActor in
            playback.pause()
            await land(Self.standing(playback))
        }
        landing = task
        settling = true
        await task.value
        if landing == task {
            landing = nil
            settling = false
            live = false
        }
    }

    /// Pauses at once where it stands, for what sets the time itself: a
    /// scrub, a jump, another video, or leaving. The time it stood at, if it played.
    @discardableResult
    func stop(_ playback: VideoPlayback?) -> Double? {
        guard live else { return nil }
        landing?.cancel()
        landing = nil
        settling = false
        live = false
        guard let playback else { return nil }
        playback.pause()
        return Self.standing(playback)
    }
}

// MARK: Subtitles

/// A video's timed text tracks: each loaded once through `media` (kept on
/// disk by its ID, which names its content) and parsed, and which track the
/// owner turned on for each video, kept on this device. Off unless chosen:
/// these videos burn their captions in.
@MainActor
@Observable
final class SubtitleStore {
    private(set) var cues: [String: [Cue]] = [:]
    private(set) var choices: [String: String]
    @ObservationIgnored private var loading: [String: Task<[Cue]?, Never>] = [:]
    @ObservationIgnored let directory: URL
    @ObservationIgnored private let defaults: UserDefaults
    static let choicesKey = "captionChoices"

    init(
        directory: URL = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("subtitles", isDirectory: true),
        defaults: UserDefaults = .standard
    ) {
        self.directory = directory
        self.defaults = defaults
        choices = defaults.dictionary(forKey: Self.choicesKey) as? [String: String] ?? [:]
    }

    /// The track shown over `video`, if the owner turned one on and it is still kept.
    func chosen(_ video: Blob) -> Subtitle? {
        guard let id = choices[video.id] else { return nil }
        return video.tracks.first { $0.id == id }
    }

    /// Turns a track on for a video, or off with nil; kept on this device.
    func choose(_ track: Subtitle?, for video: Blob) {
        choices[video.id] = track?.id
        defaults.set(choices, forKey: Self.choicesKey)
    }

    /// The track's cues, loaded once.
    func load(_ track: Subtitle, model: AppModel) async -> [Cue]? {
        if let hit = cues[track.id] { return hit }
        if let task = loading[track.id] { return await task.value }
        let file = directory.appendingPathComponent("\(track.id).vtt")
        // Read and parsed off the main thread: a track may be a megabyte.
        let parse = { (data: Data?) async -> [Cue]? in
            guard let data else { return nil }
            return await Task.detached(priority: .userInitiated) { String(data: data, encoding: .utf8).flatMap(WebVTT.parse) }.value
        }
        let task = Task { () -> [Cue]? in
            let kept = await Task.detached(priority: .userInitiated) { try? Data(contentsOf: file) }.value
            if let parsed = await parse(kept) { return parsed }
            for fresh in [false, true] {
                guard let url = await model.media(track.id, fresh: fresh).url else { return nil }
                let data: Data? =
                    url.isFileURL
                    ? await Task.detached { try? Data(contentsOf: url) }.value : try? await URLSession.shared.data(from: url).0
                guard let data, let parsed = await parse(data) else {
                    model.dropGrant(track.id)
                    continue
                }
                try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
                try? data.write(to: file, options: .atomic)
                return parsed
            }
            return nil
        }
        loading[track.id] = task
        let result = await task.value
        loading[track.id] = nil
        if let result { cues[track.id] = result }
        return result
    }

    func clear() {
        cues = [:]
        choices = [:]
        defaults.removeObject(forKey: Self.choicesKey)
        try? FileManager.default.removeItem(at: directory)
    }
}

// MARK: Kept videos

/// Whole copies of the videos the owner played, one per blob under Caches,
/// named by blob: a blob names its content, so a copy is never stale. A
/// download begins when a video plays, never just because it was shown,
/// goes to a part file beside the copy, and is kept only once whole. A cut
/// download goes on by range from what it has, with a new URL after a
/// failure; one that keeps failing stops, and the next play goes on from
/// its part. It waits while the video's own stream is short of data. At
/// most `VideoKeeping.cap` is kept, the least recently used going first;
/// iOS may also purge Caches.
@MainActor
final class VideoCache {
    /// Adds the bytes `url` serves to `part`, from its length on (from the
    /// start when the server sends the whole file), until the answer ends.
    typealias Fetch = @Sendable (_ url: URL, _ part: URL) async throws -> Void
    /// A new URL for a blob after a failed try.
    typealias Refresh = @MainActor () async -> URL?

    let directory: URL
    let cap: Int64
    private let fetch: Fetch
    private var downloads: [String: Task<URL?, Never>] = [:]
    /// Which download of a blob is current, so a finished one forgets only itself.
    private var downloadTokens: [String: UUID] = [:]
    /// Downloads begun, by blob: tests read it.
    private(set) var fetches: [String: Int] = [:]
    /// Copies open in a player, by blob, with how many: never evicted.
    private var playing: [String: Int] = [:]
    /// Blobs whose stream is short of data: their downloads wait.
    private var held: Set<String> = []
    /// The try under way for each download, cancelled when it is held.
    private var tries: [String: Task<Void, Error>] = [:]
    /// Seconds between checks while held, and the backoff's unit: tests shorten them.
    var pause: Double = 0.5
    var backoffUnit: Double = 1

    func opened(_ id: String) { playing[id, default: 0] += 1 }

    func closed(_ id: String) {
        playing[id] = (playing[id] ?? 1) > 1 ? playing[id]! - 1 : nil
    }

    /// Holds a blob's download while its stream waits for data, so the
    /// player gets the link; lets it go on once the player plays again.
    func hold(_ id: String, _ on: Bool) {
        if on {
            if held.insert(id).inserted { tries[id]?.cancel() }
        } else {
            held.remove(id)
        }
    }

    func isHeld(_ id: String) -> Bool { held.contains(id) }

    nonisolated static var standard: URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("videos", isDirectory: true)
    }

    init(directory: URL = VideoCache.standard, cap: Int64 = VideoKeeping.cap, fetch: @escaping Fetch = VideoCache.download) {
        self.directory = directory
        self.cap = cap
        self.fetch = fetch
    }

    nonisolated static func download(_ url: URL, into part: URL) async throws {
        if !FileManager.default.fileExists(atPath: part.path) {
            FileManager.default.createFile(atPath: part.path, contents: nil)
        }
        let handle = try FileHandle(forWritingTo: part)
        defer { try? handle.close() }
        if url.isFileURL {
            try handle.truncate(atOffset: 0)
            try handle.write(contentsOf: Data(contentsOf: url))
            return
        }
        let offset = try handle.seekToEnd()
        var request = URLRequest(url: url)
        request.setValue("bytes=\(offset)-", forHTTPHeaderField: "Range")
        request.cachePolicy = .reloadIgnoringLocalCacheData
        let receiver = PartReceiver(handle: handle, offset: Int64(offset))
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 60
        let session = URLSession(configuration: configuration, delegate: receiver, delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let task = session.dataTask(with: request)
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                receiver.onFinish { continuation.resume(with: $0) }
                task.resume()
            }
        } onCancel: {
            task.cancel()
        }
    }

    private func folder(_ id: String) -> URL { directory.appendingPathComponent(id, isDirectory: true) }

    /// Its copy's place, named as the video was, for Share and Save to Photos.
    func target(_ blob: Blob) -> URL {
        let ext = Self.fileExtension(blob)
        let base = (blob.fileName.map { ($0 as NSString).deletingPathExtension } ?? blob.id).replacingOccurrences(of: "/", with: "-")
        return folder(blob.id).appendingPathComponent("\(base.isEmpty ? blob.id : base).\(ext)")
    }

    /// Named so AVFoundation knows the format.
    static func fileExtension(_ blob: Blob) -> String {
        switch blob.mime {
        case "video/quicktime": "mov"
        case "audio/mp4", "audio/m4a", "audio/x-m4a": "m4a"
        case "audio/mpeg", "audio/mp3": "mp3"
        case "audio/wav", "audio/x-wav", "audio/wave": "wav"
        case "audio/flac", "audio/x-flac": "flac"
        default: blob.mime.hasPrefix("audio/") ? ((blob.fileName as NSString?)?.pathExtension.lowercased() ?? "m4a") : "mp4"
        }
    }

    /// The whole copy, if this device has it; marked as just used.
    func file(_ blob: Blob) -> URL? {
        let url = target(blob)
        guard let size = (try? FileManager.default.attributesOfItem(atPath: url.path))?[.size] as? NSNumber,
            VideoKeeping.whole(bytes: size.int64Value, size: blob.size)
        else { return nil }
        try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: url.path)
        return url
    }

    /// The download under way for a blob, if any.
    func downloading(_ id: String) -> Task<URL?, Never>? { downloads[id] }

    /// Its part file, where a download grows until it is whole.
    func part(_ blob: Blob) -> URL {
        let target = target(blob)
        return target.deletingLastPathComponent().appendingPathComponent(".\(target.lastPathComponent).part")
    }

    private static func length(_ url: URL) -> Int64? {
        ((try? FileManager.default.attributesOfItem(atPath: url.path))?[.size] as? NSNumber)?.int64Value
    }

    /// Downloads the whole video once, in the background, from the URL it
    /// streams from, asking `refresh` for a new one after a failed try; one
    /// download per blob. The copy, once kept.
    @discardableResult
    func keep(_ blob: Blob, from url: URL, refresh: Refresh? = nil) -> Task<URL?, Never> {
        if let download = downloads[blob.id] { return download }
        if let file = file(blob) { return Task { file } }
        fetches[blob.id, default: 0] += 1
        let target = target(blob)
        let part = part(blob)
        let generation = generation
        let work: @MainActor () async -> URL? = { [weak self] in
            guard let self else { return nil }
            var url = url
            var failures = 0
            try? FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
            while true {
                // Cleared while it downloaded (a reset): nothing is kept.
                guard generation == self.generation, !Task.isCancelled else { return nil }
                let had = Self.length(part) ?? 0
                if VideoKeeping.whole(bytes: had, size: blob.size) { break }
                // Longer than the blob: not its bytes.
                if had > Int64(blob.size) { try? FileManager.default.removeItem(at: part) }
                if self.held.contains(blob.id) {
                    try? await Task.sleep(nanoseconds: UInt64(self.pause * 1e9))
                    continue
                }
                let fetch = self.fetch
                let attempt = Task.detached { try await fetch(url, part) }
                self.tries[blob.id] = attempt
                let result = await attempt.result
                self.tries[blob.id] = nil
                let grew = (Self.length(part) ?? 0) > had
                if case .success = result, VideoKeeping.whole(bytes: Self.length(part) ?? 0, size: blob.size) { break }
                // Held for the player: no failure, it goes on once let go.
                if self.held.contains(blob.id) { continue }
                failures = grew ? 1 : failures + 1
                guard failures < VideoKeeping.tries else { return nil }
                try? await Task.sleep(nanoseconds: UInt64(VideoKeeping.backoff(failures) * self.backoffUnit * 1e9))
                guard generation == self.generation else { return nil }
                if let fresh = await refresh?() { url = fresh }
            }
            guard generation == self.generation else { return nil }
            do {
                try? FileManager.default.removeItem(at: target)
                try FileManager.default.moveItem(at: part, to: target)
            } catch {
                try? FileManager.default.removeItem(at: part)
                return nil
            }
            self.trim(keeping: blob.id)
            return target
        }
        // Forgotten before anyone awaiting it hears how it ended, so a keep right after a failed
        // one starts afresh; the token spares a newer download of the same blob.
        let token = UUID()
        let task = Task { [weak self] () -> URL? in
            let kept = await work()
            if self?.downloadTokens[blob.id] == token {
                self?.downloads[blob.id] = nil
                self?.downloadTokens[blob.id] = nil
            }
            return kept
        }
        downloads[blob.id] = task
        downloadTokens[blob.id] = token
        return task
    }

    /// Takes a file this device already has whole as a blob's copy, as the
    /// owner's own upload once Muxscope named it: moved, never downloaded.
    @discardableResult
    func adopt(_ blob: Blob, moving file: URL) -> URL? {
        let size = (try? FileManager.default.attributesOfItem(atPath: file.path))?[.size] as? NSNumber
        guard let size, VideoKeeping.whole(bytes: size.int64Value, size: blob.size) else { return nil }
        let target = target(blob)
        do {
            try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? FileManager.default.removeItem(at: target)
            try FileManager.default.moveItem(at: file, to: target)
        } catch {
            return nil
        }
        trim(keeping: blob.id)
        return target
    }

    /// A copy that won't play goes, so the next player streams.
    func drop(_ id: String) { try? FileManager.default.removeItem(at: folder(id)) }

    /// Drops the least recently used copies over the cap.
    func trim(keeping id: String) {
        let manager = FileManager.default
        guard let folders = try? manager.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil) else { return }
        var copies: [VideoKeeping.Copy] = []
        for folder in folders {
            let files = (try? manager.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
            var bytes: Int64 = 0
            var used = Date.distantPast
            for file in files {
                guard let attributes = try? manager.attributesOfItem(atPath: file.path) else { continue }
                bytes += (attributes[.size] as? NSNumber)?.int64Value ?? 0
                used = max(used, attributes[.modificationDate] as? Date ?? .distantPast)
            }
            copies.append(VideoKeeping.Copy(id: folder.lastPathComponent, bytes: bytes, used: used))
        }
        for id in VideoKeeping.evictions(copies, cap: cap, keep: Set(downloads.keys).union(playing.keys).union([id])) { drop(id) }
    }

    /// Lets go of every copy; a download still running keeps nothing.
    func clear() {
        generation += 1
        try? FileManager.default.removeItem(at: directory)
    }

    /// One more each clear: a download begun before it keeps nothing after.
    private var generation = 0
}

/// Writes a download's answer into its part file as it arrives, so a cut
/// leaves every byte that came.
private final class PartReceiver: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    private let handle: FileHandle
    private let offset: Int64
    private let lock = NSLock()
    private var failure: Error?
    private var finish: ((Result<Void, Error>) -> Void)?

    init(handle: FileHandle, offset: Int64) {
        self.handle = handle
        self.offset = offset
    }

    func urlSession(
        _ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
        completionHandler: @escaping (URLSession.ResponseDisposition) -> Void
    ) {
        let http = response as? HTTPURLResponse
        switch VideoKeeping.answer(status: http?.statusCode ?? 0, contentRange: http?.value(forHTTPHeaderField: "Content-Range"), offset: offset) {
        case .append:
            completionHandler(.allow)
        case .restart:
            do {
                try handle.truncate(atOffset: 0)
                completionHandler(.allow)
            } catch {
                fail(error)
                completionHandler(.cancel)
            }
        case .refused:
            fail(URLError(.badServerResponse))
            completionHandler(.cancel)
        }
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        do {
            try handle.write(contentsOf: data)
        } catch {
            fail(error)
            dataTask.cancel()
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        let finish = lock.withLock { () -> ((Result<Void, Error>) -> Void)? in
            defer { self.finish = nil }
            return self.finish
        }
        if let failure = lock.withLock({ self.failure }) ?? error {
            finish?(.failure(failure))
        } else {
            finish?(.success(()))
        }
    }

    func onFinish(_ finish: @escaping (Result<Void, Error>) -> Void) {
        lock.withLock { self.finish = finish }
    }

    private func fail(_ error: Error) {
        lock.withLock { if failure == nil { failure = error } }
    }
}

// MARK: Posters and frames

/// The viewer's players: the page shown and its neighbours have one. A player
/// handed over by an inline tile is used as it is, same item and time, and
/// handed back the same way: never stopped here, only paused when its page leaves.
@MainActor
@Observable
final class ViewerPlayers {
    private(set) var players: [String: VideoPlayback] = [:]
    @ObservationIgnored let adopted: VideoPlayback?

    init(adopted: VideoPlayback? = nil) {
        self.adopted = adopted
    }

    func keep(around id: String, in items: [MediaItem]) {
        let wanted = Set(MediaViewer.playerWindow(items, around: id))
        for (other, player) in players where !wanted.contains(other) {
            release(player)
            players[other] = nil
        }
        for item in items where wanted.contains(item.id) && players[item.id] == nil {
            if let adopted, adopted.blob.id == item.id {
                players[item.id] = adopted
            } else {
                players[item.id] = VideoPlayback(blob: item.blob)
            }
        }
        for (other, player) in players where other != id { player.pause() }
    }

    /// The viewer closing: its own players go; a handed-over one goes back as it is.
    func close() {
        for player in players.values where player !== adopted { player.stop() }
        players = [:]
    }

    private func release(_ player: VideoPlayback) {
        if player === adopted { player.pause() } else { player.stop() }
    }
}

/// Video frames made on the device: posters for tiles, filmstrips for
/// scrubbers, and exact frames for marks. Posters are kept on disk by blob,
/// whose ID names its content.
enum Posters {
    private static let memory: NSCache<NSString, UIImage> = {
        let cache = NSCache<NSString, UIImage>()
        cache.totalCostLimit = 48 * 1024 * 1024
        return cache
    }()
    /// Filmstrips by blob, read and written on the main thread only.
    @MainActor private static var strips: [String: [UIImage]] = [:]

    static var directory: URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("posters", isDirectory: true)
    }

    private static func file(_ blob: String) -> URL {
        let safe = String(blob.unicodeScalars.filter { CharacterSet.alphanumerics.contains($0) || $0 == "-" }.map(Character.init))
        return directory.appendingPathComponent("\(safe).jpg")
    }

    static func cached(_ blob: String) -> UIImage? {
        if let hit = memory.object(forKey: blob as NSString) { return hit }
        guard let image = UIImage(contentsOfFile: file(blob).path) else { return nil }
        memory.setObject(image, forKey: blob as NSString, cost: cost(image))
        return image
    }

    private static func cost(_ image: UIImage) -> Int { Int(image.size.width * image.size.height * image.scale * image.scale) * 4 }

    @MainActor
    static func poster(_ blob: Blob, model: AppModel) async -> UIImage? {
        if let hit = cached(blob.id) { return hit }
        guard let url = await model.videoURL(blob) else { return nil }
        let asset = AVURLAsset(url: url)
        guard let image = await frame(asset, at: 0, maxPixels: 900, exact: false) else { return nil }
        memory.setObject(image, forKey: blob.id as NSString, cost: cost(image))
        if let data = image.jpegData(compressionQuality: 0.8) {
            try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try? data.write(to: file(blob.id), options: .atomic)
        }
        return image
    }

    /// Every decode runs here, one at a time and never on the main thread:
    /// one decoder busy at a time keeps the device responsive.
    #if targetEnvironment(simulator)
        // The Linux simulator's decoder isn't safe beside a playing video on another thread.
        private static let decoder = DispatchQueue.main
    #else
        private static let decoder = DispatchQueue(label: "dev.gngeorgiev.muxscope.frames", qos: .userInitiated)
    #endif
    /// The generator is made, used, and let go on the decoder's queue only; a
    /// frame no one waits for any more (scrubbed past) is never decoded.
    private static let work = SerialWork(queue: decoder)

    /// The frame at `seconds`, at most `maxPixels` on its long side, oriented.
    static func frame(_ asset: AVAsset, at seconds: Double, maxPixels: CGFloat, exact: Bool) async -> UIImage? {
        nonisolated(unsafe) let asset = asset
        return await work.run { decode(asset, at: [seconds], maxPixels: maxPixels, exact: exact).first ?? nil }
    }

    /// The exact frame at `seconds`, else the nearest one just before it that
    /// can be read, with the time it is at.
    static func exactFrame(_ asset: AVAsset, at seconds: Double, fps: Double, maxPixels: CGFloat) async -> (image: UIImage, at: Double)? {
        for time in VideoFrames.attempts(seconds, fps: fps) {
            if Task.isCancelled { return nil }
            if let image = await frame(asset, at: time, maxPixels: maxPixels, exact: true) { return (image, time) }
        }
        return nil
    }

    /// Decodes on the decoder's queue; a frame that can't be read is nil.
    private static func decode(_ asset: AVAsset, at times: [Double], maxPixels: CGFloat, exact: Bool) -> [UIImage?] {
        let generator = generator(asset, maxPixels: maxPixels, exact: exact)
        return times.map { image(generator, at: $0) }
    }

    private static func generator(_ asset: AVAsset, maxPixels: CGFloat, exact: Bool) -> AVAssetImageGenerator {
        let generator = AVAssetImageGenerator(asset: asset)
        generator.appliesPreferredTrackTransform = true
        generator.maximumSize = CGSize(width: maxPixels, height: maxPixels)
        if exact {
            generator.requestedTimeToleranceBefore = .zero
            generator.requestedTimeToleranceAfter = .zero
        }
        return generator
    }

    private static func image(_ generator: AVAssetImageGenerator, at seconds: Double) -> UIImage? {
        let time = VideoFrames.time(max(0, seconds))
        guard let image = try? generator.copyCGImage(at: time, actualTime: nil), image.width > 0, image.height > 0 else {
            return nil
        }
        // Decoded once more from JPEG: a plain bitmap whatever the decoder handed back.
        return UIImage(cgImage: image).jpegData(compressionQuality: 0.92).flatMap(UIImage.init(data:))
    }

    struct ExactFrame: @unchecked Sendable {
        let image: UIImage
        /// Where it was read: the time asked, or a frame or a few before it.
        let at: Double
    }

    /// Exact frames at several times in one pass over one asset, each found
    /// as the editor finds it: the time asked, else up to three frames before.
    /// Without `fps`, the frames before step back a thirtieth of a second.
    static func exactFrames(_ asset: AVAsset, at times: [Double], fps: Double? = nil, maxPixels: CGFloat) async -> [ExactFrame?] {
        nonisolated(unsafe) let asset = asset
        return await work.run {
            let rate = fps ?? 30
            let tries = times.map { VideoFrames.attempts($0, fps: rate) }
            let generator = generator(asset, maxPixels: maxPixels, exact: true)
            return tries.map { attempts -> ExactFrame? in
                for time in attempts {
                    if let image = image(generator, at: time) { return ExactFrame(image: image, at: time) }
                }
                return nil
            }
        } ?? Array(repeating: nil, count: times.count)
    }

    /// An audio file's loudness in `buckets` peaks of 0...1, read from its
    /// kept copy on the decoder's queue; nil when it can't be read.
    static func waveform(_ url: URL, durationMs: Int, buckets: Int) async -> [Float]? {
        await waves.run { () -> [Float]? in
            let asset = AVURLAsset(url: url)
            guard let track = asset.tracks(withMediaType: .audio).first, let reader = try? AVAssetReader(asset: asset) else { return nil }
            let output = AVAssetReaderTrackOutput(
                track: track,
                outputSettings: [
                    AVFormatIDKey: kAudioFormatLinearPCM, AVLinearPCMBitDepthKey: 16, AVLinearPCMIsFloatKey: false,
                    AVLinearPCMIsBigEndianKey: false, AVNumberOfChannelsKey: 1,
                ])
            guard reader.canAdd(output) else { return nil }
            reader.add(output)
            guard reader.startReading() else { return nil }
            // Each sample folds into the bucket of its place in the sound as it is read:
            // nothing is kept but the peaks, and a long file lines up with its play head.
            var folder: PeakFolder?
            while let buffer = output.copyNextSampleBuffer(), let block = CMSampleBufferGetDataBuffer(buffer) {
                if folder == nil {
                    let rate = CMSampleBufferGetFormatDescription(buffer)
                        .flatMap { CMAudioFormatDescriptionGetStreamBasicDescription($0)?.pointee.mSampleRate } ?? 44_100
                    folder = PeakFolder(total: Int(Double(durationMs) / 1000 * rate), buckets: buckets)
                }
                let length = CMBlockBufferGetDataLength(block)
                var chunk = [Int16](repeating: 0, count: length / 2)
                chunk.withUnsafeMutableBytes { _ = CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: length, destination: $0.baseAddress!) }
                folder?.add(chunk)
            }
            return folder?.peaks
        } ?? nil
    }

    /// Waveforms read apart from frames, so posters and frames never wait behind a long sound.
    #if targetEnvironment(simulator)
        private static let waves = SerialWork(queue: DispatchQueue.main)
    #else
        private static let waves = SerialWork(queue: DispatchQueue(label: "dev.gngeorgiev.muxscope.waveforms", qos: .utility))
    #endif

    /// `count` frames spread over the video, for a scrubber.
    @MainActor
    static func strip(_ blob: String, asset: AVAsset, duration: Double, count: Int) async -> [UIImage] {
        if let hit = strips[blob], hit.count == count { return hit }
        guard duration > 0 else { return [] }
        nonisolated(unsafe) let asset = asset
        let times = (0..<count).map { duration * (Double($0) + 0.5) / Double(count) }
        let images: [UIImage] = await work.run { decode(asset, at: times, maxPixels: 160, exact: false).compactMap { $0 } } ?? []
        if images.count == count { strips[blob] = images }
        return images
    }

    @MainActor
    static func clear() {
        memory.removeAllObjects()
        strips = [:]
        try? FileManager.default.removeItem(at: directory)
    }
}

// MARK: Drawing marks

/// How marks look, wherever they are drawn: on the editor, on a sent reply,
/// and on the pictures sent to the agent. Highlights and numbers, never notes.
enum MarkDrawing {
    static let ink = UIColor.systemYellow
    static let selectedInk = UIColor.white

    /// Draws `marks` over `rect`, the picture's place in the context.
    static func draw(_ marks: [Mark], in rect: CGRect, context: CGContext, selected: String? = nil, scale: CGFloat = 1) {
        // A view not laid out yet has no room: nothing to draw, and no NaN to draw with.
        guard !marks.isEmpty, rect.width > 1, rect.height > 1, rect.width.isFinite, rect.height.isFinite,
            rect.minX.isFinite, rect.minY.isFinite
        else { return }
        let unit = max(rect.width, rect.height) / 400 * scale
        // A frame or segment mark with no place on the picture shows its number in the corner.
        var corner = CGPoint(x: rect.minX + max(14, 12 * unit), y: rect.minY + max(14, 12 * unit))
        for mark in marks where mark.region == nil {
            badge(mark.number, at: corner, unit: unit, color: mark.id == selected ? selectedInk : ink, context: context)
            corner.x += max(22, 18 * unit)
        }
        for mark in marks {
            guard let region = mark.region else { continue }
            let color = mark.id == selected ? selectedInk : ink
            switch region {
            case .rect(let box):
                let frame = CGRect(
                    x: rect.minX + box.x * rect.width, y: rect.minY + box.y * rect.height,
                    width: box.w * rect.width, height: box.h * rect.height)
                let path = UIBezierPath(roundedRect: frame, cornerRadius: 3 * unit)
                // A dark edge under the ink keeps it legible on any picture.
                let width = max(2, 2.5 * unit)
                UIColor.black.withAlphaComponent(0.45).setStroke()
                path.lineWidth = width + max(2, 2 * unit)
                path.stroke()
                color.setStroke()
                path.lineWidth = width
                path.stroke()
                badge(mark.number, at: CGPoint(x: frame.minX, y: frame.minY), unit: unit, color: color, context: context)
            case .stroke(let stroke):
                guard let first = stroke.points.first else { continue }
                let path = UIBezierPath()
                func point(_ p: MarkPoint) -> CGPoint { CGPoint(x: rect.minX + p.x * rect.width, y: rect.minY + p.y * rect.height) }
                path.move(to: point(first))
                for p in stroke.points.dropFirst() { path.addLine(to: point(p)) }
                path.lineWidth = max(3, stroke.width * rect.width)
                path.lineCapStyle = .round
                path.lineJoinStyle = .round
                context.saveGState()
                color.withAlphaComponent(0.45).setStroke()
                path.stroke()
                context.restoreGState()
                badge(mark.number, at: point(first), unit: unit, color: color, context: context)
            }
        }
    }

    static func badge(_ number: Int, at point: CGPoint, unit: CGFloat, color: UIColor, context: CGContext) {
        let size = max(18, 15 * unit)
        let circle = CGRect(x: point.x - size / 2, y: point.y - size / 2, width: size, height: size)
        UIColor.black.withAlphaComponent(0.45).setFill()
        UIBezierPath(ovalIn: circle.insetBy(dx: -max(1, unit), dy: -max(1, unit))).fill()
        color.setFill()
        UIBezierPath(ovalIn: circle).fill()
        let text = "\(number)" as NSString
        let font = UIFont.systemFont(ofSize: size * 0.62, weight: .bold)
        let attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: UIColor.black]
        let measured = text.size(withAttributes: attributes)
        text.draw(at: CGPoint(x: circle.midX - measured.width / 2, y: circle.midY - measured.height / 2), withAttributes: attributes)
    }

    /// The picture with its marks, at most `maxPixels` on its long side.
    static func render(_ image: UIImage, marks: [Mark], maxPixels: CGFloat = 2048) -> UIImage {
        let size = image.size
        let factor = min(1, maxPixels / max(size.width * image.scale, size.height * image.scale, 1))
        let target = CGSize(width: (size.width * image.scale * factor).rounded(), height: (size.height * image.scale * factor).rounded())
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        return UIGraphicsImageRenderer(size: target, format: format).image { context in
            image.draw(in: CGRect(origin: .zero, size: target))
            draw(marks, in: CGRect(origin: .zero, size: target), context: context.cgContext)
        }
    }

    /// As sent: a JPEG within the photo bounds.
    static func attachment(_ image: UIImage, marks: [Mark]) throws -> OutgoingAttachment {
        var picture = render(image, marks: marks)
        for quality in [0.85, 0.7, 0.55] as [CGFloat] {
            if let data = picture.jpegData(compressionQuality: quality), data.count <= 1_500_000 {
                return OutgoingAttachment(kind: .photo, mime: "image/jpeg", data: data, fileName: nil, duration: nil)
            }
        }
        picture = render(image, marks: marks, maxPixels: 1400)
        guard let data = picture.jpegData(compressionQuality: 0.7) else { throw MediaError.unreadable }
        return OutgoingAttachment(kind: .photo, mime: "image/jpeg", data: data, fileName: nil, duration: nil)
    }
}

/// A view that draws itself, hidden until it has room: nothing is drawn at zero size.
class DrawingView: UIView {
    override init(frame: CGRect) {
        super.init(frame: frame)
        isOpaque = false
        backgroundColor = .clear
        contentMode = .redraw
        isUserInteractionEnabled = false
        isHidden = frame.width < 1 || frame.height < 1
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        let empty = bounds.width < 1 || bounds.height < 1 || !bounds.width.isFinite || !bounds.height.isFinite
        if isHidden != empty { isHidden = empty }
    }
}

/// Peaks of a sound, and the strip images drawn from them.
/// Peaks gathered as a sound is read: each sample counts toward the bucket
/// of its place in the whole, `total` samples long.
struct PeakFolder {
    let total: Int
    let buckets: Int
    private var loudest: [Int]
    private var seen = 0

    init(total: Int, buckets: Int) {
        self.total = max(total, 1)
        self.buckets = max(buckets, 1)
        loudest = Array(repeating: 0, count: max(buckets, 1))
    }

    mutating func add(_ samples: [Int16]) {
        for sample in samples {
            let bucket = min(buckets - 1, seen * buckets / total)
            loudest[bucket] = max(loudest[bucket], abs(Int(sample)))
            seen += 1
        }
    }

    /// 0...1, scaled to the loudest.
    var peaks: [Float]? {
        guard seen > 0 else { return nil }
        let top = Float(loudest.max() ?? 0)
        return loudest.map { top > 0 ? Float($0) / top : 0 }
    }
}

enum SoundPeaks {
    /// Waveforms read this session, by blob: a blob names its content.
    @MainActor static var kept: [String: [Float]] = [:]

    /// A kept audio file's waveform, read once per blob.
    @MainActor
    static func waveform(_ blob: Blob, model: AppModel, buckets: Int = 240) async -> [Float]? {
        if let hit = kept[blob.id] { return hit }
        guard let file = model.videoCache.file(blob),
            let peaks = await Posters.waveform(file, durationMs: blob.durationMs ?? 0, buckets: buckets)
        else { return nil }
        reads += 1
        kept[blob.id] = peaks
        return peaks
    }

    /// Waveforms read from files: tests read it.
    @MainActor static var reads = 0

    /// The waveform drawn across `count` images, as the scrubber lays out frames.
    @MainActor
    static func slices(_ peaks: [Float], count: Int) -> [UIImage] {
        let size = CGSize(width: 40, height: 40)
        let per = max(1, peaks.count / count)
        return (0..<count).map { slice in
            let part = Array(peaks.dropFirst(slice * per).prefix(per))
            return UIGraphicsImageRenderer(size: size).image { context in
                UIColor(white: 0.12, alpha: 1).setFill()
                context.fill(CGRect(origin: .zero, size: size))
                UIColor(white: 1, alpha: 0.8).setFill()
                let step = size.width / CGFloat(max(part.count, 1))
                for (index, peak) in part.enumerated() {
                    let height = max(1, CGFloat(peak) * size.height * 0.9)
                    context.fill(CGRect(x: CGFloat(index) * step, y: (size.height - height) / 2, width: max(0.5, step - 0.5), height: height))
                }
            }
        }
    }
}

extension VideoFrames {
    /// Seconds as a media time, to the microsecond: frame times off a 1/600
    /// grid (29.97 fps) would otherwise round to just before their frame,
    /// which an exact read then answers with the frame before.
    static func time(_ seconds: Double) -> CMTime { CMTime(seconds: seconds, preferredTimescale: 1_000_000) }
}
