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
    public var tag: String { fileNeedWords(need: name).first ?? "" }

    /// What VoiceOver reads for the tag.
    public var spoken: String { fileNeedWords(need: name).last ?? "" }

    var name: String {
        switch self {
        case .trust: "trust"
        case .invalid: "invalid"
        case .approval: "approval"
        }
    }
}

extension ProjectFile {
    /// What this file needs from the owner; nil when nothing.
    public var need: FileNeed? {
        switch view?.need {
        case "trust": .trust
        case "invalid": .invalid
        case "approval": .approval
        default: nil
        }
    }

    /// Its state on one line, as the folded section shows it.
    public var stateLine: String { view?.stateLine ?? state.label }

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
    public static func describe(_ cron: String) -> String { cronWords(cron: cron) }
}

extension WireFileSchedule {
    /// When it runs in words, with the raw timing: "Daily at 10:30, Europe/Athens (30 10 * * *)".
    /// A cron without a timezone runs in UTC.
    public var when: String { words.when }

    /// Whom it prompts: a declared agent, or a provider's new or reused agent.
    public var target: String { words.target }
}
