import AVFoundation
import VendettaKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Vendetta

/// Full screen takes the inline tile's player as it is, and gives it back the same way.
@MainActor
final class VideoHandoverTests: XCTestCase {
    var directory: URL!
    /// The models a test made: their kept-copy downloads end with it.
    var models: [AppModel] = []
    /// Its model's server, which counts the media requests this test made.
    let server = MockServer()

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        // The repository's tiny video, one second of H.264.
        MockSocket.mediaURL = TestFiles.url("media/tiny.mp4").absoluteString
        MockSocket.mediaRequests = 0
    }

    override func tearDown() {
        for model in models { model.videoCache.clear() }
        models = []
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
    }

    func online() async -> AppModel {
        let model = AppModel(
            factory: server,
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        // Copies this test's players keep go with it, never into another test's.
        model.videoCache = VideoCache(directory: directory.appendingPathComponent("videos"))
        models.append(model)
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !(model.isOnline && model.synced) && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        return model
    }

    // As big as the video the mock streams for them, so the copy kept beside a
    // playing tile downloads whole once and never asks for a fresh URL.
    static let size = (try? FileManager.default.attributesOfItem(atPath: TestFiles.url("media/tiny.mp4").path))?[.size] as? Int ?? 0
    let intro = Blob(id: "m-vid-intro", mime: "video/mp4", size: VideoHandoverTests.size, width: 160, height: 90, durationMs: 1000)
    let portrait = Blob(id: "m-vid-portrait", mime: "video/mp4", size: VideoHandoverTests.size, width: 160, height: 90, durationMs: 1000)
    var items: [MediaItem] {
        [
            MediaItem(blob: intro, message: "1", topic: "t-media"),
            MediaItem(blob: Blob(id: "m-img-hero", mime: "image/png", size: 1), message: "2", topic: "t-media"),
            MediaItem(blob: portrait, message: "2", topic: "t-media"),
        ]
    }

    func testFullScreenAdoptsTheInlinePlayerAsItIs() async throws {
        let model = await online()
        // Playing in place.
        let tile = VideoPlayback(blob: intro)
        await tile.start(model: model, play: true)
        XCTAssertEqual(server.asked(intro.id), 1)
        let player = tile.player
        let item = try XCTUnwrap(player.currentItem)
        tile.seek(to: 0.5, exact: true)
        // Full screen: the page for it has the very same player.
        let viewer = ViewerPlayers(adopted: tile)
        viewer.keep(around: intro.id, in: items)
        XCTAssertTrue(viewer.players[intro.id] === tile)
        // The page starts it as a page does: nothing is loaded, asked for, or replaced.
        try await XCTUnwrap(viewer.players[intro.id]).start(model: model, at: 0.5, play: true)
        XCTAssertEqual(tile.loads, 1)
        XCTAssertEqual(server.asked(intro.id), 1, "no new media request for it")
        XCTAssertTrue(tile.player === player)
        XCTAssertTrue(player.currentItem === item)
        XCTAssertEqual(tile.time, 0.5, accuracy: 0.05)
        XCTAssertTrue(tile.playing)
        // Its page leaves: paused, kept whole for the tile.
        viewer.keep(around: portrait.id, in: items)
        XCTAssertNil(viewer.players[intro.id])
        XCTAssertTrue(player.currentItem === item)
        XCTAssertFalse(tile.playing)
        let neighbour = try XCTUnwrap(viewer.players[portrait.id])
        XCTAssertFalse(neighbour === tile)
        await neighbour.start(model: model)
        XCTAssertNotNil(neighbour.player.currentItem)
        // Back to it: the same player again, and the viewer's own player, out of reach, let go.
        viewer.keep(around: intro.id, in: items)
        XCTAssertTrue(viewer.players[intro.id] === tile)
        XCTAssertNil(viewer.players[portrait.id])
        XCTAssertNil(neighbour.player.currentItem)
        tile.play()
        // Closing hands it back still playing, as it is.
        viewer.close()
        XCTAssertTrue(viewer.players.isEmpty)
        XCTAssertTrue(tile.playing)
        XCTAssertTrue(tile.player === player)
        XCTAssertTrue(player.currentItem === item)
        XCTAssertEqual(tile.loads, 1)
        XCTAssertEqual(server.asked(intro.id), 1, "no new media request for it")
        // The copy kept beside it downloads once, from the same URL.
        XCTAssertEqual(model.videoCache.fetches[intro.id], 1)
    }

    func testExpandedWhileStillLoadingAsksOnce() async throws {
        let model = await online()
        let tile = VideoPlayback(blob: intro)
        // Tapped to play, then straight to full screen before the URL came.
        let tapped = Task { await tile.start(model: model, play: true) }
        await tile.start(model: model, at: 0, play: true)
        await tapped.value
        XCTAssertEqual(tile.loads, 1)
        XCTAssertEqual(server.asked(intro.id), 1)
    }

    func testAStopDuringALoadLeavesNothingBehind() async throws {
        let model = await online()
        let playback = VideoPlayback(blob: intro)
        let loading = Task { await playback.start(model: model, play: true) }
        // The page leaves while the URL is on its way.
        while playback.loads == 0 { await Task.yield() }
        XCTAssertNil(playback.asset, "still asking")
        playback.stop()
        await loading.value
        XCTAssertNil(playback.player.currentItem)
        XCTAssertNil(playback.asset)
    }

    func testAURLIsKeptUntilCloseToItsExpiry() async throws {
        let model = await online()
        let first = VideoPlayback(blob: intro)
        await first.start(model: model)
        // The viewer opening on a video the tile already streams asks for no new URL.
        let second = VideoPlayback(blob: intro)
        await second.start(model: model)
        XCTAssertEqual(server.asked(intro.id), 1)
        XCTAssertNotNil(second.asset)
    }
}
