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
        .padding(.horizontal, Quiet.Metrics.side)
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
            CommandButton(title: "End", id: "command-end", tone: Quiet.alarm, ink: Quiet.onTone) { model.leaveCommand() }
        }
        .padding(.top, 12)
    }
}

/// A small text button.
struct CommandLink: View {
    let title: String
    let id: String
    var weight: Font.Weight = .regular
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .secondFont(weight)
                .foregroundStyle(Quiet.ink)
                .frame(minWidth: 44, minHeight: 44)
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
    /// Drawn as an answer that is not the first: a hairline on the page.
    var outlined = false
    let action: () -> Void

    var body: some View {
        Button {
            Haptics.select()
            action()
        } label: {
            Text(title)
                .font(Quiet.Fonts.heading)
                // Side by side they keep one line, and leave the words above them room, in large letters.
                .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                .foregroundStyle(ink)
                .frame(maxWidth: .infinity, minHeight: 56)
                .background(outlined ? Quiet.paper : tone, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(outlined ? Quiet.rule2 : .clear))
                .contentShape(Rectangle())
        }
        .buttonStyle(AnswerButtonStyle())
        .accessibilityIdentifier(id)
    }
}

/// The call: the Master's last line, huge, and under it the agents it named.
struct CommandCallView: View {
    @Environment(AppModel.self) private var model
    let command: CommandMode

