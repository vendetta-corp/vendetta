import XCTest

@testable import VendettaKit

final class ElapsedTests: XCTestCase {
    func testTheWorkingLineSaysHowLongTheTurnHasTaken() {
        XCTAssertEqual(Elapsed.text(0), "0s")
        XCTAssertEqual(Elapsed.text(12.9), "12s")
        XCTAssertEqual(Elapsed.text(80), "1m 20s")
        XCTAssertEqual(Elapsed.text(3780), "1h 3m")
        XCTAssertEqual(Elapsed.text(-5), "0s")
    }

    func testATurnStartsAtTheOwnersPromptElseWhenTheAppSawItRunning() throws {
        func message(_ id: String, _ from: String, _ ts: Int64, format: String = "markdown") throws -> Message {
            try XCTUnwrap(
                Message(json: wire([
                    "id": .string(id), "topic": "t", "from": .string(from), "ts": .number(Double(ts)), "text": "x",
                    "format": .string(format),
                ])))
        }
        let seen = Date(timeIntervalSince1970: 100)
        let prompt = try message("1", "owner", 40_000)
        // The prompt began this turn: its time.
        XCTAssertEqual(Elapsed.turnStart([prompt], seen: seen), prompt.date)
        let progress = try message("2", "agent", 50_000, format: "progress")
        XCTAssertEqual(Elapsed.turnStart([prompt, progress], seen: seen), prompt.date)
        // A final reply after it: that prompt's turn ended; this one began when seen.
        let reply = try message("3", "agent", 60_000)
        XCTAssertEqual(Elapsed.turnStart([prompt, reply], seen: seen), seen)
        XCTAssertEqual(Elapsed.turnStart([], seen: seen), seen)
        // Never later than first seen running.
        XCTAssertEqual(Elapsed.turnStart([try message("4", "owner", 200_000)], seen: seen), seen)
        // The worker says when the turn began: that, whatever the messages, so a turn
        // a manager or background work started counts from its start on every open.
        let started = Date(timeIntervalSince1970: 70)
        XCTAssertEqual(Elapsed.turnStart([prompt, reply], seen: seen, started: 70_000), started)
        XCTAssertEqual(Elapsed.turnStart([], seen: seen, started: 70_000), started)
    }
}
