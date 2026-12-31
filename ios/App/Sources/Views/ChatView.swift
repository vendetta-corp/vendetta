import VendettaKit
import SwiftUI
import UIKit
import os

/// A chat. Where one chat can take another's place, it is shown with `.id(topic)`:
/// its list, scroll, and window are its own, never the last chat's.
struct ChatView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var colorScheme
    let topic: String?
    @State private var replyTo: Message?
    /// A Progress item replied to instead of a message: one reference at a time.
    @State private var replyItem: ProgressReply?
    /// The chat's width, at first the window's: the title, built for its width, is
    /// built once as the chat opens, not again once the chat is first laid out.
    @State private var chatWidth: CGFloat = ChatView.windowWidth
    /// Where the bars below the list start and where the list ends, on screen: the list clears
    /// whatever of the bars it reaches into, however the safe area reports them.
    @State private var barsTop: CGFloat = .infinity
    /// What the messages and the lists above the message box have between it and the title.
    @State private var pickerSpace = PickerSpace()
    @State private var listBottom: CGFloat = 0
    /// How many of the newest rows the chat holds, a folded run one of them; more
    /// as the reader reaches the top, a page again once they are back at the end.
    /// The list lays out only the rows that show, whatever it holds.
    @State private var shown = 0
    /// The routine team update runs opened here, by the run's first card; folded again on leaving the chat.
    @State private var openRuns: Set<String> = []
    static let page = 60

    /// How many rows the chat holds: those set, or a page.
    private var window: Int { shown > 0 ? shown : Self.page }
    /// Whether a new newest message takes the chat to its end wherever it is: one this
    /// device just sent. A chat that follows goes with its rows (`ChatScroll`). Owner
    /// messages from elsewhere (another device, a relay, an agent's send to the Master)
    /// leave a scrolled-up reader where they are.
    static func endsAt(_ newest: Message?) -> Bool {
        newest?.id.hasPrefix("local-") == true
    }


    @State private var confirmStop = false
    /// Force stop, asked once its agent ran on after a Stop.
    @State private var confirmForceStop = false
    /// A Restart the worker refused as busy, asking to force it.
    @State private var restartAsking: RestartAsk?
    @State private var confirmDelete = false
    @State private var confirmLeave = false
    @State private var renaming = false
    @State private var picturing = false
    /// What of the agent's info sheet is open.
    @State private var inspecting: AgentInfoPage?
    /// The chat's Changes screen, open.
    @State private var viewingChanges = false
    /// The edited file Changes opens at.
    @State private var changedFile: ChangesTarget?
    /// The agent's model, effort and context use, as `FactsReader` reads them.
    @State private var facts = ChatFacts()
    /// A manager's team model and effort, open.
    @State private var choosingTeam = false
    /// A new agent in this manager's team, its screen open.
    @State private var addingToTeam = false
    @State private var choosingManagers = false
    /// The menu's Refresh, shown like a pull.
    @State private var refreshes = 0
    @State private var puller = ChatScroll()
    @State private var reading: Message?
    @State private var photos = false
    /// Searching inside this chat: the query and which match is shown.
    @State private var finding: String?
    /// How many times the menu's Search was chosen: it opens the search, or types in the open one again.
    @State private var finds = 0
    @State private var match = 0
    /// The agents' thinking in chats, on this device.
    @AppStorage(ChatView.thinkingKey) private var thinkingSetting = true
    /// The tool calls agents made, between their responses, on this device.
    @AppStorage(ChatView.toolCallsKey) private var toolCallsSetting = true
    /// A running turn's code changes as cards, on this device; off, the server sends no diffs.
    @AppStorage(ChatView.liveDiffsKey) private var liveDiffsSetting = true
    /// What this chat shows, on this device: Reply, Normal, or All.
    @AppStorage(ChatViewMode.key) private var modeSetting = ChatViewMode.normal.rawValue
    private var mode: ChatViewMode { ChatViewMode(rawValue: modeSetting) ?? .normal }
    private var showThinking: Bool { mode.resolves(thinkingSetting, reply: false, all: true) }
    private var showToolCalls: Bool { mode.resolves(toolCallsSetting, reply: false, all: true) }
    private var showLiveDiffs: Bool { mode.resolves(liveDiffsSetting, reply: false, all: true) }
    /// A pinned page open full screen.
    @State private var openPage: PageRef?
    /// The list of the chat's pinned pages, opened from its bar.
    @State private var pinsOpen = false
    /// The reply a reference link opened, highlighted for a moment.
    @State private var highlighted: String?
    static let thinkingKey = "showThinking"
    static let toolCallsKey = "showToolCalls"
    static let liveDiffsKey = "showLiveDiffs"
    @Environment(\.dynamicTypeSize) private var typeSize

    /// This chat's part of the state: the chat redraws when it changes, not when any chat does.
    private var feed: ChatFeed { model.feed(topic) }
    private var info: Topic? { feed.topic }

    private var messages: [Message] { feed.messages }

    /// How this chat shows its newest `rows` rows. Searching shows every
    /// message, so each match can be scrolled to.
    private func options(rows: Int) -> RowsOptions {
        RowsOptions(
            rows: rows, showThinking: showThinking, showToolCalls: showToolCalls, showLiveDiffs: showLiveDiffs,
            running: info?.state == .running, mode: mode.kit)
    }

    private var chatMedia: [MediaItem] { feed.media { topic.map(model.state.drawnMedia) ?? [] } }

    private static func marked(_ row: ChatRow, _ marks: Set<String>) -> Bool {
        row.messages.contains { marks.contains($0.id) }
    }

    /// The key window's width, where a chat opening takes all of it.
    static var windowWidth: CGFloat {
        UIApplication.shared.connectedScenes.lazy.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first?.bounds.width ?? 0
    }

    var body: some View {
        // The chat redraws as its messages change, or as it is drawn anew from the message log.
        let _ = feed.isLogged ? feed.drawings : messages.count
        // A tool call opening or answering changes its row's height.
        let _ = model.toolDetails.version
        // Out of reach: neither working nor taking input until it is back.
        let gone = model.outOfReach(info)
        let running: Bool = info?.state == .running && gone == nil
        // A new agent's start shows in its own bar until it is ready; what is written meanwhile waits here for it.
        let starting = info?.starting == true
        let title = feed.title
        // The window, each response on its own, albums, a question's resolved
        // pages as one card, and the running turn's status, which
        // shows in a bar above the composer, not in the list.
        let drawn = feed.rows(options(rows: window)) { model.rows(topic, $0) }
        let messages = drawn.shown
        let threads = drawn.threads
        let found = matches(in: messages, runs: drawn.routine)
        let rows = drawn.rows
        let items = chatItems(drawn, gone: gone, starting: starting, found: found)
        let _ = prerender(rows)
        let calls = model.callTalks(to: topic) || (model.voiceMode != nil && model.voiceMode?.topic == topic)
        decorated(
            messagesList(items, rows: rows, messages: messages, found: found)
        // Over the messages, below the bar it opens from, so nothing moves.
        .overlay(alignment: .top) {
            if pinsOpen, let topic, let pins = info?.pins, pins.count > 1 {
                PinnedPagesList(
                    topic: topic, pins: pins,
                    open: { pin in
                        pinsOpen = false
                        openPage = PageRef(pin)
                    },
                    close: { withAnimation(.quietMotion) { pinsOpen = false } }
                )
                .transition(.opacity)
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            VStack(spacing: 0) {
                // The bar above stands on the screen's own ground: messages stop under its edge.
                Hairline()
                VStack(spacing: 0) {
                    if finding != nil {
                        FindBar(
                            query: Binding(get: { finding ?? "" }, set: { finding = $0 }),
                            count: found.count, index: match,
                            move: { step in
                                guard !found.isEmpty else { return }
                                match = (match + step + found.count) % found.count
                                showMatch(found[match])
                            },
                            asked: finds,
                            typing: { pickerSpace.searching = $0 },
                            done: { finding = nil })
                    }
                }
                .modifier(GivesWay(part: .search, space: pickerSpace))
                VStack(spacing: 0) {
                    ConnectionBanner()
                    if feed.isLogged {
                        ForEach(feed.log?.live?.says.above ?? [], id: \.self) { notice in LogNoticeBar(notice: notice, again: readAgain) }
                    }
                    // Its card in the chat says it where there is one, and answers it or says that the terminal does.
                    // Out of reach, nobody knows what it waits on.
                    if let info, info.state == .approval, info.groupChat == nil, gone == nil,
                        !Approvals.told(in: messages, answers: { drawn.looks[$0.id]?.showsButtons(shared: info.shared) == true }) {
                        ChatApprovalBanner(info: info)
                    }
                    if let topic, let pins = info?.pins, !pins.isEmpty {
                        PinnedPagesBar(
                            pins: pins, expanded: pinsOpen && pins.count > 1,
                            tap: {
                                if pins.count == 1 {
                                    openPage = PageRef(pins[0])
                                } else {
                                    withAnimation(.quietMotion) { pinsOpen.toggle() }
                                }
                            },
                            unpin: { pin in Task { await model.unpin(pin, topic: topic) } })
                    }
                }
                // The list of pinned pages closes from its bar.
                .modifier(GivesWay(part: .titled, space: pickerSpace) { pinsOpen = false })
            }
            .background { Quiet.paper.ignoresSafeArea(edges: .top) }
        }
        .toolbarBackground(.hidden, for: .navigationBar)
        // The chat's width, which the bars below never change: its title fits itself to it.
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { chatWidth = $0 }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 0) {
                VStack(spacing: 0) {
                    if let voice = model.voiceMode, voice.topic != topic {
                        VoicePill(voice: voice).padding(.bottom, 8)
                    }
                    if let call = model.voiceCall, !model.callTalks(to: topic) {
                        VoiceCallPill(call: call).padding(.bottom, 8)
                    }
                    if let current = model.speaker.current, current.topic == topic, model.voiceMode == nil {
                        ListenBar(text: current.text)
                            .transition(.opacity)
                    }
                    if let topic { NewlyQueued(topic: topic) }
                }
                .padding(.bottom, MessageBox<EmptyView>.above)
                .modifier(GivesWay(part: .bars, space: pickerSpace))
                VStack(spacing: 0) {
                    if let call = model.voiceCall, model.callTalks(to: topic) {
                        WorkEdge(topic: topic, alone: true)
                        VoiceCallBar(call: call)
                            .transition(.opacity)
                    } else if let voice = model.voiceMode, voice.topic == topic {
                        WorkEdge(topic: topic, alone: true)
                        VoiceModeBar(voice: voice)
                            .transition(.opacity)
                    } else {
                        MessageBox(topic: topic) {
                            if let topic, let moving = model.movingChats[topic], moving.state == "waiting" {
                                MovingComposerNote(
                                    banner: ChatMove.banner(
                                        to: moving.to, from: moving.from,
                                        state: moving.state, waiting: moving.waiting,
                                        trouble: moving.trouble),
                                    canCancel: moving.from != nil,
                                    busy: moving.busy
                                ) {
                                    Task { await model.giveUpMove(topic: topic) }
                                }
                            }
                            if let topic, let moving = model.movingChats[topic], moving.state != "waiting" {
                                MovingComposerNote(
                                    banner: ChatMove.banner(
                                        to: moving.to, from: moving.from,
                                        state: moving.state, waiting: moving.waiting,
                                        trouble: moving.trouble),
                                    canCancel: moving.from != nil,
                                    busy: moving.busy
                                ) {
                                    Task { await model.giveUpMove(topic: topic) }
                                }
                            } else {
                            if let topic, let note = info?.deletion {
                                DeletionComposerNote(note: note, busy: model.takingBack.contains(topic)) {
                                    Task { await model.takeBackDeletion(topic: topic) }
                                }
                            }
                            if info?.deletion?.instead == true {
                                // Anything said there would keep the chat.
                                EmptyView()
                            } else if let ended = info?.ended {
                                // Its conversation can't continue: said before anything is written.
                                EndedComposerNote(note: ended) { confirmDelete = true }
                            } else if let gone {
                                UnreachableComposerNote(note: model.note(gone))
                            } else if let group = feed.group, group.closed {
                                UnreachableComposerNote(note: group.note ?? "")
                            } else {
                                Composer(
                                    topic: topic, replyTo: $replyTo, replyItem: $replyItem, facts: facts,
                                    inspect: { inspecting = .agent }, running: feed.group?.stops ?? running,
                                    starting: starting, group: feed.group)
                            }
                            }
                        }
                    }
                }
                .modifier(BoxGivesWay(space: pickerSpace))
            }
            .environment(\.pickerSpace, pickerSpace)
            .background { Quiet.paper.ignoresSafeArea(edges: .bottom) }
            .animation(.quietMotion, value: running)
            .animation(.quietMotion, value: starting)
            .animation(.quietMotion, value: feed.strip == nil)
            .animation(.quietMotion, value: model.speaker.current?.id)
            .animation(.quietMotion, value: model.voiceMode?.topic)
            .animation(.quietMotion, value: model.voiceCall == nil)
            .onGeometryChange(for: CGFloat.self) { $0.frame(in: .global).minY } action: { barsTop = $0 }
        }
        // Its place between the title and the keyboard, however tall what stands in it: what doesn't fit goes over its top.
        .frame(minHeight: 0, maxHeight: .infinity, alignment: .bottom)
        // The line under the title always stands: a list that touched the title's edge would scroll beneath it.
        .modifier(ChatPlace(space: pickerSpace))
        .onChange(of: !calls && gone == nil && info?.ended == nil && feed.group?.closed != true, initial: true) { _, written in pickerSpace.written = written }
            ,
            title: title, running: running, messages: messages)
    }

    private func decorated<V: View>(_ base: V, title: String, running: Bool, messages: [Message]) -> some View {
        base
        .sheet(item: $reading) { MessageReader(message: $0) }

        .fullScreenCover(item: $openPage) { PageViewer(page: $0, topic: topic).environment(model) }
        .onChange(of: info?.pins.count ?? 0) { _, count in
            if count < 2 { pinsOpen = false }
        }
        .onChange(of: finds) { finding = finding ?? "" }
        .sheet(isPresented: $photos) { ChatPhotos(items: chatMedia.filter(\.blob.isMedia)) }
        .task(id: "\(topic ?? ""):\(model.isOnline):\(model.state.epoch ?? ""):\(model.workers.count):\(model.harnesses.count)") {
            guard model.isOnline, let topic, let info, info.groupChat == nil, !model.moveUnsupported else { return }
            let hostAway = model.unreachableWorker(info) != nil
            guard (model.outOfReach(info) == nil || hostAway),
                ChatMove.canMoveChat(
                    workers: model.workers,
                    harnesses: model.harnesses,
                    provider: info.provider,
                    topicWorkerId: info.worker?.id,
                    selfWorker: model.pairedWorker,
                    master: info.master,
                    hasSandbox: info.sandbox != nil,
                    declared: info.declared != nil,
                    shared: info.shared != nil,
                    starting: info.start != nil,
                    moveUnsupported: model.moveUnsupported,
                    moving: model.movingChats[topic] != nil)
            else { return }
            let from = ChatMove.currentComputer(
                workers: model.workers, topicWorkerId: info.worker?.id, topicWorkerName: info.worker?.name, selfWorker: model.pairedWorker)
            _ = await model.moveAgent(topic: topic, from: from)
        }
        .environment(\.chatMedia, chatMedia)
        .environment(\.openReference) { reference, refs in
            Task { await model.openReference(reference, refs: refs, from: topic) }
        }
        .environment(\.openPluginPage) { plugin, page in model.push(.plugin(plugin: plugin, page: page)) }
        .environment(\.replyToProgressItem) { item in
            replyTo = nil
            replyItem = item
        }
        .onChange(of: replyTo?.id) { _, id in if id != nil { replyItem = nil } }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { chatToolbar(title: title) }
        .modifier(LimitClock(topic: topic))
        .modifier(ChatAlerts(
            topic: topic ?? "", title: title, renaming: $renaming, restartAsking: $restartAsking))
        .modifier(ChatDialogs(
            topic: topic, title: title, info: info,
            picturing: $picturing, inspecting: $inspecting, viewingChanges: $viewingChanges, changedFile: $changedFile, facts: facts, running: running, choosingTeam: $choosingTeam,
            choosingManagers: $choosingManagers, addingToTeam: $addingToTeam,
            confirmStop: $confirmStop, confirmForceStop: $confirmForceStop, confirmDelete: $confirmDelete, confirmLeave: $confirmLeave))
        .onAppear {
            #if DEBUG
            let environment = ProcessInfo.processInfo.environment
            // `MUX_CHANGED_FILE=path` opens them at that file, as a tap on it does.
            if let shown = environment["MUX_OPEN_CHANGES"], shown == topic {
                changedFile = environment["MUX_CHANGED_FILE"].map { ChangesTarget(path: $0) }
                viewingChanges = true
            }
            // `MUX_OPEN_INFO=agent|usage` opens the info sheet with the chat.
            if let page = environment["MUX_OPEN_INFO"] { inspecting = AgentInfoPage(rawValue: page) }
            if let mode = environment["MUX_CHAT_MODE"] { modeSetting = mode }
            // `MUX_CHAT_FIND=words` opens the search in the chat.
            if let words = environment["MUX_CHAT_FIND"] { finding = words }
            #endif
            model.pruneMarkDrafts()
            model.markRead(topic)
            model.sendPresence()
        }
        .onDisappear(perform: closed)
        .modifier(FollowsLog(topic: topic))
        .environment(\.hidesToolCalls, !showToolCalls)
        // One of the message log has its rows a moment after it opens.
        .sensoryFeedback(.impact(weight: .light), trigger: messages.last?.id) { before, _ in before != nil || !feed.isLogged }
        .tint(Quiet.ink)
    }

    @ToolbarContentBuilder
    private func chatToolbar(title: String) -> some ToolbarContent {
            ToolbarItem(placement: .principal) {
                // The system bar keeps a title item it already shows, at the size it
                // first had: a new name, as after a rename, or a new width builds a new one.
                let room = ChatTitleWidth.afterBack(chatWidth)
                ChatTitle(topic: topic, title: title, width: room.width, middle: room.middle) {
                    ChatBarMenu(
                        model: model, topic: topic, title: title, photos: $photos, refreshes: $refreshes, finds: $finds,
                        inspecting: $inspecting, mode: $modeSetting, changes: $viewingChanges, renaming: $renaming, choosingManagers: $choosingManagers,
                        choosingTeam: $choosingTeam, addingToTeam: $addingToTeam, picturing: $picturing,
                        confirmStop: $confirmStop, confirmForceStop: $confirmForceStop, restartAsking: $restartAsking,
                        confirmDelete: $confirmDelete, confirmLeave: $confirmLeave).items()
                }
                .id("\(title) \(Int(chatWidth))")
            }
    }

    /// The chat left the screen: its presence goes, and the tool calls opened in it are forgotten.
    private func closed() {
        model.sendPresence()
        model.toolDetails.clear(topic: topic)
    }

    /// Reads a chat of the message log again that could not be read.
    private func readAgain() { if let log = feed.log { model.log.retry(log) } }

    /// The list's insets, with the bottom raised by whatever of the bars the list reaches under.
    private func clearing(_ insets: EdgeInsets) -> EdgeInsets {
        var insets = insets
        let reach = listBottom - barsTop
        if reach.isFinite { insets.bottom = max(insets.bottom, reach) }
        return insets
    }

    /// The chat's list and what it does as it changes.
    @ViewBuilder private func messagesList(_ items: [ChatItem], rows: [ChatRow], messages: [Message], found: [String]) -> some View {
            GeometryReader { geometry in
                ChatListView(
                    scroll: puller, items: items, insets: clearing(geometry.safeAreaInsets), render: { item in AnyView(cell(item)) },
                    native: native, actions: bubbleActions
                )
                // Under the bars above and below, never under an iPad's sidebar or a turned phone's notch.
                .ignoresSafeArea(edges: .vertical)
            }
            .onGeometryChange(for: CGFloat.self) { $0.frame(in: .global).maxY } action: { listBottom = $0 }
            #if DEBUG
                // UI tests read how many frames showed a following chat away from its end;
                // only theirs (MUX_FRAME_PROBE): isim redraws the whole chat at each of its ticks.
                .overlay(alignment: .topLeading) {
                    if VendettaApp.testing && PerfProbe.on {
                        TimelineView(.periodic(from: .now, by: 0.25)) { _ in
                            Text(puller.probe.frames).font(.system(size: 2)).opacity(0.02)
                                .accessibilityIdentifier("chat-frames")
                        }
                    }
                }
            #endif
            .background { Quiet.paper.ignoresSafeArea() }
            .environment(\.chatScroll, puller)
            .onAppear {
                puller.follow()
                model.command?.opened(topic, puller)
                // Back at the end, the chat holds a page again: rows leave above what shows.
                puller.restedAtEnd = { [model] in
                    guard shown > Self.page, finding == nil, model.referenceTarget == nil else { return }
                    var transaction = Transaction()
                    transaction.disablesAnimations = true
                    withTransaction(transaction) { shown = 0 }
                }
                puller.prefetch = { ids in prefetch(ids) }
                puller.openFile = { edit in
                    changedFile = ChangesTarget(path: edit.file.path, edit: edit)
                    viewingChanges = true
                }
            }
            .onChange(of: model.referenceTarget?.id, initial: true) { _, _ in reveal() }
            .onChange(of: feed.isRead) { reveal() }
            .onChange(of: rows.isEmpty, initial: true) { _, empty in puller.holdsRows = !empty }
            .onChange(of: pinsOpen, initial: true) { _, open in puller.covered = open }
            // Read in a view of its own: the chat's body never redraws as the reader scrolls.
            .background { NearTop(scroll: puller) { loadOlder() } }
            // With nothing to scroll, a chat Vendetta holds messages of asks at once, and again on a new connection.
            .onChange(of: rows.isEmpty && model.isOnline && feed.hasOlder && !feed.loadingOlder, initial: true) { _, asks in
                if asks { loadOlder() }
            }
            .onChange(of: feed.loadingOlder) { was, loading in
                guard was, !loading else { return }
                // A short page still at the top asks for the next.
                Task { @MainActor in
                    try? await Task.sleep(nanoseconds: 300_000_000)
                    if puller.nearTop { loadOlder() }
                }
            }
            // What was read is not here any more.
            .onChange(of: feed.log?.live?.jumped ?? 0) { _, jumped in if jumped > 0 { puller.follow() } }
            .onChange(of: model.isOnline) { _, online in if online, feed.isLogged, puller.nearTop { loadOlder() } }
            // A row can take a message's place, and what is unread comes apart from both.
            .onChange(of: feed.isLogged ? [feed.drawings, feed.unread] : []) { if model.isViewing(topic) { model.markRead(topic) } }
            .modifier(PullUpToRefresh(trigger: refreshes, tracker: puller) { await model.refreshAll() })
            .onChange(of: found) { _, found in
                // A new search starts at the newest match.
                match = max(0, found.count - 1)
                if let newest = found.last { showMatch(newest) }
            }
            .onChange(of: messages.last?.id) { previous, _ in
                if previous != nil, messages.last?.isHistory != true, Self.endsAt(messages.last) {
                    puller.follow()
                }
                if model.isViewing(topic) { model.markRead(topic) }
            }
            .onChange(of: rows.last?.id) { previous, _ in
                // Scrolled up, or held by a request, the window keeps its top row as rows arrive below:
                // a new message, or a response of the running turn.
                guard previous != nil, !puller.following || puller.kept != nil else { return }
                var transaction = Transaction()
                transaction.disablesAnimations = true
                withTransaction(transaction) { shown = window + 1 }
            }
            .overlay(alignment: .bottomTrailing) { JumpOverlay(scroll: puller, unread: feed.unread) }
    }

    /// The chat's entries: what shows above its rows, the rows, and what shows below them.
    func chatItems(_ drawn: ChatRows, gone: OutOfReach?, starting: Bool, found: [String]) -> [ChatItem] {
        #if DEBUG
            PerfProbe.counts.bodies += 1
        #endif
        let messages = drawn.shown
        let rows = drawn.rows
        var items: [ChatItem] = []
        items.reserveCapacity(rows.count + 3)
        if !drawn.earlier, feed.olderRefused {
            items.append(ChatItem(id: ChatScroll.older, look: .line("refused")))
        } else if !messages.isEmpty, feed.hasOlder || drawn.earlier {
            // Earlier ones load as the reader reaches the top.
            items.append(ChatItem(id: ChatScroll.older, look: .line("older \(feed.loadingOlder || drawn.earlier)")))
        }
        // A new group has its agents' joining to show, and still nothing to read.
        if messages.isEmpty, drawn.lines.isEmpty || feed.group != nil, let empty = emptyKind(away: gone?.host, starting: starting) {
            items.append(ChatItem(id: "~empty", look: .line(empty)))
        }
        let newest = messages.last?.id
        let running = info?.state == .running
        let collapsed = Set(model.collapsed)
        let current = found.indices.contains(match) ? found[match] : nil
        let speaking = model.speaker.current?.id
        let plan = feed.progress
        // An ended agent hears no answer either while its sandbox is down.
        let readOnly = gone != nil || info?.sandbox?.stateLabel != nil
        let asked = Dictionary(grouping: feed.group?.asks ?? [], by: \.row)
        items += LogItems.lines(drawn.lines[""])
        for (index, row) in rows.enumerated() {
            let start = row.messages[0]
            var look = RowLook(row: Self.steady(row))
            if drawn.days[index] { look.day = start.date }
            let ids = row.messages.map(\.id)
            look.first = drawn.looks[start.id]?.first ?? true
            look.last = drawn.looks[start.id]?.last ?? true
            look.thread = drawn.threads[start.id]
            look.routine = drawn.routine[start.id]
            look.routineOpen = openRuns.contains(start.id)
            if let newest, ids.contains(newest) {
                look.latest = newest
                look.running = running
            }
            for message in row.messages {
                look.looks[message.id] = drawn.looks[message.id]
                if collapsed.contains(message.id) { look.collapsed.insert(message.id) }
                if let progress = message.progress, let plan, plan.id == progress.id {
                    for phase in progress.phases {
                        for item in phase.items where plan.item(item.id) != nil { look.replies.insert(item.id) }
                    }
                }
            }
            if let current, ids.contains(current) { look.match = current }
            if let highlighted, ids.contains(highlighted) { look.highlighted = highlighted }
            if let speaking, ids.contains(speaking) { look.speaking = speaking }
            look.shared = info?.shared
            look.readOnly = readOnly
            look.marked = Self.marked(row, drawn.interrupted)
            look.unlogged = row.messages.contains(where: \.unlogged)
            look.tools = Self.toolState(row, topic: topic, details: model.toolDetails)
            let asks = row.messages.contains { message in
                look.looks[message.id].map { message.takesAnswer($0, shared: look.shared, readOnly: look.readOnly) } ?? false
            }
            items.append(ChatItem(id: row.id, revision: Self.revision(row, look), look: .row(look), asks: asks))
            for message in row.messages {
                guard let n = message.inGroup?.n else { continue }
                items += (asked[n] ?? []).map { AskLook($0, $0.card.map { model.feed($0) }).item }
            }
            items += LogItems.lines(drawn.lines[row.id])
        }
        // This device ended the turn: said under its last message, until a newer one
        // or until the server marks that message itself.
        let lastMarked = messages.last.map { drawn.interrupted.contains($0.id) } ?? false
        if let topic, let at = model.interrupted[topic], !messages.contains(where: { $0.date > at }), !lastMarked {
            items.append(ChatItem(id: "~interrupted", look: .line("interrupted")))
        }
        // Its history is not read yet, or could not be: said below what it has, where the chat
        // opens, as what it lacks is most often its newest.
        if !feed.isLogged, let lacks = info?.lacks, lacks != .missing, !messages.isEmpty {
            items.append(ChatItem(id: "~history", look: .line("history \(lacks)")))
        }
        return items
    }

    /// What an empty chat shows, by name; nil while its rows are on their way.
    private func emptyKind(away: WireTopicWorker?, starting: Bool) -> String? {
        if !feed.isLogged {
            if let lacks = info?.lacks { return "history \(lacks)" }
            if let topic, model.awaitingHistory.contains(topic) { return "loading history" }
        }
        // Its start shows above the composer.
        if starting { return "starting" }
        // Nothing yet while what this phone keeps of it is read.
        if !feed.isRead { return feed.log?.live?.says.instead.map { "log \($0)" } }
        if let info, model.shownState(info) == .starting { return "starting state" }
        // Before the first sync, an empty chat is one not loaded yet; one with older messages asks for them.
        if (!model.isOnline && !model.synced) || feed.hasOlder { return "loading" }
        if let away {
            return "away \(away.name)"
        }
        return "none \(info?.ended == nil)"
    }

    /// One entry of the chat's list, as its look says.
    @ViewBuilder func cell(_ item: ChatItem) -> some View {
        Group {
            switch item.look {
            case .row(let look): rowView(look).coordinateSpace(.named(CardSpace.name)).environment(\.chatRowID, look.row.id)
            case .ask(let look):
                if let topic { AskRow(topic: topic, ask: look.line).coordinateSpace(.named(CardSpace.name)).environment(\.chatRowID, item.id) }
            case .line(let line): lineView(item.id, line)
            }
        }
        // At its own height, as a message (`MessageRow`) and each of its parts (`MessageParts`) are: given one,
        // isim measures a stack three times over for every stack around it.
        .fixedSize(horizontal: false, vertical: true)
        .padding(.horizontal, Quiet.Metrics.chatEdge)
        .frame(maxWidth: .infinity)
    }

    @ViewBuilder private func lineView(_ id: String, _ line: String) -> some View {
        switch id {
        case "~history":
            if let info, info.lacks != nil { ChatHistoryRow(topic: info) }
        case ChatScroll.older where line == "refused":
            Button("Earlier messages couldn't be read · Try again") { model.loadOlder(topic) }
                .buttonStyle(ChatButtonStyle(fills: false))
                .frame(maxWidth: .infinity, minHeight: 44)
                .accessibilityIdentifier("log-older")
        case ChatScroll.older:
            OlderRow(loading: line.hasSuffix("true"))
        case "~interrupted":
            InterruptedMark()
        default:
            if let line = LogItems.line(id, feed.rows(options(rows: window)) { model.rows(topic, $0) }.lines) {
                LogItems.view(line)
            } else {
                emptyView(line)
            }
        }
    }

    @ViewBuilder private func emptyView(_ kind: String) -> some View {
        if kind.hasPrefix("history"), let info, info.lacks != nil {
            ChatHistoryUnavailable(topic: info)
                .padding(.top, 80)
        } else if kind.hasPrefix("log"), let instead = feed.log?.live?.says.instead {
            LogEmpty(notice: instead, again: readAgain).padding(.top, instead.loading ? 120 : 80)
        } else if kind == "loading history" {
            ProgressView("Loading history")
                .padding(.top, 120)
        } else if kind == "starting" {
            // Its start's card says so, over the message box.
            Color.clear.frame(height: 120)
        } else if kind == "starting state" {
            ProgressView(AgentState.starting.label)
                .padding(.top, 120)
        } else if kind == "loading" {
            ProgressView("Loading messages")
                .padding(.top, 120)
        } else if kind.hasPrefix("away"), let away = model.unreachableWorker(info) {
            EmptyState(
                "\(away.name) can't be reached",
                "Its messages show once it can be reached again.")
                .padding(.top, 80)
        } else {
            EmptyState("No messages yet", feed.group.map { $0.closed ? nil : "Name an agent with @ to ask it." } ?? (info?.ended == nil ? "Send a prompt to start." : nil))
                .padding(.top, 80)
        }
    }

    /// A row, with a day header above it where the day changes.
    @ViewBuilder private func rowView(_ look: RowLook) -> some View {
        VStack(spacing: 2) {
            if let day = look.day { DayHeader(date: day) }
            switch look.row {
            case .message(let message):
                if let run = look.routine {
                    RoutineRunRow(
                        run: run, open: look.routineOpen, readOnly: look.readOnly,
                        toggle: { toggleRun(run.id) }, reading: { reading = $0 })
                } else {
                    messageRow(message, look, first: look.first)
                }
            }
            if look.unlogged { UnloggedMark() }
            // Where an app interrupted the turn, kept with the chat for every device.
            if look.marked { InterruptedMark() }
        }
    }

    @ViewBuilder private func messageRow(_ message: Message, _ look: RowLook, first: Bool) -> some View {
        if let drawn = look.looks[message.id] { messageRow(message, drawn, look, first: first) }
    }

    private func messageRow(_ message: Message, _ drawn: MessageLook, _ look: RowLook, first: Bool) -> some View {
        let above = ChatBubble.above(first: first)
        return MessageRow(
            message: message, look: drawn,
            latest: message.id == look.latest, running: message.id == look.latest && look.running,
            reply: { replyTo = $0 }, open: { reading = $0 },
            toggle: { toggleCollapsed(message.id) }, thread: look.thread,
            collapsed: look.collapsed.contains(message.id), shared: look.shared,
            readOnly: look.readOnly, speaking: look.speaking == message.id
        )
        .equatable()
        .padding(.top, above)
        .overlay {
            if look.match == message.id {
                RoundedRectangle(cornerRadius: Quiet.Metrics.cardRadius, style: .continuous)
                    .strokeBorder(Color.app, lineWidth: 2)
                    .padding(.top, above)
                    .allowsHitTesting(false)
            }
        }
        .background {
            // The reply a reference opened, lit up for a moment.
            if look.highlighted == message.id {
                RoundedRectangle(cornerRadius: Quiet.Metrics.cardRadius, style: .continuous)
                    .fill(Color.app.opacity(0.16))
                    .padding(.top, above)
                    .padding(-6)
                    .allowsHitTesting(false)
                    .transition(.opacity)
                    .accessibilityIdentifier("reference-highlight")
            }
        }
        .id(message.id)
    }

    /// A row UIKit draws (`ChatBubble`): one message shown plainly, not lit up by a search,
    /// a reference, or the speaker, with no question thread around it.
    func native(_ item: ChatItem) -> ChatBubble.Row? {
        guard case .row(let look) = item.look, case .message(let message) = look.row, look.match != message.id,
            look.highlighted != message.id, look.routine == nil, !look.marked, !look.unlogged, look.speaking != message.id, look.thread == nil,
            // Who wrote it in a group, and what of it is not to be had, stand with it.
            let drawn = look.looks[message.id], drawn.writer == nil, drawn.marks.isEmpty
        else { return nil }
        let sender = message.origin?.topic.flatMap { model.listing.topics[$0] != nil ? $0 : nil }
        return ChatBubble.Row(
            message: message, look: drawn, day: look.day,
            collapsed: look.collapsed.contains(message.id), active: message.id == look.latest && look.running,
            hidesToolCalls: !showToolCalls, dark: colorScheme == .dark, sender: sender, replies: look.replies, names: names(message))
    }

    /// The chats a plan's items link to, by their names here.
    private func names(_ message: Message) -> [String: String] {
        guard let progress = message.progress else { return [:] }
        var names: [String: String] = [:]
        for phase in progress.phases {
            for item in phase.items {
                if let topic = item.link?.topic { names[topic] = model.listing.displayName(topic) }
            }
        }
        return names
    }

    /// What the rows UIKit draws do, as `MessageRow` does.
    var bubbleActions: ChatBubble.Actions {
        ChatBubble.Actions(
            reply: { replyTo = $0 },
            read: { reading = $0 },
            toggle: { toggleCollapsed($0) },
            think: { [model, puller] id in
                // The list holds the thoughts opened.
                puller.holdPlace(in: rowId(for: id), opens: !model.isCollapsed(id))
                model.toggleCollapsed(id)
            },
            listen: { [model, showToolCalls] message in
                let text = model.state.spokenText(message, toolCalls: showToolCalls)
                if !model.speaker.speak(message, text: text, server: model.state.narrationText(message)) { model.toast = .init(text: "Nothing to read aloud") }
            },
            open: { [model, topic] url, refs in model.openLink(url, refs: refs, from: topic) },
            chat: { [model] topic in
                Haptics.select()
                model.push(.topic(topic))
            },
            replyItem: { item in
                replyTo = nil
                replyItem = item
            })
    }

    /// Scrolls to a search match; one inside a folded run opens the run first.
    func showMatch(_ id: String) {
        let drawn = feed.rows(options(rows: window)) { model.rows(topic, $0) }
        if let run = drawn.run(holding: id), !openRuns.contains(run) {
            var transaction = Transaction()
            transaction.disablesAnimations = true
            withTransaction(transaction) { openRuns.insert(run) }
        }
        puller.scroll(to: rowId(for: id), center: true, animated: true)
    }

    /// A message drawn here.
    private func message(_ id: String) -> Message? {
        feed.rows(options(rows: window)) { model.rows(topic, $0) }.rows.lazy.flatMap(\.messages).first { $0.id == id }
    }

    /// The entry a message shows in: its own row, or its folded run's.
    func rowId(for message: String) -> String {
        let drawn = feed.rows(options(rows: window)) { model.rows(topic, $0) }
        if let run = drawn.run(holding: message) { return run }
        let rows = drawn.rows
        return rows.first { row in row.messages.contains { $0.id == message } }?.id ?? message
    }
}

