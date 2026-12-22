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
        instantParse(text: text).map { Date(timeIntervalSince1970: TimeInterval($0) / 1000) }
    }

    /// Whole-second UTC, as the hub and scheduler expect.
    public static func stamp(_ date: Date) -> String {
        instantStamp(ms: Int64((date.timeIntervalSince1970 * 1000).rounded(.down)))
    }
}

extension Calendar {
    /// The hub's calendar: its weeks start on Monday, whatever the phone's region.
    public static func gregorian(_ zone: TimeZone) -> Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        calendar.firstWeekday = 2
        return calendar
    }
}

/// One of the Master's personal tasks from the hub.
public struct PersonalTask: Equatable, Sendable, Identifiable {
    public enum Status: String, CaseIterable, Sendable {
        case open, inProgress = "in_progress", blocked, done, canceled

        public var label: String { taskStatusLabel(status: rawValue) }
    }

    public enum Priority: String, CaseIterable, Sendable, Comparable {
        case low, normal, high, urgent

        public var label: String { taskPriorityLabel(priority: rawValue) }
        var rank: Int { Priority.allCases.firstIndex(of: self) ?? 1 }
        public static func < (a: Priority, b: Priority) -> Bool { a.rank < b.rank }
    }

    public var id: String
    /// The version this view is based on; an edit naming an older one conflicts.
    public var hash: String
    public var title: String
    /// Multiline notes under the title, such as a list.
    public var details: String
    public var status: Status
    public var priority: Priority
    public var scheduled: HubTime?
    public var deadline: HubTime?
    public var snoozedUntil: Date?
    public var nextReminder: Date?
    /// The Vendetta projects this task belongs to; none makes it personal.
    public var projectIds: [String]

    public init(
        id: String, hash: String, title: String, details: String = "", status: Status = .open, priority: Priority = .normal,
        scheduled: HubTime? = nil, deadline: HubTime? = nil, snoozedUntil: Date? = nil, nextReminder: Date? = nil,
        projectIds: [String] = []
    ) {
        self.id = id
        self.hash = hash
        self.title = title
        self.details = details
        self.status = status
        self.priority = priority
        self.scheduled = scheduled
        self.deadline = deadline
        self.snoozedUntil = snoozedUntil
        self.nextReminder = nextReminder
        self.projectIds = projectIds
    }

    init?(json: JSON, zone: String) {
        guard let id = json["id"].string, let hash = json["hash"].string, let title = json["title"].string else {
            return nil
        }
        self.init(
            id: id, hash: hash, title: title, details: json["details"].string ?? "",
            status: json["status"].string.flatMap(Status.init) ?? .open,
            priority: json["priority"].string.flatMap(Priority.init) ?? .normal,
            scheduled: HubTime(json: json["scheduled"], zone: zone),
            deadline: HubTime(json: json["deadline"], zone: zone),
            snoozedUntil: json["snoozed_until"].string.flatMap(HubTime.parse),
            nextReminder: json["next_reminder"].string.flatMap(HubTime.parse),
            projectIds: (json["project_ids"].array ?? []).compactMap(\.string))
    }

    /// The project it's filed under, for grouping: its first.
    public var project: String? { projectIds.first }

    public func overdue(at now: Date) -> Bool {
        deadline?.end.map { $0 <= now } ?? false
    }

    public func snoozed(at now: Date) -> Bool {
        snoozedUntil.map { $0 > now } ?? false
    }

    /// When the task next matters: its deadline, or else its start.
    var due: Date? { deadline?.end ?? scheduled?.start }
}

/// A section of the task list: its label, the project it is, and its tasks in order.
public struct TaskSection: Equatable, Sendable, Identifiable {
    public var title: String
    public var project: String?
    public var personal: Bool
    public var tasks: [PersonalTask]

    public var id: String { project.map { "project:\($0)" } ?? title }
    /// What is past its deadline, rather than a project of that name.
    public var overdue: Bool { project == nil && !personal && title == "Overdue" }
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

    /// The list's sections, read by the kit in one call: every task
    /// (`byProject`) as Overdue, Today, Personal, projects by name, Snoozed;
    /// one project's as Overdue, Today, Upcoming, Anytime, Snoozed. Dates go
    /// as instants, read here in the hub's zones.
    public func sections(byProject: Bool, at now: Date) -> [TaskSection] {
        let ms = { (d: Date?) -> JSON in d.map { .number(($0.timeIntervalSince1970 * 1000).rounded(.down)) } ?? .null }
        let facts = JSON.array(tasks.map { t in
            [
                "deadline_end_ms": ms(t.deadline?.end), "start_ms": ms(t.scheduled?.start), "snoozed_until_ms": ms(t.snoozedUntil),
                "priority": .string(t.priority.rawValue), "title": .string(t.title), "project": t.project.map(JSON.string) ?? .null,
            ]
        })
        let read = (try? JSON.parse(taskSections(tasks: facts.serialized(), nowMs: now.timeIntervalSince1970 * 1000,
            tomorrowMs: tomorrow(after: now).timeIntervalSince1970 * 1000, byProject: byProject)))?.array ?? []
        return read.map { s in
            TaskSection(
                title: s["title"].string ?? "", project: s["project"].string, personal: s["personal"] == true,
                tasks: (s["tasks"].array ?? []).compactMap { $0.int.flatMap { $0 < tasks.count ? tasks[$0] : nil } })
        }
    }

