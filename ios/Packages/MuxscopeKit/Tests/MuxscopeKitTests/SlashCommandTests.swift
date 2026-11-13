import XCTest
@testable import MuxscopeKit

final class SlashCommandTests: XCTestCase {
    let commands = [
        SlashCommand(name: "review", description: "Review a pull request"),
        SlashCommand(name: "compact", description: "Free up context by summarizing the conversation", hint: "<instructions>"),
        SlashCommand(name: "marketing-skills:copywriting", description: "Write marketing copy", source: "plugin"),
        SlashCommand(name: "pr-comments", description: "Get comments from a pull request"),
        SlashCommand(name: "add-dir", description: "Add a new working directory", hint: "<path>"),
        SlashCommand(name: "queue", description: "Queue a prompt for after this turn", hint: "<prompt>", source: "muxscope"),
    ]

    func testPickingFillsTheNameAndASpace() {
        XCTAssertEqual(commands[1].inserted, "/compact ")
        XCTAssertNil(commands[1].sourceLabel)
        XCTAssertEqual(commands[5].sourceLabel, "Muxscope")
        XCTAssertEqual(commands[2].sourceLabel, "plugin")
    }

    func testListsDecodeLeavingOutUnreadableEntries() throws {
        let json = #"""
        {"live": true, "commands": [
          {"name": "compact", "description": "Summarize", "hint": "<instructions>", "source": "builtin"},
          {"name": "init"},
          {"description": "no name"},
          {"name": "web", "hint": "", "source": "skill", "extra": 1}
        ]}
        """#
        let list = try JSONDecoder().decode(SlashCommandList.self, from: Data(json.utf8))
        XCTAssertTrue(list.live)
        XCTAssertEqual(list.commands, [
            SlashCommand(name: "compact", description: "Summarize", hint: "<instructions>"),
            SlashCommand(name: "init"),
            SlashCommand(name: "web", source: "skill"),
        ])
        let empty = try JSONDecoder().decode(SlashCommandList.self, from: Data("{}".utf8))
        XCTAssertEqual(empty, SlashCommandList(live: false, commands: []))
    }
}
