import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// The owner's sent cue marks, as their message shows them, live and in a history copy.
final class CueMarkTextTests: XCTestCase {
    func messages() throws -> [Message] {
        let file = TestFiles.url("app/media-subtitles.json")
        let json = try JSON.parse(String(contentsOf: file, encoding: .utf8))
        return (json["frames"].array ?? []).flatMap { frame -> [Message] in
            if let message = Message(json: frame["message"]) { return [message] }
            return (frame["messages"].array ?? []).compactMap { Message(json: $0) }
        }
    }

    func testCueMarksReadAsWhatTheyDo() throws {
        let all = try messages()
        let live = try XCTUnwrap(all.first { !$0.isHistory && $0.marks?.count == 5 })
        let history = try XCTUnwrap(all.first { $0.isHistory && $0.marks?.count == 5 })
        for message in [live, history] {
            let marks = try XCTUnwrap(message.marks)
            let video = try XCTUnwrap(message.marked?.first)
            func role(_ mark: Mark) -> Subtitle.Role? { video.subtitles?.first { $0.id == mark.cue?.track }?.role }
            let headings = marks.map { CueMarkText.heading($0.cue!, role: role($0), atMs: $0.cue?.edit == .add ? $0.time?.frameMs : nil) }
            XCTAssertEqual(headings, [
                "Change narration cue 3", "Remove narration cue 1", "New narration cue after 3, at 0:11.5",
                "Change on-screen text cue 1", "Note on narration cue 2",
            ])
            XCTAssertEqual(CueMarkText.words(marks[0].cue!, current: "Most people never even drove one."),
                "\u{201C}Most people never even drove one.\u{201D} \u{2192} \u{201C}Most never drove one.\u{201D}")
            XCTAssertEqual(CueMarkText.words(marks[0].cue!, current: nil), "\u{201C}Most never drove one.\u{201D}")
            XCTAssertEqual(CueMarkText.words(marks[2].cue!, current: nil), "\u{201C}Link in bio.\u{201D}")
            XCTAssertEqual(CueMarkText.words(marks[3].cue!, current: "50% OFF"), "\u{201C}50% OFF\u{201D} \u{2192} \u{201C}40% OFF\u{201D}")
        }
    }
}
