import SwiftUI
import UIKit
import VendettaKit

/// The chat's actions, in its bar: apart from the chat, as they read what changes
/// with any chat (the listing, unread chats), so those never redraw its messages.
struct ChatMenu: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    let running: Bool
    let stopNow: Date
    @Binding var photos: Bool
    @Binding var refreshes: Int
    /// How many times Search in chat was chosen.
    @Binding var finds: Int
    @Binding var inspecting: AgentInfoPage?
    /// How much of the chat shows (`ChatViewMode`).
    @Binding var mode: String
    @Binding var changes: Bool
    @Binding var renaming: Bool
    @Binding var choosingManagers: Bool
    @Binding var choosingTeam: Bool
    @Binding var addingToTeam: Bool
    @Binding var picturing: Bool
    @Binding var confirmStop: Bool
    @Binding var confirmForceStop: Bool
    @Binding var confirmDelete: Bool
    @Binding var restartAsking: String?
    private var info: Topic? { model.feed(topic).topic }

    var body: some View {
        Menu {
            ChatBarMenuItems(
                topic: topic, stopNow: stopNow, photos: $photos, refreshes: $refreshes, finds: $finds,
                inspecting: $inspecting, mode: $mode, changes: $changes, renaming: $renaming, choosingManagers: $choosingManagers,
                choosingTeam: $choosingTeam, addingToTeam: $addingToTeam, picturing: $picturing,
                confirmStop: $confirmStop, confirmForceStop: $confirmForceStop, restartAsking: $restartAsking,
                confirmDelete: $confirmDelete)
        } label: {
            let updateBadge = info.map { restartable($0) && model.updateLine($0) != nil } ?? false
            ZStack(alignment: .topTrailing) {
                Image(systemName: "ellipsis").foregroundStyle(Quiet.ink)
                if updateBadge {
                    Text("1")
                        .font(.system(size: 9, weight: .bold))
                        .foregroundStyle(Quiet.onTone)
                        .padding(.horizontal, 4)
                        .frame(minWidth: 15, minHeight: 15)
                        .background(Quiet.ready, in: Capsule())
                        .offset(x: 9, y: -9)
                        .accessibilityLabel("1 update available")
                }
            }
        }
        .tint(Quiet.ink)
        .accessibilityIdentifier("chat-actions")
    }
}

extension ChatMenu {
    /// Whether this chat's agent can restart from its menu: live, not starting, managed, in reach.
    private func restartable(_ info: Topic) -> Bool {
        info.state != .exited && !info.starting && info.access.manages && model.outOfReach(info) == nil
    }
}

/// The chat's name and, below it, where its agent runs, in its bar: apart from the chat, as they
/// read what changes with any chat, so those never redraw its messages. As wide as the room
/// between the bar's buttons, so it stays centred and a long name truncates in every state.
/// A tap opens everything about the agent.
struct ChatTitle: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    let title: String
    /// The room between the bar's buttons; nil until the chat's width is known.
    let width: CGFloat?
    let open: () -> Void

    /// What the bar's buttons take on each side of the title: the margin, a button, and a gap.
    static let buttons: CGFloat = 72

    /// The title's width in a chat `chat` points wide; nil before that is known.
    static func width(in chat: CGFloat) -> CGFloat? {
        chat > 0 ? max(120, chat - 2 * buttons) : nil
    }

    var body: some View {
        Button {
            Haptics.select()
            open()
        } label: {
            // Like system bars, the title stops growing before accessibility sizes.
            ChatTitleWords(topic: topic, title: title).dynamicTypeSize(...DynamicTypeSize.xLarge)
            .frame(width: width)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(topic == nil)
        .accessibilityElement(children: .combine)
        .accessibilityHint("Shows where it runs, its model and its usage")
        .accessibilityIdentifier("chat-title")
    }
}

/// The title's name and place. Its sizes scale in a view of their own, inside the title's limit on them.
private struct ChatTitleWords: View {
    @Environment(AppModel.self) private var model
    @Environment(\.horizontalSizeClass) private var sizeClass
    let topic: String?
    let title: String
    @ScaledMetric(relativeTo: .callout) private var name: CGFloat = 16
    @ScaledMetric(relativeTo: .footnote) private var place: CGFloat = 12.5

    var body: some View {
        let feed = model.feed(topic)
        // On a phone what stays true of it goes under the name, which has little room beside the bar's buttons.
        let phone = sizeClass != .regular
        VStack(spacing: 1) {
            HStack(spacing: 6) {
                if let info = feed.topic {
                    StateGlyph(state: model.headState(info), size: 14)
                    if let picture = info.picture { TitlePicture(picture: picture, size: 18) }
                }
                Text(title).font(.system(size: name, weight: .semibold)).foregroundStyle(Quiet.ink)
                    .lineLimit(1).truncationMode(.tail)
                if let info = feed.topic { ChatMarks(topic: info, only: phone ? .muted : nil) }
                LookMark(mark: feed.headMark)
                if topic != nil {
                    Image(systemName: "chevron.down").symbolSize(9, .bold).foregroundStyle(Quiet.muted)
                        .accessibilityHidden(true)
                }
            }
            let placed = feed.place.contains { $0.kind != .manager }
            let below = phone ? feed.topic.flatMap { ChatMarks.stays($0) ? $0 : nil } : nil
            if placed || below != nil {
                HStack(spacing: 6) {
                    if placed {
                        PlaceLine(
                            parts: feed.place, provider: feed.topic?.provider ?? topic.flatMap { model.historyProvider(for: $0) },
                            without: [.manager], font: .system(size: place), logo: 12)
                    }
                    if let below { ChatMarks(topic: below, only: .stays) }
                }
            }
        }
    }
}

