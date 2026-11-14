import XCTest

@testable import MuxscopeKit

final class MarkTests: XCTestCase {
    let video = Blob(id: "m-video", mime: "video/mp4", size: 100, width: 1920, height: 1080, durationMs: 12_480)
    let photo = Blob(id: "m-photo", mime: "image/png", size: 100, width: 1600, height: 900)
    let rect = MarkRegion.rect(MarkRect(x: 0.1, y: 0.2, w: 0.3, h: 0.3))

    func draft() -> MarkDraft { MarkDraft(message: "1", topic: "42", blobs: [video.id, photo.id]) }

    func testMarksAreNumberedByMediaThenTimeThenCreation() {
        var draft = draft()
        draft.add(Mark(blob: photo.id, note: "label", region: rect))
        draft.add(Mark(blob: video.id, note: "slower", time: .segment(start: 5000, end: 7500)))
        draft.add(Mark(blob: video.id, note: "logo", time: .at(3200), region: rect))
        draft.add(Mark(blob: photo.id, note: "axis", region: rect))
        XCTAssertEqual(draft.marks.map(\.note), ["logo", "slower", "label", "axis"])
        XCTAssertEqual(draft.marks.map(\.number), [1, 2, 3, 4])
        // Deleting one renumbers the rest.
        draft.remove(draft.marks[0].id)
        XCTAssertEqual(draft.marks.map(\.note), ["slower", "label", "axis"])
        XCTAssertEqual(draft.marks.map(\.number), [1, 2, 3])
        // Moving a mark in time moves its number.
        var slower = draft.marks[0]
        slower.time = .segment(start: 100, end: 200)
        draft.update(slower)
        XCTAssertEqual(draft.marks[0].note, "slower")
    }

    func testPicturesGroupMarksByPhotoAndFrame() {
        var draft = draft()
        draft.add(Mark(blob: video.id, note: "a", time: .at(3200), region: rect))
        draft.add(Mark(blob: video.id, note: "b", time: .segment(start: 3200, end: 4000)))
        draft.add(Mark(blob: video.id, note: "c", time: .segment(start: 8000, end: 9000)))
        draft.add(Mark(blob: video.id, note: "d", time: .at(10_000)))
        draft.add(Mark(blob: photo.id, note: "e", region: rect))
        draft.add(Mark(blob: photo.id, note: "f", region: .stroke(MarkStroke(width: 0.02, points: [MarkPoint(0.1, 0.1), MarkPoint(0.2, 0.2)]))))
        XCTAssertEqual(
            draft.pictures,
            [
                MarkPicture(blob: video.id, timeMs: 3200, numbers: [1, 2]),
                MarkPicture(blob: video.id, timeMs: 10_000, numbers: [4]),
                MarkPicture(blob: photo.id, timeMs: nil, numbers: [5, 6]),
            ])
        XCTAssertNil(draft.problem(media: [video, photo]))
    }

    func testTooManyFramesDropFrameOnlyPicturesFirst() {
        var draft = draft()
        for index in 0..<9 { draft.add(Mark(blob: video.id, time: .at(index * 1000), region: rect)) }
        draft.add(Mark(blob: video.id, time: .at(11_000)))
        draft.add(Mark(blob: photo.id, region: rect))
        XCTAssertEqual(draft.pictures.count, 10)
        XCTAssertFalse(draft.pictures.contains { $0.timeMs == 11_000 })
        XCTAssertNil(draft.problem(media: [video, photo]))
        draft.add(Mark(blob: video.id, time: .at(12_000), region: rect))
        XCTAssertNotNil(draft.problem(media: [video, photo]))
    }

