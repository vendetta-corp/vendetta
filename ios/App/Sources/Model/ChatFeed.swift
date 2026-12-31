import Foundation
import VendettaKit
import Observation

/// One chat's part of the state, observed on its own and field by field: a
/// view redraws when what it reads of this chat changes, not whenever any
/// chat does. Tool calls, which change all through a turn, are apart from
/// the chat they belong to, so they never redraw it.
@MainActor
@Observable
final class ChatFeed {
    let id: String?
    /// The chat's messages, oldest first.
    private(set) var messages: [Message]
    /// Vendetta holds older messages of the chat than this device does.
    var hasOlder: Bool { isLogged ? log?.live?.more == true && !olderRefused : lacksOlder }
    /// They are on their way.
    var loadingOlder: Bool { isLogged ? log?.loadingOlder == true : fetchesOlder }
    /// They could not be read, and only the reader asks again.
    var olderRefused: Bool { isLogged && log?.olderRefused == true }
    private var lacksOlder: Bool
    private var fetchesOlder: Bool

    /// It is drawn from the message log, not from `messages` (`ChatState.drawsLog`).
    private(set) var isLogged = false
    /// Its chat in the log, while a screen shows it and its topic has one.
    var log: LogView?
    /// How often it was drawn from there: its rows are of the last drawing.
    private(set) var drawings = 0
    /// Its messages are here to look for one in.
    var isRead: Bool { !isLogged || log?.live?.read == true }

    /// It was drawn anew from the log, or goes over to it or back.
    /// `writingOnly`: only a reply being written changed, so already-prerendered rows stay ready.
    func drew(_ state: ChatState, writingOnly: Bool = false) {
        let logged = state.drawsLog(id)
        if isLogged != logged { isLogged = logged }
        forgetDrawn(keepPrerendered: writingOnly)
        if !writingOnly {
            quotedRevision = nil
            requote(state)
        }
        drawings += 1
    }

    private func forgetDrawn(keepPrerendered: Bool = false) {
        drawn = [:]
        mediaItems = nil
        if !keepPrerendered { prerendered = [] }
    }

    /// The chat, without its tool calls; nil for the root chat or one that is gone.
    private(set) var topic: Topic?
    /// The tool calls the chat's running agent has in flight, as `Topic.tools`.
    private(set) var tools: [ToolCall]
    /// The agent's working subagents, as `Topic.subagents`, whatever its state.
    private(set) var subagents: [Subagent]
    /// The newest message, as the chat's row previews it.
    private(set) var latest: Message?
    private(set) var unread: Int
    /// An agent's message is newer than what was read, as Mark as read offers.
    private(set) var markable: Bool
    /// Its unread count and whether it can be marked read, as the home list shows them:
    /// while a chat covers the list (`AppModel.homeCovered`), as they were when it last
    /// showed, so the hidden list never redraws for other chats' messages.
    private(set) var homeUnread: Int
    private(set) var homeMarkable: Bool
    /// What its row shows, as the kit decides it (`AppModel.refreshLooks`): its chat as it is now,
    /// with the unread count the home list shows (`homeUnread`).
    private(set) var look: RowLook
    /// Its row's second line and right column, worked out when its newest message or state changes.
    private(set) var lines = RowLines()
    /// How long it has waited and its git totals or pull request, as the kit words the row's right column.
    private(set) var right = RowRight()
    @ObservationIgnored private var rightFrom: (Int64?, WireTopicGit?)?

    /// Words the right column again: when its wait or git changes, and every minute (`force`), never while drawing.
    func refreshRight(force: Bool = false) {
        let from = (lines.sinceMs, topic?.git)
        guard force || rightFrom?.0 != from.0 || rightFrom?.1 != from.1 else { return }
        rightFrom = from
        let next = ListSections.rowRight(sinceMs: from.0, nowMs: Int64(Date().timeIntervalSince1970 * 1000), git: from.1)
        if right != next { right = next }
    }
    /// What `lines` are worked out from.
    private struct LinesFrom: Equatable {
        var latest: Message?
        var active: Int64?
        var state: AgentState
        var tool: CurrentTool?
        /// What the server says of one of the message log: it changes apart from the messages here.
        var said: String?

        init(_ summary: ChatSummary, _ chat: ChatState) {
            latest = summary.latest
            active = summary.active
            state = summary.topic?.state ?? .unknown
            tool = summary.topic?.currentTool
            if let topic = summary.topic, topic.log != nil { said = chat.rowPreview(topic.id, state: topic.state) }
        }