/// Words a usage limit's countdown again as each minute passes, while its chat or its info sheet shows;
/// an agent without one runs no clock.
struct LimitClock: ViewModifier {
    @Environment(AppModel.self) private var model
    let topic: String?

    func body(content: Content) -> some View {
        content.task(id: model.feed(topic).topic?.state == .limited) {
            while let topic, !Task.isCancelled, model.feed(topic).topic?.state == .limited {
                model.refreshWords([topic])
                let wait = 60 - Date().timeIntervalSince1970.truncatingRemainder(dividingBy: 60)
                try? await Task.sleep(for: .seconds(wait))
            }
        }
    }
}

extension AppModel {
    /// The state a chat's title shows, its row's: none known while its host, sandbox or share is out of reach.
    func headState(_ info: Topic) -> AgentState {
        feed(info.id).look.state
    }
}

/// The approval banner, saying where the agent runs: apart from the chat, as
/// project names change with any chat.
struct ChatApprovalBanner: View {
    @Environment(AppModel.self) private var model
    let info: Topic

    var body: some View {
        ApprovalBanner(kicker: model.runsIn(info))
    }
}

extension AppModel {
    /// Where a chat's agent runs: its project, its place (`arch · sandbox home`), and
    /// its provider, those the app knows. A worker out of reach says so apart, by name.
    func runsIn(_ info: Topic) -> [String?] {
        let provider = historyProvider(for: info.id)
        let at = unreachableWorker(info) == nil ? place(of: info)?.full : nil
        return [info.group == nil ? nil : listing.projectName(info), at, provider.map(harnessName)]
    }
}

struct DayHeader: View {
    var date: Date
    /// "Thursday, Dec 17"; `ChatBubble` draws its days in the same words.
    static let format = Date.FormatStyle.dateTime.weekday(.wide).day().month()

    /// One of another year says which.
    static func words(_ date: Date) -> String {
        date.formatted(Calendar.current.isDate(date, equalTo: .now, toGranularity: .year) ? format : format.year())
    }

    var body: some View {
        Text(Self.words(date))
            .font(Quiet.Fonts.meta.weight(.medium))
            .foregroundStyle(Quiet.ink2)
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
    /// The chat's list, which reports the pull.
    var tracker: ChatScroll
    var action: () async -> Bool
    @State private var phase = Phase.idle
    /// Past the end, so about twice that of finger travel against the bounce.
    static let distance: CGFloat = 100

    enum Phase: Equatable {
        case idle, refreshing, done(Bool)
    }

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottom) {
                if #available(iOS 18, *) {
                    indicator
                        .allowsHitTesting(false)
                        .animation(.snappy, value: phase)
                }
            }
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
        let pull = tracker.pull
        let progress = min(pull / Self.distance, 1)
        switch phase {
        case .idle where pull > 6:
            ZStack {
                Circle().stroke(.quaternary, lineWidth: 3)
                Circle()
                    .trim(from: 0, to: progress)
                    .stroke(progress >= 1 ? Quiet.ink : Quiet.muted, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                    .rotationEffect(.degrees(-90))
                Image(systemName: "arrow.clockwise")
                    .font(.footnote.weight(.bold))
                    .foregroundStyle(progress >= 1 ? Quiet.ink : Quiet.muted)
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
                    .foregroundStyle(ok ? Quiet.live : Quiet.ask)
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
        .secondFont(.medium)
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .foregroundStyle(Quiet.ink)
        .background(Quiet.paper2, in: Capsule())
        .overlay(Capsule().strokeBorder(Quiet.rule2))
        .padding(.bottom, 10)
        .transition(.move(edge: .bottom).combined(with: .opacity))
    }
}

/// Above a chat's oldest message while Vendetta holds older ones: a spinner
/// while they load, the same height either way so nothing shifts.
struct OlderRow: View {
    let loading: Bool

    var body: some View {
        HStack(spacing: 8) {
            ProgressView().controlSize(.small)
            Text("Loading earlier messages").font(.footnote).foregroundStyle(Quiet.ink2)
        }
        .opacity(loading ? 1 : 0)
        .frame(maxWidth: .infinity, minHeight: 36)
        .accessibilityHidden(!loading)
        .accessibilityIdentifier("older-messages")
    }
}

extension WireTopicHistory {
    /// Why a chat with nothing more to load lacks messages.
    var lacks: String? {
        switch self {
        case .missing: "History not found"
        case .unconnected: "Not connected to its agent"
        case .failed, .retrying: nil
        }
    }
}

/// A chat with no messages whose history could not be read: says so with
/// Retry, or that it is read again, or why it has none.
struct ChatHistoryUnavailable: View {
    let history: WireTopicHistory
    let retry: () -> Void

    var body: some View {
        switch history {
        case .failed:
            EmptyState(ChatHistoryRow.failed, "Vendetta reads it again on its own.") {
                Button("Retry", action: retry)
                    .buttonStyle(ChatButtonStyle(fills: false))
                    .accessibilityIdentifier("chat-history-retry")
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("chat-history-failed")
        case .retrying:
            ProgressView("Loading history")
                .padding(.top, 40)
                .accessibilityIdentifier("chat-history-retrying")
        case .missing, .unconnected:
            EmptyState(history.lacks ?? "")
                .accessibilityIdentifier("chat-history-lacks")
        }
    }
}

/// Below a chat's messages, while its history is not read: says so
/// with Retry, or that it is read again.
struct ChatHistoryRow: View {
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
                    .buttonStyle(QueueAction(tone: Quiet.ink))
                    .accessibilityIdentifier("chat-history-retry")
            case .retrying:
                ProgressView().controlSize(.small)
                Text("Loading history").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                    .accessibilityIdentifier("chat-history-retrying")
                Spacer(minLength: 0)
            case .missing, .unconnected:
                Text(history.lacks ?? "").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                    .accessibilityIdentifier("chat-history-lacks")
                Spacer(minLength: 0)
            }
        }
        .padding(.horizontal, 4)
        .frame(maxWidth: .infinity, minHeight: 44)
    }
}

