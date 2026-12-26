import AVFoundation
import Foundation
import VendettaKit
import UIKit

#if DEBUG

/// The personal hub and scheduler behind the mock server, with the real
/// rules that matter to the app: edits name the current hash, snoozes change
/// nothing else, and a manual run's outcome is uncertain and needs acknowledging.
final class MockPlanner: @unchecked Sendable {
    static let shared = MockPlanner()
    private let lock = NSLock()
    private var revision = 0
    private var items: [[String: JSON]] = {
        let day = 86_400.0
        let stamp = { (offset: Double) in JSON.string(HubTime.stamp(Date().addingTimeInterval(offset))) }
        return [
            ["id": "task-passport", "title": "Renew passport", "status": "open", "priority": "high",
             "deadline": ["instant": stamp(-2 * day), "zone": "Europe/Athens"]],
            ["id": "task-trip", "title": "Plan the team trip", "details": "- Flights for 13–17 Mar\n- Hotel near the venue\n- Book the museum tour", "status": "in_progress", "priority": "normal",
             "scheduled": ["instant": stamp(2 * day), "zone": "Europe/Athens"]],
            ["id": "task-dentist", "title": "Call the dentist", "status": "open", "priority": "normal"],
            ["id": "task-standup", "title": "Write standup notes", "status": "open", "priority": "normal", "project_ids": ["vendetta"],
             "scheduled": ["instant": stamp(3600), "zone": "Europe/Athens"]],
            ["id": "task-invoice", "title": "Send the October invoice", "status": "open", "priority": "high", "project_ids": ["vendetta"],
             "deadline": ["instant": stamp(3 * 3600), "zone": "Europe/Athens"]],
        ] + (ProcessInfo.processInfo.environment["MUX_BUSY_DAY"] == nil ? [] : busyDay())
    }()
    /// MUX_BUSY_DAY=1 fills today: two tasks within an hour, a long title, one near midnight.
    private static func busyDay() -> [[String: JSON]] {
        let start = Calendar.gregorian(TimeZone(identifier: "Europe/Athens") ?? .current).startOfDay(for: Date())
        let titles: [(String, Double)] = [
            ("Weekly sync", 9 * 60), ("Review the release notes", 9 * 60 + 20),
            ("Read the new office contract and write down what is still open", 11 * 60 + 30), ("Check the backups", 23 * 60 + 30),
        ]
        return titles.map { title, minute in
            let deadline: [String: JSON] = ["instant": .string(HubTime.stamp(start.addingTimeInterval(minute * 60))), "zone": "Europe/Athens"]
            return ["id": .string("busy-\(Int(minute))"), "title": .string(title), "status": "open", "priority": "normal", "deadline": .object(deadline)]
        }
    }
    private var schedules: [[String: JSON]] = [
        ["schedule": ["id": "daily-health", "cron": "0 9 * * *", "timezone": "Europe/Athens", "enabled": true, "new": true,
                      "provider": "claude", "cwd": "/home/me/dot", "tmux_session": "dot", "prompt": "Daily cluster health check"],
         "recovery_needed": false,
         "last_outcome": ["status": "succeeded", "at_ms": .number((Date().timeIntervalSince1970 - 50_000) * 1000), "occurrence": "minute:1"]],
        // Resumes a conversation of a harness the server no longer lists.
        ["schedule": ["id": "weekly-report", "cron": "30 8 * * 1", "enabled": true, "provider": "pi", "session_id": "01a0e7bf",
                      "cwd": "/home/me/vendetta", "tmux_session": "vendetta", "prompt": "Summarize last week's commits"],
         "recovery_needed": true,
         "last_outcome": ["status": "uncertain", "at_ms": .number((Date().timeIntervalSince1970 - 90_000) * 1000), "occurrence": "minute:2"]],
        // On demand, prompting the same agent each run: Fix flaky tests, since a webhook run replaced a deleted one.
        ["schedule": ["id": "flake-watch", "enabled": true, "reuse": true, "provider": "claude", "cwd": "/home/me/vendetta",
                      "tmux_session": "vendetta", "prompt": "Rerun the flaky suite and say what changed"],
         "recovery_needed": false,
         "conversation": ["provider": "claude", "session_id": "s-running", "conversation_key": "conv-running",
                          "since_ms": .number((Date().timeIntervalSince1970 - 7200) * 1000)],
         "last_outcome": ["status": "submitted", "at_ms": .number((Date().timeIntervalSince1970 - 3600) * 1000), "occurrence": "manual:4"]],
        // Kept in step with shop's vendetta.toml: read-only but for pause and run now.
        ["schedule": ["id": "file-5a1c0ffee123-nightly-review", "cron": "0 3 * * *", "timezone": "Europe/Athens", "enabled": true,
                      "new": true, "provider": "claude", "cwd": "/home/me/projects/shop", "tmux_session": "shop",
                      "prompt": "Review yesterday's merges.",
                      "source": ["kind": "file", "folder": "/home/me/projects/shop", "id": "nightly-review", "agent": "lead"]],
         "recovery_needed": false],
        ["schedule": ["id": "file-5a1c0ffee123-restock", "cron": "0 9 * * 1", "enabled": false, "reuse": true,
                      "provider": "codex", "cwd": "/home/me/projects/shop/backend", "tmux_session": "shop",
                      "prompt": "Check for outdated dependencies.",
                      "source": ["kind": "file", "folder": "/home/me/projects/shop", "id": "restock"]],
         "recovery_needed": false],
    ]
    /// How many times the app read a schedule's runs.
    nonisolated(unsafe) static var runReads = 0
    private var history: [JSON] = [
        ["id": "flake-watch", "occurrence": "webhook:ci-failed:run-7", "status": "submitted",
         "started_ms": .number((Date().timeIntervalSince1970 - 7200) * 1000), "finished_ms": .number((Date().timeIntervalSince1970 - 7190) * 1000),
         "receipt": ["tmux_session": "vendetta", "replaced": ["session_id": "s-old", "reason": "deleted"]], "topic": "t-running"],
        ["id": "flake-watch", "occurrence": "manual:4", "status": "submitted",
         "started_ms": .number((Date().timeIntervalSince1970 - 3600) * 1000), "finished_ms": .number((Date().timeIntervalSince1970 - 3590) * 1000),
         "receipt": ["tmux_session": "vendetta"], "topic": "t-running"],
    ]

