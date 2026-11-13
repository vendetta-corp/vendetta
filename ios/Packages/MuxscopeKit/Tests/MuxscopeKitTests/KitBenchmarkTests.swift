import Foundation
import XCTest

@testable import MuxscopeKit

/// Times what the shared Rust kit does for the app, as the app calls it: per
/// message render, per keystroke, per list render, and per stroke. Set
/// MUXSCOPE_BENCHMARK=1 and build with `-c release -Xswiftc -enable-testing`.
/// Keeps a result alive, so the optimizer cannot drop the work behind it.
@inline(never)
func keep<T>(_ value: T) {
    withExtendedLifetime(value) {}
    kept &+= 1
}
nonisolated(unsafe) var kept = 0

final class KitBenchmarkTests: XCTestCase {
    override func setUpWithError() throws {
        guard ProcessInfo.processInfo.environment["MUXSCOPE_BENCHMARK"] != nil else {
            throw XCTSkip("set MUXSCOPE_BENCHMARK=1 to time the kit")
        }
    }

    /// Best of `runs` of `count` calls, printed in microseconds per call.
    @discardableResult
    static func each(_ label: String, count: Int, runs: Int = 5, _ body: () -> Void) -> Double {
        let ms = Bench.time("\(label) x\(count)", runs: runs, body)
        print(String(format: "benchmark   %@: %.3f us each", label, ms * 1000 / Double(count)))
        return ms
    }

    /// A 5.5 KB reply, as testBenchmarkMarkdown builds it.
    static func reply() -> String {
        var words = Bench.Words()
        return (0..<8).map { _ in
            "## \(words.sentence(3))\n\n\(words.sentence(80))\n\n- \(words.sentence(9))\n- \(words.sentence(9))\n\n```swift\nlet x = 1\n```"
        }
        .joined(separator: "\n\n")
    }

    /// A chat's 60 messages, as the snapshot fixture writes them.
    static func chat() -> [String] {
        var words = Bench.Words()
        return (1...60).map { Bench.message($0, topic: "t1", &words)["text"].string ?? "" }
    }

    func testBenchmarkKitText() {
        let reply = Self.reply()
        let chat = Self.chat()
        print("benchmark reply \(reply.utf8.count) B; chat \(chat.count) messages, \(chat.reduce(0) { $0 + $1.utf8.count }) B")
        Bench.time("Markdown.blocks, 5.5 KB reply") { keep(Markdown.blocks(reply)) }
        Bench.time("Markdown.blocks, 60-message chat") { for text in chat { keep(Markdown.blocks(text)) } }
        Bench.time("Speakable.text, 5.5 KB reply") { keep(Speakable.text(reply)) }
        Bench.time("Speakable.text, 60-message chat") { for text in chat { keep(Speakable.text(text)) } }
        Self.each("Markdown.blocks, one-line message", count: 10_000) {
            for _ in 0..<10_000 { keep(Markdown.blocks("Done: the **build** passes.")) }
        }
        Self.each("Speakable.text, one-line message", count: 10_000) {
            for _ in 0..<10_000 { keep(Speakable.text("Done: the **build** passes.")) }
        }
    }

