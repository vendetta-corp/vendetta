import SwiftUI
import VendettaKit

/// Every chat of every computer, whatever its age, to read: History's "All chats".
struct LogListView: View {
    @Environment(AppModel.self) private var model
    var query: String
    /// Rows in the list, more as the reader comes to the last.
    @State private var shown = LogListView.page
    /// The one that lists them: `model` is another computer's already as this screen goes with a switch.
    @State private var reader: LogReader?
    static let page = 100

    var body: some View {
        let list = model.log.list
        let again = { model.log.refresh() }
        List {
            Group {
                if let above = list?.above { LogNoticeBar(notice: above, again: again) }
                if let instead = list?.instead, !instead.loading {
                    LogEmpty(notice: instead, again: again).aloneInScroll()
                } else if list == nil || list?.instead != nil {
                    Section { ForEach(0..<5, id: \.self) { _ in SkeletonRow() } }
                }
                if let chats = list?.chats {
                    ForEach(chats.prefix(shown)) { chat in
                        Button { model.push(.log(chat.name)) } label: { LogRow(chat: chat) }
                            .buttonStyle(.plain)
                            .listRowInsets(TopicRow.insets)
                            .accessibilityIdentifier("log-\(chat.name.chat)")
                    }
                    if chats.count > shown {
                        // A row of its own: it shows once the reader is near.
                        Color.clear.frame(height: 1).onAppear { shown += Self.page }
                    }
                }
            }
            .quietListRows()
        }
        .listStyle(.plain)
        .quietListSurface()
        .environment(\.defaultMinListRowHeight, 0)
        .refreshable { model.log.refresh() }
        .onChange(of: query, initial: true) { _, query in
            shown = Self.page
            model.log.query = query
        }
        .onAppear {
            reader = model.log
            reader?.showList()
        }
        .onDisappear { reader?.hideList() }
    }
}

/// A chat of the list: its harness, its name, when it was last active, where it ran, and as of when it is shown.
struct LogRow: View {
    let chat: LoggedChat
    @ScaledMetric(relativeTo: .body) private var line: CGFloat = 21

    var body: some View {
        HStack(alignment: .top, spacing: Quiet.Metrics.iconGap) {
            ProviderIcon(provider: chat.harness, size: 15).frame(width: Quiet.Metrics.icon).frame(minHeight: line)
            // Both times are told from now: "today" too is another day's after midnight.
            TimelineView(.periodic(from: .now, by: 60)) { context in
                VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                    HStack(spacing: 6) {
                        Text(chat.title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(1)
                        Spacer(minLength: 4)
                        Text(Spans.ago(chat.active, now: context.date))
                            .font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).fixedSize()
                    }
                    PlaceLine(parts: chat.place, font: Quiet.Fonts.time)
                    if let asOf = chat.asOf {
                        Text("as of \(LogReader.moment(asOf))").font(Quiet.Fonts.time).foregroundStyle(Quiet.muted)
                    }
                }
            }
        }
        .padding(.vertical, Quiet.Metrics.rowPad)
        .rowRule()
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityHint("Opens the chat to read")
    }
}

/// What is said of the chats or of one, in a line above them: tapped, it is tried again where that can help.
struct LogNoticeBar: View {
    let notice: LogNotice
    let again: () -> Void

    var body: some View {
        if notice.again {
            Button(action: again) { line }.buttonStyle(.plain).accessibilityHint("Tries again")
        } else {
            line
        }
    }

    private var line: some View {
        HStack(spacing: 8) {
            if notice.loading {
                ProgressView().controlSize(.small)
            } else if notice.again {
                Image(systemName: "arrow.clockwise").accessibilityHidden(true)
            }
            Text(notice.title).fixedSize(horizontal: false, vertical: true)
        }
        .font(Quiet.Fonts.meta)
        .foregroundStyle(Quiet.ink2)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, Quiet.Metrics.side)
        .padding(.vertical, 6)
        .background(Quiet.paper)
        .tapArea(above: 8, below: 8)
        .accessibilityIdentifier("log-notice")
    }
}

/// What stands where there is no chat, or none of its messages.
struct LogEmpty: View {
    let notice: LogNotice
    let again: () -> Void

    var body: some View {
        if notice.loading {
            ProgressView(notice.title)
        } else if notice.again {
            EmptyState(notice.title, notice.hint) {
                Button("Try again", action: again).buttonStyle(ChatButtonStyle(fills: false)).accessibilityIdentifier("log-again")
            }
        } else {
            EmptyState(notice.title, notice.hint)
        }
    }
}