extension ChatView {
    /// Rows render their text one at a time on this thread. The newest rows not ready
    /// yet render here first on every core, once per message until the chat's messages
    /// change; the rest render in the background, and as the reader scrolls to them
    /// (`prefetch`).
    func prerender(_ rows: [ChatRow]) {
        let pending = rows.flatMap(\.messages)
            .filter { !feed.prerendered.contains($0.id) }
        guard !pending.isEmpty else { return }
        // In the background, newest first: what shows first. Never on the main thread
        // while the chat draws, as a page of older rows arrives mid-scroll.
        Prerender.soon(pending.reversed())
        // A reply being written grows: keep it out of `prerendered` so only it renders again.
        feed.prerendered.formUnion(pending.filter { !$0.writing }.map(\.id))
    }

    /// The messages of entries about to show, rendered in the background.
    func prefetch(_ ids: [String]) {
        let wanted = Set(ids)
        let rows = feed.rows(options(rows: window)) { model.rows(topic, $0) }.rows
        let messages = rows.filter { wanted.contains($0.id) }.flatMap(\.messages)
        Prerender.soon(messages)
    }

    /// Messages matching the in-chat search, oldest first.
    func matches(in messages: [Message], runs: [String: RoutineRun] = [:]) -> [String] {
        guard let finding, finding.trimmingCharacters(in: .whitespaces).count >= 2 else { return [] }
        // A folded run's messages are searched in its place, in chat order.
        var ids: [String] = []
        for shown in messages {
            for message in runs[shown.id]?.messages ?? [shown] where !message.writing {
                let text: String = message.text + "\n" + (message.transcript ?? "")
                if text.range(of: finding, options: [.caseInsensitive, .diacriticInsensitive]) != nil { ids.append(message.id) }
            }
        }
        return ids
    }

