import Foundation

/// A hub date: a whole day, or an exact moment, in a named time zone.
public enum HubTime: Equatable, Sendable {
    case day(String, zone: String)
    case moment(Date, zone: String)

    init?(json: JSON, zone fallback: String) {
        let zone = json["zone"].string ?? fallback
        if let day = json["date"].string {
            self = .day(day, zone: zone)
        } else if let instant = json["instant"].string.flatMap(HubTime.parse) {
            self = .moment(instant, zone: zone)
        } else {
            return nil
        }
    }

    public var zone: String {
        switch self {
        case .day(_, let zone), .moment(_, let zone): return zone
        }
    }

    public var timeZone: TimeZone { TimeZone(identifier: zone) ?? .current }

    /// The start of the day, or the moment.
    public var start: Date? {
        switch self {
        case .moment(let date, _): return date
        case .day(let day, _): return HubTime.dayStart(day, in: timeZone)
        }
    }

    /// When a deadline passes: the end of a whole day, or the moment.
    public var end: Date? {
        switch self {
        case .moment(let date, _): return date
        case .day(let day, _):
            return HubTime.dayStart(day, in: timeZone).flatMap {
                Calendar.gregorian(timeZone).date(byAdding: .day, value: 1, to: $0)
            }
        }
    }

    public var hasTime: Bool {
        if case .moment = self { return true }
        return false
    }

    public var json: JSON {
        switch self {
        case .day(let day, let zone): return ["date": .string(day), "zone": .string(zone)]
        case .moment(let date, let zone): return ["instant": .string(HubTime.stamp(date)), "zone": .string(zone)]
        }
    }

    /// A day in `zone` from the calendar day of `date` there.
    public static func day(of date: Date, zone: String) -> HubTime {
        let calendar = Calendar.gregorian(TimeZone(identifier: zone) ?? .current)
        let parts = calendar.dateComponents([.year, .month, .day], from: date)
        return .day(
            String(format: "%04d-%02d-%02d", parts.year ?? 0, parts.month ?? 0, parts.day ?? 0), zone: zone)
    }

    static func dayStart(_ day: String, in zone: TimeZone) -> Date? {
        let parts = day.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 3 else { return nil }
        return Calendar.gregorian(zone).date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2]))
    }

    /// RFC 3339 with any number of fractional digits, which the hub writes.
    public static func parse(_ text: String) -> Date? {
        var text = text
        if let dot = text.firstIndex(of: "."),
            let end = text[dot...].firstIndex(where: { $0 == "Z" || $0 == "+" || $0 == "-" })
        {
            text.removeSubrange(dot..<end)
        }
        return ISO8601DateFormatter().date(from: text)
    }

    /// Whole-second UTC, as the hub and scheduler expect.
    public static func stamp(_ date: Date) -> String {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        return formatter.string(from: Date(timeIntervalSince1970: date.timeIntervalSince1970.rounded(.down)))
    }
}

extension Calendar {
    public static func gregorian(_ zone: TimeZone) -> Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        return calendar
    }
}

/// One of the Master's personal tasks from the hub.
public struct PersonalTask: Equatable, Sendable, Identifiable {
    public enum Status: String, CaseIterable, Sendable {
        case open, inProgress = "in_progress", blocked, done, canceled

        public var label: String {
            switch self {
            case .open: return "Open"
            case .inProgress: return "In Progress"
            case .blocked: return "Blocked"
            case .done: return "Done"
            case .canceled: return "Canceled"
            }
        }
    }

    public enum Priority: String, CaseIterable, Sendable, Comparable {
        case low, normal, high, urgent

        public var label: String { rawValue.capitalized }
        var rank: Int { Priority.allCases.firstIndex(of: self) ?? 1 }
        public static func < (a: Priority, b: Priority) -> Bool { a.rank < b.rank }
    }

    public var id: String
    /// The version this view is based on; an edit naming an older one conflicts.
    public var hash: String
    public var title: String
    public var status: Status
    public var priority: Priority
    public var scheduled: HubTime?
    public var deadline: HubTime?
    public var snoozedUntil: Date?
    public var nextReminder: Date?

    public init(
        id: String, hash: String, title: String, status: Status = .open, priority: Priority = .normal,
        scheduled: HubTime? = nil, deadline: HubTime? = nil, snoozedUntil: Date? = nil, nextReminder: Date? = nil
    ) {
        self.id = id
        self.hash = hash
        self.title = title
        self.status = status
        self.priority = priority
        self.scheduled = scheduled
        self.deadline = deadline
        self.snoozedUntil = snoozedUntil
        self.nextReminder = nextReminder
    }

