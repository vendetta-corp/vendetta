import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// Cue suggestions made as the editor's sheet makes them, sent exactly as
/// fixtures/app/media-subtitles.json has them.
@MainActor
final class CueSendTests: XCTestCase {
    var directory: URL!
    var models: [AppModel] = []

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        MockSocket.markedSends = []
    }

    override func tearDown() { try? FileManager.default.removeItem(at: directory) }

    func online() async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !(model.isOnline && model.synced) && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    let narration = Subtitle(id: "m-44444444444444444444444444444444", fileName: "intro.narration.srt", role: .narration, label: "Narration", cues: 3)
    let onscreen = Subtitle(
        id: "m-55555555555555555555555555555555", fileName: "intro.onscreen.vtt", role: .onscreen, label: "On-screen text", language: "en", cues: 2)
    var video: Blob {
        Blob(
            id: "m-22222222222222222222222222222222", mime: "video/mp4", size: 5972, width: 160, height: 90, fileName: "intro.mp4",
            durationMs: 12480, subtitles: [narration, onscreen])
    }
    let narrationCues = [
        Cue(number: 1, startMs: 0, endMs: 2500, text: "Most people who hate them never drove one."),
        Cue(number: 2, startMs: 3000, endMs: 5400, text: "Scroll the comments on any post."),
        Cue(number: 3, startMs: 8200, endMs: 10900, text: "Most people never even drove one."),
    ]
    let onscreenCues = [Cue(number: 1, startMs: 0, endMs: 2500, text: "50% OFF"), Cue(number: 2, startMs: 9000, endMs: 12000, text: "Link")]

    func fixture() throws -> JSON {
        let file = TestFiles.url("app/media-subtitles.json")
        let json = try JSON.parse(String(contentsOf: file, encoding: .utf8))
        return try XCTUnwrap(json["frames"].array?.first { $0["type"].string == "message" }?["message"])
    }

    /// Review finding 3: a note on a changed or removed cue keeps the suggestion.
    func testANoteOnAChangedCueKeepsTheChange() throws {
        var draft = MarkDraft(message: "550", topic: "t1", blobs: [video.id])
        let cue = narrationCues[2]
        draft.setCue(CueEditSheet.mark(CueEditing(video: video.id, kind: .change, track: narration, cue: cue), text: "Most never drove one.", note: "", cues: narrationCues))
        let change = try XCTUnwrap(draft.cueMark(video: video.id, track: narration.id, cue: 3))
        // Note, typed.
        let noting = CueEditing(video: video.id, kind: .note, track: narration, cue: cue, mark: change)
        draft.setCue(CueEditSheet.mark(noting, text: "", note: "slower", cues: narrationCues), editing: noting.editing)
        let noted = try XCTUnwrap(draft.cueMark(video: video.id, track: narration.id, cue: 3))
        XCTAssertEqual(noted.cue?.edit, .change)
        XCTAssertEqual(noted.cue?.suggest, "Most never drove one.")
        XCTAssertEqual(noted.note, "slower")
        // Done with the note emptied: the change stays.
        let clearing = CueEditing(video: video.id, kind: .note, track: narration, cue: cue, mark: noted)
        draft.setCue(CueEditSheet.mark(clearing, text: "", note: "", cues: narrationCues), editing: clearing.editing)
        XCTAssertEqual(draft.cueMark(video: video.id, track: narration.id, cue: 3)?.cue?.suggest, "Most never drove one.")
        // On a removed cue too.
        draft.setCue(CueEditSheet.mark(CueEditing(video: video.id, kind: .remove, track: narration, cue: narrationCues[0]), text: "", note: "", cues: narrationCues))
        let removal = try XCTUnwrap(draft.cueMark(video: video.id, track: narration.id, cue: 1))
        let onRemoval = CueEditing(video: video.id, kind: .note, track: narration, cue: narrationCues[0], mark: removal)
        draft.setCue(CueEditSheet.mark(onRemoval, text: "", note: "it repeats", cues: narrationCues), editing: onRemoval.editing)
        XCTAssertEqual(draft.cueMark(video: video.id, track: narration.id, cue: 1)?.cue?.edit, .remove)
        XCTAssertEqual(draft.cueMark(video: video.id, track: narration.id, cue: 1)?.note, "it repeats")
    }

    func testChangeRemoveAddAndNoteSendExactly() async throws {
        let model = await online()
        let message = try fixture()
        var draft = MarkDraft(message: "550", topic: "t1", blobs: [video.id])
        func apply(_ editing: CueEditing, text: String = "", note: String = "") {
            draft.setCue(CueEditSheet.mark(editing, text: text, note: note, cues: editing.track.id == narration.id ? narrationCues : onscreenCues), editing: editing.editing)
        }
        let n = narrationCues
        // Change, edited twice: the second wording stands, one mark.
        apply(CueEditing(video: video.id, kind: .change, track: narration, cue: n[2]), text: "Most never.")
        apply(CueEditing(video: video.id, kind: .change, track: narration, cue: n[2], mark: draft.cueMark(video: video.id, track: narration.id, cue: 3)), text: "Most never drove one.")
        apply(CueEditing(video: video.id, kind: .remove, track: narration, cue: n[0]), note: "too much")
        apply(CueEditing(video: video.id, kind: .add, track: narration, cue: nil, atMs: 11500), text: "Link in bio.")
        apply(CueEditing(video: video.id, kind: .change, track: onscreen, cue: onscreenCues[0]), text: "40% OFF")
        // A change edited back to its words is no mark.
        apply(CueEditing(video: video.id, kind: .change, track: onscreen, cue: onscreenCues[1]), text: "Link")
        // A note alone, spoken: recorded on the mark once it is saved.
        model.blobs.store(id: "local-voice-cue", data: Data(repeating: 2, count: 4096), mime: "audio/mp4", keep: true)
        let spoken = Mark(blob: video.id, time: .segment(start: 3000, end: 5400), voice: Blob(id: "local-voice-cue", mime: "audio/mp4", size: 4096, duration: 2),
            cue: CueMark(track: narration.id, cue: 2, edit: nil))
        draft.setCue(spoken)

        let cues = [narration.id: narrationCues, onscreen.id: onscreenCues]
        XCTAssertNil(draft.problem(media: [video], cues: cues))
        XCTAssertEqual(draft.pictures, [])
        let send = MarkSend(draft: "550", topic: "t1", replyTo: "550", text: "Tighten the script", marks: draft.marks, marked: [video], replyVoice: nil)
        XCTAssertTrue(model.postMarks(send, pictures: []))
        let deadline = Date().addingTimeInterval(5)
        while MockSocket.markedSends.isEmpty && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        let sent = try XCTUnwrap(MockSocket.markedSends.last)
        XCTAssertEqual(sent["marks"], message["marks"])
        XCTAssertEqual(sent["text"], message["text"])
        let attachments = sent["attachments"].array ?? []
        XCTAssertEqual(attachments.filter { $0["kind"] == "voice" }.map { $0["marks"] }, [[5]])
        XCTAssertTrue(attachments.filter { $0["kind"] == "photo" }.isEmpty)
        // The owner's message shows them as sent.
        let shown = try XCTUnwrap(model.state.messages.values.flatMap { $0 }.first { $0.marks?.count == 5 })
        XCTAssertEqual(shown.marks?.map(\.cue?.edit), [.change, .remove, .add, .change, nil])
    }
}
