import MuxscopeKit
import SwiftUI

/// The overview: every agent in its lane (what needs the owner, works, waits
/// for a prompt, or ended today), narrowed by project, provider, and search,
/// with what comes up next. Four columns where there is room; swipeable lanes
/// on a phone. Cards answer questions and permission dialogs in place.
struct DashboardScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase
    @State private var width: CGFloat = 0
    @State private var lane: DashboardLane?
    @State private var filtering = false
    @State private var creating = false
    @State private var stopping: Topic?
    @State private var resuming: HistoryEntry?
    /// Read since it opened: rereads wait a moment, so a burst of changes reads once.
    @State private var primed = false

    /// Room for four columns.
    private var wide: Bool { width >= 900 }

    /// Changes whenever an agent appears, leaves, or changes state.
    private var agentStates: String {
        model.listing.topics.sorted { $0.key < $1.key }.map { "\($0.key):\($0.value.state.rawValue)" }.joined(separator: ",")
    }

    /// The model's filter, kept on this device.
    private var filter: Binding<DashboardFilter> {
        Binding(get: { model.dashboardFilter }, set: { model.dashboardFilter = $0 })
    }

    var body: some View {
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Quiet.paper)
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
            .navigationTitle(wide ? "" : "Overview")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if wide, let wire = model.overview?.wire {
                    // The title, verdict, search, and New agent sit in the bar, beside the sidebar's toggle.
                    ToolbarItem(placement: .topBarLeading) { WideTitle(verdict: wire.verdict) }
                    ToolbarItem(placement: .topBarTrailing) { WideActions(filter: filter, create: { creating = true }) }
                }
                if !wide {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button {
                            Haptics.select()
                            filtering = true
                        } label: {
                            let narrowed = !model.dashboardFilter.kept.isEmpty
                            Image(systemName: narrowed ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
                        }
                        .accessibilityLabel("Filter")
                        .accessibilityIdentifier("dashboard-filter")
                    }
                }
            }
            .modifier(PhoneSearch(on: !wide, query: filter.query))
            .sheet(isPresented: $filtering) {
                FilterSheet(filter: filter, dashboard: model.dashboard(DashboardFilter()))
                    .presentationDetents([.medium, .large])
                    .presentationDragIndicator(.visible)
            }
            .fullScreenCover(isPresented: $creating) { NewChatScreen(project: nil).environment(model) }
            .confirmationDialog(
                "\(StopWording(stopping).verb) \(stopping.map { model.listing.displayName($0.id) } ?? "")?",
                isPresented: Binding(get: { stopping != nil }, set: { if !$0 { stopping = nil } }), titleVisibility: .visible
            ) {
                if let topic = stopping {
                    Button(StopWording(topic).button, role: .destructive) { Task { await model.stop(topic: topic.id) } }
                }
            } message: {
                Text(StopWording(stopping).message)
            }
            .confirmationDialog(
                "Resume \(resuming?.title ?? "")?", isPresented: Binding(get: { resuming != nil }, set: { if !$0 { resuming = nil } }),
                titleVisibility: .visible
            ) {
                if let entry = resuming {
                    Button("Resume") {
                        Task {
                            await model.resume(entry)
                            await model.refreshOverview()
                        }
                    }
                }
            } message: {
                Text(model.resumeWording(resuming?.project))
            }
            // Reread when agents change, and every 10 seconds while it shows.
            .task(id: "\(model.link == .online)|\(agentStates)") {
                guard model.link == .online else { return }
                if primed {
                    try? await Task.sleep(nanoseconds: 300_000_000)
                    guard !Task.isCancelled else { return }
                }
                primed = true
                await model.refreshOverview()
            }
            .task(id: scenePhase == .active && model.link == .online) {
                guard scenePhase == .active, model.link == .online else { return }
                while !Task.isCancelled {
                    try? await Task.sleep(nanoseconds: 10_000_000_000)
                    guard !Task.isCancelled else { return }
                    await model.refreshOverview()
                }
            }
            .accessibilityIdentifier("dashboard")
    }

    @ViewBuilder private var content: some View {
        if let overview = model.overview {
            let dashboard = model.dashboard(model.dashboardFilter)
            let actions = CardActions(stop: { stopping = $0 }, resume: { resuming = $0 })
            // Times since each card's change, a minute at a time.
            TimelineView(.periodic(from: .now, by: 60)) { context in
                if wide {
                    WideDashboard(
                        wire: overview.wire, dashboard: dashboard, filter: filter, now: context.date, actions: actions,
                        create: { creating = true })
                } else {
                    PhoneDashboard(
                        wire: overview.wire, dashboard: dashboard, lane: Binding(get: { lane ?? dashboard.opening }, set: { lane = $0 }),
                        now: context.date, actions: actions)
                }
            }
        } else if let error = model.overviewError {
            ContentUnavailableView("Overview Unavailable", systemImage: "square.grid.2x2", description: Text(error))
        } else {
            ProgressView("Reading the overview")
                .accessibilityIdentifier("dashboard-loading")
        }
    }
}

