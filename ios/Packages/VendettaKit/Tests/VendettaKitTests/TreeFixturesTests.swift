import Foundation
import XCTest
@testable import VendettaKit

/// Replays fixtures/kit/tree.json: the chat list, project pages, pins,
/// searches, and Simple mode's lists as this kit built them, through the shared Rust kit.
final class TreeFixturesTests: XCTestCase {
    func flat(_ rows: [TreeRow], _ depth: Int = 0) -> [JSON] {
        rows.flatMap { row -> [JSON] in
            var fields: [String: JSON] = ["id": .string(row.topic.id), "depth": .number(Double(depth))]
            if let manager = row.managedBy { fields["managedBy"] = .string(manager) }
            if row.elsewhere { fields["elsewhere"] = .bool(true) }
            return [.object(fields)] + flat(row.team, depth + 1)
        }
    }
    func section(_ s: TreeSection) -> JSON { ["id": .string(s.id), "title": .string(s.title), "rows": .array(flat(s.rows))] }
    func testTreesAsBefore() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/tree.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        let input: JSON = [
            "groups": fixture["groups"], "pins": fixture["pins"], "searches": fixture["searches"],
            "cases": .array((fixture["cases"].array ?? []).map { $0["topics"] }),
            "queries": .array((fixture["cases"].array?.first?["results"].array ?? []).map { $0["query"] }),
        ]
        var out: [JSON] = []
        for topicsJSON in input["cases"].array! {
            var state = ChatState()
            for g in input["groups"].array! { state.groups[g["id"].string!] = ProjectGroup(id: g["id"].string!, name: g["name"].string!) }
            for t in topicsJSON.array! {
                let id = t["id"].string!
                state.topics[id] = Topic(id: id, title: t["title"].string!, state: AgentState(rawValue: t["state"].string!)!, group: t["group"].string, master: t["master"].bool ?? false, managers: t["managers"].array?.compactMap(\.string) ?? [], createdMs: Int64(t["created"].number!), declared: t["declared"].bool == true ? WireDeclared(folder: "/f", id: id, paused: false, idle_stopped: false, failed: nil) : nil)
            }
            var results: [JSON] = []
            for q in input["queries"].array! {
                let tree = state.tree(filter: q["filter"].string!, exited: q["exited"].bool!, starting: Set(q["starting"].array!.map { $0.string! }), project: q["project"].string)
                var pinned: [JSON] = []
                for p in input["pins"].array! {
                    var pins = Pins()
                    pins.projects = p["projects"].array!.map { $0.string! }
                    pins.chats = p["chats"].array!.map { $0.string! }
                    pinned.append(.array(pins.arrange(tree).sections.map(section)))
                }
                var searched: [JSON] = []
                var live: [JSON] = []
                for s in tree.sections {
                    for query in input["searches"].array! { searched.append(.array(flat(s.matching(query.string!).rows))) }
                    let (liveRows, ended) = s.liveAndEnded
                    live.append(["live": .array(flat(liveRows)), "ended": .array(flat(ended))])
                }
                let simple = SimpleHome.sections(tree, activity: state.activity).map { s in
                    ["chats": .array(s.chats.map { .string($0.id) }), "shown": .array(s.shown(expanded: false).map { .string($0.id) }), "hidden": .number(Double(s.hidden(expanded: false)))] as JSON
                }
                results.append(["query": q, "master": tree.master.map { .string($0.id) } ?? .null, "sections": .array(tree.sections.map(section)), "pinned": .array(pinned), "searched": .array(searched), "live": .array(live), "simple": .array(simple)])
            }
            out.append(["topics": topicsJSON, "results": .array(results)])
        }
        let want = fixture["cases"].array ?? []
        XCTAssertEqual(out.count, want.count)
        for (index, (a, b)) in zip(out, want).enumerated() {
            for (r, (x, y)) in zip(a["results"].array ?? [], b["results"].array ?? []).enumerated() {
                for key in ["master", "sections", "pinned", "searched", "live", "simple"] { XCTAssertEqual(x[key], y[key], "case \(index) query \(r) \(key)") }
            }
        }
    }
}
