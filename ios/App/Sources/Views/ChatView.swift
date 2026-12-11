import VendettaKit
import SwiftUI
import UIKit
import os

/// A chat. Where one chat can take another's place, it is shown with `.id(topic)`:
/// its scroll view, tracker, and window are its own, never the last chat's.
struct ChatView: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    @State private var replyTo: Message?
    /// A Progress item replied to instead of a message: one reference at a time.
    @State private var replyItem: ProgressReply?
    @State private var chatWidth: CGFloat = 0
    /// How many of the newest rows are laid out, a folded run one of them;
    /// earlier ones load on request. Until set, the chat's opening (`window`).
    @State private var shown = 0
    static let page = 60
    /// A chat opens on its newest messages holding about this much text, two
    /// screens of long replies, and lays out the rest of its first page this
    /// much at a time once it shows: the stack lays out every row it holds, and
    /// fifteen long Markdown replies held the chat back from showing.
    static let openingText = 3000
    static let growingText = 8000

    /// How many rows are laid out: those set, or the opening's.
    private var window: Int { shown > 0 ? shown : Self.opening(messages, rows: rowsFrom) }

    /// The rows the chat's messages from the `index`th on draw.
    private func rowsFrom(_ index: Int) -> Int { model.rowCount(topic, from: index, options(rows: 0)) }

    /// The rows a chat opens on: those its newest messages holding about
    /// `openingText` draw, as `rows` counts them from a message on. Unfolded,
    /// a message draws a row for each response, and a window of two rows
    /// under one of three responses would start past every message.
    static func opening(_ messages: [Message], rows: (Int) -> Int) -> Int {
        rows(max(0, messages.count - filling(messages, from: 0, text: openingText)))
    }

    /// How many messages, back from the `from`th newest, hold about `text` of text; at least two.
    static func filling(_ messages: [Message], from: Int, text: Int) -> Int {
        var total = 0
        var count = 0
        var index = messages.count - 1 - from
        while index >= 0 && total < text {
            total += max(messages[index].text.count, 200)
            count += 1
            index -= 1
        }
        return max(count, 2)
    }
    /// When the oldest row always laid out was sent: the first the chat opened on.
    /// Rows from it on are laid out eagerly, those above lazily; nil until the
    /// chat has rows, when the opening's all are.
    @State private var eagerFrom: Int64?
    /// Rows always laid out at most, while the reader follows the newest: past it,
    /// only the newest `eagerKept` are.
    static let eagerMost = 40
    static let eagerKept = 20
    /// A chat of this many rows or fewer has them all laid out lazily: its lazy stack draws
    /// every row of a chat this short, and one stack of them all costs isim seconds a frame.
    static let eagerFew = 8
    /// A new list for the chat, after its lazy stack left the screen blank (`PullTracker.rebuild`).
    @State private var listGeneration = 0

    /// Whether a new newest message takes the chat to its end: while it follows, or one
    /// this device just sent. Owner messages from elsewhere (another device, a relay,
    /// an agent's send to the Master) leave a scrolled-up reader where they are.
    static func follows(_ newest: Message?, following: Bool) -> Bool {
        following || newest?.id.hasPrefix("local-") == true
    }

    /// Where the rows laid out together start among `rows`: none in a chat of `eagerFew` rows
    /// or fewer, else from `eagerStart`.
    static func eagerIndex(_ rows: [ChatRow], from: Int64?) -> Int {
        rows.count <= eagerFew ? rows.count : eagerStart(rows, from: from)
    }

    /// Where the rows always laid out start among `rows`: the first sent at or after `from`.
    static func eagerStart(_ rows: [ChatRow], from: Int64?) -> Int {
        guard let from else { return 0 }
        return rows.firstIndex { $0.messages[0].ts >= from } ?? rows.count
    }

    /// Laying out the rest of the first page; meanwhile the chat stays at its end.
    @State private var growing = true
    @State private var confirmStop = false
    /// Force stop, asked once its agent ran on after a Stop.
    @State private var confirmForceStop = false
    /// Now, ticking while its agent is stopping, so Stop's label counts.
    @State private var stopNow = Date()
    /// A Restart the worker refused as busy, asking to force it.
    @State private var restartAsking: String?
    @State private var confirmDelete = false
    @State private var renaming = false
    @State private var picturing = false
    @State private var inspecting = false
    /// A manager's team model and effort, open.
    @State private var choosingTeam = false
    /// A new agent in this manager's team, its screen open.
    @State private var addingToTeam = false
    @State private var choosingManagers = false
    /// The menu's Refresh, shown like a pull.
    @State private var refreshes = 0
    @State private var puller = PullTracker()
    @State private var reading: Message?
    @State private var photos = false
    /// Searching inside this chat: the query and which match is shown.
    @State private var finding: String?
    @State private var match = 0
    /// What agents write between a prompt and the final reply folds into one row, in every chat.
    @AppStorage(ChatView.foldKey) private var foldSetting = false
    /// The agents' thinking in chats, on this device.
    @AppStorage(ChatView.thinkingKey) private var thinkingSetting = true
    /// The tool calls agents made, between their responses, on this device.
    @AppStorage(ChatView.toolCallsKey) private var toolCallsSetting = true
    /// Simple mode shows messages and replies: what agents write between them
    /// folds, and thinking and tool calls stay out, whatever Advanced's settings say.
    private var foldResponses: Bool { model.simple || foldSetting }
    private var showThinking: Bool { !model.simple && thinkingSetting }
    private var showToolCalls: Bool { !model.simple && toolCallsSetting }
    /// Folded runs opened in this chat.
    @State private var unfolded: Set<String> = []
    /// A pinned page open full screen.
    @State private var openPage: PageRef?
    /// The list of the chat's pinned pages, opened from its bar.
    @State private var pinsOpen = false
    /// The reply a reference link opened, highlighted for a moment.
    @State private var highlighted: String?
    static let foldKey = "foldResponses"
    static let thinkingKey = "showThinking"
    static let toolCallsKey = "showToolCalls"
    @Environment(\.dynamicTypeSize) private var typeSize

    /// This chat's part of the state: the chat redraws when it changes, not when any chat does.
    private var feed: ChatFeed { model.feed(topic) }
    private var info: Topic? { feed.topic }

    private var messages: [Message] { feed.messages }

    /// How this chat shows its newest `rows` rows. Searching shows every
    /// message, so each match can be scrolled to.
    private func options(rows: Int) -> RowsOptions {
        RowsOptions(
            rows: rows, showThinking: showThinking, showToolCalls: showToolCalls,
            foldResponses: foldResponses && finding == nil, running: info?.state == .running)
    }

    private var chatMedia: [MediaItem] { feed.media }

    /// At the newest message, as the chat's UIKit scroll view has it; a chat
    /// opens there. Reading earlier messages never follows new ones.
    private var atBottom: Bool { puller.nearEnd }

    private static func marked(_ row: ChatRow, _ marks: Set<String>) -> Bool {
        row.messages.contains { marks.contains($0.id) }
    }

    var body: some View {
        // The chat redraws as its messages change.
        let all = messages
        // Out of reach: neither working nor taking input until the coordinator is back.
        let away: WireTopicWorker? = model.unreachableWorker(info)
        let running: Bool = info?.state == .running && away == nil
        // Simple: a message sent into a chat whose agent had exited resumes it, quietly "Starting…".
        // A new agent's start shows in its own bar until it is ready, and the composer queues meanwhile.
        let starting = info?.starting == true
        let resuming = !running && !starting && model.simple
            && info.map { SimpleState.working(state: model.shownState($0), messages: all, now: Date()) } == true
        // At its provider's usage limit: its own bar says until when.
        let limited: Bool = info?.state == .limited && away == nil && !starting
        // The message box draws its own rule only with no bar above it.
        let ruled: Bool = !(running || resuming || starting || limited || feed.progress != nil)
        let title = feed.title
        // The window, each response on its own, albums, a question's resolved
        // pages as one card, folded runs, and the running turn's status, which
        // shows in a bar above the composer, not in the list.
        let drawn = feed.rows(options(rows: window)) { model.rows(topic, $0) }
        let messages = drawn.shown
        let threads = drawn.threads
        let found = matches(in: messages)
        let rows = drawn.rows
        // The running turn's run: nothing the owner or a final reply said follows it.
        let working = drawn.working
        // Where an app interrupted a turn: under the last shown message at or before it.
        let interruptMarks = drawn.interrupted
        let lastMarked = messages.last.map { interruptMarks.contains($0.id) } ?? false
        let _ = prerender(rows)
        ScrollViewReader { proxy in
            ScrollView {
                // Lazy: the keyboard, the message box growing, or a bar changing the
                // chat's height lays out only the rows on screen, not every row loaded.
                // The tracker keeps the end, or the row the reader reads, in place as
                // rows above settle from their estimated heights.
                LazyVStack(spacing: 2) {
                    // Its history could not be read: said above what it has, never an empty chat.
                    if let info, let history = info.history, !messages.isEmpty {
                        ChatHistoryRow(history: history) { model.retryHistory(info.id) }
                    }
                    if drawn.earlier {
                        Button {
                            shown = window + Self.page
                        } label: {
                            Label("Show earlier messages", systemImage: "arrow.up.circle")
                                .font(.subheadline.weight(.medium))
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .padding(.vertical, 8)
                    } else if model.hasOlder(topic) {
                        // Vendetta holds older ones: they load as the reader reaches the top.
                        OlderRow(loading: model.loadingOlder(topic))
                    }
                    if messages.isEmpty, let info, let history = info.history {
                        ChatHistoryUnavailable(history: history) { model.retryHistory(info.id) }
                            .padding(.top, 80)
                    } else if messages.isEmpty, let topic, model.awaitingHistory.contains(topic) {
                        ProgressView("Loading history")
                            .padding(.top, 120)
                    } else if messages.isEmpty && starting {
                        // Its start shows above the composer.
                        Color.clear.frame(height: 120)
                    } else if messages.isEmpty, let info, model.shownState(info) == .starting {
                        ProgressView(AgentState.starting.label)
                            .padding(.top, 120)
                    } else if messages.isEmpty && !model.isOnline && !model.synced {
                        // Before the first sync, an empty chat is one not loaded yet.
                        ProgressView("Loading messages")
                            .padding(.top, 120)
                    } else if messages.isEmpty, let away, !model.hasOlder(topic) {
                        ContentUnavailableView(
                            "\(away.name) can't be reached", systemImage: "server.rack",
                            description: model.pairedWorker != nil ? nil
                                : Text(model.unreachableDirect ? "Its messages show once the coordinator is back." : "Its messages show once it links again."))
                            .padding(.top, 80)
                    } else if messages.isEmpty {
                        ContentUnavailableView(
                            "No messages yet", systemImage: "bubble.left.and.bubble.right",
                            description: info?.ended == nil ? Text("Send a prompt to start.") : nil)
                            .padding(.top, 80)
                    }
                    let byId = Dictionary(messages.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
                    // Approvals in a row share one panel.
                    let places = Approvals.places(rows.map { row in
                        if case .message(let message) = row { message.approval != nil } else { false }
                    })
                    let context = RowsContext(
                        rows: rows, messages: messages, byId: byId, found: found, threads: threads, places: places,
                        working: working, interruptMarks: interruptMarks)
                    let numbered = Array(rows.enumerated())
                    let eager = Self.eagerIndex(rows, from: eagerFrom)
                    ForEach(numbered[..<eager], id: \.element.id) { index, row in
                        chatRow(index, row, context, proxy: proxy)
                    }
                    // The newest rows are always laid out, those the chat opened on and every
                    // one since: whatever offset SwiftUI's lazy stack goes by at the end, the
                    // rows there are drawn, and a chat at its end is never blank.
                    VStack(spacing: 2) {
                        ForEach(numbered[eager...], id: \.element.id) { index, row in
                            chatRow(index, row, context, proxy: proxy)
                        }
                        // This device ended the turn: said under its last message, until a newer one
                        // or until the server marks that message itself.
                        if let topic, let at = model.interrupted[topic], !messages.contains(where: { $0.date > at }),
                            !lastMarked
                        {
                            InterruptedMark()
                        }
                        Color.clear.frame(height: 1).id("bottom")
                    }
                }
                // On the stack, which stays laid out wherever the reader scrolls.
                .background(ScrollViewProbe(found: { puller.attach($0) }, shown: { puller.covered = !$0 }))
                .scrollTargetLayout()
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .coordinateSpace(name: PullTracker.space)
            }
            .chatAnchor(keepingEnd: puller.keepsEnd)
            .id(listGeneration)
            #if DEBUG
                // UI tests read how many frames showed a following chat away from its end;
                // only theirs (MUX_FRAME_PROBE): isim redraws the whole chat at each of its ticks.
                .overlay(alignment: .topLeading) {
                    if VendettaApp.testing && PullTracker.probesFrames {
                        TimelineView(.periodic(from: .now, by: 0.25)) { _ in
                            Text(puller.frames).font(.system(size: 2)).opacity(0.02)
                                .accessibilityIdentifier("chat-frames")
                        }
                        .onAppear { puller.watchFrames() }
                    }
                }
            #endif
            .background { Quiet.paper.ignoresSafeArea() }
            .environment(\.chatScroll, puller)
            .onAppear {
                puller.reveal = { id in
                    if let id { proxy.scrollTo(id, anchor: .top) } else { proxy.scrollTo("bottom", anchor: .bottom) }
                }
                puller.rebuild = {
                    listGeneration += 1
                    puller.follow(settling: 1)
                }
                if growing { puller.growingAbove = true }
                settle(proxy)
                grow()
            }
            .onChange(of: model.referenceTarget?.id, initial: true) { _, _ in reveal(proxy) }
            .onChange(of: rows.isEmpty, initial: true) { _, empty in
                puller.holdsRows = !empty
                if eagerFrom == nil, let first = rows.first { eagerFrom = first.messages[0].ts }
            }
            .onChange(of: rows.count) { _, count in
                // A chat followed for long keeps only its newest rows always laid out.
                if puller.following, count - Self.eagerStart(rows, from: eagerFrom) > Self.eagerMost {
                    eagerFrom = rows[count - Self.eagerKept].messages[0].ts
                }
            }
            .onChange(of: puller.nearTop) { _, near in
                if near { loadOlder() }
            }
            .onChange(of: model.loadingOlder(topic)) { was, loading in
                guard was, !loading else { return }
                // Laid out above what shows, they leave it in place; a short page
                // still at the top asks for the next.
                Task { @MainActor in
                    try? await Task.sleep(nanoseconds: 400_000_000)
                    if !growing { puller.growingAbove = false }
                    if puller.nearTop { loadOlder() }
                }
            }
            .scrollDismissesKeyboard(.interactively)
            .modifier(PullUpToRefresh(trigger: refreshes, tracker: puller) { await model.refreshAll() })
            .onChange(of: found) { _, found in
                // A new search starts at the newest match.
                match = max(0, found.count - 1)
                if let newest = found.last {
                    puller.release()
                    withAnimation(.snappy) { proxy.scrollTo(newest, anchor: .center) }
                }
            }
            .onChange(of: messages.last?.id) { previous, _ in
                // Measured before the new message is laid out.
                let wasAtBottom = puller.following
                if previous == nil || messages.last?.isHistory == true {
                    // History fills in at once, already at the end, rather than scrolling past.
                    if wasAtBottom { settle(proxy) }
                } else if Self.follows(messages.last, following: wasAtBottom) {
                    follow(proxy)
                }
                if model.isViewing(topic) { model.markRead(topic) }
            }
            .onChange(of: rows.last?.id) { previous, _ in
                // Scrolled up, the window keeps its top row as rows arrive below:
                // a new message, or a response of the running turn.
                guard previous != nil, !puller.following else { return }
                var transaction = Transaction()
                transaction.disablesAnimations = true
                withTransaction(transaction) { shown = window + 1 }
            }
            .onChange(of: messages.last?.text) { _, _ in
                // A growing last message (live progress) keeps the bottom in view.
                if puller.following { follow(proxy, animated: false) }
            }
            .overlay(alignment: .bottomTrailing) {
                if !atBottom {
                    JumpButton(unread: feed.unread) {
                        if puller.attached {
                            puller.jumpToEnd()
                            settleJump()
                        } else {
                            withAnimation(.snappy) { proxy.scrollTo("bottom", anchor: .bottom) }
                        }
                    }
                    .padding(16)
                    .transition(.scale.combined(with: .opacity))
                }
            }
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
                    if finding != nil {
                        FindBar(
                            query: Binding(get: { finding ?? "" }, set: { finding = $0 }),
                            count: found.count, index: match,
                            move: { step in
                                guard !found.isEmpty else { return }
                                match = (match + step + found.count) % found.count
                                puller.release()
                                withAnimation(.snappy) { proxy.scrollTo(found[match], anchor: .center) }
                            },
                            done: { finding = nil })
                    }
                    ConnectionBanner()
                    if let info, info.state == .approval {
                        ChatApprovalBanner(
                            info: info,
                            answerable: model.unreachableWorker(info) == nil
                                && messages.contains { $0.approval != nil && $0.approval?.decision == nil && $0.showsButtons(shared: info.shared) })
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
            }
            // The chat's width, which the bars below never change: the Progress line fits itself to it.
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { chatWidth = $0 }
            .safeAreaInset(edge: .bottom, spacing: 0) {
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
                    // While the agent works, the working line counts what is queued.
                    if let topic, feed.queued, !running {
                        QueueBar(topic: topic)
                            .transition(.opacity)
                    }
                    if let info, starting {
                        StartBar(topic: info)
                            .transition(.opacity)
                    }
                    // On an older build of its harness: which, and Restart.
                    if let info, let line = model.updateLine(info), !starting {
                        UpdateBar(
                            text: line, canRestart: info.access.manages && model.unreachableWorker(info) == nil,
                            restarting: model.restarting.contains(info.id)
                        ) { requestRestart(info.id, asking: $restartAsking, model: model) }
                            .transition(.opacity)
                    }
                    // At its usage limit: when it can work again; messages still send.
                    if limited {
                        UsageLimitBar(resetsMs: info?.limitResetsMs)
                            .transition(.opacity)
                    }
                    // Its subagents, whatever its state: background ones outlive a turn.
                    SubagentsBar(feed: feed)
                    // Working, and the agent's Progress while it has one, all done included.
                    if running || resuming || feed.progress != nil {
                        WorkingBar(
                            working: running || resuming, progress: feed.progress, width: chatWidth,
                            queued: feed.queued && (running || resuming) ? topic : nil, turn: { feed.messages },
                            label: running ? "Working" : AgentState.starting.label,
                            background: running ? info?.background : nil,
                            started: running ? info?.turnStartedMs : nil
                        ) {
                            if (running || resuming) && model.voiceMode?.topic != topic && !model.callTalks(to: topic) {
                                ComposerModes(topic: topic, compact: true)
                            }
                        }
                            .transition(.opacity)
                    }
                    if let call = model.voiceCall, model.callTalks(to: topic) {
                        VoiceCallBar(call: call)
                            .transition(.opacity)
                    } else if let voice = model.voiceMode, voice.topic == topic {
                        VoiceModeBar(voice: voice)
                            .transition(.opacity)
                    } else if let ended = info?.ended {
                        // Its conversation can't continue: said before anything is written.
                        EndedComposerNote(note: ended) { confirmDelete = true }
                    } else if let away {
                        UnreachableComposerNote(note: model.unreachableNote(away.name))
                    } else if let note = info?.access.composerNote {
                        // A Viewer, or a sharer who cannot be reached: nothing to send.
                        SharedComposerNote(note: note)
                    } else {
                        Composer(
                            topic: topic, replyTo: $replyTo, replyItem: $replyItem, running: running,
                            queues: info?.startView()?.queues == true, showsModes: !running && !starting,
                            ruled: ruled)
                    }
                }
                .animation(.quietMotion, value: running || resuming)
                .animation(.quietMotion, value: starting)
                .animation(.quietMotion, value: limited)
                .animation(.quietMotion, value: feed.progress == nil)
                .animation(.quietMotion, value: model.speaker.current?.id)
                .animation(.quietMotion, value: model.voiceMode?.topic)
                .animation(.quietMotion, value: model.voiceCall == nil)
                // The bars and message box growing must not cover the newest message.
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { _ in
                    if puller.following { follow(proxy, animated: false) }
                }
            }
        }
        .sheet(item: $reading) { MessageReader(message: $0) }
        .fullScreenCover(item: $openPage) { PageViewer(page: $0, topic: topic).environment(model) }
        .onChange(of: info?.pins.count ?? 0) { _, count in
            if count < 2 { pinsOpen = false }
        }
        .sheet(isPresented: $photos) { ChatPhotos(items: chatMedia.filter(\.blob.isMedia)) }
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
        .toolbar {
            ToolbarItem(placement: .principal) {
                // The system bar keeps a title item it already shows, at the size it
                // first had: a new name, as after a rename, or a new width builds a new one.
                ChatTitle(topic: topic, title: title, width: ChatTitle.width(in: chatWidth))
                    .id("\(title) \(Int(chatWidth))")
            }
            ToolbarItem(placement: .topBarTrailing) {
                ChatMenu(
                    topic: topic, running: running, stopNow: stopNow, photos: $photos, refreshes: $refreshes,
                    finding: $finding, inspecting: $inspecting, renaming: $renaming, choosingManagers: $choosingManagers,
                    choosingTeam: $choosingTeam, addingToTeam: $addingToTeam, picturing: $picturing, confirmStop: $confirmStop,
                    confirmForceStop: $confirmForceStop, confirmDelete: $confirmDelete, restartAsking: $restartAsking)
            }
        }
        .modifier(RenameAlert(topic: topic ?? "", title: title, isPresented: $renaming))
        .modifier(StopTicker(stoppingMs: info?.stoppingMs, now: $stopNow))
        .modifier(RestartConfirmation(topic: $restartAsking))
        .sheet(isPresented: $picturing) {
            if let topic { ChatPictureSheet(topic: topic).environment(model) }
        }
        .sheet(isPresented: $inspecting) {
            if let topic { AgentInfoSheet(topic: topic).environment(model) }
        }
        .sheet(isPresented: $choosingTeam) {
            if let topic { TeamChoicesSheet(topic: topic).environment(model) }
        }
        .sheet(isPresented: $choosingManagers) {
            if let topic { ManagersSheet(topic: topic).environment(model) }
        }
        .fullScreenCover(isPresented: $addingToTeam) {
            if let topic, let info = model.feed(topic).topic {
                NewChatScreen(project: model.listing.projectName(info), inTeam: topic).environment(model)
            }
        }
        .confirmationDialog(
            info?.declared != nil ? "Pause this agent?" : "Stop this agent?", isPresented: $confirmStop, titleVisibility: .visible
        ) {
            Button(info?.declared != nil ? "Pause agent" : "Stop agent", role: .destructive) {
                if let topic { Task { await model.stop(topic: topic) } }
            }
        } message: {
            Text(
                info?.declared != nil
                    ? StopWording(info).message : "The agent process exits; its conversation is kept and resumes with your next prompt.")
        }
        .confirmationDialog(StopWording.forceTitle, isPresented: $confirmForceStop, titleVisibility: .visible) {
            Button(StopWording.forceButton, role: .destructive) {
                if let topic { Task { await model.forceStop(topic: topic) } }
            }
        } message: {
            Text(StopWording.forceMessage)
        }
        .confirmationDialog(
            AgentDeletion.question([.chat(topic ?? "", title: title)]), isPresented: $confirmDelete, titleVisibility: .visible
        ) {
            Button("Delete", role: .destructive) {
                if let topic { Task { await model.delete([.chat(topic, title: title)]) } }
            }
        } message: {
            Text(AgentDeletion.message([.chat(topic ?? "", title: title)]))
        }
        .onAppear {
            model.pruneMarkDrafts()
            model.markRead(topic)
            model.sendPresence()
        }
        .onDisappear { model.sendPresence() }
        .onChange(of: foldResponses) { _, _ in unfolded = [] }
        .environment(\.hidesToolCalls, !showToolCalls)
        .sensoryFeedback(.impact(weight: .light), trigger: messages.last?.id)
    }

    /// What a chat's rows share as each is drawn.
    struct RowsContext {
        let rows: [ChatRow]
        let messages: [Message]
        let byId: [String: Message]
        let found: [String]
        let threads: [String: QuestionThread]
        let places: [GroupPlace]
        let working: Int?
        let interruptMarks: Set<String>
    }

    /// The `index`th row, with a day header above it where the day changes.
    @ViewBuilder func chatRow(_ index: Int, _ row: ChatRow, _ c: RowsContext, proxy: ScrollViewProxy) -> some View {
        let start = row.messages[0]
        if index == 0 || !Calendar.current.isDate(c.rows[index - 1].messages.last!.date, inSameDayAs: start.date) {
            DayHeader(date: start.date)
        }
        switch row {
        case .message(let message):
            let first = index == 0 || !Self.sameRun(c.rows[index - 1], row)
            let last = index == c.rows.count - 1 || !Self.sameRun(row, c.rows[index + 1])
            messageRow(
                message, first: first, last: last, latest: message.id == c.messages.last?.id,
                byId: c.byId, found: c.found, proxy: proxy, thread: c.threads[message.id], place: c.places[index])
        case .responses(let run):
            let active = index == c.working
            if unfolded.contains(row.id) {
                FoldedResponses(run: run, active: active, open: true) {
                    puller.holdPlace()
                    withAnimation(.quietMotion) { _ = unfolded.remove(row.id) }
                }
                .padding(.top, 8)
                .chatPlace(row.id, puller)
                .id(row.id)
                ForEach(Array(run.enumerated()), id: \.element.id) { offset, message in
                    let last = offset == run.count - 1 || !Self.sameRun(message, run[offset + 1])
                    messageRow(
                        message, first: false, last: last, latest: message.id == c.messages.last?.id,
                        byId: c.byId, found: c.found, proxy: proxy)
                }
            } else {
                FoldedResponses(run: run, active: active, open: false) {
                    puller.holdPlace()
                    withAnimation(.quietMotion) { _ = unfolded.insert(row.id) }
                }
                .padding(.top, 8)
                .chatPlace(row.id, puller)
                .id(row.id)
            }
        }
        // Where an app interrupted the turn, kept with the chat for every device.
        if Self.marked(row, c.interruptMarks) {
            InterruptedMark()
        }
    }

    func messageRow(
        _ message: Message, first: Bool, last: Bool, latest: Bool, byId: [String: Message], found: [String],
        proxy: ScrollViewProxy, thread: QuestionThread? = nil, place: GroupPlace = .none
    ) -> some View {
        MessageRow(
            message: message, target: message.replyTo.flatMap { byId[$0] },
            latest: latest, running: info?.state == .running,
            lastInRun: last, reply: { replyTo = $0 }, open: { reading = $0 },
            toggle: { toggleCollapsed(message.id, proxy) }, thread: thread, place: place,
            collapsed: model.isCollapsed(message.id), shared: info?.shared,
            readOnly: model.unreachableWorker(info) != nil
        )
        .equatable()
        .padding(.top, first ? 8 : 0)
        .overlay {
            if found.indices.contains(match), found[match] == message.id {
                RoundedRectangle(cornerRadius: 20, style: .continuous)
                    .strokeBorder(Color.app, lineWidth: 2)
                    .padding(.top, first ? 8 : 0)
                    .allowsHitTesting(false)
            }
        }
        .background {
            // The reply a reference opened, lit up for a moment.
            if highlighted == message.id {
                RoundedRectangle(cornerRadius: 20, style: .continuous)
                    .fill(Color.app.opacity(0.16))
                    .padding(.top, first ? 8 : 0)
                    .padding(-6)
                    .allowsHitTesting(false)
                    .transition(.opacity)
                    .accessibilityIdentifier("reference-highlight")
            }
        }
        .chatPlace(message.id, puller)
        .id(message.id)
    }
}