/// The phone's search in its navigation bar; the wide top bar has its own field.
private struct PhoneSearch: ViewModifier {
    var on: Bool
    @Binding var query: String

    func body(content: Content) -> some View {
        if on {
            content.searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Agents")
        } else {
            content
        }
    }
}

/// What a card asks of the screen: to confirm a stop or a resume.
struct CardActions {
    var stop: (Topic) -> Void
    var resume: (HistoryEntry) -> Void
}

// MARK: Wide

/// Four columns under a top bar, the filters, and any notices; what comes up beneath.
struct WideDashboard: View {
    @Environment(AppModel.self) private var model
    var wire: WireOverview
    var dashboard: Dashboard
    @Binding var filter: DashboardFilter
    var now: Date
    var actions: CardActions
    var create: () -> Void
    @Namespace private var cards

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            FilterRow(filter: $filter, dashboard: dashboard, colors: wire.projectColors)
                .padding(.top, 8)
                .padding(.bottom, 10)
            ActiveFilters(filter: filter, colors: wire.projectColors)
                .padding(.horizontal, Quiet.Metrics.gutter)
                .padding(.bottom, 10)
            Notices(wire: wire, inset: Quiet.Metrics.gutter)
                .padding(.bottom, 8)
            Hairline()
            HStack(alignment: .top, spacing: 16) {
                ForEach(DashboardLane.allCases) { lane in
                    LaneColumn(
                        lane: lane, cards: model.shown(lane, in: dashboard), wire: wire, now: now, actions: actions, namespace: cards)
                        .frame(maxWidth: lane == .ended ? 260 : .infinity)
                }
            }
            .padding(.horizontal, Quiet.Metrics.gutter)
            .padding(.top, 12)
            Hairline()
            BottomStrip(wire: wire)
                .padding(.horizontal, Quiet.Metrics.gutter)
        }
    }
}

/// The wide dashboard's title and verdict, in the navigation bar.
struct WideTitle: View {
    var verdict: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text("Overview").font(Quiet.Fonts.heading).foregroundStyle(Quiet.ink)
            Text(verdict.prefix(1).uppercased() + verdict.dropFirst())
                .font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted)
                .contentTransition(.numericText())
                .animation(.dashboardMove, value: verdict)
                .accessibilityIdentifier("dashboard-verdict")
        }
        .fixedSize()
    }
}

/// The wide dashboard's search and New agent, in the navigation bar.
struct WideActions: View {
    @Binding var filter: DashboardFilter
    var create: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass").foregroundStyle(Quiet.muted)
                TextField("Search agents", text: $filter.query)
                    .textFieldStyle(.plain)
                    .autocorrectionDisabled()
                    .textInputAutocapitalization(.never)
                    .accessibilityIdentifier("dashboard-search")
                if !filter.query.isEmpty {
                    Button { filter.query = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(Quiet.faint) }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Clear Search")
                }
            }
            .font(Quiet.Fonts.rowSecondary)
            .padding(.horizontal, 10)
            .frame(width: 240, height: 32)
            .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous).strokeBorder(Quiet.rule2))
            // Drawn here: a bar's own button styles stretch it to the bar's height.
            Button(action: create) {
                Text("New agent")
                    .font(Quiet.Fonts.rowSecondary.weight(.semibold))
                    .foregroundStyle(Quiet.paper)
                    .padding(.horizontal, 12)
                    .frame(height: 32)
                    .background(Quiet.ink, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("dashboard-new")
        }
        .fixedSize()
    }
}