    func testBenchmarkKitComposer() {
        var words = Bench.Words()
        let mentions = (0..<200).map { i in
            Mention.agent(topic: "t\(i)", name: "Agent \(i) \(words.sentence(2))", project: "project-\(i % 20)", provider: "claude")
        }
        let typed = ["d", "de", "dep", "depl", "deplo", "deploy"]
        Bench.time("mentions: 200 filtered per keystroke of 'deploy'") {
            for term in typed { keep(mentions.filter { $0.matches(term) }.prefix(30)) }
        }
        let draft = words.sentence(80) + " @dep"
        Self.each("Mention.typing, 500-char draft", count: 10_000) {
            for _ in 0..<10_000 { keep(Mention.typing(in: draft)) }
        }
        let sent = "ask @\(mentions[3].name) and @\(mentions[90].name) about " + words.sentence(40)
        Self.each("Mention.references, 200 mentions", count: 1_000) {
            for _ in 0..<1_000 { keep(Mention.references(sent, mentions: mentions)) }
        }
        let commands = (0..<150).map { i in
            SlashCommand(
                name: i % 3 == 0 ? "skill-\(i):\(words.sentence(1))" : "cmd\(i)-\(words.sentence(1))",
                description: words.sentence(8), source: i % 5 == 0 ? "muxscope" : "skill")
        }
        let queries = ["d", "de", "dep", "depl", "deplo", "deploy"]
        Bench.time("slash: 150 commands matched per keystroke of 'deploy', with highlight") {
            for query in queries {
                let shown = SlashCommand.matching(query, in: commands)
                for command in shown {
                    keep(command.matched(query))
                    keep(command.sourceLabel)
                }
            }
        }
        Self.each("SlashCommand.typing", count: 10_000) {
            for _ in 0..<10_000 { keep(SlashCommand.typing(in: "/deplo")) }
        }
    }

    func testBenchmarkKitLists() throws {
        let providers: [WireProvider] = try (0..<30).map { i in
            try JSON.object([
                "id": .string("p\(i)"), "name": .string("Provider \(i)"), "icon": ["symbol": "code"], "origin": "own",
                "state": ["status": i % 2 == 0 ? "connected" : "error", "account": "octo", "detail": "since Monday"],
                "actions": ["connect", "disconnect", "share"], "offers": [["kind": "project_source", "label": "Copy"]],
            ]).decode(WireProvider.self)
        }
        Bench.time("providers: 30 rows' statusLine, personLine, buttons, switchOn, projectSource") {
            for provider in providers {
                keep(provider.statusLine)
                keep(provider.personLine)
                keep(provider.buttons)
                keep(provider.switchOn)
                keep(provider.projectSource)
            }
        }
        var words = Bench.Words()
        let rows: [WireProviderEntry] = try (0..<200).map { i in
            try JSON.object([
                "id": .string("r\(i)"), "title": .string(words.sentence(3)), "subtitle": .string("Kind \(i % 4)"),
                "status": i % 3 == 0 ? "shared" : "off", "detail": .string(words.sentence(5)),
                "actions": ["share", "share_all"],
            ]).decode(WireProviderEntry.self)
        }
        Bench.time("provider entries: 200 rows grouped, per keystroke of 'deploy'") {
            for query in ["", "d", "de", "dep", "depl", "deploy"] { keep(ProviderEntryGroup.groups(rows, query: query)) }
        }
        Bench.time("provider entries: 200 rows' statusLabel, detailLine, switchOn, everyoneOn") {
            for row in rows {
                keep(row.statusLabel)
                keep(row.detailLine)
                keep(row.switchOn)
                keep(row.everyoneOn)
            }
        }
        let shares = (0..<150).map { i in [WireShareTo(id: "u\(i)", name: "Person \(i)"), WireShareTo(id: "v\(i)", name: "Ana")] }
        Bench.time("sharedWith: 150 chat headers") { for list in shares { keep(sharedWith(list)) } }
        Self.each("displayNameProblem", count: 10_000) {
            for _ in 0..<10_000 { keep(displayNameProblem("Ana Petrova")) }
        }
    }

    /// A stroke being drawn: its bounds on each touch move, and simplified once let go.
    func testBenchmarkKitMarks() {
        for count in [64, 400] {
            let points = (0..<count).map { i in MarkPoint(0.1 + 0.8 * Double(i) / Double(count), 0.5 + 0.3 * sin(Double(i) / 9)) }
            let stroke = MarkStroke(width: 0.01, points: points)
            Self.each("MarkStroke.bounds, \(count) points", count: 1_000) {
                for _ in 0..<1_000 { keep(stroke.bounds(aspect: 0.75)) }
            }
            Self.each("MarkStroke.simplified, \(count) points", count: 100) {
                for _ in 0..<100 { keep(stroke.simplified(aspect: 0.75)) }
            }
        }
    }
}