    init?(json: JSON, zone: String) {
        guard let id = json["id"].string, let hash = json["hash"].string, let title = json["title"].string else {
            return nil
        }
        self.init(
            id: id, hash: hash, title: title,
            status: json["status"].string.flatMap(Status.init) ?? .open,
            priority: json["priority"].string.flatMap(Priority.init) ?? .normal,
            scheduled: HubTime(json: json["scheduled"], zone: zone),
            deadline: HubTime(json: json["deadline"], zone: zone),
            snoozedUntil: json["snoozed_until"].string.flatMap(HubTime.parse),
            nextReminder: json["next_reminder"].string.flatMap(HubTime.parse))
    }

    public func overdue(at now: Date) -> Bool {
        deadline?.end.map { $0 <= now } ?? false
    }

    public func snoozed(at now: Date) -> Bool {
        snoozedUntil.map { $0 > now } ?? false
    }

    /// When the task next matters: its deadline, or else its start.
    var due: Date? { deadline?.end ?? scheduled?.start }
}

/// The Master's active personal tasks.
public struct TaskList: Equatable, Sendable {
    public var available: Bool
    public var message: String?
    public var tasks: [PersonalTask]
    /// The hub's home time zone, for new dates.
    public var timezone: String
    /// Captures still waiting for the Master to interpret.
    public var pending: Int

    public init(
        available: Bool, message: String? = nil, tasks: [PersonalTask] = [], timezone: String = "UTC",
        pending: Int = 0
    ) {
        self.available = available
        self.message = message
        self.tasks = tasks
        self.timezone = timezone
        self.pending = pending
    }

    init(frame: JSON) {
        guard frame["available"].bool == true, let items = frame["tasks"].array else {
            self.init(available: false, message: frame["message"].string ?? "Tasks are unavailable")
            return
        }
        let zone = frame["timezone"].string ?? TimeZone.current.identifier
        self.init(
            available: true, tasks: items.compactMap { PersonalTask(json: $0, zone: zone) }, timezone: zone,
            pending: frame["pending"].int ?? 0)
    }

    /// Overdue first, then by deadline or start, then priority; undated last.
    public func ordered(at now: Date) -> [PersonalTask] {
        tasks.sorted { a, b in
            let (lateA, lateB) = (a.overdue(at: now), b.overdue(at: now))
            if lateA != lateB { return lateA }
            switch (a.due, b.due) {
            case (let x?, let y?) where x != y: return x < y
            case (.some, nil): return true
            case (nil, .some): return false
            default: break
            }
            if a.priority != b.priority { return a.priority > b.priority }
            return a.title.localizedCaseInsensitiveCompare(b.title) == .orderedAscending
        }
    }
}

/// One owner edit to a personal task, sent once under its own mutation ID.
/// Edits carry the hash they were based on, so a change made elsewhere in the
/// meantime conflicts instead of being overwritten.
public struct TaskChange: Equatable, Sendable {
    public var id: String?
    public var hash: String?
    public var patch: [String: JSON]
    public let mutationId: String

    public init(task: PersonalTask?, patch: [String: JSON], mutationId: String = UUID().uuidString) {
        id = task?.id
        hash = task?.hash
        self.patch = patch
        self.mutationId = "app-" + mutationId
    }

    public static func status(_ task: PersonalTask, _ status: PersonalTask.Status) -> TaskChange {
        TaskChange(task: task, patch: ["status": .string(status.rawValue)])
    }

    public static func priority(_ task: PersonalTask, _ priority: PersonalTask.Priority) -> TaskChange {
        TaskChange(task: task, patch: ["priority": .string(priority.rawValue)])
    }

    /// Snoozing changes only the snooze; deadlines and starts stay where they are.
    public static func snooze(_ task: PersonalTask, until date: Date?) -> TaskChange {
        TaskChange(task: task, patch: ["snoozed_until": date.map { .string(HubTime.stamp($0)) } ?? .null])
    }

    /// A new task, or a task's title and dates. Dates are always explicit, so
    /// words in the title are never read as dates.
    public static func details(
        _ task: PersonalTask?, title: String, scheduled: HubTime?, deadline: HubTime?,
        priority: PersonalTask.Priority? = nil, status: PersonalTask.Status? = nil
    ) -> TaskChange {
        var patch: [String: JSON] = [
            "title": .string(title.trimmingCharacters(in: .whitespacesAndNewlines)),
            "scheduled": scheduled?.json ?? .null,
            "deadline": deadline?.json ?? .null,
        ]
        if let priority, priority != task?.priority { patch["priority"] = .string(priority.rawValue) }
        if let status, status != task?.status { patch["status"] = .string(status.rawValue) }
        return TaskChange(task: task, patch: patch)
    }

    public var args: JSON {
        var value: [String: JSON] = ["mutation_id": .string(mutationId), "patch": .object(patch)]
        if let id { value["id"] = .string(id) }
        if let hash { value["expected_hash"] = .string(hash) }
        return .object(value)
    }
}
