import Foundation
import XCTest
@testable import MuxscopeKit

/// Replays fixtures/kit/subtitles.json: tracks read, length hints, cue marks,
/// and their checks as this kit made them, through the shared Rust kit.
final class SubtitleFixturesTests: XCTestCase {
    func s(_ v: String?) -> JSON { v.map { .string($0) } ?? .null }
    func cue(_ c: Cue) -> JSON { ["number": .number(Double(c.number)), "startMs": .number(Double(c.startMs)), "endMs": .number(Double(c.endMs)), "text": .string(c.text)] }
    func cue(_ j: JSON) -> Cue { Cue(number: j["number"].int!, startMs: j["startMs"].int!, endMs: j["endMs"].int!, text: j["text"].string!) }
    func hint(_ h: CueLength.Hint?) -> JSON { h.map { ["estimate": .number($0.estimate), "own": $0.own.map { .number($0) } ?? .null, "long": .bool($0.long), "text": .string(CueLength.text($0))] } ?? .null }
    func mark(_ j: JSON) throws -> Mark { Mark(wire: try j.decode(WireMark.self)) }
    func testSubtitlesAsBefore() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/subtitles.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        let hintCues: [JSON] = (fixture["hints"].array ?? []).reduce(into: []) { list, h in if !list.contains(h["cue"]) { list.append(h["cue"]) } }
        let hintTexts: [JSON] = (fixture["hints"].array ?? []).reduce(into: []) { list, h in if !list.contains(h["text"]) { list.append(h["text"]) } }
        let tracks: [JSON] = (fixture["added"].array ?? []).reduce(into: []) { list, h in if !list.contains(h["track"]) { list.append(h["track"]) } }
        let input: JSON = [
            "vtts": .array((fixture["vtt"].array ?? []).map { $0["text"] }),
            "hints": ["cues": .array(hintCues), "texts": .array(hintTexts), "tracks": .array(tracks)],
            "normalized": .array((fixture["normalized"].array ?? []).map { $0["text"] }),
            "changes": .array((fixture["changes"].array ?? []).map { $0["case"] }),
            "problems": .array((fixture["problems"].array ?? []).map { [$0["mark"], $0["blob"], $0["cues"], $0["spoken"]] }),
            "sends": .array((fixture["sends"].array ?? []).map { [$0["marks"]] }),
            "media": fixture["media"], "cues": fixture["table"],
        ]
        var out: [String: JSON] = [:]
        out["vtt"] = .array(input["vtts"].array!.map { t in ["text": t, "cues": WebVTT.parse(t.string!).map { .array($0.map(cue)) } ?? .null] })
        let hc = input["hints"]["cues"].array!.map(cue)
        var hints: [JSON] = []
        for c in hc { for t in input["hints"]["texts"].array! { hints.append(["cue": cue(c), "text": t, "hint": hint(CueLength.hint(c, text: t.string!))]) } }
        out["hints"] = .array(hints)
        var added: [JSON] = []
        for tr in input["hints"]["tracks"].array! { for t in input["hints"]["texts"].array! { added.append(["track": tr, "text": t, "hint": hint(CueLength.hint(added: t.string!, track: tr.array!.map(cue)))]) } }
        out["added"] = .array(added)
        out["normalized"] = .array(input["normalized"].array!.map { ["text": $0, "normalized": .string(CueMarks.normalized($0.string!))] })
        let theCue = Cue(number: 2, startMs: 1000, endMs: 2000, text: "same words")
        out["changes"] = .array(input["changes"].array!.map { c in
            let edit = c["edit"].string.flatMap(CueEdit.init(rawValue:))
            let m = CueMarks.mark(video: "m-v", track: "m-t", cue: theCue, edit: edit, text: c["text"].string, note: c["note"].string!, spoken: c["spoken"].bool!)
            return ["case": c, "mark": m.map { $0.json } ?? .null]
        })
        let media = try input["media"].array!.map { Blob(wire: try $0.decode(WireBlobRef.self)) }
        var table: [String: [Cue]] = [:]
        for (k, v) in [("m-t", input["cues"]["m-t"])] { table[k] = v.array!.map(cue) }
        out["problems"] = .array(try input["problems"].array!.map { p in
            let m = try mark(p[0])
            let blob = Blob(wire: try p[1].decode(WireBlobRef.self))
            let cues: [Cue]? = p[2].array.map { $0.map(cue) }
            var mm = m
            if p[3].bool! { mm.voice = Blob(id: "v", mime: "audio/m4a", size: 1) }
            return ["mark": p[0], "blob": p[1], "cues": p[2], "spoken": p[3], "problem": s(CueMarks.problem(mm, m.cue!, on: blob, cues: cues))]
        })
        out["sends"] = .array(try input["sends"].array!.map { sd in
            let marks = try sd[0].array!.map(mark)
            return ["marks": sd[0], "problem": s(CueMarks.problem(marks, media: media, cues: table))]
        })
                out["titles"] = .array(media.flatMap { $0.subtitles ?? [] }.map { ["label": .string($0.label), "language": s($0.language), "role": .string($0.role.rawValue), "title": .string($0.title), "words": .string($0.role.words)] })
        for (key, value) in out {
            let got = value.array ?? []
            // The rendered size is the kit's own check (crates/kit/tests/subtitles.rs).
            let want = (fixture[key].array ?? []).map { item -> JSON in
                guard key == "sends", case .object(var fields) = item else { return item }
                fields["bytes"] = nil
                return .object(fields)
            }
            XCTAssertEqual(got.count, want.count, key)
            for (index, (a, b)) in zip(got, want).enumerated() where key != "hints" && key != "added" {
                XCTAssertEqual(a, b, "\(key) \(index)")
            }
            for (a, b) in zip(got, want) where key == "hints" || key == "added" {
                XCTAssertEqual(a["hint"]["text"], b["hint"]["text"])
                XCTAssertEqual(a["hint"]["long"], b["hint"]["long"])
                XCTAssertEqual(a["hint"]["estimate"].number ?? -1, b["hint"]["estimate"].number ?? -1, accuracy: 1e-9)
            }
        }
    }
}