/// One lane as a column: its glyph, name, and count, then its cards, scrolling on its own.
struct LaneColumn: View {
    var lane: DashboardLane
    var cards: [DashboardCard]
    var wire: WireOverview
    var now: Date
    var actions: CardActions
    var namespace: Namespace.ID

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            LaneHeader(lane: lane, count: cards.count)
            ScrollView {
                LazyVStack(spacing: 8) {
                    ForEach(cards) { card in
                        if let agent = wire.agent(card) {
                            DashboardCardView(agent: agent, lane: lane, now: now, actions: actions)
                                .matchedGeometryEffect(id: card.key, in: namespace)
                                .transition(.dashboardCard)
                        }
                    }
                    if cards.isEmpty {
                        Text(lane.empty)
                            .font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.faint)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.vertical, 8)
                    }
                }
                .padding(.bottom, 16)
            }
            .scrollIndicators(.hidden)
        }
        .accessibilityIdentifier("lane-\(lane.rawValue)")
    }
}

struct LaneHeader: View {
    var lane: DashboardLane
    var count: Int

    var body: some View {
        HStack(spacing: 8) {
            StateGlyph(state: lane.state, size: 9)
            Text(lane.title).font(Quiet.Fonts.section).foregroundStyle(Quiet.ink)
            Text("\(count)")
                .font(Quiet.Fonts.count).monospacedDigit().foregroundStyle(Quiet.muted)
                .contentTransition(.numericText())
                .animation(.dashboardMove, value: count)
            Spacer(minLength: 0)
        }
        .accessibilityElement(children: .combine)
    }
}

