import XCTest

@testable import MuxscopeKit

final class WebVTTTests: XCTestCase {
    /// What Muxscope keeps for fixtures/media/tiny.narration.srt.
    static let narration = """
        WEBVTT

        1
        00:00:00.000 --> 00:00:00.300
        Most people never drove one.

        2
        00:00:00.300 --> 00:00:00.650
        Scroll the comments
        on any post.

        3
        00:00:00.650 --> 00:00:01.000
        Tom &amp; Jerry &lt;3

        """

    func testTheNormalizedTrackParses() throws {
        let cues = try XCTUnwrap(WebVTT.parse(Self.narration))
        XCTAssertEqual(cues, [
            Cue(number: 1, startMs: 0, endMs: 300, text: "Most people never drove one."),
            Cue(number: 2, startMs: 300, endMs: 650, text: "Scroll the comments\non any post."),
            Cue(number: 3, startMs: 650, endMs: 1000, text: "Tom & Jerry <3"),
        ])
        XCTAssertEqual(WebVTT.showing(cues, at: 300).map(\.number), [2])
        XCTAssertEqual(WebVTT.before(cues, at: 700), 3)
        XCTAssertEqual(WebVTT.before(cues, at: 0), 1)
    }

    func testAnAgentsOwnWebVTTReadsLeniently() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/media/tiny.onscreen.vtt").standardized
        let cues = try XCTUnwrap(WebVTT.parse(String(contentsOf: file, encoding: .utf8)))
        // The NOTE goes, ids and settings go, tags go; cues number by place.
        XCTAssertEqual(cues.map(\.text), ["50% OFF", "Only today", "Link in bio"])
        XCTAssertEqual(cues.map(\.number), [1, 2, 3])
        XCTAssertEqual(cues[0].startMs, 0)
        XCTAssertEqual(cues[0].endMs, 400)
        XCTAssertEqual(cues[2].startMs, 700)
        // Overlapping cues both show.
        XCTAssertEqual(WebVTT.showing(cues, at: 300).map(\.number), [1, 2])
    }

    func testNotWebVTTIsNothing() {
        XCTAssertNil(WebVTT.parse("1\n00:00:00,000 --> 00:00:01,000\nSRT\n"))
        XCTAssertEqual(WebVTT.parse("WEBVTT\n\nbroken --> times\nx\n"), [])
    }
}

final class CueLengthTests: XCTestCase {
    let cue = Cue(number: 1, startMs: 1000, endMs: 3000, text: "Twenty scalars here.")

    func testANewWordingTakesTheCuesRate() throws {
        // 20 scalars in 2 s: 10 per second.
        let same = try XCTUnwrap(CueLength.hint(cue, text: "Twenty scalars here."))
        XCTAssertEqual(same.estimate, 2, accuracy: 1e-9)
        XCTAssertEqual(same.own, 2)
        XCTAssertFalse(same.long)
        XCTAssertEqual(CueLength.text(same), "≈ 2.0 s / 2.0 s")
        // Amber past 2 × 1.2 + 0.3 = 2.7 s: 27 scalars is just inside, 28 past.
        XCTAssertFalse(try XCTUnwrap(CueLength.hint(cue, text: String(repeating: "a", count: 27))).long)
        XCTAssertTrue(try XCTUnwrap(CueLength.hint(cue, text: String(repeating: "a", count: 28))).long)
        // Scalars, not characters: a family emoji is five.
        XCTAssertEqual(try XCTUnwrap(CueLength.hint(cue, text: "👨‍👩‍👧")).estimate, 0.5, accuracy: 1e-9)
    }

    func testAnAddedCueTakesTheTracksMedianRateAndIsNeverLong() throws {
        let cues = [
            Cue(number: 1, startMs: 0, endMs: 1000, text: String(repeating: "a", count: 10)),
            Cue(number: 2, startMs: 1000, endMs: 2000, text: String(repeating: "a", count: 20)),
            Cue(number: 3, startMs: 2000, endMs: 3000, text: String(repeating: "a", count: 40)),
        ]
        let hint = try XCTUnwrap(CueLength.hint(added: String(repeating: "b", count: 100), track: cues))
        XCTAssertEqual(hint.estimate, 5, accuracy: 1e-9)
        XCTAssertNil(hint.own)
        XCTAssertFalse(hint.long)
        XCTAssertEqual(CueLength.text(hint), "≈ 5.0 s")
    }
}

/// Cue edits into marks, exactly as fixtures/app/media-subtitles.json sends them.
final class CueMarkTests: XCTestCase {
    let video = "m-22222222222222222222222222222222"
    let narration = "m-44444444444444444444444444444444"
    let onscreen = "m-55555555555555555555555555555555"