/// The chat's actions, in its bar: apart from the chat, as they read what changes
/// with any chat (the listing, unread chats), so those never redraw its messages.
struct ChatMenu: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    let running: Bool
    let stopNow: Date
    @Binding var photos: Bool
    @Binding var refreshes: Int
    @Binding var finding: String?
    @Binding var inspecting: Bool
    @Binding var renaming: Bool
    @Binding var choosingManagers: Bool
    @Binding var choosingTeam: Bool
    @Binding var addingToTeam: Bool
    @Binding var picturing: Bool
    @Binding var confirmStop: Bool
    @Binding var confirmForceStop: Bool
    @Binding var confirmDelete: Bool
    @Binding var restartAsking: String?
    @AppStorage(ChatView.foldKey) private var foldSetting = false
    private var info: Topic? { model.feed(topic).topic }

    var body: some View {
        Menu {
            let access = info?.access ?? ChatAccess(nil)
            // Its worker out of reach: read-only, its menu keeps what reads it, and the owner's mute and read marker.
            let away = model.unreachableWorker(info) != nil
            // Always first in an agent's chat, so it never moves; only a running turn can end.
            if let topic, access.drives, !model.simple, !away {
                Button { Task { await model.interrupt(topic: topic) } } label: {
                    Label("Interrupt", systemImage: "hand.raised")
                }
                .disabled(!running || model.interrupting.contains(topic))
            }
            if model.voiceModeOn && access.drives && !model.simple && !away {
                Button { model.startVoiceMode(topic: topic) } label: {
                    Label("Voice Mode", systemImage: "waveform")
                }
            }
            if !model.simple && !away {
                QuickActions(topic: topic, state: info?.state ?? .unknown)
            }
            Button { photos = true } label: { Label("Photos and Videos", systemImage: "photo.on.rectangle") }
            if !model.simple {
                Button { refreshes += 1 } label: { Label("Refresh", systemImage: "arrow.clockwise") }
            }
            Button { finding = "" } label: { Label("Search in Chat", systemImage: "magnifyingglass") }
            if topic != nil && !model.simple {
                Button { inspecting = true } label: { Label("Usage & Context", systemImage: "gauge.with.dots.needle.50percent") }
            }
            if !model.simple {
                // Stored as folding, which Off here turns on.
                Toggle(isOn: Binding(get: { !foldSetting }, set: { foldSetting = !$0 })) {
                    Label("Show In-Between Responses", systemImage: "rectangle.expand.vertical")
                }
            }
            if topic == nil {
                Button { model.send(text: "/agents", topic: nil) } label: { Label("Agents", systemImage: "person.3") }
            }
            if let topic {
                Divider()
                let muted = info?.muted == true
                Button { Task { await model.setMuted(topic: topic, !muted) } } label: {
                    Label(muted ? "Unmute" : "Mute", systemImage: muted ? "bell" : "bell.slash")
                }
                .disabled(model.muting.contains(topic))
                .accessibilityIdentifier(muted ? "chat-unmute" : "chat-mute")
                if away {
                    if model.hasUnread(chats: [topic]) {
                        Button { model.markRead(chats: [topic]) } label: {
                            Label(ChatAction.read.title, systemImage: ChatAction.read.symbol)
                        }
                        .accessibilityIdentifier("chat-read")
                    }
                } else {
                    PluginMenuItems(topic: topic, live: (info?.state ?? .unknown) != .exited)
                }
            }
            if let topic, access.manages, !away {
                // Auto-delete never removes the Master, so it is never kept.
                if let info, !info.master, !model.simple {
                    Button { Task { await model.setKept(topic: topic, !info.kept) } } label: {
                        Label(info.kept ? "Don’t Keep" : "Keep", systemImage: info.kept ? "bookmark.slash" : "bookmark")
                    }
                    .disabled(model.keeping.contains(topic))
                    .accessibilityIdentifier(info.kept ? "chat-unkeep" : "chat-keep")
                }
                // An ephemeral chat goes once idle; keeping it ends that, and back.
                if let info, !info.master, info.declared == nil {
                    let action: ChatAction = info.ephemeral ? .notEphemeral : .ephemeral
                    Button { Task { await model.setEphemeral(topic: topic, !info.ephemeral) } } label: {
                        Label(action.title, systemImage: action.symbol)
                    }
                    .disabled(model.keeping.contains(topic))
                    .accessibilityIdentifier(info.ephemeral ? "chat-not-ephemeral" : "chat-ephemeral")
                }
                // A declared agent is named in its file.
                if info?.master != true && info?.declared == nil {
                    Button { renaming = true } label: { Label("Rename…", systemImage: "pencil") }
                }
                if let info, !info.master, info.declared == nil, !model.simple {
                    Button { choosingManagers = true } label: {
                        Label(ChatAction.managers.title, systemImage: ChatAction.managers.symbol)
                    }
                    .accessibilityIdentifier("chat-managers")
                }
                // A manager's team may still hold unread chats while its own is open.
                if model.hasUnread(chats: [topic]) {
                    Button { model.markRead(chats: [topic]) } label: {
                        Label(ChatAction.read.title, systemImage: ChatAction.read.symbol)
                    }
                    .accessibilityIdentifier("chat-read")
                }
                if let info, info.manager, !info.master, !model.simple {
                    Button { choosingTeam = true } label: {
                        Label(ChatAction.teamChoices.title, systemImage: ChatAction.teamChoices.symbol)
                    }
                    .accessibilityIdentifier("chat-team-choices")
                    Button { addingToTeam = true } label: {
                        Label("New Agent in Team…", systemImage: "person.badge.plus")
                    }
                    .accessibilityIdentifier("chat-new-in-team")
                }
                if !model.simple {
                    Button { picturing = true } label: { Label("Change Picture…", systemImage: "face.smiling") }
                }
                if let declared = info?.declared, declared.startable, !model.simple {
                    Button {
                        Task { await model.startDeclared(folder: declared.folder, id: declared.id) }
                    } label: {
                        Label(ChatAction.start.title, systemImage: ChatAction.start.symbol)
                    }
                    .accessibilityIdentifier("chat-start-declared")
                }
                // Restart: it stops and resumes its conversation on the newest build; Advanced's.
                if let info, info.state != .exited, !info.starting, info.access.manages, !model.simple,
                    model.unreachableWorker(info) == nil
                {
                    Button { requestRestart(topic, asking: $restartAsking, model: model) } label: {
                        Label(ChatAction.restart.title, systemImage: ChatAction.restart.symbol)
                    }
                    .disabled(model.restarting.contains(topic))
                    .accessibilityIdentifier("chat-restart")
                }
                // Simple stops an agent only while it works, as the composer's Stop.
                if model.unreachableWorker(info) == nil, model.simple
                    ? info.map { $0.state == .running || $0.state == .starting } ?? false
                    : info?.state != .exited || info?.declared == nil
                {
                    let control = stopControl(info, now: stopNow)
                    if control.phase == "stop" {
                        Button(role: .destructive) { confirmStop = true } label: {
                            info?.declared != nil
                                ? Label("Pause agent", systemImage: "pause.circle") : Label("Stop agent", systemImage: "stop.circle")
                        }
                    } else {
                        // Stopping counts, then Force stop, which asks first.
                        Button(role: control.destructive ? .destructive : nil) { confirmForceStop = true } label: {
                            Label(control.label, systemImage: StopControlSymbol.of(control))
                        }
                        .disabled(control.action == nil)
                        .accessibilityIdentifier("chat-force-stop")
                    }
                }
                Button(role: .destructive) { confirmDelete = true } label: {
                    Label("Delete agent and chat…", systemImage: "trash")
                }
            }
        } label: {
            Image(systemName: "ellipsis.circle")
        }
        .accessibilityIdentifier("chat-actions")
    }
}

