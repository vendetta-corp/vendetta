import Foundation
import XCTest
@testable import VendettaKit

/// Replays fixtures/kit/people.json: jobs, people, machines, shares, token
/// counts, and times as this kit words them, through the shared Rust kit.
final class PeopleFixturesTests: XCTestCase {
    /// The app's mock answers from a copy of fixtures/kit/people_overview.json
    /// (ios/scripts/people-fixture.py writes it): the copy is the file.
    func testTheAppsMockHoldsTheSharedPeopleFixture() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../../../../").standardized
        let fixture = try String(contentsOf: root.appendingPathComponent("fixtures/kit/people_overview.json"), encoding: .utf8)
        let copy = try String(contentsOf: root.appendingPathComponent("ios/App/Sources/Model/MockPeopleFixture.swift"), encoding: .utf8)
        let start = try XCTUnwrap(copy.range(of: "#\"\"\"\n")), end = try XCTUnwrap(copy.range(of: "\n\"\"\"#", options: .backwards))
        XCTAssertEqual(
            String(copy[start.upperBound..<end.lowerBound]), fixture.trimmingCharacters(in: .newlines),
            "fixtures/kit/people_overview.json changed: run ios/scripts/people-fixture.py")
    }

    func s(_ v: String?) -> JSON { v.map { .string($0) } ?? .null }
    func testWordsAsBefore() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/people.json").standardized
        let fixture = try JSON.parse(String(contentsOf: url, encoding: .utf8))
        let input: JSON = [
            "jobs": .array((fixture["jobs"].array ?? []).map { $0["job"] }),
            "instances": .array((fixture["instances"].array ?? []).map { $0["instance"] }),
            "containers": .array((fixture["containers"].array ?? []).map { $0["project"] }),
            "failures": .array((fixture["failures"].array ?? []).map { [$0["kind"], $0["error"]] }),
            "names": .array((fixture["taken"].array ?? []).map { $0["typed"] }),
            "tokens": .array((fixture["tokens"].array ?? []).map { $0["count"] }),
            "deltas": .array((fixture["times"].array ?? []).map { $0["delta"] }),
        ]
        let now = Date(timeIntervalSince1970: 1_700_000_000)
        var out: [String: JSON] = [:]
        out["jobs"] = .array(try input["jobs"].array!.map { j in
            let job = try j.decode(WireJob.self)
            return ["job": j, "title": .string(job.kindTitle),
                "progress": .array(job.progress.map { ["title": .string($0.title), "status": .string("\($0.status)")] })]
        })
        out["instances"] = .array(try input["instances"].array!.map { i in
            let instance = try i.decode(WireInstance.self)
            return ["instance": i, "status": .string(instance.status), "up": .bool(instance.up)]
        })
        var containers: [JSON] = []
        for c in input["containers"].array! {
            let p = try c.decode(WireContainerProject.self)
            var changes: [String: JSON] = [:]
            for (name, change) in [("none", MachineChange?.none), ("starting", .starting), ("stopping", .stopping)] {
                changes[name] = ["state": .string(p.shownState(change)), "error": s(p.shownError(change)), "settled": change.map { .bool($0.settled(p.state)) } ?? .null]
            }
            containers.append(["project": c, "label": .string(p.state.label), "origin": .string(p.originLabel), "start": .bool(p.canStart), "stop": .bool(p.canStop), "fetch": .bool(p.canFetch), "changes": .object(changes)])
        }
        out["containers"] = .array(containers)
        out["failures"] = .array(input["failures"].array!.map { f in
            let kind = WireJobKind(rawValue: f[0].string!)!
            return ["kind": f[0], "error": f[1], "plain": .string(plainJobFailure(kind: kind, error: f[1].string))]
        })
        let people = [WirePerson(name: "ana", display_name: "Ána B", admin: false, me: false, state: .linked)]
        out["taken"] = .array(input["names"].array!.map { n in
            ["typed": n, "taken": .bool(personNameTaken(n.string!, taken: people.flatMap { [$0.name, $0.display_name] }))]
        })
        out["tokens"] = .array(input["tokens"].array!.map { ["count": $0, "text": .string(AgentInfo.tokens($0.int!))] })
        out["times"] = .array(input["deltas"].array!.map { d in
            let ms = Int64(d.number!)
            return ["delta": d, "countdown": .string(AgentInfo.countdown(to: 1_700_000_000_000 + ms, from: now)), "ago": .string(Overview.ago(1_700_000_000_000 - ms, now: now)), "deletes": s(deletesIn(1_700_000_000_000 + ms, now: now))]
        })
        var shared: [JSON] = []
        for state in [WirePeerState.linked, .unreachable] {
            let from = WireSharedFrom(by: "Georgi", state: state)
            let access = ChatAccess(from)
            shared.append(["linked": .bool(state == .linked), "label": .string(from.label), "note": s(from.stateNote), "a11y": .string(from.accessibilityLabel), "composer": s(access.composerNote), "drives": .bool(access.drives), "manages": .bool(access.manages), "peer": .string(state.label)])
        }
        out["shared"] = .array(shared)
        out["confirm"] = .array([true, false].map { r in let c = MachineUpdateConfirm(project: "groceries", running: r); return ["running": .bool(r), "title": .string(c.title), "message": .string(c.message), "button": .string(c.button)] })
        out["folders"] = .array((fixture["folders"].array ?? []).compactMap { $0["path"].string }.map { ["path": .string($0), "name": .string(ProjectSource.existing($0).typed)] })
        out["addresses"] = .array([("waiting", "Approve it."), ("ready", "At x.ts.net")].map { a in
            ["state": .string(a.0), "note": .string(a.1), "shown": .string(WireInstanceAddress(state: a.0, service: nil, web_url: nil, port_web_url: nil, service_web_url: nil, note: a.1, policy: nil).shown)] })
        for (key, value) in out {
            let got = value.array ?? [], want = fixture[key].array ?? []
            XCTAssertEqual(got.count, want.count, key)
            for (index, (a, b)) in zip(got, want).enumerated() { XCTAssertEqual(a, b, "\(key) \(index)") }
        }
    }
}
