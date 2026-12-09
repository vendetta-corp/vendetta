import SwiftUI
import VendettaKit

/// Command mode's screen over the app: the call with the Master. Its last
/// reply large with the agents it named, the line's state, and Mute,
/// Repeat, and End; a question or approval takes the screen with its two
/// big answers. A tapped agent opens its chat as a sheet. End or a swipe
/// down closes it back to where the owner was.
struct CommandScreen: View {
    @Environment(AppModel.self) private var model
    let command: CommandMode
    @State private var drag: CGFloat = 0

    var body: some View {
        VStack(spacing: 0) {
            header
            if let card = command.shownCard {
                CommandCardView(command: command, card: card, more: command.cards.count - 1)
            } else {
                CommandCallView(command: command)
            }
            CommandLineView(command: command)
            controls
        }
        .padding(.horizontal, Quiet.Metrics.gutter)
        .padding(.bottom, 8)
        .background(Quiet.paper.ignoresSafeArea())
        .offset(y: max(0, drag))
        .gesture(
            DragGesture(minimumDistance: 24)
                .onChanged { value in if value.translation.height > abs(value.translation.width) { drag = value.translation.height } }
                .onEnded { value in
                    if value.translation.height > 140 { model.leaveCommand() }
                    withAnimation(.quietMotion) { drag = 0 }
                }
        )
        .sheet(item: lookingAt) { looking in
            CommandAgentSheet(command: command, topic: looking.topic)
                .environment(model)
        }
    }

    private var lookingAt: Binding<CommandMode.LookingAt?> {
        Binding(get: { command.lookingAt }, set: { command.look(at: $0) })
    }

    private var header: some View {
        HStack {
            Text("Command").font(Quiet.Fonts.heading).accessibilityIdentifier("command-screen")
            Spacer()
            Text(command.began, style: .timer)
                .font(Quiet.Fonts.time)
                .foregroundStyle(Quiet.muted)
                .monospacedDigit()
        }
        .padding(.top, 8)
        .padding(.bottom, 12)
    }

    private var controls: some View {
        let muted = command.voice.phase == .muted
        return HStack(spacing: 8) {
            CommandButton(title: muted ? "Unmute" : "Mute", id: "command-mute") { command.setMuted(!muted) }
            CommandButton(title: "Repeat", id: "command-repeat") { command.repeatLast() }
            CommandButton(title: "End", id: "command-end", tone: Quiet.alarm, ink: .white) { model.leaveCommand() }
        }
        .padding(.top, 12)
    }
}

/// A small text button in the app's tint.
struct CommandLink: View {
    let title: String
    let id: String
    var weight: Font.Weight = .regular
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(.subheadline.weight(weight))
                .foregroundStyle(Color.app)
                .frame(minHeight: 32)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(id)
    }
}

/// One of the screen's big buttons, readable on a dash mount.
struct CommandButton: View {
    let title: String
    let id: String
    var tone: Color = Quiet.paper2
    var ink: Color = Quiet.ink
    let action: () -> Void

