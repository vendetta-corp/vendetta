import Foundation

/// The overview the server prepares: agents by what they need, recent ends,
/// the next scheduled runs, and today's tasks. The app formats only times.
public struct Overview: Equatable, Sendable {
    public var wire: WireOverview

    public init(wire: WireOverview) {
        self.wire = wire
    }

    public static func parse(_ value: JSON) -> Overview? {
        (try? value.decode(WireOverview.self)).map(Overview.init(wire:))
    }

    /// The overview's one-line verdict.
    public var headline: String {
        switch (wire.attention.count, wire.running.isEmpty) {
        case (1, _): return "One agent needs you"
        case (let count, _) where count > 1: return "\(count) agents need you"
        case (_, false): return "Agents at work"
        default: return "All quiet"
        }
    }

    /// The tasks' zone, else the device's.
    public var zone: TimeZone {
        TimeZone(identifier: wire.tasks.timezone) ?? .current
    }

    /// How long ago, briefly; nothing when the time is unknown.
    public static func ago(_ ms: Int64, now: Date = Date()) -> String {
        guard ms > 0 else { return "" }
        let seconds = max(0, Int64(now.timeIntervalSince1970 * 1000) - ms) / 1000
        switch seconds {
        case ..<60: return "now"
        case ..<3600: return "\(seconds / 60)m"
        case ..<86_400: return "\(seconds / 3600)h"
        default: return "\(seconds / 86_400)d"
        }
    }

    /// A coming time: the hour today, else its day too, and how soon.
    public static func when(_ ms: Int64, now: Date = Date(), zone: TimeZone = .current) -> String {
        let at = Date(timeIntervalSince1970: TimeInterval(ms) / 1000)
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: now), to: calendar.startOfDay(for: at)).day ?? 0
        let format = DateFormatter()
        format.locale = Locale(identifier: "en_GB")
        format.timeZone = zone
        format.dateFormat = "HH:mm"
        let time = format.string(from: at)
        // A weekday names a day only within the coming week.
        let sameYear = calendar.component(.year, from: at) == calendar.component(.year, from: now)
        format.dateFormat = (2...6).contains(days) ? "EEE" : sameYear ? "EEE d MMM" : "d MMM yyyy"
        let day = days == 0 ? "" : days == 1 ? "tomorrow " : format.string(from: at) + " "
        let minutes = max(0, Int((at.timeIntervalSince(now)) / 60))
        let soon =
            minutes == 0 ? " · now" : minutes < 60 ? " · in \(minutes)m" : minutes < 1440 ? " · in \(minutes / 60)h" : ""
        return "\(day)\(time)\(soon)"
    }

    /// When a task of today is due: overdue, since its passed start, a time,
    /// or the whole day.
    public static func due(_ task: WireOverviewTask, zone: TimeZone = .current, now: Date = Date()) -> String {
        if task.overdue { return "overdue" }
        if !task.deadline, let ms = task.due_ms {
            var calendar = Calendar(identifier: .gregorian)
            calendar.timeZone = zone
            let start = Date(timeIntervalSince1970: TimeInterval(ms) / 1000)
            if calendar.startOfDay(for: start) < calendar.startOfDay(for: now) {
                let format = DateFormatter()
                format.locale = Locale(identifier: "en_GB")
                format.timeZone = zone
                format.dateFormat = "d MMM"
                return "since \(format.string(from: start))"
            }
        }
        guard !task.all_day, let ms = task.due_ms else { return "today" }
        let format = DateFormatter()
        format.locale = Locale(identifier: "en_GB")
        format.timeZone = zone
        format.dateFormat = "HH:mm"
        return format.string(from: Date(timeIntervalSince1970: TimeInterval(ms) / 1000))
    }

    public static func label(_ problem: WireScheduleProblem) -> String {
        switch problem {
        case .failed: return "Last run failed"
        case .uncertain: return "Last run uncertain"
        case .recovery: return "Needs recovery"
        }
    }
}
