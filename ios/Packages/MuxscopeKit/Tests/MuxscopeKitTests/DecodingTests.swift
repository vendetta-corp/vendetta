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

    /// Reads `text` with the byte parser and the value decoder, checks it
    /// matches JSONDecoder reading the text itself, and returns it.
    func decoded<T: Decodable & Equatable>(_ type: T.Type, _ text: String, file: StaticString = #filePath, line: UInt = #line) -> T? {
        let fromText = try? JSONDecoder().decode(type, from: Data(text.utf8))
        let parsed = try? JSON.parse(text)
        XCTAssertNotNil(parsed, text, file: file, line: line)
        let value = parsed.flatMap { try? $0.decode(type) }
        XCTAssertEqual(value, fromText, text, file: file, line: line)
        return value
    }

    /// The auto-delete fields on chats, history entries, overview agents, and
    /// board windows, and a message's origin, read as JSONDecoder reads them.
    func testKeptDeletesAndOriginDecode() throws {
        let topic = #"{"id":"t1","title":"A","state":"exited","group":"g","master":false,"manager":false,"read":"0","created_ms":5,"muted":false,"reload_pending":false,"ephemeral":false"#
        let kept = decoded(WireTopic.self, topic + #","kept":true}"#)
        XCTAssertEqual(kept?.kept, true)
        XCTAssertNil(kept?.deletes_ms)
        let deleting = decoded(WireTopic.self, topic + #","kept":false,"deletes_ms":1793000000123}"#)
        XCTAssertEqual(deleting?.kept, false)
        XCTAssertEqual(deleting?.deletes_ms, 1_793_000_000_123)
        XCTAssertNil(decoded(WireTopic.self, topic + #","kept":false,"deletes_ms":null}"#)?.deletes_ms)
        // `kept` is always sent; without it a topic is unreadable, as before.
        XCTAssertNil(decoded(WireTopic.self, topic + "}"))
        XCTAssertNil(decoded(WireTopic.self, topic + #","kept":"yes"}"#))
        XCTAssertNil(decoded(WireTopic.self, topic + #","kept":true,"deletes_ms":1.5}"#))

        let entry = #"{"id":"h1","title":"A","provider":"claude","project":"p","state":"exited","updated_ms":7,"topic":"t1","conversation_key":"c1","ephemeral":false"#
        XCTAssertEqual(decoded(WireHistoryEntry.self, entry + #","kept":true}"#)?.kept, true)
        XCTAssertEqual(decoded(WireHistoryEntry.self, entry + #","kept":false,"deletes_ms":99}"#)?.deletes_ms, 99)

        let agent = #"{"id":"h1","title":"A","provider":"omp","project":"p","state":"idle","detail":"","updated_ms":7,"topic":null,"conversation_key":"c1","ephemeral":true"#
        XCTAssertEqual(decoded(WireOverviewAgent.self, agent + #","kept":true,"peek":[]}"#)?.kept, true)
        XCTAssertEqual(decoded(WireOverviewAgent.self, agent + #","kept":false,"deletes_ms":12}"#)?.deletes_ms, 12)
        XCTAssertEqual(decoded(WireOverviewAgent.self, agent + #","kept":false}"#)?.ephemeral, true)

        let window = #"{"key":"k","title":"A","provider":"omp","project":"p","state":"exited","detail":"","updated_ms":7,"topic":"t1","conversation_key":"c1","parent":null,"x":-3,"y":4,"w":80,"h":20,"terminal":false,"exited":true,"ephemeral":false"#
        let board = decoded(WireCanvasWindow.self, window + #","kept":false,"deletes_ms":1793000000999}"#)
        XCTAssertEqual(board?.deletes_ms, 1_793_000_000_999)
        XCTAssertEqual(board?.x, -3)
        XCTAssertEqual(decoded(WireCanvasWindow.self, window + #","kept":true}"#)?.kept, true)

        let message = #"{"id":"9","topic":"t1","from":"owner","ts":1793000000000,"kind":"text","text":"**Done**: see [it](muxscope://conversation/abc)","format":"plain""#
        XCTAssertNil(decoded(WireMessage.self, message + "}")?.origin)
        for (json, expected) in [
            (#"{"kind":"worker","name":"Team update"}"#, WireOrigin(kind: .worker, name: "Team update", topic: nil, via: nil)),
            (#"{"kind":"agent","name":"Release lead","topic":"t-lead"}"#, WireOrigin(kind: .agent, name: "Release lead", topic: "t-lead", via: nil)),
            (#"{"kind":"agent","name":"Gone"}"#, WireOrigin(kind: .agent, name: "Gone", topic: nil, via: nil)),
            (#"{"kind":"schedule","name":"weekly-report"}"#, WireOrigin(kind: .schedule, name: "weekly-report", topic: nil, via: nil)),
            (#"{"kind":"dictation"}"#, WireOrigin(kind: .dictation, name: nil, topic: nil, via: nil)),
            (#"{"kind":"dictation","name":null,"topic":null}"#, WireOrigin(kind: .dictation, name: nil, topic: nil, via: nil)),
        ] {
            let read = decoded(WireMessage.self, message + #","origin":"# + json + "}")
            XCTAssertEqual(read?.origin, expected, json)
            // The app's message keeps the text whole for the card to render.
            let frame = try JSON.parse(message + #","origin":"# + json + "}")
            XCTAssertEqual(Message(json: frame)?.text, "**Done**: see [it](muxscope://conversation/abc)")
        }
        // An origin of a kind this app does not know leaves the message unreadable, as JSONDecoder does.
        XCTAssertNil(decoded(WireMessage.self, message + #","origin":{"kind":"robot"}}"#))
    }

    /// JSONDecoder's reading of text as `JSON`, as `parse` once was.
    func referenceParse(_ text: String) -> JSON? {
        try? JSONDecoder().decode(JSON.self, from: Data(text.utf8))
    }

    func testParsingReadsWhatJSONDecoderReads() throws {
        var texts = [
            "{}", "[]", " { } ", "[ ]", "0", "-0", "12", "-12", "1.5", "-1.25e-3", "1e5", "1E+5", "2.5E-5",
            "123456789012345", "1234567890123456", "12345678901234567890", "0.1", "3.14159e10", "1.7976931348623157e308",
            "5e-324", "true", "false", "null", "\"\"", "\"a\"", "\"café \\u00e9 \\n\\t\\r\\b\\f\\/\\\\ \\\"q\\\"\"",
            "\"\\ud83d\\ude80 🚀 日本 \\u0000 \\u001f\"", "[1,[2,[3,[4]]],{\"a\":{\"b\":[null,true,false]}}]", "[1,]", "[1 , ]", "{\"a\":1,}", "[[],{},]",
            " \n\t\r[ 1 ,\n 2 ]\r\n", "{\"a\":1,\"b\":\"x\",\"c\":[],\"d\":{}}",
        ]
        for file in try FileManager.default.contentsOfDirectory(at: FixtureTests.directory, includingPropertiesForKeys: nil)
        where file.pathExtension == "json" {
            texts.append(try String(contentsOf: file, encoding: .utf8))
        }
        texts.append(Bench.snapshot(chats: 6, messages: 12))
        texts.append(Bench.progressEdit(id: 3, topic: "t", responses: 6, seq: 4))
        // Generated values with every kind of string and number, written with spacing.
        var seed: UInt64 = 11
        func next(_ bound: Int) -> Int {
            seed = seed &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int(seed >> 33) % bound
        }
        let pieces = ["a", "é", "🚀", "日本", "\\n", "\\\"", "\\\\", "\\u00e9", "\\ud83d\\ude00", "\\/", " ", "\\t", "x y"]
        let numbers = ["0", "-1", "42", "3.5", "-0.25", "1e3", "6.02E23", "1e-9", "9007199254740993", "100000000000000000000"]
        func generate(_ depth: Int) -> String {
            let space = [" ", "", "\n  ", "\t"][next(4)]
            switch depth > 3 ? next(4) : next(6) {
            case 0: return numbers[next(numbers.count)]
            case 1: return "\"" + (0..<next(5)).map { _ in pieces[next(pieces.count)] }.joined() + "\""
            case 2: return ["true", "false", "null"][next(3)]
            case 3: return "\"plain\""
            case 4: return "[" + space + (0..<next(4)).map { _ in generate(depth + 1) }.joined(separator: "," + space) + space + "]"
            default:
                return "{" + space + (0..<next(4)).map { index in "\"k\(index)\"" + space + ":" + space + generate(depth + 1) }
                    .joined(separator: "," + space) + "}"
            }
        }
        for _ in 0..<400 { texts.append(generate(0)) }
        for text in texts {
            let expected = referenceParse(text)
            XCTAssertNotNil(expected, text)
            XCTAssertEqual(try? JSON.parse(text), expected, String(text.prefix(300)))
        }
    }

    func testParsingRefusesWhatJSONDecoderRefuses() {
        let invalid = [
            "", " ", "{", "}", "[", "[,]", "[1,,]", "{,}", "{\"a\":1,,}", "01", "-01", "1.", ".5", "+1", "--1", "1e", "1e+", "-",
            "\"abc", "\"a\u{01}b\"", "\"a\nb\"", "\"\\x\"", "\"\\u12\"", "\"\\u12g4\"", "[1 2]", "{\"a\" 1}", "{a:1}",
            "{\"a\":}", "tru", "nulll", "1 2", "[]]", "NaN", "Infinity", "[1,,2]", "{,}", "'a'", "\"\\ud800\"", "\"\\udc00\"",
            "\"\\ud800\\u0041\"", String(repeating: "[", count: 600) + String(repeating: "]", count: 600),
        ]
        for text in invalid {
            XCTAssertNil(referenceParse(text), "JSONDecoder read \(text.prefix(40))")
            XCTAssertThrowsError(try JSON.parse(text), String(text.prefix(40)))
        }
    }

    /// Times parsing a snapshot both ways. Set MUXSCOPE_BENCHMARK=1.
    func testBenchmarkParsing() throws {
        guard ProcessInfo.processInfo.environment["MUXSCOPE_BENCHMARK"] != nil else {
            throw XCTSkip("set MUXSCOPE_BENCHMARK=1 to time parsing")
        }
        let text = Bench.snapshot()
        print("benchmark snapshot: \(text.utf8.count / 1024) KiB")
        Bench.time("snapshot, JSONDecoder", runs: 3) { _ = referenceParse(text) }
        Bench.time("snapshot, JSON.parse", runs: 3) { _ = try? JSON.parse(text) }
        let edit = Bench.progressEdit(id: 3, topic: "t", responses: 30, seq: 4)
        Bench.time("100 edits of 11 KB, JSONDecoder") { for _ in 0..<100 { _ = referenceParse(edit) } }
        Bench.time("100 edits of 11 KB, JSON.parse") { for _ in 0..<100 { _ = try? JSON.parse(edit) } }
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

final class BlankTests: XCTestCase {
    /// Text counts as blank exactly when trimming whitespace and newlines leaves nothing.
    func testBlankTextIsWhatTrimmingEmpties() {
        let texts = [
            "", " ", "\n", "\t \r\n", "\u{00A0}", "\u{2003}", "\u{2028}", "\u{3000}", "\u{200B}", "\u{FEFF}", "\u{85}",
            "a", " a ", "\n\nx", ".", "\u{0301}", " \u{0301}", "🚀", String(repeating: " ", count: 5000) + "x",
            String(repeating: "\n", count: 5000),
        ]
        for text in texts {
            XCTAssertEqual(Message.isSpace(text), text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, text.debugDescription)
        }
    }
}