/// The chat's name and, below it, its state, in its bar: apart from the chat,
/// as they read what changes with any chat (project names, history), so those
/// never redraw its messages. As wide as the room between the bar's buttons, so
/// it stays centred and a long name truncates in every state.
struct ChatTitle: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dynamicTypeSize) private var typeSize
    let topic: String?
    let title: String
    /// The room between the bar's buttons; nil until the chat's width is known.
    let width: CGFloat?
    private var info: Topic? { model.feed(topic).topic }

    /// What the bar's buttons take on each side of the title: the margin, a button, and a gap.
    static let buttons: CGFloat = 72

    /// The title's width in a chat `chat` points wide; nil before that is known.
    static func width(in chat: CGFloat) -> CGFloat? {
        chat > 0 ? max(120, chat - 2 * buttons) : nil
    }

    var body: some View {
        Group {
            if info?.manager == true && !typeSize.isAccessibilitySize {
                // The Manager tag stays beside a name that fits whole, else leads the line below.
                ViewThatFits(in: .horizontal) {
                    chatTitle(title, managerInline: true)
                    chatTitle(title, managerInline: false)
                }
            } else {
                chatTitle(title, managerInline: true)
            }
        }
        // Like system bars, the title stops growing before accessibility sizes.
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .frame(width: width)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("chat-title")
    }

    /// The chat's name and, below it, its state; a manager's tag beside the
    /// name, or with `managerInline` false, leading the line below.
    @ViewBuilder
    private func chatTitle(_ title: String, managerInline: Bool) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                if managerInline && info?.manager == true && !typeSize.isAccessibilitySize {
                    // Beside the tag, the name is whole or this layout is not used.
                    Text(title).font(.headline).lineLimit(1).fixedSize()
                } else {
                    Text(title).font(.headline).lineLimit(1).minimumScaleFactor(0.7)
                }
                if let info {
                    // Its worker at a glance; a long press names it.
                    if let worker = model.iconWorker(of: info) { WorkerIcon(worker: worker, size: 13) }
                    // A member's manager goes on the line below, where it has room.
                    if info.manager && (managerInline || typeSize.isAccessibilitySize) { ManagerLink(topic: info, part: .manager) }
                    if typeSize.isAccessibilitySize { ManagerLink(topic: info, part: .member) }
                    MutedMark(topic: info)
                    KeptMark(kept: info.kept, ephemeral: info.ephemeral)
                    ReloadMark(topic: info)
                    DeclaredMark(declared: info.declared, state: false)
                    // Its state, if not running, shows beside the chat's below.
                    // Its name shows with its worker's as the place below; its state, if not running, there too.
                    SandboxMark(sandbox: info.sandbox, name: false, state: typeSize.isAccessibilitySize)
                    // Accessibility sizes have no line below: the place goes here.
                    if typeSize.isAccessibilitySize, model.unreachableWorker(info) == nil, let place = model.place(of: info) {
                        PlaceMark(place: place, symbol: place.sandbox)
                    }
                    // Its state, Unreachable, shows on the line below.
                    if let away = model.unreachableWorker(info) {
                        WorkerMark(name: away.name, unreachable: true, state: typeSize.isAccessibilitySize, symbol: false)
                    }
                    // Beside the name only at accessibility sizes, which have no line below.
                    if typeSize.isAccessibilitySize { SharedMark(shared: info.shared) }
                }
                if let topic, let busy = model.stopping.contains(topic) || info?.stoppingMs != nil ? "Stopping"
                    : model.forceStopping.contains(topic) ? "Force stopping"
                    : model.restarting.contains(topic) ? "Restarting"
                    : model.interrupting.contains(topic) ? "Interrupting"
                    : model.renaming.contains(topic) ? "Renaming"
                    : model.muting.contains(topic) ? (info?.muted == true ? "Unmuting" : "Muting")
                    : model.keeping.contains(topic) ? (info?.kept == true ? "No longer keeping" : "Keeping") : nil
                {
                    Spinner(color: .secondary, lineWidth: 1.5).frame(width: 11, height: 11)
                        .accessibilityLabel(busy)
                }
            }
            if let info, !typeSize.isAccessibilitySize {
                // A sub-manager's two tags may leave no room for the state's
                // name; its dot stays, and VoiceOver reads it.
                ViewThatFits(in: .horizontal) {
                    stateLine(info, managerInline: managerInline, label: true, meta: true)
                    stateLine(info, managerInline: managerInline, label: true, meta: false)
                    stateLine(info, managerInline: managerInline, label: false, meta: false)
                }
            }
        }
    }

    /// Below the chat's name: its state, where it runs, team tags, sandbox,
    /// and when auto-delete removes it; the state's name only with `label`.
    private func stateLine(_ info: Topic, managerInline: Bool, label: Bool, meta: Bool) -> some View {
        let raw = model.shownState(info)
        // Simple: working, or needing the person, or nothing; idle and exited alike.
        let state = model.simple ? SimpleState.shown(raw) : raw
        let quiet = model.simple && state == .idle
        let word = model.simple ? (raw == .starting ? AgentState.starting.label : state == .running ? "Working" : state.label)
            : info.declared?.stateLabel ?? state.label
        let line = meta ? MetaLine(model.runsIn(info, provider: false)).text : ""
        let provider = meta ? model.history.first { $0.topic == info.id }?.provider ?? "" : ""
        return HStack(spacing: 4) {
            // A manager whose name needs the whole line: its tag leads this one.
            if info.manager && !managerInline {
                ManagerLink(topic: info, part: .manager)
                Text("·")
            }
            // A new agent's start stands in for its state, worded and toned as the start bar.
            if model.unreachableWorker(info) != nil {
                // Out of reach: its last state is no longer known.
                if label { Text("Unreachable").accessibilityIdentifier("chat-unreachable") }
            } else if let start = info.startView() {
                StartMark(view: start, size: 8)
                if label { Text(start.title).foregroundStyle(start.tone == .quiet ? Quiet.muted : start.tone.ink) }
            } else if !quiet {
                StateGlyph(state: state, size: 8)
                    .accessibilityHidden(label)
                if label { Text(word) }
            }
            if !line.isEmpty {
                if !quiet || info.starting { Text("·") }
                Text(line)
            }
            // The provider as its icon, its name for VoiceOver.
            if !provider.isEmpty {
                if !line.isEmpty || (label && !quiet) { Text("·") }
                ProviderIcon(provider: provider)
            }
            // A sub-manager names its own manager here too.
            if !info.managers.isEmpty { ManagerLink(topic: info, separated: true, part: .member) }
            if let sandbox = info.sandbox, sandbox.dimmed, !model.simple {
                Text("·")
                SandboxMark(sandbox: sandbox, name: false)
            }
            if let shared = info.shared {
                Text("·")
                Text(shared.stateNote == nil ? shared.label : "\(shared.by) · not reachable")
                    .accessibilityLabel(shared.accessibilityLabel)
                    .accessibilityIdentifier("chat-shared-by")
            } else if let line = sharedWith(info.shares) {
                Text("·")
                Text(line).accessibilityIdentifier("chat-shared-with")
            }
            // An agent whose status went unreported says for how long.
            if info.staleMs != nil {
                Text("·")
                StaleFor(staleMs: info.staleMs)
            }
            // A stopped chat auto-delete will remove says when, as does an idle ephemeral one.
            if state == .exited || info.ephemeral, info.deletesMs != nil, !model.simple || info.ephemeral, !info.starting {
                Text("·")
                DeletesIn(deletesMs: info.deletesMs)
            }
        }
        .font(.caption)
        .foregroundStyle(Quiet.muted)
        .lineLimit(1)
        .contentTransition(.opacity)
    }
}

/// The approval banner, saying where the agent runs: apart from the chat, as
/// project names change with any chat.
struct ChatApprovalBanner: View {
    @Environment(AppModel.self) private var model
    let info: Topic
    var answerable = false

    var body: some View {
        ApprovalBanner(kicker: model.runsIn(info), answerable: answerable)
    }
}

extension AppModel {
    /// Where a chat's agent runs: its project, its place (`arch · sandbox home`), and
    /// its provider, those the app knows. `provider: false` where the provider shows as
    /// its icon instead. A worker out of reach says so apart, by name.
    func runsIn(_ info: Topic, provider named: Bool = true) -> [String?] {
        let provider = named ? history.first { $0.topic == info.id }?.provider : nil
        let at = unreachableWorker(info) == nil ? place(of: info)?.full : nil
        return [info.group == nil ? nil : state.projectName(info), at, provider.map(harnessName)]
    }
}

extension ChatView {
    /// Rows render their text one at a time on this thread; whatever they draw
    /// that is not ready yet renders here first on every core, once per message
    /// until the chat's messages change. A folded run draws its messages only once opened.
    func prerender(_ rows: [ChatRow]) {
        let pending = rows.flatMap { $0.isFolded && !unfolded.contains($0.id) ? [] : $0.messages }
            .filter { !feed.prerendered.contains($0.id) }
        guard !pending.isEmpty else { return }
        Prerender.now(pending)
        feed.prerendered.formUnion(pending.map(\.id))
    }

    /// Messages matching the in-chat search, oldest first.
    func matches(in messages: [Message]) -> [String] {
        guard let finding, finding.trimmingCharacters(in: .whitespaces).count >= 2 else { return [] }
        return messages.filter {
            ($0.text + "\n" + ($0.transcript ?? "")).range(of: finding, options: [.caseInsensitive, .diacriticInsensitive]) != nil
        }
        .map(\.id)
    }

    /// Shows the reply a reference link opened in this chat: laid out, even if
    /// older than the page shown, scrolled to the middle and lit up for a
    /// moment; with no reply to show, the chat's end.
    func reveal(_ proxy: ScrollViewProxy) {
        guard let target = model.referenceTarget, target.topic == topic else { return }
        model.reachedReference(target.id)
        guard let id = target.message, let index = messages.lastIndex(where: { $0.id == id }) else {
            follow(proxy)
            return
        }
        // Rows from it to the end and a few above it for context, at least the
        // first page, laid out at once: rows laid out above it afterwards, as
        // a chat just opened grows, would move it.
        let needed = max(
            model.rowCount(topic, from: index - 3, options(rows: window)),
            Self.page)
        if needed > window {
            var transaction = Transaction()
            transaction.disablesAnimations = true
            withTransaction(transaction) { shown = needed }
        }
        // Away from the end, rows that settle keep their place on screen.
        puller.growingAbove = false
        puller.release()
        Task { @MainActor in
            // Once the rows it needs are laid out, and again as the chat
            // settles: a chat just opened moves itself to its end meanwhile.
            for delay: UInt64 in [120, 330] {
                try? await Task.sleep(nanoseconds: delay * 1_000_000)
                puller.release()
                withAnimation(.snappy) { proxy.scrollTo(id, anchor: .center) }
                if highlighted != id { withAnimation(.easeIn(duration: 0.2)) { highlighted = id } }
            }
            try? await Task.sleep(nanoseconds: 1_800_000_000)
            withAnimation(.easeOut(duration: 0.6)) { if highlighted == id { highlighted = nil } }
        }
    }

    /// Collapsing shrinks the content under the reader; keep the message in view.
    func toggleCollapsed(_ id: String, _ proxy: ScrollViewProxy) {
        let collapsing = !model.isCollapsed(id)
        puller.holdPlace()
        model.toggleCollapsed(id)
        guard collapsing else { return }
        Task { @MainActor in
            await Task.yield()
            puller.release()
            withAnimation(.snappy) { proxy.scrollTo(id, anchor: .center) }
        }
    }

