import VendettaKit
import SwiftUI

/// What a card asks of the screen: to confirm a stop or a resume.
struct CardActions {
    var stop: (Topic) -> Void
    var resume: (HistoryEntry) -> Void
}

/// One of a plugin's buttons on a card (an `agent` node's `actions`).
struct CardAction: Equatable {
    /// Its place in the node's `actions`, which a plugin call names.
    var item: Int
    var label: String
    var symbol: String?
    var on: UiOn
    /// Its accessible name, the agent's title in place of `{title}`.
    var aria: String?
}

// MARK: The card

/// One agent: its state, title, and time since it changed; what it asks,
/// does, or last said; its project, provider, todo progress, team, and the
/// schedule that started it. With `answers`, it answers questions and
/// permission dialogs in place. A plugin's `actions` sit in its menu, the
/// first also on a manager's team badge.
struct DashboardCardView: View {
    @Environment(AppModel.self) private var model
    var agent: WireOverviewAgent
    var answers: Bool
    var pluginActions: [CardAction] = []
    var now: Date
    var actions: CardActions
    var perform: (CardAction) -> Void = { _ in }
    /// Now, ticking while its agent is stopping, so its menu's Stop counts.
    @State private var stopNow = Date()
    /// A Restart the worker refused as busy, asking to force it.
    @State private var restartAsking: String?

    private var ended: Bool { agent.state == .exited }

    var body: some View {
        let chat = agent.topic.flatMap { model.listing.topics[$0] }
        let answer = answers ? model.cardAnswer(agent) : nil
        let team = pluginActions.first
        CardBody(
            agent: agent, ended: ended, now: now,
            color: model.projectColor(agent.project),
            badge: TeamBadge.of(agent.topic, in: model.listing.topics),
            answer: answers ? AnswerShown(answer) : nil,
            error: model.answerErrors[agent.cardKey],
            restarting: ended && model.resumingConversations.contains(agent.conversation_key),
            answerWith: { button, message in Task { await model.answer(agent.cardKey, button, on: message) } },
            team: team.map { action in (action.aria.map { $0.replacingOccurrences(of: "{title}", with: agent.title) } ?? action.label) },
            showTeam: { if let team { perform(team) } }
        )
        .equatable()
        .contentShape(Rectangle())
        .onTapGesture { open(chat: chat) }
        .contextMenu { menu(chat: chat) }
        .modifier(StopTicker(stoppingMs: chat?.stoppingMs, now: $stopNow))
        .modifier(RestartConfirmation(topic: $restartAsking))
        .accessibilityIdentifier("card-\(agent.cardKey)")
    }

    /// Opens its chat; an ended one without a chat here asks to resume.
    private func open(chat: Topic?) {
        Haptics.select()
        if let chat {
            model.push(.topic(chat.id))
        } else if let entry = model.endedEntry(agent) {
            actions.resume(entry)
        }
    }

    @ViewBuilder private func menu(chat: Topic?) -> some View {
        if let chat {
            Button { model.push(.topic(chat.id)) } label: { Label("Open", systemImage: "bubble.left") }
        }
        ForEach(pluginActions, id: \.item) { action in
            Button { perform(action) } label: { Label(action.label, systemImage: UiSymbol.system(action.symbol)) }
        }
        if ended, let entry = model.endedEntry(agent) {
            Button { actions.resume(entry) } label: { Label("Resume", systemImage: "arrow.clockwise") }
        } else if let chat, chat.state != .exited {
            if chat.access.manages && !chat.starting && model.unreachableWorker(chat) == nil {
                Button { requestRestart(chat.id, asking: $restartAsking, model: model) } label: {
                    Label(ChatAction.restart.title, systemImage: ChatAction.restart.symbol)
                }
                .disabled(model.restarting.contains(chat.id))
            }
            let control = stopControl(chat, now: stopNow)
            Button(role: control.destructive || control.phase == "stop" ? .destructive : nil) { actions.stop(chat) } label: {
                control.phase == "stop"
                    ? Label(StopWording(chat).verb, systemImage: "stop.circle") : Label(control.label, systemImage: StopControlSymbol.of(control))
            }
            .disabled(control.action == nil)
        }
        if !agent.project.isEmpty {
            ProjectColorMenu(project: agent.project)
        }
    }
}

/// What a needs-you card offers, as plain values its body compares.
enum AnswerShown: Equatable {
    case options(message: Message, options: [QuestionCard.Option])
    case approval(message: Message, allow: Choice, deny: Choice)
    case open

    init(_ answer: CardAnswer?) {
        switch answer {
        case .options(let message, _, let options): self = .options(message: message, options: options)
        case .approval(let message, let allow, let deny): self = .approval(message: message, allow: allow, deny: deny)
        case nil: self = .open
        }
    }
}