    /// A demo world has no tasks or schedules of these.
    func empty() { lock.withLock { (items, schedules, history) = ([], [], []) } }

    /// A daily or weekly cron in the scheduler's words.
    private static func words(_ cron: String) -> String? {
        let fields = cron.split(separator: " ").map(String.init)
        guard fields.count == 5, let minute = Int(fields[0]), let hour = Int(fields[1]), fields[2] == "*", fields[3] == "*" else { return nil }
        let time = String(format: "%02d:%02d", hour, minute)
        switch fields[4] {
        case "*": return "Every day at \(time)"
        case "1-5": return "Weekdays at \(time)"
        case let day:
            let names = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"]
            return Int(day).flatMap { names.indices.contains($0) ? "Every \(names[$0]) at \(time)" : nil }
        }
    }

    /// Why a create or update is refused, as the scheduler checks it: exactly
    /// one timing and one target, and the same agent only with providers that resume.
    private func invalid(_ config: [String: JSON]) -> String? {
        let timings = [config["cron"]?.string != nil, config["at"]?.string != nil, config["on_demand"] == true]
        let targets = [config["new"] == true, config["reuse"] == true, config["session_id"]?.string != nil]
        if timings.filter({ $0 }).count != 1 { return "Give exactly one of cron, at, or on_demand" }
        if targets.filter({ $0 }).count != 1 { return "Give exactly one of new, reuse, or session_id" }
        if config["reuse"] == true, !["claude", "codex", "omp"].contains(config["provider"]?.string ?? "") {
            return "reuse works with omp, codex, and claude"
        }
        return nil
    }

    /// A schedule's prompt, by id, as its note on the canvas shows it.
    func prompt(_ id: String) -> String? {
        lock.withLock { schedules.first { $0["schedule"]?["id"].string == id }?["schedule"]?["prompt"].string }
    }

    private func hash(_ task: [String: JSON]) -> String { "h\(task["id"]?.string ?? "")-\(task["revision"]?.int ?? 0)" }

    func tasks() -> JSON {
        lock.withLock {
            let active = items.filter { ["open", "in_progress", "blocked"].contains($0["status"]?.string ?? "") }
                .map { task -> JSON in
                    var task = task
                    task["hash"] = .string(hash(task))
                    return .object(task)
                }
            return ["type": "tasks", "available": true, "timezone": "Europe/Athens", "pending": 1, "tasks": .array(active)]
        }
    }

    func task(_ frame: JSON) -> JSON {
        lock.withLock {
            let args = frame["args"]
            let reply = { (ok: Bool, value: JSON, message: String?) -> JSON in
                ["type": "task_result", "request": frame["request"], "action": "mutate", "ok": .bool(ok), "value": value,
                 "message": message.map(JSON.string) ?? .null, "uncertain": false]
            }
            guard case .object(let patch) = args["patch"] else { return reply(false, .null, "Task change needs a patch") }
            if patch["snoozed_until"] != nil && patch.count > 1 {
                return reply(false, .null, "Snoozing changes nothing else, never the deadline")
            }
            var index = items.count
            if let id = args["id"].string {
                guard let found = items.firstIndex(where: { $0["id"]?.string == id }) else {
                    return reply(false, .null, "Task ID missing or duplicated")
                }
                guard args["expected_hash"].string == hash(items[found]) else {
                    return reply(false, .null, "expected_hash does not match current task")
                }
                index = found
            } else {
                revision += 1
                items.append(["id": .string("task-\(revision)"), "status": "open", "priority": "normal"])
            }
            for (key, value) in patch { items[index][key] = value }
            items[index]["revision"] = .number(Double((items[index]["revision"]?.int ?? 0) + 1))
            return reply(true, ["hash": .string(hash(items[index]))], nil)
        }
    }