    /// Asks Vendetta for the chat's messages before the oldest held, once
    /// every row held shows: the window grows to show them as they arrive
    /// above, and what shows stays where it is.
    func loadOlder() {
        guard model.hasOlder(topic), !model.loadingOlder(topic) else { return }
        let total = model.rowCount(topic, from: 0, options(rows: window))
        guard total <= window else { return }
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) { shown = total + Self.page }
        puller.growingAbove = true
        model.loadOlder(topic)
    }

    /// Lays out the rest of the first page a few messages at a time once the
    /// chat has opened, so no frame waits on all of them.
    func grow() {
        guard growing else { return }
        Task { @MainActor in
            // After the chat slides in.
            try? await Task.sleep(nanoseconds: 450_000_000)
            // Until the window holds every row, or a page of them: a few
            // more messages at a time, and the rows they draw.
            var held = Self.filling(messages, from: 0, text: Self.openingText)
            while window < Self.page && rowsFrom(0) > window {
                var transaction = Transaction()
                transaction.disablesAnimations = true
                held += Self.filling(messages, from: held, text: Self.growingText)
                let rows = rowsFrom(max(0, messages.count - held))
                withTransaction(transaction) { shown = min(Self.page, max(window + 1, rows)) }
                try? await Task.sleep(nanoseconds: 40_000_000)
            }
            shown = max(window, Self.page)
            try? await Task.sleep(nanoseconds: 300_000_000)
            growing = false
            puller.growingAbove = false
        }
    }

    /// Opens at the very end, again as rich content and the bars below finish
    /// laying out, unless the reader has scrolled away meanwhile.
    func settle(_ proxy: ScrollViewProxy) {
        puller.follow(settling: 2)
        toEnd(proxy)
        Task { @MainActor in
            for delay: UInt64 in [100, 250, 450, 800] {
                try? await Task.sleep(nanoseconds: delay * 1_000_000)
                guard puller.following else { return }
                toEnd(proxy)
            }
        }
    }

    /// After the jump button, the end again as the rows it reached settle,
    /// unless the reader scrolled away meanwhile.
    func settleJump() {
        Task { @MainActor in
            for delay: UInt64 in [150, 400, 800] {
                try? await Task.sleep(nanoseconds: delay * 1_000_000)
                guard puller.following else { return }
                puller.keepEnd()
            }
        }
    }

    /// Follows the newest message, there once the new content is laid out.
    func follow(_ proxy: ScrollViewProxy, animated: Bool = true) {
        puller.follow()
        Task { @MainActor in
            await Task.yield()
            if puller.attached {
                puller.keepEnd()
            } else if animated {
                withAnimation(.snappy) { proxy.scrollTo("bottom", anchor: .bottom) }
            } else {
                proxy.scrollTo("bottom", anchor: .bottom)
            }
        }
    }

    /// The very end, for a chat that follows it.
    func toEnd(_ proxy: ScrollViewProxy) {
        if puller.attached {
            puller.keepEnd()
        } else {
            proxy.scrollTo("bottom", anchor: .bottom)
        }
    }

    /// A folded run stands alone.
    static func sameRun(_ a: ChatRow, _ b: ChatRow) -> Bool {
        guard case .message(let a) = a, case .message(let b) = b else { return false }
        return sameRun(a, b)
    }

    /// Consecutive messages from one sender, a few minutes apart, on one day.
    static func sameRun(_ a: Message, _ b: Message) -> Bool {
        // A prompt someone else sent starts its own run, apart from the owner's;
        // a note is apart from both, and from notes by someone else.
        a.from == b.from && a.origin == b.origin && a.note?.by == b.note?.by && abs(b.ts - a.ts) < 5 * 60 * 1000
            && Calendar.current.isDate(a.date, inSameDayAs: b.date)
            && a.format != .progress && b.format != .progress
    }
}

/// A run of in-between responses as one row. While the turn works, it shows
/// the newest line; tapping opens or folds the run.
struct FoldedResponses: View {
    var run: [Message]
    var active: Bool
    var open: Bool
    var toggle: () -> Void

    var body: some View {
        let line = active ? run.last?.latestLine ?? "" : ""
        Button {
            Haptics.select()
            toggle()
        } label: {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        if active { StateGlyph(state: .running, size: 8) }
                        Text(run.count == 1 ? "1 in-between response" : "\(run.count) in-between responses")
                            .font(Quiet.Fonts.kicker)
                            .foregroundStyle(active ? Quiet.ink2 : Quiet.muted)
                    }
                    // A tool call shows as one, with its icon, never as its line's mark.
                    if !open, let call = ToolCalls.parse(line) {
                        ToolCallLine(name: call.name, detail: call.detail)
                    } else if !open, !line.isEmpty {
                        Text(line)
                            .font(.footnote)
                            .foregroundStyle(Quiet.muted)
                            .lineLimit(2)
                            .contentTransition(.opacity)
                    }
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.down")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(Quiet.muted)
                    .rotationEffect(.degrees(open ? 180 : 0))
            }
            .turnRule()
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityLabel(
            "\(run.count) in-between \(run.count == 1 ? "response" : "responses")\(line.isEmpty ? "" : ", working: \(line)")")
        .accessibilityHint(open ? "Folds them" : "Shows them")
        .accessibilityIdentifier("folded-responses")
    }
}

struct DayHeader: View {
    var date: Date

    var body: some View {
        Text(date, format: .dateTime.weekday(.wide).day().month())
            .font(Quiet.Fonts.meta.weight(.medium))
            .foregroundStyle(Quiet.muted)
            .padding(.top, 16)
            .padding(.bottom, 6)
    }
}

/// Pulling up past the newest message reloads the chat from the server, for
/// a reply the app may have missed: a ring fills as it is pulled and, once
/// full, the arrow spins until the server answered, as the system's own pull
/// to refresh starts while the finger is still down.
struct PullUpToRefresh: ViewModifier {
    /// Changed by the chat's menu: refresh as if pulled.
    var trigger: Int
    /// The chat's UIKit scroll view, once its content found it.
    var tracker: PullTracker
    var action: () async -> Bool
    @State private var pull: CGFloat = 0
    /// How far the content's end sits above the bottom while nothing scrolls,
    /// as in a chat too short to fill the screen; only a pull past it counts.
    @State private var resting: CGFloat = 0
    @State private var interacting = false
    @State private var scrolling = false
    @State private var phase = Phase.idle
    /// Past the end, so about twice that of finger travel against the bounce.
    static let distance: CGFloat = 100

    enum Phase: Equatable {
        case idle, refreshing, done(Bool)
    }

    func body(content: Content) -> some View {
        pulling(content.scrollBounceBehavior(.always, axes: .vertical))
            .onChange(of: trigger) { _, _ in
                if phase == .idle { refresh() }
            }
            .onAppear {
                tracker.distance = Self.distance
                tracker.crossed = {
                    if phase == .idle { refresh() }
                }
            }
    }

