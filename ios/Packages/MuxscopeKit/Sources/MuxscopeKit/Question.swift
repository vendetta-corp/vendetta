import Foundation

/// A native view of a question menu, as the server describes it.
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
    /// Whether choosing an option submits immediately (single question, single choice).
    public var submitsOnPick: Bool

    /// A question message's card while it takes answers; nil when it has
    /// none, or it is resolved and its buttons are gone.
    public init?(message: Message) {
        guard let card = message.question, !message.isResolvedQuestion else { return nil }
        step = card.step.map(Int.init)
        steps = card.steps.map(Int.init)
        review = card.review
        prompt = card.prompt
        multi = card.multi
        freeform = card.freeform
        options = card.options.map { option in
            Option(
                number: Int(option.number), label: option.label, detail: option.detail,
                recommended: option.recommended, selected: option.selected,
                button: Choice(text: String(option.number), data: option.data))
        }
        actions = card.actions.map { Choice(text: $0.text, data: $0.data, role: $0.role) }
        extras = card.extras
        submitsOnPick = card.submits_on_pick
    }
}

/// How a button looks: confirming something irreversible, backing out, or neither.
public enum ChoiceRole: Sendable {
    case destructive, cancel, normal

    public init(_ button: Choice) {
        switch button.role {
        case .destructive: self = .destructive
        case .cancel: self = .cancel
        case nil: self = .normal
        }
    }
}

extension Message {
    /// A question menu that takes no more answers: answered, cancelled, or
    /// resolved in the agent's terminal. Its buttons are gone; a menu without
    /// buttons takes no answers, whatever it says.
    public var isResolvedQuestion: Bool {
        guard format == .question, let question else { return false }
        return question.resolved == true || buttons.isEmpty
    }

    /// Takes the menu's buttons away and marks its card resolved, as the
    /// server's `buttons_cleared` does.
    mutating func resolveQuestion() {
        buttons = []
        guard let card = question, card.resolved != true else { return }
        question = WireQuestion(
            step: card.step, steps: card.steps, review: card.review, prompt: card.prompt, multi: card.multi,
            freeform: card.freeform, options: card.options, actions: card.actions, extras: card.extras,
            submits_on_pick: card.submits_on_pick, resolved: true)
    }
}

/// Resolved question menus that sat together, the pages of one question, as
/// one card, with how the question ended: its answer's receipt when that
/// follows them, or else the menus on their own.
public struct QuestionThread: Equatable, Sendable, Identifiable {
    public enum Ending: Equatable, Sendable {
        /// The agent took the owner's answer.
        case answered
        /// The owner cancelled it.
        case cancelled
        /// It closed without an answer from the chat, as in the agent's terminal.
        case resolved
    }

    /// The menus, oldest first; the chat shows the thread in place of the first.
    public var menus: [Message]
    /// The router's reply prompts between them and the owner's replies to them,
    /// whose answers the menus that follow carry.
    public var replies: [Message]
    public var ending: Ending
    /// The answer's receipt right after the menus, shown in their place.
    public var receipt: Message?

    public init(menus: [Message], replies: [Message] = [], ending: Ending, receipt: Message? = nil) {
        self.menus = menus
        self.replies = replies
        self.ending = ending
        self.receipt = receipt
    }

    /// The message the chat shows it as: its receipt, or else its first menu.
    public var id: String { receipt?.id ?? menus[0].id }

    /// Each question as last shown, in order: the newest page of each step.
    /// A thread of review pages alone shows them.
    public var questions: [WireQuestion] {
        let cards = menus.compactMap(\.question)
        var newest: [UInt32: WireQuestion] = [:]
        for card in cards where !card.review {
            if let step = card.step { newest[step] = card }
        }
        let pages = newest.keys.sorted().compactMap { newest[$0] }
        if !pages.isEmpty { return pages }
        let unnumbered = cards.filter { !$0.review }
        return unnumbered.isEmpty ? Array(cards.suffix(1)) : unnumbered
    }

    /// What each question asked, as one line: its header, or else its first line.
    public var titles: [String] {
        questions.map { Self.title($0) }.filter { !$0.isEmpty }
    }