    var narrationCues: [Cue] {
        [
            Cue(number: 1, startMs: 0, endMs: 2500, text: "Most people who hate them never drove one."),
            Cue(number: 2, startMs: 3000, endMs: 5400, text: "Scroll the comments on any post."),
            Cue(number: 3, startMs: 8200, endMs: 10900, text: "Most people never even drove one."),
        ]
    }
    var onscreenCues: [Cue] { [Cue(number: 1, startMs: 0, endMs: 2500, text: "50% OFF"), Cue(number: 2, startMs: 9000, endMs: 12000, text: "Link")] }
    var cues: [String: [Cue]] { [narration: narrationCues, onscreen: onscreenCues] }

    var blob: Blob {
        Blob(
            id: video, mime: "video/mp4", size: 5972, width: 160, height: 90, fileName: "intro.mp4", durationMs: 12480,
            subtitles: [
                Subtitle(id: narration, fileName: "intro.narration.srt", role: .narration, label: "Narration", cues: 3),
                Subtitle(id: onscreen, fileName: "intro.onscreen.vtt", role: .onscreen, label: "On-screen text", language: "en", cues: 2),
            ])
    }

    func fixtureMarks() throws -> JSON {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/app/media-subtitles.json").standardized
        let fixture = try JSON.parse(String(contentsOf: file, encoding: .utf8))
        let message = try XCTUnwrap(fixture["frames"].array?.first { $0["type"].string == "message" }?["message"])
        return message["marks"]
    }

    func draft() throws -> MarkDraft {
        var draft = MarkDraft(message: "550", topic: "t1", blobs: [video])
        let n = narrationCues
        draft.add(try XCTUnwrap(CueMarks.mark(video: video, track: narration, cue: n[2], edit: .change, text: "Most never drove one.")))
        draft.add(try XCTUnwrap(CueMarks.mark(video: video, track: narration, cue: n[0], edit: .remove, note: "too much")))
        draft.add(try XCTUnwrap(CueMarks.added(video: video, track: narration, cues: n, atMs: 11500, text: "Link in bio.")))
        draft.add(try XCTUnwrap(CueMarks.mark(video: video, track: onscreen, cue: onscreenCues[0], edit: .change, text: " 40% OFF ")))
        var note = try XCTUnwrap(CueMarks.mark(video: video, track: narration, cue: n[1], edit: nil, spoken: true))
        note.voice = Blob(id: "local-voice-1", mime: "audio/mp4", size: 4096, duration: 2)
        draft.add(note)
        return draft
    }

    func testTheEditsSendExactlyAsTheFixture() throws {
        let draft = try draft()
        XCTAssertEqual(JSON.array(draft.marks.map(\.json)), try fixtureMarks())
        XCTAssertNil(draft.problem(media: [blob], cues: cues))
        XCTAssertEqual(draft.pictures, [], "cue marks go as words")
    }

    func testOnlyChangedCuesBecomeMarks() {
        let cue = narrationCues[1]
        // Edited back to what it says (lines trimmed): no mark.
        XCTAssertNil(CueMarks.mark(video: video, track: narration, cue: cue, edit: .change, text: "Scroll the comments on any post. "))
        XCTAssertNil(CueMarks.mark(video: video, track: narration, cue: cue, edit: .change, text: ""))
        // With a note it is a note alone.
        let note = CueMarks.mark(video: video, track: narration, cue: cue, edit: .change, text: cue.text, note: "slower")
        XCTAssertEqual(note?.cue, CueMark(track: narration, cue: 2, edit: nil))
        XCTAssertNil(CueMarks.mark(video: video, track: narration, cue: cue, edit: nil))
        XCTAssertNil(CueMarks.added(video: video, track: narration, cues: narrationCues, atMs: 4000, text: "  "))
        // At the play head: after the last cue starting at or before it.
        XCTAssertEqual(CueMarks.added(video: video, track: narration, cues: narrationCues, atMs: 6000, text: "New")?.cue?.cue, 2)
        XCTAssertEqual(CueMarks.added(video: video, track: narration, cues: narrationCues, atMs: 0, text: "First")?.cue?.cue, 1)
    }

