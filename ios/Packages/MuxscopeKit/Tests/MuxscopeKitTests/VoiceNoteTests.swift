import XCTest

@testable import MuxscopeKit

final class VoiceNoteTests: XCTestCase {
    /// Before the server says otherwise a note runs five minutes; the time
    /// left shows in its last minute, rounded up, and reads 0:00 at the end.
    func testTheTimeLeftShowsInTheLastMinute() {
        XCTAssertEqual(VoiceLimit.standard, 300)
        XCTAssertNil(VoiceLimit.remaining(elapsed: 0, limit: 300))
        XCTAssertNil(VoiceLimit.remaining(elapsed: 239.9, limit: 300))
        XCTAssertEqual(VoiceLimit.remaining(elapsed: 240, limit: 300), 60)
        XCTAssertEqual(VoiceLimit.remaining(elapsed: 257.2, limit: 300), 43)
        XCTAssertEqual(VoiceLimit.remaining(elapsed: 300, limit: 300), 0)
        XCTAssertEqual(VoiceLimit.remaining(elapsed: 312, limit: 300), 0)
        // A limit under a minute shows its time from the start.
        XCTAssertEqual(VoiceLimit.remaining(elapsed: 0, limit: 8), 8)
        XCTAssertEqual(VoiceLimit.remaining(elapsed: 840, limit: 900), 60)
        XCTAssertEqual(VoiceLimit.label(60), "1:00 left")
        XCTAssertEqual(VoiceLimit.label(7), "0:07 left")
    }

    /// The newest 20 stay for a week; the rest go.
    func testKeptNotesAreTheNewestTwentyOfTheWeek() {
        let now = Date(timeIntervalSince1970: 10_000_000)
        let notes = (0..<25).map { (id: "v\($0)", saved: now.addingTimeInterval(-Double($0) * 60)) }
        XCTAssertEqual(Set(KeptVoice.expired(notes, now: now)), Set((20..<25).map { "v\($0)" }))
        let old = [(id: "fresh", saved: now.addingTimeInterval(-3600)), (id: "stale", saved: now.addingTimeInterval(-8 * 24 * 3600))]
        XCTAssertEqual(KeptVoice.expired(old, now: now), ["stale"])
        XCTAssertEqual(KeptVoice.expired([], now: now), [])
    }

    func voice(_ id: String, blob: String, delivery: Delivery? = nil, transcript: String? = nil, from: Sender = .owner) -> Message {
        Message(
            id: id, topic: "t", from: from, ts: 1, kind: .voice, text: "",
            blobs: [Blob(id: blob, mime: "audio/mp4", size: 10, duration: 3)], delivery: delivery, transcript: transcript)
    }

    /// A note is settled once Muxscope accepts it or its transcript arrives;
    /// until then, or when refused, it stays kept. Copies not yet sent are
    /// kept by their own rule.
    func testANoteIsKeptUntilAcceptedOrTranscribed() throws {
        var state = ChatState()
        state.upsert(voice("1", blob: "b1", delivery: .queued))
        state.upsert(voice("2", blob: "b2", delivery: .queued))
        state.upsert(voice("3", blob: "local-c-0", delivery: .queued))
        let accept: JSON = ["type": "outcome", "seq": 1, "topic": "t", "id": "1", "outcome": "accepted"]
        _ = state.apply(accept)
        XCTAssertEqual(KeptVoice.settled(by: [accept], in: state), ["b1"])
        let reject: JSON = ["type": "outcome", "seq": 2, "topic": "t", "id": "2", "outcome": "rejected"]
        _ = state.apply(reject)
        XCTAssertEqual(KeptVoice.settled(by: [reject], in: state), [])
        XCTAssertFalse(KeptVoice.settled(try XCTUnwrap(state.find("t", id: "3"))))
        // A transcript edit settles it, accepted or not.
        XCTAssertTrue(KeptVoice.settled(voice("2", blob: "b2", delivery: .rejected, transcript: "hello")))
        // Only the owner's voice notes are kept.
        XCTAssertFalse(KeptVoice.settled(voice("4", blob: "b4", delivery: .accepted, from: .agent)))
        XCTAssertEqual(KeptVoice.settled(by: [["type": "pong"]], in: state), [])
    }
}