    var body: some View {
        Button {
            Haptics.select()
            action()
        } label: {
            Text(title)
                .font(.headline)
                .foregroundStyle(ink)
                .frame(maxWidth: .infinity, minHeight: 56)
                .background(tone, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(id)
    }
}

/// The call: the Master's last line, huge, and under it the agents it named.
struct CommandCallView: View {
    @Environment(AppModel.self) private var model
    let command: CommandMode

    var body: some View {
        let reply = command.lastReply(in: model.state)
        VStack(alignment: .leading, spacing: 12) {
            Spacer(minLength: 0)
            if let reply {
                Text(reply.text.isEmpty ? "The Master named these agents." : reply.text)
                    .font(.system(size: 26, weight: .semibold))
                    .foregroundStyle(Quiet.ink)
                    .lineLimit(8)
                    .minimumScaleFactor(0.6)
                    .accessibilityIdentifier("command-reply")
                Text("Master · \(Date(timeIntervalSince1970: Double(reply.ts) / 1000).formatted(date: .omitted, time: .shortened))")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
            } else {
                Text("Say what you need. The Master answers aloud and tells you what your agents do.")
                    .font(.system(size: 22, weight: .semibold))
                    .foregroundStyle(Quiet.ink2)
                    .accessibilityIdentifier("command-empty")
            }
            Spacer(minLength: 0)
            if let reply, !reply.rows.isEmpty {
                VStack(spacing: 6) {
                    ForEach(reply.rows) { row in CommandAgentRow(command: command, row: row) }
                    if reply.more > 0 {
                        Text("and \(reply.more) more")
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(Quiet.muted)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .accessibilityIdentifier("command-more")
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
    }
}

/// An agent the Master named: its state and title, kept current; a tap opens its chat.
struct CommandAgentRow: View {
    @Environment(AppModel.self) private var model
    let command: CommandMode
    let row: CommandMode.Row

    var body: some View {
        let state = model.listing.topics[row.topic]?.state ?? .unknown
        Button {
            Haptics.select()
            command.look(at: .init(topic: row.topic, hash: row.hash))
        } label: {
            HStack(spacing: 10) {
                StateGlyph(state: state, size: 10)
                Text(model.listing.displayName(row.topic))
                    .font(Quiet.Fonts.rowTitle)
                    .foregroundStyle(Quiet.ink)
                    .lineLimit(1)
                Spacer(minLength: 4)
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(Quiet.muted)
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 48)
            .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(model.listing.displayName(row.topic)), \(state.label)")
        .accessibilityIdentifier("command-row-\(row.topic)")
    }
}

/// What the line does now: Listening with the words heard, Thinking with
/// the time it has taken and Stop, Speaking, or Muted with what waits.
struct CommandLineView: View {
    let command: CommandMode

    var body: some View {
        HStack(spacing: 8) {
            switch command.line {
            case .listening(let words):
                Circle().fill(Quiet.live).frame(width: 10, height: 10).modifier(QuietPulse())
                Text("Listening").font(.subheadline.weight(.semibold))
                if !words.isEmpty {
                    Text("“\(words)”").font(.subheadline).foregroundStyle(Quiet.ink2).lineLimit(1).truncationMode(.head)
                }
            case .thinking(let since):
                ProgressView().controlSize(.small)
                Text("Thinking").font(.subheadline.weight(.semibold))
                if let since {
                    Text(since, style: .timer).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).monospacedDigit()
                }
                Spacer(minLength: 4)
                CommandLink(title: "Stop", id: "command-stop", weight: .semibold) { command.stopMaster() }
            case .speaking(let text):
                Image(systemName: "waveform").foregroundStyle(Quiet.live)
                Text("Speaking").font(.subheadline.weight(.semibold))
                Text(text).font(.subheadline).foregroundStyle(Quiet.ink2).lineLimit(1)
            case .muted(let waiting):
                Image(systemName: "mic.slash.fill").foregroundStyle(Quiet.muted)
                Text("Muted").font(.subheadline.weight(.semibold)).foregroundStyle(Quiet.muted)
                Text(waiting == 0 ? "nothing is heard or sent" : "\(waiting) waiting").font(.subheadline).foregroundStyle(Quiet.muted)
            case .paused:
                Image(systemName: "mic.slash").foregroundStyle(Quiet.alarm)
                Text("Microphone off").font(.subheadline.weight(.semibold))
            case .needsYou:
                StateGlyph(state: .approval, size: 10)
                Text("The Master needs you in its chat").font(.subheadline.weight(.semibold))
            }
            Spacer(minLength: 0)
        }
        .frame(minHeight: 32)
        .padding(.top, 12)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("command-line")
    }
}

/// A question or approval, taking the screen: what it asks, and its two big
/// answers; said aloud, "allow" or "deny" works the same.
struct CommandCardView: View {
    let command: CommandMode
    let card: PriorityCard
    let more: Int

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                StateGlyph(state: card.kind == .approval ? .approval : .question, size: 10)
                Text(card.kind == .approval ? "Approval" : "Question")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(card.kind == .approval ? Quiet.alarm : Quiet.ask)
                if more > 0 {
                    Text("· \(more) more waiting").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                }
                Spacer()
                CommandLink(title: "Open", id: "command-open-card") { command.open(card) }
                CommandLink(title: "Back to call", id: "command-later") { command.setCardsAside() }
            }
            Spacer(minLength: 0)
            Text(headline)
                .font(.system(size: 26, weight: .semibold))
                .foregroundStyle(Quiet.ink)
                .lineLimit(6)
                .minimumScaleFactor(0.6)
                .accessibilityIdentifier("command-card")
            if card.kind == .approval, !card.text.isEmpty, card.text != card.tool {
                Text(card.text).font(.title3).foregroundStyle(Quiet.ink2).lineLimit(3)
            }
            if let code = card.code {
                Text(code)
                    .font(.system(.subheadline, design: .monospaced))
                    .foregroundStyle(Quiet.ink2)
                    .lineLimit(3)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius))
                    .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius).stroke(Quiet.rule2, lineWidth: 1))
            }
            Text(card.kind == .approval ? "Say allow or deny." : card.options.isEmpty ? "Say what to tell it, or open its chat." : "Say what to tell it.")
                .font(.subheadline)
                .foregroundStyle(Quiet.muted)
            Spacer(minLength: 0)
            if let pending = command.pending {
                CommandPendingView(command: command, pending: pending)
            }
            answers
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
    }