extension DashboardLane {
    var empty: String {
        switch self {
        case .needs: return "Nothing waiting"
        case .working: return "Nothing working"
        case .ready: return "Nothing ready"
        case .ended: return "Nothing ended today"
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

// MARK: Phone

/// Lanes as pages a swipe apart under a strip of their names and counts.
struct PhoneDashboard: View {
    @Environment(AppModel.self) private var model
    var wire: WireOverview
    var dashboard: Dashboard
    @Binding var lane: DashboardLane
    var now: Date
    var actions: CardActions

    var body: some View {
        VStack(spacing: 0) {
            ActiveFilters(filter: model.dashboardFilter, colors: wire.projectColors)
                .padding(.horizontal, 16)
                .padding(.vertical, model.dashboardFilter.isEmpty ? 0 : 8)
            LaneTabs(lane: $lane, counts: Dictionary(uniqueKeysWithValues: DashboardLane.allCases.map { ($0, model.shown($0, in: dashboard).count) }))
            Hairline()
            TabView(selection: $lane) {
                ForEach(DashboardLane.allCases) { page in
                    LanePage(lane: page, cards: model.shown(page, in: dashboard), wire: wire, now: now, actions: actions)
                        .tag(page)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))
            .animation(.dashboardMove, value: lane)
        }
    }
}

/// The lanes' names and counts; the underline follows the page.
struct LaneTabs: View {
    @Binding var lane: DashboardLane
    var counts: [DashboardLane: Int]
    @Namespace private var underline

    var body: some View {
        HStack(spacing: 0) {
            ForEach(DashboardLane.allCases) { tab in
                Button {
                    Haptics.select()
                    withAnimation(.dashboardMove) { lane = tab }
                } label: {
                    VStack(spacing: 6) {
                        HStack(spacing: 4) {
                            Text(tab.shortTitle).font(Quiet.Fonts.label.weight(tab == lane ? .semibold : .regular))
                                .lineLimit(1).fixedSize()
                            if tab != .ended || (counts[tab] ?? 0) > 0 {
                                Text("\(counts[tab] ?? 0)")
                                    .font(Quiet.Fonts.count).monospacedDigit()
                                    .foregroundStyle(tab == .needs && (counts[tab] ?? 0) > 0 ? Quiet.ask : Quiet.muted)
                                    .contentTransition(.numericText())
                                    .animation(.dashboardMove, value: counts[tab])
                            }
                        }
                        .foregroundStyle(tab == lane ? Quiet.ink : Quiet.muted)
                        ZStack {
                            Rectangle().fill(Color.clear).frame(height: 2)
                            if tab == lane {
                                Rectangle().fill(Quiet.ink).frame(height: 2)
                                    .matchedGeometryEffect(id: "underline", in: underline)
                            }
                        }
                    }
                    .padding(.top, 8)
                    .frame(maxWidth: .infinity)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(tab == lane ? .isSelected : [])
                .accessibilityIdentifier("lane-tab-\(tab.rawValue)")
            }
        }
        .padding(.horizontal, 8)
    }
}

/// One lane's page: its cards full width; Needs you also has its notices and what comes up.
struct LanePage: View {
    @Environment(AppModel.self) private var model
    var lane: DashboardLane
    var cards: [DashboardCard]
    var wire: WireOverview
    var now: Date
    var actions: CardActions

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 8) {
                if lane == .needs { Notices(wire: wire, inset: 16).padding(.horizontal, -16) }
                ForEach(cards) { card in
                    if let agent = wire.agent(card) {
                        DashboardCardView(agent: agent, lane: lane, now: now, actions: actions)
                            .transition(.dashboardCard)
                    }
                }
                if cards.isEmpty {
                    Text(lane.empty)
                        .font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.faint)
                        .frame(maxWidth: .infinity, alignment: .center)
                        .padding(.vertical, 24)
                }
                if lane == .needs { ComingUp(wire: wire) }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .animation(.dashboardMove, value: cards)
        }
        .refreshable { await model.refreshOverview() }
        .accessibilityIdentifier("lane-\(lane.rawValue)")
    }
}

// MARK: The card

/// One agent: its state, title, and time since it changed; what it asks,
/// does, or last said; its project, provider, todo progress, team, and the
/// schedule that started it. Needs-you cards answer in place.
struct DashboardCardView: View {
    @Environment(AppModel.self) private var model
    var agent: WireOverviewAgent
    var lane: DashboardLane
    var now: Date
    var actions: CardActions

