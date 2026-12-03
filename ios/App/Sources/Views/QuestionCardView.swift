import VendettaKit
import SwiftUI

/// A native card for the router's question menus. Every tap sends exactly the
/// router's own button; nothing is answered automatically.
struct QuestionCardView: View {
    @Environment(AppModel.self) private var model
    let card: QuestionCard
    let message: Message
    /// Makes the chat's composer reply to this card, as a row's Reply does.
    var reply: (Message) -> Void = { _ in }
    /// Whether its buttons show (`Message.showsButtons`); without them its
    /// options show but take no answer from here.
    var buttons = true
    @State private var pending: String?
    /// Multi-select ticks the router has acknowledged only with a toast; it
    /// keeps its buttons live instead of redrawing the card.
    @State private var toggled: Set<String> = []

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                StateGlyph(state: .question, size: 9)
                Text(card.review ? "Review answers" : "Question")
                    .font(Quiet.Fonts.kicker)
                    .foregroundStyle(Quiet.ask)
                Spacer()
                if let step = card.step, let steps = card.steps, steps > 1 {
                    Text("\(step) of \(steps)").font(Quiet.Fonts.time).monospacedDigit().foregroundStyle(Quiet.muted)
                }
            }
            if !card.prompt.isEmpty {
                Text(card.prompt)
                    .font(card.review ? .callout : Quiet.Fonts.heading)
                    .foregroundStyle(Quiet.ink)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if card.multi {
                Text("Choose any, then Done.").font(.caption).foregroundStyle(Quiet.muted)
            }
            VStack(spacing: 0) {
                ForEach(card.options) { option in
                    Hairline()
                    let ticked = option.selected != toggled.contains(option.button.data)
                    OptionRow(option: option, selected: ticked, multi: card.multi, busy: !buttons || pending != nil) {
                        if card.multi {
                            Haptics.select()
                            toggled.formSymmetricDifference([option.button.data])
                            model.press(option.button, on: message)
                        } else {
                            tap(option.button)
                        }
                    }
                }
                Hairline()
            }
            ForEach(card.extras, id: \.self) { extra in
                Text(extra).font(.footnote).foregroundStyle(Quiet.muted)
            }
            if buttons && !card.actions.isEmpty {
                FlowButtons(buttons: card.actions, busy: pending != nil) { tap($0) }
            }
            if !buttons, let note = Approvals.note(message.question?.answerable) {
                ApprovalNote(text: note)
            }
        }
        .padding(14)
        .overlay(
            RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous)
                .strokeBorder(Quiet.rule2, lineWidth: 1))
        .frame(maxWidth: 420, alignment: .leading)
        .onChange(of: message.text) { _, _ in
            pending = nil
            toggled = []
        }
        .onChange(of: message.buttons) { _, _ in
            pending = nil
            toggled = []
        }
        // A container: on iOS 27 an identifier on a group replaces its parts' own (option-N).
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("question-card")
        .onAppear { if message.edited == nil { Haptics.attention() } }
    }

    private func tap(_ button: Choice) {
        // Other / custom and the note: the router only toasts, and the
        // owner's reply to this card from the composer is that answer.
        if button.role == .reply {
            model.press(button, on: message)
            reply(message)
            return
        }
        // A second tap before the card redraws sends nothing: a dialog's card
        // is answered by its first pick.
        guard pending == nil else { return }
        pending = button.data
        model.press(button, on: message)
        // A press the router answers only with a toast must not lock the card.
        Task {
            try? await Task.sleep(nanoseconds: 8_000_000_000)
            if pending == button.data { pending = nil }
        }
    }
}

