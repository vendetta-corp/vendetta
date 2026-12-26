import Foundation
import XCTest
@testable import VendettaKit

/// Replays fixtures/kit/files.json and schedules.json: project files,
/// schedules, runs, tasks, instants, and names as this kit read and worded
/// them, through the shared Rust kit.
final class PlanningFixturesTests: XCTestCase {
    func s(_ v: String?) -> JSON { v.map { .string($0) } ?? .null }
    func ms(_ d: Date?) -> JSON { d.map { .number(($0.timeIntervalSince1970 * 1000).rounded(.down)) } ?? .null }
    func fixture(_ name: String) throws -> JSON {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../../fixtures/kit/\(name).json").standardized
        return try JSON.parse(String(contentsOf: url, encoding: .utf8))
    }

    func testPlanningAsBefore() throws {
        let files = try fixture("files"), planning = try fixture("schedules")
        KnownHarnesses.current = harnesses(planning["harnesses"])
        defer { KnownHarnesses.current = [] }
        let input: JSON = [
            "files": .array((files["files"].array ?? []).map { $0["file"] }),
            "crons": .array((files["crons"].array ?? []).map { $0["cron"] }),
            "records": planning["records"], "runs": planning["history"], "tasks": planning["taskFrames"],
            "instants": .array((planning["instants"].array ?? []).map { $0["text"] }),
            "providers": .array((planning["providers"].array ?? []).map { $0["provider"] }),
            "plans": .array((planning["plans"].array ?? []).map { $0["plan"] }),
        ]
        var out: [String: JSON] = [:]
        out["files"] = .array(try input["files"].array!.map { f in
            let file = ProjectFile(wire: try f.decode(WireProjectFile.self))
            return ["file": f, "stateLine": .string(file.stateLine), "stateLabel": .string(file.state.label), "note": .string(file.note),
                "need": file.need.map { n in .string("\(n)") } ?? .null, "tag": s(file.need?.tag), "spoken": s(file.need?.spoken),
                "canTrust": .bool(file.canTrust), "canUntrust": .bool(file.canUntrust),
                "trustSummary": .array(file.trustSummary.map(JSON.string)),
                "agents": .array(file.agents.map { a in ["title": .string(a.title), "label": .string(a.state.label), "detail": .string(a.detail), "setup": .string(a.run), "run": .string(file.run(a)), "startable": .bool(a.startable)] }),
                "schedules": .array(file.schedules.map { sc in ["run": .string(sc.run), "when": .string(sc.when), "target": .string(sc.target)] }),
                "pending": .array(file.pending.map { p in ["key": .string(p.key), "label": .string(file.label(p)), "run": .string(file.runLine(p)), "summary": .string(file.summary(p))] }),
            ]
        })
        out["crons"] = .array(input["crons"].array!.map { ["cron": $0, "words": .string(CronWords.describe($0.string!))] })
        var declared: [JSON] = []
        for (paused, idle, failed) in [(false, false, nil), (true, false, nil), (false, true, nil), (true, true, nil), (false, false, "crash_loop"), (true, false, "start_uncertain"), (false, false, "x"),
            (false, false, "crash_loop: it exited soon after starting, five times in a row"),
            (false, false, "start_uncertain: the worker stopped while starting it; check, then start it again"),
            (false, false, "conversation_gone: its sandbox has no such session; starting it again starts a fresh one"),
            (false, false, "other: with more")] as [(Bool, Bool, String?)] {
            declared.append(["paused": .bool(paused), "idle_stopped": .bool(idle), "failed": s(failed), "line": s(WireDeclared(folder: "/", worker: nil, id: "a", paused: paused, idle_stopped: idle, failed: failed).stateLabel)])
        }
        out["declared"] = .array(declared)
        let status = SchedulerStatus(json: ["running": true, "schedules": input["records"]])
        out["schedules"] = .array(status.schedules.map { sc in
            ["id": .string(sc.id), "title": .string(sc.title), "cron": s(sc.cron), "at": s(sc.at), "onDemand": .bool(sc.onDemand), "timezone": s(sc.timezone),
             "provider": s(sc.provider), "sessionId": s(sc.sessionId), "target": .string(sc.target.rawValue), "targetLabel": .string(sc.target.label),
             "sessionFile": s(sc.sessionFile), "cwd": .string(sc.cwd), "tmuxSession": .string(sc.tmuxSession), "prompt": .string(sc.prompt),
             "enabled": .bool(sc.enabled), "recoveryNeeded": .bool(sc.recoveryNeeded),
             "lastLabel": s(sc.lastOutcome?.status.label), "lastAtMs": ms(sc.lastOutcome?.at), "lastOccurrence": s(sc.lastOutcome?.occurrence),
             "consumed": .bool(sc.consumed), "nextRunMs": ms(sc.nextRun), "onceMs": ms(sc.once), "description": s(sc.description),
             "conversation": sc.conversation.map { c in ["provider": .string(c.provider), "sessionId": .string(c.sessionId), "conversationKey": .string(c.conversationKey), "sessionFile": s(c.sessionFile), "sinceMs": ms(c.since)] } ?? .null,
             "file": sc.file.map { f in ["folder": .string(f.folder), "id": .string(f.id), "agent": s(f.agent)] } ?? .null]
        })
        out["runs"] = .array(ScheduleRun.list(input["runs"]).map { r in
            ["schedule": .string(r.schedule), "occurrence": .string(r.occurrence), "label": .string(r.status.label), "troubled": .bool(r.status.troubled), "startedMs": ms(r.started), "finishedMs": ms(r.finished), "error": s(r.error), "tmuxSession": s(r.tmuxSession), "manual": .bool(r.manual), "trigger": s(r.trigger), "topic": s(r.topic), "replaced": s(r.replaced?.sessionId), "replacedReason": s(r.replacedReason)]
        })
        out["targets"] = .array(ScheduleTarget.allCases.map { ["target": .string($0.rawValue), "label": .string($0.label), "providers": .array($0.providers.map(JSON.string))] })
        let list = TaskList(frame: ["available": true, "tasks": input["tasks"], "timezone": "UTC"])
        let now = Date(timeIntervalSince1970: 1_763_030_000)
        out["tasks"] = ["nowMs": ms(now), "ordered": .array(list.ordered(at: now).map { .string($0.id) }),
            "grouped": .array(list.sections(byProject: true, at: now).map { g in ["project": s(g.project), "tasks": .array(g.tasks.map { .string($0.id) })] }),
            "keys": .array(list.tasks.map { t in ["id": .string(t.id), "overdue": .bool(t.overdue(at: now)), "dueMs": ms(t.due), "priority": .string(t.priority.rawValue), "title": .string(t.title), "status": .string(t.status.rawValue), "statusLabel": .string(t.status.label), "priorityLabel": .string(t.priority.label)] })]
        out["instants"] = .array(input["instants"].array!.map { i in
            let d = HubTime.parse(i.string!)
            return ["text": i, "ms": ms(d), "stamp": d.map { .string(HubTime.stamp($0)) } ?? .null]
        })
        out["providers"] = .array(input["providers"].array!.map { p in
            ["provider": p, "name": .string(AgentInfo(provider: p.string, supported: nil, asOfMs: nil, model: nil, context: nil, session: nil, limits: nil, plan: nil, credits: nil).providerName)] })
        out["plans"] = .array(input["plans"].array!.map { ["plan": $0, "name": .string(AgentInfo.planName($0.string!))] })
        for (key, value) in out {
            let want = files[key] == .null ? planning[key] : files[key]
            if key == "tasks" {
                XCTAssertEqual(value["ordered"], want["ordered"])
                XCTAssertEqual(value["grouped"], want["grouped"])
                continue
            }
            let got = value.array ?? []
            // Whether a file needs the owner is the kit's own check (crates/kit/tests/planning.rs).
            let list = (want.array ?? []).map { item -> JSON in
                guard key == "files", case .object(var fields) = item else { return item }
                fields["needsOwner"] = nil
                return .object(fields)
            }
            XCTAssertEqual(got.count, list.count, key)
            for (index, (a, b)) in zip(got, list).enumerated() {
                if key == "schedules" {
                    for field in ["conversation"] where a[field] != .null {
                        XCTAssertEqual(a[field]["sessionId"], b[field]["sessionId"])
                    }
                    var a = a, b = b
                    if case .object(var fields) = a { fields["conversation"] = nil; a = .object(fields) }
                    if case .object(var fields) = b { fields["conversation"] = nil; b = .object(fields) }
                    XCTAssertEqual(a, b, "\(key) \(index)")
                } else {
                    XCTAssertEqual(a, b, "\(key) \(index)")
                }
            }
        }
    }
}
