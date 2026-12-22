import SwiftUI
import UIKit
import XCTest

@testable import Vendetta

@MainActor
final class ComposerFieldTests: XCTestCase {
    func testTheFieldGrowsToItsLimitThenStops() {
        let line: CGFloat = 20
        XCTAssertEqual(ComposerField.height(fitted: 4, line: line, maxLines: 8, screen: 800), 20)
        XCTAssertEqual(ComposerField.height(fitted: 61, line: line, maxLines: 8, screen: 800), 61)
        XCTAssertEqual(ComposerField.height(fitted: 5000, line: line, maxLines: 8, screen: 800), 160)
        // A short screen caps it at 40% of its height.
        XCTAssertEqual(ComposerField.height(fitted: 5000, line: line, maxLines: 8, screen: 300), 120)
        // Whole lines in the room there is, one at least.
        XCTAssertEqual(ComposerField.height(fitted: 5000, line: line, maxLines: 8, screen: 800, most: 59), 40)
        XCTAssertEqual(ComposerField.height(fitted: 20, line: line, maxLines: 8, screen: 800, most: 59), 20)
        XCTAssertEqual(ComposerField.height(fitted: 5000, line: line, maxLines: 8, screen: 800, most: -8), 20)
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

    func testPlaceholderUsesFrameLayoutWithoutAutoLayoutConstraints() throws {
        let view = PastingTextView()
        view.frame = CGRect(x: 0, y: 0, width: 300, height: 44)
        view.placeholder = "Ask anything"
        view.layoutIfNeeded()
        let label = try XCTUnwrap(view.subviews.compactMap { $0 as? UILabel }.first)
        XCTAssertTrue(view.constraints.isEmpty)
        XCTAssertTrue(label.constraints.isEmpty)
        XCTAssertTrue(label.translatesAutoresizingMaskIntoConstraints)
        XCTAssertFalse(label.isHidden)
        XCTAssertEqual(label.frame.origin, .zero)
        XCTAssertGreaterThan(label.frame.width, 0)
        XCTAssertGreaterThan(label.frame.height, 0)

        view.text = "Hello"
        view.updatePlaceholder()
        XCTAssertTrue(label.isHidden)
        view.text = ""
        view.updatePlaceholder()
        XCTAssertFalse(label.isHidden)
    }

    func testWarmPrewarmsOnceSafely() {
        ComposerField.warm()
        ComposerField.warm()
        let view = PastingTextView()
        view.font = view.baseFont
        view.typingAttributes = StyledText.typingAttributes(view.textStorage, at: 0, font: view.baseFont)
        view.updatePlaceholder()
        XCTAssertFalse(view.subviews.compactMap { $0 as? UILabel }.first?.isHidden ?? true)
    }
}

extension AppModelTests {
    /// The app's text, what else redraws with it, and a change to it from outside the field.
    @MainActor @Observable fileprivate final class Around {
        var other = 0
        @ObservationIgnored var write: (String) -> Void = { _ in }
        @ObservationIgnored var read: () -> String = { "" }
    }

    private struct WrittenView: View {
        let around: Around
        @State private var text = "xyz"
        @State private var focused = false

        var body: some View {
            ComposerField(text: $text, focused: $focused, placeholder: "\(around.other)") { _ in }
                .onAppear {
                    around.write = { text = $0 }
                    around.read = { text }
                }
        }
    }

    /// A key can come while the app still draws the one before, and be missing from that text: what was typed
    /// stays, and the caret where it was. A change from outside shows, also back to what the field said before.
    func testAnUpdateBegunBeforeTheLastLettersLeavesThem() throws {
        let around = Around()
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = UIHostingController(rootView: WrittenView(around: around).environment(model()))
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        func settle() {
            for _ in 0..<4 {
                window.layoutIfNeeded()
                RunLoop.main.run(until: Date().addingTimeInterval(0.02))
            }
        }
        func views(_ view: UIView) -> [UIView] { [view] + view.subviews.flatMap(views) }
        settle()
        let field = try XCTUnwrap(views(window).lazy.compactMap { $0 as? PastingTextView }.first)
        XCTAssertEqual(field.text, "xyz")
        /// Pressed one after another at the text's start, each drawn on its own; then the text, and where the caret is.
        func press(_ keys: String) -> String {
            field.selectedRange = NSRange(location: 0, length: 0)
            for key in keys {
                if key == "<" { field.deleteBackward() } else { field.insertText(String(key)) }
                withAnimation { around.other += 1 }
            }
            settle()
            XCTAssertEqual(around.read(), field.text)
            return "\(field.text ?? "") \(field.selectedRange.location)"
        }
        XCTAssertEqual(press("abc"), "abcxyz 3")
        XCTAssertEqual(press("de<"), "dabcxyz 1", "a letter taken back is not in the way of the next")
        XCTAssertEqual(press("ef<<<"), "dabcxyz 0")

        field.insertText("g")
        around.write("dabcxyz")
        settle()
        XCTAssertEqual(field.text, "dabcxyz", "taken back from outside")
        field.insertText("h")
        around.write("Sent")
        settle()
        XCTAssertEqual(field.text, "Sent")
        XCTAssertEqual(around.read(), "Sent")
    }
}
