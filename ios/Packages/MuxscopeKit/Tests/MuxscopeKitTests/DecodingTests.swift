import Foundation
import XCTest

@testable import MuxscopeKit

/// `JSON.decode` reads values as JSONDecoder reads their text: the same
/// result, or a failure where it fails.
final class DecodingTests: XCTestCase {
    /// JSONDecoder on the value written out as text, as `decode` once did.
    func reference<T: Decodable>(_ type: T.Type, _ value: JSON) -> T? {
        try? JSONDecoder().decode(type, from: JSONEncoder().encode(value))
    }

    func same<T: Decodable & Equatable>(_ type: T.Type, _ value: JSON, file: StaticString = #filePath, line: UInt = #line) {
        let decoded = try? value.decode(type)
        XCTAssertEqual(decoded, reference(type, value), "\(type) from \(value.serialized().prefix(200))", file: file, line: line)
    }

    /// Every value of a JSON tree, so each can be tried as every type.
    func values(_ value: JSON) -> [JSON] {
        switch value {
        case .array(let items): return [value] + items.flatMap(values)
        case .object(let object): return [value] + object.values.flatMap(values)
        default: return [value]
        }
    }

    func check(_ value: JSON) {
        same(WireMessage.self, value)
        same(WireTopic.self, value)
        same(WireQueue.self, value)
        same(WireGroup.self, value)
        same(WireWelcome.self, value)
        same(WireFeatures.self, value)
        same(WireHistoryEntry.self, value)
        same(WireOverview.self, value)
        same(WireCanvas.self, value)
        same([WireMessage].self, value)
        same([String: JSON].self, value)
        same([JSON].self, value)
        same(JSON.self, value)
        same(String.self, value)
        same(Bool.self, value)
        same(Double.self, value)
        same(Int.self, value)
        same(Int64.self, value)
        same(UInt64.self, value)
        same(UInt8.self, value)
        same([Int].self, value)
        same([String: Int].self, value)
        same(Int?.self, value)
    }

    func testFixturesDecodeAsJSONDecoderDecodesThem() throws {
        let files = try FileManager.default.contentsOfDirectory(at: FixtureTests.directory, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "json" }
        XCTAssertFalse(files.isEmpty)
        var count = 0
        for file in files {
            for value in values(try JSON.parse(String(contentsOf: file, encoding: .utf8))) {
                check(value)
                count += 1
            }
        }
        XCTAssertGreaterThan(count, 100)
    }

    func testSnapshotsAndEditsDecodeAsJSONDecoderDecodesThem() throws {
        let snapshot = try JSON.parse(Bench.snapshot(chats: 4, messages: 9))
        for value in values(snapshot) { check(value) }
        for value in values(try JSON.parse(Bench.progressEdit(id: 5, topic: "t1", responses: 4, seq: 9))) { check(value) }
        // Every message decodes, the same as before.
        let messages = snapshot["messages"].array ?? []
        XCTAssertEqual(messages.count, 36)
        XCTAssertEqual(messages.compactMap(Message.init(json:)).count, 36)
    }

    func testWrongMissingAndInexactValuesFailAsJSONDecoderFails() {
        let message: JSON = [
            "id": "7", "topic": "t", "from": "agent", "ts": 1_700_000_000_123, "kind": "text", "text": "hi",
            "format": "plain",
        ]
        check(message)
        XCTAssertNotNil(try? message.decode(WireMessage.self))
        guard case .object(let fields) = message else { return XCTFail() }
        func changed(_ key: String, _ value: JSON?) -> JSON {
            var fields = fields
            fields[key] = value
            return .object(fields)
        }
        for variant in [
            changed("ts", .number(1.5)), changed("ts", "17"), changed("ts", nil), changed("ts", .null), changed("text", 3),
            changed("from", "someone"), changed("topic", .null), changed("topic", nil), changed("bold", [[1, 2]]),
            changed("bold", [[.number(1.5)]]), changed("bold", [[-1]]), changed("buttons", [[["text": "Yes", "data": "y"]]]),
            changed("buttons", [["text": "Yes"]]), changed("responses", ["a", .null]), changed("history", "true"),
            changed("same", ["k", 1]), changed("plan", ["title": "t"]), changed("edited", 9_007_199_254_740_993),
        ] {
            check(variant)
        }
        XCTAssertNil(try? changed("ts", .number(1.5)).decode(WireMessage.self))
        XCTAssertNil(try? changed("ts", nil).decode(WireMessage.self))
        XCTAssertNotNil(try? changed("topic", .null).decode(WireMessage.self))
        let scalars: [JSON] = [.null, true, false, 0, -1, 255, 256, .number(1.5), .number(1e300), "1", "", [], [:], [1, 2], ["a": 1]]
        for scalar in scalars { check(scalar) }
    }

    /// Times the two ways over a snapshot's messages. Set MUXSCOPE_BENCHMARK=1.
    func testBenchmarkDecoding() throws {
        guard ProcessInfo.processInfo.environment["MUXSCOPE_BENCHMARK"] != nil else {
            throw XCTSkip("set MUXSCOPE_BENCHMARK=1 to time decoding")
        }
        let messages = try JSON.parse(Bench.snapshot(chats: 10, messages: 100))["messages"].array ?? []
        Bench.time("1000 messages, written out and read by JSONDecoder") {
            for message in messages { _ = reference(WireMessage.self, message) }
        }
        Bench.time("1000 messages, read from the value") {
            for message in messages { _ = try? message.decode(WireMessage.self) }
        }
    }
}
