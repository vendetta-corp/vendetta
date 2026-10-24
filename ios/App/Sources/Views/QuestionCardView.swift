import MuxscopeKit
import SwiftUI

/// A native card for the router's question menus. Every tap sends exactly the
/// router's own button; nothing is answered automatically.
struct QuestionCardView: View {
    @Environment(AppModel.self) private var model
    let card: QuestionCard
    let message: Message
    @State private var pending: String?
    /// Multi-select ticks the router has acknowledged only with a toast; it
    /// keeps its buttons live instead of redrawing the card.
    @State private var toggled: Set<String> = []

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label(card.review ? "Review answers" : "Question", systemImage: "questionmark.bubble.fill")
                    .font(.caption.weight(.bold))
                    .foregroundStyle(.orange)
                Spacer()
                if let step = card.step, let steps = card.steps, steps > 1 {
                    Text("\(step) of \(steps)").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
            }
            if !card.prompt.isEmpty {
                Text(card.prompt)
                    .font(card.review ? .callout : .headline)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if card.multi {
                Text("Choose any, then Done.").font(.caption).foregroundStyle(.secondary)
            }
            VStack(spacing: 8) {
                ForEach(card.options) { option in
                    let ticked = option.selected != toggled.contains(option.button.data)
                    OptionRow(option: option, selected: ticked, multi: card.multi, busy: pending != nil) {
                        if card.multi {
                            Haptics.select()
                            toggled.formSymmetricDifference([option.button.data])
                            model.press(option.button, on: message)
                        } else {
                            tap(option.button)
                        }
                    }
                }
            }
            ForEach(card.extras, id: \.self) { extra in
                Text(extra).font(.footnote).foregroundStyle(.secondary)
            }
            if !card.actions.isEmpty {
                FlowButtons(buttons: card.actions, busy: pending != nil) { tap($0) }
            }
        }
        .padding(14)
        .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(Color.orange.opacity(0.35), lineWidth: 1))
        .frame(maxWidth: 420, alignment: .leading)
        .onChange(of: message.text) { _, _ in
            pending = nil
            toggled = []
        }
        .onChange(of: message.buttons) { _, _ in
            pending = nil
            toggled = []
        }
        .accessibilityIdentifier("question-card")
        .onAppear { if message.edited == nil { Haptics.attention() } }
    }

    private func tap(_ button: Choice) {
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
                    .font(.title3)
                    .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                VStack(alignment: .leading, spacing: 3) {
                    AdaptiveStack(spacing: 6) {
                        Text(option.label).font(.body.weight(.medium)).multilineTextAlignment(.leading)
                        if option.recommended {
                            Text("Recommended")
                                .font(.caption2.bold())
                                .fixedSize()
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(Color.green.opacity(0.18), in: Capsule())
                                .foregroundStyle(.green)
                        }
                    }
                    if let detail = option.detail {
                        Text(detail).font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.leading)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(uiColor: .tertiarySystemBackground), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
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
            HStack(spacing: 8) { items }
            VStack(alignment: .leading, spacing: 8) { items }
        }
    }

    var items: some View {
        ForEach(buttons, id: \.self) { button in
            let role = ChoiceRole(button)
            let primary = button.text == "Submit" || button.text == "Done"
            Button(role: role == .cancel ? .cancel : nil) {
                action(button)
            } label: {
                Text(button.text).font(.subheadline.weight(primary ? .semibold : .regular))
            }
            .buttonStyle(primary ? AnyButtonStyle(.borderedProminent) : AnyButtonStyle(.bordered))
            .disabled(busy)
            .accessibilityIdentifier("action-\(button.text)")
        }
    }
}

struct AnyButtonStyle: PrimitiveButtonStyle {
    private let make: (Configuration) -> AnyView

    init<S: PrimitiveButtonStyle>(_ style: S) {
        make = { AnyView(style.makeBody(configuration: $0)) }
    }

    func makeBody(configuration: Configuration) -> some View { make(configuration) }
}