    @ViewBuilder private func pulling(_ content: some View) -> some View {
        if #available(iOS 18, *) {
            // Without the UIKit scroll view, as on a simulator, SwiftUI's own
            // scroll callbacks stand in.
            content
                .onScrollGeometryChange(for: CGFloat.self) { geometry in
                    // How far the content's end is above the bottom of what shows.
                    geometry.contentOffset.y + geometry.containerSize.height - geometry.contentInsets.bottom
                        - geometry.contentSize.height
                } action: { _, beyond in
                    guard !tracker.attached else { return }
                    if !scrolling { resting = max(0, beyond) }
                    let pulled = max(0, beyond - resting)
                    if interacting, phase == .idle, pull < Self.distance, pulled >= Self.distance {
                        refresh()
                    }
                    pull = pulled
                }
                .onScrollPhaseChange { _, new in
                    interacting = new == .interacting
                    scrolling = new != .idle
                }
                .overlay(alignment: .bottom) {
                    indicator
                        .allowsHitTesting(false)
                        .animation(.snappy, value: phase)
                }
        } else {
            content
        }
    }

    private func refresh() {
        Haptics.send()
        phase = .refreshing
        Task {
            let ok = await action()
            if ok { Haptics.success() } else { Haptics.error() }
            phase = .done(ok)
            try? await Task.sleep(nanoseconds: 1_400_000_000)
            phase = .idle
        }
    }

    @available(iOS 18, *)
    @ViewBuilder private var indicator: some View {
        let pull = tracker.attached ? tracker.pull : pull
        let progress = min(pull / Self.distance, 1)
        switch phase {
        case .idle where pull > 6:
            ZStack {
                Circle().stroke(.quaternary, lineWidth: 3)
                Circle()
                    .trim(from: 0, to: progress)
                    .stroke(progress >= 1 ? Color.app : .secondary, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                    .rotationEffect(.degrees(-90))
                Image(systemName: "arrow.clockwise")
                    .font(.footnote.weight(.bold))
                    .foregroundStyle(progress >= 1 ? Color.app : .secondary)
                    .rotationEffect(.degrees(progress * 270))
            }
            .frame(width: 30, height: 30)
            .scaleEffect(0.6 + 0.4 * progress)
            .opacity(progress)
            // In the middle of the space the pull opens below the last message.
            .padding(.bottom, max(6, (pull - 30) / 2))
            .accessibilityHidden(true)
        case .refreshing:
            pill(Image(systemName: "arrow.clockwise").symbolEffect(.rotate, options: .repeating), "Refreshing")
        case .done(let ok):
            pill(
                Image(systemName: ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .foregroundStyle(ok ? Color.green : Color.orange)
                    .symbolEffect(.bounce, value: phase),
                ok ? "Up to date" : "Couldn't reach Vendetta")
        default:
            EmptyView()
        }
    }

    /// Only the icon moves; the words stay put.
    private func pill(_ icon: some View, _ text: String) -> some View {
        HStack(spacing: 6) {
            icon
            Text(text)
        }
        .font(.subheadline.weight(.medium))
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(.regularMaterial, in: Capsule())
        .padding(.bottom, 10)
        .transition(.move(edge: .bottom).combined(with: .opacity))
    }
}

/// A chat's scroll view as UIKit drives it, watched for a pull past the end
/// and held at the end while the reader follows the newest message. Its
/// offsets and dragging state are what the system's own pull to refresh
/// reads; on a phone SwiftUI's scroll callbacks never reported a pull here,
/// and its anchors left the view short of the end as rows and bars settled.
///
/// It never moves the view while SwiftUI lays the chat out. The lazy stack
/// lays out the rows around the offset SwiftUI knows of, and an offset set from
/// inside its layout (the content's size, insets and bounds changing, rows
/// reporting where they lie) it may never hear of: it then lays out rows where
/// the chat is not, and the screen stays blank. What the layout reports is
/// taken in once the layout has ended (`afterLayout`), and any move it calls
/// for is made then, as the reader's own scrolling is, which SwiftUI always hears of.
@MainActor @Observable
final class PullTracker {
    /// Runs `work` once the layout under way has ended: on the main queue's
    /// next turn, after the run loop's layout and commit.
    @ObservationIgnored var afterLayout: (@escaping () -> Void) -> Void = { work in
        DispatchQueue.main.async(execute: work)
    }
    /// How far the content is pulled up past where it rests.
    private(set) var pull: CGFloat = 0
    private(set) var attached = false
    /// Within a short scroll of the newest message.
    private(set) var nearEnd = true
    /// Within half a screen of the oldest message shown, as the reader
    /// scrolled there, or in a chat that fits on the screen.
    private(set) var nearTop = false
    /// While a chat lays out earlier messages above what shows, what shows
    /// stays put: the end, or wherever the reader scrolled to meanwhile.
    @ObservationIgnored var growingAbove = false
    /// The reader follows the newest message: from opening the chat until
    /// they scroll away from it or open a row that grows past it, and again
    /// once they scroll back or jump to it. Where the view happens to be does
    /// not decide it; SwiftUI places a chat short of its end as it settles.
    @ObservationIgnored private(set) var following = true {
        didSet { setKeepsEnd(following) }
    }
    /// SwiftUI keeps the end of a chat that follows in the very layout that changes its
    /// size, as rows grow in above on open: the tracker's own move comes a frame late,
    /// showing rows far above for that frame (#244). Not while a row the reader opened grows.
    private(set) var keepsEnd = true
    private func setKeepsEnd(_ keeps: Bool) {
        let keeps = keeps && Date.now >= heldUntil
        if keepsEnd != keeps { keepsEnd = keeps }
    }
    /// A scroll that ends within this of the end follows.
    static let pinned: CGFloat = 16
    /// A row the reader opens or closes grows in place, below what shows.
    @ObservationIgnored private var heldUntil = Date.distantPast
    /// Until then the chat is still settling, as just opened or just changed
    /// size, and anything but the reader moving it puts it back at its end.
    @ObservationIgnored private var settlingUntil = Date.distantPast
    /// Moving it to the end reports an offset too, which never moves it again.
    @ObservationIgnored private var placing = false
    /// An animated scroll to the end under way: the end it goes to, and until
    /// when it runs. Setting the offset meanwhile leaves it going there.
    @ObservationIgnored private var animating: (end: CGFloat, until: Date)?
    /// Called when a drag that began at the end holds a pull past `distance`.
    @ObservationIgnored var crossed: (() -> Void)?
    @ObservationIgnored var distance: CGFloat = 100
    /// A flick runs past the end only for a moment; a pull held there this
    /// long refreshes.
    static let hold: UInt64 = 350_000_000
    @ObservationIgnored private var holding: Task<Void, Never>?
    /// The current drag began at the end, not scrolling down to it: a swipe
    /// through the chat that runs on past its end is not a pull.
    @ObservationIgnored private var fromEnd: Bool?
    @ObservationIgnored private weak var scrollView: UIScrollView?
    @ObservationIgnored private var observation: NSKeyValueObservation?
    @ObservationIgnored private var sizeObservation: NSKeyValueObservation?
    @ObservationIgnored private var insetObservation: NSKeyValueObservation?
    @ObservationIgnored private var boundsObservation: NSKeyValueObservation?
    /// How far the content's end sits above the bottom at rest, as in a chat
    /// too short to fill the screen; only a pull past it counts.
    @ObservationIgnored private var resting: CGFloat = 0
    /// The rows' coordinate space: the chat's content.
    static let space = "chat-content"
    /// Where each row lies in the content, as SwiftUI last laid it out.
    @ObservationIgnored private var rows: [String: CGRect] = [:]
    /// Scrolled up, the row at the top of what shows and how far below the
    /// offset it starts: whatever arrives, grows or leaves above, it stays
    /// there on screen. A phone keeps the offset as content changes, so
    /// without it rows changing above move what the reader reads.
    @ObservationIgnored private(set) var anchor: (id: String, offset: CGFloat)?
    /// Until then the content is laying out: an offset that moves meanwhile,
    /// not by the reader, goes back to hold the anchor.
    @ObservationIgnored private var layingOutUntil = Date.distantPast
    /// Until then the app scrolls somewhere on purpose, as to a search match:
    /// where it goes is the new place to hold.
    @ObservationIgnored private var movingUntil = Date.distantPast
    /// Setting the offset to hold the anchor reports an offset too.
    @ObservationIgnored private var anchoring = false
    /// Scrolls through SwiftUI to the end (nil) or to a row, which lays out
    /// the lazy rows there (ChatView's `ScrollViewProxy`).
    @ObservationIgnored var reveal: ((String?) -> Void)?
    /// The chat has rows to show; an empty one shows its placeholder instead.
    @ObservationIgnored var holdsRows = false
    /// Something full screen covers the chat, as a photo opened from one of its rows:
    /// UIKit takes the chat out of its window and SwiftUI says its rows left, which
    /// they did not. Nothing is checked or moved meanwhile.
    @ObservationIgnored var covered = false {
        didSet { if oldValue && !covered { settled() } }
    }
    /// Blank checks in a row that moved the chat, which stop after a few
    /// until it shows rows again, so a chat that stays blank is not moved forever.
    @ObservationIgnored private var revealing = 0
    /// When the content, its offset, or a row last changed; a chat at rest
    /// this long is checked for a blank screen (`verify`).
    @ObservationIgnored private var changed = Date.distantPast
    @ObservationIgnored private var verifying: Task<Void, Never>?
    static let rest: TimeInterval = 0.25
    /// Builds the chat's list anew, opening at its end (ChatView): a chat still blank
    /// after a reveal has a lazy stack that lays out rows nowhere near what shows.
    @ObservationIgnored var rebuild: (() -> Void)?
    /// Rebuilds since the chat last showed rows, and when the last was.
    @ObservationIgnored private var rebuilds = 0
    @ObservationIgnored private var rebuiltAt = Date.distantPast
    static let rebuildsMost = 3
    static let rebuildEvery: TimeInterval = 2
    static let log = Logger(subsystem: "dev.gngeorgiev.vendetta", category: "chat")

    func attach(_ scroll: UIScrollView) {
        guard scroll !== scrollView else { return }
        // A rebuilt list: what the last one laid out is gone with it.
        if scrollView != nil {
            rows = [:]
            reportedRows = [:]
            anchor = nil
        }
        scrollView = scroll
        attached = true
        observation = scroll.observe(\.contentOffset, options: [.new]) { [weak self] scroll, _ in
            MainActor.assumeIsolated { self?.update(scroll) }
        }
        knownHeight = scroll.contentSize.height
        sizeObservation = scroll.observe(\.contentSize, options: [.old, .new]) { [weak self] scroll, _ in
            MainActor.assumeIsolated { self?.sized(scroll) }
        }
        // The bars below, the keyboard and the window move the end too.
        insetObservation = scroll.observe(\.contentInset, options: [.old, .new]) { [weak self] scroll, change in
            guard change.oldValue?.bottom != change.newValue?.bottom else { return }
            MainActor.assumeIsolated { self?.laidOut(scroll, added: 0) }
        }
        boundsObservation = scroll.observe(\.bounds, options: [.old, .new]) { [weak self] scroll, change in
            guard change.oldValue?.height != change.newValue?.height else { return }
            MainActor.assumeIsolated { self?.laidOut(scroll, added: 0) }
        }
        // Checked at rest, rows or none.
        settled()
    }

    /// What the layout under way reported, taken in together once it ends
    /// (`takeIn`): where rows were laid out, nil for those no longer laid out;
    /// how much the content grew; whether the content or the view changed size.
    @ObservationIgnored private var reportedRows: [String: CGRect?] = [:]
    @ObservationIgnored private var reportedAdded: CGFloat = 0
    @ObservationIgnored private var reportedSize = false
    @ObservationIgnored private var takingIn = false

    /// The content or the view changed size, as SwiftUI lays the chat out.
    private func laidOut(_ scroll: UIScrollView, added: CGFloat) {
        reportedAdded += added
        reportedSize = true
        reported()
    }

    private func reported() {
        guard !takingIn else { return }
        takingIn = true
        afterLayout { [weak self] in self?.takeIn() }
    }

    /// Takes in what the layout reported, once it has ended: a change of size
    /// first, against the rows where they were, then the rows where they lie
    /// now, and the row the reader reads kept in place.
    private func takeIn() {
        takingIn = false
        // Covered, rows only seem to leave: those already reported stay where they were.
        let changes = covered ? reportedRows.filter { $0.value != nil } : reportedRows
        let added = reportedAdded, resized = reportedSize
        reportedRows = [:]
        reportedAdded = 0
        reportedSize = false
        guard let scroll = scrollView else {
            for (id, frame) in changes { rows[id] = frame }
            return
        }
        // The anchor laid out again: where it lies now, after whatever changed above it.
        var moved = false
        if let id = anchor?.id, case .some(.some) = changes[id] { moved = true }
        if resized { keepPlace(scroll, added: added, laidOut: moved) }
        for (id, frame) in changes { rows[id] = frame }
        guard !changes.isEmpty else { return }
        layingOutUntil = .now.addingTimeInterval(0.3)
        settled()
        // The anchor no longer laid out: the next top row is, unless older rows
        // laid out above, at the offset they had, pushed it out of the lazy
        // stack's reach: it is still what the reader reads.
        if let id = anchor?.id, case .some(.none) = changes[id], !growingAbove {
            anchor = nil
            mark(scroll)
        }
        if moved {
            // Rows above settling from their estimated heights move the anchor while the
            // reader scrolls too: what they read stays under their finger.
            hold(scroll, moving: true)
        } else if anchor == nil {
            mark(scroll)
        }
    }

    /// The content's height as last taken in. A phone's UIKit moved the offset as
    /// it set a new size, before the size's observer heard of it (CI run 995):
    /// whichever observer sees a new size first takes it in, once.
    @ObservationIgnored private var knownHeight: CGFloat?

    private func sized(_ scroll: UIScrollView) {
        let new = scroll.contentSize.height
        let added = new - (knownHeight ?? new)
        knownHeight = new
        if added != 0 { laidOut(scroll, added: added) }
    }

    /// The row the reader opens or closes grows or shrinks below what shows;
    /// they follow the newest message after it only if it still shows.
    func holdPlace() {
        heldUntil = .now.addingTimeInterval(1)
        setKeepsEnd(following)
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.05) { [weak self] in
            if let self { self.setKeepsEnd(self.following) }
        }
    }

    /// Scrolled to something above the end on purpose, as a search match.
    func release() {
        following = false
        anchor = nil
        movingUntil = .now.addingTimeInterval(0.6)
    }

    /// A row laid out at `frame` in the content, as SwiftUI lays it out:
    /// scrolled up, the anchor row moving takes what shows with it.
    func placed(_ id: String, _ frame: CGRect) {
        reportedRows[id] = frame
        reported()
    }

    /// A row no longer laid out; if it was the anchor, the next top row is.
    func removed(_ id: String) {
        guard !covered else { return }
        reportedRows[id] = .some(nil)
        reported()
    }

    /// The row at the top of what shows becomes the anchor, while scrolled up.
    private func mark(_ scroll: UIScrollView) {
        guard !following else {
            anchor = nil
            return
        }
        // Only a row that shows: one laid out below the screen is not what the reader reads.
        let first = rows.filter { Self.shows($0.value, scroll) }.min { $0.value.minY < $1.value.minY }
        anchor = first.map { ($0.key, $0.value.minY - scroll.contentOffset.y) }
    }

    /// Puts the anchor row back where it was on screen, within what the
    /// content allows; while the reader scrolls only with `moving`, as the
    /// row itself moved, not the reader.
    private func hold(_ scroll: UIScrollView, moving: Bool = false) {
        guard !following, !anchoring, moving || (!scroll.isDragging && !scroll.isDecelerating), let anchor,
            let frame = rows[anchor.id]
        else { return }
        let top = -scroll.adjustedContentInset.top
        let reading = scroll.isDragging || scroll.isDecelerating
        // Pulled past the top or the end, the reader's own bounce is left alone.
        if reading && (scroll.contentOffset.y < top || scroll.contentOffset.y > Self.end(of: scroll)) { return }
        // Under the reader's finger, a row laid out past the end waits for the content to grow.
        if reading && frame.minY - anchor.offset > Self.end(of: scroll) { return }
        let target = min(max(frame.minY - anchor.offset, top), max(Self.end(of: scroll), top))
        // UIKit rounds offsets to whole pixels: a third of a point on a phone.
        guard abs(scroll.contentOffset.y - target) >= 0.5 else { return }
        anchoring = true
        defer { anchoring = false }
        scroll.contentOffset.y = target
    }

    /// The jump button: back to the newest message from wherever the reader is.
    /// Far up, the rows on the way and at the end lay out at estimated heights,
    /// and the end moves as they settle: it goes there at once and holds the end
    /// as they do. From near it, it scrolls there, to the end as it becomes.
    func jumpToEnd() {
        anchor = nil
        guard let scroll = scrollView else {
            following = true
            return
        }
        let far = Self.end(of: scroll) - scroll.contentOffset.y > 2 * scroll.bounds.height
        follow(animated: !far, settling: 1)
    }

    /// Back to the newest message, following it from now on, held there
    /// while what is laying out settles.
    func follow(animated: Bool = false, settling: TimeInterval = 0.5) {
        following = true
        guard let scroll = scrollView else { return }
        if animated, !scroll.isDragging, Self.end(of: scroll) > -scroll.adjustedContentInset.top {
            // Once it lands, the end as rows laid out on the way left it.
            settlingUntil = max(settlingUntil, .now.addingTimeInterval(0.6 + settling))
            afterLayout { [weak self, weak scroll] in
                guard let self, let scroll, self.following, !scroll.isDragging else { return }
                let end = Self.end(of: scroll)
                self.animating = (end, .now.addingTimeInterval(0.6))
                scroll.setContentOffset(CGPoint(x: scroll.contentOffset.x, y: end), animated: true)
            }
        } else {
            settlingUntil = max(settlingUntil, .now.addingTimeInterval(settling))
            keepEnd()
        }
    }

    /// A following chat at its very end, now and again once what is laying
    /// out with it has settled, whatever else placed it meanwhile.
    func keepEnd() {
        guard scrollView != nil else { return }
        afterLayout { [weak self] in
            guard let self, let scroll = self.scrollView else { return }
            self.place(scroll)
            DispatchQueue.main.async { [weak self, weak scroll] in
                if let self, let scroll { self.place(scroll) }
            }
        }
    }

    /// Whether a following chat is away from its end, to be moved there.
    private func awayFromEnd(_ scroll: UIScrollView) -> Bool {
        let end = Self.end(of: scroll)
        // A chat shorter than the screen rests where it is.
        return following && !placing && !scroll.isDragging && !scroll.isDecelerating && Date.now >= heldUntil
            && end > -scroll.adjustedContentInset.top && !Self.at(end, scroll)
    }

    /// Whether it moved a following chat to its end.
    @discardableResult private func place(_ scroll: UIScrollView) -> Bool {
        let end = Self.end(of: scroll)
        guard awayFromEnd(scroll) else { return false }
        placing = true
        defer { placing = false }
        if let animating, Date.now < animating.until {
            // Rows laid out on the way moved the end: the scroll goes to where it is now.
            guard abs(animating.end - end) >= 0.5 else { return false }
            self.animating = (end, animating.until)
            scroll.setContentOffset(CGPoint(x: scroll.contentOffset.x, y: end), animated: true)
            return true
        }
        animating = nil
        scroll.contentOffset.y = end
        return true
    }

    /// Part of the row, laid out, is on screen.
    private static func shows(_ frame: CGRect?, _ scroll: UIScrollView) -> Bool {
        guard let frame, frame.height > 0 else { return false }
        return frame.maxY > scroll.contentOffset.y + scroll.adjustedContentInset.top
            && frame.minY < scroll.contentOffset.y + scroll.bounds.height - scroll.adjustedContentInset.bottom
    }

    /// The anchor row is not laid out, or still where it was on screen: what
    /// grew above has not moved it yet.
    private static func unmoved(_ anchor: (id: String, offset: CGFloat), _ frame: CGRect?, _ scroll: UIScrollView) -> Bool {
        guard let frame else { return true }
        return abs(frame.minY - scroll.contentOffset.y - anchor.offset) < 0.5
    }

    private static func end(of scroll: UIScrollView) -> CGFloat {
        scroll.contentSize.height + scroll.adjustedContentInset.bottom - scroll.bounds.height
    }

    /// Within a point of it: UIKit rounds an offset to whole pixels, so one
    /// set to a fractional end never reads back as exactly that.
    private static func at(_ offset: CGFloat, _ scroll: UIScrollView) -> Bool {
        abs(scroll.contentOffset.y - offset) < 1
    }

    /// As rows, bars and the screen change size a following chat stays at its
    /// end; content laid out above while `growingAbove` leaves what shows in
    /// place for a reader who scrolled away.
    /// `laidOut`: the anchor row was laid out again with the change, where it lies now.
    private func keepPlace(_ scroll: UIScrollView, added: CGFloat, laidOut: Bool = false) {
        let end = Self.end(of: scroll)
        let moving = scroll.isDragging || scroll.isDecelerating
        layingOutUntil = .now.addingTimeInterval(0.3)
        if Date.now < heldUntil {
            // A row the reader opened grows below what shows; one they
            // closed leaves nothing past the end.
            if !moving && end > -scroll.adjustedContentInset.top && scroll.contentOffset.y >= end + 1 {
                scroll.contentOffset.y = end
            }
            following = scroll.contentOffset.y >= end - Self.pinned
        } else if following && !moving {
            settlingUntil = max(settlingUntil, .now.addingTimeInterval(0.5))
            keepEnd()
        } else if growingAbove && added != 0, let anchor {
            if !laidOut && Self.unmoved(anchor, rows[anchor.id], scroll) {
                // Rows came above and the anchor is not laid out where they put it
                // yet: everything below moved down by what they added.
                for (id, frame) in rows { rows[id] = frame.offsetBy(dx: 0, dy: added) }
                anchoring = true
                scroll.contentOffset.y += added
                anchoring = false
            } else {
                hold(scroll, moving: true)
            }
        } else if anchor != nil && !moving {
            hold(scroll)
        } else if growingAbove && added != 0 {
            scroll.contentOffset.y += added
        } else if !moving && end > -scroll.adjustedContentInset.top && scroll.contentOffset.y >= end + 1 {
            // Nothing rests past the end once content shrinks.
            scroll.contentOffset.y = end
        }
        update(scroll)
    }

    /// Something moved or laid out: once the chat rests, it is checked for a blank screen.
    private func settled() {
        changed = .now
        guard verifying == nil, scrollView != nil else { return }
        verifying = Task { @MainActor [weak self] in
            while let self, !Task.isCancelled {
                let left = self.changed.addingTimeInterval(Self.rest).timeIntervalSinceNow
                if left <= 0 { break }
                try? await Task.sleep(nanoseconds: UInt64(left * 1e9) + 1_000_000)
            }
            self?.verifying = nil
            self?.verify()
        }
    }

    /// Whether part of the screen, at rest, shows none of the rows laid out:
    /// SwiftUI's lazy stack laid them out around an offset it was not told of,
    /// such as one set while it laid out the content, and leaves the rest blank.
    func blank() -> Bool {
        guard let scroll = scrollView, !covered, !scroll.isDragging, !scroll.isDecelerating, holdsRows else { return false }
        if let animating, Date.now < animating.until { return false }
        // The stack laid out no row at all, as around an offset past the content
        // when the chat shrank under it (a new turn folding the last one's responses).
        if rows.isEmpty { return true }
        let inset = scroll.adjustedContentInset
        // The stack's padding and the button and spinner above its oldest row.
        var y = max(scroll.contentOffset.y + inset.top, 0)
        let bottom = min(scroll.contentOffset.y + scroll.bounds.height - inset.bottom, scroll.contentSize.height)
        // Scrolled past the content's end: nothing of it shows.
        guard bottom > y else { return true }
        for frame in rows.values.sorted(by: { $0.minY < $1.minY }) where frame.height > 0 && frame.maxY > y && frame.minY < bottom {
            // Day headers and interrupt marks lie between rows.
            if frame.minY > y + Self.gap { return true }
            y = frame.maxY
        }
        return y < bottom - Self.gap
    }

    /// The most that shows between rows, or at an end of the content, with no row: day
    /// headers, the button and spinner above the oldest row, and the stack's padding.
    static let gap: CGFloat = 160

    /// A blank chat at rest shows its newest messages again, or the row the
    /// reader was reading, through SwiftUI, which lays out the rows there.
    func verify() {
        guard blank() else {
            revealing = 0
            rebuilds = 0
            return
        }
        // Scrolled up, the place is the reader's whatever the check finds: never the end and
        // never a new list, which would also close a photo opened from one of its rows. Only
        // the row they read, no longer laid out, is shown again. A chat with no row laid out,
        // or scrolled past its end, shows its end as before.
        if !following, let scroll = scrollView, !rows.isEmpty, scroll.contentOffset.y <= Self.end(of: scroll) + 1 {
            guard revealing < 3, let id = anchor?.id, !Self.shows(rows[id], scroll) else { return }
            revealing += 1
            release()
            reveal?(id)
            recheck()
            return
        }
        // Checked again until it shows rows, a reveal or rebuild moving it or not.
        defer { if revealing < 3 || rebuilds < Self.rebuildsMost { recheck() } }
        // Still blank after a reveal: a new list, which opens at the end.
        if revealing > 0, rebuilds < Self.rebuildsMost, let rebuild, let scroll = scrollView {
            guard Date.now.timeIntervalSince(rebuiltAt) >= Self.rebuildEvery else { return }
            rebuilds += 1
            rebuiltAt = .now
            revealing = 0
            Self.log.error(
                "blank chat rebuilt (\(self.rebuilds)): offset \(scroll.contentOffset.y) size \(scroll.contentSize.height) height \(scroll.bounds.height) rows \(self.rows.count) following \(self.following)")
            anchor = nil
            following = true
            rebuild()
            return
        }
        guard revealing < 3 else { return }
        revealing += 1
        anchor = nil
        following = true
        settlingUntil = max(settlingUntil, .now.addingTimeInterval(0.5))
        // Already at the end as UIKit has it: a move the stack hears of first.
        if let scroll = scrollView {
            placing = true
            scroll.contentOffset.y -= 1
            placing = false
        }
        reveal?(nil)
        keepEnd()
    }

    #if DEBUG
        /// Frames committed, and frames shown at vsync, with a following chat at rest
        /// more than a point from its end, once it had shown its end; and the most it was away.
        @ObservationIgnored private var framesAway = (committed: 0, shown: 0)
        @ObservationIgnored private var mostAway: CGFloat = 0
        @ObservationIgnored private var showedEnd = false
        /// Frames shown with rows before the end first showed, and how the
        /// offset, end and content height moved over the first 3 s of shown frames.
        @ObservationIgnored private var framesBefore = 0
        @ObservationIgnored private var trail: [String] = []
        @ObservationIgnored private var trailFrom: Date?
        @ObservationIgnored private var trailLast = (offset: CGFloat.nan, height: CGFloat.nan)
        @ObservationIgnored private var frameObserver: CFRunLoopObserver?
        @ObservationIgnored private var frameLink: CADisplayLink?

        /// Whether a chat shows its frame probe (`MUX_FRAME_PROBE=1`), for the UI tests that read it.
        static let probesFrames = ProcessInfo.processInfo.environment["MUX_FRAME_PROBE"] == "1"

        var frames: String {
            String(format: "away committed %d shown %d most %.1f before %d | ", framesAway.committed, framesAway.shown, mostAway, framesBefore)
                + trail.joined(separator: " ")
        }

        /// Checks each frame as Core Animation commits it (after its commit observer,
        /// order 2000000) and as the display shows it.
        func watchFrames() {
            guard frameObserver == nil else { return }
            let observer = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.beforeWaiting.rawValue, true, 2_100_000) {
                [weak self] observer, _ in
                MainActor.assumeIsolated {
                    guard let self else { return CFRunLoopObserverInvalidate(observer) }
                    self.checkFrame(shown: false)
                }
            }
            CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
            frameObserver = observer
            let link = CADisplayLink(target: FrameTarget(self), selector: #selector(FrameTarget.tick(_:)))
            link.add(to: .main, forMode: .common)
            frameLink = link
        }

        private final class FrameTarget: NSObject {
            weak var tracker: PullTracker?
            init(_ tracker: PullTracker) { self.tracker = tracker }
            @objc func tick(_ link: CADisplayLink) {
                MainActor.assumeIsolated {
                    guard let tracker else { return link.invalidate() }
                    tracker.checkFrame(shown: true)
                }
            }
        }

        private func checkFrame(shown: Bool) {
            guard let scroll = scrollView, holdsRows, following, !scroll.isDragging, !scroll.isDecelerating,
                Date.now >= heldUntil, scroll.window != nil
            else { return }
            if let animating, Date.now < animating.until { return }
            let end = Self.end(of: scroll)
            guard end > -scroll.adjustedContentInset.top else { return }
            let away = abs(end - scroll.contentOffset.y)
            if shown { traceFrame(scroll, end: end) }
            // A point off is rounding (a committed frame once read 1.0), not a jump: those
            // showed rows a screen or more away (#244).
            if shown, !showedEnd, away > 1 { framesBefore += 1 }
            if away <= 1 {
                showedEnd = true
                return
            }
            guard showedEnd else { return }
            if shown { framesAway.shown += 1 } else { framesAway.committed += 1 }
            mostAway = max(mostAway, away)
        }

        private func traceFrame(_ scroll: UIScrollView, end: CGFloat) {
            let now = Date.now
            let from = trailFrom ?? now
            trailFrom = from
            let at = now.timeIntervalSince(from)
            guard at < 3, trail.count < 60 else { return }
            let offset = scroll.contentOffset.y, height = scroll.contentSize.height
            guard offset != trailLast.offset || height != trailLast.height else { return }
            trailLast = (offset, height)
            trail.append(String(format: "%.0f:%.1f/%.1f/%.0f", at * 1000, offset, end, height))
        }
    #endif

    /// A blank chat checked once more after a while at rest.
    private func recheck() {
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.rest) { [weak self] in self?.settled() }
    }

    private func update(_ scroll: UIScrollView) {
        if let knownHeight, scroll.contentSize.height != knownHeight { return sized(scroll) }
        settled()
        // Moving it there reported its own update. Following, nothing rests past
        // the end, as a scroll to an end that has since moved up would leave it.
        let past = scroll.contentOffset.y > Self.end(of: scroll) + 1 && !scroll.isDragging && !scroll.isDecelerating
        if (Date.now < settlingUntil || past) && awayFromEnd(scroll) {
            afterLayout { [weak self, weak scroll] in
                if let self, let scroll { self.place(scroll) }
            }
            return
        }
        let beyond = scroll.contentOffset.y + scroll.bounds.height - scroll.adjustedContentInset.bottom
            - scroll.contentSize.height
        // Only the reader's own scrolling changes what they follow.
        if scroll.isDragging || scroll.isDecelerating { following = beyond > -Self.pinned }
        if following {
            anchor = nil
        } else if !anchoring {
            // The reader or the app moved it: hold where it went. Moved as the
            // content lays out, it goes back.
            let reader = scroll.isDragging || scroll.isDecelerating || Date.now < movingUntil
            if !reader && anchor != nil && Date.now < layingOutUntil {
                afterLayout { [weak self, weak scroll] in
                    if let self, let scroll { self.hold(scroll) }
                }
            } else {
                mark(scroll)
            }
        }
        if !scroll.isDragging && !scroll.isDecelerating { resting = max(0, beyond) }
        let pulled = max(0, beyond - resting)
        if !scroll.isDragging {
            fromEnd = nil
        } else if fromEnd == nil {
            fromEnd = beyond >= resting - 8
        }
        if scroll.isDragging, fromEnd == true, pulled >= distance {
            if holding == nil {
                holding = Task { @MainActor [weak self] in
                    try? await Task.sleep(nanoseconds: Self.hold)
                    guard let self, !Task.isCancelled, self.scrollView?.isDragging == true, self.pull >= self.distance
                    else { return }
                    self.crossed?()
                }
            }
        } else {
            holding?.cancel()
            holding = nil
        }
        if pulled != pull { pull = pulled }
        let near = beyond > -48
        if near != nearEnd { nearEnd = near }
        let inset = scroll.adjustedContentInset
        let fits = scroll.contentSize.height <= scroll.bounds.height - inset.top - inset.bottom
        let top = scroll.contentOffset.y + inset.top < scroll.bounds.height / 2 && (!following || fits)
        if top != nearTop { nearTop = top }
    }
}