    func testProblemsMirrorTheServersRules() {
        var draft = draft()
        XCTAssertEqual(draft.problem(media: [video, photo]), "Add a mark first.")
        draft.add(Mark(blob: photo.id, time: .at(10), region: rect))
        XCTAssertEqual(draft.problem(media: [video, photo]), "Mark 1 can't have a time on a photo.")
        draft = self.draft()
        draft.add(Mark(blob: photo.id))
        XCTAssertEqual(draft.problem(media: [video, photo]), "Mark 1 needs a place on the photo.")
        draft = self.draft()
        draft.add(Mark(blob: video.id, region: rect))
        XCTAssertEqual(draft.problem(media: [video, photo]), "Mark 1 needs a time.")
        draft = self.draft()
        draft.add(Mark(blob: video.id, time: .at(20_000)))
        XCTAssertEqual(draft.problem(media: [video, photo]), "Mark 1 is past the video's end.")
        draft = self.draft()
        draft.add(Mark(blob: video.id, note: String(repeating: "x", count: 1001), time: .at(1)))
        XCTAssertNotNil(draft.problem(media: [video, photo]))
        draft = self.draft()
        draft.add(Mark(blob: video.id, note: "line\nnext", time: .at(1)))
        XCTAssertNil(draft.problem(media: [video, photo]))
        draft.add(Mark(blob: video.id, note: "tab\there", time: .at(1)))
        XCTAssertNotNil(draft.problem(media: [video, photo]))
    }

    func testStrokesSimplifyToTheBound() {
        let points = (0..<500).map { index -> MarkPoint in
            let t = Double(index) / 499
            return MarkPoint(0.1 + 0.8 * t, 0.5 + 0.3 * sin(t * 12))
        }
        let stroke = MarkStroke(width: 0.03, points: points).simplified(aspect: 16 / 9)
        XCTAssertLessThanOrEqual(stroke.points.count, MarkStroke.maxPoints)
        XCTAssertGreaterThanOrEqual(stroke.points.count, 10)
        XCTAssertEqual(stroke.points.first, points.first)
        XCTAssertEqual(stroke.points.last, points.last)
        XCTAssertTrue(stroke.isValid)
        // A tap leaves two points, and points outside are pulled in.
        XCTAssertEqual(MarkStroke(width: 0.5, points: [MarkPoint(1.2, -0.1)]).simplified().points.count, 2)
        XCTAssertTrue(MarkStroke(width: 0.5, points: [MarkPoint(1.2, -0.1)]).simplified().isValid)
    }

    func testStrokeBoundsWidenByHalfItsWidth() {
        let stroke = MarkStroke(width: 0.02, points: [MarkPoint(0.30, 0.10), MarkPoint(0.48, 0.22)])
        let bounds = stroke.bounds(aspect: 16 / 9)
        XCTAssertEqual(bounds.x, 0.29, accuracy: 1e-9)
        XCTAssertEqual(bounds.w, 0.20, accuracy: 1e-9)
        XCTAssertEqual(bounds.y, 0.10 - 0.01 * 16 / 9, accuracy: 1e-9)
    }

    func testJSONIsWhatSendTakes() {
        var draft = draft()
        draft.add(Mark(blob: video.id, note: "slower", time: .segment(start: 5000, end: 7500)))
        draft.add(
            Mark(blob: photo.id, note: "axis", region: .stroke(MarkStroke(width: 0.02, points: [MarkPoint(0.3, 0.1), MarkPoint(0.32, 0.12)]))))
        XCTAssertEqual(
            JSON.array(draft.marks.map(\.json)),
            [
                ["number": 1, "blob": "m-video", "note": "slower", "start_ms": 5000, "end_ms": 7500],
                ["number": 2, "blob": "m-photo", "note": "axis", "stroke": ["width": .number(0.02), "points": [[.number(0.3), .number(0.1)], [.number(0.32), .number(0.12)]]]],
            ])
    }

    func testDraftsRoundTrip() throws {
        var draft = draft()
        draft.add(Mark(blob: video.id, note: "a", time: .at(1), region: rect))
        draft.text = "Fix these"
        let decoded = try JSONDecoder().decode(MarkDraft.self, from: JSONEncoder().encode(draft))
        XCTAssertEqual(decoded, draft)
    }

    func testTimesRead() {
        XCTAssertEqual(MarkFormat.time(3200), "0:03.2")
        XCTAssertEqual(MarkFormat.time(3_723_500), "1:02:03.5")
        XCTAssertEqual(MarkFormat.duration(12_480), "0:12")
        XCTAssertEqual(MarkFormat.duration(59_600), "1:00")
    }