/// The card as values, redrawn only when one of them changes.
struct CardBody: View, Equatable {
    var agent: WireOverviewAgent
    var ended: Bool
    var now: Date
    var color: UInt32?
    var badge: TeamBadge?
    var answer: AnswerShown?
    var error: String?
    var restarting: Bool
    var answerWith: (Choice, Message) -> Void
    /// The plugin's first action's accessible name, which a manager's team badge runs.
    var team: String?
    /// Runs it: the dashboard's narrows the page to this manager's team.
    var showTeam: () -> Void = {}

    static func == (a: CardBody, b: CardBody) -> Bool {
        a.agent == b.agent && a.ended == b.ended && a.ago == b.ago && a.color == b.color && a.badge == b.badge
            && a.answer == b.answer && a.error == b.error && a.restarting == b.restarting && a.team == b.team
    }

    private var ago: String { Overview.ago(agent.updated_ms, now: now) }
    private var state: AgentState { restarting ? .starting : AgentState(agent.state) }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .center, spacing: 8) {
                StateGlyph(state: state, size: 10)
                Text(agent.title)
                    .font(Quiet.Fonts.rowTitle).foregroundStyle(ended ? Quiet.muted : Quiet.ink)
                    .lineLimit(1)
                Spacer(minLength: 8)
                Text(ago).font(Quiet.Fonts.time).foregroundStyle(Quiet.faint)
            }
            if !ended {
                line
                meta
            }
            if let answer { answerRow(answer) }
            if let error {
                Text(error).font(Quiet.Fonts.meta).foregroundStyle(Quiet.alarm)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Quiet.paper, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous)
                .strokeBorder(Quiet.rule2, lineWidth: 1))
        .opacity(ended ? 0.7 : 1)
    }

    @ViewBuilder private var line: some View {
        switch agent.state {
        case .question:
            kicked("Question", tone: Quiet.ask, mono: false)
        case .approval:
            kicked("Approval", tone: Quiet.alarm, mono: true)
        case .teamWorking:
            kicked(AgentState.teamWorking.label, tone: Quiet.live, mono: false, text: agent.cardLine)
        case .limited:
            // The worker's detail says it and when it resets.
            Text(agent.detail.isEmpty ? AgentState.limited.label : agent.detail)
                .font(Quiet.Fonts.rowSecondary)
                .foregroundStyle(Quiet.limit)
                .lineLimit(1)
        default:
            let text = agent.cardLine
            if !text.isEmpty {
                Text(text)
                    .font(agent.cardLineIsCall ? Quiet.Fonts.time : Quiet.Fonts.rowSecondary)
                    .foregroundStyle(Quiet.ink2)
                    .lineLimit(agent.state == .idle ? 2 : 1)
            }
        }
    }

    private func kicked(_ kicker: String, tone: Color, mono: Bool, text: String? = nil) -> some View {
        (Text(kicker + "  ").font(Quiet.Fonts.kicker).foregroundStyle(tone)
            + Text(text ?? agent.detail).font(mono ? Quiet.Fonts.time : Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.ink2))
            .lineLimit(2)
    }

    /// Its parts wrap to a second line in a narrow column, each kept whole.
    private var meta: some View {
        FlowLayout(spacing: 6) {
            HStack(spacing: 6) {
                if !agent.project.isEmpty {
                    RoundedRectangle(cornerRadius: 2, style: .continuous)
                        .fill(color.map(Quiet.project) ?? Quiet.rule2)
                        .frame(width: 8, height: 8)
                    Text(agent.project).lineLimit(1)
                }
                ProviderIcon(provider: agent.provider)
            }
            if let todo = agent.todo, todo.total > 0 {
                TodoBar(done: Int(todo.done), total: Int(todo.total)).fixedSize()
            }
            if let badge {
                if case .manages = badge, let team {
                    Button(action: showTeam) {
                        HStack(spacing: 3) {
                            Text(badge.text).lineLimit(1)
                            Image(systemName: "line.3.horizontal.decrease").imageScale(.small)
                        }
                        .padding(.horizontal, 5).padding(.vertical, 1)
                        .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(Quiet.rule2))
                        .contentShape(Rectangle())
                        .fixedSize()
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("\(badge.text). \(team)")
                    .accessibilityIdentifier("show-team-\(agent.cardKey)")
                } else {
                    Text(badge.text).lineLimit(1)
                }
            }
            if let schedule = agent.schedule {
                HStack(spacing: 3) {
                    Image(systemName: "timer").imageScale(.small)
                    Text(schedule).lineLimit(1)
                }
                .fixedSize()
            }
        }
        .font(Quiet.Fonts.meta)
        .foregroundStyle(Quiet.muted)
    }

    @ViewBuilder private func answerRow(_ answer: AnswerShown) -> some View {
        switch answer {
        case .options(let message, let options):
            FlowLayout(spacing: 6) {
                ForEach(Array(options.enumerated()), id: \.element.id) { index, option in
                    let filled = index == 0 && option.recommended
                    choice(option.label, filled: filled, id: "answer-\(agent.cardKey)-\(option.number)") {
                        answerWith(option.button, message)
                    }
                }
            }
        case .approval(let message, let allow, let deny):
            HStack(spacing: 6) {
                choice("Approve", filled: true, id: "approve-\(agent.cardKey)") { answerWith(allow, message) }
                choice("Deny", filled: false, id: "deny-\(agent.cardKey)") { answerWith(deny, message) }
            }
        case .open:
            Text("Open")
                .font(Quiet.Fonts.chip).foregroundStyle(Quiet.ink2)
                .padding(.horizontal, 10).frame(minHeight: 28)
                .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous).strokeBorder(Quiet.rule2))
                .accessibilityAddTraits(.isButton)
                .accessibilityIdentifier("open-\(agent.cardKey)")
        }
    }

    private func choice(_ label: String, filled: Bool, id: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(label)
                .font(Quiet.Fonts.chip)
                .lineLimit(1)
                .padding(.horizontal, 10)
                .frame(minHeight: 28)
                .foregroundStyle(filled ? Quiet.paper : Quiet.ink)
                .background(filled ? Quiet.ink : Color.clear, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
                        .strokeBorder(filled ? Color.clear : Quiet.rule2))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(id)
    }
}

