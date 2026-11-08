import Foundation

/// What a project's muxscope.toml needs from the owner, most pressing first,
/// as a project row tags it.
public enum FileNeed: Equatable, Sendable {
    /// It checks and waits for the owner to trust its folder.
    case trust
    /// It doesn't check.
    case invalid
    /// Trusted, with agents or schedules added since that wait for approval.
    case approval

    /// The row's tag, as the web client words it.
    public var tag: String {
        switch self {
        case .trust: "trust?"
        case .invalid: "toml invalid"
        case .approval: "approve?"
        }
    }

    /// What VoiceOver reads for the tag.
    public var spoken: String {
        switch self {
        case .trust: "Its muxscope.toml waits for you to trust the folder; nothing in it runs until then"
        case .invalid: "Its muxscope.toml does not check; nothing changed from it"
        case .approval: "Its muxscope.toml added agents or schedules that wait for your approval"
        }
    }
}

extension ProjectFile {
    /// What this file needs from the owner; nil when nothing.
    public var need: FileNeed? {
        if state == .untrusted && error == nil { return .trust }
        if error != nil { return .invalid }
        if state == .trusted && !pending.isEmpty { return .approval }
        return nil
    }

    /// Its state on one line, as the folded section shows it.
    public var stateLine: String {
        // An untrusted file that doesn't check reads as both.
        let state: String =
            switch self.state {
            case .untrusted: error == nil ? "Waiting for trust" : "Untrusted, invalid"
            case .invalid: "Invalid"
            case .missing: "Missing"
            case .trusted: "Trusted"
            }
        return pending.isEmpty ? state : "\(state) · \(pending.count) awaiting approval"
    }

    /// What trust means, and where the file is changed.
    public static let trustNote =
        "Trusting a folder lets its muxscope.toml start agents and run schedules on this machine. The file is edited in its repository, not here."
}

extension ProjectFiles {
    /// The most pressing need among a project's files: trust first, then a broken file, then approvals.
    public func need(project: String) -> FileNeed? {
        let needs = files(in: project).compactMap(\.need)
        return [FileNeed.trust, .invalid, .approval].first(where: needs.contains)
    }
}

/// Which file sections this device shows folded, by folder. A folder the
/// owner never toggled is open while its file needs them, folded otherwise.
public struct FileFolds: Equatable, Sendable {
    public static let storageKey = "projectFileFolds"
    /// The owner's choice per folder: true folded.
    public private(set) var choices: [String: Bool]

    /// One folder per line, `+` before an open one and `-` before a folded one.
    public init(_ raw: String = "") {
        var choices: [String: Bool] = [:]
        for line in raw.split(separator: "\n") {
            guard let mark = line.first, mark == "+" || mark == "-" else { continue }
            choices[String(line.dropFirst())] = mark == "-"
        }
        self.choices = choices
    }

    public var raw: String {
        choices.keys.sorted().map { (choices[$0]! ? "-" : "+") + $0 }.joined(separator: "\n")
    }

    public func folded(_ file: ProjectFile) -> Bool {
        choices[file.folder] ?? (file.need == nil)
    }

    public mutating func toggle(_ file: ProjectFile) {
        choices[file.folder] = !folded(file)
    }
}

