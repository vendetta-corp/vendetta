import Foundation
import XCTest
@testable import MuxscopeKit

/// Replays fixtures/kit/models.json: what this kit read from wire messages
/// and chats, and derived from them, which the Rust kit's models follow.
final class ModelFixturesTests: XCTestCase {
    func s(_ v: String?) -> JSON { v.map { .string($0) } ?? .null }
    func b(_ v: Bool?) -> JSON { v.map { .bool($0) } ?? .null }
    func n(_ v: Int?) -> JSON { v.map { .number(Double($0)) } ?? .null }
    func n64(_ v: Int64?) -> JSON { v.map { .number(Double($0)) } ?? .null }
    func view(_ m: Message) -> JSON {
        var o: [String: JSON] = [
            "id": .string(m.id), "from": .string(m.from.rawValue), "kind": .string(m.kind.rawValue), "format": .string(m.format.rawValue),
            "text": .string(m.text), "delivery": s(m.delivery?.rawValue), "receipt": s(m.receipt?.rawValue), "reason": s(m.reason),
            "history": b(m.history), "interrupted": b(m.interrupted), "isThinking": b(m.isThinking), "step": b(m.step),
            "buttonRows": .number(Double(m.buttons.count)), "blobs": .number(Double(m.blobs.count)),
            "thinking": m.thinking.map { .array($0.map { .number(Double($0)) }) } ?? .null,
            "responses": m.responses.map { .array($0.map { .string($0) }) } ?? .null,
            "page": s(m.page), "anchor": s(m.anchor), "transcript": s(m.transcript),
            "alert": s(m.alert?.rawValue), "timer": s(m.timer?.state.rawValue),
            "marks": n(m.marks?.count), "marked": n(m.marked?.count), "spoken": n(m.spoken?.count),
        ]
        if let origin = m.origin {
            o["origin"] = ["kind": .string(origin.kind.rawValue), "name": s(origin.name), "topic": s(origin.topic), "lead": .string(origin.label.lead), "label": s(origin.label.name), "title": .string(origin.title)]
        } else { o["origin"] = .null }
        return .object(o)
    }
    func testModelsReadAsBefore() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/models.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        let corpus = (fixture["messages"].array ?? []).map { $0["wire"] }
        var cases: [JSON] = []
        var messages: [Message] = []
        let now = Date(timeIntervalSince1970: 1_700_000_030)
        for w in corpus {
            guard let m = Message(json: w) else { cases.append(["wire": w, "message": .null]); continue }
            messages.append(m)
            cases.append([
                "wire": w, "message": view(m), "preview": .string(m.preview),
                "latestLine": .string(m.latestLine), "isBlank": .bool(m.isBlank),
                "imagesOnly": .bool(m.isImagesOnly), "inBetween": .bool(m.isInBetween), "final": .bool(m.isFinal),
                "liveAlert": s(m.liveAlert(at: now)?.rawValue),
                "displayed": .array(m.displayed.map(view)),
                "media": .array(m.media.map { .string($0.id) }),
                "blobs": .array(m.blobs.map { bl in ["id": .string(bl.id), "aspect": bl.aspectRatio.map { .number($0) } ?? .null, "audioFile": .bool(bl.isAudioFile), "markable": .bool(bl.isMarkable), "gone": .bool(bl.isGone), "page": s(bl.pageName), "tracks": .array(bl.tracks.map { .string($0.id) })] }),
            ])
        }
        // List rules over runs of the corpus.
        var lists: [JSON] = []
        for start in stride(from: 0, to: messages.count, by: 7) {
            for len in [3, 9, 20] {
                let run = Array(messages[start..<min(messages.count, start + len)])
                let shown = run.flatMap(\.displayed)
                lists.append([
                    "ids": .array(run.map { .string($0.id) }),
                    "grouped": .array(Message.groupingImages(run).map { ["id": .string($0.id), "kind": .string($0.kind.rawValue), "blobs": .array($0.blobs.map { .string($0.id) }), "ts": n64($0.ts)] }),
                    "folded": .array(Message.foldingResponses(shown).map { row in ["id": .string(row.id), "folded": .bool(row.isFolded), "ids": .array(row.messages.map { .string($0.id) })] }),
                    "interruptedAt": .array(Message.interruptedAt(all: run, shown: shown).sorted().map { .string($0) }),
                    "turnStart": n64(Int64(Elapsed.turnStart(run, seen: Date(timeIntervalSince1970: 1_700_000_500)).timeIntervalSince1970 * 1000)),
                    "turnStartEarly": n64(Int64(Elapsed.turnStart(run, seen: Date(timeIntervalSince1970: 1_600_000_000)).timeIntervalSince1970 * 1000)),
                ])
            }
        }
        let topics = (fixture["topics"].array ?? []).map { $0["wire"] }
        var topicCases: [JSON] = []
        for w in topics {
            let t = Topic(wire: try w.decode(WireTopic.self))
            let tool = t.currentTool
            topicCases.append(["wire": w, "read": .number(Double(t.read)), "deletesMs": n64(t.deletesMs), "picture": {
                switch t.picture { case .emoji(let e): return ["emoji": .string(e)]; case .image(let i): return ["image": .string(i)]; case nil: return .null } }(),
                "tools": .array(t.tools.map { ["name": .string($0.name), "detail": s($0.detail), "done": .bool($0.done)] }),
                "currentTool": tool.map { ["name": .string($0.call.name), "others": .number(Double($0.others))] } ?? .null,
                "state": .string(t.state.rawValue), "label": .string(t.state.label), "attention": .bool(t.state.needsAttention)])
        }
        var clocks: [JSON] = []
        for sec in [-5, 0, 7, 59, 60, 61, 599, 3599, 3600, 3661, 36000, 360000] {
            clocks.append(["seconds": .number(Double(sec)), "clock": .string(AgentTimer.clock(sec)), "widest": .string(AgentTimer.widest(sec)), "elapsed": .string(Elapsed.text(TimeInterval(sec))), "elapsedFrac": .string(Elapsed.text(TimeInterval(sec) + 0.9))])
        }
        let timer = AgentTimer(id: "t", endsMs: 1_700_000_010_500, state: .running)
        var remaining: [JSON] = []
        for ms in [1_700_000_000_000, 1_700_000_010_000, 1_700_000_010_499, 1_700_000_010_500, 1_700_000_020_000] as [Int64] {
            remaining.append(["nowMs": n64(ms), "remaining": n(timer.remaining(at: Date(timeIntervalSince1970: TimeInterval(ms) / 1000))), "elapsed": .number(timer.elapsed(at: Date(timeIntervalSince1970: TimeInterval(ms) / 1000), since: Date(timeIntervalSince1970: 1_700_000_000)))])
        }
        let out: JSON = ["messages": .array(cases), "lists": .array(lists), "topics": .array(topicCases), "clocks": .array(clocks), "timer": .array(remaining), "alerts": .array(AlertSound.allCases.map { ["sound": .string($0.rawValue), "label": .string($0.label), "file": .string($0.file)] })]
        // What the engine reports of each message, the Rust kit's own replay checks.
        let engine: Set<String> = ["rowPreview", "onlyThought", "status", "resendText", "offersSendAgain", "mayBeSpoken", "spokenText", "isOwn"]
        for key in ["messages", "lists", "topics", "clocks", "alerts"] {
            let got = out[key].array ?? []
            let want = (fixture[key].array ?? []).map { item -> JSON in
                guard key == "messages", case .object(let fields) = item else { return item }
                return .object(fields.filter { !engine.contains($0.key) })
            }
            XCTAssertEqual(got.count, want.count, key)
            for (index, (a, b)) in zip(got, want).enumerated() { XCTAssertEqual(a, b, "\(key) \(index)") }
        }
        for (a, b) in zip(out["timer"].array ?? [], fixture["timer"].array ?? []) {
            XCTAssertEqual(a["remaining"], b["remaining"])
            XCTAssertEqual(a["elapsed"].number ?? 0, b["elapsed"].number ?? 0, accuracy: 1e-6)
        }
    }
}
