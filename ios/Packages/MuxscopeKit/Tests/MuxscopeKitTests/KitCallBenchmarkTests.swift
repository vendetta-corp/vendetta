import Foundation
import XCTest

@testable import MuxscopeKit

/// What one call into the Rust kit costs through UniFFI, by what crosses:
/// nothing, numbers, a record, and strings of growing size. Set
/// MUXSCOPE_BENCHMARK=1 and build with `-c release -Xswiftc -enable-testing`.
final class KitCallBenchmarkTests: XCTestCase {
    override func setUpWithError() throws {
        guard ProcessInfo.processInfo.environment["MUXSCOPE_BENCHMARK"] != nil else {
            throw XCTSkip("set MUXSCOPE_BENCHMARK=1 to time the kit")
        }
    }

    func testBenchmarkKitCalls() {
        let n = 100_000
        KitBenchmarkTests.each("kit call: kitVersion (string out)", count: n) { for _ in 0..<n { keep(kitVersion()) } }
        KitBenchmarkTests.each("kit call: canvasDotSpacing (f64 in, f64 out)", count: n) {
            for i in 0..<n { keep(canvasDotSpacing(zoom: Double(i % 100) / 50)) }
        }
        let point = KitPoint(x: 1800, y: -900)
        KitBenchmarkTests.each("kit call: canvasGlideTravel (record in, record out)", count: n) {
            for i in 0..<n { keep(canvasGlideTravel(velocity: point, t: Double(i) / Double(n))) }
        }
        for size in [16, 512, 5_500] {
            let text = String(repeating: "deploy the cache ", count: size / 17 + 1).prefix(size)
            let string = String(text)
            let count = size > 1000 ? 10_000 : n
            KitBenchmarkTests.each("kit call: foldMatches, \(size) B text", count: count) {
                for _ in 0..<count { keep(foldMatches(query: "café", text: string)) }
            }
            KitBenchmarkTests.each("kit call: markNoteLength, \(size) B (string in, u32 out)", count: count) {
                for _ in 0..<count { keep(markNoteLength(note: string)) }
            }
        }
        let fields = ["Agent 12 deploy cache", "project-3 · Claude"]
        KitBenchmarkTests.each("kit call: mentionMatches (2 strings in)", count: n) {
            for _ in 0..<n { keep(mentionMatches(fields: fields, term: "dep")) }
        }
    }
}