    func testWhatMuxscopeChecksIsCheckedFirst() throws {
        let base = try draft()
        // Times not the cue's.
        var wrong = base
        var mark = wrong.marks[0]
        mark.time = .segment(start: 8200, end: 10800)
        wrong.update(mark)
        XCTAssertEqual(wrong.problem(media: [blob], cues: cues), "Mark 1 has its cue's times wrong.")
        // Text the cue already has.
        var same = base
        mark = same.marks[0]
        mark.cue?.suggest = "Most people never even drove one."
        same.update(mark)
        XCTAssertEqual(same.problem(media: [blob], cues: cues), "Mark 1: that cue already says this.")
        // Two marks on one cue.
        var twice = base
        twice.add(Mark(blob: video, note: "and this", time: .segment(start: 8200, end: 10900), cue: CueMark(track: narration, cue: 3, edit: nil)))
        XCTAssertEqual(twice.problem(media: [blob], cues: cues), "Mark 6 is a second mark on the same cue.")
        // Several adds after one cue are fine.
        var adds = base
        adds.add(try XCTUnwrap(CueMarks.added(video: video, track: narration, cues: narrationCues, atMs: 11800, text: "Follow.")))
        XCTAssertNil(adds.problem(media: [blob], cues: cues))
        // A track the video no longer lists.
        var gone = blob
        gone.subtitles?[1].cues = 0
        XCTAssertEqual(base.problem(media: [gone], cues: cues), "Mark 4 is on subtitles that are gone.")
        // Not loaded yet.
        XCTAssertEqual(base.problem(media: [blob], cues: [:]), "Mark 1's subtitles haven't loaded yet.")
    }

    func testTheSizeIsCheckedAt48KiB() {
        var draft = MarkDraft(message: "550", topic: "t1", blobs: [video])
        let long = String(repeating: "Ж", count: 1000)
        let cues = (1...20).map { Cue(number: $0, startMs: $0 * 400, endMs: $0 * 400 + 300, text: String(repeating: "\"", count: 1000)) }
        var many = blob
        many.subtitles?[0].cues = 20
        for cue in cues {
            draft.add(Mark(blob: video, note: long, time: .segment(start: cue.startMs, end: cue.endMs), cue: CueMark(track: narration, cue: cue.number, edit: .change, suggest: long)))
        }
        XCTAssertGreaterThan(CueMarks.renderedBytes(draft.marks, media: [many], cues: [narration: cues]), CueMarks.maxBytes)
        XCTAssertEqual(draft.problem(media: [many], cues: [narration: cues]), "Too much for one message; send fewer marks.")
        // A plain few fit.
        XCTAssertLessThan(CueMarks.renderedBytes(try! self.draft().marks, media: [blob], cues: self.cues), 8 * 1024)
    }

    func testAnAudioMarkIsATime() {
        let audio = Blob(id: "m-0e9d8c7b6a5f4e3d2c1b0a9f8e7d6c5b", mime: "audio/mpeg", size: 100, fileName: "whoosh-2.mp3", durationMs: 1850)
        var draft = MarkDraft(message: "1", topic: "t1", blobs: [audio.id])
        draft.audio = [audio.id]
        draft.add(Mark(blob: audio.id, note: "Cut the attack here", time: .at(420)))
        draft.add(Mark(blob: audio.id, time: .segment(start: 900, end: 1600)))
        XCTAssertNil(draft.problem(media: [audio]))
        XCTAssertEqual(draft.pictures, [], "no picture of a sound")
        XCTAssertEqual(draft.marks.map(\.json), [
            ["number": 1, "blob": .string(audio.id), "note": "Cut the attack here", "at_ms": 420],
            ["number": 2, "blob": .string(audio.id), "note": "", "start_ms": 900, "end_ms": 1600],
        ])
        var region = draft
        var mark = region.marks[0]
        mark.region = .rect(MarkRect(x: 0.1, y: 0.1, w: 0.2, h: 0.2))
        region.update(mark)
        XCTAssertEqual(region.problem(media: [audio]), "Mark 1: an audio mark is a time or a segment.")
        XCTAssertEqual(draft.problem(media: [audio]).map { _ in "x" }, nil)
        var past = draft
        past.add(Mark(blob: audio.id, time: .at(1900)))
        XCTAssertNotNil(past.problem(media: [audio]))
    }
}

final class CueDraftTests: XCTestCase {
    let video = "m-v"
    let track = "m-t"
    let cue = Cue(number: 2, startMs: 1000, endMs: 2000, text: "Old words")

