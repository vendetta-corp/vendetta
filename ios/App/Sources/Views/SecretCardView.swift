import VendettaKit
import SwiftUI

/// An agent's request for a secret: who asks, what for, its own words and
/// command marked as its own, a save's vault picker, an ask's masked field,
/// a confirmation's changes, and the ways to allow beside Deny. Once decided
/// it is one quiet line saying how it ended, which opens to the request. Never
/// shows a value: the request holds none, and what the owner types for an
/// ask lives only in the field until Send carries it.
struct SecretCardView: View {
    @Environment(AppModel.self) private var model
    let card: WireSecretCard
    let message: Message
    /// Whether it takes an answer: not where its chat is out of reach.
    var answers = true
    @State private var opened = false
    /// A choice pressed, until the card changes.
    @State private var pressed: String?
    /// The vault a save goes to, picked here; the agent's until then.
    @State private var vault: String?
    /// Always, pressed and waiting for the owner to confirm it.
    @State private var always: Choice?
    /// What the owner types for an ask: kept nowhere else, cleared once sent,
    /// settled, or gone from the screen.
    @State private var typed = ""
    @FocusState private var typing: Bool

    private var open: Bool { card.decision == nil }
    /// Asked of the kit as the card changed (`Message.secretWords`); none for a message read back without them.
    private var words: SecretCardWords { message.secretWords.words ?? Self.unread }
    private static let unread = SecretCardWords(
        lead: "", agent: "An agent", verb: "asks for", what: "a secret", provider: "Secret", requester: "", items: [], save: nil,
        vaults: [], decidedVault: nil, origin: nil, askLabel: nil, wordsLabel: nil, reason: nil, command: nil, changes: [],
        alwaysTitle: "", alwaysMessage: "", outcome: nil)
    /// A button the message still holds, by its data: only those can be pressed.
    private func button(_ data: String) -> Choice? {
        message.buttons.lazy.flatMap { $0 }.first { $0.data == data }
    }

    var body: some View {
        Group {
            if open {
                request
                    .padding(14)
                    .chatCard(edge: answers ? Quiet.alarm.opacity(0.45) : Quiet.rule)
            } else {
                settled
            }
        }
        .frame(maxWidth: 520, alignment: .leading)
        .onChange(of: message.buttons) { _, _ in pressed = nil }
        .onChange(of: card) { _, now in
            pressed = nil
            if now.decision != nil { typed = "" }
        }
        .onDisappear { typed = "" }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("\(open ? "secret-card" : "secret-settled")-\(card.request)")
        .onAppear { if open && message.edited == nil { Haptics.attention() } }
        .confirmationDialog(
            words.alwaysTitle, isPresented: Binding(get: { always != nil }, set: { if !$0 { always = nil } }),
            titleVisibility: .visible
        ) {
            if let choice = always {
                Button("Always allow") { press(choice, confirmed: true) }
                    .accessibilityIdentifier("secret-always-confirm")
            }
            Button("Cancel", role: .cancel) { always = nil }
        } message: {
            Text(words.alwaysMessage)
        }
    }

    private var request: some View {
        VStack(alignment: .leading, spacing: 10) {
            if open { header }
            headline
            details
            if let save = card.save { vault(save) }
            if card.confirm != nil { changes }
            if let label = words.wordsLabel { agentWords(label) }
            if open, answers, card.ask != nil { field }
            if open, answers { ChatAnswers(request: card.request) { actions } }
        }
    }

    private var header: some View {
        AskHeader {
            KindIcon(symbol: "key", color: Quiet.ink2, size: 12)
            Text(words.provider).font(.footnote).foregroundStyle(Quiet.ink2).lineLimit(1)
            TimelineView(.periodic(from: .now, by: 30)) { context in
                Text(card.left(now: context.date))
                    .font(Quiet.Fonts.time)
                    .foregroundStyle(Quiet.muted)
                    .lineLimit(1)
                    .accessibilityIdentifier("secret-left")
            }
        }
    }

    /// "Agent " before an agent's title, nothing before a computer's name.
    private var lead: String { words.lead.isEmpty ? "" : words.lead + " " }

    /// "Agent “Release” asks for GitHub PAT": the agent's title quoted as its own.
    private var headline: some View {
        (Text(lead).foregroundColor(Quiet.ink2) + Text(words.agent).fontWeight(.semibold)
            + Text(" \(words.verb) ") + Text(words.what).fontWeight(.semibold))
            .font(.callout)
            .foregroundStyle(Quiet.ink)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityIdentifier("secret-title")
    }

