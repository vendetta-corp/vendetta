import AVFoundation
import VendettaKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Vendetta

/// Captions: off by default, a track chosen per video and kept on the device,
/// its cues loaded through `media` and drawn at the play head.
@MainActor
final class CaptionTests: XCTestCase {
    var directory: URL!
    var models: [AppModel] = []
    /// Its model's server, which counts the media requests this test made.
    let server = MockServer()

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
    }

    let narration = Subtitle(id: "m-sub-narration", fileName: "intro.narration.srt", role: .narration, label: "Narration", cues: 3)
    let onscreen = Subtitle(id: "m-sub-onscreen", fileName: "intro.onscreen.vtt", role: .onscreen, label: "On-screen text", language: "en", cues: 3)
    var video: Blob {
        Blob(id: "m-vid-intro", mime: "video/mp4", size: 1, width: 160, height: 90, durationMs: 6000, subtitles: [narration, onscreen])
    }

    func online() async -> AppModel {
        let model = AppModel(
            factory: server,
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !(model.isOnline && model.synced) && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    func testCaptionsAreOffUntilATrackIsChosenAndTheChoiceStays() async throws {
        let model = await online()
        let track = directory.appendingPathComponent("narration.vtt")
        try WebVTTTestTrack.narration.write(to: track, atomically: true, encoding: .utf8)
        MockSocket.mediaURL = track.absoluteString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "captions-\(UUID().uuidString)"))
        let store = SubtitleStore(directory: directory.appendingPathComponent("subtitles"), defaults: defaults)
        model.subtitles = store

        // Off by default: nothing drawn, nothing asked for.
        XCTAssertNil(store.chosen(video))
        XCTAssertNil(CaptionOverlay.text(store, video: video, time: 1))
        XCTAssertNil(server.asked(narration.id))

        // Turned on: the track loads once through media, and its cue at the play head shows.
        store.choose(narration, for: video)
        let cues = await store.load(narration, model: model)
        XCTAssertEqual(cues?.count, 3)
        XCTAssertEqual(CaptionOverlay.text(store, video: video, time: 1), "Most people never drove one.")
        XCTAssertEqual(CaptionOverlay.text(store, video: video, time: 2.5), "Scroll the comments\non any post.")
        XCTAssertEqual(CaptionOverlay.text(store, video: video, time: 5), "Tom & Jerry <3")
        _ = await store.load(narration, model: model)
        XCTAssertEqual(server.asked(narration.id), 1)

        // The choice stays for that video on this device, and the copy on disk needs no request.
        let again = SubtitleStore(directory: directory.appendingPathComponent("subtitles"), defaults: defaults)
        XCTAssertEqual(again.chosen(video)?.id, narration.id)
        XCTAssertNil(again.chosen(Blob(id: "m-other", mime: "video/mp4", size: 1, subtitles: [narration])), "per video")
        _ = await again.load(narration, model: model)
        XCTAssertEqual(server.asked(narration.id), 1)

        // Off again.
        store.choose(nil, for: video)
        XCTAssertNil(CaptionOverlay.text(store, video: video, time: 1))
        // A gone track can't be chosen into view.
        store.choose(onscreen, for: video)
        var gone = video
        gone.subtitles?[1].cues = 0
        XCTAssertNil(store.chosen(gone))
    }
}

enum WebVTTTestTrack {
    static let narration = """
        WEBVTT

        1
        00:00:00.000 --> 00:00:02.000
        Most people never drove one.

        2
        00:00:02.000 --> 00:00:04.200
        Scroll the comments
        on any post.

        3
        00:00:04.200 --> 00:00:06.000
        Tom &amp; Jerry &lt;3

        """
}