/// Above a chat's oldest message while Vendetta holds older ones: a spinner
/// while they load, the same height either way so nothing shifts.
private struct OlderRow: View {
    let loading: Bool

    var body: some View {
        HStack(spacing: 8) {
            ProgressView().controlSize(.small)
            Text("Loading earlier messages").font(.footnote).foregroundStyle(Quiet.muted)
        }
        .opacity(loading ? 1 : 0)
        .frame(maxWidth: .infinity, minHeight: 36)
        .accessibilityHidden(!loading)
        .accessibilityIdentifier("older-messages")
    }
}

/// A chat with no messages whose history could not be read: says so with
/// Retry, or that it is read again.
private struct ChatHistoryUnavailable: View {
    let history: WireTopicHistory
    let retry: () -> Void

    var body: some View {
        switch history {
        case .failed:
            ContentUnavailableView {
                Label(ChatHistoryRow.failed, systemImage: "exclamationmark.triangle")
                    .accessibilityIdentifier("chat-history-failed")
            } description: {
                Text("Vendetta reads it again on its own.")
            } actions: {
                Button("Retry", action: retry)
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("chat-history-retry")
            }
        case .retrying:
            ProgressView("Loading history")
                .padding(.top, 40)
                .accessibilityIdentifier("chat-history-retrying")
        }
    }
}

/// Above a chat's messages, while its history could not be read: says so
/// with Retry, or that it is read again.
private struct ChatHistoryRow: View {
    static let failed = "Couldn't load this chat's history"
    let history: WireTopicHistory
    let retry: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            switch history {
            case .failed:
                Image(systemName: "exclamationmark.triangle").foregroundStyle(Quiet.muted)
                Text(Self.failed).font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2)
                    .accessibilityIdentifier("chat-history-failed")
                Spacer(minLength: 8)
                Button("Retry", action: retry)
                    .font(Quiet.Fonts.chip)
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .accessibilityIdentifier("chat-history-retry")
            case .retrying:
                ProgressView().controlSize(.small)
                Text("Loading history").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                    .accessibilityIdentifier("chat-history-retrying")
                Spacer(minLength: 0)
            }
        }
        .padding(.horizontal, 4)
        .frame(maxWidth: .infinity, minHeight: 44)
    }
}

/// The open chat's scroll view, for rows the reader opens and closes.
private struct ChatScrollKey: EnvironmentKey {
    static let defaultValue: PullTracker? = nil
}

extension EnvironmentValues {
    var chatScroll: PullTracker? {
        get { self[ChatScrollKey.self] }
        set { self[ChatScrollKey.self] = newValue }
    }
}

extension View {
    /// Tells the chat's tracker where this row lies in the content, so a
    /// reader scrolled up keeps it in place as others change.
    func chatPlace(_ id: String, _ tracker: PullTracker) -> some View {
        onGeometryChange(for: CGRect.self) { $0.frame(in: .named(PullTracker.space)) } action: { tracker.placed(id, $0) }
            .onDisappear { tracker.removed(id) }
    }

    /// Opens a chat at its newest message and keeps a short one at the bottom, and one
    /// following its newest message at its end as its size changes, but never moves
    /// someone reading earlier messages as new ones arrive.
    @ViewBuilder func chatAnchor(keepingEnd: Bool = false) -> some View {
        if #available(iOS 18, *) {
            defaultScrollAnchor(.bottom, for: .initialOffset).defaultScrollAnchor(.bottom, for: .alignment)
                .defaultScrollAnchor(keepingEnd ? .bottom : nil, for: .sizeChanges)
        } else {
            defaultScrollAnchor(.bottom)
        }
    }
}

/// Finds, from inside a ScrollView's content, the UIKit scroll view it draws with.
struct ScrollViewProbe: UIViewRepresentable {
    var found: (UIScrollView) -> Void
    /// Whether it is in a window: a full-screen cover takes it out.
    var shown: (Bool) -> Void = { _ in }

    func makeUIView(context: Context) -> Probe { Probe(found: found, shown: shown) }
    func updateUIView(_ view: Probe, context: Context) {
        view.found = found
        view.shown = shown
    }

    final class Probe: UIView {
        var found: (UIScrollView) -> Void
        var shown: (Bool) -> Void

        init(found: @escaping (UIScrollView) -> Void, shown: @escaping (Bool) -> Void) {
            self.found = found
            self.shown = shown
            super.init(frame: .zero)
            isUserInteractionEnabled = false
        }

        required init?(coder: NSCoder) { nil }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            shown(window != nil)
            guard window != nil else { return }
            var view = superview
            while let current = view {
                if let scroll = current as? UIScrollView {
                    found(scroll)
                    return
                }
                view = current.superview
            }
        }
    }
}

struct JumpButton: View {
    var unread: Int
    var action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: "chevron.down")
                .font(.body.weight(.semibold))
                .frame(width: 44, height: 44)
                .foregroundStyle(Quiet.ink)
                .background(Quiet.paper2, in: Circle())
                .overlay(Circle().strokeBorder(Quiet.rule2, lineWidth: 1))
                .overlay(alignment: .topTrailing) {
                    if unread > 0 {
                        Text(unread > 99 ? "99+" : "\(unread)")
                            .font(Quiet.Fonts.count)
                            .monospacedDigit()
                            .foregroundStyle(Quiet.paper)
                            .padding(.horizontal, 5)
                            .frame(minWidth: 18, minHeight: 18)
                            .background(Quiet.ink, in: Capsule())
                            .offset(x: 6, y: -6)
                            .accessibilityLabel("\(unread) unread")
                    }
                }
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Jump to latest")
        .accessibilityIdentifier("jump-to-latest")
    }
}

/// Approvals are human-only and happen in the provider terminal.
struct ApprovalBanner: View {
    /// Where the agent runs, as `project · provider`, when known.
    var kicker: [String?] = []
    /// The chat's approval card answers the dialog.
    var answerable = false

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                StateGlyph(state: .approval, size: 9)
                Text(MetaLine(["Approval"] + kicker).text)
                    .font(Quiet.Fonts.kicker)
                    .foregroundStyle(Quiet.alarm)
                    .lineLimit(1)
            }
            Text("Approval required").font(Quiet.Fonts.heading).foregroundStyle(Quiet.ink)
            Text(answerable
                ? "Answer it below, or in the agent's terminal."
                : "Review it in the agent's terminal. The app never approves provider dialogs.")
                .font(.footnote)
                .foregroundStyle(Quiet.muted)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, Quiet.Metrics.gutter)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Quiet.paper)
        .overlay(alignment: .bottom) { Hairline() }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("approval-banner")
        .onAppear { Haptics.attention() }
    }
}

/// The line above the composer while the agent is at its provider's usage
/// limit: "Usage limit · Resets in 2h 10m" in the limit's tone, counting down
/// each minute.
struct UsageLimitBar: View {
    var resetsMs: Int64?

    var body: some View {
        TimelineView(.everyMinute) { context in
            HStack(spacing: 8) {
                StateGlyph(state: .limited, size: 9)
                    .accessibilityHidden(true)
                Text(VendettaKit.limitedLine(resetsMs, now: context.date))
                    .font(Quiet.Fonts.rowSecondary.monospacedDigit())
                    .foregroundStyle(Quiet.limit)
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
        }
        .background(Quiet.paper)
        .overlay(alignment: .top) { Hairline() }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("limit-bar")
    }
}

/// Above the composer while its agent runs an older build of its harness:
/// "Claude 2.1.330 · update available" in quiet text, and Restart.
struct UpdateBar: View {
    @Environment(AppModel.self) private var model
    var text: String
    var canRestart: Bool
    var restarting: Bool
    var restart: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "arrow.up.circle")
                .font(Quiet.Fonts.rowSecondary)
                .foregroundStyle(Quiet.faint)
                .accessibilityHidden(true)
            Text(text)
                .font(Quiet.Fonts.rowSecondary)
                .foregroundStyle(Quiet.muted)
                .lineLimit(1)
                .accessibilityIdentifier("update-text")
            Spacer(minLength: 0)
            if canRestart {
                if restarting {
                    Spinner(color: Quiet.muted, lineWidth: 1.5).frame(width: 13, height: 13)
                        .accessibilityLabel("Restarting")
                } else {
                    Button("Restart", action: restart)
                        .font(Quiet.Fonts.rowSecondary.weight(.semibold))
                        .foregroundStyle(Color.app)
                        .accessibilityIdentifier("update-restart")
                }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(Quiet.paper)
        .overlay(alignment: .top) { Hairline() }
        // The harness's name comes with the history.
        .task { if model.history.isEmpty { await model.refreshHistory() } }
    }
}

/// The line above the composer: while the agent works, `Working` and how
/// long the turn has taken; while it has a Progress, its counts and the item
/// in progress, opening to every item by phase. What is queued and the
/// accessory sit on the right. The choice to open it is remembered.
struct WorkingBar<Accessory: View>: View {
    /// The agent works, or its conversation resumes: the dot, the label, and the time.
    var working = true
    /// The agent's Progress, while it has one.
    var progress: WireProgress?
    /// The width the bar spans, its padding included; 0 before it is known.
    var width: CGFloat = 0
    /// The chat whose queue the line counts, when anything is queued.
    var queued: String? = nil
    /// The chat's messages, read as the elapsed time is drawn: the owner's prompt starts the turn.
    var turn: () -> [Message] = { [] }
    /// What the line says while working: "Starting…" while a conversation resumes.
    var label = "Working"
    /// Running only for background work its ended turn left: the line says so,
    /// with the worker's time since the turn ended, never a turn's timer.
    var background: WireTopicBackground? = nil
    /// When the running turn began, by the worker: the elapsed time counts
    /// from it, the same on every open, reconnect, and device.
    var started: Int64? = nil
    /// Shown on the right of the line, such as the composer's modes.
    @ViewBuilder var accessory: Accessory
    @AppStorage("progressExpanded") private var expanded = false
    /// When this device first saw the turn running, the bar appearing with it.
    @State private var seen = Date()
    @State private var queueOpen = false
    /// What the accessory, the queue count, and the lead (working, time, or
    /// the word) take of the bar: none depends on the item's text, so
    /// measuring them never feeds back into how much text shows.
    @State private var aside: CGFloat = 0
    @State private var queueWidth: CGFloat = 0
    @State private var lead: CGFloat = 0