/// The jump button, while the reader is away from the newest message: only this view
/// redraws as they scroll to or from it, not the chat.
struct JumpOverlay: View {
    let scroll: ChatScroll
    let unread: Int

    var body: some View {
        if !scroll.nearEnd {
            JumpButton(unread: unread) { scroll.jumpToEnd() }
                .padding(16)
                .transition(.scale.combined(with: .opacity))
        }
    }
}

/// Calls `reached` as the reader scrolls to the chat's top: only this view redraws for it.
struct NearTop: View {
    let scroll: ChatScroll
    let reached: () -> Void

    var body: some View {
        Color.clear
            .onChange(of: scroll.nearTop) { _, near in
                if near { reached() }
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

/// An agent waits on a permission dialog, which only the owner answers.
struct ApprovalBanner: View {
    /// Where the agent runs, as `project · provider`, when known.
    var kicker: [String?] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                StateGlyph(state: .approval, size: 14)
                Text(MetaLine(["Approval"] + kicker).text)
                    .font(Quiet.Fonts.kicker)
                    .foregroundStyle(Quiet.alarmInk)
                    .lineLimit(1)
            }
            Text("Approval required").font(Quiet.Fonts.heading).foregroundStyle(Quiet.ink)
            Text("Answer it in the agent's terminal. Messages you send wait until its call is done.")
                .font(.footnote)
                .foregroundStyle(Quiet.ink2)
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

/// Search within one chat: a field, how many messages match, and stepping
/// between them.
struct FindBar: View {
    @Binding var query: String
    let count: Int
    let index: Int
    var move: (Int) -> Void
    /// Changes as the search is chosen again while open: it is typed in again.
    var asked: Int
    /// It is typed in, or no longer.
    var typing: (Bool) -> Void
    var done: () -> Void
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass").foregroundStyle(Quiet.ink2)
                TextField("Search in chat", text: $query)
                    .focused($focused)
                    .submitLabel(.search)
                    .onSubmit { move(1) }
                    .accessibilityIdentifier("chat-find")
                if query.count >= 2 {
                    Text(count == 0 ? "None" : "\(index + 1) of \(count)")
                        .font(.footnote.monospacedDigit()).foregroundStyle(Quiet.ink2)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            // The room around the text writes too.
            .contentShape(Rectangle())
            .onTapGesture { focused = true }
            .background(Quiet.paper3, in: RoundedRectangle(cornerRadius: ChatButtonStyle.radius, style: .continuous))
            Button { move(-1) } label: { Image(systemName: "chevron.up").frame(minWidth: 32, minHeight: 44).contentShape(Rectangle()) }
                .disabled(count == 0)
                .accessibilityLabel("Earlier match")
            Button { move(1) } label: { Image(systemName: "chevron.down").frame(minWidth: 32, minHeight: 44).contentShape(Rectangle()) }
                .disabled(count == 0)
                .accessibilityLabel("Later match")
            Button("Done", action: done)
        }
        .foregroundStyle(Quiet.ink)
        .padding(.horizontal, Quiet.Metrics.chatEdge)
        .padding(.vertical, 4)
        .background(Quiet.paper)
        .overlay(alignment: .bottom) { Hairline() }
        .onAppear { focused = true }
        .onChange(of: asked) { focused = true }
        .onChange(of: focused) { typing(focused) }
        .onDisappear { typing(false) }
    }
}
