import VendettaKit
import SwiftUI

/// What a secret request card says in the app's words: who asks for what,
/// how long a yes lasts, how the request ended, and how long it stays open.
enum SecretWords {
    static func scope(_ scope: WireSecretScope) -> String {
        switch scope {
        case .session: "this session"
        case .once: "once"
        case .project: "project, 8 h"
        case .always: "always"
        }
    }

    /// What the card names: a save's new item, a read's one item, or how many.
    static func what(_ card: WireSecretCard) -> String {
        if let save = card.save { return save.title }
        let titles = (card.items ?? []).map(\.title)
        if let first = titles.first, Set(titles).count == 1 { return first }
        return titles.isEmpty ? "a secret" : "\(titles.count) secrets"
    }

    /// Between who asks and what: a plugin reads its own config's reference.
    static func verb(_ card: WireSecretCard) -> String {
        if card.access == .save { return "asks to save" }
        return card.requester.kind == .plugin ? "reads" : "asks for"
    }

    /// The password manager the card is about.
    static func provider(_ card: WireSecretCard) -> String {
        card.save?.provider ?? card.items?.first?.provider ?? "Secret"
    }

    /// Who asks, beyond their name: the agent's provider, project, machine,
    /// and person; a plugin's config key.
    static func requester(_ requester: WireSecretRequester) -> String {
        var parts: [String] = []
        switch requester.kind {
        case .agent:
            if let provider = requester.provider, !provider.isEmpty { parts.append(ProviderIcon.name(provider)) }
            if let project = requester.project, !project.isEmpty { parts.append(project) }
            if let machine = requester.machine, !machine.isEmpty { parts.append("in \(machine)") }
            if let person = requester.person, !person.isEmpty { parts.append("\(person)'s agent") }
        case .plugin:
            parts.append("Plugin")
            if let path = requester.path, !path.isEmpty { parts.append("config \(path.joined(separator: "."))") }
        }
        return parts.joined(separator: " · ")
    }

    /// An item's field, vault, and password manager.
    static func item(_ item: WireSecretItem) -> String {
        [item.field, item.vault, item.provider].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    /// A save's fields and password manager.
    static func save(_ save: WireSecretSave) -> String {
        [save.fields.joined(separator: ", "), save.provider].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    /// How it ended, as the folded line says.
    static func outcome(_ decision: WireSecretDecision) -> String {
        switch decision.state {
        case .allowed:
            return (["Allowed", decision.scope.map(scope)] + [decision.vault.map { "to \($0)" }]).compactMap { $0 }.joined(separator: " · ")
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

/// An agent's or a plugin's request for a secret: who asks, what for, the
/// agent's own words and command marked as its own, a save's vault picker,
/// and the ways to allow beside Deny. Once decided it folds to one line
/// saying how it ended, which opens on a tap. Never shows a value: the
/// request holds none.
struct SecretCardView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.chatScroll) private var scroll
    let card: WireSecretCard
    let message: Message
    @State private var opened = false
    /// A choice or vault pressed, until the card changes.
    @State private var pressed: String?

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
        .onChange(of: card) { _, _ in pressed = nil }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("\(open ? "secret-card" : "secret-settled")-\(card.request)")
        .onAppear { if open && message.edited == nil { Haptics.attention() } }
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
            if card.reason != nil || card.command != nil { words }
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

    /// "Release asks for GitHub PAT", the names set apart.
    private var headline: some View {
        (Text(card.requester.name).fontWeight(.semibold) + Text(" \(SecretWords.verb(card)) ")
            + Text(SecretWords.what(card)).fontWeight(.semibold))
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
                    (Text(item.title).foregroundColor(Quiet.ink2) + Text("  " + SecretWords.item(item)).foregroundColor(Quiet.muted))
                        .font(Quiet.Fonts.meta)
                }
            }
            if let save = card.save {
                Text(SecretWords.save(save)).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }

    /// Where a save goes: a picker of the vaults it may go to while open.
    private func vault(_ save: WireSecretSave) -> some View {
        let current = save.vaults.first { $0.id == save.vault }?.name ?? save.vault
        let pickable = open && save.vaults.count > 1 && save.vaults.contains { button($0.data) != nil }
        return HStack(spacing: 8) {
            Text("Save to").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
            if pickable {
                Menu {
                    ForEach(save.vaults, id: \.id) { vault in
                        Button {
                            if let choice = button(vault.data) { press(choice) }
                        } label: {
                            if vault.id == save.vault { Label(vault.name, systemImage: "checkmark") } else { Text(vault.name) }
                        }
                        .disabled(button(vault.data) == nil)
                    }
                } label: {
                    HStack(spacing: 4) {
                        Text(current).font(Quiet.Fonts.chip).foregroundStyle(Quiet.ink).lineLimit(1)
                        Image(systemName: "chevron.up.chevron.down").font(.caption2.weight(.semibold)).foregroundStyle(Quiet.muted)
                    }
                    .padding(.horizontal, 8)
                    .frame(minHeight: 28)
                    .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous).strokeBorder(Quiet.rule2))
                    .fixedSize()
                    .contentShape(Rectangle())
                }
                .disabled(pressed != nil)
                .accessibilityLabel("Save to \(current)")
                .accessibilityIdentifier("secret-vault")
            } else {
                Text(current).font(Quiet.Fonts.chip).foregroundStyle(Quiet.ink2)
                    .accessibilityIdentifier("secret-vault-fixed")
            }
        }
    }

    /// The agent's reason and command: its words, not Vendetta's, shown as written.
    private var words: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("In \(card.requester.name)'s words")
                .font(Quiet.Fonts.kicker)
                .foregroundStyle(Quiet.faint)
            if let reason = card.reason {
                Text(reason)
                    .font(.footnote)
                    .foregroundStyle(Quiet.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 10)
                    .overlay(alignment: .leading) { Rectangle().fill(Quiet.rule2).frame(width: 2) }
                    .accessibilityLabel("Its reason: \(reason)")
                    .accessibilityIdentifier("secret-reason")
            }
            if let command = card.command {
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
        let outcome = card.decision.map(SecretWords.outcome) ?? ""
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
            Text(open ? SecretWords.provider(card) : "\(card.requester.name) · \(SecretWords.what(card))")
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
        .accessibilityLabel("\(outcome): \(card.requester.name), \(SecretWords.what(card))")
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

    private func press(_ button: Choice) {
        pressed = button.data
        model.press(button, on: message)
        // A press the server answers only with a toast must not lock the card.
        Task {
            try? await Task.sleep(nanoseconds: 8_000_000_000)
            if pressed == button.data { pressed = nil }
        }
    }
}