    func testVideosGroupWithPhotosIntoAlbums() {
        let a = Message(id: "1", topic: "t", from: .agent, ts: 1, kind: .image, text: "", blobs: [photo])
        let b = Message(id: "2", topic: "t", from: .agent, ts: 2, kind: .video, text: "", blobs: [video])
        let grouped = Message.groupingImages([a, b])
        XCTAssertEqual(grouped.count, 1)
        XCTAssertEqual(grouped[0].media.map(\.id), [photo.id, video.id])
        XCTAssertEqual(b.preview, "Video")
    }
}

final class MediaGrantTests: XCTestCase {
    func testURLsResolveAgainstTheEndpointsOrigin() throws {
        let endpoint = URL(string: "wss://box.tail.ts.net:8743/v1?x=1")!
        let frame: JSON = ["type": "media_result", "request": "7", "ok": true, "url": "/media/q5H0Xw/intro%20one.mp4", "expires_ms": 1_793_962_800_000]
        let (request, grant) = try XCTUnwrap(MediaGrant.parse(frame, endpoint: endpoint))
        XCTAssertEqual(request, "7")
        XCTAssertEqual(grant, .url(URL(string: "https://box.tail.ts.net:8743/media/q5H0Xw/intro%20one.mp4")!, expires: Date(timeIntervalSince1970: 1_793_962_800)))
        XCTAssertEqual(MediaGrant.resolve("/media/a/b.mp4", endpoint: URL(string: "ws://127.0.0.1:8743/v1")!)?.absoluteString, "http://127.0.0.1:8743/media/a/b.mp4")
    }

    func testGoneAndRefusalsAreTold() {
        let gone: JSON = ["type": "media_result", "request": "8", "ok": false, "gone": true, "message": "This video is no longer kept"]
        XCTAssertEqual(MediaGrant.parse(gone, endpoint: nil)?.grant, .gone("This video is no longer kept"))
        let refused: JSON = ["type": "media_result", "request": "9", "ok": false, "message": "Unknown"]
        XCTAssertEqual(MediaGrant.parse(refused, endpoint: nil)?.grant, .refused("Unknown"))
        XCTAssertNil(MediaGrant.parse(["type": "blob"], endpoint: nil))
    }
}

final class VideoDecodingTests: XCTestCase {
    func message(_ text: String) throws -> Message { try XCTUnwrap(Message(json: JSON.parse(text))) }

    func testVideosAndMarksDecode() throws {
        let video = try message("""
            {"id":"1793959200123","topic":"42","from":"agent","ts":1793959200123,"kind":"video","text":"","format":"plain",
             "blobs":[{"id":"m-3f2a","mime":"video/mp4","size":4812733,"width":1920,"height":1080,"duration_ms":12480,"file_name":"intro.mp4"}]}
            """)
        XCTAssertEqual(video.kind, .video)
        XCTAssertEqual(video.media.first?.durationMs, 12480)
        XCTAssertTrue(video.media.first?.isVideo == true)
        XCTAssertTrue(video.isImagesOnly)

        let owner = try message("""
            {"id":"1793959300001","topic":"42","from":"owner","ts":1793959300001,"kind":"text","text":"Close.","format":"plain",
             "reply_to":"1793959200123","client_id":"c-81",
             "marks":[{"number":1,"blob":"m-3f2a","note":"Logo","at_ms":3200,"rect":{"x":0.1,"y":0.2,"w":0.32,"h":0.35}},
                      {"number":2,"blob":"m-3f2a","note":"Slower","start_ms":5000,"end_ms":7500},
                      {"number":3,"blob":"m-9b1e","note":"Axis","stroke":{"width":0.02,"points":[[0.3,0.1],[0.32,0.12]]}}],
             "marked":[{"id":"m-3f2a","mime":"video/mp4","size":4812733,"width":1920,"height":1080,"duration_ms":12480},
                       {"id":"m-9b1e","mime":"image/png","size":0,"width":1600,"height":900}]}
            """)
        let marks = try XCTUnwrap(owner.marks)
        XCTAssertEqual(marks.map(\.number), [1, 2, 3])
        XCTAssertEqual(marks[0].time, .at(3200))
        XCTAssertEqual(marks[0].region, .rect(MarkRect(x: 0.1, y: 0.2, w: 0.32, h: 0.35)))
        XCTAssertEqual(marks[1].time, .segment(start: 5000, end: 7500))
        XCTAssertNil(marks[1].region)
        XCTAssertEqual(marks[2].region, .stroke(MarkStroke(width: 0.02, points: [MarkPoint(0.3, 0.1), MarkPoint(0.32, 0.12)])))
        XCTAssertEqual(owner.marked?.map(\.id), ["m-3f2a", "m-9b1e"])
        XCTAssertEqual(owner.marked?.last?.isGone, true)
        XCTAssertTrue(owner.media.isEmpty)
    }