        func lines(_ chat: ChatState, _ id: String?) -> RowLines {
            RowLines(active: active, state: state, tool: tool, preview: chat.rowPreview(id, state: state))
        }
    }
    @ObservationIgnored private var linesFrom: LinesFrom?
    /// Where its agent runs and on what, in words, as its row, its title and its info sheet say it.
    private(set) var place: [PlacePart] = []
    /// What its row says beneath the title: what waits on the owner, its team, its subagents.
    private(set) var words = RowWords()
    /// All of what it waits for, as its card says it: `words` leave a subagent's name out.
    private(set) var asksText: String?
    /// The message that asks it, whose buttons its card shows; nil while it asks
    /// nothing that is answered here (`ChatState.asking`).
    private(set) var asking: String?
    /// Whether `asksText` says all of it, so it may be allowed beside that alone.
    private(set) var asksWhole = false

    /// `words` with all of what it asks.
    var cardWords: RowWords {
        var words = words
        if words.ask != nil, let asksText { words.ask = asksText }
        return words
    }

    /// Whether that is another request than before.
    func asks(_ request: Asking?) -> Bool {
        let was = (asking, asksText)
        if asksText != request?.text { asksText = request?.text }
        if asking != request?.message { asking = request?.message }
        if asksWhole != (request?.whole ?? false) { asksWhole.toggle() }
        return was != (asking, asksText)
    }

    /// The line on its message box's top edge; nil while its agent is simply ready.
    private(set) var strip: StripLine?
    /// The same as its info sheet leads: without the step in hand, and with what a card in the chat asks.
    private(set) var headline: StripLine?
    /// "2 background jobs", as its strip says it where nothing else is said; nil with none.
    private(set) var jobs: String?
    /// What those are worded from (`AppModel.refreshWords`).
    struct Said: Equatable {
        var place: PlacePart.Facts
        /// The kind of run its host is.
        var run: WireRunKind?
        var words: RowWords.Facts
        var strip: StripLine.Facts
        var jobs = 0
    }
    @ObservationIgnored private var said: Said?

    /// Words them again where their facts changed.
    func say(_ next: Said) {
        guard said != next else { return }
        let old = said
        said = next
        if old?.place != next.place || old?.run != next.run {
            var place = PlacePart.line(next.place)
            if let host = place.firstIndex(where: { $0.kind == .host }) { place[host].run = next.run }
            if self.place != place { self.place = place }
        }
        if old?.words != next.words {
            let words = RowWords.of(next.words)
            if self.words != words { self.words = words }
        }
        if old?.jobs != next.jobs {
            let jobs = next.jobs > 0 ? jobsLabel(count: UInt32(next.jobs)) : nil
            if self.jobs != jobs { self.jobs = jobs }
        }
        if old?.strip != next.strip {
            let strip = StripLine.of(next.strip)
            if self.strip != strip { self.strip = strip }
            let facts = next.strip.asHeadline
            if old?.strip.asHeadline != facts {
                let headline = facts == next.strip ? strip : StripLine.of(facts)
                if self.headline != headline { self.headline = headline }
            }
        }
    }

    /// Of a chat of several agents: who is in it, how its asks stand and what it is at, as the kit words it.
    private(set) var group: GroupView?
    @ObservationIgnored private var grouped: WireTopicGroup?

    /// Works that out again as the group changes, and each minute (`force`): a usage limit says when it ends.
    func regroup(_ state: ChatState, force: Bool = false) {
        guard force || grouped != topic?.groupChat else { return }
        grouped = topic?.groupChat
        let next = grouped == nil ? nil : id.flatMap { state.groupView($0) }
        if group != next { group = next }
    }