/// While its screen shows an app's chat, that is read and drawn from the message log, if its topic has a `log`.
struct FollowsLog: ViewModifier {
    @Environment(AppModel.self) private var model
    let topic: String?
    /// The one that reads it, as in `LogListView`.
    @State private var reader: LogReader?

    func body(content: Content) -> some View {
        content
            .onAppear {
                guard reader == nil, let topic else { return }
                reader = model.log
                reader?.follow(topic)
            }
            .onDisappear {
                if let topic { reader?.unfollow(topic) }
                reader = nil
            }
    }
}

/// One chat read from the message log, to read only: its messages as a chat draws them, and quiet lines for the tools
/// called and what the log notes.
struct LogChatView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var colorScheme
    let name: LogName
    @State private var view: LogView?
    /// The one that reads it, as in `LogListView`.
    @State private var reader: LogReader?
    @State private var scroll = ChatScroll()
    @State private var reading: Message?
    /// The routine runs opened here.
    @State private var openRuns: Set<String> = []
    @State private var width: CGFloat = ChatView.windowWidth
    @AppStorage(ChatView.thinkingKey) private var thinking = true
    @AppStorage(ChatView.toolCallsKey) private var toolCalls = true
    @AppStorage(ChatViewMode.key) private var modeSetting = ChatViewMode.normal.rawValue

    /// How it shows its messages: as this device's chats do.
    private var options: RowsOptions {
        let mode = ChatViewMode(rawValue: modeSetting) ?? .normal
        return RowsOptions(
            rows: .max, showThinking: mode.resolves(thinking, reply: false, all: true),
            showToolCalls: mode.resolves(toolCalls, reply: false, all: true), mode: mode.kit)
    }

    var body: some View {
        let drawn = view?.drawn
        let items = LogItems.of(drawn, olderLoading: view?.loadingOlder == true, olderRefused: view?.olderRefused == true, collapsed: Set(model.collapsed), openRuns: openRuns)
        let media = drawn.map { MediaItem.list($0.rows.shown) } ?? []
        GeometryReader { geometry in
            ChatListView(
                scroll: scroll, items: items, insets: geometry.safeAreaInsets, render: { AnyView(cell($0)) },
                native: { native($0) }, actions: actions
            )
            .ignoresSafeArea(edges: .vertical)
        }
        .background { Quiet.paper.ignoresSafeArea() }
        .background { NearTop(scroll: scroll) { older() } }
        .safeAreaInset(edge: .top, spacing: 0) {
            VStack(spacing: 0) {
                Hairline()
                ConnectionBanner()
                ForEach(drawn?.says.above ?? [], id: \.self) { notice in
                    LogNoticeBar(notice: notice) { if let view { model.log.retry(view) } }
                }
            }
            .background { Quiet.paper.ignoresSafeArea(edges: .top) }
        }
        .overlay(alignment: .bottomTrailing) { JumpOverlay(scroll: scroll, unread: 0) }
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        .environment(\.chatScroll, scroll)
        .environment(\.chatMedia, media)
        .environment(\.hidesToolCalls, !options.showToolCalls)
        .environment(\.openReference) { reference, refs in Task { await model.openReference(reference, refs: refs, from: nil) } }
        .environment(\.openPluginPage) { plugin, page in model.push(.plugin(plugin: plugin, page: page)) }
        .sheet(item: $reading) { MessageReader(message: $0) }
        .toolbarBackground(.hidden, for: .navigationBar)
        .navigationTitle(drawn?.says.title ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { toolbar(drawn?.says) }
        .tint(Quiet.ink)
        .onAppear {
            scroll.follow()
            guard view == nil else { return }
            reader = model.log
            view = reader?.show(name, options)
        }
        .onDisappear {
            reader?.hide(name)
            view = nil
        }
        .onChange(of: options) { _, options in if let view { model.log.show(view, options) } }
        .onChange(of: drawn?.rows.rows.isEmpty != false, initial: true) { _, empty in scroll.holdsRows = !empty }
        // What was read is not here any more.
        .onChange(of: drawn?.jumped ?? 0) { _, jumped in if jumped > 0 { scroll.follow() } }
        // Still at the top once older ones came, as with a short page, it asks for the next.
        .onChange(of: [drawn?.oldest, view?.loadingOlder == true ? 1 : 0]) { was, now in
            guard was[1] == 1, now[1] == 0, view?.olderRefused != true else { return }
            Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(300))
                if scroll.nearTop { older() }
            }
        }
        .onChange(of: model.isOnline) { _, online in if online, scroll.nearTop { older() } }
    }

    private func older() { if let view { model.log.older(view) } }

    @ToolbarContentBuilder private func toolbar(_ says: LogSays?) -> some ToolbarContent {
        let live = says?.chat.flatMap(model.liveChat)
        ToolbarItem(placement: .principal) {
            VStack(spacing: 1) {
                Text(says?.title ?? "").font(.system(size: 16, weight: .semibold)).foregroundStyle(Quiet.ink).lineLimit(1)
                if let chat = says?.chat { PlaceLine(parts: chat.place, provider: chat.harness, font: .system(size: 12.5), logo: 12) }
            }
            .frame(width: ChatTitleWidth.between(width))
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("log-title")
            // The bar keeps a title it shows at the size it first had.
            .id("\(says?.title ?? "") \(says?.chat?.place.count ?? 0) \(Int(width))")
        }
        ToolbarItem(placement: .topBarTrailing) {
            if let live {
                Button { model.show(.topic(live)) } label: { Image(systemName: "bubble.left.and.text.bubble.right") }
                    .accessibilityLabel("Open chat")
                    .accessibilityIdentifier("log-open-chat")
            }
        }
    }

    // MARK: Rows

    @ViewBuilder private func cell(_ item: ChatItem) -> some View {
        Group {
            switch item.look {
            case .row(let look): row(look).coordinateSpace(.named(CardSpace.name)).environment(\.chatRowID, look.row.id)
            case .line: line(item.id)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.horizontal, Quiet.Metrics.chatEdge)
        .frame(maxWidth: .infinity)
    }

    @ViewBuilder private func line(_ id: String) -> some View {
        if id == ChatScroll.older {
            if view?.olderRefused == true {
                Button("Show earlier messages", action: older)
                    .buttonStyle(ChatButtonStyle(fills: false))
                    .frame(maxWidth: .infinity, minHeight: 44)
                    .accessibilityIdentifier("log-older")
            } else {
                OlderRow(loading: view?.loadingOlder == true)
            }
        } else if id == LogItems.empty, let instead = view?.drawn?.says.instead {
            LogEmpty(notice: instead) { if let view { model.log.retry(view) } }.padding(.top, 80)
        } else if let day = LogItems.day(id, view?.drawn) {
            DayHeader(date: day)
        } else if let line = LogItems.line(id, view?.drawn?.rows.lines) {
            LogItems.view(line)
        }
    }

    @ViewBuilder private func row(_ look: ChatView.RowLook) -> some View {
        VStack(spacing: 2) {
            if case .message(let message) = look.row {
                if let run = look.routine {
                    RoutineRunRow(run: run, open: look.routineOpen, readOnly: true, toggle: { toggleRun(run.id) }, reading: { reading = $0 })
                } else if let drawn = look.looks[message.id] {
                    MessageRow(
                        message: message, look: drawn, latest: false, running: false, reply: nil, open: { reading = $0 },
                        toggle: { toggle(message.id) }, thread: look.thread, collapsed: look.collapsed.contains(message.id),
                        readOnly: true, speaking: false
                    )
                    .equatable()
                    .padding(.top, ChatBubble.above(first: look.first))
                    .id(message.id)
                }
            }
            if look.marked { InterruptedMark() }
        }
    }

    /// A row UIKit draws, as in a chat (`ChatView.native`).
    private func native(_ item: ChatItem) -> ChatBubble.Row? {
        guard case .row(let look) = item.look, case .message(let message) = look.row, look.routine == nil, !look.marked, look.thread == nil,
            let drawn = look.looks[message.id]
        else { return nil }
        let sender = message.origin?.topic.flatMap { model.listing.topics[$0] != nil ? $0 : nil }
        return ChatBubble.Row(
            message: message, look: drawn, day: nil, collapsed: look.collapsed.contains(message.id), active: false,
            hidesToolCalls: !options.showToolCalls, dark: colorScheme == .dark, sender: sender, replies: [], names: [:])
    }

    private var actions: ChatBubble.Actions {
        ChatBubble.Actions(
            reply: nil,
            read: { reading = $0 },
            toggle: { toggle($0) },
            think: { [model, scroll] id in
                scroll.holdPlace(in: id, opens: !model.isCollapsed(id))
                model.toggleCollapsed(id)
            },
            listen: { _ in },
            open: { [model] url, refs in
                if let link = PageMarks.link(url) {
                    model.push(.plugin(plugin: link.plugin, page: link.page))
                    return true
                }
                guard let target = Reference(url) else { return false }
                Task { await model.openReference(target, refs: refs, from: nil) }
                return true
            },
            chat: { [model] topic in
                Haptics.select()
                model.push(.topic(topic))
            },
            replyItem: { _ in })
    }

    private func toggle(_ id: String) {
        let message = view?.drawn?.rows.shown.first { $0.id == id }
        // One sent in the owner's place starts folded: for it the list holds those opened.
        scroll.holdPlace(in: id, opens: model.isCollapsed(id) != (message?.origin != nil))
        model.toggleCollapsed(id)
    }

    private func toggleRun(_ id: String) {
        Haptics.select()
        scroll.holdPlace(in: id, opens: false)
        withAnimation(.quietMotion) {
            if !openRuns.insert(id).inserted { openRuns.remove(id) }
        }
    }
}