/// How far an agent is through its todo list: a thin bar and `done/total`.
struct TodoBar: View {
    var done: Int
    var total: Int

    var body: some View {
        let fraction = total > 0 ? min(1, CGFloat(done) / CGFloat(total)) : 0
        HStack(spacing: 4) {
            Capsule().fill(Quiet.rule2)
                .frame(width: 28, height: 3)
                .overlay(alignment: .leading) {
                    Capsule().fill(Quiet.ink2).frame(width: 28 * fraction, height: 3)
                        .animation(.easeOut(duration: 0.4), value: fraction)
                }
            Text("\(done)/\(total)").font(Quiet.Fonts.time).monospacedDigit()
                .contentTransition(.numericText())
                .animation(.easeOut(duration: 0.2), value: done)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(done) of \(total) done")
    }
}

/// Views in rows, wrapping to the next row where one would not fit.
struct FlowLayout: Layout {
    var spacing: CGFloat = 6

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .infinity
        var x: CGFloat = 0, y: CGFloat = 0, row: CGFloat = 0, widest: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(ProposedViewSize(width: width, height: nil))
            if x > 0 && x + size.width > width {
                y += row + spacing
                x = 0
                row = 0
            }
            x += size.width + spacing
            row = max(row, size.height)
            widest = max(widest, x - spacing)
        }
        return CGSize(width: min(widest, width), height: y + row)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX, y = bounds.minY, row: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(ProposedViewSize(width: bounds.width, height: nil))
            if x > bounds.minX && x + size.width > bounds.maxX {
                y += row + spacing
                x = bounds.minX
                row = 0
            }
            view.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(width: min(size.width, bounds.width), height: size.height))
            x += size.width + spacing
            row = max(row, size.height)
        }
    }
}

extension AnyTransition {
    /// A new card fades in from 8 points up; one gone fades out, a little smaller.
    static var dashboardCard: AnyTransition {
        .asymmetric(
            insertion: .opacity.combined(with: .offset(y: -8)).animation(.easeOut(duration: 0.25)),
            removal: .opacity.combined(with: .scale(scale: 0.97)).animation(.easeOut(duration: 0.2)))
    }
}

struct FilterChip: View {
    var label: String
    var color: UInt32?
    var on: Bool
    var square = false
    var action: () -> Void

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
        Button {
            Haptics.select()
            action()
        } label: {
            HStack(spacing: 5) {
                if square {
                    RoundedRectangle(cornerRadius: 2, style: .continuous)
                        .fill(color.map(Quiet.project) ?? Quiet.rule2)
                        .frame(width: 8, height: 8)
                }
                Text(label).lineLimit(1)
            }
            .font(Quiet.Fonts.chip)
            .padding(.horizontal, 9)
            .frame(minHeight: 28)
            .foregroundStyle(on ? Quiet.ink : Quiet.ink2)
            .background(on ? Quiet.paper3 : Color.clear, in: shape)
            .overlay(shape.strokeBorder(on ? Color.clear : Quiet.rule2, lineWidth: 1))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .fixedSize()
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier("filter-\(label)")
    }
}

