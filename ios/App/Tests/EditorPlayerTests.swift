import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// The marks editor's playing, on a real 30-second clip.
@MainActor
final class EditorPlayerTests: XCTestCase {
    var directory: URL!
    let clip = Blob(id: "m-vid-intro", mime: "video/mp4", size: 1, width: 256, height: 144, durationMs: 30_000)

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        // Thirty seconds at 30 fps, silent.
        MockSocket.mediaURL = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("Media/count.mp4").absoluteString
        MockSocket.mediaAsks = [:]
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
    }

    func online() async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !(model.isOnline && model.synced) && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        return model
    }

    func until(_ seconds: Double = 20, _ condition: @escaping () -> Bool) async {
        let deadline = Date().addingTimeInterval(seconds)
        while !condition() && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
    }

    /// The editor's way in: its frames need only the asset; the player gets its item on Play.
    func loaded() async -> VideoPlayback {
        let model = await online()
        let playback = VideoPlayback(blob: clip, muted: true)
        await playback.start(model: model, at: 0, item: false)
        XCTAssertNotNil(playback.asset)
        XCTAssertNil(playback.player.currentItem, "no item until it plays")
        // The model must outlive the test's use of the player.
        models.append(model)
        return playback
    }

    var models: [AppModel] = []

    /// The player's own clock: the Linux simulator's time observer is quiet in tests.
    func now(_ playback: VideoPlayback) -> Double { playback.player.currentTime().seconds }

    func testPlayThenPauseLandsTheMarkOnTheFrameShown() async {
        let playback = await loaded()
        let editor = EditorPlayer()
        XCTAssertTrue(editor.play(playback, from: 0))
        XCTAssertTrue(editor.playing)
        XCTAssertFalse(playback.muted, "plays with sound, as the chat does")
        XCTAssertNotNil(playback.player.currentItem)
        await until { self.now(playback) > 0.4 }
        XCTAssertGreaterThan(now(playback), 0.4, "the video plays")

        var landed: Double?
        var shown = -1.0
        var stillWhileLanding = false
        await editor.pause(playback) { at in
            stillWhileLanding = !playback.playing
            shown = self.now(playback)
            landed = at
        }
        XCTAssertTrue(stillWhileLanding, "paused before its frame is read")
        XCTAssertFalse(editor.live)
        XCTAssertFalse(playback.playing)
        guard let landed else { return XCTFail("no frame landed") }
        XCTAssertGreaterThan(landed, 0.3)
        XCTAssertEqual(landed, ((shown * 30 + 1e-6).rounded(.down) + 0.5) / 30, accuracy: 1e-6, "halfway through the frame showing")

        // A frame mark made now is at the paused frame.
        var draft = MarkDraft(message: "g-media", topic: "t-media", blobs: [clip.id])
        let mark = draft.add(Mark(blob: clip.id, time: .at(Int((landed * 1000).rounded()))))
        XCTAssertEqual(Double(mark.time?.frameMs ?? -1), shown * 1000, accuracy: 1000.0 / 30)
        playback.stop()
    }

    func testPlayedToTheEndStopsThereAndPlaysAgainFromTheStart() async {
        let playback = await loaded()
        let editor = EditorPlayer()
        XCTAssertTrue(editor.play(playback, from: 0))
        await until(60) { self.now(playback) > 29.9 }
        try? await Task.sleep(nanoseconds: 500_000_000)
        XCTAssertGreaterThan(now(playback), 29.9, "no loop: it stops at the end")
        XCTAssertTrue(editor.live, "the editor pauses it on its last frame")
        var landed: Double?
        await editor.pause(playback) { landed = $0 }
        XCTAssertEqual(landed ?? -1, 30 - 0.5 / 30, accuracy: 1e-6, "on the last frame that can be marked")
        XCTAssertGreaterThan(now(playback), 29.5, "still at the end, not looped")

        XCTAssertTrue(editor.play(playback, from: landed ?? 0))
        XCTAssertLessThan(playback.time, 0.2, "Play from the end starts again at 0")
        playback.stop()
    }

    /// Review finding 7: paused before its item is ready, it stands where Play started it, not at 0.
    func testAPauseBeforeTheItemIsReadyStandsWhereItPlaysFrom() async {
        let playback = await loaded()
        let editor = EditorPlayer()
        XCTAssertTrue(editor.play(playback, from: 8))
        XCTAssertNotEqual(playback.player.currentItem?.status, .readyToPlay, "still loading")
        var landed: Double?
        await editor.pause(playback) { landed = $0 }
        XCTAssertEqual(landed ?? -1, 8, accuracy: 1.0 / 30)
        playback.stop()
    }

    /// Review finding 8: opened at one place, moved to another before the first Play, it plays from there.
    func testTheFirstPlayStartsWhereTheOwnerStands() async {
        let model = await online()
        let playback = VideoPlayback(blob: clip, muted: true)
        await playback.start(model: model, at: 12, item: false)
        models.append(model)
        let editor = EditorPlayer()
        XCTAssertTrue(editor.play(playback, from: 0))
        await until { playback.player.currentItem?.status == .readyToPlay && self.now(playback) > 0.1 }
        XCTAssertLessThan(now(playback), 5, "from 0, not from 12")
        playback.stop()
    }

    func testAScrubOrLeavingStopsAtOnce() async {
        let playback = await loaded()
        let editor = EditorPlayer()
        editor.play(playback, from: 0)
        await until { self.now(playback) > 0.4 }
        let at = editor.stop(playback)
        XCTAssertGreaterThan(at ?? -1, 0.3)
        XCTAssertFalse(editor.live)
        XCTAssertFalse(playback.playing)
        XCTAssertNil(editor.stop(playback), "nothing to stop once stopped")
        playback.stop()
    }
}
