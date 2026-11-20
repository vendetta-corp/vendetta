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

    public var name: String {
        switch self {
        case .succeeded: "succeeded"
        case .submitted: "submitted"
        case .suppressed: "suppressed"
        case .failed: "failed"
        case .uncertain: "uncertain"
        case .other(let text): text
        }
    }

    public var label: String { scheduleRunLabel(status: name) }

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

    public var label: String { scheduleTargetLabel(target: rawValue) }

    /// The harnesses it can start or prompt, of those the app knows.
    public var providers: [String] { scheduleTargetProviders(harnesses: KnownHarnesses.json, target: rawValue) }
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
        guard let provider = json["provider"].string, let sessionId = json["sessionId"].string,
            let key = json["conversationKey"].string
        else { return nil }
        self.provider = provider
        self.sessionId = sessionId
        conversationKey = key
        sessionFile = json["sessionFile"].string
        since = Date(timeIntervalSince1970: (json["sinceMs"].number ?? 0) / 1000)
    }
}

/// A native Vendetta schedule. Everything but `enabled` and the recovery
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
        guard let folder = json["folder"].string, let id = json["id"].string else { return nil }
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
    /// From a project's vendetta.toml: never edited or deleted here.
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

    /// One record of `schedules` `list`.
    init?(record: JSON) {
        guard let read = try? JSON.parse(schedulesRead(json: JSON.object(["schedules": [record]]).serialized())),
            let first = read["schedules"].array?.first
        else { return nil }
        self.init(kit: first)
    }

    /// One schedule as the kit read it (`schedules::Schedule`).
    init?(kit json: JSON) {
        guard let id = json["id"].string else { return nil }
        let ms = { (key: String) in json[key].number.map { Date(timeIntervalSince1970: $0 / 1000) } }
        self.init(
            id: id, cron: json["cron"].string, at: json["at"].string, onDemand: json["onDemand"].bool ?? false,
            timezone: json["timezone"].string, provider: json["provider"].string, sessionId: json["sessionId"].string,
            target: json["target"].string.flatMap(ScheduleTarget.init(rawValue:)) ?? .new,
            sessionFile: json["sessionFile"].string, cwd: json["cwd"].string ?? "",
            tmuxSession: json["tmuxSession"].string ?? "", prompt: json["prompt"].string ?? "",
            enabled: json["enabled"].bool ?? false, recoveryNeeded: json["recoveryNeeded"].bool ?? false,
            lastOutcome: json["lastStatus"].string.map {
                ScheduleOutcome(status: RunStatus($0), at: ms("lastAtMs") ?? Date(timeIntervalSince1970: 0), occurrence: json["lastOccurrence"].string ?? "")
            },
            consumed: json["consumed"].bool ?? false)
        nextRun = ms("nextRunMs")
        description = json["description"].string
        conversation = ScheduleConversation(json: json["conversation"])
        file = ScheduleSource(json: json["file"])
    }

    public var once: Date? { at.flatMap(HubTime.parse) }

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
        let read = (try? JSON.parse(schedulesRead(json: json.serialized()))) ?? .null
        running = read["running"].bool ?? false
        schedules = (read["schedules"].array ?? []).compactMap(Schedule.init(kit:))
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
    /// Run by hand: not at its time, nor by a trigger.
    public var manual: Bool
    /// What triggered it: its source and name, such as `webhook deploy`.
    public var trigger: String?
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

    /// One run as the kit read it (`schedules::Run`).
    init?(kit json: JSON) {
        guard let schedule = json["schedule"].string, let status = json["status"].string,
            let started = json["startedMs"].number
        else { return nil }
        self.schedule = schedule
        occurrence = json["occurrence"].string ?? ""
        self.status = RunStatus(status)
        self.started = Date(timeIntervalSince1970: started / 1000)
        finished = json["finishedMs"].number.map { Date(timeIntervalSince1970: $0 / 1000) }
        error = json["error"].string
        tmuxSession = json["tmuxSession"].string
        topic = json["topic"].string
        trigger = json["trigger"].string
        manual = json["manual"].bool ?? false
        replacedReason = json["replacedReason"].string
        replaced = json["replaced"].string.map { ($0, json["replacedCause"].string ?? "missing") }
    }

    /// Why the agent it replaced was gone, in words.
    public var replacedReason: String?

    /// Newest first.
    public static func list(_ json: JSON) -> [ScheduleRun] {
        ((try? JSON.parse(scheduleRunsRead(json: json.serialized())))?.array ?? []).compactMap(ScheduleRun.init(kit:))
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
