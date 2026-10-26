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
    }

    public var once: Date? { at.flatMap(HubTime.parse) }

    /// The next automatic run, if any.
    public func nextRun(after now: Date) -> Date? {
        guard enabled, !recoveryNeeded else { return nil }
        if let cron {
            let zone = timezone.flatMap { TimeZone(identifier: $0) } ?? TimeZone(identifier: "UTC")!
            return Cron(cron)?.next(after: now, in: zone)
        }
        guard !consumed, let once else { return nil }
        // An overdue one-off runs once when the worker next evaluates it.
        return once
    }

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

/// The scheduler's numeric five-field cron: `*`, lists, ranges, and steps.
/// When both day fields are restricted, either may match; a field starting
/// with `*` counts as unrestricted, as in Vixie cron and the scheduler.
public struct Cron: Equatable, Sendable {
    struct Field: Equatable, Sendable {
        var values: Set<Int>
        var wildcard: Bool

        init?(_ text: String, _ min: Int, _ max: Int, sunday: Bool = false) {
            guard !text.isEmpty else { return nil }
            values = []
            for item in text.split(separator: ",", omittingEmptySubsequences: false) {
                let parts = item.split(separator: "/", omittingEmptySubsequences: false)
                guard parts.count <= 2 else { return nil }
                let step = parts.count == 2 ? Field.number(parts[1]) : 1
                guard let step, step > 0, step <= max - min + 1 else { return nil }
                let range = parts[0]
                let first: Int
                let last: Int
                if range == "*" {
                    (first, last) = (min, max)
                } else if let dash = range.firstIndex(of: "-") {
                    guard let a = Field.number(range[..<dash]), let b = Field.number(range[range.index(after: dash)...])
                    else { return nil }
                    (first, last) = (a, b)
                } else {
                    guard let a = Field.number(range) else { return nil }
                    (first, last) = (a, parts.count == 2 ? max : a)
                }
                guard first >= min, last <= max, first <= last else { return nil }
                for value in stride(from: first, through: last, by: step) {
                    values.insert(sunday && value == 7 ? 0 : value)
                }
            }
            wildcard = text.hasPrefix("*")
        }

        static func number(_ text: Substring) -> Int? {
            guard !text.isEmpty, text.allSatisfy(\.isASCII), text.allSatisfy(\.isNumber) else { return nil }
            return Int(text)
        }
    }

    let minute: Field
    let hour: Field
    let day: Field
    let month: Field
    let weekday: Field

    public init?(_ text: String) {
        let fields = text.split(whereSeparator: \.isWhitespace).map(String.init)
        guard fields.count == 5, let minute = Field(fields[0], 0, 59), let hour = Field(fields[1], 0, 23),
            let day = Field(fields[2], 1, 31), let month = Field(fields[3], 1, 12),
            let weekday = Field(fields[4], 0, 7, sunday: true)
        else { return nil }
        (self.minute, self.hour, self.day, self.month, self.weekday) = (minute, hour, day, month, weekday)
    }

    func matchesDay(day: Int, weekday: Int) -> Bool {
        let dom = self.day.values.contains(day)
        let dow = self.weekday.values.contains(weekday)
        return self.day.wildcard || self.weekday.wildcard ? dom && dow : dom || dow
    }

    /// The first run strictly after `now`, in local wall time of `zone`.
    /// A wall time skipped by a daylight-saving jump runs just after the gap.
    public func next(after now: Date, in zone: TimeZone) -> Date? {
        let calendar = Calendar.gregorian(zone)
        guard var dayStart = calendar.dateInterval(of: .day, for: now)?.start else { return nil }
        // Leap-day schedules can wait years.
        for _ in 0..<(366 * 8) {
            let parts = calendar.dateComponents([.year, .month, .day, .weekday], from: dayStart)
            if let month = parts.month, let day = parts.day, let weekday = parts.weekday,
                self.month.values.contains(month), matchesDay(day: day, weekday: weekday - 1)
            {
                for hour in hour.values.sorted() {
                    for minute in minute.values.sorted() {
                        var wall = parts
                        wall.hour = hour
                        wall.minute = minute
                        wall.weekday = nil
                        if let date = calendar.date(from: wall), date > now { return date }
                    }
                }
            }
            guard let next = calendar.date(byAdding: .day, value: 1, to: dayStart) else { return nil }
            dayStart = next
        }
        return nil
    }

    /// Plain words for common patterns; nil for anything else.
    public static func describe(_ text: String) -> String? {
        guard Cron(text) != nil else { return nil }
        let f = text.split(whereSeparator: \.isWhitespace).map(String.init)
        guard let minute = Int(f[0]) else {
            if f[0] == "*" && f[1...].allSatisfy({ $0 == "*" }) { return "Every minute" }
            if f[0].hasPrefix("*/"), f[1...].allSatisfy({ $0 == "*" }) { return "Every \(f[0].dropFirst(2)) minutes" }
            return nil
        }
        if f[1] == "*" && f[2] == "*" && f[3] == "*" && f[4] == "*" {
            return String(format: "Every hour at :%02d", minute)
        }
        guard let hour = Int(f[1]), f[3] == "*" else { return nil }
        let time = String(format: "%02d:%02d", hour, minute)
        switch (f[2], f[4]) {
        case ("*", "*"): return "Every day at \(time)"
        case ("*", "1-5"): return "Weekdays at \(time)"
        case ("*", "0,6"), ("*", "6,0"), ("*", "6-7"): return "Weekends at \(time)"
        case ("*", let days):
            let names = Calendar.gregorian(.current).weekdaySymbols
            let list = days.split(separator: ",").compactMap { Int($0) }
            guard !list.isEmpty, list.count == days.split(separator: ",").count, list.allSatisfy({ (0...7).contains($0) })
            else { return nil }
            return "Every " + list.map { names[$0 % 7] }.joined(separator: ", ") + " at \(time)"
        case (let day, "*"):
            guard let day = Int(day) else { return nil }
            return "Monthly on day \(day) at \(time)"
        default: return nil
        }
    }
}
