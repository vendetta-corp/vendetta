import Foundation
import XCTest
@testable import VendettaKit

/// Replays fixtures/kit/list_state.json through the typed wrappers, the same check the web kit runs.
final class ListSectionsTests: XCTestCase {
    private func cases() throws -> [JSON] {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/list_state.json").standardized
        return try JSON.parse(String(contentsOf: url, encoding: .utf8)).array ?? []
    }

    /// A fixture list as the kit's own, nested as the server sent it.
    private func list(_ json: JSON) -> KitChatList {
        KitChatList(
            master: json["master"].string,
            sections: (json["sections"].array ?? []).map { section in
                KitListSection(
                    id: section["id"].string ?? "", title: section["title"].string ?? "",
                    rows: (section["rows"].array ?? []).map { row in
                        KitListRow(
                            topic: row["topic"].string ?? "", depth: UInt32(row["depth"].number ?? 0),
                            band: KitBand.named(row["band"].string ?? "live"), managedBy: row["managed_by"].string,
                            elsewhere: row["elsewhere"] == true)
                    })
            })
    }

    func testTheFixtureCasesReplay() throws {
        let cases = try cases()
        XCTAssertFalse(cases.isEmpty)
        for item in cases {
            let name = item["name"].string ?? ""
            let chats = try (item["chats"].array ?? []).map { try JSONDecoder().decode(StateChat.self, from: JSONEncoder().encode($0)) }
            let view: ListView = item["view"].string == "state" ? .state : .project
            let got = ListSections.sections(view, list: list(item["list"]), chats: chats, nowMs: Int64(item["now_ms"].number ?? 0))
            let want = item["want"].array ?? []
            XCTAssertEqual(got.master, item["master"].string, name)
            XCTAssertEqual(got.sections.map(\.kind.rawValue), want.map { $0["kind"].string ?? "" }, name)
            for (section, expected) in zip(got.sections, want) {
                XCTAssertEqual(section.count, Int(expected["count"].number ?? 0), name)
                XCTAssertEqual(section.count, section.rows.count, name)
                XCTAssertEqual(section.folded, expected["folded"] == true, name)
                XCTAssertEqual(section.mark?.rawValue, expected["mark"].string, name)
                XCTAssertEqual(
                    section.rows.map { String(repeating: "  ", count: Int($0.depth)) + $0.topic },
                    (expected["rows"].array ?? []).compactMap(\.string), name)
            }
        }
    }

    func testARowNamesItsProject() throws {
        let item = try XCTUnwrap(cases().first)
        let chats = try (item["chats"].array ?? []).map { try JSONDecoder().decode(StateChat.self, from: JSONEncoder().encode($0)) }
        let got = ListSections.sections(.state, list: list(item["list"]), chats: chats, nowMs: Int64(item["now_ms"].number ?? 0))
        let row = try XCTUnwrap(got.sections.flatMap(\.rows).first { $0.topic == "q1" })
        XCTAssertEqual(row.project, "g1")
        XCTAssertEqual(row.projectName, "web")
    }

    func testSnoozeOffersAnHourTonightTomorrowAndACustomTime() {
        let noon: Int64 = 1_797_681_600_000
        let choices = ListSections.snoozeChoices(nowMs: noon, offsetMin: 0)
        XCTAssertEqual(choices.map(\.id), ["hour", "tonight", "tomorrow", "custom"])
        XCTAssertEqual(choices[0].untilMs, noon + 3_600_000)
        XCTAssertNil(choices[3].untilMs)
    }

    func testTheRightColumnWritesTheWaitThenChangesOrThePullRequest() {
        XCTAssertEqual(
            ListSections.rowRight(sinceMs: 1, nowMs: 300_001, git: WireTopicGit(added: 14, removed: 2, pr: nil)),
            RowRight(waited: "5m", git: "+14 −2", pull: nil))
        let merged = WireTopicGit(added: 0, removed: 0, pr: WireTopicPull(number: 412, state: .merged))
        let right = ListSections.rowRight(sinceMs: nil, nowMs: 1000, git: merged)
        XCTAssertEqual(right.git, "#412")
        XCTAssertEqual(right.pull, .merged)
        XCTAssertNil(ListSections.rowRight(sinceMs: 0, nowMs: 1_798_000_000_000, git: nil).waited, "0 is no time")
    }
}

private extension KitBand {
    static func named(_ name: String) -> KitBand {
        switch name {
        case "pinned": .pinned
        case "declared": .declared
        case "exited": .exited
        default: .live
        }
    }
}
