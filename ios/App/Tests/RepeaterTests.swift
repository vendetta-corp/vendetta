import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// A frame step is one step per tap, and repeats only once held.
@MainActor
final class RepeaterTests: XCTestCase {
    func testRepeatsOnlyAfterAHold() async {
        let repeater = Repeater()
        var count = 0
        repeater.begin(delay: 0.3, every: 0.1) { count += 1 }
        try? await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(count, 0, "a tap's press doesn't repeat")
        try? await Task.sleep(nanoseconds: 350_000_000)
        XCTAssertGreaterThanOrEqual(count, 1)
        repeater.stop()
        let stopped = count
        try? await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(count, stopped)
    }
}