/// What the list of a chat of the message log holds: its rows, and lines of their own for its days and for what draws no
/// message, so each row stays as it is when older ones come above it.
enum LogItems {
    static let empty = "~empty"
    private static let quiet = "~line ", days = "~day "

    @MainActor static func of(
        _ drawn: LogDrawn?, olderLoading: Bool, olderRefused: Bool, collapsed: Set<String> = [], openRuns: Set<String> = []
    ) -> [ChatItem] {
        guard let drawn else { return [] }
        var items: [ChatItem] = []
        items.reserveCapacity(drawn.rows.rows.count * 2)
        if drawn.more { items.append(ChatItem(id: ChatScroll.older, look: .line("older \(olderLoading) \(olderRefused)"))) }
        if let instead = drawn.says.instead { items.append(ChatItem(id: empty, look: .line("\(instead)"))) }
        let rows = drawn.rows
        items += lines(rows.lines[""])
        for (index, row) in rows.rows.enumerated() {
            let start = row.messages[0]
            if rows.days[index] { items.append(ChatItem(id: days + start.id, look: .line("day \(start.ts)"))) }
            var look = ChatView.RowLook(row: silent(ChatView.steady(row)))
            look.first = rows.looks[start.id]?.first ?? true
            look.last = rows.looks[start.id]?.last ?? true
            look.thread = rows.threads[start.id]
            look.routine = rows.routine[start.id]
            look.routineOpen = openRuns.contains(start.id)
            look.readOnly = true
            for message in row.messages {
                look.looks[message.id] = rows.looks[message.id]
                if collapsed.contains(message.id) { look.collapsed.insert(message.id) }
                if rows.interrupted.contains(message.id) { look.marked = true }
            }
            items.append(ChatItem(id: row.id, revision: ChatView.revision(row, look), look: .row(look)))
            items += lines(rows.lines[row.id])
        }
        return items
    }

