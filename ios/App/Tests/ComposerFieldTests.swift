import UIKit
import XCTest

@testable import Muxscope

@MainActor
final class ComposerFieldTests: XCTestCase {
    func testTheFieldGrowsToItsLimitThenStops() {
        let line: CGFloat = 20
        XCTAssertEqual(ComposerField.height(fitted: 4, line: line, maxLines: 8, screen: 800), 20)
        XCTAssertEqual(ComposerField.height(fitted: 61, line: line, maxLines: 8, screen: 800), 61)
        XCTAssertEqual(ComposerField.height(fitted: 5000, line: line, maxLines: 8, screen: 800), 160)
        // A short screen caps it at 40% of its height.
        XCTAssertEqual(ComposerField.height(fitted: 5000, line: line, maxLines: 8, screen: 300), 120)
    }

    /// A long paste: the field stops growing and the caret at its end stays in
    /// view, and every part of the text can be scrolled to.
    func testALongTextScrollsInsideTheFieldKeepingTheCaretInView() {
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let view = PastingTextView()
        view.font = .systemFont(ofSize: 16)
        view.isScrollEnabled = true
        view.textContainerInset = .zero
        view.frame = CGRect(x: 0, y: 0, width: 300, height: 160)
        window.addSubview(view)
        window.makeKeyAndVisible()
        view.text = (0..<60).map { "line \($0) with a few more words to wrap" }.joined(separator: "\n")
        view.selectedRange = NSRange(location: (view.text as NSString).length, length: 0)
        view.layoutIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.2))
        view.followCaret()
        XCTAssertGreaterThan(view.sizeThatFits(CGSize(width: 300, height: CGFloat.greatestFiniteMagnitude)).height, view.bounds.height)
        XCTAssertGreaterThan(view.contentOffset.y, 0, "the caret at the end is scrolled into view")
        let caret = view.caretRect(for: view.endOfDocument)
        XCTAssertLessThanOrEqual(caret.maxY, view.contentOffset.y + view.bounds.height + 3)
        // And back to the start.
        view.selectedRange = NSRange(location: 0, length: 0)
        view.followCaret()
        XCTAssertLessThanOrEqual(view.contentOffset.y, 1)
    }
}
