import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// Players exist only near the page shown, and a page leaving lets its go.
@MainActor
final class PlayerLifetimeTests: XCTestCase {
    func item(_ id: String, video: Bool) -> MediaItem {
        MediaItem(blob: Blob(id: id, mime: video ? "video/mp4" : "image/png", size: 1, durationMs: video ? 1000 : nil), message: "1", topic: "t")
    }

    func testOnlyTheShownPageAndItsNeighboursHavePlayers() {
        let items = [item("v1", video: true), item("p1", video: false), item("v2", video: true), item("v3", video: true), item("v4", video: true)]
        XCTAssertEqual(MediaViewer.playerWindow(items, around: "v1"), ["v1"])
        XCTAssertEqual(MediaViewer.playerWindow(items, around: "p1"), ["v1", "v2"])
        XCTAssertEqual(MediaViewer.playerWindow(items, around: "v3"), ["v2", "v3", "v4"])
        XCTAssertEqual(MediaViewer.playerWindow(items, around: "gone"), [])
    }

    func testStopLetsGoOfTheItem() {
        let playback = VideoPlayback(blob: Blob(id: "m-v", mime: "video/mp4", size: 1, durationMs: 1000))
        playback.player.replaceCurrentItem(with: AVPlayerItem(url: URL(fileURLWithPath: "/nonexistent/clip.mp4")))
        playback.seek(to: 0.5, exact: true)
        playback.stop()
        XCTAssertNil(playback.player.currentItem)
        XCTAssertNil(playback.pendingSeek)
        XCTAssertNil(playback.asset)
        XCTAssertEqual(playback.phase, .loading)
    }
}
