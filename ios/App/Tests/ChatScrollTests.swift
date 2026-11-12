import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

@MainActor
final class ChatScrollTests: XCTestCase {
    /// Like UIKit on a 3x phone, an offset lands on a whole pixel.
    final class PixelScrollView: UIScrollView {
        override var contentOffset: CGPoint {
            get { super.contentOffset }
            set { super.contentOffset = CGPoint(x: newValue.x, y: (newValue.y * 3).rounded() / 3) }
        }
    }

    func testAFollowingChatSettlesAtAnEndBetweenPixels() {
        let scroll = PixelScrollView(frame: CGRect(x: 0, y: 0, width: 390, height: 700))
        scroll.contentSize = CGSize(width: 390, height: 5000.25)
        let tracker = PullTracker()
        tracker.attach(scroll)
        tracker.follow(settling: 2)
        XCTAssertEqual(scroll.contentOffset.y, 4300.25, accuracy: 1)
        scroll.contentSize.height = 5100.1
        XCTAssertEqual(scroll.contentOffset.y, 4400.1, accuracy: 1)
        XCTAssertTrue(tracker.following)
    }
}
