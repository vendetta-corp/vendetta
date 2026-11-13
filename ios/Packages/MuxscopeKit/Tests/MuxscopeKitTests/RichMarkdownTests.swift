import XCTest

@testable import MuxscopeKit

final class RichMarkdownTests: XCTestCase {
    func roundTrip(_ text: String, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(RichMarkdown.markdown(RichMarkdown.parse(text)), text, file: file, line: line)
    }

    func testInlineStylesReadAsRuns() {
        XCTAssertEqual(
            RichMarkdown.inline("a **bold** _it_ ~~gone~~ `x` [site](https://e.x)"),
            [
                RichRun("a "), RichRun("bold", .bold), RichRun(" "), RichRun("it", .italic), RichRun(" "),
                RichRun("gone", .strike), RichRun(" "), RichRun("x", .code), RichRun(" "),
                RichRun("site", link: "https://e.x"),
            ])
        XCTAssertEqual(RichMarkdown.inline("**_both_**"), [RichRun("both", [.bold, .italic])])
        XCTAssertEqual(RichMarkdown.inline("*it*"), [RichRun("it", .italic)])
        XCTAssertEqual(RichMarkdown.inline("[**b** c](u)"), [RichRun("b", .bold, link: "u"), RichRun(" c", link: "u")])
    }

    /// What is not Markdown stays as typed.
    func testPlainTextIsLeftAlone() {
        for text in [
            "snake_case_name and 2 * 3 * 4", "a ** b", "price: $5_000", "an *unclosed", "`open", "[not a link]",
            "[x](has space)", "escaped \\*star\\*", "~single~", "",
        ] {
            XCTAssertEqual(RichMarkdown.inline(text), text.isEmpty ? [] : [RichRun(text)], text)
            roundTrip(text)
        }
    }

    func testBlocksReadAsParagraphs() {
        let paragraphs = RichMarkdown.parse("> said\n- one\n- **two**\n```swift\nlet a = 1\n\nb()\n```\nend")
        XCTAssertEqual(paragraphs.map(\.block), [.quote, .bullet, .bullet, .code, .code, .code, .plain])
        XCTAssertEqual(paragraphs[2].runs, [RichRun("two", .bold)])
        XCTAssertEqual(paragraphs[3].fence, "swift")
        XCTAssertEqual(paragraphs[3].text, "let a = 1")
        XCTAssertEqual(paragraphs[4].text, "")
        // Markdown inside a code block is the code's.
        XCTAssertEqual(RichMarkdown.parse("```\n**x**\n```")[0].runs, [RichRun("**x**")])
        // An unclosed fence is text.
        XCTAssertEqual(RichMarkdown.parse("```\nx").map(\.block), [.plain, .plain])
    }

    func testWhatItWritesReadsBackTheSame() {
        for text in [
            "Hello **world**, _this_ is ~~old~~ `code`.",
            "**_both_** and [a **link**](https://example.com/a?b=c)",
            "> a quote with **bold**\n>\n> more",
            "- first\n- second _it_\n\nafter",
            "```rust\nfn main() {}\n```\nthen text",
            "`` a ` tick ``",
            "intra*word*italic",
        ] {
            roundTrip(text)
        }
    }

    func testStylesWriteAsMarkdown() {
        let runs = [
            RichRun("Make "), RichRun("this ", .bold), RichRun("bold", [.bold, .italic]), RichRun(" now", .bold),
            RichRun(" and "), RichRun("call()", .code), RichRun(" "), RichRun("docs", link: "https://d.x"),
        ]
        XCTAssertEqual(RichMarkdown.inlineMarkdown(runs), "Make **this _bold_ now** and `call()` [docs](https://d.x)")
        // Spaces at a styled run's ends go outside its markers.
        XCTAssertEqual(RichMarkdown.inlineMarkdown([RichRun("a"), RichRun(" b ", .bold), RichRun("c")]), "a **b** c")
        // Italic beside a letter uses stars, which work inside words.
        XCTAssertEqual(RichMarkdown.inlineMarkdown([RichRun("in"), RichRun("word", .italic)]), "in*word*")
        XCTAssertEqual(
            RichMarkdown.markdown([
                RichParagraph(.bullet, [RichRun("one")]), RichParagraph(.code, [RichRun("x = 1")], fence: "py"),
                RichParagraph(.code, [RichRun("y")]), RichParagraph(.quote, [RichRun("q", .italic)]),
            ]),
            "- one\n```py\nx = 1\ny\n```\n> _q_")
    }
}