    func testOneMarkPerCueAndBackToTheTextIsNone() throws {
        var draft = MarkDraft(message: "1", topic: "t", blobs: [video])
        let first = try XCTUnwrap(draft.setCue(CueMarks.mark(video: video, track: track, cue: cue, edit: .change, text: "New words")))
        // Changed again: the same mark, now with the new wording.
        draft.setCue(CueMarks.mark(video: video, track: track, cue: cue, edit: .change, text: "Newer words"))
        XCTAssertEqual(draft.marks.count, 1)
        XCTAssertEqual(draft.marks[0].id, first.id)
        XCTAssertEqual(draft.marks[0].cue?.suggest, "Newer words")
        // A remove on the same cue replaces it, keeping a spoken note.
        var spoken = draft.marks[0]
        spoken.voice = Blob(id: "local-v", mime: "audio/mp4", size: 1, duration: 1)
        draft.update(spoken)
        draft.setCue(CueMarks.mark(video: video, track: track, cue: cue, edit: .remove))
        XCTAssertEqual(draft.marks.count, 1)
        XCTAssertEqual(draft.marks[0].cue?.edit, .remove)
        XCTAssertEqual(draft.marks[0].voice?.id, "local-v")
        // Adds are their own marks.
        draft.setCue(CueMarks.added(video: video, track: track, cues: [cue], atMs: 2500, text: "After"))
        draft.setCue(CueMarks.added(video: video, track: track, cues: [cue], atMs: 2700, text: "After that"))
        XCTAssertEqual(draft.marks.count, 3)
        // Edited back to the text with no note: no mark at all.
        draft.setCue(CueMarks.mark(video: video, track: track, cue: cue, edit: .change, text: "Old words"), editing: draft.marks[0].id)
        XCTAssertEqual(draft.marks.count, 2)
        XCTAssertNil(draft.cueMark(video: video, track: track, cue: 2))
        // An add edited to nothing goes.
        draft.setCue(nil, editing: draft.marks[1].id)
        XCTAssertEqual(draft.marks.map(\.cue?.suggest), ["After"])
    }
}

/// Review finding 1: a track shared by two videos, or listed twice on one.
final class SharedTrackTests: XCTestCase {
    let track = Subtitle(id: "m-t", fileName: "a.narration.srt", role: .narration, label: "Narration", cues: 1)
    let cue = Cue(number: 1, startMs: 0, endMs: 1000, text: "Hi")

    func testOneTrackOnTwoVideosIsOneEntryAndEachVideoListsItOnce() {
        var twice = track
        twice.fileName = "b.narration.srt"
        let first = Blob(id: "m-v1", mime: "video/mp4", size: 1, durationMs: 2000, subtitles: [track, twice])
        let second = Blob(id: "m-v2", mime: "video/mp4", size: 1, durationMs: 2000, subtitles: [track])
        XCTAssertEqual(first.tracks.map(\.fileName), ["a.narration.srt"])
        XCTAssertEqual(CueMarks.table([first, second], loaded: ["m-t": [cue]]), ["m-t": [cue]])
        // A cue mark on each video sends, as the server takes it.
        var draft = MarkDraft(message: "1", topic: "t", blobs: [first.id, second.id])
        draft.add(Mark(blob: first.id, time: .segment(start: 0, end: 1000), cue: CueMark(track: "m-t", cue: 1, edit: .change, suggest: "Hello")))
        draft.add(Mark(blob: second.id, time: .segment(start: 0, end: 1000), cue: CueMark(track: "m-t", cue: 1, edit: .change, suggest: "Hey")))
        XCTAssertNil(draft.problem(media: [first, second], cues: CueMarks.table([first, second], loaded: ["m-t": [cue]])))
    }
}

/// Review finding 4: an add after a last cue that runs past the video's end.
final class AddAfterTheEndTests: XCTestCase {
    func testAnAddedCueStartsWithinTheVideo() throws {
        let last = Cue(number: 2, startMs: 9000, endMs: 13000, text: "Bye")
        let video = Blob(
            id: "m-v", mime: "video/mp4", size: 1, durationMs: 12480,
            subtitles: [Subtitle(id: "m-t", fileName: "v.narration.srt", role: .narration, label: "Narration", cues: 2)])
        let mark = try XCTUnwrap(CueMarks.added(
            video: video.id, track: "m-t", cues: [Cue(number: 1, startMs: 0, endMs: 9000, text: "Hi"), last], atMs: last.endMs,
            text: "Follow us", after: 2, durationMs: video.durationMs))
        XCTAssertEqual(mark.time, .at(12480))
        var draft = MarkDraft(message: "1", topic: "t", blobs: [video.id])
        draft.add(mark)
        XCTAssertNil(draft.problem(media: [video], cues: ["m-t": [Cue(number: 1, startMs: 0, endMs: 9000, text: "Hi"), last]]))
    }
}