    static func lines(_ lines: [LogLine]?) -> [ChatItem] {
        (lines ?? []).map { ChatItem(id: quiet + $0.id, look: .line("\($0.kind) \($0.lead) \($0.what)")) }
    }

    /// Listen reads a chat the app follows, which this is not.
    private static func silent(_ row: ChatRow) -> ChatRow {
        guard case .message(var message) = row else { return row }
        message.mayBeSpoken = false
        return .message(message)
    }

    static func day(_ id: String, _ drawn: LogDrawn?) -> Date? {
        guard id.hasPrefix(days) else { return nil }
        return drawn?.rows.shown.first { $0.id == id.dropFirst(days.count) }?.date
    }

    static func view(_ line: LogLine) -> some View {
        QuietLine(symbol: line.symbol, lead: line.lead, what: line.what).padding(.top, 4)
    }

    static func line(_ id: String, _ lines: [String: [LogLine]]?) -> LogLine? {
        guard id.hasPrefix(quiet) else { return nil }
        for lines in (lines ?? [:]).values {
            if let line = lines.first(where: { $0.id == id.dropFirst(quiet.count) }) { return line }
        }
        return nil
    }
}

extension LogLine {
    var symbol: String {
        switch kind {
        case .tools: "wrench"
        case .question: "questionmark.circle"
        case .approval: "checkmark.shield"
        case .note: "info.circle"
        }
    }
}
