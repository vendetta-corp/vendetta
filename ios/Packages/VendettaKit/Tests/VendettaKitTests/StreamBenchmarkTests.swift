import Foundation
import XCTest

@testable import VendettaKit

/// What the app link's deflate stream costs the phone: fixtures/kit/stream.json's three busy
/// minutes inflated by the kit's `KitInflater`, as `URLSessionSocket` does, and, where Apple's
/// Compression is, each frame alone as before. Set VENDETTA_BENCHMARK=1.
final class StreamBenchmarkTests: XCTestCase {
    struct Frame {
        let length: Int
        let stream: Data
        let alone: Data
    }

    func frames() throws -> [Frame] {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/stream.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        return (fixture["frames"].array ?? []).map {
            Frame(length: Int($0["length"].number!), stream: Data(base64Encoded: $0["stream"].string!)!,
                  alone: Data(base64Encoded: $0["alone"].string!)!)
        }
    }

    /// Always: the stream inflates to every frame, in order.
    func testTheStreamInflatesEveryFrame() throws {
        let frames = try frames()
        XCTAssertFalse(frames.isEmpty)
        let inflater = KitInflater()
        for frame in frames {
            XCTAssertEqual(inflater.frame(bytes: frame.stream)?.utf8.count, frame.length)
        }
    }

    func testBenchmarkStream() throws {
        guard ProcessInfo.processInfo.environment["VENDETTA_BENCHMARK"] != nil else { throw XCTSkip("VENDETTA_BENCHMARK") }
        let frames = try frames()
        let stream = frames.reduce(0) { $0 + $1.stream.count }, alone = frames.reduce(0) { $0 + $1.alone.count }
        print("benchmark stream: \(frames.count) frames, \(stream) B as a stream, \(alone) B deflated alone")
        Bench.time("kit stream inflate, 3 busy minutes", runs: 20) {
            let inflater = KitInflater()
            for frame in frames { _ = inflater.frame(bytes: frame.stream) }
        }
        #if canImport(Darwin)
            Bench.time("per-frame inflate, 3 busy minutes", runs: 20) {
                for frame in frames { _ = try? (frame.alone as NSData).decompressed(using: .zlib) }
            }
        #endif
    }
}
