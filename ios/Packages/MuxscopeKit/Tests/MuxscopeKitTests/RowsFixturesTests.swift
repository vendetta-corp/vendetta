import Foundation
import XCTest
@testable import MuxscopeKit

/// What the engine draws of these messages, every row of them, as a
/// running chat shows them unless `options` says otherwise.
func drawn(
    _ messages: [Message], topic: String? = "t",
    _ options: RowsOptions = RowsOptions(rows: 1000, showThinking: true, showToolCalls: true, foldResponses: false, running: true)
) -> ChatRows {
    var state = ChatState()
    state.upsert(contentsOf: messages)
    return state.rows(topic, options)
}

/// Replays fixtures/kit/rows.json: what the chat draws of each chat, as its
/// view drew it before the kit worked it out.
final class RowsFixturesTests: XCTestCase {
    static func state(_ messages: JSON) -> ChatState {
        var state = ChatState()
        _ = state.apply([
            "type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "groups": [], "topics": [], "root_read": "0", "queues": [],
            "features": ["personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900],
            "messages": messages,
        ])
        return state
    }

    func view(_ m: Message) -> JSON {
        [
            "id": .string(m.id), "from": .string(m.from.rawValue), "kind": .string(m.kind.rawValue), "format": .string(m.format.rawValue),
            "ts": .number(Double(m.ts)), "text": .string(m.text), "step": .bool(m.step == true), "isThinking": .bool(m.isThinking == true),
            "interrupted": .bool(m.interrupted == true), "isStatus": .bool(m.isStatus), "mayBeSpoken": .bool(m.mayBeSpoken),
            "blobs": .array(m.blobs.map { .string($0.id) }),
        ]
    }

    func options(_ c: JSON) -> RowsOptions {
        RowsOptions(
            rows: c["rows"].int ?? 60, showThinking: c["showThinking"].bool!, showToolCalls: c["showToolCalls"].bool!,
            foldResponses: c["foldResponses"].bool!, running: c["running"].bool ?? false)
    }

    func testChatsDrawTheirRowsAsBefore() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/rows.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        var chats: [String: ChatState] = [:]
        for chat in fixture["chats"].array ?? [] { chats[chat["name"].string!] = Self.state(chat["messages"]) }
        let cases = fixture["cases"].array ?? []
        XCTAssertGreaterThan(cases.count, 50)
        for c in cases {
            let drawn = chats[c["chat"].string!]!.rows(nil, options(c))
            var index = 0
            let rows: [JSON] = drawn.rows.map { row in
                let indexes = row.messages.indices.map { $0 + index }
                index += row.messages.count
                return ["id": .string(row.id), "folded": .bool(row.isFolded), "messages": .array(indexes.map { .number(Double($0)) })]
            }
            XCTAssertEqual(drawn.rows.flatMap(\.messages), drawn.shown)
            func ending(_ e: QuestionThread.Ending) -> String {
                switch e { case .answered: "answered"; case .cancelled: "cancelled"; case .resolved: "resolved" }
            }
            let threads: [JSON] = drawn.shown.compactMap { m in
                guard let t = drawn.threads[m.id] else { return nil }
                return [
                    "id": .string(t.id), "menus": .array(t.menus.map { .string($0.id) }), "replies": .array(t.replies.map { .string($0.id) }),
                    "ending": .string(ending(t.ending)), "receipt": t.receipt.map { .string($0.id) } ?? .null,
                ]
            }
            XCTAssertEqual(threads.count, drawn.threads.count)
            let actual: JSON = [
                "start": .number(Double(drawn.start)), "earlier": .bool(drawn.earlier),
                "shown": .array(drawn.shown.map(view)), "rows": .array(rows),
                "status": drawn.status.map(view) ?? .null, "threads": .array(threads),
                "interrupted": .array(drawn.interrupted.sorted().map { .string($0) }),
                "working": drawn.working.map { .number(Double($0)) } ?? .null,
            ]
            XCTAssertEqual(actual, c["expected"], "\(c["chat"]) \(c["rows"]) \(c["showThinking"]) \(c["showToolCalls"]) \(c["foldResponses"]) \(c["running"])")
        }
        for c in fixture["counts"].array ?? [] {
            let count = chats[c["chat"].string!]!.rowCount(nil, from: c["from"].int!, options(c))
            XCTAssertEqual(count, c["count"].int, "\(c)")
        }
    }
}
