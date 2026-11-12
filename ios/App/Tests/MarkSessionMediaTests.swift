import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// A marks session holds the one reply it opened on.
final class MarkSessionMediaTests: XCTestCase {
    func message(_ id: String, _ from: Sender, _ text: String, _ blobs: [String] = [], history: Bool = false) -> Message {
        var message = Message(id: id, topic: "t-media", from: from, ts: Int64(id) ?? 0, kind: blobs.isEmpty ? .text : .album, text: text, format: .markdown)
        message.blobs = blobs.map { Blob(id: $0, mime: $0.contains("vid") ? "video/mp4" : "image/png", size: 1) }
        if history { message.history = true }
        return message
    }

    /// The items Marks opens with on `blob`, as the viewer hands them over.
    func session(_ items: [MediaItem], on blob: String) -> [String] {
        let start = items.first { $0.id == blob }!
        return items.filter { $0.group == start.group }.map(\.id)
    }

    /// Review finding 16: a restored draft knows its sounds again, so its audio marks never become pictures.
    func testARestoredDraftKnowsItsSounds() {
        let sample = MediaItem(blob: Blob(id: "m-aud-1", mime: "audio/wav", size: 1, durationMs: 1000), message: "2", topic: "t")
        let video = MediaItem(blob: Blob(id: "m-vid-1", mime: "video/mp4", size: 1, durationMs: 1000), message: "3", topic: "t")
        var saved = MarkDraft(message: "1", topic: "t", blobs: [])
        saved.add(Mark(blob: "m-aud-1", time: .at(400)))
        let draft = MarkEditor.restored(saved, items: [sample, video])
        XCTAssertEqual(draft.blobs, ["m-aud-1", "m-vid-1"])
        XCTAssertEqual(draft.audio, ["m-aud-1"])
        XCTAssertEqual(draft.pictures, [])
    }

    /// Review finding 15: a restored draft's cue marks on another video get their track loaded too.
    func testTheTracksADraftNamesAreLoaded() {
        let shown = Subtitle(id: "m-t1", fileName: "a.narration.srt", role: .narration, label: "Narration", cues: 2)
        let other = Subtitle(id: "m-t2", fileName: "b.onscreen.srt", role: .onscreen, label: "On-screen text", cues: 2)
        let first = MediaItem(blob: Blob(id: "m-v1", mime: "video/mp4", size: 1, durationMs: 9000, subtitles: [shown]), message: "2", topic: "t")
        let second = MediaItem(blob: Blob(id: "m-v2", mime: "video/mp4", size: 1, durationMs: 9000, subtitles: [other]), message: "3", topic: "t")
        var draft = MarkDraft(message: "1", topic: "t", blobs: ["m-v1", "m-v2"])
        draft.add(Mark(blob: "m-v2", time: .segment(start: 0, end: 1000), cue: CueMark(track: "m-t2", cue: 1, edit: .remove)))
        XCTAssertEqual(MarkEditor.tracksToLoad(draft, items: [first, second], shown: [shown]).map(\.id), ["m-t1", "m-t2"])
    }

    func testMarksOnAReplyHoldOnlyThatReplysMedia() {
        let items = MediaItem.list([
            message("10", .agent, "An older cut, from before the restart.", ["m-img-old", "m-vid-old"], history: true),
            message("20", .owner, "Two cuts, please"),
            message("21", .agent, "First cut"), message("22", .agent, "", ["m-img-a"]), message("23", .agent, "", ["m-vid-a"]),
            message("24", .agent, "Second cut"), message("25", .agent, "", ["m-img-b"]), message("26", .agent, "", ["m-vid-b"]),
        ])
        XCTAssertEqual(session(items, on: "m-vid-b"), ["m-img-b", "m-vid-b"])
        XCTAssertEqual(session(items, on: "m-img-b"), ["m-img-b", "m-vid-b"])
        XCTAssertEqual(session(items, on: "m-img-a"), ["m-img-a", "m-vid-a"])
        XCTAssertEqual(session(items, on: "m-vid-old"), ["m-img-old", "m-vid-old"])
        // Each mark replies to a message of its own reply, which the server checks.
        XCTAssertEqual(items.first { $0.id == "m-vid-b" }?.message, "26")
        XCTAssertEqual(items.first { $0.id == "m-vid-b" }?.group, "24")
    }
}
