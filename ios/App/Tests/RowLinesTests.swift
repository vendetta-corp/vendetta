import VendettaKit
import XCTest

@testable import Vendetta

/// A chat's newest words and their time; under a page, what it does before them.
final class RowLinesTests: XCTestCase {
    func testTheKitsPreviewIsTheLineAndRunsTogetherWithoutMarkdown() {
        let lines = RowLines(active: 1000, state: .idle, tool: nil, preview: "**Done.**\n```\nignored\n```\nTests pass.")
        XCTAssertEqual(lines.subtitle, "Done. · Tests pass.")
        XCTAssertEqual(lines.said, "**Done.**\n```\nignored\n```\nTests pass.", "a row's last words are the kit's own")
        XCTAssertEqual(lines.sinceMs, 1000)
    }

    func testARunningAgentShowsItsOpenToolBeforeItsLastWords() {
        let tool = CurrentTool(call: ToolCall(name: "Bash", detail: "cargo test"), others: 0)
        XCTAssertEqual(RowLines(active: 1000, state: .running, tool: tool, preview: "Looking.").subtitle, "Bash · cargo test")
        let done = CurrentTool(call: ToolCall(name: "Bash", detail: "cargo test", done: true), others: 0)
        XCTAssertEqual(RowLines(active: 1000, state: .running, tool: done, preview: "Looking.").subtitle, "Looking.")
    }

    func testAQuestionsLineIsTheKitsWords() {
        XCTAssertEqual(RowLines(active: 1000, state: .question, tool: nil, preview: "Which backend?").subtitle, "Which backend?")
    }

    func testAChatWithNoWordsSaysItsState() {
        XCTAssertEqual(RowLines(active: nil, state: .running, tool: nil).subtitle, AgentState.running.label)
        XCTAssertEqual(RowLines(active: 1000, state: .idle, tool: nil, preview: "").subtitle, AgentState.idle.label)
        XCTAssertNil(RowLines(active: nil, state: .idle, tool: nil).sinceMs)
    }
}
