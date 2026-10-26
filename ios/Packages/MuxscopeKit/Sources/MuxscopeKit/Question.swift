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

    /// A question message's card; nil when it has none or its buttons are gone.
    public init?(message: Message) {
        guard let card = message.question, !message.buttons.isEmpty else { return nil }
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
