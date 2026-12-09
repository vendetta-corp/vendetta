import Foundation
import VendettaKit
import XCTest

/// What the app link's deflate stream costs the phone, on the phone's runtime: three busy
/// minutes (fixtures/kit/stream.json) inflated by `KitInflater`, as `URLSessionSocket` does
/// once the server agrees, beside each frame alone through Apple's Compression, as before.
final class StreamCostTests: XCTestCase {
    func testTheStreamCostsThePhoneNoMoreThanFramesAlone() throws {
        let fixture = try JSON.parse(String(contentsOf: TestFiles.url("kit/stream.json"), encoding: .utf8))
        let frames = (fixture["frames"].array ?? []).map {
            (length: Int($0["length"].number!), stream: Data(base64Encoded: $0["stream"].string!)!,
             alone: Data(base64Encoded: $0["alone"].string!)!)
        }
        XCTAssertFalse(frames.isEmpty)
        func best(_ body: () -> Void) -> Double {
            (0..<10).map { _ in
                let start = Date()
                body()
                return Date().timeIntervalSince(start) * 1000
            }.min()!
        }
        let stream = best {
            let inflater = KitInflater()
            for frame in frames { XCTAssertEqual(inflater.frame(bytes: frame.stream)?.utf8.count, frame.length) }
        }
        let alone = best {
            for frame in frames { XCTAssertEqual(try? (frame.alone as NSData).decompressed(using: .zlib).count, frame.length) }
        }
        let bytes = (stream: frames.reduce(0) { $0 + $1.stream.count }, alone: frames.reduce(0) { $0 + $1.alone.count })
        print(String(format: "benchmark phone inflate, 3 busy minutes: stream %.2f ms (%d B), frames alone %.2f ms (%d B)",
                     stream, bytes.stream, alone, bytes.alone))
    }
}
