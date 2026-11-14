import Foundation
import XCTest
@testable import MuxscopeKit

/// Replays fixtures/kit/read.json: which chats Mark as Read and Mark all as read cover, through the shared Rust kit.
final class ReadFixturesTests: XCTestCase {
    func testMarkAsReadCoversEachTargetRecursively() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/read.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        var state = ChatState()
        for g in fixture["groups"].array ?? [] {
            state.groups[g[0].string!] = ProjectGroup(id: g[0].string!, name: g[1].string!)
        }
        for t in fixture["topics"].array ?? [] {
            let id = t["id"].string!
            state.topics[id] = Topic(
                id: id, title: t["title"].string!, state: AgentState(rawValue: t["state"].string!)!, group: t["group"].string,
                master: t["master"].bool ?? false, managers: t["managers"].array?.compactMap(\.string) ?? [],
                createdMs: Int64(t["activity"].number!))
        }
        let cases = fixture["cases"].array ?? []
        XCTAssertFalse(cases.isEmpty)
        for c in cases {
            let covered = state.readCovers(
                chats: c["chats"].array!.compactMap(\.string), projects: c["projects"].array!.compactMap(\.string))
            XCTAssertEqual(covered, c["covers"].array!.compactMap(\.string), c["name"].string!)
        }
        XCTAssertEqual(state.readAll(), fixture["all"]["covers"].array!.compactMap(\.string), "mark all as read")
    }
}
