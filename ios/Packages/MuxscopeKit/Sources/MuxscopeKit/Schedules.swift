import Foundation

/// How an occurrence ended, as the scheduler records it.
public enum RunStatus: Equatable, Sendable {
    /// The prompt was submitted. This is not the agent finishing the work.
    case succeeded
    case submitted
    case suppressed
    case failed
    /// Dispatch began and its outcome is unknown: it may or may not have reached the agent.
    case uncertain
    case other(String)

    public init(_ text: String) {
        switch text {
        case "succeeded": self = .succeeded
        case "submitted": self = .submitted
        case "suppressed": self = .suppressed
        case "failed": self = .failed
        case "uncertain": self = .uncertain
        default: self = .other(text)
        }
    }

    public var label: String {
        switch self {
        case .succeeded, .submitted: return "Prompt sent"
        case .suppressed: return "Skipped"
        case .failed: return "Failed"
        case .uncertain: return "Outcome unknown"
        case .other(let text): return text.capitalized
        }
    }

    public var troubled: Bool { self == .failed || self == .uncertain }
}

public struct ScheduleOutcome: Equatable, Sendable {
    public var status: RunStatus
    public var at: Date
    public var occurrence: String
}

/// A native Muxscope schedule. Everything but `enabled` and the recovery
/// state is configuration, which an update replaces as a whole.
public struct Schedule: Equatable, Sendable, Identifiable {
    public var id: String
    public var cron: String?
    /// A one-time run, as the scheduler stores it.
    public var at: String?
    public var timezone: String?
    public var provider: String?
    public var sessionId: String?
    public var isNew: Bool
    public var sessionFile: String?
    public var cwd: String
    public var tmuxSession: String
    public var prompt: String
    public var enabled: Bool
    /// A failed or uncertain run blocks further runs until the owner checks
    /// what happened and acknowledges it.
    public var recoveryNeeded: Bool
    public var lastOutcome: ScheduleOutcome?
    /// A one-time schedule that already ran (or started to) never runs again
    /// unless its time is changed.
    public var consumed: Bool
    /// When it next runs by itself, as the scheduler sees it.
    public var nextRun: Date?
    /// Its cron in words, for common patterns.
    public var description: String?

    public init(
        id: String, cron: String? = nil, at: String? = nil, timezone: String? = nil, provider: String? = nil,
        sessionId: String? = nil, isNew: Bool = true, sessionFile: String? = nil, cwd: String = "",
        tmuxSession: String = "", prompt: String = "", enabled: Bool = true, recoveryNeeded: Bool = false,
        lastOutcome: ScheduleOutcome? = nil, consumed: Bool = false
    ) {
        self.id = id
        self.cron = cron
        self.at = at
        self.timezone = timezone
        self.provider = provider
        self.sessionId = sessionId
        self.isNew = isNew
        self.sessionFile = sessionFile
        self.cwd = cwd
        self.tmuxSession = tmuxSession
        self.prompt = prompt
        self.enabled = enabled
        self.recoveryNeeded = recoveryNeeded
        self.lastOutcome = lastOutcome
        self.consumed = consumed
    }

    init?(record: JSON) {
        let schedule = record["schedule"]
        guard let id = schedule["id"].string, schedule["hub"].isNull else { return nil }
        let outcome = record["last_outcome"]
        self.init(
            id: id, cron: schedule["cron"].string, at: schedule["at"].string, timezone: schedule["timezone"].string,
            provider: schedule["provider"].string, sessionId: schedule["session_id"].string,
            isNew: schedule["new"].bool ?? (schedule["session_id"].string == nil),
            sessionFile: schedule["session_file"].string, cwd: schedule["cwd"].string ?? "",
            tmuxSession: schedule["tmux_session"].string ?? "", prompt: schedule["prompt"].string ?? "",
            enabled: schedule["enabled"].bool ?? false, recoveryNeeded: record["recovery_needed"].bool ?? false,
            lastOutcome: outcome["status"].string.map {
                ScheduleOutcome(
                    status: RunStatus($0), at: Date(timeIntervalSince1970: (outcome["at_ms"].number ?? 0) / 1000),
                    occurrence: outcome["occurrence"].string ?? "")
            },
            consumed: schedule["at"].string != nil && record["last_claimed_at"].string == schedule["at"].string)
        nextRun = record["next_run"].string.flatMap(HubTime.parse)
        description = record["description"].string
    }

    public var once: Date? { at.flatMap(HubTime.parse) }

    /// The arguments for `create` and `update`, which replace every field.
    public var config: JSON {
        var value: [String: JSON] = [
            "id": .string(id), "cwd": .string(cwd), "tmux_session": .string(tmuxSession), "prompt": .string(prompt),
        ]
        if let cron {
            value["cron"] = .string(cron)
            if let timezone, !timezone.isEmpty { value["timezone"] = .string(timezone) }
        } else if let at {
            value["at"] = .string(at)
        }
        if isNew {
            value["new"] = true
            if let provider, !provider.isEmpty { value["provider"] = .string(provider) }
        } else {
            value["provider"] = provider.map(JSON.string) ?? .null
            value["session_id"] = sessionId.map(JSON.string) ?? .null
            if let sessionFile, !sessionFile.isEmpty { value["session_file"] = .string(sessionFile) }
        }
        return .object(value)
    }
}

public struct SchedulerStatus: Equatable, Sendable {
    public var running: Bool
    public var schedules: [Schedule]

    public init(running: Bool, schedules: [Schedule]) {
        self.running = running
        self.schedules = schedules
    }

    public init(json: JSON) {
        running = json["running"].bool ?? false
        schedules = (json["schedules"].array ?? []).compactMap(Schedule.init(record:))
            .sorted { $0.id.localizedCaseInsensitiveCompare($1.id) == .orderedAscending }
    }
}

/// One past occurrence of a schedule.
public struct ScheduleRun: Equatable, Sendable, Identifiable {
    public var schedule: String
    public var occurrence: String
    public var status: RunStatus
    public var started: Date
    /// Missing while the run is in progress, or when it was interrupted.
    public var finished: Date?
    public var error: String?
    public var tmuxSession: String?
    public var manual: Bool
    /// The app chat of the conversation this run started or resumed.
    public var topic: String?

    public var id: String { "\(schedule)|\(occurrence)|\(started.timeIntervalSince1970)" }

    public init?(json: JSON) {
        guard let schedule = json["id"].string, let status = json["status"].string,
            let started = json["started_ms"].number
        else { return nil }
        self.schedule = schedule
        occurrence = json["occurrence"].string ?? ""
        self.status = RunStatus(status)
        self.started = Date(timeIntervalSince1970: started / 1000)
        finished = json["finished_ms"].number.map { Date(timeIntervalSince1970: $0 / 1000) }
        error = json["error"].string
        tmuxSession = json["receipt"]["tmux_session"].string
        topic = json["topic"].string
        manual = !occurrence.hasPrefix("minute:") && !occurrence.hasPrefix("at:")
    }

    /// Newest first.
    public static func list(_ json: JSON) -> [ScheduleRun] {
        (json["history"].array ?? json.array ?? []).compactMap(ScheduleRun.init(json:)).reversed()
    }
}

/// A draft's timing as the scheduler reads it: its next run and cron in words.
public struct TimingPreview: Equatable, Sendable {
    public var next: Date?
    public var description: String?

    public init(json: JSON) {
        next = json["next_run"].string.flatMap(HubTime.parse)
        description = json["description"].string
    }
}