    var body: some View {
        let chat = agent.topic.flatMap { model.listing.topics[$0] }
        let answer = lane == .needs ? model.cardAnswer(agent) : nil
        CardBody(
            agent: agent, ended: lane == .ended, now: now,
            color: model.projectColor(agent.project),
            badge: TeamBadge.of(agent.topic, in: model.listing.topics),
            answer: lane == .needs ? AnswerShown(answer) : nil,
            error: model.answerErrors[agent.cardKey],
            restarting: lane == .ended && model.resumingConversations.contains(agent.conversation_key),
            answerWith: { button, message in Task { await model.answer(agent.cardKey, button, on: message) } },
            showTeam: { if let chat { model.showTeam(chat.id) } }
        )
        .equatable()
        .contentShape(Rectangle())
        .onTapGesture { open(chat: chat) }
        .contextMenu { menu(chat: chat) }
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
        if let chat, chat.manager {
            Button { model.showTeam(chat.id) } label: { Label("Show Team", systemImage: "person.3") }
        }
        if lane == .ended, let entry = model.endedEntry(agent) {
            Button { actions.resume(entry) } label: { Label("Resume", systemImage: "arrow.clockwise") }
        } else if let chat, chat.state != .exited {
            Button(role: .destructive) { actions.stop(chat) } label: { Label(StopWording(chat).verb, systemImage: "stop.circle") }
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
    /// Narrows the dashboard to this manager's team.
    var showTeam: () -> Void = {}

    static func == (a: CardBody, b: CardBody) -> Bool {
        a.agent == b.agent && a.ended == b.ended && a.ago == b.ago && a.color == b.color && a.badge == b.badge
            && a.answer == b.answer && a.error == b.error && a.restarting == b.restarting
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

    private func kicked(_ kicker: String, tone: Color, mono: Bool) -> some View {
        (Text(kicker + "  ").font(Quiet.Fonts.kicker).foregroundStyle(tone)
            + Text(agent.detail).font(mono ? Quiet.Fonts.time : Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.ink2))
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
                if case .manages = badge {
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
                    .accessibilityLabel("\(badge.text). Show Team")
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

// MARK: Filters

/// Project chips (several at once; All projects clears them) and the provider menu.
struct FilterRow: View {
    @Binding var filter: DashboardFilter
    var dashboard: Dashboard
    var colors: [String: UInt32]

    var body: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 6) {
                FilterChip(label: "All projects", color: nil, on: filter.projects.isEmpty) {
                    withAnimation(.dashboardMove) { filter.projects = [] }
                }
                ForEach(dashboard.projects, id: \.self) { project in
                    FilterChip(label: project, color: colors[project], on: filter.projects.contains(project), square: true) {
                        withAnimation(.dashboardMove) {
                            if let index = filter.projects.firstIndex(of: project) {
                                filter.projects.remove(at: index)
                            } else {
                                filter.projects.append(project)
                            }
                        }
                    }
                }
                Rectangle().fill(Quiet.rule2).frame(width: 1, height: 18).padding(.horizontal, 4)
                ProviderMenu(filter: $filter, providers: dashboard.providers)
                TeamMenu(filter: $filter, managers: dashboard.managers)
            }
            .padding(.horizontal, Quiet.Metrics.gutter)
        }
        .scrollIndicators(.hidden)
        // As tall as its chips, not as the room it is offered.
        .fixedSize(horizontal: false, vertical: true)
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

struct ProviderMenu: View {
    @Binding var filter: DashboardFilter
    var providers: [String]

    var body: some View {
        Menu {
            Button {
                withAnimation(.dashboardMove) { filter.providers = [] }
            } label: {
                if filter.providers.isEmpty { Label("Any provider", systemImage: "checkmark") } else { Text("Any provider") }
            }
            ForEach(providers, id: \.self) { provider in
                Button {
                    withAnimation(.dashboardMove) { filter.providers = [provider] }
                } label: {
                    if filter.providers == [provider] {
                        Label(ProviderIcon.name(provider), systemImage: "checkmark")
                    } else {
                        Text(ProviderIcon.name(provider))
                    }
                }
            }
        } label: {
            HStack(spacing: 4) {
                if let only = filter.providers.first { ProviderIcon(provider: only) }
                Text(filter.providers.first.map(ProviderIcon.name) ?? "Any provider")
                Image(systemName: "chevron.down").imageScale(.small)
            }
            .font(Quiet.Fonts.chip)
            .foregroundStyle(filter.providers.isEmpty ? Quiet.ink2 : Quiet.ink)
            .padding(.horizontal, 9)
            .frame(minHeight: 28)
        }
        .accessibilityIdentifier("filter-provider")
    }
}

/// The team menu: a manager with its whole team, several at once.
struct TeamMenu: View {
    @Environment(AppModel.self) private var model
    @Binding var filter: DashboardFilter
    var managers: [String]

    var body: some View {
        Menu {
            Button {
                withAnimation(.dashboardMove) { filter.managers = [] }
            } label: {
                if filter.managers.isEmpty { Label("Any team", systemImage: "checkmark") } else { Text("Any team") }
            }
            ForEach(managers, id: \.self) { manager in
                Button {
                    withAnimation(.dashboardMove) { filter = filter.toggling(team: manager) }
                } label: {
                    if filter.managers.contains(manager) {
                        Label(model.teamName(manager), systemImage: "checkmark")
                    } else {
                        Text(model.teamName(manager))
                    }
                }
            }
        } label: {
            HStack(spacing: 4) {
                Text(filter.managers.count == 1 ? model.teamName(filter.managers[0])
                    : filter.managers.isEmpty ? "Any team" : "\(filter.managers.count) teams")
                Image(systemName: "chevron.down").imageScale(.small)
            }
            .font(Quiet.Fonts.chip)
            .foregroundStyle(filter.managers.isEmpty ? Quiet.ink2 : Quiet.ink)
            .padding(.horizontal, 9)
            .frame(minHeight: 28)
        }
        .disabled(managers.isEmpty && filter.managers.isEmpty)
        .accessibilityIdentifier("filter-team")
    }
}

/// Every active part of the filter as a chip that removes it, and Clear.
struct ActiveFilters: View {
    @Environment(AppModel.self) private var model
    var filter: DashboardFilter
    var colors: [String: UInt32]

    var body: some View {
        let chips = filter.chips
        if !chips.isEmpty {
            FlowLayout(spacing: 6) {
                ForEach(chips) { chip in
                    Button { model.removeFilter(chip) } label: {
                        HStack(spacing: 5) {
                            label(chip)
                            Image(systemName: "xmark").imageScale(.small).foregroundStyle(Quiet.muted)
                        }
                        .font(Quiet.Fonts.chip)
                        .foregroundStyle(Quiet.ink)
                        .padding(.horizontal, 9)
                        .frame(minHeight: 26)
                        .background(Quiet.paper3, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Remove \(text(chip))")
                    .accessibilityIdentifier("chip-\(chip.id)")
                }
                Button("Clear") { model.clearFilters() }
                    .font(Quiet.Fonts.chip)
                    .foregroundStyle(Quiet.ink2)
                    .frame(minHeight: 26)
                    .accessibilityIdentifier("filters-clear")
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .transition(.opacity)
        }
    }

    private func text(_ chip: DashboardFilter.Chip) -> String {
        switch chip {
        case .project(let name): return name
        case .provider(let name): return ProviderIcon.name(name)
        case .team(let manager): return "Team: \(model.teamName(manager))"
        case .search(let query): return "\u{201C}\(query)\u{201D}"
        }
    }

    @ViewBuilder private func label(_ chip: DashboardFilter.Chip) -> some View {
        switch chip {
        case .project(let name):
            RoundedRectangle(cornerRadius: 2, style: .continuous)
                .fill(colors[name].map(Quiet.project) ?? Quiet.rule2)
                .frame(width: 8, height: 8)
            Text(name).lineLimit(1)
        case .provider(let name):
            ProviderIcon(provider: name)
            Text(ProviderIcon.name(name)).lineLimit(1)
        case .team, .search:
            Text(text(chip)).lineLimit(1)
        }
    }
}

/// The phone's filters: project chips, teams, and the provider.
struct FilterSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Binding var filter: DashboardFilter
    var dashboard: Dashboard

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Text("Projects").font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                    FlowLayout(spacing: 6) {
                        FilterChip(label: "All projects", color: nil, on: filter.projects.isEmpty) { filter.projects = [] }
                        ForEach(dashboard.projects, id: \.self) { project in
                            FilterChip(label: project, color: model.projectColors[project], on: filter.projects.contains(project), square: true) {
                                if let index = filter.projects.firstIndex(of: project) {
                                    filter.projects.remove(at: index)
                                } else {
                                    filter.projects.append(project)
                                }
                            }
                        }
                    }
                    if !dashboard.managers.isEmpty || !filter.managers.isEmpty {
                        Text("Team").font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                        FlowLayout(spacing: 6) {
                            FilterChip(label: "Any team", color: nil, on: filter.managers.isEmpty) { filter.managers = [] }
                            ForEach(Array(Set(dashboard.managers + filter.managers)).sorted { model.teamName($0) < model.teamName($1) }, id: \.self) { manager in
                                FilterChip(label: model.teamName(manager), color: nil, on: filter.managers.contains(manager)) {
                                    filter = filter.toggling(team: manager)
                                }
                            }
                        }
                    }
                    Text("Provider").font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                    FlowLayout(spacing: 6) {
                        FilterChip(label: "Any provider", color: nil, on: filter.providers.isEmpty) { filter.providers = [] }
                        ForEach(dashboard.providers, id: \.self) { provider in
                            FilterChip(label: ProviderIcon.name(provider), color: nil, on: filter.providers == [provider]) {
                                filter.providers = filter.providers == [provider] ? [] : [provider]
                            }
                        }
                    }
                }
                .padding(Quiet.Metrics.gutter)
            }
            .navigationTitle("Filter")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Clear") { filter = DashboardFilter(query: filter.query) }.disabled(filter.kept.isEmpty)
                }
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
    }
}

// MARK: Notices and what comes up

/// Schedule problems and project files waiting, only when there are any.
struct Notices: View {
    @Environment(AppModel.self) private var model
    var wire: WireOverview
    /// Room before the first item and after the last, where the row meets the screen's edge.
    var inset: CGFloat = 0

    var body: some View {
        let files = wire.project_files ?? []
        let problems = wire.schedules.problems
        let stopped = wire.schedules.available && !wire.schedules.worker_running
        if !files.isEmpty || !problems.isEmpty || stopped {
            ScrollView(.horizontal) {
                HStack(spacing: 8) {
                    if stopped {
                        notice(label: "Stopped", text: "Schedule worker", tone: Quiet.ask) { model.push(.schedules) }
                    }
                    ForEach(Array(problems.enumerated()), id: \.offset) { _, schedule in
                        notice(label: schedule.problem.map(Overview.label) ?? "", text: ScheduleName.short(schedule.id), tone: Quiet.alarm) {
                            model.push(.schedule(schedule.id))
                        }
                    }
                    ForEach(files, id: \.folder) { file in
                        notice(label: Self.fileState(file), text: file.project, tone: file.state == .invalid ? Quiet.alarm : Quiet.ask) {
                            model.push(.project(file.project))
                        }
                    }
                }
                .padding(.horizontal, inset)
            }
            .scrollIndicators(.hidden)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityIdentifier("dashboard-notices")
        }
    }

    /// One small item: what is wrong in its tone, then what it is about.
    private func notice(label: String, text: String, tone: Color, open: @escaping () -> Void) -> some View {
        let shape = RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
        return Button(action: open) {
            HStack(spacing: 5) {
                Text(label).font(Quiet.Fonts.meta.weight(.semibold)).foregroundStyle(tone)
                Text(text).font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2)
            }
            .lineLimit(1)
            .padding(.horizontal, 9)
            .frame(minHeight: 26)
            .overlay(shape.strokeBorder(Quiet.rule2, lineWidth: 1))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .fixedSize()
    }

    /// A project file's state in the overview: what it waits for.
    static func fileState(_ file: WireProjectFile) -> String {
        let pending = file.pending?.count ?? 0
        switch file.state {
        case .untrusted: return "Not trusted"
        case .invalid: return "Invalid"
        case .missing: return "Missing"
        case .trusted: return pending == 1 ? "1 to approve" : "\(pending) to approve"
        }
    }
}

/// One line beneath the columns: the next scheduled runs and today's tasks.
struct BottomStrip: View {
    @Environment(AppModel.self) private var model
    var wire: WireOverview

    var body: some View {
        HStack(spacing: 20) {
            Button { model.push(.schedules) } label: {
                HStack(spacing: 12) {
                    Text("Next").font(Quiet.Fonts.meta.weight(.semibold)).foregroundStyle(Quiet.muted)
                    if wire.schedules.next.isEmpty {
                        Text(wire.schedules.available ? "Nothing scheduled" : "Schedules unavailable").foregroundStyle(Quiet.faint)
                    }
                    ForEach(Array(wire.schedules.next.prefix(3).enumerated()), id: \.offset) { _, schedule in
                        HStack(spacing: 5) {
                            if let next = schedule.next_ms {
                                Text(ComingUp.time(next, zone: wire)).font(Quiet.Fonts.time).foregroundStyle(Quiet.ink2)
                            }
                            Text(ScheduleName.short(schedule.id) + (schedule.project.isEmpty ? "" : " · \(schedule.project)"))
                                .foregroundStyle(Quiet.ink2).lineLimit(1)
                        }
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("strip-schedules")
            Rectangle().fill(Quiet.rule2).frame(width: 1, height: 14)
            Button { model.push(.tasks) } label: {
                HStack(spacing: 8) {
                    Text("Today").font(Quiet.Fonts.meta.weight(.semibold)).foregroundStyle(Quiet.muted)
                    if !wire.tasks.available {
                        Text("Tasks off").foregroundStyle(Quiet.faint)
                    } else if wire.tasks.items.isEmpty {
                        Text("Nothing due").foregroundStyle(Quiet.faint)
                    } else {
                        Text("\(wire.tasks.items.count)").font(Quiet.Fonts.time).foregroundStyle(Quiet.ink2)
                        let overdue = wire.tasks.items.filter(\.overdue)
                        ForEach(overdue.prefix(2), id: \.id) { task in
                            Text(task.title).foregroundStyle(Quiet.alarm).lineLimit(1)
                        }
                        ForEach(wire.tasks.items.filter { !$0.overdue }.prefix(max(0, 2 - overdue.count)), id: \.id) { task in
                            Text(task.title).foregroundStyle(Quiet.ink2).lineLimit(1)
                        }
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("strip-tasks")
            Spacer(minLength: 0)
        }
        .font(Quiet.Fonts.meta)
        .frame(height: 40)
    }
}

/// A schedule's id as a strip names it: a project file's own id without its prefix.
enum ScheduleName {
    static func short(_ id: String) -> String {
        // `file-<hash>-<id>` names a schedule a project file declares.
        let parts = id.split(separator: "-", maxSplits: 2).map(String.init)
        if parts.count == 3, parts[0] == "file", parts[1].count >= 8, parts[1].allSatisfy(\.isHexDigit) { return parts[2] }
        return id
    }
}

/// The phone's Coming up, beneath Needs you: the next runs and today's tasks.
struct ComingUp: View {
    @Environment(AppModel.self) private var model
    var wire: WireOverview

    static func time(_ ms: Int64, zone wire: WireOverview) -> String {
        let format = DateFormatter()
        format.locale = Locale(identifier: "en_GB")
        format.dateFormat = "HH:mm"
        return format.string(from: Date(timeIntervalSince1970: TimeInterval(ms) / 1000))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Coming up").font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                .padding(.top, 20).padding(.bottom, 6)
            Hairline()
            if wire.schedules.next.isEmpty && wire.tasks.items.isEmpty {
                Text("Nothing scheduled or due today").font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.faint)
                    .padding(.vertical, 10)
            }
            ForEach(Array(wire.schedules.next.enumerated()), id: \.offset) { _, schedule in
                row(
                    time: schedule.next_ms.map { Overview.when($0) } ?? "", title: schedule.prompt.isEmpty ? schedule.id : schedule.prompt,
                    detail: ScheduleName.short(schedule.id) + (schedule.project.isEmpty ? "" : " · \(schedule.project)"), alarm: false
                ) { model.push(.schedule(schedule.id)) }
            }
            ForEach(wire.tasks.items, id: \.id) { task in
                row(
                    time: Overview.due(task, zone: Overview(wire: wire).zone), title: task.title, detail: task.project ?? "Today",
                    alarm: task.overdue
                ) { model.push(.task(task.id)) }
            }
        }
        .accessibilityIdentifier("coming-up")
    }

    private func row(time: String, title: String, detail: String, alarm: Bool, open: @escaping () -> Void) -> some View {
        Button(action: open) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline) {
                    Text(title).font(Quiet.Fonts.rowSecondary.weight(.medium)).foregroundStyle(Quiet.ink).lineLimit(1)
                    Spacer(minLength: 8)
                    Text(time).font(Quiet.Fonts.time).foregroundStyle(alarm ? Quiet.alarm : Quiet.muted).lineLimit(1)
                }
                Text(detail).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).lineLimit(1)
            }
            .padding(.vertical, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
