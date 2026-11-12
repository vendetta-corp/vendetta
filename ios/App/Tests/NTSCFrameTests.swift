import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// Review finding 9: at 29.97 fps the frame Marks reads for a paused time is
/// the frame the player showed, not the one before it.
@MainActor
final class NTSCFrameTests: XCTestCase {
    func pixels(_ image: UIImage?) -> Data? { image?.pngData() }

    func testEveryPausedFrameIsTheFrameShown() async throws {
        let clip = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("Media/ntsc.mp4")
        let asset = AVURLAsset(url: clip)
        let frame = 1001.0 / 30000
        // The rate as AVFoundation reports it, a Float.
        let fps = Double(Float(30000.0 / 1001))
        var wrong: [Int] = []
        for k in 1..<40 {
            let pts = Double(k) * frame
            // Paused a few milliseconds into frame k, as the player showed it.
            let paused = VideoFrames.paused(at: pts + 0.004, duration: 2, durationMs: 2000, fps: fps)
            let read = await Posters.exactFrame(asset, at: paused, fps: fps, maxPixels: 256)
            let shown = await Posters.frame(asset, at: pts + frame / 2, maxPixels: 256, exact: true)
            XCTAssertNotNil(shown)
            if pixels(read?.image) != pixels(shown) { wrong.append(k) }
        }
        print("NTSC wrong frames: \(wrong)")
        XCTAssertEqual(wrong, [], "frames read one early")
    }
}