    /// Who asks, then what: one item's field, vault, and manager, each of
    /// several on its own line, or what a save writes.
    private var details: some View {
        let said = words
        return VStack(alignment: .leading, spacing: 4) {
            if !said.requester.isEmpty {
                Text(said.requester).font(.footnote).foregroundStyle(Quiet.ink2)
            }
            if said.items.count == 1, let item = said.items.first {
                Text(item.words).font(.footnote).foregroundStyle(Quiet.ink2)
            } else {
                ForEach(Array(said.items.enumerated()), id: \.offset) { _, item in
                    (Text(item.title).foregroundColor(Quiet.ink2) + Text("  " + item.words).foregroundColor(Quiet.muted))
                        .font(.footnote)
                }
            }
            if let save = said.save {
                Text(save).font(.footnote).foregroundStyle(Quiet.ink2)
            }
            if let origin = said.origin {
                Text(origin).font(.footnote).foregroundStyle(Quiet.ink2)
                    .accessibilityIdentifier("secret-origin")
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }

    /// The vault a save goes to, the one the agent named until another is picked.
    private func picked(_ save: WireSecretSave) -> String {
        vault.flatMap { id in save.vaults.contains { $0.id == id } ? id : nil } ?? save.vault
    }

    /// Where a save goes: while open, each vault it may go to as a chip, the
    /// picked one filled; the pick goes with the choice pressed.
    private func vault(_ save: WireSecretSave) -> some View {
        let current = picked(save)
        let names = Dictionary(words.vaults.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
        return HStack(spacing: 8) {
            Text("Save to").font(.footnote).foregroundStyle(Quiet.ink2)
            if open, answers, save.vaults.count > 1 {
                HStack(spacing: 6) {
                        ForEach(save.vaults, id: \.id) { option in
                            let on = option.id == current
                            Button {
                                Haptics.select()
                                vault = option.id
                            } label: {
                                Text(names[option.id] ?? option.name)
                                    .font(Quiet.Fonts.chip)
                                    .foregroundStyle(on ? Quiet.paper : Quiet.ink)
                                    .lineLimit(1)
                                    .padding(.horizontal, 10)
                                    .frame(minHeight: 30)
                                    .background(on ? Quiet.ink : Color.clear, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                                    .overlay(
                                        RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
                                            .strokeBorder(on ? Color.clear : Quiet.rule2))
                                    .tapArea(above: 7, below: 7, sides: 3)
                            }
                            .buttonStyle(.plain)
                            .disabled(pressed != nil)
                            .accessibilityAddTraits(on ? .isSelected : [])
                            .accessibilityIdentifier("secret-vault-\(option.id)")
                        }
                }
            } else {
                Text(words.decidedVault ?? names[current] ?? current)
                    .font(Quiet.Fonts.chip).foregroundStyle(Quiet.ink2)
                    .accessibilityIdentifier("secret-vault-fixed")
            }
        }
    }

    /// What confirming applies: each change's title over its detail, in the server's words.
    private var changes: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(words.changes.enumerated()), id: \.offset) { index, change in
                VStack(alignment: .leading, spacing: 2) {
                    Text(change.title)
                        .secondFont(.medium)
                        .foregroundStyle(Quiet.ink)
                    if !change.detail.isEmpty {
                        Text(change.detail)
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(Quiet.muted)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, 10)
                .overlay(alignment: .leading) { Rectangle().fill(Quiet.rule2).frame(width: 2) }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("secret-change-\(index)")
            }
        }
    }

    /// An ask's masked field: secure entry, no autocorrection or history;
    /// Return sends as Send does.
    private var field: some View {
        SecureField("Type it here", text: $typed)
            .textContentType(.oneTimeCode)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .submitLabel(.send)
            .onSubmit { if let send = sendButton { press(send) } }
            .focused($typing)
            .font(.body)
            .padding(.horizontal, 12)
            .frame(minHeight: 44)
            // The room around the text writes too.
            .contentShape(Rectangle())
            .onTapGesture { typing = true }
            .background(Quiet.paper, in: RoundedRectangle(cornerRadius: ChatButtonStyle.radius, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: ChatButtonStyle.radius, style: .continuous).strokeBorder(Quiet.rule2))
            .disabled(pressed != nil)
            .accessibilityIdentifier("secret-ask-field")
    }

    /// Whether a card's first choice may be pressed: an ask's Send only once
    /// its field holds something.
    static func ready(_ card: WireSecretCard, typed: String) -> Bool {
        card.ask == nil || !typed.isEmpty
    }

    /// An ask's Send, once the field holds something.
    private var sendButton: Choice? {
        guard card.ask != nil, open, Self.ready(card, typed: typed), pressed == nil else { return nil }
        return card.choices.first.flatMap { button($0.data) }
    }

    /// The agent's reason and command: its words, not Vendetta's, shown as written.
    private func agentWords(_ label: String) -> some View {
        let said = words
        return VStack(alignment: .leading, spacing: 6) {
            Text(label)
                .font(.caption.weight(.semibold))
                .foregroundStyle(Quiet.muted)
            if let reason = said.reason {
                Text(reason)
                    .font(.footnote)
                    .foregroundStyle(Quiet.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 10)
                    .overlay(alignment: .leading) { Rectangle().fill(Quiet.rule2).frame(width: 2) }
                    .accessibilityLabel(Text(verbatim: "Its reason: \(reason)"))
                    .accessibilityIdentifier("secret-reason")
            }
            if let command = said.command {
                ApprovalCode(code: command, folded: nil)
                    .accessibilityIdentifier("secret-command")
            }
        }
    }

    /// The default way to allow beside Deny; the other ways under them.
    @ViewBuilder
    private var actions: some View {
        let choices = card.choices.compactMap { choice in button(choice.data).map { Option(choice: choice, button: $0) } }
        let deny = button(card.deny)
        if !choices.isEmpty || deny != nil {
            VStack(spacing: 8) {
                HStack(spacing: 8) {
                    if let first = choices.first {
                        Button(first.choice.label) { press(first.button) }
                            .buttonStyle(ChatButtonStyle(primary: true, dimmed: pressed != nil || !Self.ready(card, typed: typed)))
                            .disabled(!Self.ready(card, typed: typed))
                            .accessibilityIdentifier("secret-choice-\(first.choice.scope.rawValue)")
                    }
                    if let deny {
                        Button(deny.text, role: .cancel) { press(deny) }
                            .buttonStyle(ChatButtonStyle(dimmed: pressed != nil))
                            .accessibilityIdentifier("secret-deny")
                    }
                }
                if choices.count > 1 {
                    // How far each goes is read whole.
                    AdaptiveStack(spacing: 8) {
                        ForEach(choices.dropFirst()) { option in
                            Button(option.choice.label) { press(option.button) }
                                .buttonStyle(ChatButtonStyle(dimmed: pressed != nil))
                                .accessibilityIdentifier("secret-choice-\(option.choice.scope.rawValue)")
                        }
                    }
                }
            }
            .disabled(pressed != nil)
        }
    }

    /// A way to allow, with the button the message holds for it.
    private struct Option: Identifiable {
        var choice: WireSecretChoice
        var button: Choice
        var id: String { choice.data }
    }

    private var settled: some View {
        let said = words
        let outcome = said.outcome ?? ""
        return VStack(alignment: .leading, spacing: 4) {
            QuietLine(
                symbol: Self.symbol(card.decision?.state), tone: Self.tone(card.decision?.state), lead: outcome,
                what: opened ? said.provider : "\(said.agent) · \(said.what)", open: opened
            ) { opened.toggle() }
            .accessibilityLabel(Text(verbatim: "\(outcome): \(lead.lowercased())\(said.agent), \(said.what)"))
            .accessibilityHint(opened ? "Folds the request" : "Shows the request")
            if opened {
                request
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(14)
                    .chatCard()
                    .transition(.opacity)
            }
        }
    }

    static func symbol(_ state: WireSecretState?) -> String {
        switch state {
        case .allowed: "checkmark.circle"
        case .denied: "xmark.circle"
        case .expired: "clock"
        default: "minus.circle"
        }
    }

    static func tone(_ state: WireSecretState?) -> Color {
        switch state {
        case .allowed: Quiet.liveInk
        case .denied: Quiet.alarmInk
        default: Quiet.muted
        }
    }

    /// A choice or Deny; a save's choice carries the vault picked here, an
    /// ask's the value typed, which then leaves the field. Always asks
    /// first, as an allow entry outlives the request.
    private func press(_ button: Choice, confirmed: Bool = false) {
        if !confirmed, card.choices.contains(where: { $0.data == button.data && $0.scope == .always }) {
            Haptics.select()
            always = button
            return
        }
        always = nil
        pressed = button.data
        let choice = card.choices.contains { $0.data == button.data }
        var value: String?
        if choice, card.ask != nil {
            guard !typed.isEmpty else { pressed = nil; return }
            value = typed
        }
        typed = ""
        model.press(button, on: message, vault: choice ? card.save.map(picked) : nil, value: value)
        // A press the server answers only with a toast must not lock the card.
        Task {
            try? await Task.sleep(nanoseconds: 8_000_000_000)
            if pressed == button.data { pressed = nil }
        }
    }
}