    private var headline: String {
        card.kind == .approval ? "\(card.title) asks to run \(card.tool ?? "a tool")" : "\(card.title) asks: \(card.text)"
    }

    @ViewBuilder private var answers: some View {
        if card.kind == .approval {
            HStack(spacing: 8) {
                if card.allow != nil {
                    CommandButton(title: "Allow once", id: "command-allow", tone: Quiet.live, ink: .white) {
                        command.answer(card, allow: true)
                    }
                }
                if card.deny != nil {
                    CommandButton(title: "Deny", id: "command-deny") { command.answer(card, allow: false) }
                }
            }
        } else if !card.options.isEmpty {
            VStack(spacing: 8) {
                ForEach(Array(card.options.prefix(4).enumerated()), id: \.offset) { index, option in
                    CommandButton(title: option.text, id: "command-option-\(index)") { command.press(option, card) }
                }
            }
        } else {
            CommandButton(title: "Open its chat", id: "command-open") {
                command.open(card)
            }
        }
    }
}

/// An answer by voice on its way: what goes, the time left to cancel, and Cancel.
struct CommandPendingView: View {
    let command: CommandMode
    let pending: CommandMode.PendingAnswer

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("\(pending.allow ? "Allowing" : "Denying") for \(pending.card.title)")
                    .font(.subheadline.weight(.semibold))
                Spacer()
                Text(pending.reading ? "Reading back" : String(format: "%.0f s", pending.left.rounded(.up)))
                    .font(Quiet.Fonts.time)
                    .foregroundStyle(Quiet.muted)
                    .monospacedDigit()
                CommandLink(title: "Cancel", id: "command-cancel", weight: .semibold) { command.cancel() }
            }
            ProgressView(value: pending.total > 0 ? pending.left / pending.total : 0)
                .tint(pending.allow ? Quiet.live : Quiet.alarm)
        }
        .padding(12)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("command-pending")
    }
}

/// An agent's chat, opened from command mode: its history, live progress,
/// and composer. The line keeps listening, and the Master is told which
/// agent the owner looks at.
struct CommandAgentSheet: View {
    @Environment(AppModel.self) private var model
    let command: CommandMode
    let topic: String

    var body: some View {
        NavigationStack {
            ChatView(topic: topic).id(topic)
                .toolbar {
                    ToolbarItem(placement: .topBarTrailing) {
                        CommandLink(title: "Done", id: "command-sheet-done", weight: .semibold) { command.look(at: nil) }
                    }
                }
        }
        .presentationDragIndicator(.visible)
    }
}

extension CommandMode.LookingAt: Identifiable {
    var id: String { topic }
}