    /// Shows the reply a reference link opened in this chat: held, even if
    /// older than the page shown, scrolled to the middle and lit up for a
    /// moment; with no reply to show, the chat's end.
    func reveal() {
        guard let target = model.referenceTarget, target.topic == topic, feed.isRead else { return }
        model.reachedReference(target.id)
        let named = target.message ?? target.anchor.flatMap { model.reply(anchored: $0, in: target.topic) }
        let held = { (id: String) in
            feed.isLogged ? model.state.drawnIndex(target.topic, id: id) : messages.lastIndex { $0.id == id }
        }
        guard let id = named, let index = held(id) else {
            puller.follow()
            return
        }
        // Rows from it to the end and a few above it for context.
        let needed = max(model.rowCount(topic, from: index - 3, options(rows: window)), Self.page)
        if needed > window {
            var transaction = Transaction()
            transaction.disablesAnimations = true
            withTransaction(transaction) { shown = needed }
        }
        // A message folded in a routine run opens it first, drawn at the window the jump needs.
        if let run = model.state.run(holding: id, topic, options(rows: max(needed, window))) {
            var transaction = Transaction()
            transaction.disablesAnimations = true
            withTransaction(transaction) { openRuns.insert(run) }
        }
        // Scrolled to once its row is in the list.
        puller.scroll(to: rowId(for: id), center: true, animated: false)
        Task { @MainActor in
            withAnimation(.easeIn(duration: 0.2)) { highlighted = id }
            try? await Task.sleep(nanoseconds: 2_000_000_000)
            withAnimation(.easeOut(duration: 0.6)) { if highlighted == id { highlighted = nil } }
        }
    }