    /// What the summary has: the bar less the accessory, the queue count, the lead, and the chevron.
    private var summaryRoom: CGFloat? {
        guard width > 0 else { return nil }
        let whole = width - 28
        let others = (aside > 0 ? aside + 8 : 0) + (queued != nil ? queueWidth + 8 : 0)
        return max(0, whole - others - lead - 6 - 6 - chevron)
    }
    @ScaledMetric(relativeTo: .caption2) private var chevron: CGFloat = 12

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                line.frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: 0) { accessory }
                    .fixedSize()
                    .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { aside = $0 }
            }
            if expanded, let progress {
                ScrollView {
                    ProgressList(progress: progress)
                        .padding(.top, 2)
                }
                .frame(maxHeight: 300)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.bottom, 8)
                .transition(.opacity)
                .accessibilityIdentifier("progress-list")
            }
        }
        // One quiet line on the message box, part of it: no rules around it.
        .padding(.horizontal, 14)
        .background(Quiet.paper)
        .sheet(isPresented: $queueOpen) {
            if let queued { QueueSheet(topic: queued) }
        }
    }

    private var line: some View {
        HStack(spacing: 8) {
            Button {
                Haptics.select()
                withAnimation(.quietMotion) { expanded.toggle() }
            } label: {
                HStack(spacing: 6) {
                    HStack(spacing: 6) {
                        if working {
                            StateGlyph(state: .running, size: 8)
                            if let background {
                                // Its jobs and how long since its turn ended, by the worker: the same on every open.
                                TimelineView(.periodic(from: .now, by: 15)) { context in
                                    Text(backgroundLine(background, now: context.date))
                                        .font(.subheadline.weight(.medium)).foregroundStyle(Quiet.ink)
                                        .fixedSize()
                                }
                                .accessibilityIdentifier("working-background")
                            } else {
                                // The words never break; the item gives way first.
                                Text(label).font(.subheadline.weight(.medium)).foregroundStyle(Quiet.ink)
                                    .fixedSize()
                                separator
                                // How long the turn has taken, each second.
                                TimelineView(.periodic(from: .now, by: 1)) { context in
                                    Text(Elapsed.text(context.date.timeIntervalSince(Elapsed.turnStart(turn(), seen: seen, started: started))))
                                        .font(Quiet.Fonts.time).monospacedDigit().foregroundStyle(Quiet.muted)
                                        .fixedSize()
                                }
                                .accessibilityIdentifier("working-elapsed")
                            }
                            if progress != nil { separator }
                        } else if progress != nil {
                            Text("Progress").font(.subheadline.weight(.medium)).foregroundStyle(Quiet.ink)
                                .fixedSize()
                        }
                    }
                    .fixedSize()
                    .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { lead = $0 }
                    if let progress {
                        // What the label leaves beside its lead and the chevron, measured.
                        ProgressSummaryLine(progress: progress, room: summaryRoom)
                    }
                    if progress != nil {
                        Image(systemName: expanded ? "chevron.down" : "chevron.up")
                            .font(.caption2.weight(.semibold)).foregroundStyle(Quiet.faint)
                            .frame(width: chevron)
                    }
                }
                // Its words and a little room above and below: the 44 points a tap needs.
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(progress == nil)
            .accessibilityHint(progress == nil ? "" : expanded ? "Hides the Progress" : "Shows the Progress")
            .accessibilityIdentifier("working-bar")
            if let queued {
                // Its own tap: it opens the queue, as the queue's line does.
                Button {
                    Haptics.select()
                    queueOpen = true
                } label: {
                    if progress != nil {
                        QueueCount(topic: queued, short: true)
                    } else {
                        // The words when they fit beside the lead, else the symbol and number:
                        // a long summary must never widen the line past the screen.
                        ViewThatFits(in: .horizontal) {
                            QueueCount(topic: queued)
                            QueueCount(topic: queued, short: true)
                        }
                    }
                }
                // Offered the line less the lead first, so the words show whenever they fit.
                .layoutPriority(1)
                .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { queueWidth = $0 }
                .buttonStyle(.plain)
                .accessibilityIdentifier("queue-bar")
            }
        }
    }

    private var separator: some View {
        Text("·").font(Quiet.Fonts.time).foregroundStyle(Quiet.faint)
    }
}

/// The response being read aloud, as a compact player: what it reads, where
/// it is, and the controls to scrub, skip, pause, change speed, or stop.
struct ListenBar: View {
    @Environment(AppModel.self) private var model
    let text: String
    @State private var scrubbing: Double?

    var body: some View {
        let speaker = model.speaker
        VStack(spacing: 10) {
            HStack(spacing: 10) {
                Image(systemName: "waveform")
                    .font(.headline)
                    .foregroundStyle(Color.onApp)
                    .frame(width: 34, height: 34)
                    .background(Color.app.gradient, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                    .symbolEffect(.variableColor.iterative, isActive: !speaker.paused && !speaker.loading)
                VStack(alignment: .leading, spacing: 1) {
                    Text(speaker.loading ? "Preparing the voice…" : "Reading aloud").font(.subheadline.weight(.semibold))
                    Text(text).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer(minLength: 0)
                Button {
                    Haptics.select()
                    speaker.stop()
                } label: {
                    Image(systemName: "xmark")
                        .font(.caption.weight(.bold))
                        .foregroundStyle(.secondary)
                        .frame(width: 30, height: 30)
                        .background(Color(uiColor: .tertiarySystemFill), in: Circle())
                }
                .frame(minWidth: 44, minHeight: 44)
                .accessibilityLabel("Stop")
            }
            if speaker.seekable, let duration = speaker.duration {
                VStack(spacing: 2) {
                    Slider(
                        value: Binding(
                            get: { scrubbing ?? speaker.progress },
                            set: { scrubbing = $0 }),
                        in: 0...1,
                        onEditingChanged: { editing in
                            if !editing, let fraction = scrubbing {
                                speaker.seek(to: fraction)
                                scrubbing = nil
                            }
                        })
                    HStack {
                        Text(Self.time((scrubbing ?? speaker.progress) * duration))
                        Spacer()
                        Text("-" + Self.time(duration * (1 - (scrubbing ?? speaker.progress))))
                    }
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.secondary)
                }
            } else {
                ProgressView(value: speaker.loading ? nil : speaker.progress)
                    .tint(.app)
            }
            HStack(spacing: 28) {
                Button { speaker.seekable ? speaker.skip(-15) : speaker.replay() } label: {
                    Image(systemName: speaker.seekable ? "gobackward.15" : "backward.end.fill").font(.title3)
                }
                .accessibilityLabel(speaker.seekable ? "Back 15 seconds" : "From the start")
                Button {
                    Haptics.select()
                    speaker.togglePause()
                } label: {
                    Image(systemName: speaker.paused ? "play.fill" : "pause.fill")
                        .font(.title2)
                        .foregroundStyle(Color.onApp)
                        .frame(width: 52, height: 52)
                        .background(Color.app.gradient, in: Circle())
                        .contentTransition(.symbolEffect(.replace))
                }
                .disabled(speaker.loading)
                .accessibilityLabel(speaker.paused ? "Play" : "Pause")
                Button { speaker.skip(15) } label: {
                    Image(systemName: "goforward.15").font(.title3)
                }
                .disabled(!speaker.seekable)
                .accessibilityLabel("Forward 15 seconds")
            }
            .frame(maxWidth: .infinity)
            .overlay(alignment: .trailing) {
                Button { speaker.cycleRate() } label: {
                    Text(String(format: "%g×", speaker.rate))
                        .font(.caption.weight(.bold).monospacedDigit())
                        .padding(.horizontal, 9)
                        .padding(.vertical, 5)
                        .background(Color(uiColor: .tertiarySystemFill), in: Capsule())
                }
                .frame(minWidth: 44, minHeight: 44)
                .accessibilityLabel("Speed \(String(format: "%g", speaker.rate)) times")
            }
            .buttonStyle(.plain)
            .foregroundStyle(.primary)
        }
        .padding(14)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .shadow(color: .black.opacity(0.12), radius: 14, y: 4)
        .padding(.horizontal, 10)
        .padding(.bottom, 8)
        .accessibilityIdentifier("listen-bar")
    }

    static func time(_ seconds: TimeInterval) -> String {
        let total = Int(max(0, seconds).rounded())
        return String(format: "%d:%02d", total / 60, total % 60)
    }
}

/// Talking with the agent instead of typing: an orb that follows your voice,
/// what is happening now, and controls to pause or leave.
struct VoiceModeBar: View {
    @Environment(AppModel.self) private var model
    let voice: VoiceMode
    /// Shows whom voice mode talks to, for the panel outside that chat.
    var showsChat = false
    @State private var drag: CGFloat = 0

    var body: some View {
        VStack(spacing: 14) {
            Capsule().fill(Color.secondary.opacity(0.4)).frame(width: 36, height: 5)
                .accessibilityHidden(true)
            if showsChat {
                Text(model.listing.displayName(voice.topic)).font(.subheadline.weight(.semibold))
                    .foregroundStyle(.secondary)
            }
            ZStack {
                Circle()
                    .fill(color.opacity(0.18))
                    .frame(width: 112, height: 112)
                    .scaleEffect(voice.phase == .listening ? 1 + CGFloat(voice.level) * 0.35 : 1)
                    .animation(.easeOut(duration: 0.12), value: voice.level)
                Circle().fill(color.gradient).frame(width: 76, height: 76)
                Image(systemName: symbol).font(.system(size: 30, weight: .semibold)).foregroundStyle(.white)
                    .contentTransition(.symbolEffect(.replace))
            }
            .accessibilityElement()
            .accessibilityLabel(status)
            .accessibilityIdentifier("voice-orb")
            Text(status).font(.headline)
            Text(hint).font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center)
            if voice.phase == .listening {
                Button {
                    voice.sendNow()
                } label: {
                    Label("Send Now", systemImage: "arrow.up.circle.fill")
                }
                .buttonStyle(.borderedProminent)
                .accessibilityIdentifier("voice-send")
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 8)
        .padding(.bottom, 18)
        .overlay(alignment: .topTrailing) {
            Button {
                Haptics.select()
                model.endVoiceMode()
            } label: {
                Image(systemName: "xmark")
                    .font(.subheadline.weight(.bold))
                    .foregroundStyle(.secondary)
                    .frame(width: 32, height: 32)
                    .background(Color(uiColor: .tertiarySystemFill), in: Circle())
            }
            .frame(minWidth: 44, minHeight: 44)
            .padding(10)
            .accessibilityLabel("End Voice Mode")
            .accessibilityIdentifier("voice-end")
        }
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
        .offset(y: max(0, drag))
        // Swiping the panel down ends voice mode.
        .gesture(
            DragGesture(minimumDistance: 10)
                .onChanged { drag = $0.translation.height }
                .onEnded { value in
                    if value.translation.height > 90 || value.predictedEndTranslation.height > 220 {
                        Haptics.select()
                        model.endVoiceMode()
                    }
                    withAnimation(.snappy) { drag = 0 }
                })
        .animation(.snappy, value: voice.phase)
        .accessibilityAction(named: "End Voice Mode") { model.endVoiceMode() }
    }

    private var color: Color {
        switch voice.phase {
        case .listening: return voice.heard ? .red : .app
        case .speaking: return .green
        case .needsScreen: return .orange
        default: return .gray
        }
    }

    private var symbol: String {
        switch voice.phase {
        case .listening: return "mic.fill"
        case .sending, .waiting: return "ellipsis"
        case .speaking: return "speaker.wave.2.fill"
        case .paused, .muted: return "mic.slash.fill"
        case .needsScreen: return "hand.raised.fill"
        }
    }

    private var status: String {
        switch voice.phase {
        case .listening: return voice.heard ? "Listening…" : "Speak now"
        case .sending: return "Sending"
        case .waiting: return "The agent is working"
        case .speaking: return "The agent is speaking"
        case .paused: return "Paused"
        case .muted: return "Muted"
        case .needsScreen: return "The agent needs you on screen"
        }
    }

    private var hint: String {
        switch voice.phase {
        case .listening:
            return voice.heard ? "Pause when you're done; it sends by itself." : "Start talking."
        case .speaking: return "Swipe down or tap ✕ to stop."
        case .paused: return "Allow the microphone to talk."
        case .muted: return "Unmute to talk."
        case .needsScreen: return "Answer on screen."
        case .sending, .waiting: return "Its reply will be read aloud."
        }
    }
}

/// Messages waiting for the end of the agent's turn: one line that opens the queue.
struct QueueBar: View {
    @Environment(AppModel.self) private var model
    let topic: String
    @State private var open = false

    var body: some View {
        let chat = model.feed(topic)
        let queue = chat.queue
        let dropped = chat.dropped?.count ?? 0
        let warn = queue?.paused == true || dropped > 0
        Button {
            Haptics.select()
            open = true
        } label: {
            HStack(spacing: 8) {
                Image(systemName: queue?.paused == true ? "pause.circle" : "clock.arrow.circlepath")
                    .foregroundStyle(warn ? Quiet.ask : Quiet.muted)
                Text(QueueCount.summary(queue, dropped: dropped)).font(Quiet.Fonts.time).monospacedDigit()
                    .foregroundStyle(warn ? Quiet.ask : Quiet.ink2).lineLimit(1).fixedSize()
                if let next = queue?.items.first {
                    Text(next.shown).font(.subheadline).foregroundStyle(Quiet.muted).lineLimit(1)
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.up").font(.caption.weight(.semibold)).foregroundStyle(Quiet.muted)
            }
            .frame(minHeight: 28)
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .background(Quiet.paper)
        .overlay(alignment: .top) { Hairline() }
        .accessibilityIdentifier("queue-bar")
        .sheet(isPresented: $open) { QueueSheet(topic: topic) }
    }
}

/// What is queued, as the working line counts it: `· 2 queued`, or `short`,
/// the queue's symbol and the number.
struct QueueCount: View {
    @Environment(AppModel.self) private var model
    let topic: String
    var short = false

    var body: some View {
        let chat = model.feed(topic)
        let queue = chat.queue
        let dropped = chat.dropped?.count ?? 0
        let warn = queue?.paused == true || dropped > 0
        let count = (queue?.items.isEmpty ?? true) ? (dropped > 0 ? dropped : 1) : queue?.items.count ?? 0
        HStack(spacing: 6) {
            Text("·").foregroundStyle(Quiet.faint)
            if short {
                Image(systemName: queue?.paused == true ? "pause.circle" : "clock.arrow.circlepath")
                    .imageScale(.small)
                Text("\(count)")
            } else {
                Text(Self.summary(queue, dropped: dropped)).lineLimit(1)
            }
        }
        .foregroundStyle(warn ? Quiet.ask : Quiet.muted)
        .font(Quiet.Fonts.time)
        .monospacedDigit()
        .fixedSize()
        .frame(minHeight: 44)
        .contentShape(Rectangle())
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Self.summary(queue, dropped: dropped))
    }

    static func summary(_ queue: MessageQueue?, dropped: Int) -> String {
        if dropped > 0 && (queue?.items.isEmpty ?? true) { return "\(dropped) queued lost in a restart" }
        let count = queue?.items.count ?? 0
        if queue?.paused == true { return "Queue paused · \(count)" }
        if count == 0 { return "Sending the last queued message" }
        return count == 1 ? "1 queued" : "\(count) queued"
    }
}

/// The chat's queue: reorder by dragging, swipe to delete, tap to edit.
struct QueueSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let topic: String
    @State private var editing: MessageQueue.Item?
    @State private var draft = ""

