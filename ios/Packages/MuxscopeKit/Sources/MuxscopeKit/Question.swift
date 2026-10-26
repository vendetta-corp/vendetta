import Foundation

/// A native view of a question menu rendered by the router.
public struct QuestionCard: Equatable, Sendable {
    public struct Option: Equatable, Sendable, Identifiable {
        public var number: Int
        public var label: String
        public var detail: String?
        public var recommended: Bool
        public var selected: Bool
        public var button: Choice
        public var id: Int { number }
    }

    public var step: Int?
    public var steps: Int?
    public var review: Bool
    public var prompt: String
    public var multi: Bool
    public var freeform: Bool
    public var options: [Option]
    /// Custom, note, done, back, submit, and cancel, in the router's order.
    public var actions: [Choice]
    public var extras: [String]

    static let single = "Choose one option."
    static let multiple = "Choose any options, then Done (none is allowed)."
    static let custom = "Use Other / custom to reply with your answer."

    /// Parse a question message; nil when it is not a recognizable menu.
    public init?(message: Message) {
        guard !message.buttons.isEmpty else { return nil }
        let buttons = message.buttons.flatMap { $0 }
        guard buttons.contains(where: { $0.data.hasPrefix("q:") }) else { return nil }
        var lines = message.text.components(separatedBy: "\n")
        while lines.last?.isEmpty == true { lines.removeLast() }
        guard let first = lines.first else { return nil }
        step = nil
        steps = nil
        review = first == "Review answers"
        if let match = Self.progress(first) {
            (step, steps) = (match.0, match.1)
        } else if !review {
            return nil
        }
        lines.removeFirst()
        let picks = Dictionary(
            buttons.filter { $0.data.contains(":pick-") }.compactMap { button in
                Int(button.text).map { ($0, button) }
            }, uniquingKeysWith: { first, _ in first })
        actions = buttons.filter { !$0.data.contains(":pick-") }
        multi = lines.contains(Self.multiple)
        freeform = lines.contains(Self.custom)
        options = []
        extras = []
        var prompt: [String] = []
        var index = 0
        var reachedOptions = false
        while index < lines.count {
            let line = lines[index]
            if !review, let (number, rest) = Self.numbered(line), let button = picks[number] {
                reachedOptions = true
                var label = rest
                var selected = false
                var recommended = false
                if label.hasSuffix(" (selected)") {
                    selected = true
                    label.removeLast(" (selected)".count)
                }
                if label.hasSuffix(" (recommended)") {
                    recommended = true
                    label.removeLast(" (recommended)".count)
                }
                var detail: [String] = []
                index += 1
                while index < lines.count, !lines[index].isEmpty, Self.numbered(lines[index]) == nil {
                    detail.append(lines[index])
                    index += 1
                }
                options.append(
                    Option(
                        number: number, label: label,
                        detail: detail.isEmpty ? nil : detail.joined(separator: "\n"),
                        recommended: recommended, selected: selected, button: button))
                continue
            }
            if line == Self.single || line == Self.multiple || line == Self.custom {
                reachedOptions = true
            } else if line.hasPrefix("Custom answer: ") || line.hasPrefix("Note") {
                extras.append(line)
            } else if !reachedOptions || review {
                prompt.append(line)
            }
            index += 1
        }
        self.prompt = prompt.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        guard review || !options.isEmpty || freeform else { return nil }
    }

    static func progress(_ line: String) -> (Int, Int)? {
        let parts = line.split(separator: " ")
        guard parts.count == 4, parts[0] == "Question", parts[2] == "of",
            let step = Int(parts[1]), let steps = Int(parts[3])
        else { return nil }
        return (step, steps)
    }

    static func numbered(_ line: String) -> (Int, String)? {
        guard let dot = line.firstIndex(of: "."), let number = Int(line[..<dot]), number > 0 else {
            return nil
        }
        let rest = line[line.index(after: dot)...]
        guard rest.hasPrefix(" ") else { return nil }
        return (number, String(rest.dropFirst()))
    }

    /// Whether choosing an option submits immediately (single question, single choice).
    public var submitsOnPick: Bool { !multi && steps == 1 }
}

/// Generic Yes/No and wizard buttons outside question menus.
public enum ChoiceRole: Sendable {
    case destructive, cancel, normal

    public init(_ button: Choice) {
        let text = button.text.lowercased()
        if button.data.hasPrefix("x:") && button.data.hasSuffix(":yes") {
            self = .destructive
        } else if text == "cancel" || text == "no" || button.data.hasSuffix(":no") {
            self = .cancel
        } else {
            self = .normal
        }
    }
}