    /// The running turn's newest call, as `Topic.currentTool`.
    @ObservationIgnored var tool: CurrentTool? { linesFrom?.tool }
    private(set) var queue: MessageQueue?
    /// The agent's Progress, while it has one, as the strip shows it.
    private(set) var progress: WireProgress?
    /// Its plan as the one bar above the composer, as the kit words it.
    private(set) var plan: PlanBar?
    /// Its waiting messages as cards above the composer, as the kit words them; read as the chat changes.
    private(set) var cards: Queued?
    /// What waits to be sent, in the kit's words: "2 queued".
    private(set) var queueWords: String?
    /// The queue waits on the owner: Stop, a refusal, or a message not confirmed paused it.
    var queueStopped: Bool { cards?.paused == true }
    /// When the running turn began: its harness's word, else what its messages tell, else when it was
    /// first seen here. Every time shown for it counts from this one.
    @ObservationIgnored private(set) var turnSinceMs: Int64?
    @ObservationIgnored private var turnSeen: Date?
    /// Its new agent's start, as the kit words it at each time, while it starts:
    /// worked out as the start changes, so a tick picks a view without asking the kit.
    private(set) var start: StartTimeline?
    @ObservationIgnored private var started: WireStart?

    private func keepStart(_ start: WireStart?) {
        guard start != started || (start != nil && self.start == nil) else { return }
        started = start
        let timeline = start.flatMap(StartTimeline.init)
        if self.start != timeline { self.start = timeline }
    }

    /// What the chat last drew of its messages, by the options asked, kept until
    /// they change: its view redraws for much else (its state, its bars), its
    /// peek in the list asks with options of its own, and working the rows out
    /// again copies every message it shows out of the kit.
    @ObservationIgnored private var drawn: [RowsOptions: ChatRows] = [:]
    @ObservationIgnored private var mediaItems: [MediaItem]?
    /// The shown messages already rendered ahead (`Prerender`), until they change.
    @ObservationIgnored var prerendered: Set<String> = []

    /// The chat's rows as `make` works them out, again only once its messages or `options` change.
    func rows(_ options: RowsOptions, make: (RowsOptions) -> ChatRows) -> ChatRows {
        if let rows = drawn[options] { return rows }
        let rows = make(options)
        // A window that grew leaves its smaller self behind: keep a few.
        if drawn.count >= 4 { drawn.removeAll() }
        drawn[options] = rows
        return rows
    }

    /// The chat's photos and videos, again only once its messages change; `logged` gives those of one drawn from the log.
    func media(_ logged: () -> [Message]) -> [MediaItem] {
        if let mediaItems { return mediaItems }
        let items = MediaItem.list(isLogged ? logged() : messages)
        mediaItems = items
        return items
    }

    @ObservationIgnored private var replied: String??
    /// Its agent's newest reply in full, without its thinking, again only once its messages change.
    var lastReply: String? {
        // Read first, so a view redraws with them.
        let messages = messages
        if let replied { return replied }
        let reply = messages.lazy.reversed().compactMap(Self.reply).first
        replied = .some(reply)
        return reply
    }

    private static func reply(_ message: Message) -> String? {
        guard message.from == .agent, message.kind == .text else { return nil }
        var text = message.text
        if let responses = message.responses {
            let thinking = Set(message.thinking ?? [])
            text = responses.enumerated().compactMap { thinking.contains($0.offset) ? nil : $0.element }.joined(separator: "\n\n")
        }
        text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty ? nil : text
    }

    /// Messages wait in the chat's queue.
    var queued: Bool { queue != nil }
    /// The chat's name, as its header shows it.
    var title: String { topic?.title ?? "Vendetta" }
    /// The chat, its tool calls, and its subagents, apart.
    private static func split(_ topic: Topic?) -> (Topic?, [ToolCall], [Subagent]) {
        guard var topic else { return (nil, [], []) }
        let tools = topic.tools
        let subagents = topic.subagents
        topic.tools = []
        topic.subagents = []
        return (topic, tools, subagents)
    }

    init(topic id: String?, state: ChatState) {
        self.id = id
        messages = state.messages[ChatState.key(id)] ?? []
        lacksOlder = state.hasOlder(id)
        fetchesOlder = state.loadingOlder(id)
        let summary = ChatSummary(state, topic: id)
        (topic, tools, subagents) = Self.split(summary.topic)
        latest = summary.latest
        let marks = state.isMarkable(id)
        unread = summary.unread
        markable = marks
        homeUnread = summary.unread
        homeMarkable = marks
        look = RowLook(state: summary.topic?.state ?? .unknown)
        let from = LinesFrom(summary, state)
        linesFrom = from
        lines = from.lines(state, id)
        isLogged = state.drawsLog(id)
        refreshRight()
        queue = summary.queue
        progress = id.flatMap { state.progress[$0] }
        plan = state.planBar(id)
        refreshCards(state, deliversNow: false)
        countTurn(state, messages: true)
        keepStart(topic?.start)
        regroup(state)
    }

