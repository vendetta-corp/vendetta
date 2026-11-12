import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// Paused-frame marks sit where the player draws the picture, in its own view.
@MainActor
final class PlayerMarksTests: XCTestCase {
    func testMarksUseThePlayersPictureRect() {
        let bounds = CGRect(x: 0, y: 0, width: 402, height: 874)
        // The player's own rect wins: it already knows the safe area is ignored.
        let video = CGRect(x: 0, y: 324, width: 402, height: 226)
        XCTAssertEqual(PlayerSurface.pictureRect(videoRect: video, bounds: bounds, aspect: 16 / 9), video)
        // Before it knows, the picture fitted to the same view.
        let fitted = PlayerSurface.pictureRect(videoRect: .zero, bounds: bounds, aspect: 16 / 9)
        XCTAssertEqual(fitted.width, 402, accuracy: 0.5)
        XCTAssertEqual(fitted.midY, bounds.midY, accuracy: 0.5)
        // The overlay is the player view's own child, the same size.
        let surface = PlayerSurface.Surface(frame: bounds)
        surface.layoutIfNeeded()
        XCTAssertTrue(surface.overlay.superview === surface)
        XCTAssertEqual(surface.overlay.frame, bounds)
    }
}