    func testAHistoryReplyCarriesItsVideosAsBlobs() throws {
        let reply = try message("""
            {"id":"1","topic":"42","from":"agent","ts":1,"kind":"text","text":"Here it is","format":"markdown","history":true,
             "blobs":[{"id":"m-3f2a","mime":"video/quicktime","size":10,"duration_ms":1000}]}
            """)
        XCTAssertEqual(reply.media.map(\.id), ["m-3f2a"])
        XCTAssertFalse(reply.isImagesOnly)
    }
}

final class MarkedMessageTests: XCTestCase {
    func testAMarkedReplyWithoutWordsIsNotBlank() {
        var message = Message(id: "1", topic: "t", from: .owner, ts: 1, text: "")
        XCTAssertTrue(message.isBlank)
        message.marks = [Mark(blob: "m-a", note: "", region: .rect(MarkRect(x: 0, y: 0, w: 0.5, h: 0.5)))]
        XCTAssertFalse(message.isBlank)
        XCTAssertEqual(message.preview, "1 mark")
    }
}

final class SpokenTests: XCTestCase {
    func testASpokenReplyIsContentAndDecodes() throws {
        let message = try XCTUnwrap(Message(json: JSON.parse("""
            {"id":"9","topic":"42","from":"owner","ts":9,"kind":"text","text":"","format":"plain","reply_to":"1",
             "marks":[{"number":1,"blob":"m-a","note":"","at_ms":10}],
             "spoken":[{"mark":1,"blob":{"id":"b-v1","mime":"audio/mp4","size":2000,"duration":3},"transcript":"slower here"},
                       {"blob":{"id":"b-v2","mime":"audio/mp4","size":3000,"duration":4}}]}
            """)))
        XCTAssertFalse(message.isBlank)
        let spoken = try XCTUnwrap(message.spoken)
        XCTAssertEqual(spoken[0].mark, 1)
        XCTAssertEqual(spoken[0].transcript, "slower here")
        XCTAssertEqual(spoken[1].mark, nil)
        XCTAssertEqual(spoken[1].blob?.duration, 4)
        XCTAssertEqual(message.preview, "Voice message")
        var only = Message(id: "2", topic: "t", from: .owner, ts: 1, text: "")
        only.spoken = [Spoken(mark: nil, blob: nil, transcript: "fix it")]
        XCTAssertFalse(only.isBlank)
        XCTAssertEqual(only.preview, "🎤 fix it")
    }