    var body: some View {
        let feed = model.feed(topic)
        let queue = feed.queue
        let dropped = feed.dropped ?? []
        NavigationStack {
            List {
                if queue?.paused == true {
                    Section {
                        Label("A queued message was refused, so the queue stopped.", systemImage: "pause.circle.fill")
                            .foregroundStyle(.orange)
                        Button("Resume Queue") { Task { await model.queue("resume", topic: topic) } }
                    }
                }
                if queue?.sending != nil {
                    Section {
                        Label("A queued message is with the agent; the next waits for its turn to end.", systemImage: "paperplane")
                            .font(.subheadline).foregroundStyle(.secondary)
                    }
                }
                Section {
                    ForEach(queue?.items ?? []) { item in
                        Button {
                            draft = item.shown
                            editing = item
                        } label: {
                            Text(item.shown).lineLimit(4).foregroundStyle(Color.primary)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                    .onMove { from, to in
                        guard let source = from.first, let item = queue?.items[source] else { return }
                        // The index after removing the moved item, as the server expects.
                        let index = to > source ? to - 1 : to
                        Task { await model.queue("move", topic: topic, id: item.id, index: index) }
                    }
                    .onDelete { offsets in
                        for offset in offsets {
                            if let item = queue?.items[offset] {
                                Task { await model.queue("remove", topic: topic, id: item.id) }
                            }
                        }
                    }
                } header: {
                    Text("Sent in order, each after the agent's turn ends")
                } footer: {
                    if (queue?.items ?? []).isEmpty { Text("Nothing is waiting.") }
                }
                if !dropped.isEmpty {
                    Section {
                        ForEach(dropped) { Text($0.shown).lineLimit(3).foregroundStyle(.secondary) }
                        Button("Queue Them Again") { model.restoreDropped(topic, queue: true) }
                        Button("Discard", role: .destructive) { model.restoreDropped(topic, queue: false) }
                    } header: {
                        Text("Lost when Vendetta restarted")
                    } footer: {
                        Text("These were never sent.")
                    }
                }
            }
            .navigationTitle("Queue")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Done") { dismiss() } }
                ToolbarItem(placement: .primaryAction) { EditButton() }
                if !(queue?.items ?? []).isEmpty {
                    ToolbarItem(placement: .bottomBar) {
                        Button("Clear Queue", role: .destructive) { Task { await model.queue("clear", topic: topic) } }
                    }
                }
            }
            .alert("Edit Queued Message", isPresented: Binding(get: { editing != nil }, set: { if !$0 { editing = nil } })) {
                TextField("Message", text: $draft, axis: .vertical)
                Button("Save") {
                    if let item = editing {
                        // The agent still gets the references for the names the edit keeps.
                        let text = item.edited(draft)
                        Task { await model.queue("edit", topic: topic, id: item.id, text: text) }
                    }
                    editing = nil
                }
                Button("Cancel", role: .cancel) { editing = nil }
            }
        }
        .presentationDetents([.medium, .large])
    }
}

/// Search within one chat: a field, how many messages match, and stepping
/// between them.
struct FindBar: View {
    @Binding var query: String
    let count: Int
    let index: Int
    var move: (Int) -> Void
    var done: () -> Void
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField("Search in chat", text: $query)
                    .focused($focused)
                    .submitLabel(.search)
                    .onSubmit { move(1) }
                    .accessibilityIdentifier("chat-find")
                if query.count >= 2 {
                    Text(count == 0 ? "None" : "\(index + 1) of \(count)")
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .background(Color(uiColor: .tertiarySystemFill), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            Button { move(-1) } label: { Image(systemName: "chevron.up") }
                .disabled(count == 0)
                .accessibilityLabel("Earlier match")
            Button { move(1) } label: { Image(systemName: "chevron.down") }
                .disabled(count == 0)
                .accessibilityLabel("Later match")
            Button("Done", action: done)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(.bar)
        .overlay(alignment: .bottom) { Divider() }
        .onAppear { focused = true }
    }
}

/// What a chat's agent records about itself: its model and reasoning effort,
/// how much of its context window is in use, the session's tokens, and plan
/// limits, each read from the agent's own files. While it shows it reads them
/// again every 10 seconds, as the board does its canvas, and on returning to
/// the app; its title says when the figures shown were read.
struct AgentInfoSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dynamicTypeSize) private var typeSize
    let topic: String
    @State private var info: AgentInfo?
    @State private var failure: String?
    /// When the figures shown arrived.
    @State private var readAt: Date?
    /// The last read failed, so the figures shown are older than it.
    @State private var stale = false
    /// The read that is out, which another joins rather than doubles.
    @State private var reading: Task<Void, Never>?
    /// The owner asked for the read that is out: it shows, and its failure says so.
    @State private var asked = false
    /// A model or effort change is out.
    @State private var changing = false
    @State private var typingModel = false
    @State private var typedModel = ""

    static let rereadNanoseconds: UInt64 = 10_000_000_000

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if let info {
                        content(info)
                    } else if let failure {
                        ContentUnavailableView(
                            "Couldn't Read Usage", systemImage: "exclamationmark.triangle", description: Text(failure))
                            .padding(.top, 40)
                    } else {
                        ProgressView().frame(maxWidth: .infinity).padding(.top, 40)
                    }
                }
                .padding(.horizontal, Quiet.Metrics.gutter)
                .padding(.bottom, 24)
            }
            .background { Quiet.paper.ignoresSafeArea() }
            // Below the bar, clear of its buttons; the app's own toasts are under this sheet.
            .overlay(alignment: .top) { ToastView() }
            .navigationTitle(model.listing.displayName(topic))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .principal) { title }
                ToolbarItem(placement: .topBarLeading) {
                    // A tap while a read is out waits for that read.
                    Button {
                        Haptics.select()
                        Task { await read(asked: true) }
                    } label: {
                        if asked {
                            Spinner(color: .app).frame(width: 15, height: 15)
                        } else {
                            Image(systemName: "arrow.clockwise")
                        }
                    }
                    .accessibilityLabel(asked ? "Refreshing" : "Refresh")
                    .accessibilityIdentifier("usage-refresh")
                }
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
            .refreshable { await read(asked: true) }
            .alert("Other Model", isPresented: $typingModel) {
                TextField("Model", text: $typedModel)
                    .autocorrectionDisabled()
                    .textInputAutocapitalization(.never)
                Button("Use") {
                    if let typed = LaunchPick.model(typedModel) { change(LaunchPick(model: typed)) }
                }
                .disabled(LaunchPick.model(typedModel) == nil)
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("Any model \(info?.providerName ?? "the agent") takes: one word, as its --model flag names it.")
            }
            .task { if model.launchOptions == nil { await model.refreshLaunchOptions() } }
            // At once, then every 10 seconds while the sheet shows and the app is
            // active; again on coming back to the app or back online.
            .task(id: scenePhase == .active && model.link == .online) {
                guard scenePhase == .active else { return }
                while !Task.isCancelled {
                    await read(asked: false)
                    try? await Task.sleep(nanoseconds: Self.rereadNanoseconds)
                }
            }
        }
    }

    /// The agent's name, and when its figures were read or that they are being read again.
    private var title: some View {
        VStack(spacing: 0) {
            Text(model.listing.displayName(topic)).font(.headline).lineLimit(1).minimumScaleFactor(0.7)
            if !typeSize.isAccessibilitySize {
                Group {
                    if asked && info != nil {
                        Text("Refreshing…")
                    } else if let readAt {
                        let time = readAt.formatted(.dateTime.hour().minute().second())
                        Text(stale ? "Not updated since \(time)" : "Updated \(time)").monospacedDigit()
                    }
                }
                .font(.caption)
                .foregroundStyle(.secondary)
                .contentTransition(.numericText())
                .accessibilityIdentifier("usage-updated")
            }
        }
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .accessibilityElement(children: .combine)
    }

    /// Reads the agent's figures, or waits for the read already out. A failed
    /// read keeps the figures shown and the title says since when; one the owner
    /// asked for also shows for at least a moment, and its failure is a toast.
    private func read(asked: Bool) async {
        let tapped = Date()
        if asked { self.asked = true }
        if let reading {
            await reading.value
        } else {
            let task = Task { await fetch() }
            reading = task
            await task.value
            reading = nil
        }
        guard asked else { return }
        let left = 0.4 - Date().timeIntervalSince(tapped)
        if left > 0 { try? await Task.sleep(nanoseconds: UInt64(left * 1_000_000_000)) }
        self.asked = false
    }

    private func fetch() async {
        let result = await model.agentInfo(topic: topic)
        switch result {
        case .success(let value):
            info = value
            failure = nil
            readAt = Date()
            stale = false
        case .failure(let error):
            if info == nil {
                failure = error.message
                return
            }
            stale = true
            if asked {
                Haptics.error()
                model.toast = .init(text: error.message, isError: true)
            }
        }
    }

    @ViewBuilder private func content(_ info: AgentInfo) -> some View {
        if info.supported == false {
            Text("Vendetta can't read usage for \(info.providerName) agents yet.")
                .foregroundStyle(Quiet.muted)
                .padding(.top, Quiet.Metrics.sectionAbove)
        } else {
            SectionLabel(title: "Model")
            VStack(alignment: .leading, spacing: 8) {
                Text(info.model?.name ?? info.model?.id ?? "Not recorded")
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(Quiet.ink)
                HStack(spacing: 6) {
                    TagLabel(info.modelProviderName, provider: info.provider ?? "")
                    if let effort = info.model?.effort { TagLabel("\(effort) effort") }
                }
                if let detail = info.model?.detail {
                    Text(detail).font(.caption).foregroundStyle(Quiet.muted)
                }
                if let logins = info.loginsLine {
                    Text("Logins · \(logins)").font(.caption).foregroundStyle(Quiet.muted)
                        .accessibilityIdentifier("agent-info-logins")
                }
                if let choices = model.launchOptions?.choices(for: info.provider ?? ""),
                    AgentChoice.offered(model.listing.topics[topic], choices) {
                    switcher(info, choices).padding(.top, 4)
                }
            }
            .padding(.top, 10)
            SectionLabel(title: "Context")
            context(info.context).padding(.top, 4)
            if let session = info.session {
                SectionLabel(title: "This Session")
                rows(self.session(session))
            }
            let limits = info.limits ?? []
            let more = self.more(info)
            if !limits.isEmpty || !more.isEmpty {
                SectionLabel(title: "Limits")
                ForEach(limits) { limit($0) }
                rows(more)
            }
            Group {
                if let asOf = info.asOfMs {
                    Text("From the agent's own records, as of \(Date(timeIntervalSince1970: TimeInterval(asOf) / 1000), format: .relative(presentation: .named)).")
                } else {
                    Text("From the agent's own records.")
                }
            }
            .font(.footnote)
            .foregroundStyle(Quiet.muted)
            .padding(.top, Quiet.Metrics.sectionAbove)
        }
    }

    /// Menus that move the running agent to another model or effort, each
    /// showing what it runs on now; a running turn finishes first.
    private func switcher(_ info: AgentInfo, _ choices: LaunchChoices) -> some View {
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(spacing: 8)) : AnyLayout(HStackLayout(alignment: .top, spacing: 8))
        return layout {
            LaunchChoice(title: "Switch model", value: "Change…", id: "usage-model") {
                ForEach(choices.models, id: \.id) { offered in
                    Button(offered.name) { change(LaunchPick(model: offered.id), choices) }
                }
                Button {
                    typedModel = ""
                    typingModel = true
                } label: {
                    Label("Other…", systemImage: "keyboard")
                }
            }
            if !choices.efforts.isEmpty {
                LaunchChoice(title: "Switch effort", value: info.model?.effort ?? "Default", id: "usage-effort") {
                    Picker("Effort", selection: Binding { info.model?.effort } set: { effort in
                        if let effort, effort != info.model?.effort { change(LaunchPick(effort: effort)) }
                    }) {
                        ForEach(choices.efforts, id: \.self) { Text($0).tag(Optional($0)) }
                    }
                }
            }
        }
        .disabled(changing)
        .opacity(changing ? 0.6 : 1)
    }

    /// Sends one change and reads the agent again once it was taken.
    private func change(_ pick: LaunchPick, _ choices: LaunchChoices? = nil) {
        guard !changing else { return }
        Haptics.select()
        changing = true
        Task {
            if await model.setAgentChoice(topic: topic, pick, choices: choices) { await read(asked: false) }
            changing = false
        }
    }

    /// Key and value rows, a hairline under each but the last.
    private func rows(_ rows: [(label: String, value: String)]) -> some View {
        RuledTable {
            ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                RuledRow(row.label, row.value, mono: true, divider: index < rows.count - 1)
            }
        }
    }

    @ViewBuilder private func context(_ context: AgentInfo.Context?) -> some View {
        if let used = context?.used {
            if let fraction = context?.fraction, let window = context?.window {
                RuledRow(
                    "In use", "\(AgentInfo.tokens(used)) of \(AgentInfo.tokens(window)) · \(Int((fraction * 100).rounded()))%",
                    mono: true, divider: false)
                LimitBar(fraction: fraction)
            } else {
                RuledRow("In use", "\(AgentInfo.tokens(used)) tokens", mono: true, divider: false)
            }
        } else {
            Text("Not recorded").foregroundStyle(Quiet.muted).padding(.vertical, 8)
        }
    }

    private func session(_ session: AgentInfo.Session) -> [(label: String, value: String)] {
        var rows: [(label: String, value: String)] = []
        if let input = session.input { rows.append(("Input", AgentInfo.tokens(input))) }
        if let output = session.output {
            let thinking = session.reasoning.flatMap { $0 > 0 ? " · \(AgentInfo.tokens($0)) thinking" : nil } ?? ""
            rows.append(("Output", AgentInfo.tokens(output) + thinking))
        }
        if let read = session.cacheRead { rows.append(("Cache read", AgentInfo.tokens(read))) }
        if let write = session.cacheWrite { rows.append(("Cache write", AgentInfo.tokens(write))) }
        if let responses = session.responses { rows.append(("Responses", "\(responses)")) }
        if let cost = session.costUSD { rows.append(("Cost", cost.formatted(.currency(code: "USD")))) }
        return rows
    }

    /// The plan and credits, under the limits.
    private func more(_ info: AgentInfo) -> [(label: String, value: String)] {
        var rows: [(label: String, value: String)] = []
        if let plan = info.plan { rows.append(("Plan", AgentInfo.planName(plan))) }
        if let credits = info.credits, credits.unlimited == true || credits.balance != nil {
            rows.append(("Credits", credits.unlimited == true ? "Unlimited" : credits.balance ?? ""))
        }
        return rows
    }

    private func limit(_ limit: AgentInfo.Limit) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text([limit.name, limit.scope].compactMap { $0 }.joined(separator: " · "))
                    .font(Quiet.Fonts.label)
                    .foregroundStyle(Quiet.muted)
                Spacer()
                if let percent = limit.usedPercent {
                    Text("\(Int(percent.rounded()))%").font(Quiet.Fonts.figure).monospacedDigit().foregroundStyle(Quiet.ink)
                }
            }
            LimitBar(
                fraction: (limit.usedPercent ?? 0) / 100,
                resets: limit.resetsAtMs.map {
                    let left = AgentInfo.countdown(to: $0)
                    return left == "now" ? "resets now" : "resets in \(left)"
                })
            if let asOf = limit.asOfMs {
                Text("as of \(Date(timeIntervalSince1970: TimeInterval(asOf) / 1000), format: .relative(presentation: .named))")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.faint)
                    .frame(maxWidth: .infinity, alignment: .trailing)
            }
        }
        .padding(.vertical, 8)
    }
}

/// Where the owner interrupted the agent's turn, under the turn's last message.
struct InterruptedMark: View {
    var body: some View {
        Label("Interrupted", systemImage: "stop.circle")
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.muted)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.top, 4)
            .accessibilityIdentifier("interrupted")
    }
}

/// In the composer's place while the chat's worker is out of reach: the app is direct
/// to another worker, and nothing reaches this one until the coordinator is back.
/// In place of the composer, for an exited chat whose conversation can't
/// continue: why, and Delete.
struct EndedComposerNote: View {
    var note: String
    var delete: () -> Void

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            Text(note)
                .font(.footnote)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier("ended-composer-note")
            Button(role: .destructive, action: delete) {
                Label("Delete", systemImage: "trash")
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .accessibilityIdentifier("ended-delete")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(.bar)
    }
}

struct UnreachableComposerNote: View {
    var note: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "server.rack")
            Text(note).fixedSize(horizontal: false, vertical: true)
        }
        .font(.footnote)
        .foregroundStyle(.secondary)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(.bar)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("unreachable-composer-note")
    }
}
