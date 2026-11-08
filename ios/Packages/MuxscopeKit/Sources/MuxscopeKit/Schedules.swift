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

/// Which agent each of a schedule's runs prompts.
public enum ScheduleTarget: String, CaseIterable, Sendable {
    /// A new agent every run.
    case new
    /// The same agent every run: the first run starts it, later ones prompt
    /// it, resuming it once it exited.
    case reuse
    /// One exact conversation.
    case session

    public var label: String {
        switch self {
        case .new: return "New each time"
        case .reuse: return "Same agent each time"
        case .session: return "Resume one"
        }
    }

    /// The providers that can run it.
    public var providers: [String] {
        switch self {
        case .new: return ["claude", "codex", "omp", "opencode"]
        case .reuse: return ["claude", "codex", "omp"]
        case .session: return ["claude", "codex", "omp", "opencode", "gemini", "aider"]
        }
    }
}

/// The agent a reusing schedule's runs prompt, once a run started one.
public struct ScheduleConversation: Equatable, Sendable {
    public var provider: String
    public var sessionId: String
    /// What history entries name it by; theirs with an app chat opens it.
    public var conversationKey: String
    public var sessionFile: String?
    public var since: Date

    init?(json: JSON) {
        guard let provider = json["provider"].string, let sessionId = json["session_id"].string,
            let key = json["conversation_key"].string
        else { return nil }
        self.provider = provider
        self.sessionId = sessionId
        conversationKey = key
        sessionFile = json["session_file"].string
        since = Date(timeIntervalSince1970: (json["since_ms"].number ?? 0) / 1000)
    }
}

/// A native Muxscope schedule. Everything but `enabled` and the recovery
/// state is configuration, which an update replaces as a whole.
/// The project file a schedule comes from: kept in step with it, so the
/// app shows it read-only, but for pause and run now.
public struct ScheduleSource: Equatable, Sendable {
    public var folder: String
    /// Its id in the file.
    public var id: String
    /// The declared agent it prompts, if any.
    public var agent: String?

    public init(folder: String, id: String, agent: String? = nil) {
        self.folder = folder
        self.id = id
        self.agent = agent
    }

    init?(json: JSON) {
        guard json["kind"].string == "file", let folder = json["folder"].string, let id = json["id"].string else { return nil }
        self.init(folder: folder, id: id, agent: json["agent"].string)
    }
}

public struct Schedule: Equatable, Sendable, Identifiable {
    public var id: String
    public var cron: String?
    /// A one-time run, as the scheduler stores it.
    public var at: String?
    /// No time of its own: it runs only when run by hand or by a webhook.
    public var onDemand: Bool
    public var timezone: String?
    public var provider: String?
    public var sessionId: String?
    public var target: ScheduleTarget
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
    /// The agent a reusing schedule's runs prompt, once a run started one.
    public var conversation: ScheduleConversation?
    /// From a project's muxscope.toml: never edited or deleted here.
    public var file: ScheduleSource?

    /// Edited and deleted only in its file.
    public var readOnly: Bool { file != nil }

    /// What it is called: a file schedule by its id in the file, not the internal one.
    public var title: String { file?.id ?? id }

    public init(
        id: String, cron: String? = nil, at: String? = nil, onDemand: Bool = false, timezone: String? = nil,
        provider: String? = nil, sessionId: String? = nil, target: ScheduleTarget = .new, sessionFile: String? = nil,
        cwd: String = "", tmuxSession: String = "", prompt: String = "", enabled: Bool = true,
        recoveryNeeded: Bool = false, lastOutcome: ScheduleOutcome? = nil, consumed: Bool = false
    ) {
        self.id = id
        self.cron = cron
        self.at = at
        self.onDemand = onDemand
        self.timezone = timezone
        self.provider = provider
        self.sessionId = sessionId
        self.target = target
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
        let target: ScheduleTarget =
            schedule["reuse"].bool == true
            ? .reuse : schedule["new"].bool ?? (schedule["session_id"].string == nil) ? .new : .session
        self.init(
            id: id, cron: schedule["cron"].string, at: schedule["at"].string,
            onDemand: schedule["cron"].string == nil && schedule["at"].string == nil,
            timezone: schedule["timezone"].string,
            provider: schedule["provider"].string, sessionId: schedule["session_id"].string, target: target,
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
        conversation = ScheduleConversation(json: record["conversation"])
        file = ScheduleSource(json: schedule["source"]) ?? ScheduleSource(json: record["source"])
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
        } else {
            value["on_demand"] = true
        }
        switch target {
        case .new:
            value["new"] = true
            if let provider, !provider.isEmpty { value["provider"] = .string(provider) }
        case .reuse:
            value["reuse"] = true
            value["provider"] = provider.map(JSON.string) ?? .null
        case .session:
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
            .sorted { $0.title.localizedCaseInsensitiveCompare($1.title) == .orderedAscending }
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
    /// Run by hand: not at its time, nor by a webhook.
    public var manual: Bool
    /// The webhook that ran it.
    public var webhook: String?
    /// The app chat of the conversation this run started or resumed.
    public var topic: String?
    /// A reusing schedule's agent this run found gone, and so replaced with a new one.
    public var replaced: (sessionId: String, reason: String)?

    public static func == (a: ScheduleRun, b: ScheduleRun) -> Bool {
        a.schedule == b.schedule && a.occurrence == b.occurrence && a.status == b.status && a.started == b.started
            && a.finished == b.finished && a.error == b.error && a.tmuxSession == b.tmuxSession && a.topic == b.topic
            && a.replaced?.sessionId == b.replaced?.sessionId && a.replaced?.reason == b.replaced?.reason
    }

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
        // `webhook:HOOK:RUN`
        let parts = occurrence.split(separator: ":", maxSplits: 2).map(String.init)
        webhook = parts.count == 3 && parts[0] == "webhook" ? parts[1] : nil
        manual = webhook == nil && !occurrence.hasPrefix("minute:") && !occurrence.hasPrefix("at:")
        let replaced = json["receipt"]["replaced"]
        self.replaced = replaced["session_id"].string.map { ($0, replaced["reason"].string ?? "missing") }
    }

    /// Why the agent it replaced was gone, in words.
    public var replacedReason: String? {
        replaced.map { $0.reason == "deleted" ? "it was deleted from the history" : "its provider no longer has it" }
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