    func schedule(_ frame: JSON) -> JSON {
        lock.withLock {
            let args = frame["args"]
            let action = frame["action"].string ?? ""
            var value: JSON = [:]
            var error: String?
            let index = schedules.firstIndex { $0["schedule"]?["id"].string == args["id"].string }
            let readOnly = index.map { schedules[$0]["schedule"]?["source"] != nil } == true
            switch action {
            case "list":
                // With the scheduler's next run and cron in words.
                value = ["running": true, "schedules": .array(schedules.map { record in
                    var record = record
                    let enabled = record["schedule"]?["enabled"] == true && record["recovery_needed"] != true
                    // On demand has no time of its own.
                    let timed = record["schedule"]?["cron"].string != nil || record["schedule"]?["at"].string != nil
                    record["next_run"] = enabled && timed ? .string(HubTime.stamp(Date().addingTimeInterval(3 * 3600))) : .null
                    record["description"] = (record["schedule"]?["cron"].string).flatMap(Self.words).map(JSON.string) ?? .null
                    return .object(record)
                })]
            case "preview":
                if (args["cron"].string ?? "").split(separator: " ").count != 5 {
                    error = "Use five numeric fields: minute hour day month weekday"
                } else {
                    value = ["next_run": .string(HubTime.stamp(Date().addingTimeInterval(3600))), "description": Self.words(args["cron"].string ?? "").map(JSON.string) ?? .null]
                }
            case "history":
                Self.runReads += 1
                value = ["history": .array(history.filter { $0["id"] == args["id"] })]
            case "create":
                if index != nil {
                    error = "Schedule ID already exists"
                } else if case .object(var config) = args {
                    if let problem = invalid(config) {
                        error = problem
                        break
                    }
                    // As the scheduler stores it: on demand has neither cron nor at.
                    config["on_demand"] = nil
                    config["enabled"] = true
                    schedules.append(["schedule": .object(config), "recovery_needed": false])
                }
            case "update" where readOnly, "delete" where readOnly:
                error = "read_only: its project's vendetta.toml keeps it; edit the file"
            case "update":
                if let index, case .object(var config) = args {
                    if let problem = invalid(config) {
                        error = problem
                        break
                    }
                    let old = schedules[index]["schedule"] ?? .null
                    config["on_demand"] = nil
                    config["enabled"] = old["enabled"].bool.map(JSON.bool) ?? true
                    // Another provider, folder, or target forgets the reused agent.
                    if config["reuse"] != true || config["provider"] != old["provider"] || config["cwd"] != old["cwd"] {
                        schedules[index]["conversation"] = nil
                    }
                    schedules[index]["schedule"] = .object(config)
                } else {
                    error = "Unknown schedule"
                }
            case "enable", "disable":
                guard let index, case .object(var config) = schedules[index]["schedule"] else {
                    error = "Unknown schedule"
                    break
                }
                if action == "enable" && schedules[index]["recovery_needed"] == true && args["acknowledge_uncertain"] != true {
                    error = "Recovery is needed; acknowledge after reconciling"
                    break
                }
                if action == "enable" { schedules[index]["recovery_needed"] = false }
                config["enabled"] = .bool(action == "enable")
                schedules[index]["schedule"] = .object(config)
            case "run":
                guard let index else {
                    error = "Unknown schedule"
                    break
                }
                let at = JSON.number(Date().timeIntervalSince1970 * 1000)
                // Like a lost dispatch: the prompt may or may not have arrived.
                schedules[index]["recovery_needed"] = true
                schedules[index]["last_outcome"] = ["status": "uncertain", "at_ms": at, "occurrence": "manual:1"]
                // A reusing schedule keeps the agent its run started, even an uncertain one.
                if schedules[index]["schedule"]?["reuse"] == true, schedules[index]["conversation"] == nil {
                    schedules[index]["conversation"] = [
                        "provider": schedules[index]["schedule"]?["provider"] ?? "claude", "session_id": "s-running",
                        "conversation_key": "conv-running", "since_ms": at,
                    ]
                }
                history.append(["id": args["id"], "occurrence": "manual:1", "status": "uncertain", "started_ms": at,
                                "error": "The agent did not confirm the prompt"])
                value = ["outcomes": []]
            case "delete":
                if let index { schedules.remove(at: index) } else { error = "Unknown schedule" }
            default:
                error = "Unsupported schedule action"
            }
            return ["type": "schedule_result", "request": frame["request"], "action": .string(action),
                    "ok": .bool(error == nil), "value": value, "message": error.map(JSON.string) ?? .null, "uncertain": false]
        }
    }
}

#endif