    /// Opens or folds a routine run; where the reader is stays.
    func toggleRun(_ id: String) {
        Haptics.select()
        puller.holdPlace(in: rowId(for: id), opens: false)
        withAnimation(.quietMotion) {
            if !openRuns.insert(id).inserted { openRuns.remove(id) }
        }
    }

    /// Opens a message's text where it stands, or folds it, which shrinks the content under the reader: the message stays in view.
    func toggleCollapsed(_ id: String) {
        // One sent in the owner's place starts folded: for it the list holds those opened.
        let folds = model.isCollapsed(id) == (message(id)?.origin != nil)
        puller.holdPlace(in: rowId(for: id), opens: !folds)
        model.toggleCollapsed(id)
        guard folds else { return }
        Task { @MainActor in
            await Task.yield()
            puller.scroll(to: rowId(for: id), center: true, animated: true, keeps: true)
        }
    }

    /// More of the chat as the reader reaches its top: rows it holds past the
    /// window, else the chat's messages before the oldest held, asked of Vendetta.
    /// Laid out above what shows, they leave it where it is.
    func loadOlder() {
        let total = model.rowCount(topic, from: 0, options(rows: window))
        var transaction = Transaction()
        transaction.disablesAnimations = true
        if total > window {
            withTransaction(transaction) { shown = min(total, window + Self.page) }
            return
        }
        guard feed.hasOlder, !feed.loadingOlder else { return }
        withTransaction(transaction) { shown = total + Self.page }
        model.loadOlder(topic)
    }
}
