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

final class VoiceFeatureTests: XCTestCase {
    func features(_ extra: [String: JSON]) -> JSON {
        var value: [String: JSON] = ["personal_hub": false, "narration": false, "narration_rewrite": false]
        for (key, item) in extra { value[key] = item }
        return .object(value)
    }

    /// The limit and transcription come with each welcome and snapshot; the
    /// last seen is kept, saved with the state.
    func testTheServersVoiceLimitAndTranscriptionAreKept() throws {
        var state = ChatState()
        XCTAssertNil(state.voiceMaxSeconds)
        XCTAssertFalse(state.transcription, "no voice until Muxscope says it transcribes")
        XCTAssertEqual(VoiceLimit.seconds(server: state.voiceMaxSeconds), 300)
        _ = state.apply(["type": "welcome", "epoch": "e", "seq": 1, "device": "d",
                         "features": features(["voice_max_seconds": 900, "transcription": true])])
        XCTAssertEqual(state.voiceMaxSeconds, 900)
        XCTAssertEqual(VoiceLimit.seconds(server: state.voiceMaxSeconds), 900)
        _ = state.apply(["type": "snapshot", "epoch": "e", "seq": 2, "device": "d",
                         "features": features(["voice_max_seconds": 600, "transcription": false])])
        XCTAssertEqual(state.voiceMaxSeconds, 600)
        XCTAssertFalse(state.transcription)
        XCTAssertFalse(Listing(state).transcription)
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertEqual(saved.voiceMaxSeconds, 600)
        XCTAssertFalse(saved.transcription)
        // A server that does not say it transcribes offers no voice.
        _ = state.apply(["type": "welcome", "epoch": "e", "seq": 3, "device": "d",
                         "features": features(["voice_max_seconds": 1800])])
        XCTAssertFalse(state.transcription)
        XCTAssertEqual(state.voiceMaxSeconds, 1800)
    }

    /// Features without the limit do not decode, so none of them apply: frames must send it.
    func testFeaturesWithoutTheLimitApplyNothing() {
        var state = ChatState()
        _ = state.apply(["type": "welcome", "epoch": "e", "seq": 1, "device": "d",
                         "features": features(["personal_hub": true])])
        XCTAssertFalse(state.personalHub)
        XCTAssertNil(state.voiceMaxSeconds)
    }
}

final class VoiceMenuTests: XCTestCase {
    /// Where Muxscope transcribes nothing, no menu offers a voice note.
    func testMenusOfferNoVoiceNoteWithoutTranscription() {
        let chat = Topic(id: "t", title: "Fix", state: .running)
        XCTAssertTrue(ChatAction.menu(for: chat, interrupt: false, pinned: false).joined().contains(.voiceNote))
        XCTAssertFalse(ChatAction.menu(for: chat, interrupt: false, pinned: false, voice: false).joined().contains(.voiceNote))
        XCTAssertEqual(ChatAction.menu(for: chat, interrupt: true, pinned: false, open: true, voice: false).first, [.open])
    }
}

final class SharedVoiceTimeTests: XCTestCase {
    func clip(_ seconds: Int) -> Blob { Blob(id: UUID().uuidString, mime: "audio/mp4", size: 1000, duration: seconds) }

    /// A send's recordings share Muxscope's limit: a new remark gets what the
    /// others leave, one recorded again gets its own time back, and none is
    /// left once they take it all.
    func testASendsRecordingsShareTheLimit() {
        var draft = MarkDraft(message: "1", topic: "t", blobs: ["m-a"])
        XCTAssertEqual(draft.voiceSecondsLeft(maxSeconds: 30), 30)
        let first = clip(12)
        draft.add(Mark(blob: "m-a", region: .rect(MarkRect(x: 0, y: 0, w: 0.1, h: 0.1)), voice: first))
        draft.add(Mark(blob: "m-a", region: .rect(MarkRect(x: 0.5, y: 0.5, w: 0.1, h: 0.1))))
        XCTAssertEqual(draft.voiceSecondsLeft(maxSeconds: 30), 18)
        XCTAssertEqual(draft.voiceSecondsLeft(maxSeconds: 30, replacing: first), 30)
        draft.replyVoice = clip(18)
        XCTAssertEqual(draft.voiceSecondsLeft(maxSeconds: 30), 0)
        XCTAssertNil(draft.voiceProblem(maxSeconds: 30), "exactly the limit goes")
        draft.replyVoice = clip(25)
        XCTAssertEqual(draft.voiceSecondsLeft(maxSeconds: 30), 0)
        XCTAssertNotNil(draft.voiceProblem(maxSeconds: 30))
    }
}