    var body: some View {
        let reply = command.reply
        VStack(alignment: .leading, spacing: 12) {
            Spacer(minLength: 0)
            if let reply {
                Text(reply.text.isEmpty ? "The Master named these agents." : reply.text)
                    .largeWords(26)
                    .foregroundStyle(Quiet.ink)
                    .lineLimit(8)
                    .minimumScaleFactor(0.6)
                    .accessibilityIdentifier("command-reply")
                Text("Master · \(Date(timeIntervalSince1970: Double(reply.ts) / 1000).formatted(date: .omitted, time: .shortened))")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
            } else {
                Text("Say what you need. The Master answers aloud and tells you what your agents do.")
                    .largeWords(22)
                    .foregroundStyle(Quiet.ink2)
                    .accessibilityIdentifier("command-empty")
            }
            Spacer(minLength: 0)
            if let reply, !reply.rows.isEmpty {
                VStack(spacing: 0) {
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
        let state = model.listing.topics[row.topic].map { model.headState($0) } ?? .unknown
        Button {
            Haptics.select()
            command.look(at: .init(topic: row.topic))
        } label: {
            AgentRow(topic: model.listing.topics[row.topic], title: model.listing.displayName(row.topic), state: state) {
                RowChevron()
            } detail: {
                Text(state.label).foregroundStyle(Quiet.toneInk(state))
            }
            .padding(.vertical, Quiet.Metrics.rowPad)
            .rowRule()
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
                Text("Listening").secondFont(.semibold)
                if !words.isEmpty {
                    Text("“\(words)”").secondFont().foregroundStyle(Quiet.ink2).lineLimit(1).truncationMode(.head)
                }
            case .thinking(let since):
                ProgressView().controlSize(.small)
                Text("Thinking").secondFont(.semibold)
                if let since {
                    Text(since, style: .timer).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).monospacedDigit()
                }
                Spacer(minLength: 4)
                CommandLink(title: "Stop", id: "command-stop", weight: .semibold) { command.stopMaster() }
            case .speaking(let text):
                Image(systemName: "waveform").foregroundStyle(Quiet.live)
                Text("Speaking").secondFont(.semibold)
                Text(text).secondFont().foregroundStyle(Quiet.ink2).lineLimit(1)
            case .muted(let waiting):
                Image(systemName: "mic.slash.fill").foregroundStyle(Quiet.muted)
                Text("Muted").secondFont(.semibold).foregroundStyle(Quiet.muted)
                Text(waiting == 0 ? "nothing is heard or sent" : "\(waiting) waiting").secondFont().foregroundStyle(Quiet.muted)
            case .paused:
                Image(systemName: "mic.slash").foregroundStyle(Quiet.alarm)
                Text("Microphone off").secondFont(.semibold)
            case .needsYou:
                StateGlyph(state: .approval, size: 14)
                Text("The Master needs you in its chat").secondFont(.semibold)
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
    /// The words' height, and the room they have.
    @State private var height: CGFloat = 0
    @State private var room: CGFloat = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            // The two links beneath what it is, where large text leaves no room beside it.
            AdaptiveStack(spacing: 8) {
                HStack {
                    StateGlyph(state: card.kind == .approval ? .approval : .question, size: 14)
                    Text(card.kind == .approval ? "Approval" : "Question")
                        .secondFont(.semibold)
                        .foregroundStyle(card.kind == .approval ? Quiet.alarmInk : Quiet.askInk)
                    if more > 0 {
                        Text("· \(more) more waiting").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                    }
                }
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: 16) {
                    CommandLink(title: "Open", id: "command-open-card") { command.open(card) }
                    CommandLink(title: "Back to call", id: "command-later") { command.setCardsAside() }
                }
            }
            .dynamicTypeSize(...DynamicTypeSize.accessibility1)
            // All of what it asks: words taller than the room scroll.
            ScrollView {
                words
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
                    .frame(minHeight: room)
            }
            // Words that fit leave a swipe down to the screen, which it closes.
            .scrollDisabled(height <= room)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { room = $0 }
            .accessibilityIdentifier("command-words")
            .id(card.message)
            if let pending = command.pending {
                CommandPendingView(command: command, pending: pending)
            }
            AnswerGuard(request: card.message) { answers }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(card.headline)
                .largeWords(26)
                .foregroundStyle(Quiet.ink)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("command-card")
            if let call = card.call {
                CallMaker(card: call)
                ApprovalCall(card: call)
                if let partial = call.partial { ApprovalNote(text: partial.note, tone: Quiet.askInk) }
            }
            if let hint = card.sayHint(alone: command.cards.filter { $0.kind == .approval }.count < 2) {
                Text(hint)
                    .secondFont()
                    .foregroundStyle(Quiet.muted)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var answers: some View {
        if card.kind == .approval {
            HStack(spacing: 8) {
                if card.allow != nil {
                    CommandButton(title: "Allow once", id: "command-allow", tone: Quiet.ink, ink: Quiet.paper) {
                        command.answer(card, allow: true)
                    }
                } else {
                    CommandButton(title: "Open", id: "command-open", tone: Quiet.ink, ink: Quiet.paper) { command.open(card) }
                }
                if card.deny != nil {
                    CommandButton(title: "Deny", id: "command-deny", outlined: true) { command.answer(card, allow: false) }
                }
            }
        } else if !card.options.isEmpty {
            VStack(spacing: 8) {
                ForEach(Array(card.options.prefix(4).enumerated()), id: \.offset) { index, option in
                    CommandButton(
                        title: option.text, id: "command-option-\(index)", tone: Quiet.ink, ink: index == 0 ? Quiet.paper : Quiet.ink, outlined: index > 0
                    ) { command.press(option, card) }
                }
            }
        } else {
            CommandButton(title: "Open its chat", id: "command-open") {
                command.open(card)
            }
        }
    }
}

extension PriorityCard {
    /// What can be said to it: the answers whose buttons it has, by its agent's name unless it `alone` waits for one.
    /// Nil where another approval of its chat waits, which no word tells apart.
    func sayHint(alone: Bool) -> String? {
        if beside { return nil }
        guard kind == .approval else { return options.isEmpty ? "Say what to tell it, or open its chat." : "Say what to tell it." }
        let named = alone ? "" : " with its name"
        return switch (allow != nil, deny != nil) {
        case (true, true): "Say allow or deny\(named)."
        case (false, true): "Say deny\(named), or open its chat."
        case (true, false): "Say allow\(named), or open its chat."
        case (false, false): "Open its chat to answer."
        }
    }
}

/// An answer by voice on its way: what goes, the time left to cancel, and Cancel.
struct CommandPendingView: View {
    let command: CommandMode
    let pending: PendingAnswer

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("\(pending.allow ? "Allowing" : "Denying") for \(pending.card.who)")
                    .secondFont(.semibold)
                Spacer()
                Text(pending.reading ? "Reading back" : String(format: "%.0f s", (pending.leftMs / 1000).rounded(.up)))
                    .font(Quiet.Fonts.time)
                    .foregroundStyle(Quiet.muted)
                    .monospacedDigit()
                CommandLink(title: "Cancel", id: "command-cancel", weight: .semibold) { command.cancel() }
            }
            ProgressView(value: pending.totalMs > 0 ? pending.leftMs / pending.totalMs : 0)
                .tint(pending.allow ? Quiet.live : Quiet.alarm)
        }
        .padding(12)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Quiet.rule))
        .accessibilityElement(children: .contain)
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
                // What an answer by voice will do, and its Cancel, always show.
                .overlay(alignment: .top) {
                    if let pending = command.pending {
                        CommandPendingView(command: command, pending: pending)
                            .shadow(color: .black.opacity(0.15), radius: 12, y: 6)
                            .padding(.horizontal, Quiet.Metrics.side)
                            .padding(.top, 8)
                            .transition(.opacity)
                    }
                }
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