    /// A question's header, or else its first line. A card's prompt is its
    /// header and question, one line apart.
    public static func title(_ card: WireQuestion) -> String {
        let line = card.prompt.split(whereSeparator: \.isNewline).first.map(String.init) ?? ""
        return line.trimmingCharacters(in: .whitespaces)
    }

    /// Whether a message is part of a question's exchange that a thread folds
    /// away: a resolved menu, or the router's prompt for typed text.
    static func isReplyPrompt(_ message: Message) -> Bool {
        message.from == .agent && message.replyPrompt && message.question == nil && message.buttons.isEmpty
    }

    /// Folds each run of resolved question menus into one thread: with the
    /// router's prompts for typed answers between them and the owner's replies
    /// to those, which the later menus carry, and the answer's receipt right
    /// after them. A thread ends at anything else; a live menu stays a menu.
    /// Its ending is the first answer receipt after it, before the next
    /// question. Returns the messages to show, each thread as its receipt or
    /// else its first menu, and the threads by the message shown.
    public static func fold(_ messages: [Message]) -> (shown: [Message], threads: [String: QuestionThread]) {
        guard messages.contains(where: \.isResolvedQuestion) else { return (messages, [:]) }
        var shown: [Message] = []
        var threads: [String: QuestionThread] = [:]
        var index = 0
        while index < messages.count {
            let first = messages[index]
            guard first.isResolvedQuestion else {
                shown.append(first)
                index += 1
                continue
            }
            var menus = [first]
            var replies: [Message] = []
            // Prompts and replies join only once a menu follows them.
            var pending: [Message] = []
            var next = index + 1
            while next < messages.count {
                let message = messages[next]
                if message.isResolvedQuestion {
                    replies += pending
                    pending = []
                    menus.append(message)
                } else if isReplyPrompt(message) {
                    pending.append(message)
                } else if message.from == .owner, let target = message.replyTo,
                    pending.contains(where: { $0.id == target })
                {
                    pending.append(message)
                } else {
                    break
                }
                next += 1
            }
            let end = next - pending.count
            var thread = QuestionThread(menus: menus, replies: replies, ending: ending(after: messages[end...]))
            if end < messages.count, messages[end].answered != nil { thread.receipt = messages[end] }
            threads[thread.id] = thread
            shown.append(thread.receipt ?? first)
            index = end + (thread.receipt == nil ? 0 : 1)
        }
        return (shown, threads)
    }

    /// How the question before these messages ended: the first answer receipt
    /// among them, before another question.
    static func ending(after messages: ArraySlice<Message>) -> Ending {
        for message in messages {
            if let answered = message.answered { return answered.cancelled ? .cancelled : .answered }
            if message.question != nil { break }
        }
        return .resolved
    }
}

/// One question of an answer the agent took: what it asked, and what the
/// owner picked, typed, and noted.
public struct AnsweredQuestion: Equatable, Sendable, Identifiable {
    public var id: Int
    public var header: String?
    public var question: String
    public var choices: [String]
    public var custom: String?
    public var note: String?

    /// Nothing picked or typed: a multi-select left empty, or a cancelled question.
    public var isEmpty: Bool { choices.isEmpty && custom == nil }

    /// Each question of a receipt's answer, without empty fields.
    public static func list(_ answered: WireAnswered) -> [AnsweredQuestion] {
        func text(_ value: String?) -> String? {
            guard let value = value?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return nil }
            return value
        }
        return answered.items.enumerated().map { index, item in
            AnsweredQuestion(
                id: index, header: text(item.header), question: item.question.trimmingCharacters(in: .whitespacesAndNewlines),
                choices: (item.choices ?? []).compactMap(text), custom: answered.cancelled ? nil : text(item.custom),
                note: answered.cancelled ? nil : text(item.note))
        }
    }

    /// What VoiceOver reads for it.
    public var spoken: String {
        var parts = [header, question].compactMap { $0 }.filter { !$0.isEmpty }
        if !choices.isEmpty { parts.append("Picked \(choices.joined(separator: ", "))") }
        if let custom { parts.append("Answered \(custom)") }
        if let note { parts.append("Note: \(note)") }
        if isEmpty { parts.append("Nothing picked") }
        // Each part a sentence, without doubling a question's own mark.
        return parts.map { $0.last.map(".?!:".contains) == true ? $0 : $0 + "." }.joined(separator: " ")
    }
}
