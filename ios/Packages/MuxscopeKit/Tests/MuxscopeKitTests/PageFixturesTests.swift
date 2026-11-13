import Foundation
import XCTest
@testable import MuxscopeKit

/// Replays fixtures/kit/pages.json: what a page's viewer shows of the agent's
/// replies, as this kit read them, through the shared Rust kit.
final class PageFixturesTests: XCTestCase {
    func testRepliesAsBefore() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/").standardized
        let corpus = try (JSON.parse(String(contentsOf: url.appendingPathComponent("models.json"), encoding: .utf8))["messages"].array ?? [])
            .compactMap { Message(json: $0["wire"]) }.filter { $0.from == .agent }
        let fixture = try JSON.parse(String(contentsOf: url.appendingPathComponent("pages.json"), encoding: .utf8))
        var cases: [JSON] = []
        var seed: UInt64 = 7
        func next(_ n: Int) -> Int { seed = seed &* 6364136223846793005 &+ 1442695040888963407; return Int((seed >> 33) % UInt64(n)) }
        for _ in 0..<160 {
            let count = next(5)
            let replies = (0..<count).map { _ in corpus[next(corpus.count)] }
            let facts: [JSON] = replies.map { m in
                ["skip": .bool(m.alert != nil || m.timer != nil || m.isBlank || m.isResolvedQuestion), "format": .string(m.format.rawValue),
                 "responses": .array((m.responses ?? []).map(JSON.string)), "thinking": .array((m.thinking ?? []).map { .number(Double($0)) })]
            }
            let reply = PageReply(replies)
            let result: JSON
            switch reply {
            case .waiting: result = ["kind": "waiting"]
            case .working(let line): result = ["kind": "working", "line": line.map(JSON.string) ?? .null]
            case .question(let m): result = ["kind": "question", "index": .number(Double(replies.lastIndex(of: m)!))]
            case .reply(let m): result = ["kind": "reply", "index": .number(Double(replies.lastIndex(of: m)!))]
            }
            cases.append(["replies": .array(facts), "reply": result])
        }
        XCTAssertEqual(JSON.array(cases), fixture)
    }
}
