import VendettaKit
import SwiftUI

/// What a secret request card says in the app's words: who asks for what,
/// how long a yes lasts, how the request ended, and how long it stays open.
enum SecretWords {
    /// Text from an agent or a password manager without its format
    /// characters (bidi overrides and isolates, zero-width spaces and
    /// joiners, tags), set in its own direction: it can neither hide
    /// characters nor reorder the words around it.
    static func isolated(_ text: String) -> String {
        "\u{2068}" + plain(text) + "\u{2069}"
    }

    /// The same text without its format characters, for a block of its own
    /// (a reason, a command) whose direction is its own anyway.
    static func plain(_ text: String) -> String {
        var scalars = String.UnicodeScalarView()
        scalars.append(contentsOf: text.unicodeScalars.filter { $0.properties.generalCategory != .format })
        return String(scalars)
    }

    /// Asked before Always: an allow entry outlives the request.
    static func always(_ card: WireSecretCard) -> (title: String, message: String) {
        let project = card.requester.project.flatMap { $0.isEmpty ? nil : isolated($0) } ?? "its project"
        return (
            "Always allow \(what(card))?",
            "Every agent of \(project) reads it without asking until you remove it in Settings → Secrets."
        )
    }

    static func scope(_ scope: WireSecretScope) -> String {
        switch scope {
        case .session: "this session"
        case .once: "once"
        case .project: "project"
        case .always: "always"
        }
    }

    /// The agent as the card names it: its title, quoted as its own words,
    /// so a title such as "You" can't read as the owner.
    static func agent(_ requester: WireSecretRequester) -> String {
        "“" + isolated(requester.name) + "”"
    }

    /// What the card names: an ask's label quoted as the agent's words,
    /// what a confirmation confirms, a save's new item, a read's one item, or how many.
    static func what(_ card: WireSecretCard) -> String {
        if let ask = card.ask { return "“" + isolated(ask.label) + "”" }
        if let confirm = card.confirm { return plain(confirm.title) }
        if let save = card.save { return isolated(save.title) }
        let titles = (card.items ?? []).map(\.title)
        if let first = titles.first, Set(titles).count == 1 { return isolated(first) }
        return titles.isEmpty ? "a secret" : "\(titles.count) secrets"
    }

    static func verb(_ card: WireSecretCard) -> String {
        switch card.access {
        case .save: "asks to save"
        case .ask: "asks you for"
        case .confirm: "asks you to confirm"
        case .read: "asks for"
        }
    }

    /// Where an ask's value goes: the page a browser tool types it into.
    static func origin(_ ask: WireSecretAsk) -> String? {
        ask.origin.flatMap { $0.isEmpty ? nil : "To type into \(isolated($0))" }
    }

    /// The password manager the card is about.
    static func provider(_ card: WireSecretCard) -> String {
        if card.access == .confirm { return "Config" }
        return (card.save?.provider ?? card.items?.first?.provider).map(isolated) ?? "Secret"
    }

    /// Who asks, beyond the agent's name: its harness, project, sandbox, and person.
    static func requester(_ requester: WireSecretRequester) -> String {
        var parts: [String] = []
        if let provider = requester.provider, !provider.isEmpty { parts.append(isolated(KnownHarnesses.name(provider))) }
        if let project = requester.project, !project.isEmpty { parts.append(isolated(project)) }
        if let sandbox = requester.sandbox, !sandbox.isEmpty { parts.append("in \(isolated(sandbox))") }
        if let person = requester.person, !person.isEmpty { parts.append("\(isolated(person))'s agent") }
        return parts.joined(separator: " · ")
    }

    /// An item's field, vault, and password manager.
    static func item(_ item: WireSecretItem) -> String {
        [item.field, item.vault, item.provider].filter { !$0.isEmpty }.map(isolated).joined(separator: " · ")
    }