/// A five-field cron in words for the common patterns ("Daily at 10:30",
/// "Every 15 minutes"), others as "On cron", in the web client's words.
public enum CronWords {
    static let weekdayNames = ["Sundays", "Mondays", "Tuesdays", "Wednesdays", "Thursdays", "Fridays", "Saturdays"]
    static let monthNames = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
        "December",
    ]

    public static func describe(_ cron: String) -> String {
        let fields = cron.split(whereSeparator: \.isWhitespace).map(String.init)
        guard fields.count == 5 else { return "On cron" }
        let (minute, hour, day, month, weekday) = (fields[0], fields[1], fields[2], fields[3], fields[4])
        if hour == "*" && day == "*" && month == "*" && weekday == "*" {
            if minute == "*" { return "Every minute" }
            if let every = step(minute) { return every == "1" ? "Every minute" : "Every \(every) minutes" }
            if let m = number(minute) { return m == 0 ? "Hourly" : "Hourly at :\(pad(minute))" }
            return "On cron"
        }
        guard number(minute) != nil else { return "On cron" }
        if let hours = step(hour), day == "*" && month == "*" && weekday == "*" {
            return "Every \(hours) hours at :\(pad(minute))"
        }
        guard number(hour) != nil else { return "On cron" }
        let time = "\(pad(hour)):\(pad(minute))"
        if day == "*" && month == "*" {
            let days = weekday == "*" ? "Daily" : weekdays(weekday)
            return days.map { "\($0) at \(time)" } ?? "On cron"
        }
        if let d = number(day), weekday == "*" {
            if month == "*" { return "Monthly on the \(ordinal(d)) at \(time)" }
            if let m = number(month), (1...12).contains(m) { return "Yearly on \(monthNames[m - 1]) \(d) at \(time)" }
        }
        return "On cron"
    }

    /// A day-of-week field in words: "Mondays", "Weekdays", "Mondays and Thursdays".
    static func weekdays(_ field: String) -> String? {
        var days = Set<Int>()
        for part in field.split(separator: ",", omittingEmptySubsequences: false) {
            let bounds = part.split(separator: "-", omittingEmptySubsequences: false)
            guard (1...2).contains(bounds.count), bounds.allSatisfy({ $0.count == 1 }),
                let from = number(String(bounds[0])), let to = number(String(bounds.last!))
            else { return nil }
            guard from <= 7, to <= 7, to >= from else { return nil }
            for d in from...to { days.insert(d % 7) }
        }
        let sorted = days.sorted { ($0 + 6) % 7 < ($1 + 6) % 7 }
        if sorted.count == 7 { return "Daily" }
        if sorted.count == 5 && [1, 2, 3, 4, 5].allSatisfy(days.contains) { return "Weekdays" }
        if sorted.count == 2 && days.contains(0) && days.contains(6) { return "Weekends" }
        let names = sorted.map { weekdayNames[$0] }
        return names.count == 1 ? names[0] : names.dropLast().joined(separator: ", ") + " and " + names.last!
    }

    static func step(_ field: String) -> String? {
        guard field.hasPrefix("*/") else { return nil }
        let n = String(field.dropFirst(2))
        return number(n) != nil ? n : nil
    }

    static func number(_ field: String) -> Int? {
        !field.isEmpty && field.allSatisfy(\.isASCII) && field.allSatisfy(\.isNumber) ? Int(field) : nil
    }

    static func pad(_ field: String) -> String { field.count < 2 ? String(repeating: "0", count: 2 - field.count) + field : field }

    static func ordinal(_ n: Int) -> String {
        let suffix = (11...13).contains(n % 100) ? "th" : (n % 10 < 4 ? ["th", "st", "nd", "rd"][n % 10] : "th")
        return "\(n)\(suffix)"
    }
}

extension WireFileSchedule {
    static let providerNames = ["claude": "Claude Code", "codex": "Codex", "omp": "omp", "opencode": "OpenCode"]

    /// When it runs in words, with the raw timing: "Daily at 10:30, Europe/Athens (30 10 * * *)".
    /// A cron without a timezone runs in UTC.
    public var when: String {
        if let cron { return "\(CronWords.describe(cron)), \(timezone ?? "UTC (no timezone given)") (\(cron))" }
        if let at { return "Once at \(at)" + (timezone.map { ", \($0)" } ?? "") }
        return "On demand: run now and webhooks only"
    }

    /// Whom it prompts: a declared agent, or a provider's new or reused agent.
    public var target: String {
        if let agent { return "Prompts declared agent \(agent), while it runs" }
        let name = Self.providerNames[provider] ?? provider
        return reuse == true ? "\(name), the same conversation each run" : "A new \(name) agent each run"
    }
}