struct OptionRow: View {
    let option: QuestionCard.Option
    var selected: Bool
    var multi: Bool
    var busy: Bool
    var action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: multi
                    ? (selected ? "checkmark.square.fill" : "square")
                    : (selected ? "largecircle.fill.circle" : "circle"))
                    .font(.body)
                    .foregroundStyle(selected ? Quiet.ink : Quiet.muted)
                VStack(alignment: .leading, spacing: 2) {
                    AdaptiveStack(spacing: 6) {
                        Text(option.label).font(.body.weight(.medium)).foregroundStyle(Quiet.ink)
                            .multilineTextAlignment(.leading)
                        if option.recommended {
                            Text("Recommended").font(.footnote).foregroundStyle(Quiet.muted).fixedSize()
                        }
                    }
                    if let detail = option.detail {
                        Text(detail).font(.footnote).foregroundStyle(Quiet.muted).multilineTextAlignment(.leading)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, 11)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(busy)
        .opacity(busy ? 0.6 : 1)
        .accessibilityIdentifier("option-\(option.number)")
        .accessibilityLabel(option.label)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

struct FlowButtons: View {
    let buttons: [Choice]
    var busy: Bool
    var action: (Choice) -> Void

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 18) { items }
            VStack(alignment: .leading, spacing: 4) { items }
        }
    }

    var items: some View {
        ForEach(buttons, id: \.self) { button in
            let role = ChoiceRole(button)
            let primary = button.text == "Submit" || button.text == "Done"
            styled(
                Button(role: role == .cancel ? .cancel : nil) {
                    action(button)
                } label: {
                    Text(button.text)
                        .font(.subheadline.weight(primary ? .semibold : .regular))
                        .frame(minHeight: 32)
                },
                primary: primary
            )
            .disabled(busy)
            .accessibilityIdentifier("action-\(button.text)")
        }
    }
}

extension FlowButtons {
    /// Submit and Done stay the strong button; the rest are text buttons.
    @ViewBuilder func styled(_ button: some View, primary: Bool) -> some View {
        if primary {
            button.buttonStyle(.borderedProminent)
        } else {
            button.buttonStyle(.borderless)
        }
    }
}

extension QuestionThread.Ending {
    var label: String {
        switch self {
        case .answered: "Answered"
        case .cancelled: "Cancelled"
        case .resolved: "Closed"
        }
    }

    var symbol: String {
        switch self {
        case .answered: "checkmark.circle.fill"
        case .cancelled: "xmark.circle.fill"
        case .resolved: "questionmark.circle"
        }
    }

    var color: Color {
        switch self {
        case .answered: Quiet.ink2
        case .cancelled, .resolved: Quiet.muted
        }
    }
}

/// A question that takes no more answers, all its pages as one quiet line:
/// how it ended and what it asked, and when it ended unanswered from here,
/// how it still can be answered or why not. Tapping it opens the questions as
/// they were asked; nothing in it answers anything.
struct ResolvedQuestionView: View {
    let thread: QuestionThread
    @State private var open = false
    @Environment(\.chatScroll) private var scroll
    /// On the canvas, nothing takes a touch.
    @Environment(\.staticMessages) private var staticMessages

    var body: some View {
        let titles = thread.titles
        let count = thread.questions.count
        VStack(alignment: .leading, spacing: 0) {
            if staticMessages {
                header(titles, count: count)
            } else {
                Button {
                    Haptics.select()
                    scroll?.holdPlace()
                    withAnimation(.quietMotion) { open.toggle() }
                } label: {
                    header(titles, count: count)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(
                    "Question, \(thread.ending.label.lowercased())\(titles.isEmpty ? "" : ": " + titles.joined(separator: ", "))")
                .accessibilityHint(open ? "Hides the questions" : "Shows the questions as they were asked")
                .accessibilityIdentifier("resolved-question")
            }
            if let note = thread.note {
                ApprovalNote(text: note)
                    .padding(.horizontal, 12)
                    .padding(.bottom, 9)
            }
            if open {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(Array(thread.questions.enumerated()), id: \.offset) { _, card in
                        AskedQuestion(card: card)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.top, 2)
                .padding(.bottom, 12)
                .transition(.opacity)
            }
        }
        .overlay(
            RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous)
                .strokeBorder(Quiet.rule, lineWidth: 1))
        .frame(maxWidth: 420, alignment: .leading)
    }

    private func header(_ titles: [String], count: Int) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: thread.ending.symbol)
                .font(.subheadline)
                .foregroundStyle(thread.ending.color)
            VStack(alignment: .leading, spacing: 2) {
                Text(count > 1 ? "\(count) questions · \(thread.ending.label)" : "Question · \(thread.ending.label)")
                    .font(Quiet.Fonts.kicker)
                    .foregroundStyle(Quiet.muted)
                // Open, the questions below say it in full.
                if !titles.isEmpty && !open {
                    Text(titles.joined(separator: " · "))
                        .font(.subheadline)
                        .foregroundStyle(Quiet.ink)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                }
            }
            Spacer(minLength: 0)
            if !staticMessages {
                Image(systemName: "chevron.down")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                    .rotationEffect(.degrees(open ? 180 : 0))
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .contentShape(Rectangle())
    }
}

