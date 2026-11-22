import VendettaKit
import SwiftUI
import UIKit
import XCTest

@testable import Vendetta

@MainActor
final class StyledTextTests: XCTestCase {
    func field(_ markdown: String = "") -> PastingTextView {
        let view = PastingTextView()
        view.frame = CGRect(x: 0, y: 0, width: 300, height: 200)
        view.setMarkdown(markdown)
        return view
    }

    /// The field shows Markdown styled, without its markers, and reads back the same Markdown.
    func testMarkdownShowsStyledAndReadsBack() {
        let text = "Make **this** _work_, ~~not~~ `that` [here](https://e.x)\n> quoted\n- one\n- two\n```sh\nls -la\n```"
        let view = field(text)
        XCTAssertEqual(view.markdown, text)
        XCTAssertFalse(view.text.contains("**"))
        XCTAssertTrue(view.text.contains("• one"))
        let bold = (view.text as NSString).range(of: "this")
        let font = view.textStorage.attribute(.font, at: bold.location, effectiveRange: nil) as? UIFont
        XCTAssertTrue(font?.fontDescriptor.symbolicTraits.contains(.traitBold) == true)
        let code = (view.text as NSString).range(of: "ls -la")
        let mono = view.textStorage.attribute(.font, at: code.location, effectiveRange: nil) as? UIFont
        XCTAssertTrue(mono?.fontDescriptor.symbolicTraits.contains(.traitMonoSpace) == true)
    }

    /// Typed as on the keyboard, the spaces around a bold word stay, both in
    /// what is drawn and in the Markdown the composer sends.
    func testTypingAroundABoldWordKeepsItsSpaces() {
        var sent = ""
        let field = ComposerField(
            text: Binding(get: { sent }, set: { sent = $0 }), focused: .constant(true), placeholder: "Message"
        ) { _ in }
        let coordinator = field.makeCoordinator()
        let view = self.field()
        view.delegate = coordinator
        // As in the composer: in a window and editing, where UIKit keeps the typing style.
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 320, height: 480))
        window.addSubview(view)
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        view.becomeFirstResponder()
        view.insertText("the ")
        view.apply(.bold)
        view.insertText("flaky")
        view.apply(.bold)
        view.insertText(" test")
        XCTAssertEqual(view.text, "the flaky test")
        XCTAssertEqual(view.markdown, "the **flaky** test")
        XCTAssertEqual(sent, "the **flaky** test")
        func bold(_ word: String) -> Bool {
            let at = (view.text as NSString).range(of: word).location
            let font = view.textStorage.attribute(.font, at: at, effectiveRange: nil) as? UIFont
            return font?.fontDescriptor.symbolicTraits.contains(.traitBold) == true
        }
        XCTAssertTrue(bold("flaky"))
        XCTAssertFalse(bold("the"))
        XCTAssertFalse(bold("test"))
        // The space after the bold word is plain, drawn as a space.
        let space = (view.text as NSString).range(of: " test").location
        XCTAssertEqual(StyledText.paragraphs(view.textStorage)[0].runs.last, RichRun(" test"))
        XCTAssertEqual(view.textStorage.attribute(.richStyle, at: space, effectiveRange: nil) as? Int, 0)
    }

    func testFormatsToggleOnTheSelection() {
        let view = field("make it bold")
        view.selectedRange = (view.text as NSString).range(of: "bold")
        view.apply(.bold)
        XCTAssertEqual(view.markdown, "make it **bold**")
        XCTAssertTrue(view.activeFormats().contains(.bold))
        view.apply(.bold)
        XCTAssertEqual(view.markdown, "make it bold")
        view.selectedRange = (view.text as NSString).range(of: "it")
        view.apply(.code)
        XCTAssertEqual(view.markdown, "make `it` bold")
        view.link((view.text as NSString).range(of: "make"), to: "https://m.x")
        XCTAssertEqual(view.markdown, "[make](https://m.x) `it` bold")
    }

    func testABlockTogglesOnItsLines() {
        let view = field("one\ntwo")
        view.selectedRange = NSRange(location: 0, length: view.textStorage.length)
        view.apply(.bullet)
        XCTAssertEqual(view.markdown, "- one\n- two")
        view.apply(.bullet)
        XCTAssertEqual(view.markdown, "one\ntwo")
        view.selectedRange = NSRange(location: 1, length: 0)
        view.apply(.quote)
        XCTAssertEqual(view.markdown, "> one\ntwo")
        view.apply(.codeBlock)
        XCTAssertEqual(view.markdown, "```\none\n```\ntwo")
    }

    /// Return in a list starts the next item; on an empty item it ends the list.
    func testAListContinuesAndEnds() {
        let view = field("- one")
        let end = NSRange(location: view.textStorage.length, length: 0)
        XCTAssertFalse(view.handleBlockEdit(end, replacement: "\n"))
        XCTAssertEqual(view.markdown, "- one\n- ")
        XCTAssertFalse(view.handleBlockEdit(NSRange(location: view.textStorage.length, length: 0), replacement: "\n"))
        XCTAssertEqual(view.markdown, "- one\n")
    }

    /// Pasted Markdown goes in styled where the caret is.
    func testPastedMarkdownIsStyled() {
        let view = field("say ")
        view.selectedRange = NSRange(location: 4, length: 0)
        view.insertMarkdown("**hi** there")
        XCTAssertEqual(view.markdown, "say **hi** there")
        XCTAssertFalse(view.text.contains("*"))
    }
}