    /// Takes this chat's part of `state`, setting only what changed, so views
    /// of other chats, and readers of other fields, stay as they are.
    /// `messages` says the engine changed this chat's messages.
    /// `deliversNow`: the agent's harness takes Send now.
    func update(_ state: ChatState, messages changed: Bool, home: Bool = true, deliversNow: Bool = false) {
        // The engine says it changed: no list compare, which costs as much as the chat is long.
        if changed {
            messages = state.messages[ChatState.key(id)] ?? []
            replied = nil
        }
        if isLogged != state.drawsLog(id) {
            drew(state)
        } else if changed, !isLogged {
            forgetDrawn()
            requote(state)
        }
        let (older, loading) = (state.hasOlder(id), state.loadingOlder(id))
        if lacksOlder != older { lacksOlder = older }
        if fetchesOlder != loading { fetchesOlder = loading }
        let summary = ChatSummary(state, topic: id)
        let (chat, calls, working) = Self.split(summary.topic)
        if topic != chat { topic = chat }
        regroup(state)
        keepStart(chat?.start)
        countTurn(state, messages: changed)
        if tools != calls { tools = calls }
        if subagents != working { subagents = working }
        if latest != summary.latest { latest = summary.latest }
        let from = LinesFrom(summary, state)
        if linesFrom != from {
            linesFrom = from
            let next = from.lines(state, id)
            if lines != next { lines = next }
        }
        refreshRight()
        if unread != summary.unread { unread = summary.unread }
        let marks = state.isMarkable(id)
        if markable != marks { markable = marks }
        if home { showHome() }
        if queue != summary.queue { queue = summary.queue }
        let plan = id.flatMap { state.progress[$0] }
        if progress != plan { progress = plan }
        let bar = state.planBar(id)
        if self.plan != bar { self.plan = bar }
        refreshCards(state, deliversNow: deliversNow)
    }

    /// The cards again, as the harness's Send now or the chat's agent changes.
    func refreshCards(_ state: ChatState, deliversNow: Bool) {
        let waiting = Self.waiting(state.queued(id, running: topic?.state == .running, deliversNow: deliversNow))
        if cards != waiting { cards = waiting }
        let words = waitingWords()
        if queueWords != words { queueWords = words }
    }

    private func waitingWords() -> String? {
        let items = UInt32(queue?.items.count ?? 0)
        if queueStopped { return queueSummary(items: items, paused: true) }
        if let waiting = cards?.cards, !waiting.isEmpty { return queueSummary(items: UInt32(waiting.count), paused: false) }
        return queue != nil && topic?.state != .running ? queueSummary(items: items, paused: false) : nil
    }

    private func countTurn(_ state: ChatState, messages changed: Bool) {
        guard let topic, topic.state == .running else { return (turnSinceMs, turnSeen) = (nil, nil) }
        if let started = topic.turnStartedMs { return turnSinceMs = started }
        let seen = turnSeen ?? Date()
        guard changed || turnSeen == nil else { return }
        turnSeen = seen
        turnSinceMs = Int64((state.turnStart(id, seen: seen).timeIntervalSince1970 * 1000).rounded())
    }

    /// The kit's cards, or nothing when none wait and the queue runs.
    private static func waiting(_ queued: Queued) -> Queued? { queued.cards.isEmpty && !queued.paused ? nil : queued }

    func show(_ look: RowLook) {
        if self.look != look { self.look = look }
    }

    /// What its header shows after the name (`chat_row::look`'s mark): its failed start, or the
    /// change on its way to the chat; nil while neither is.
    private(set) var headMark: RowLook.Mark?

    func showHead(_ mark: RowLook.Mark?) {
        if headMark != mark { headMark = mark }
    }

    /// The chat's row menu, swipes and Stop, as the kit lists them: plain values
    /// its row draws, worked out when the chat or what its menu reads changes.
    private(set) var menu = RowMenu()

    func show(_ menu: RowMenu) {
        if self.menu != menu { self.menu = menu }
    }

    /// The quote of the message the owner replies to in this chat, as the kit
    /// works it out: again only when that message's revision changes, so the
    /// composer redraws for nothing else and never looks through the chat.
    private(set) var replyQuote: QuoteLine?
    @ObservationIgnored private var replying: String?
    /// The composer that set `replying`, which alone clears it as it goes: another
    /// for this chat may already have taken it over.
    @ObservationIgnored private var replier: UUID?
    /// The revision `replyQuote` was worked out at; `.max` once the message is gone.
    @ObservationIgnored private var quotedRevision: UInt64?

