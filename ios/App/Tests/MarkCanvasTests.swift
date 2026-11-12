import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// The marks canvas keeps its zoom when the keyboard comes and goes, keeps
/// its overlay's backing store bounded, and redraws only what drawing shows.
@MainActor
final class MarkCanvasTests: XCTestCase {
    func testZoomSurvivesASizeChange() {
        let canvas = MarkCanvas.CanvasScroll()
        canvas.frame = CGRect(x: 0, y: 0, width: 400, height: 600)
        canvas.setImage(nil, aspect: 1.5)
        canvas.layoutIfNeeded()
        canvas.zoomScale = 3
        canvas.layoutIfNeeded()
        // The keyboard takes the lower part, then gives it back.
        canvas.frame = CGRect(x: 0, y: 0, width: 400, height: 300)
        canvas.layoutIfNeeded()
        XCTAssertEqual(canvas.zoomScale, 3, accuracy: 0.01)
        canvas.frame = CGRect(x: 0, y: 0, width: 400, height: 600)
        canvas.layoutIfNeeded()
        XCTAssertEqual(canvas.zoomScale, 3, accuracy: 0.01)
        // A new picture starts fitted.
        canvas.setImage(nil, aspect: 0.75)
        canvas.layoutIfNeeded()
        XCTAssertEqual(canvas.zoomScale, 1, accuracy: 0.01)
    }

    func testTheOverlayBackingIsBounded() {
        let size = CGSize(width: 400, height: 267)
        XCTAssertEqual(MarkCanvas.Overlay.backingScale(screen: 3, zoom: 1, size: size), 3)
        XCTAssertEqual(MarkCanvas.Overlay.backingScale(screen: 3, zoom: 6, size: size), 9, "at most three times the screen")
        XCTAssertLessThanOrEqual(MarkCanvas.Overlay.backingScale(screen: 3, zoom: 6, size: CGSize(width: 1400, height: 900)) * 1400, 4096.5)
    }

    func testANoteTypedRedrawsNothing() {
        let overlay = MarkCanvas.Overlay(frame: CGRect(x: 0, y: 0, width: 400, height: 300))
        var mark = Mark(id: "a", number: 1, blob: "m", region: .rect(MarkRect(x: 0.1, y: 0.1, w: 0.2, h: 0.2)))
        overlay.show([mark], selected: "a")
        let drawn = overlay.fullRedraws
        mark.note = "Bigger"
        overlay.show([mark], selected: "a")
        XCTAssertEqual(overlay.fullRedraws, drawn)
        mark.region = .rect(MarkRect(x: 0.2, y: 0.1, w: 0.2, h: 0.2))
        overlay.show([mark], selected: "a")
        XCTAssertEqual(overlay.fullRedraws, drawn + 1)
        overlay.show([mark], selected: nil)
        XCTAssertEqual(overlay.fullRedraws, drawn + 2)
    }
}