    /// A save's fields and password manager.
    static func save(_ save: WireSecretSave) -> String {
        let fields = save.fields.map(isolated).joined(separator: ", ")
        return [fields, save.provider.isEmpty ? "" : isolated(save.provider)].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    /// How it ended, as the folded line says: an ask's yes is "Sent", a
    /// confirmation's "Confirmed".
    static func outcome(_ decision: WireSecretDecision, access: WireSecretAccess = .read) -> String {
        switch decision.state {
        case .allowed where access == .ask: return "Sent"
        case .allowed where access == .confirm: return "Confirmed"
        case .allowed:
            return (["Allowed", decision.scope.map(scope)] + [decision.vault.map { "to \(isolated($0))" }]).compactMap { $0 }.joined(separator: " · ")
        case .denied: return "Denied"
        case .expired: return "Expired"
        case .closed: return "Closed"
        }
    }

    /// How long an open card waits for the owner: whole minutes, rounded up.
    static func left(_ expiresMs: Int64, now: Date) -> String {
        let ms = Double(expiresMs) - now.timeIntervalSince1970 * 1000
        guard ms > 0 else { return "expiring" }
        return "\(Int((ms / 60_000).rounded(.up))) min left"
    }
}

/// An agent's request for a secret: who asks, what for, its own words and
/// command marked as its own, a save's vault picker, an ask's masked field,
/// a confirmation's changes, and the ways to allow beside Deny. Once decided
/// it folds to one line saying how it ended, which opens on a tap. Never
/// shows a value: the request holds none, and what the owner types for an
/// ask lives only in the field until Send carries it.
struct SecretCardView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.chatScroll) private var scroll
    let card: WireSecretCard
    let message: Message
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

    private var open: Bool { card.decision == nil }
    /// A button the message still holds, by its data: only those can be pressed.
    private func button(_ data: String) -> Choice? {
        message.buttons.lazy.flatMap { $0 }.first { $0.data == data }
    }

    var body: some View {
        Group {
            if open || opened {
                full
            } else {
                settled
            }
        }
        .frame(maxWidth: 520, alignment: .leading)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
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
            SecretWords.always(card).title, isPresented: Binding(get: { always != nil }, set: { if !$0 { always = nil } }),
            titleVisibility: .visible
        ) {
            if let choice = always {
                Button("Always Allow") { press(choice, confirmed: true) }
                    .accessibilityIdentifier("secret-always-confirm")
            }
            Button("Cancel", role: .cancel) { always = nil }
        } message: {
            Text(SecretWords.always(card).message)
        }
    }

    private var full: some View {
        VStack(alignment: .leading, spacing: 10) {
            if open {
                header
            } else {
                Button(action: toggle) { settledLine(open: true) }
                    .buttonStyle(.plain)
            }
            headline
            details
            if let save = card.save { vault(save) }
            if let confirm = card.confirm { changes(confirm) }
            if card.reason != nil || card.command != nil { words }
            if open, card.ask != nil { field }
            if open { actions }
        }
        .padding(14)
    }

    private var header: some View {
        HStack(spacing: 6) {
            Image(systemName: "key.fill")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Quiet.ask)
                .frame(width: ToolIcon.side, height: ToolIcon.side)
            Text(SecretWords.provider(card))
                .font(Quiet.Fonts.kicker)
                .foregroundStyle(Quiet.ink2)
            Text("·").font(Quiet.Fonts.kicker).foregroundStyle(Quiet.faint)
            Text("Needs approval")
                .font(Quiet.Fonts.kicker)
                .foregroundStyle(Quiet.ask)
            Spacer(minLength: 8)
            TimelineView(.periodic(from: .now, by: 30)) { context in
                Text(SecretWords.left(card.expires_ms, now: context.date))
                    .font(Quiet.Fonts.time)
                    .foregroundStyle(Quiet.faint)
                    .accessibilityIdentifier("secret-left")
            }
        }
        .accessibilityElement(children: .combine)
    }

    /// "Agent “Release” asks for GitHub PAT": the agent's title quoted as its own.
    private var headline: some View {
        (Text("Agent ").foregroundColor(Quiet.muted) + Text(SecretWords.agent(card.requester)).fontWeight(.semibold)
            + Text(" \(SecretWords.verb(card)) ") + Text(SecretWords.what(card)).fontWeight(.semibold))
            .font(.body)
            .foregroundStyle(Quiet.ink)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityIdentifier("secret-title")
    }

    /// Who asks, then what: one item's field, vault, and manager, each of
    /// several on its own line, or what a save writes.
    private var details: some View {
        VStack(alignment: .leading, spacing: 4) {
            let who = SecretWords.requester(card.requester)
            if !who.isEmpty {
                Text(who).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
            }
            let items = card.items ?? []
            if items.count == 1, let item = items.first {
                Text(SecretWords.item(item)).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
            } else {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    (Text(SecretWords.isolated(item.title)).foregroundColor(Quiet.ink2) + Text("  " + SecretWords.item(item)).foregroundColor(Quiet.muted))
                        .font(Quiet.Fonts.meta)
                }
            }
            if let save = card.save {
                Text(SecretWords.save(save)).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
            }
            if let origin = card.ask.flatMap(SecretWords.origin) {
                Text(origin).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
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
        return HStack(spacing: 8) {
            Text("Save to").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
            if open && save.vaults.count > 1 {
                HStack(spacing: 6) {
                        ForEach(save.vaults, id: \.id) { option in
                            let on = option.id == current
                            Button {
                                Haptics.select()
                                vault = option.id
                            } label: {
                                Text(SecretWords.isolated(option.name))
                                    .font(Quiet.Fonts.chip)
                                    .foregroundStyle(on ? Quiet.paper : Quiet.ink)
                                    .lineLimit(1)
                                    .padding(.horizontal, 10)
                                    .frame(minHeight: 30)
                                    .background(on ? Quiet.ink : Color.clear, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                                    .overlay(
                                        RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
                                            .strokeBorder(on ? Color.clear : Quiet.rule2))
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .disabled(pressed != nil)
                            .accessibilityAddTraits(on ? .isSelected : [])
                            .accessibilityIdentifier("secret-vault-\(option.id)")
                        }
                }
            } else {
                Text(SecretWords.isolated(card.decision?.vault ?? save.vaults.first { $0.id == current }?.name ?? current))
                    .font(Quiet.Fonts.chip).foregroundStyle(Quiet.ink2)
                    .accessibilityIdentifier("secret-vault-fixed")
            }
        }
    }

    /// What confirming applies: each change's title over its detail, in the server's words.
    private func changes(_ confirm: WireSecretConfirm) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(confirm.changes.enumerated()), id: \.offset) { index, change in
                VStack(alignment: .leading, spacing: 2) {
                    Text(SecretWords.plain(change.title))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(Quiet.ink)
                    if !change.detail.isEmpty {
                        Text(SecretWords.plain(change.detail))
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
            .font(.body)
            .padding(.horizontal, 12)
            .frame(minHeight: 44)
            .background(Quiet.paper, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Quiet.rule2))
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
    private var words: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("In the agent's words")
                .font(Quiet.Fonts.kicker)
                .foregroundStyle(Quiet.faint)
            if let reason = card.reason.map(SecretWords.plain) {
                Text(reason)
                    .font(.footnote)
                    .foregroundStyle(Quiet.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 10)
                    .overlay(alignment: .leading) { Rectangle().fill(Quiet.rule2).frame(width: 2) }
                    .accessibilityLabel(Text(verbatim: "Its reason: \(reason)"))
                    .accessibilityIdentifier("secret-reason")
            }
            if let command = card.command.map(SecretWords.plain) {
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
                        Button { press(first.button) } label: { label(first.choice.label) }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.large)
                            .disabled(!Self.ready(card, typed: typed))
                            .accessibilityIdentifier("secret-choice-\(first.choice.scope.rawValue)")
                    }
                    if let deny {
                        Button(role: .cancel) { press(deny) } label: { label(deny.text) }
                            .buttonStyle(.bordered)
                            .controlSize(.large)
                            .accessibilityIdentifier("secret-deny")
                    }
                }
                if choices.count > 1 {
                    HStack(spacing: 8) {
                        ForEach(choices.dropFirst()) { option in
                            Button { press(option.button) } label: {
                                Text(option.choice.label).font(.subheadline.weight(.medium)).lineLimit(1).minimumScaleFactor(0.8)
                                    .frame(maxWidth: .infinity)
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.regular)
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

    private func label(_ text: String) -> some View {
        Text(text).font(.body.weight(.semibold)).lineLimit(1).frame(maxWidth: .infinity)
    }

    private var settled: some View {
        Button(action: toggle) { settledLine(open: false) }
            .buttonStyle(.plain)
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
    }

    private func settledLine(open: Bool) -> some View {
        let outcome = card.decision.map { SecretWords.outcome($0, access: card.access) } ?? ""
        return HStack(spacing: 6) {
            Image(systemName: Self.symbol(card.decision?.state))
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Self.tone(card.decision?.state))
                .frame(width: 16)
            Text(outcome)
                .font(.footnote.weight(.medium))
                .foregroundStyle(Quiet.ink2)
                .fixedSize()
            Image(systemName: "key")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(Quiet.muted)
                .frame(width: ToolIcon.side, height: ToolIcon.side)
                .accessibilityHidden(true)
            Text(open ? SecretWords.provider(card) : "\(SecretWords.agent(card.requester)) · \(SecretWords.what(card))")
                .font(.footnote)
                .foregroundStyle(Quiet.muted)
                .lineLimit(1)
                .truncationMode(.tail)
            Spacer(minLength: 4)
            Image(systemName: open ? "chevron.up" : "chevron.down")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Quiet.faint)
        }
        .frame(minHeight: 24)
        .contentShape(Rectangle())
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: "\(outcome): agent \(SecretWords.agent(card.requester)), \(SecretWords.what(card))"))
        .accessibilityHint(open ? "Folds the request" : "Shows the request")
    }

    static func symbol(_ state: WireSecretState?) -> String {
        switch state {
        case .allowed: "checkmark.circle.fill"
        case .denied: "xmark.circle.fill"
        case .expired: "clock"
        default: "minus.circle"
        }
    }

    static func tone(_ state: WireSecretState?) -> Color {
        switch state {
        case .allowed: Quiet.live
        case .denied: Quiet.alarm
        default: Quiet.muted
        }
    }

    private func toggle() {
        scroll?.holdPlace()
        withAnimation(.quietMotion) { opened.toggle() }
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
