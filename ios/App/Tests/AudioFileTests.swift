import AVFoundation
import VendettaKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Vendetta

/// Agents' audio files: played through `media`, kept whole after the first
/// play, and one sound at a time with videos, voice notes and spoken replies.
@MainActor
final class AudioFileTests: XCTestCase {
    var directory: URL!
    var models: [AppModel] = []
    /// Its model's server, which counts the media requests this test made.
    let server = MockServer()
    let media = TestFiles.url("media")

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
    }

    func size(_ name: String) -> Int {
        ((try? FileManager.default.attributesOfItem(atPath: media.appendingPathComponent(name).path))?[.size] as? NSNumber)
            .map { Int($0.int64Value) } ?? 0
    }

    func online() async -> AppModel {
        let model = AppModel(
            factory: server,
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.videoCache = VideoCache(directory: directory.appendingPathComponent("videos"))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !(model.isOnline && model.synced) && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    /// The mock grants the intro's blob; an audio file plays under that id.
    func audio(_ name: String, mime: String) -> Blob {
        MockSocket.mediaURL = media.appendingPathComponent(name).absoluteString
        return Blob(id: "m-vid-intro", mime: mime, size: size(name), fileName: name, durationMs: 250)
    }

    func testAnAudioFilePlaysThroughMediaAndIsKeptForNextTime() async {
        let model = await online()
        let blob = audio("tiny.mp3", mime: "audio/mpeg")
        XCTAssertTrue(blob.isAudioFile)
        let first = VideoPlayback(blob: blob)
        await first.start(model: model, play: true)
        XCTAssertEqual(server.asked(blob.id), 1)
        XCTAssertTrue(first.playing)
        let kept = await model.videoCache.downloading(blob.id)?.value
        XCTAssertEqual(kept?.pathExtension, "mp3", "named so it decodes")
        first.stop()
        model.mediaGrants = [:]
        let second = VideoPlayback(blob: blob)
        await second.start(model: model, play: true)
        XCTAssertEqual(server.asked(blob.id), 1, "the second play asks for nothing")
        XCTAssertEqual(second.asset?.url, kept)
        second.stop()
    }

    func testOneSoundAtATime() async {
        let model = await online()
        let blob = audio("tiny.wav", mime: "audio/wav")
        let row = VideoPlayback(blob: blob)
        await row.start(model: model, play: true)
        XCTAssertTrue(row.playing)
        // A video starting pauses the audio file.
        let video = VideoPlayback(blob: Blob(id: "m-vid-portrait", mime: "video/mp4", size: 1, durationMs: 1000))
        video.play()
        XCTAssertFalse(row.playing)
        XCTAssertTrue(video.playing)
        // A voice note or spoken reply starting pauses the video.
        let voice = AudioPlayback()
        voice.toggle(id: "b-note", url: media.appendingPathComponent("tiny.wav"))
        XCTAssertEqual(voice.playing, "b-note")
        XCTAssertFalse(video.playing)
        // And the audio file starting again stops the voice note.
        row.play()
        XCTAssertTrue(row.playing)
        XCTAssertNil(voice.playing)
        // Going quiet lets go: the next one stops nothing it shouldn't.
        row.pause()
        video.play()
        XCTAssertTrue(video.playing)
        XCTAssertFalse(row.playing)
        video.stop()
        row.stop()
    }

    /// Review finding 10: a sample counts where it falls in the whole sound, however long.
    func testPeaksLineUpWithTheirPlaceInTheSound() throws {
        var folder = PeakFolder(total: 10_000, buckets: 10)
        // Read in uneven chunks: silence, then a burst in the last tenth.
        folder.add([Int16](repeating: 0, count: 4_321))
        folder.add([Int16](repeating: 0, count: 4_679))
        folder.add([Int16](repeating: 12_000, count: 1_000))
        let peaks = try XCTUnwrap(folder.peaks)
        XCTAssertEqual(peaks.count, 10)
        XCTAssertEqual(peaks[9], 1)
        XCTAssertEqual(peaks.prefix(9).max(), 0)
        // A file that runs a little long still ends in the last bucket.
        folder.add([4_000, 4_000])
        XCTAssertEqual(folder.peaks?.count, 10)
    }

    func testAWaveformIsReadOncePerBlob() async throws {
        let model = await online()
        let blob = audio("tiny.wav", mime: "audio/wav")
        let target = model.videoCache.target(blob)
        try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: media.appendingPathComponent("tiny.wav"), to: target)
        SoundPeaks.kept = [:]
        let reads = SoundPeaks.reads
        let first = await SoundPeaks.waveform(blob, model: model)
        XCTAssertEqual(first?.count, 240)
        let second = await SoundPeaks.waveform(blob, model: model)
        XCTAssertEqual(first, second)
        XCTAssertEqual(SoundPeaks.reads, reads + 1, "read from the file once")
    }

    /// Review finding 11: recording a spoken note pauses what plays, so it doesn't record it.
    func testRecordingPausesWhatPlays() async {
        let model = await online()
        let blob = audio("tiny.wav", mime: "audio/wav")
        let row = VideoPlayback(blob: blob)
        await row.start(model: model, play: true)
        XCTAssertTrue(row.playing)
        let recorder = VoiceRecorder()
        // The microphone's permission may never be answered here: the pause comes before it.
        Task { await recorder.start() }
        await Task.yield()
        XCTAssertFalse(row.playing, "paused as the microphone opens")
        _ = recorder.finish(cancel: true)
        row.play()
        XCTAssertTrue(row.playing)
        row.stop()
    }

    /// Review finding 14: a sound whose URL comes late doesn't start over one started meanwhile.
    func testASlowFirstPlayDoesNotStartOverTheNextSound() async {
        let model = await online()
        let blob = audio("tiny.wav", mime: "audio/wav")
        let first = VideoPlayback(blob: blob)
        let started = Task { await first.start(model: model, play: true) }
        await Task.yield()
        let second = VideoPlayback(blob: Blob(id: "m-vid-portrait", mime: "video/mp4", size: 1, durationMs: 1000))
        second.play()
        await started.value
        XCTAssertTrue(second.playing, "the later sound keeps playing")
        XCTAssertFalse(first.playing, "the earlier one stays paused")
        first.stop()
        second.stop()
    }

    func testAGoneSoundPausesNothing() async {
        let model = await online()
        MockSocket.mediaURL = nil
        let gone = VideoPlayback(blob: Blob(id: "m-vid-gone", mime: "video/mp4", size: 900_000, durationMs: 9000))
        await gone.start(model: model)
        guard case .gone = gone.phase else { return XCTFail("not gone: \(gone.phase)") }
        let other = VideoPlayback(blob: Blob(id: "m-vid-portrait", mime: "video/mp4", size: 1, durationMs: 1000))
        other.play()
        gone.play()
        XCTAssertFalse(gone.playing)
        XCTAssertTrue(other.playing)
        other.stop()
    }

    func testReadingAloudIsOneSoundAtATime() async {
        let model = await online()
        let blob = audio("tiny.wav", mime: "audio/wav")
        let row = VideoPlayback(blob: blob)
        await row.start(model: model, play: true)
        let speaker = Speaker()
        speaker.speak(id: "1", topic: nil, text: "Hello there")
        XCTAssertFalse(row.playing, "reading aloud pauses the sound")
        row.play()
        XCTAssertFalse(speaker.speaking, "and a sound stops the reading")
        row.stop()
    }

    func testTheFileExtensionFollowsTheFormat() {
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-a", mime: "audio/mp4", size: 1)), "m4a")
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-a", mime: "audio/mpeg", size: 1)), "mp3")
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-a", mime: "audio/wav", size: 1)), "wav")
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-a", mime: "audio/flac", size: 1)), "flac")
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-v", mime: "video/quicktime", size: 1)), "mov")
        XCTAssertEqual(VideoCache.fileExtension(Blob(id: "m-v", mime: "video/mp4", size: 1)), "mp4")
    }
}