/// One question as it was asked, its options listed, nothing to press.
struct AskedQuestion: View {
    let card: WireQuestion
    var divided = true

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if divided { Divider() }
            if let step = card.step, let steps = card.steps, steps > 1 {
                Text("\(step) of \(steps)").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
            }
            // A prompt of several lines leads with the question's header.
            let lines = card.prompt.split(separator: "\n", maxSplits: 1).map(String.init)
            VStack(alignment: .leading, spacing: 2) {
                Text(lines.first ?? "").font(.subheadline.weight(.semibold))
                if lines.count > 1 { Text(lines[1]).font(.subheadline) }
            }
            .fixedSize(horizontal: false, vertical: true)
            ForEach(card.options, id: \.number) { option in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text("\(option.number).").font(.footnote.monospacedDigit()).foregroundStyle(.secondary)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(option.recommended ? "\(option.label) (recommended)" : option.label)
                            .font(.footnote)
                        if let detail = option.detail {
                            Text(detail).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                }
            }
            ForEach(card.extras, id: \.self) { extra in
                Text(extra).font(.caption).foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

/// The receipt of an answer the agent took: each question, and what was
/// picked, typed, or noted under it; or that the question was cancelled.
/// With the menus it answered right before it, it stands for them too, and
/// opens to the questions as they were asked.
struct AnsweredCard: View {
    let answered: WireAnswered
    var thread: QuestionThread? = nil
    @State private var open = false
    @Environment(\.chatScroll) private var scroll
    /// On the canvas, nothing takes a touch.
    @Environment(\.staticMessages) private var staticMessages

    var body: some View {
        let items = AnsweredQuestion.list(answered)
        let cancelled = answered.cancelled
        let asked = staticMessages ? [] : thread?.questions ?? []
        VStack(alignment: .leading, spacing: 10) {
            Label(cancelled ? "Question cancelled" : "Answered", systemImage: cancelled ? "xmark.circle.fill" : "checkmark.circle.fill")
                .font(Quiet.Fonts.kicker)
                .foregroundStyle(cancelled ? Quiet.muted : Quiet.ink2)
                .accessibilityAddTraits(.isHeader)
            if cancelled {
                // What it asked, on a line: nothing was answered.
                Text(items.map { $0.header ?? $0.question }.joined(separator: " · "))
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                ForEach(items) { item in
                    if item.id > 0 { Divider() }
                    AnsweredItem(item: item)
                }
            }
            if !asked.isEmpty {
                Divider()
                Button {
                    Haptics.select()
                    scroll?.holdPlace()
                    withAnimation(.quietMotion) { open.toggle() }
                } label: {
                    HStack(spacing: 6) {
                        Text(open ? "Hide what was asked" : "Show what was asked")
                            .font(.footnote.weight(.semibold))
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.down")
                            .font(.caption.weight(.semibold))
                            .rotationEffect(.degrees(open ? 180 : 0))
                            .accessibilityHidden(true)
                    }
                    .foregroundStyle(.secondary)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint(open ? "Hides the questions" : "Shows the questions as they were asked, with their options")
                .accessibilityIdentifier("answered-questions")
                if open {
                    ForEach(Array(asked.enumerated()), id: \.offset) { index, card in
                        AskedQuestion(card: card, divided: index > 0)
                    }
                    .transition(.opacity)
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(
            RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous)
                .strokeBorder(Quiet.rule, lineWidth: 1))
        .frame(maxWidth: 420, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(cancelled ? "question-cancelled" : "answered-card")
    }
}

struct AnsweredItem: View {
    let item: AnsweredQuestion

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            VStack(alignment: .leading, spacing: 2) {
                Text(item.header ?? item.question)
                    .font(.subheadline.weight(.semibold))
                if item.header != nil {
                    Text(item.question).font(.footnote).foregroundStyle(.secondary)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            ForEach(Array(item.choices.enumerated()), id: \.offset) { _, choice in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: "checkmark")
                        .font(.footnote.weight(.bold))
                        .foregroundStyle(Quiet.ink2)
                    Text(choice).font(.body.weight(.medium))
                }
                .fixedSize(horizontal: false, vertical: true)
            }
            if let custom = item.custom {
                HStack(alignment: .top, spacing: 8) {
                    Rectangle().fill(Quiet.rule2).frame(width: 1)
                    Text(custom).font(.body)
                }
                .fixedSize(horizontal: false, vertical: true)
            }
            if item.isEmpty {
                Text("Nothing picked").font(.subheadline).italic().foregroundStyle(.secondary)
            }
            if let note = item.note {
                Label {
                    Text(note)
                } icon: {
                    Image(systemName: "note.text")
                }
                .font(.footnote)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(item.spoken)
    }
}
