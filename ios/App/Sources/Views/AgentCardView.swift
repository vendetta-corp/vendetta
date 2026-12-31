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
    var ask: UiAsk? = nil
    /// Its accessible name, the agent's title in place of `{title}`.
    var aria: String?
}

/// The agent's newest completed reply text from chat history, falling back to `overview`'s `peek`.
@MainActor
private func latestFullReply(_ feed: ChatFeed?, agent: WireOverviewAgent) -> (text: String, fromMessagesOrPeek: Bool) {
    if let reply = feed?.lastReply { return (reply, true) }
    if let peek = agent.peek?.last(where: { !$0.owner && !$0.response && !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) {
        return (peek.text.trimmingCharacters(in: .whitespacesAndNewlines), true)
    }
    return (agent.cardLine, false)
}

// MARK: The card

/// One agent: its state, title, and time since it changed; what it asks,
/// does, or last said; where it runs, its todo progress, its team or
/// subagents, and the schedule that started it. With `answers`, it answers
/// questions and permission dialogs in place. A plugin's `actions` sit in its
/// menu, the first also on a manager's team.
struct DashboardCardView: View {
    @Environment(AppModel.self) private var model
    var agent: WireOverviewAgent
    var answers: Bool
    var pluginActions: [CardAction] = []
    var now: Date
    var actions: CardActions
    var perform: (CardAction) -> Void = { _ in }
    @State private var replyExpanded = false
    @State private var replying = false
    @State private var replyDraft = ""
    @State private var confirmDelete = false
    /// The chat menu's choice, carried out as a chat row's is.
    @State private var request: ChatActionRequest?

    private var ended: Bool { agent.state == .exited }

    var body: some View {
        let chat = agent.topic.flatMap { model.listing.topics[$0] }
        let answer = answers ? model.cardAnswer(agent) : nil
        let team = pluginActions.first
        let pinned = agent.topic.map { model.pins.pinned(agent: $0) } ?? false
        let muted = chat?.muted == true || agent.muted == true
        let feed = chat.map { model.feed($0.id) }
        let away = feed?.look.state == .unknown
        let replyInfo = away || ![WireTopicState.question, .approval, .limited, .running, .starting].contains(agent.state)
            ? latestFullReply(agent.topic.map { model.feed($0) }, agent: agent) : (text: "", fromMessagesOrPeek: false)
        let deletion = chat.map { AgentDeletion.chat($0.id, title: agent.title) } ?? model.endedEntry(agent).map(AgentDeletion.init)
        CardBody(
            agent: agent, ended: ended, now: now,
            active: chat.map { model.listing.lastActive($0) } ?? agent.updated_ms,
            place: feed?.place ?? PlacePart.of(sandbox: agent.sandbox, project: agent.project, shared: agent.shared),
            words: feed?.cardWords ?? RowWords(), request: feed?.asking,
            doing: feed?.strip.flatMap { $0.state == .running && $0.text != AgentState.running.label ? $0.text : nil },
            picture: chat?.picture,
            unread: feed.flatMap { $0.look.unread ? $0.look.count ?? "1" : nil },
            answer: answers ? AnswerShown(answer) : nil,
            error: model.answerErrors[agent.cardKey],
            restarting: ended && model.resumingConversations.contains(agent.conversation_key),
            away: away,
            teamWorks: feed?.look.team == true,
            pinned: pinned,
            muted: muted,
            fullReply: replyInfo.text,
            hasReplyPeek: replyInfo.fromMessagesOrPeek,
            replyExpanded: replyExpanded,
            onToggleReply: { withAnimation(.quietMotion) { replyExpanded.toggle() } },
            answerWith: { button, message in Task { await model.answer(agent.cardKey, button, on: message) } },
            team: team.map { action in (action.aria.map { $0.replacingOccurrences(of: "{title}", with: agent.title) } ?? action.label) },
            showTeam: { if let team { perform(team) } }
        )
        .equatable()
        .contentShape(Rectangle())
        .onTapGesture { open(chat: chat) }
        .contextMenu { menu(chat: chat, canExpand: replyInfo.fromMessagesOrPeek || replyInfo.text.count > 80 || replyInfo.text.contains("\n"), deletion: deletion) }
        .modifier(CardChatActions(chat: chat, title: agent.title, stop: actions.stop, request: $request))
        .modifier(AsksWords(title: "Reply to \(agent.title)", form: "reply \(agent.cardKey)", start: "", text: $replyDraft, isPresented: $replying) {
            TextField("Message", text: $replyDraft)
            Button("Send") {
                let text = replyDraft.trimmingCharacters(in: .whitespacesAndNewlines)
                if !text.isEmpty, let topic = chat?.id {
                    model.send(text: text, topic: topic)
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: {})
        .confirmationDialog(
            deletion.map { AgentDeletion.question([$0]) } ?? "",
            isPresented: $confirmDelete,
            titleVisibility: .visible
        ) {
            if let deletion {
                Button("Delete", role: .destructive) { Task { await model.delete([deletion]) } }
            }
        } message: {
            if let deletion { Text(AgentDeletion.message([deletion])) }
        }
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

    /// The card's own items, then its chat's menu as the kit gives a chat row's, then its project's: as web's card.
    @ViewBuilder private func menu(chat: Topic?, canExpand: Bool, deletion: AgentDeletion?) -> some View {
        if let chat {
            Button { model.push(.topic(chat.id)) } label: { Label(ChatAction.open.title, systemImage: ChatAction.open.symbol) }
            let state = model.headState(chat)
            // Nothing reaches one out of reach.
            if chat.state != .exited && chat.access.drives && state != .unknown {
                Button { replying = true } label: { Label("Reply…", systemImage: "arrowshape.turn.up.left") }
            }
            // Its turn, interrupted from the card: a card's own item, as the chat row's menu has none.
            if state == .running && chat.access.drives {
                Button { Task { await model.interrupt(topic: chat.id) } } label: {
                    Label(ChatAction.interrupt.title, systemImage: ChatAction.interrupt.symbol)
                }
                .disabled(model.interrupting.contains(chat.id))
            }
        }
        if canExpand {
            Button { withAnimation(.quietMotion) { replyExpanded.toggle() } } label: {
                Label(replyExpanded ? "Hide full reply" : "Read latest reply", systemImage: replyExpanded ? "chevron.up" : "text.alignleft")
            }
        }
        if ended, let entry = model.endedEntry(agent) {
            Button { actions.resume(entry) } label: { Label("Resume", systemImage: "arrow.clockwise") }
        }
        ForEach(pluginActions, id: \.item) { action in
            Button { perform(action) } label: { Label(action.label, systemImage: UiSymbol.system(action.symbol)) }
        }
        if let chat {
            let menu = model.feed(chat.id).menu
            Divider()
            ChatMenuSections(
                topic: chat, sections: menu.sections(under: nil), stopShown: menu.stop, under: nil, row: true,
                perform: { request = ChatActionRequest(action: $0) })
        }
        if !agent.project.isEmpty {
            Divider()
            // Its chat's own project: another person's may bear the name of one's own.
            let project = chat?.group.flatMap { model.listing.groups[$0]?.title }
                ?? ProjectGroup.title(agent.project, sharedBy: agent.shared?.by)
            Button { model.show(.project(project)) } label: { Label("Open project", systemImage: "folder") }
            if model.startsAgents(in: project) {
                Button { model.newAgentAsk = NewAgentAsk(project: project, draft: nil) } label: {
                    Label("New agent in \(project)", systemImage: "plus")
                }
            }
            if let target = model.colorTarget(project, group: model.projectGroup(project)?.id) {
                ProjectColorMenu(project: target.project, person: target.person)
            }
        }
        // A chat's own menu deletes it; an ended conversation without one here asks here.
        if chat == nil, let deletion {
            Divider()
            Button(role: .destructive) { confirmDelete = true } label: { Label("Delete…", systemImage: "trash") }
        }
    }
}

/// A card's chat actions, carried out as a chat row's, when it has a chat here.
private struct CardChatActions: ViewModifier {
    var chat: Topic?
    var title: String
    var stop: (Topic) -> Void
    @Binding var request: ChatActionRequest?

    func body(content: Content) -> some View {
        if let chat {
            content.modifier(ChatActions(topic: chat, title: title, stop: stop, placement: .requests, request: $request))
        } else {
            content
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

    /// The message it answers.
    var message: String? {
        switch self {
        case .options(let message, _), .approval(let message, _, _): message.id
        case .open: nil
        }
    }

    var asksApproval: Bool { if case .approval = self { true } else { false } }

    /// What its buttons are held as: Allow comes to stand where "Show all" stood, so it is another request's.
    func asked(_ fold: AskFold) -> String? { message.map { asksApproval && fold.cut == true ? $0 + " cut" : $0 } }
}

/// Answers of one request, its `message`: a press begun on them never lands on the next one's. They take a press
/// only once they stood still for a moment, since they were drawn, their request changed, or they moved in their
/// list: a card that slides under the finger is not the one the owner read.
struct AnswerGuard<Answers: View>: View {
    var request: String?
    var answers: Answers
    @Environment(\.cardsTop) private var top
    @Environment(\.answerStands) private var stands
    @Environment(\.chatRowID) private var row
    /// Where they stand in their list, whatever it is scrolled to.
    @State private var place: CGFloat?
    /// What stood long enough to take a press.
    @State private var ready: Stand?

    init(request: String?, @ViewBuilder answers: () -> Answers) {
        self.request = request
        self.answers = answers()
    }

    var body: some View {
        let stand = request.flatMap { request in place.map { Stand(request: request, place: $0 + top) } }
        let held = request != nil && (stand == nil || !stood(stand))
        answers
            .id(request)
            .disabled(held)
            // A press on them now is nobody's: not the card's under them, either.
            .overlay { if held { Color.clear.contentShape(Rectangle()).padding(.top, -4).padding(.bottom, -12).onTapGesture {} } }
            .onGeometryChange(for: CGFloat.self) { $0.frame(in: .named(CardSpace.name)).minY.rounded() } action: { place = $0 }
            .task(id: stand) {
                // Asking nothing now, they wait again once they ask, wherever that is.
                guard stand != nil || request == nil, stand == nil || !stood(stand) else { return }
                keep(nil)
                guard let stand else { return }
                try? await Task.sleep(for: .milliseconds(Kit.constants.answerGuardMs))
                if !Task.isCancelled { keep(stand) }
            }
    }

    private func keep(_ stand: Stand?) {
        ready = stand
        if let row { stands?.ready[row] = stand }
    }

    private func stood(_ stand: Stand?) -> Bool {
        ready == stand || stand != nil && row.flatMap { stands?.ready[$0] } == stand
    }
}

extension AnswerGuard {
    typealias Stand = AnswerStands.Stand
}

/// The answers that stood long enough in a list that draws its rows again as they scroll back.
@MainActor final class AnswerStands {
    struct Stand: Equatable {
        var request: String
        var place: CGFloat
    }

    /// By row, the last alone: a request that comes back to its row waits again.
    var ready: [String: Stand] = [:]
}

private struct AnswerStandsKey: EnvironmentKey { static let defaultValue: AnswerStands? = nil }
extension EnvironmentValues {
    var answerStands: AnswerStands? {
        get { self[AnswerStandsKey.self] }
        set { self[AnswerStandsKey.self] = newValue }
    }
}

/// A list of cards, by whose content they tell that they moved; its scrolling moves none.
enum CardSpace { static let name = "cards" }

private struct CardsTopKey: EnvironmentKey { static let defaultValue: CGFloat = 0 }
extension EnvironmentValues {
    /// Where the scrolling list of cards begins on the screen: what comes or goes above it moves them all.
    var cardsTop: CGFloat {
        get { self[CardsTopKey.self] }
        set { self[CardsTopKey.self] = newValue }
    }
}

/// On the scrolling list whose content is the `CardSpace`.
struct CardsScroll: ViewModifier {
    @State private var top: CGFloat = 0

    func body(content: Content) -> some View {
        content.environment(\.cardsTop, top)
            .onGeometryChange(for: CGFloat.self) { $0.frame(in: .global).minY.rounded() } action: { top = $0 }
    }
}

/// An answer's button: held or not it looks the same, so a list that moves never blinks.
struct AnswerButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.opacity(configuration.isPressed ? 0.7 : 1)
    }
}

/// How much of what an agent waits for its card shows: four lines, until it is opened.
struct AskFold: Equatable {
    static let lines = 4
    var open = false
    /// The heights of all of it and of its first lines, once measured.
    var whole: CGFloat = 0
    var first: CGFloat = 0

    /// Whether it has more than its first lines; nil until measured.
    var long: Bool? { whole > 0 && first > 0 ? whole > first + 1 : nil }
    /// Whether some of it is out of sight now.
    var cut: Bool? { long.map { $0 && !open } }
}

/// What an agent waits for: a long one is cut at four lines, and opens to all of it.
struct AskText: View {
    var text: String
    /// The message that asks it, where one does: opened, it stays so however many come to wait beside it.
    var request: String?
    @Binding var fold: AskFold
    /// Whether "Show all" stands among the answers, in place of the one it is needed for.
    var opensBelow = false
    /// How far beneath its words the link takes a tap.
    var linkBelow: CGFloat = 14

    var body: some View {
        VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
            line(fold.open ? nil : AskFold.lines)
                .background(alignment: .top) {
                    // Beside another view, as isim holds a background of one to the height it covers.
                    Color.clear
                    Group {
                        line(nil).onGeometryChange(for: CGFloat.self) { $0.size.height } action: { fold.whole = $0 }
                        line(AskFold.lines).onGeometryChange(for: CGFloat.self) { $0.size.height } action: { fold.first = $0 }
                    }
                    .hidden()
                    .accessibilityHidden(true)
                }
            if fold.long == true, fold.open || !opensBelow {
                Button {
                    withAnimation(.quietMotion) { fold.open.toggle() }
                } label: {
                    Text(fold.open ? "Show less" : "Show all")
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .tapHeight(below: linkBelow, sides: 8)
                }
                .buttonStyle(.plain)
            }
        }
        .onChange(of: request ?? text) { fold.open = false }
    }

    private func line(_ limit: Int?) -> some View {
        Text(text).secondLine(Quiet.ink).lineLimit(limit).fixedSize(horizontal: false, vertical: true)
    }
}

/// The card as values, redrawn only when one of them changes: the chat list's row opened up.
struct CardBody: View, Equatable {
    var agent: WireOverviewAgent
    var ended: Bool
    var now: Date
    /// When it was last active, as the chat list counts it.
    var active: Int64
    /// Where it runs and on what, its manager last.
    var place: [PlacePart]
    /// What waits on the owner, its team, its subagents.
    var words: RowWords
    /// The message that asks it, also where only its chat answers it.
    var request: String?
    /// Its plan's step or its call while it works, as its message box says it.
    var doing: String?
    var picture: ChatPicture?
    var unread: String?
    var answer: AnswerShown?
    var error: String?
    var restarting: Bool
    /// Its host, sandbox or share is out of reach: nobody knows what it does now.
    var away = false
    /// Its ring has the dot: its team works (`RowLook.team`).
    var teamWorks = false
    var pinned = false
    var muted = false
    var fullReply = ""
    var hasReplyPeek = false
    var replyExpanded = false
    var onToggleReply: () -> Void = {}
    var answerWith: (Choice, Message) -> Void
    /// The plugin's first action's accessible name, which a manager's team runs.
    var team: String?
    /// Runs it: the dashboard's narrows the page to this manager's team.
    var showTeam: () -> Void = {}
    @State private var ask = AskFold()
    @ScaledMetric(relativeTo: .callout) private var scale: CGFloat = 1
    @Environment(\.dynamicTypeSize) private var typeSize

    static func == (a: CardBody, b: CardBody) -> Bool {
        a.agent == b.agent && a.ended == b.ended && a.ago == b.ago && a.place == b.place && a.words == b.words && a.request == b.request
            && a.doing == b.doing && a.picture == b.picture && a.unread == b.unread
            && a.answer == b.answer && a.error == b.error && a.restarting == b.restarting && a.away == b.away && a.teamWorks == b.teamWorks && a.pinned == b.pinned
            && a.muted == b.muted && a.fullReply == b.fullReply && a.hasReplyPeek == b.hasReplyPeek
            && a.replyExpanded == b.replyExpanded && a.team == b.team
    }

    private var ago: String { Overview.ago(active, now: now) }
    private var asksApproval: Bool { answer?.asksApproval == true }
    private var state: AgentState { restarting ? .starting : away ? .unknown : AgentState(agent.state) }

    private var teamPresses: Bool { words.team != nil && team != nil }
    /// What a press on the team has beneath it: the card's lower margin, or what the answers leave free.
    private var margin: CGFloat { answer == nil && error == nil ? 12 : 6 }
    /// Whether the last reply has more to read than its lines show.
    private var readsMore: Bool {
        let line = agent.cardLine
        return replyExpanded || (!fullReply.isEmpty && fullReply != line) || line.count > 80 || line.contains("\n")
    }
    /// Whether the line over the foot ends in a link.
    private var linked: Bool {
        if ended || state == .running || state == .starting { return false }
        return state.waitsOnOwner ? ask.long == true && (ask.open || !asksApproval) : readsMore
    }
    /// A link takes its taps above its words where a team's press stands beneath it.
    private var linkBelow: CGFloat { teamPresses ? 0 : 14 }

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            StateGlyph(state: state, team: teamWorks, size: Quiet.Metrics.icon).frame(minHeight: 21 * min(scale, 2))
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                head
                if ended { if replyExpanded { reply.padding(.vertical, 4) } } else { line }
                // The link and the team each take a tap on 44 pt of their own.
                foot.padding(.top, linked && teamPresses ? 44 - 15 - margin - Quiet.Metrics.lineGap : 0)
                if let answer { AnswerGuard(request: answer.asked(ask)) { CardAnswers(answer: answer, key: agent.cardKey, fold: $ask, answerWith: answerWith) }.padding(.top, 7) }
                if let error {
                    Text(error).font(Quiet.Fonts.meta).foregroundStyle(Quiet.alarmInk)
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .chatCard(Quiet.paper, edge: Quiet.rule2)
        .opacity(ended ? 0.7 : 1)
    }

    private var head: some View {
        HStack(spacing: 6) {
            if let picture { TitlePicture(picture: picture, size: 20) }
            Text(agent.title)
                .font(state.waitsOnOwner || unread != nil ? Quiet.Fonts.rowTitleUnread : Quiet.Fonts.rowTitle)
                .foregroundStyle(ended ? Quiet.muted : Quiet.ink)
                .lineLimit(1)
            if pinned { PinnedMark() }
            if muted { MutedMark() }
            Spacer(minLength: 4)
            if let unread {
                Text(unread).font(Quiet.Fonts.count).foregroundStyle(muted ? Quiet.muted : Quiet.readyInk).fixedSize()
                    .accessibilityLabel("\(unread) unread")
            }
            Text(ago).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).lineLimit(1).fixedSize()
        }
    }

    /// What it asks, whole; what it is doing; or its last reply.
    @ViewBuilder private var line: some View {
        if state.waitsOnOwner {
            AskText(text: words.ask ?? agent.detail, request: request, fold: $ask, opensBelow: asksApproval, linkBelow: linkBelow)
        } else if state == .running || state == .starting {
            let text = doing ?? agent.detail
            if !text.isEmpty { Text(text).secondLine().lineLimit(1) }
        } else {
            let collapsed = agent.cardLine
            if replyExpanded && !fullReply.isEmpty {
                reply
            } else if !(collapsed.isEmpty && fullReply.isEmpty) {
                Text(collapsed.isEmpty ? fullReply : collapsed).secondLine().lineLimit(2)
            }
            if readsMore {
                toggle("Read more", "Show less", below: linkBelow, sides: 8)
                    // Clear of the links a whole reply may end in.
                    .padding(.top, replyExpanded && teamPresses ? 14 : 0)
            }
        }
    }

    private func toggle(_ closed: String, _ open: String, below: CGFloat, sides: CGFloat) -> some View {
        Button(action: onToggleReply) {
            Text(replyExpanded ? open : closed)
                .font(Quiet.Fonts.meta)
                .foregroundStyle(Quiet.muted)
                .tapHeight(below: below, sides: sides)
        }
        .buttonStyle(.plain)
    }

    /// The whole reply, drawn as its chat draws it.
    private var reply: some View {
        MarkdownView(text: fullReply)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("full-reply")
    }

    /// Where it runs, then who works with it and what started it; what doesn't fit beside takes a line of its own.
    private var foot: some View {
        let rereads = ended && hasReplyPeek && !fullReply.isEmpty
        return FlowLayout(spacing: 10, lineSpacing: rereads && teamPresses ? 28 : Quiet.Metrics.lineGap) {
            PlaceLine(parts: place, provider: agent.provider, without: [.manager])
            if let todo = agent.todo, todo.total > 0, !ended {
                TodoBar(done: Int(todo.done), total: Int(todo.total)).fixedSize()
            }
            if let members = words.team {
                if let team {
                    Button(action: showTeam) {
                        HStack(spacing: 4) {
                            Text(members.text).foregroundStyle(members.tone.ink)
                            Image(systemName: "line.3.horizontal.decrease").imageScale(.small).foregroundStyle(Quiet.faint)
                        }
                        .tapHeight(below: margin, sides: 5)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("\(members.text). \(team)")
                    .accessibilityIdentifier("show-team-\(agent.cardKey)")
                } else {
                    Text(members.text).foregroundStyle(members.tone.ink)
                }
            } else if let subagents = words.subagents {
                Text(subagents)
            }
            if !ended, let manager = place.first(where: { $0.kind == .manager }) {
                // In large letters it has a line of its own.
                if typeSize.isAccessibilitySize { Text(manager.text) } else { AtMost(width: 200) { Text(manager.text) } }
            }
            if let schedule = agent.schedule {
                HStack(spacing: 3) {
                    Image(systemName: "clock").imageScale(.small).accessibilityLabel("Started by the schedule")
                    Text(schedule)
                }
            }
            if rereads { toggle("Read latest reply", "Hide latest reply", below: margin, sides: 5) }
        }
        .font(Quiet.Fonts.time)
        .foregroundStyle(Quiet.muted)
        .lineLimit(1)
    }
}

/// What a request can be answered with, or that its chat is where.
struct CardAnswers: View {
    var answer: AnswerShown
    /// Whose card they are on, for its buttons' names.
    var key: String
    @Binding var fold: AskFold
    var answerWith: (Choice, Message) -> Void

    var body: some View {
        switch answer {
        case .options(let message, let options):
            FlowLayout(spacing: 6, lineSpacing: 16) {
                ForEach(Array(options.enumerated()), id: \.element.id) { index, option in
                    let filled = index == 0 && option.recommended
                    choice(option.label, filled: filled, id: "answer-\(key)-\(option.number)") {
                        answerWith(option.button, message)
                    }
                }
            }
        case .approval(let message, let allow, let deny):
            HStack(spacing: 6) {
                // Allow stands only beside all it allows.
                if fold.cut == true {
                    choice("Show all", filled: false, id: "show-all-\(key)") { withAnimation(.quietMotion) { fold.open = true } }
                } else {
                    choice(allow.text, filled: true, id: "approve-\(key)") { answerWith(allow, message) }
                        .disabled(fold.cut == nil)
                }
                choice(deny.text, filled: false, id: "deny-\(key)") { answerWith(deny, message) }
            }
        case .open:
            Text("Open")
                .font(Quiet.Fonts.chip).foregroundStyle(Quiet.ink2)
                .padding(.horizontal, 10).frame(minHeight: 28)
                .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous).strokeBorder(Quiet.rule2))
                .accessibilityAddTraits(.isButton)
                .accessibilityIdentifier("open-\(key)")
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
                // Into the card's own margin, short of the line above.
                .tapArea(above: 4, below: 12, sides: 3)
        }
        .buttonStyle(AnswerButtonStyle())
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
    /// Between its rows, where that differs.
    var lineSpacing: CGFloat? = nil

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .infinity
        var x: CGFloat = 0, y: CGFloat = 0, row: CGFloat = 0, widest: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(ProposedViewSize(width: width, height: nil))
            if x > 0 && x + size.width > width {
                y += row + (lineSpacing ?? spacing)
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
                y += row + (lineSpacing ?? spacing)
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

/// A choice in a filter bar, 28 pt to see and 44 to tap: what holds it leaves 16 pt between lines.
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
            .tapArea(above: 8, below: 8, sides: 3)
        }
        .buttonStyle(.plain)
        .fixedSize()
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier("filter-\(label)")
    }
}