    func testTranscriptionFeatureIsKept() throws {
        var state = ChatState()
        _ = state.apply(try JSON.parse(#"{"type":"snapshot","seq":1,"device":"d","epoch":"a","features":{"personal_hub":false,"narration":false,"narration_rewrite":false,"transcription":true,"voice_max_seconds":900},"groups":[],"topics":[],"messages":[]}"#))
        XCTAssertTrue(state.transcription)
        let saved = try JSONDecoder().decode(ChatState.self, from: JSONEncoder().encode(state))
        XCTAssertTrue(saved.transcription)
    }

    func testAFeaturesEventChangesVoiceWhileConnected() throws {
        var state = ChatState()
        _ = state.apply(try JSON.parse(#"{"type":"snapshot","seq":1,"device":"d","epoch":"a","features":{"personal_hub":false,"narration":false,"narration_rewrite":false,"transcription":false,"voice_max_seconds":900},"groups":[],"topics":[],"messages":[]}"#))
        XCTAssertFalse(state.transcription)
        _ = state.apply(try JSON.parse(#"{"type":"features","seq":2,"features":{"personal_hub":false,"narration":true,"narration_rewrite":false,"transcription":true,"voice_max_seconds":900}}"#))
        XCTAssertTrue(state.transcription)
        XCTAssertTrue(state.narration)
        // A replayed one changes nothing.
        _ = state.apply(try JSON.parse(#"{"type":"features","seq":2,"features":{"personal_hub":false,"narration":false,"narration_rewrite":false,"transcription":false,"voice_max_seconds":900}}"#))
        XCTAssertTrue(state.transcription)
        _ = state.apply(try JSON.parse(#"{"type":"features","seq":3,"features":{"personal_hub":false,"narration":false,"narration_rewrite":false,"transcription":false,"voice_max_seconds":900}}"#))
        XCTAssertFalse(state.transcription)
        XCTAssertFalse(state.narration)
    }
}

final class VoiceLimitTests: XCTestCase {
    func testRecordingsAreCheckedTogether() {
        var draft = MarkDraft(message: "1", topic: "t", blobs: ["m-a"])
        func clip(_ seconds: Int, _ bytes: Int = 1000) -> Blob { Blob(id: UUID().uuidString, mime: "audio/mp4", size: bytes, duration: seconds) }
        for _ in 0..<3 { draft.add(Mark(blob: "m-a", region: .rect(MarkRect(x: 0, y: 0, w: 0.1, h: 0.1)), voice: clip(290))) }
        XCTAssertNil(draft.voiceProblem(maxSeconds: 900))
        draft.replyVoice = clip(60)
        XCTAssertNotNil(draft.voiceProblem(maxSeconds: 900), "16:30 is over 15 minutes")
        XCTAssertNil(draft.voiceProblem(maxSeconds: 1200))
        draft.replyVoice = clip(10, 17 * 1024 * 1024)
        XCTAssertNotNil(draft.voiceProblem(maxSeconds: 900))
        draft.replyVoice = nil
        XCTAssertEqual(draft.clips.count, 3)
        // Recordings never go in what `send` takes for a mark.
        XCTAssertNil(draft.marks[0].json["voice"].string)
        XCTAssertFalse(MarkDraft(message: "1", topic: nil, blobs: []).isEmpty == false)
    }
}

final class MarkSendTests: XCTestCase {
    func send(voice: Bool = true) -> MarkSend {
        let clip = Blob(id: "local-voice-1", mime: "audio/mp4", size: 10, duration: 2)
        return MarkSend(
            draft: "g1", topic: "t", replyTo: "42", text: " Fix ",
            marks: [Mark(id: "a", number: 1, blob: "m-a", region: .rect(MarkRect(x: 0, y: 0, w: 0.5, h: 0.5)), voice: voice ? clip : nil)],
            marked: [Blob(id: "m-a", mime: "image/png", size: 1)],
            replyVoice: nil)
    }

    func testOnlyAnAcceptedMessageSettlesItsSend() {
        var state = ChatState()
        state.addOutgoing(clientId: "c1", topic: "t", text: "Fix", replyTo: "42", marks: send().shownMarks)
        state.addOutgoing(clientId: "c2", topic: "t", text: "Fix", replyTo: "42", marks: send().shownMarks)
        let sends = ["c1": send(), "c2": send()]
        XCTAssertEqual(MarkSend.accepted(sends, in: state), [])
        // The hub took the send: still not settled.
        _ = state.apply(["type": "sent", "client_id": "c1", "id": "100"])
        _ = state.apply(["type": "sent", "client_id": "c2", "id": "101"])
        XCTAssertEqual(MarkSend.accepted(sends, in: state), [])
        _ = state.apply(["type": "message", "seq": 1, "message": ["id": "100", "topic": "t", "from": "owner", "ts": 1, "kind": "text", "text": "Fix", "format": "plain", "client_id": "c1"]])
        _ = state.apply(["type": "message", "seq": 2, "message": ["id": "101", "topic": "t", "from": "owner", "ts": 2, "kind": "text", "text": "Fix", "format": "plain", "client_id": "c2"]])
        _ = state.apply(["type": "outcome", "seq": 3, "topic": "t", "id": "101", "outcome": "rejected"])
        XCTAssertEqual(MarkSend.accepted(sends, in: state), [])
        _ = state.apply(["type": "outcome", "seq": 4, "topic": "t", "id": "100", "outcome": "accepted"])
        XCTAssertEqual(MarkSend.accepted(sends, in: state), ["c1"])
    }

    func testASpokenSendCarriesItsClipsAndNoText() {
        var spoken = send()
        XCTAssertEqual(spoken.voices.map(\.mark), [1])
        XCTAssertEqual(spoken.sentText, "Fix")
        XCTAssertNil(spoken.shownMarks[0].voice)
        spoken.replyVoice = Blob(id: "local-voice-2", mime: "audio/mp4", size: 10, duration: 3)
        XCTAssertEqual(spoken.voices.map(\.mark), [1, nil])
        XCTAssertEqual(spoken.sentText, "")
        let saved = try? JSONDecoder().decode(MarkSend.self, from: JSONEncoder().encode(spoken))
        XCTAssertEqual(saved, spoken)
    }
}

final class VideoFramesTests: XCTestCase {
    func testTimesStopAFrameBeforeTheEnd() {
        XCTAssertEqual(VideoFrames.last(duration: 6, durationMs: 6000, fps: 30), 6 - 0.5 / 30, accuracy: 1e-9)
        // The shorter of the player's length and Muxscope's.
        XCTAssertEqual(VideoFrames.last(duration: 6.02, durationMs: 5980, fps: 25), 5.98 - 0.02, accuracy: 1e-9)
        XCTAssertEqual(VideoFrames.last(duration: 0, durationMs: 4000, fps: 30), 4 - 0.5 / 30, accuracy: 1e-9)
        XCTAssertEqual(VideoFrames.clamp(6, duration: 6, durationMs: 6000, fps: 30), 6 - 0.5 / 30, accuracy: 1e-9)
        XCTAssertEqual(VideoFrames.clamp(-1, duration: 6, durationMs: 6000, fps: 30), 0)
        XCTAssertEqual(VideoFrames.clamp(2.5, duration: 6, durationMs: 6000, fps: 30), 2.5)
    }

    func testAPauseStandsOnTheFrameShowing() {
        // 30 fps: 1.05 s shows frame 31, read halfway through it.
        XCTAssertEqual(VideoFrames.paused(at: 1.05, duration: 6, durationMs: 6000, fps: 30), 31.5 / 30, accuracy: 1e-9)
        // A time on a frame's start is that frame, rounding aside.
        XCTAssertEqual(VideoFrames.paused(at: 31.0 / 30, duration: 6, durationMs: 6000, fps: 30), 31.5 / 30, accuracy: 1e-9)
        XCTAssertEqual(VideoFrames.paused(at: 0.4 - 1e-9, duration: 6, durationMs: 6000, fps: 25), 10.5 / 25, accuracy: 1e-9)
        XCTAssertEqual(VideoFrames.paused(at: -0.2, duration: 6, durationMs: 6000, fps: 30), 0.5 / 30, accuracy: 1e-9)
        // 29.97 fps: frame 1 starts at 1001/30000 s; its middle is well inside it.
        XCTAssertEqual(VideoFrames.paused(at: 1001.0 / 30000 + 0.004, duration: 2, durationMs: 2000, fps: 30000.0 / 1001), 1.5 * 1001 / 30000, accuracy: 1e-9)
        // Played to the end: the last frame that can be marked.
        XCTAssertEqual(VideoFrames.paused(at: 6, duration: 6, durationMs: 6000, fps: 30), 6 - 0.5 / 30, accuracy: 1e-9)
    }

    func testPlayFromTheEndStartsAgain() {
        XCTAssertEqual(VideoFrames.playStart(2.5, duration: 6, durationMs: 6000, fps: 30), 2.5)
        XCTAssertEqual(VideoFrames.playStart(6 - 1.0 / 30, duration: 6, durationMs: 6000, fps: 30), 0)
        XCTAssertEqual(VideoFrames.playStart(6, duration: 6, durationMs: 6000, fps: 30), 0)
        // A frame before the last still plays on.
        XCTAssertEqual(VideoFrames.playStart(6 - 2.0 / 30, duration: 6, durationMs: 6000, fps: 30), 6 - 2.0 / 30, accuracy: 1e-9)
        // Length not known yet: where it stands.
        XCTAssertEqual(VideoFrames.playStart(1, duration: 0, durationMs: nil, fps: 30), 1)
    }

    func testAFrameThatCantBeReadFallsBackToTheOnesBefore() {
        let attempts = VideoFrames.attempts(1, fps: 25)
        XCTAssertEqual(attempts.count, 4)
        XCTAssertEqual(attempts[0], 1)
        XCTAssertEqual(attempts[3], 1 - 3 * 0.04, accuracy: 1e-9)
        XCTAssertEqual(VideoFrames.attempts(0.02, fps: 25), [0.02, 0])
    }
}

final class NoteRuleTests: XCTestCase {
    func testNotesAreCheckedAsMuxscopeChecksThem() {
        // A family emoji is one character but five scalars (people joined by ZWJ).
        let family = "👨‍👩‍👧"
        XCTAssertEqual(family.count, 1)
        XCTAssertEqual(Mark.noteLength(family), 5)
        XCTAssertFalse(Mark.hasControl(family), "joiners are format characters, not control")
        XCTAssertFalse(Mark.hasControl("zero\u{200B}width and soft\u{00AD}hyphen"))
        XCTAssertFalse(Mark.hasControl("two\nlines"))
        XCTAssertTrue(Mark.hasControl("tab\there"))
        XCTAssertTrue(Mark.hasControl("bell\u{07}"))
        // Counted by scalars: 999 letters and a 5-scalar emoji are over.
        let long = String(repeating: "a", count: 999) + family
        XCTAssertGreaterThan(Mark.noteLength(long), Mark.maxNote)
        XCTAssertEqual(Mark.noteLength(Mark.fitted(long)), Mark.maxNote)
        var draft = MarkDraft(message: "1", topic: nil, blobs: ["m"])
        draft.add(Mark(blob: "m", note: family + " fix", region: .rect(MarkRect(x: 0, y: 0, w: 0.1, h: 0.1))))
        XCTAssertNil(draft.problem(media: [Blob(id: "m", mime: "image/png", size: 1)]))
        draft.add(Mark(blob: "m", note: long, region: .rect(MarkRect(x: 0, y: 0, w: 0.1, h: 0.1))))
        XCTAssertNotNil(draft.problem(media: [Blob(id: "m", mime: "image/png", size: 1)]))
    }
}

final class VideoKeepingTests: XCTestCase {
    func copy(_ id: String, _ mib: Int64, _ minutesAgo: Double) -> VideoKeeping.Copy {
        VideoKeeping.Copy(id: id, bytes: mib << 20, used: Date(timeIntervalSince1970: 1_000_000 - minutesAgo * 60))
    }

    func testTheLeastRecentlyUsedGoFirstUntilTheRestFit() {
        let copies = [copy("a", 400, 10), copy("b", 400, 30), copy("c", 400, 1), copy("d", 100, 60)]
        // 1300 MiB over a 1 GiB cap: d (oldest) then b go, leaving 800.
        XCTAssertEqual(VideoKeeping.evictions(copies), ["d", "b"])
        XCTAssertEqual(VideoKeeping.evictions(copies, cap: 2 << 30), [])
    }

    func testOneKeptOrPlayingStays() {
        let copies = [copy("old", 700, 60), copy("new", 700, 0)]
        XCTAssertEqual(VideoKeeping.evictions(copies, keep: ["old"]), ["new"])
        XCTAssertEqual(VideoKeeping.evictions(copies, keep: ["old", "new"]), [])
    }

    func testOnlyAWholeDownloadIsKept() {
        XCTAssertTrue(VideoKeeping.whole(bytes: 2048, size: 2048))
        XCTAssertFalse(VideoKeeping.whole(bytes: 1024, size: 2048))
        XCTAssertFalse(VideoKeeping.whole(bytes: 4096, size: 2048))
        XCTAssertFalse(VideoKeeping.whole(bytes: 0, size: 0))
    }

    /// A download cut mid-way goes on from what it has, only when the
    /// server answers from exactly there.
    func testADownloadGoesOnOnlyFromWhereItStopped() {
        XCTAssertEqual(VideoKeeping.answer(status: 206, contentRange: "bytes 3145728-8072967/8072968", offset: 3_145_728), .append)
        XCTAssertEqual(VideoKeeping.answer(status: 206, contentRange: "bytes 0-9/10", offset: 0), .append)
        XCTAssertEqual(VideoKeeping.answer(status: 206, contentRange: "bytes 0-9/10", offset: 4), .refused)
        XCTAssertEqual(VideoKeeping.answer(status: 206, contentRange: nil, offset: 4), .refused)
        XCTAssertEqual(VideoKeeping.answer(status: 206, contentRange: "bytes */10", offset: 4), .refused)
        // The whole file instead: start again.
        XCTAssertEqual(VideoKeeping.answer(status: 200, contentRange: nil, offset: 4), .restart)
        for status in [404, 410, 416, 503] {
            XCTAssertEqual(VideoKeeping.answer(status: status, contentRange: nil, offset: 4), .refused)
        }
        XCTAssertEqual((1...6).map(VideoKeeping.backoff), [1, 2, 4, 8, 8, 8])
    }
}

final class MarkGroupTests: XCTestCase {
    func message(_ id: String, _ from: Sender = .agent, _ text: String = "", blobs: [String] = [], history: Bool = false) -> Message {
        var message = Message(id: id, topic: "t", from: from, ts: Int64(id) ?? 0, kind: blobs.isEmpty ? .text : .album, text: text, format: .markdown)
        message.blobs = blobs.map { Blob(id: $0, mime: $0.hasPrefix("v") ? "video/mp4" : "image/png", size: 1) }
        if history { message.history = true }
        return message
    }

    func testEachReplyIsItsOwnGroup() {
        let groups = MarkGroups.groups([
            message("1", .owner, "Make two cuts"),
            message("2", .agent, "First cut"), message("3", blobs: ["p1"]), message("4", blobs: ["v1"]),
            message("5", .agent, "Second cut"), message("6", blobs: ["p2"]), message("7", blobs: ["v2"]),
        ])
        XCTAssertEqual(["2", "3", "4"].map { groups[$0] }, ["2", "2", "2"])
        XCTAssertEqual(["5", "6", "7"].map { groups[$0] }, ["5", "5", "5"])
    }

    func testAReplysLabelledAudioFilesStayWithIt() {
        var labelled = message("3", .agent, "soft", blobs: ["a1"])
        labelled.kind = .audio
        labelled.blobs = [Blob(id: "m-a1", mime: "audio/wav", size: 1)]
        var plain = message("4", .agent, "", blobs: ["a2"])
        plain.kind = .audio
        plain.blobs = [Blob(id: "m-a2", mime: "audio/mpeg", size: 1)]
        let groups = MarkGroups.groups([message("1", .agent, "Samples"), message("2", blobs: ["v1"]), labelled, plain, message("5", .agent, "Next")])
        XCTAssertEqual(["2", "3", "4"].map { groups[$0] }, ["1", "1", "1"])
        XCTAssertEqual(groups["5"], "5")
    }

    func testProgressOrAnotherSenderEndsAGroup() {
        let groups = MarkGroups.groups([
            message("1", .agent, "Here it is"), message("2", blobs: ["p1"]),
            message("3", .agent, "Still rendering the second"), message("4", blobs: ["v1"]),
            message("5", .owner, "", blobs: ["p9"]), message("6", .agent, "", blobs: ["v2"]),
        ])
        XCTAssertEqual(groups["2"], "1")
        XCTAssertEqual(groups["4"], "3")
        XCTAssertEqual(groups["5"], "5")
        XCTAssertEqual(groups["6"], "6")
    }

    func testAHistoryCopyHoldsItsOwnMedia() {
        let groups = MarkGroups.groups([
            message("1", .agent, "Old cut", blobs: ["p1", "v1"], history: true),
            message("2", .agent, "", blobs: ["p2"], history: true),
            message("3", .agent, "Newer", blobs: ["v3"], history: true),
        ])
        XCTAssertEqual(groups["1"], "1")
        XCTAssertEqual(groups["2"], "2")
        XCTAssertEqual(groups["3"], "3")
    }
}
