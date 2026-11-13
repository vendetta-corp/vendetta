import MuxscopeKit
import XCTest

@testable import Muxscope

/// An owner message's mentions: the text the kit shows, each `@Name` linked to
/// the chat or task it names, and the rest left as plain text with its links.
@MainActor
final class MentionLinkTests: XCTestCase {
    func testNamesLinkToTheirChatOrTask() throws {
        let sent = "@Fix flaky tests is idle, see https://example.com, then @Standup.\n\nMuxscope references:\n"
            + "- @Fix flaky tests: Muxscope agent in project muxscope (claude), conversation_key conv-t-running\n"
            + "- @Standup: personal hub task task-standup in project muxscope"
        let shown = try XCTUnwrap(MentionLink.shown(sent))
        XCTAssertEqual(shown.text, "@Fix flaky tests is idle, see https://example.com, then @Standup.")
        let value = Linkify.mentioned(shown.text, shown.mentions)
        XCTAssertEqual(String(value.characters), shown.text)
        let links = value.runs.compactMap { run in run.link.map { (String(value[run.range].characters), $0.absoluteString) } }
        XCTAssertEqual(links.map(\.0), ["@Fix flaky tests", "https://example.com", "@Standup"])
        XCTAssertTrue(links[0].1.hasPrefix("muxscope://conversation/"))
        XCTAssertEqual(links[2].1, "muxscope://task/task-standup")
        // The start of a long message links only the names it holds whole.
        let start = Linkify.mentioned("@Fix flaky tests is idle, see https://example.com, then @Stan…", shown.mentions)
        XCTAssertEqual(start.runs.filter { $0.link?.scheme == "muxscope" }.count, 1)
    }
}
