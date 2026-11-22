import AVFoundation
import VendettaKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Vendetta

/// A player whose item isn't ready yet takes no seek: the latest waits.
@MainActor
final class VideoPlaybackTests: XCTestCase {
    func testSeeksAndStepsWaitForTheItem() {
        let playback = VideoPlayback(blob: Blob(id: "m-v", mime: "video/mp4", size: 1, durationMs: 6000))
        playback.seek(to: 3, exact: true)
        XCTAssertEqual(playback.pendingSeek?.seconds, 3)
        XCTAssertEqual(playback.time, 3)
        // Scrubbing while loading: only the latest is kept, approximate.
        playback.seek(to: 4.5, exact: false)
        XCTAssertEqual(playback.pendingSeek?.seconds, 4.5)
        XCTAssertEqual(playback.pendingSeek?.exact, false)
        // A frame step while loading moves the waiting seek, exactly.
        playback.step(1)
        XCTAssertEqual(playback.pendingSeek?.seconds ?? 0, 4.5 + 1.0 / 30, accuracy: 1e-9)
        XCTAssertEqual(playback.pendingSeek?.exact, true)
        // The player itself never moved: at zero, or no time at all with no item (iOS 27).
        XCTAssertFalse(playback.player.currentTime().seconds > 0)
        // Past the end is the end.
        playback.seek(to: 99, exact: true)
        XCTAssertEqual(playback.pendingSeek?.seconds, 6)
    }
}