    /// The owner replies, in the composer `by`, to the message `id` of this chat, or no longer does.
    func reply(to id: String?, by composer: UUID, _ state: ChatState) {
        replier = id == nil ? nil : composer
        guard replying != id else { return }
        replying = id
        quotedRevision = nil
        requote(state)
    }

    /// The composer `composer` went: the reply it set no longer quotes, unless another took it over.
    func composerGone(_ composer: UUID, _ state: ChatState) {
        guard replier == composer else { return }
        reply(to: nil, by: composer, state)
    }

    private func requote(_ state: ChatState) {
        guard let replying else {
            if replyQuote != nil { replyQuote = nil }
            return
        }
        let revision = messages.last { $0.id == replying }?.revision ?? .max
        if quotedRevision == revision { return }
        quotedRevision = revision
        let quote = state.quote(id, id: replying).map { QuoteLine(text: $0.text, from: $0.from) }
        if replyQuote != quote { replyQuote = quote }
    }

    /// The home list shows this chat as it now is.
    func showHome() {
        if homeUnread != unread { homeUnread = unread }
        if homeMarkable != markable { homeMarkable = markable }
    }
}

/// A message's quote, as a reply shows it, and who wrote it.
struct QuoteLine: Equatable {
    var text: String
    var from: String?
}

/// lacks, its name.
struct ShownWorker: Equatable {
    var name: String
    var icon: String?
}

/// A chat row's menu, swipe actions and Stop as the kit lists them, worked out
/// with the chat's model when what they read changes: the row draws these
/// values and asks the kit for nothing.
struct RowMenu: Equatable {
    /// What the kit decides them from.
    struct Facts: Equatable {
        var topic: Topic
        /// The home list counts it unread: the Read swipe.
        var unread: Bool
        /// Mark as read has something to mark, its team's chats included.
        var marked: Bool
        var away: Bool
        /// Its computer is what is out of reach.
        var hostAway: Bool
        var pinned: Bool
        var voice: Bool
        var voiceMode: Bool
        /// Its managers' titles, by ID.
        var names: [String: String]
        var pending: [ChatAction]
        var harnessHeadless: Bool
        var restartHeadless: Bool

        var ask: KitRowMenuAsk {
            KitRowMenuAsk(
                topic: topic.id, unread: unread, marked: marked, away: away, hostAway: hostAway, pinned: pinned, voice: voice, voiceMode: voiceMode,
                names: names, pending: pending.map(\.rawValue), harnessHeadless: harnessHeadless)
        }
    }

    /// Leading, then trailing.
    var swipes: [[ChatMenuItem]] = [[], []]
    /// The row's menu in sections, by the manager it is drawn beneath; nil where none.
    var sections: [String?: [[ChatMenuItem]]] = [:]
    /// Stop's label and whether it acts, while the agent is stopping; nil reads as Stop.
    var stop: StopShown?

    init() {}

    /// The kit's row menu, as the row draws it.
    init(_ kit: KitRowMenu) {
        let swipes = ChatMenuItem.sections(kit.swipes)
        self.swipes = swipes.count == 2 ? swipes : [[], []]
        for menu in kit.menus { sections[menu.under] = ChatMenuItem.sections(menu.sections) }
        stop = kit.stop.map(StopShown.init)
    }

    /// The menu of the row drawn beneath `under`.
    func sections(under: String?) -> [[ChatMenuItem]] { sections[under] ?? sections[nil] ?? [] }
}

/// The kit's Stop control, as a row draws it.
struct StopShown: Equatable {
    /// `stop`, `stopping`, or `force_stop`.
    var phase: String
    var label: String
    var acts: Bool
    var destructive: Bool
    var symbol: String

    init(_ control: KitStopControl) {
        phase = control.phase
        label = control.label
        acts = control.action != nil
        destructive = control.destructive
        symbol = StopControlSymbol.of(control)
    }
}

private extension StripLine.Facts {
    /// What holds whichever step or call it is at, away from the chat and its cards.
    var asHeadline: Self {
        var facts = self
        facts.step = nil
        facts.call = nil
        facts.asked = false
        return facts
    }
}