    /// When the day `now` falls on ends in the hub's zone.
    private func tomorrow(after now: Date) -> Date {
        let calendar = Calendar.gregorian(TimeZone(identifier: timezone) ?? .current)
        return calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: now)) ?? now
    }

    /// The next moment the sections change on their own: the day's end, or
    /// the first deadline to pass or snooze to end after `now`.
    public func nextBoundary(after now: Date) -> Date? {
        guard !tasks.isEmpty else { return nil }
        let times = tasks.flatMap { [$0.deadline?.end, $0.snoozedUntil].compactMap { $0 } }.filter { $0 > now }
        return (times + [tomorrow(after: now)]).min()
    }

    /// Open tasks filed under a project.
    public func count(in project: String) -> Int {
        tasks.filter { $0.projectIds.contains(project) && $0.status != .done && $0.status != .canceled }.count
    }

    /// Overdue first, then by deadline or start, then priority; undated last.
    public func ordered(at now: Date) -> [PersonalTask] {
        let keys = tasks.map {
            KitTaskKey(
                overdue: $0.overdue(at: now), dueMs: $0.due.map { Int64(($0.timeIntervalSince1970 * 1000).rounded(.down)) },
                priority: $0.priority.rawValue, title: $0.title)
        }
        return taskOrder(tasks: keys).map { tasks[Int($0)] }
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

    /// A new task, or a task's title, notes, and dates. Dates are always
    /// explicit, so words in the title are never read as dates.
    public static func details(
        _ task: PersonalTask?, title: String, notes: String? = nil, scheduled: HubTime?, deadline: HubTime?,
        priority: PersonalTask.Priority? = nil, status: PersonalTask.Status? = nil, projects: [String]? = nil
    ) -> TaskChange {
        var patch: [String: JSON] = [
            "title": .string(title.trimmingCharacters(in: .whitespacesAndNewlines)),
            "scheduled": scheduled?.json ?? .null,
            "deadline": deadline?.json ?? .null,
        ]
        if let notes = notes?.trimmingCharacters(in: .whitespacesAndNewlines), notes != (task?.details ?? "") {
            patch["details"] = .string(notes)
        }
        if let priority, priority != task?.priority { patch["priority"] = .string(priority.rawValue) }
        if let status, status != task?.status { patch["status"] = .string(status.rawValue) }
        if let projects, projects != (task?.projectIds ?? []) {
            patch["project_ids"] = .array(projects.map(JSON.string))
        }
        return TaskChange(task: task, patch: patch)
    }

    public var args: JSON {
        var value: [String: JSON] = ["mutation_id": .string(mutationId), "patch": .object(patch)]
        if let id { value["id"] = .string(id) }
        if let hash { value["expected_hash"] = .string(hash) }
        return .object(value)
    }
}

/// A task on a calendar day: when it starts or when it is due, at an hour or
/// for the whole day.
public struct AgendaEntry: Equatable, Sendable, Identifiable {
    public enum Kind: String, Sendable { case start, deadline }

    public var task: PersonalTask
    public var kind: Kind
    /// Nil for a whole-day date.
    public var time: Date?
    /// A start that has passed without the task being done shows on today,
    /// carrying the date it was planned for. The task itself is unchanged.
    public var carriedFrom: HubTime?

    public var id: String { "\(task.id)-\(kind.rawValue)" }

    public init(task: PersonalTask, kind: Kind, time: Date?, carriedFrom: HubTime? = nil) {
        self.task = task
        self.kind = kind
        self.time = time
        self.carriedFrom = carriedFrom
    }
}

extension TaskList {
    public var calendar: Calendar { Calendar.gregorian(TimeZone(identifier: timezone) ?? .current) }

    /// The tasks on the day containing `day`, in the hub's time zone: whole-day
    /// dates first, then timed ones in order.
    public func agenda(on day: Date, now: Date = Date()) -> [AgendaEntry] {
        let calendar = self.calendar
        var entries: [AgendaEntry] = []
        let today = calendar.isDate(day, inSameDayAs: now)
        let todayStart = calendar.startOfDay(for: now)
        for task in tasks {
            // Active tasks whose start day has passed move up to today.
            if today, let scheduled = task.scheduled, let start = scheduled.start,
                calendar.startOfDay(for: start) < todayStart
            {
                entries.append(AgendaEntry(task: task, kind: .start, time: nil, carriedFrom: scheduled))
            }
            for (kind, time) in [(AgendaEntry.Kind.start, task.scheduled), (.deadline, task.deadline)] {
                guard let time, let start = time.start else { continue }
                // A passed start has moved to today and leaves its old day.
                if kind == .start, calendar.startOfDay(for: start) < todayStart { continue }
                // A whole day is a date in its own zone; compare dates, not instants.
                if case .day(let date, _) = time {
                    if date == Self.dateString(day, calendar) {
                        entries.append(AgendaEntry(task: task, kind: kind, time: nil))
                    }
                } else if calendar.isDate(start, inSameDayAs: day) {
                    entries.append(AgendaEntry(task: task, kind: kind, time: start))
                }
            }
        }
        return entries.sorted { a, b in
            switch (a.time, b.time) {
            case (nil, .some): return true
            case (.some, nil): return false
            case (let x?, let y?) where x != y: return x < y
            default: return a.task.title < b.task.title
            }
        }
    }

    /// How many entries fall on each of `count` days from the day of `start`.
    public func load(from start: Date, days count: Int, now: Date = Date()) -> [Int] {
        let calendar = self.calendar
        let first = calendar.startOfDay(for: start)
        return (0..<count).map { offset in
            calendar.date(byAdding: .day, value: offset, to: first).map { agenda(on: $0, now: now).count } ?? 0
        }
    }

    static func dateString(_ date: Date, _ calendar: Calendar) -> String {
        let parts = calendar.dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", parts.year ?? 0, parts.month ?? 0, parts.day ?? 0)
    }
}
