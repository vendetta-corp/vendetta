import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// Try Again tries again, however many times it failed before.
@MainActor
final class VideoRetryTests: XCTestCase {
    func testTryAgainAlwaysAsksAgain() async {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        // Never online: every ask is refused at once.
        let model = AppModel(
            factory: MockServer(), keychain: MemoryCredentialStore(nil),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs")))
        let playback = VideoPlayback(blob: Blob(id: "m-v", mime: "video/mp4", size: 1, durationMs: 1000))
        await playback.start(model: model)
        XCTAssertEqual(playback.loads, 1)
        if case .failed = playback.phase {} else { XCTFail("refused while offline: \(playback.phase)") }
        for attempt in 2...5 {
            await playback.retry(model: model)
            XCTAssertEqual(playback.loads, attempt)
        }
    }
}
