import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// Videos played are kept whole on the device, and played from there after.
@MainActor
final class VideoCacheTests: XCTestCase {
    var directory: URL!
    var source: URL!
    var size = 0
    var models: [AppModel] = []

    /// Counts downloads; `cut` keeps only part of each, as a dropped connection does.
    final class Fetcher: @unchecked Sendable {
        let lock = NSLock()
        private var count = 0
        var cut = false
        var fails = false
        /// Seconds each download takes.
        var slow: Double = 0
        var downloads: Int { lock.withLock { count } }

        func fetch(_ url: URL) async throws -> URL {
            lock.withLock { count += 1 }
            if slow > 0 { try? await Task.sleep(nanoseconds: UInt64(slow * 1e9)) }
            if fails { throw URLError(.networkConnectionLost) }
            let temp = FileManager.default.temporaryDirectory.appendingPathComponent("fetch-\(UUID().uuidString)")
            var data = try Data(contentsOf: url)
            if cut { data = data.prefix(data.count / 2) }
            try data.write(to: temp)
            return temp
        }
    }

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        source = TestFiles.url("media/tiny.mp4")
        size = ((try? FileManager.default.attributesOfItem(atPath: source.path))?[.size] as? NSNumber).map { Int($0.int64Value) } ?? 0
        MockSocket.mediaURL = source.absoluteString
        MockSocket.mediaAsks = [:]
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
    }

    var blob: Blob { Blob(id: "m-vid-intro", mime: "video/mp4", size: size, width: 160, height: 90, durationMs: 1000) }

    func online(_ fetcher: Fetcher, cap: Int64 = VideoKeeping.cap) async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.videoCache = VideoCache(directory: directory.appendingPathComponent("videos"), cap: cap, fetch: { try await fetcher.fetch($0) })
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !model.isOnline && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    /// Every file left under the cache, temporary ones included.
    func files() -> [String] {
        let videos = directory.appendingPathComponent("videos")
        guard let walk = FileManager.default.enumerator(at: videos, includingPropertiesForKeys: [.isRegularFileKey]) else { return [] }
        return walk.compactMap { $0 as? URL }.filter { (try? $0.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true }.map(\.lastPathComponent)
    }

    func testASecondPlayAsksForNothingAndFetchesNothing() async {
        XCTAssertGreaterThan(size, 0)
        let fetcher = Fetcher()
        let model = await online(fetcher)
        let first = VideoPlayback(blob: blob)
        await first.start(model: model, play: true)
        XCTAssertEqual(MockSocket.mediaAsks[blob.id], 1)
        XCTAssertEqual(first.asset?.url, source, "the first play streams")
        let kept = await model.videoCache.downloading(blob.id)?.value
        XCTAssertEqual(kept, model.videoCache.target(blob))
        XCTAssertEqual(fetcher.downloads, 1)
        first.stop()

        // Later, the grant long gone: a new player plays the copy.
        model.mediaGrants = [:]
        let second = VideoPlayback(blob: blob)
        await second.start(model: model, play: true)
        XCTAssertEqual(MockSocket.mediaAsks[blob.id], 1, "no media request")
        XCTAssertEqual(fetcher.downloads, 1, "no download")
        XCTAssertEqual(second.asset?.url, model.videoCache.target(blob))
        XCTAssertNotNil(second.player.currentItem)
        XCTAssertNil(model.videoCache.downloading(blob.id))
        // Posters, frames and marked frames read the same copy.
        let url = await model.videoURL(blob)
        XCTAssertEqual(url, model.videoCache.target(blob))
        XCTAssertEqual(MockSocket.mediaAsks[blob.id], 1)
        second.stop()
    }

    func testPlayPressedBeforeItsURLCameStillKeepsACopy() async {
        let fetcher = Fetcher()
        let model = await online(fetcher)
        let playback = VideoPlayback(blob: blob)
        playback.play()
        await playback.start(model: model)
        let kept = await model.videoCache.downloading(blob.id)?.value
        XCTAssertEqual(kept, model.videoCache.target(blob))
        XCTAssertEqual(fetcher.downloads, 1)
        playback.stop()
    }

    func testAVideoShownButNotPlayedDownloadsNothing() async {
        let fetcher = Fetcher()
        let model = await online(fetcher)
        let shown = VideoPlayback(blob: blob)
        await shown.start(model: model)
        _ = await model.videoURL(blob)
        XCTAssertEqual(fetcher.downloads, 0)
        XCTAssertNil(model.videoCache.downloading(blob.id))
        shown.stop()
    }

    func testATruncatedDownloadLeavesNoCopyAndPlaybackStreams() async {
        let fetcher = Fetcher()
        fetcher.cut = true
        let model = await online(fetcher)
        let playback = VideoPlayback(blob: blob)
        await playback.start(model: model, play: true)
        let kept = await model.videoCache.downloading(blob.id)?.value
        XCTAssertNil(kept)
        XCTAssertNil(model.videoCache.file(blob))
        XCTAssertEqual(files(), [], "nothing left behind, no partial file")
        XCTAssertEqual(playback.asset?.url, source, "still streaming")
        XCTAssertNotNil(playback.player.currentItem)
        XCTAssertTrue(playback.playing)
        playback.stop()

        // A failed one too.
        fetcher.cut = false
        fetcher.fails = true
        let again = await model.videoCache.keep(blob, from: source).value
        XCTAssertNil(again)
        XCTAssertEqual(files(), [])
    }

    func testOneDownloadPerBlob() async {
        let fetcher = Fetcher()
        let model = await online(fetcher)
        let one = model.videoCache.keep(blob, from: source)
        let two = model.videoCache.keep(blob, from: source)
        let (a, b) = (await one.value, await two.value)
        XCTAssertEqual(a, b)
        XCTAssertNotNil(a)
        XCTAssertEqual(fetcher.downloads, 1)
        _ = await model.videoCache.keep(blob, from: source).value
        XCTAssertEqual(fetcher.downloads, 1, "kept: nothing to download")
    }

    /// Review finding 12: a copy a player has open stays, however old.
    func testACopyInPlayIsNeverEvicted() async {
        let fetcher = Fetcher()
        let model = await online(fetcher, cap: Int64(size) * 3 / 2)
        var older = blob
        older.id = "m-vid-older"
        _ = await model.videoCache.keep(older, from: source).value
        let playing = VideoPlayback(blob: older)
        await playing.start(model: model, play: true)
        XCTAssertEqual(playing.asset?.url, model.videoCache.target(older), "plays the copy")
        try? await Task.sleep(nanoseconds: 1_100_000_000)
        _ = await model.videoCache.keep(blob, from: source).value
        XCTAssertNotNil(model.videoCache.file(older), "kept while it plays")
        playing.stop()
        // Once let go, it is the first to go.
        var third = blob
        third.id = "m-vid-third"
        _ = await model.videoCache.keep(third, from: source).value
        XCTAssertNil(model.videoCache.file(older))
    }

    /// Review finding 17: a clear while a download runs leaves nothing behind.
    func testAClearDuringADownloadKeepsNothing() async {
        let fetcher = Fetcher()
        fetcher.slow = 0.5
        let model = await online(fetcher)
        let download = model.videoCache.keep(blob, from: source)
        model.videoCache.clear()
        let kept = await download.value
        XCTAssertNil(kept)
        XCTAssertEqual(files(), [])
    }

    /// Review finding 17: offline, a copy on the device can still be read.
    func testOfflineAKeptCopyCanBeRead() async throws {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.videoCache = VideoCache(directory: directory.appendingPathComponent("videos"))
        XCTAssertFalse(model.isOnline)
        XCTAssertFalse(model.canRead(blob))
        let target = model.videoCache.target(blob)
        try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: source, to: target)
        XCTAssertTrue(model.canRead(blob))
    }

    /// Review finding 17: unpairing forgets caption choices and marked frames.
    func testUnpairingForgetsCaptionsAndFrames() async throws {
        let model = await online(Fetcher())
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "unpair-\(UUID().uuidString)"))
        model.subtitles = SubtitleStore(directory: directory.appendingPathComponent("subtitles"), defaults: defaults)
        let track = Subtitle(id: "m-t", fileName: "intro.narration.srt", role: .narration, label: "Narration", cues: 1)
        var video = blob
        video.subtitles = [track]
        model.subtitles.choose(track, for: video)
        MarkedFrames.store([(key: "m-v@0", image: UIGraphicsImageRenderer(size: CGSize(width: 2, height: 2)).image { _ in })])
        model.unpair()
        XCTAssertNil(defaults.dictionary(forKey: SubtitleStore.choicesKey))
        XCTAssertNil(SubtitleStore(directory: directory.appendingPathComponent("subtitles"), defaults: defaults).chosen(video))
        XCTAssertEqual(MarkedFrames.cached, 0)
    }

    func testTheLeastRecentlyUsedCopyGoesOverTheCap() async {
        let fetcher = Fetcher()
        // Room for one copy and a half.
        let model = await online(fetcher, cap: Int64(size) * 3 / 2)
        var older = blob
        older.id = "m-vid-older"
        _ = await model.videoCache.keep(older, from: source).value
        XCTAssertNotNil(model.videoCache.file(older))
        try? await Task.sleep(nanoseconds: 1_100_000_000)
        _ = await model.videoCache.keep(blob, from: source).value
        XCTAssertNotNil(model.videoCache.file(blob), "the one just kept stays")
        XCTAssertNil(model.videoCache.file(older), "the older one went")
    }
}
