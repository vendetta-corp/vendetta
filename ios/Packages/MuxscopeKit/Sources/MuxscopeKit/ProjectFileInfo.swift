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
        let state: String =
            if error != nil { "Invalid" } else {
                switch self.state {
                case .untrusted: "Waiting for trust"
                case .invalid: "Invalid"
                case .missing: "Missing"
                case .trusted: "Trusted"
                }
            }
        return pending.isEmpty ? state : "\(state) · \(pending.count) awaiting approval"
    }

    /// Whom a schedule prompts, a declared agent by its name.
    public func target(_ schedule: WireFileSchedule) -> String {
        guard let id = schedule.agent else { return schedule.target }
        return "Prompts agent \(agents.first { $0.id == id }?.title ?? id)"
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

/// A cron in words for the patterns schedules commonly use; nil for the rest.
public enum CronWords {
    static let days = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"]

    public static func describe(_ cron: String) -> String? {
        let fields = cron.split(separator: " ", omittingEmptySubsequences: true).map(String.init)
        guard fields.count == 5 else { return nil }
        let (minute, hour, day, month, weekday) = (fields[0], fields[1], fields[2], fields[3], fields[4])
        guard month == "*" else { return nil }
        if hour == "*" && day == "*" && weekday == "*" {
            if minute == "*" { return "Every minute" }
            if minute.hasPrefix("*/"), let n = Int(minute.dropFirst(2)), n > 0 { return "Every \(n) minutes" }
            if let m = Int(minute), (0..<60).contains(m) { return m == 0 ? "Hourly" : "Hourly at :\(pad(m))" }
            return nil
        }
        guard let m = Int(minute), (0..<60).contains(m), let h = Int(hour), (0..<24).contains(h) else { return nil }
        let time = "\(pad(h)):\(pad(m))"
        switch (day, weekday) {
        case ("*", "*"): return "Daily at \(time)"
        case ("*", "1-5"): return "Weekdays at \(time)"
        case ("*", "0,6"), ("*", "6,0"): return "Weekends at \(time)"
        case ("*", _):
            let list = weekday.split(separator: ",").map { Int($0) }
            guard !list.isEmpty, list.allSatisfy({ $0.map { (0...7).contains($0) } ?? false }) else { return nil }
            let names = list.map { days[$0! % 7] }
            return "Every \(names.joined(separator: ", ")) at \(time)"
        case (_, "*"):
            guard let d = Int(day), (1...31).contains(d) else { return nil }
            return "Monthly on day \(d) at \(time)"
        default: return nil
        }
    }

    static func pad(_ n: Int) -> String { n < 10 ? "0\(n)" : "\(n)" }
}

extension WireFileSchedule {
    /// When it runs in words, with the raw timing: "Daily at 10:30, Europe/Athens (30 10 * * *)".
    /// A cron without a timezone runs in UTC.
    public var when: String {
        if let cron {
            let zone = timezone ?? "UTC"
            return CronWords.describe(cron).map { "\($0), \(zone) (\(cron))" } ?? "Cron \(cron), \(zone)"
        }
        if let at { return "Once at \(at)" }
        return "Run by hand or webhook only"
    }

    /// Whom it prompts: a declared agent, or a provider's new or reused agent.
    public var target: String {
        if let agent { return "Prompts agent \(agent)" }
        return reuse == true ? "\(provider), the same agent each run" : "\(provider), a new agent each run"
    }
}
