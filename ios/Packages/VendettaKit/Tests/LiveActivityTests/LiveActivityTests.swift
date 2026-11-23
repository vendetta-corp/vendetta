import Foundation
import XCTest

@testable import LiveActivity

/// Replays fixtures/kit/live.json: every content the kit accepts decodes with
/// plain `Codable`, as ActivityKit decodes a push's `content-state`, and
/// encodes back to the same JSON. Codable ignores unknown keys, so of the
/// kit's refusals only wrong shapes fail here; the server refuses the rest.
final class LiveActivityTests: XCTestCase {
    private func fixture() throws -> [String: Any] {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/live.json").standardized
        return try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as! [String: Any]
    }

    func testKitContentsDecodeAndEncodeUnchanged() throws {
        let valid = try fixture()["valid"] as! [[String: Any]]
        XCTAssertFalse(valid.isEmpty)
        for case_ in valid {
            let json = try JSONSerialization.data(withJSONObject: case_["content"]!)
            let content = try JSONDecoder().decode(LiveContent.self, from: json)
            let back = try JSONSerialization.jsonObject(with: JSONEncoder().encode(content)) as! NSDictionary
            XCTAssertEqual(back, case_["content"] as! NSDictionary, "\(case_["name"]!)")
        }
    }

    func testWrongShapesFailToDecode() {
        for json in [#"{"subtitle":"no title"}"#, #"{"title":"x","progress":{"value":"3"}}"#, #"{"title":"x","timer":{"ends":"soon"}}"#] {
            XCTAssertThrowsError(try JSONDecoder().decode(LiveContent.self, from: Data(json.utf8)), json)
        }
    }

    func testUnknownTonesAndKeysStillDecode() throws {
        let content = try JSONDecoder().decode(
            LiveContent.self, from: Data(#"{"title":"x","tone":"sparkle","status":{"text":"Rest","tone":"new"},"later":1}"#.utf8))
        XCTAssertEqual(content.tone, "sparkle")
        XCTAssertEqual(content.status?.tone, "new")
    }

    func testAttributesAreTheServersShape() throws {
        let attributes = try JSONDecoder().decode(LiveAttributes.self, from: Data(#"{"kind":"agent","key":"agent.conv-1.1800000000000"}"#.utf8))
        XCTAssertEqual(attributes, LiveAttributes(kind: .agent, key: "agent.conv-1.1800000000000"))
    }

    func testSourceDecodesAndEncodesWhenSet() throws {
        let content = try JSONDecoder().decode(
            LiveContent.self, from: Data(#"{"title":"Bracket print","source":"bambu-watch-p1p"}"#.utf8))
        XCTAssertEqual(content.source, "bambu-watch-p1p")
        XCTAssertNil(content.link)
        let bare = try JSONSerialization.jsonObject(with: JSONEncoder().encode(LiveContent(title: "x"))) as! [String: Any]
        XCTAssertNil(bare["source"])
    }

    func testLinksAndProgress() {
        XCTAssertEqual(LiveContent(title: "x", topic: "t-1").link?.absoluteString, "vendetta://topic/t-1")
        XCTAssertNil(LiveContent(title: "x").link)
        XCTAssertEqual(LiveContent.Progress(value: 3, total: 5).fraction, 0.6, accuracy: 1e-9)
    }

    func testUsageIsLowUnderTwentyAndCriticalUnderTen() throws {
        let content = try JSONDecoder().decode(
            LiveContent.self,
            from: Data(#"{"title":"x","usage":[{"name":"Claude","left":20,"window":"5h","resets":1800000000000},{"name":"Codex","left":9,"window":"wk"}]}"#.utf8))
        let usage = try XCTUnwrap(content.usage)
        XCTAssertEqual(usage.map(\.low), [false, true])
        XCTAssertEqual(usage.map(\.critical), [false, true])
        XCTAssertEqual(usage[0].resets, 1_800_000_000_000)
        XCTAssertFalse(LiveContent.Usage(name: "Claude", left: 10, window: "5h").critical)
        XCTAssertTrue(LiveContent.Usage(name: "Claude", left: 19, window: "5h").low)
    }
}
