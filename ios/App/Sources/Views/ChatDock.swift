import SwiftUI
import VendettaKit

/// The one card at a chat's foot: what its agent is doing on its top edge, then the message field or
/// why nothing can be sent.
struct MessageBox<Content: View>: View {
    @Environment(\.pickerSpace) private var pickerSpace
    let topic: String?
    @ViewBuilder var content: Content

    static var radius: CGFloat { 22 }
    /// The room over it, which gives way with what stands there.
    static var above: CGFloat { 6 }

    var body: some View {
        VStack(spacing: 0) {
            WorkEdge(topic: topic).modifier(GivesWay(part: .strip, space: pickerSpace))
            content
        }
        .frame(maxWidth: .infinity)
        .modifier(BoxCard())
        .padding(.bottom, pickerSpace?.short == true ? 4 : 8)
    }
}

/// The message box's card: its ground, its edge, and the room beside it.
private struct BoxCard: ViewModifier {
    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: MessageBox<EmptyView>.radius, style: .continuous)
        content
            .background(Quiet.paper2, in: shape)
            .overlay { shape.strokeBorder(Quiet.rule2, lineWidth: 1).allowsHitTesting(false) }
            .padding(.horizontal, 12)
    }
}

/// What a chat's agent is at: its start with what can be done about it, else its strip, over what waits.
struct WorkEdge: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    /// A card of its own, over a call or voice mode, which take the message box's place.
    var alone = false

    var body: some View {
        if let topic, let info = model.feed(topic).topic {
            if let group = model.feed(topic).group {
                GroupStrip(topic: topic, group: group, state: info.state)
            } else if info.starting {
                VStack(spacing: 0) {
                    StartBar(topic: info)
                    if !alone { Hairline() }
                    ChatStrip(topic: topic, under: alone)
                }
                .modifier(Alone(alone: alone))
            } else {
                ChatStrip(topic: topic, alone: alone)
            }
        }
    }
}

private struct Alone: ViewModifier {
    let alone: Bool

    func body(content: Content) -> some View {
        if alone { content.modifier(BoxCard()).padding(.bottom, 8) } else { content }
    }
}

/// The message box's top edge whenever its agent isn't simply ready, or has work waiting: the state's
/// icon, what it does and for how long; at the right its subagents, what is queued and its plan's
/// count. One button, which opens all three in one sheet; where the words name a member of its team, they
/// open that member's chat and what stands at their right the sheet.
struct ChatStrip: View {
    @Environment(AppModel.self) private var model
    let topic: String
    /// A card of its own.
    var alone = false
    /// Under its agent's start in such a card.
    var under = false
    @State private var open = false
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        // The sheet outlives the strip: a job that ends while it is read says so there.
        VStack(spacing: 0) { strip }
            .sheet(isPresented: $open) { WorkSheet(topic: topic) }
    }

    @ViewBuilder private var strip: some View {
        let feed = model.feed(topic)
        if let head = head(feed) {
            let more = feed.plan != nil || feed.queued || feed.cards != nil || !feed.subagents.isEmpty || feed.jobs != nil
            VStack(spacing: 0) {
                if under { Hairline() }
                Group {
                    if let member = head.opens {
                        parts(feed, head, member: member, more: more)
                    } else if more {
                        Button {
                            Haptics.select()
                            open = true
                        } label: {
                            label(feed, head, more: true).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(.isButton)
                        .accessibilityHint(Self.opensWork)
                        .accessibilityIdentifier("chat-strip")
                    } else {
                        label(feed, head, more: false)
                            .accessibilityElement(children: .combine)
                            .accessibilityIdentifier("chat-strip")
                    }
                }
                if !alone, !under { Hairline() }
            }
            .modifier(Alone(alone: alone))
            #if DEBUG
            // `MUX_OPEN_WORK=1` opens the sheet with the chat.
            .onAppear { if ProcessInfo.processInfo.environment["MUX_OPEN_WORK"] != nil { open = true } }
            #endif
        }
    }

    /// What the strip leads with: the kit's words, else what waits in a chat whose agent is ready.
    private func head(_ feed: ChatFeed) -> StripLine? {
        guard let info = feed.topic else { return feed.strip }
        // Its start stands above, and its first message in the chat: only what was queued after it is left to say.
        if info.starting {
            return feed.queued || feed.cards != nil ? feed.queueWords.map { StripLine(state: .starting, text: $0) } : nil
        }
        if let strip = feed.strip { return strip }
        let state = model.shownState(info)
        // A stopped queue waits on the owner: it comes before the plan.
        if feed.queueStopped, let words = feed.queueWords { return StripLine(state: state, text: words) }
        if let plan = feed.plan { return StripLine(state: state, text: plan.says) }
        if let subagents = feed.words.subagents { return StripLine(state: state, text: subagents) }
        if let queue = feed.queueWords { return StripLine(state: state, text: queue) }
        return feed.jobs.map { StripLine(state: state, text: $0) }
    }

    private static let opensWork = "Opens its plan, what is queued, its subagents and background jobs"

    /// What stands beside the words, and whether it takes a line of its own.
    private struct Beside {
        var subagents: String?
        var jobs: Int?
        var queued: String?
        var two = false
    }

    private func beside(_ feed: ChatFeed, _ head: StripLine) -> Beside {
        // Under its start's card only what was queued is said.
        let queued = feed.topic?.starting == true ? nil : feed.queueWords.flatMap { $0 == head.text ? nil : $0 }
        let subagents = feed.words.subagents.flatMap { head.text.hasPrefix($0) ? nil : $0 }
        // Where the words don't tell of them already.
        let jobs = feed.jobs != nil && head.text != feed.jobs && feed.topic?.background == nil ? feed.topic?.runningJobs : nil
        // Its subagents beside a queue or a plan take a line of their own: the words above stay whole.
        // So does anything beside it in large letters.
        let large = typeSize.isAccessibilitySize
        // And both a queue and a plan beside a compaction, whose one word would be cut on a small phone.
        let compacts = feed.topic?.compactingMs != nil && queued != nil && feed.plan != nil
        let two = compacts || subagents != nil && (queued != nil || feed.plan != nil) || jobs != nil && (subagents != nil || queued != nil || feed.plan != nil) || large && (subagents != nil || jobs != nil || queued != nil || feed.plan != nil)
        return Beside(subagents: subagents, jobs: jobs, queued: queued, two: two)
    }

    /// Words that name a member open its chat; the rest, a button of its own, the sheet.
    private func parts(_ feed: ChatFeed, _ head: StripLine, member: String, more: Bool) -> some View {
        let beside = beside(feed, head)
        let layout = beside.two ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 0))
        return layout {
            Button {
                Haptics.select()
                model.push(.topic(member))
            } label: {
                words(feed, head)
                    .padding(.horizontal, 14)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isButton)
            .accessibilityHint("Opens its chat")
            .accessibilityIdentifier("chat-strip-member")
            if more {
                Button {
                    Haptics.select()
                    open = true
                } label: {
                    HStack(spacing: 8) {
                        waiting(feed, beside)
                        if beside.two { Spacer(minLength: 0) }
                        chevron.accessibilityLabel("Details")
                    }
                    .padding(.leading, beside.two ? 36 : 8)
                    .padding(.trailing, 14)
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isButton)
                .accessibilityHint(Self.opensWork)
                .accessibilityIdentifier("chat-strip")
            }
        }
    }

    private func label(_ feed: ChatFeed, _ head: StripLine, more: Bool) -> some View {
        let beside = beside(feed, head)
        return VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 8) {
                words(feed, head)
                Spacer(minLength: 0)
                if !beside.two { waiting(feed, beside) }
                if more { chevron }
            }
            if beside.two { waiting(feed, beside).padding(.leading, 22) }
        }
        .padding(.vertical, beside.two || typeSize.isAccessibilitySize ? 8 : 0)
        .padding(.horizontal, 14)
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
    }

    private var chevron: some View {
        Image(systemName: "chevron.up").symbolSize(11, .semibold).foregroundStyle(Quiet.muted)
    }

    /// Its icon, what it says and for how long.
    private func words(_ feed: ChatFeed, _ head: StripLine) -> some View {
        // A stopped queue waits on the owner, whatever its agent does.
        let stopped = feed.queueStopped && head.text == feed.queueWords
        return HStack(spacing: 8) {
            if stopped {
                Image(systemName: "pause.fill").symbolSize(12).foregroundStyle(Quiet.askInk).symbolFrame(14)
                    .accessibilityHidden(true)
            } else if head.text == feed.jobs {
                // Its agent is ready: these say nothing of its state.
                Image(systemName: "terminal").symbolSize(12).foregroundStyle(Quiet.muted).symbolFrame(14)
                    .accessibilityHidden(true)
            } else if feed.topic?.starting != true {
                // Under its start's card, the card has the icon.
                StateGlyph(state: head.state, team: feed.look.team, size: 14)
            }
            HStack(spacing: 6) {
                Text(head.text).secondFont(.medium).foregroundStyle(stopped ? Quiet.askInk : Quiet.ink).lineLimit(typeSize.isAccessibilitySize ? 2 : 1)
                if let since = head.sinceMs.map({ Date(timeIntervalSince1970: Double($0) / 1000) }) {
                    RunningTime(since: since).accessibilityIdentifier("strip-elapsed")
                }
            }
        }
    }

    private func waiting(_ feed: ChatFeed, _ beside: Beside) -> some View {
        HStack(spacing: 10) {
            if let subagents = beside.subagents { Text(subagents).foregroundStyle(Quiet.ink2) }
            if let jobs = beside.jobs { Text(jobs == 1 ? "1 job" : "\(jobs) jobs").foregroundStyle(Quiet.ink2) }
            if let queued = beside.queued { Text(queued).foregroundStyle(feed.queueStopped ? Quiet.askInk : Quiet.ink2) }
            if let plan = feed.plan {
                if let blocked = feed.progress?.summary.blocked, blocked > 0 {
                    Text("\(blocked) blocked").foregroundStyle(Quiet.alarmInk)
                }
                Text("\(plan.done)/\(plan.total)").foregroundStyle(Quiet.ink2)
                    .accessibilityLabel("Plan \(plan.done) of \(plan.total)")
            }
        }
        .font(Quiet.Fonts.time)
        .monospacedDigit()
        .fixedSize()
    }
}

/// What the strip stands for, whole: the plan, what is queued, the subagents and the background jobs.
struct WorkSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openReference) private var openReference
    @Environment(\.openPluginPage) private var openPluginPage
    @Environment(\.replyToProgressItem) private var reply
    let topic: String
    @State private var editing: QueuedCard?
    @State private var jobs: JobsReader
    @State private var path = NavigationPath()
    @State private var detent = PresentationDetent.medium

    init(topic: String) {
        self.topic = topic
        _jobs = State(initialValue: JobsReader(topic: topic))
    }

    var body: some View {
        let feed = model.feed(topic)
        let running = feed.topic?.runningJobs ?? 0
        NavigationStack(path: $path) {
            List {
                if let progress = feed.progress {
                    Section {
                        ProgressList(progress: progress)
                            // What an item opens is behind the sheet.
                            .environment(\.replyToProgressItem) { item in
                                dismiss()
                                reply?(item)
                            }
                            .environment(\.openReference) { reference, refs in
                                dismiss()
                                openReference?(reference, refs)
                            }
                            .environment(\.openPluginPage) { plugin, page in
                                dismiss()
                                openPluginPage?(plugin, page)
                            }
                            .modifier(WorkRow())
                    } header: {
                        header("Plan", "\(progress.summary.done) of \(progress.summary.total) done")
                    }
                }
                if feed.queued || feed.cards != nil { queue(feed) }
                if !feed.subagents.isEmpty {
                    Section {
                        ForEach(feed.subagents) { subagent in
                            NavigationLink(value: subagent.id) { SubagentRow(subagent: subagent) }
                                .modifier(WorkRow())
                        }
                    } header: {
                        header("Subagents", "\(feed.subagents.count)")
                    }
                }
                if running > 0 {
                    Section {
                        ForEach(jobs.list?.jobs ?? []) { job in
                            if job.opens {
                                NavigationLink(value: job) { JobRow(job: job) }.modifier(WorkRow())
                            } else {
                                JobRow(job: job).modifier(WorkRow())
                            }
                        }
                        JobsNote(list: jobs.list).modifier(WorkRow())
                    } header: {
                        header("Background jobs", "\(running)")
                    }
                }
                if feed.progress == nil, !feed.queued, feed.cards == nil, feed.subagents.isEmpty, running == 0 {
                    Text("Nothing is planned or waiting now.").secondFont().foregroundStyle(Quiet.ink2).modifier(WorkRow())
                }
            }
            .listStyle(.plain)
            .contentMargins(.top, 0, for: .scrollContent)
            .environment(\.defaultMinListHeaderHeight, 0)
            .scrollContentBackground(.hidden)
            .background { Quiet.paper.ignoresSafeArea() }
            .navigationTitle("Current work")
            .navigationBarTitleDisplayMode(.inline)
            .navigationDestination(for: String.self) { SubagentDetail(feed: feed, id: $0) }
            .navigationDestination(for: KitJob.self) { job in
                // At half height its newest output is below the edge.
                JobDetail(topic: topic, job: job).onAppear { detent = .large }
            }
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .modifier(EditsQueued(topic: topic, editing: $editing))
        }
        .modifier(ReadsJobs(reader: jobs, shows: path.isEmpty))
        #if DEBUG
        // `MUX_OPEN_JOB=1` opens its first job.
        .onChange(of: jobs.list) { old, new in
            guard old == nil, ProcessInfo.processInfo.environment["MUX_OPEN_JOB"] != nil else { return }
            if let job = new?.jobs.first { path.append(job) }
        }
        #endif
        .tint(Quiet.ink)
        .presentationDetents([.medium, .large], selection: $detent)
    }

    private func header(_ title: String, _ count: String) -> some View {
        HStack(spacing: 6) {
            Text(title).fontWeight(.semibold)
            Text(count).monospacedDigit()
            Spacer(minLength: 0)
        }
        .font(.caption)
        .foregroundStyle(Quiet.muted)
        .textCase(nil)
    }

    @ViewBuilder private func queue(_ feed: ChatFeed) -> some View {
        let cards = feed.cards?.cards ?? []
        let items = feed.queue?.items ?? []
        // Nothing takes a word on them while it is out of reach.
        let away = model.outOfReach(feed.topic) != nil
        Section {
            if feed.queue?.paused == true {
                VStack(alignment: .leading, spacing: 4) {
                    Text("The queue is paused.").secondFont().foregroundStyle(Quiet.askInk)
                    if !away {
                        Button("Resume queue") { Task { await model.queue("resume", topic: topic) } }
                            .buttonStyle(QueueAction())
                    }
                }
                .modifier(WorkRow())
            }
            if feed.queue?.sending != nil {
                Text("One queued message is with the agent; the next waits for its turn to end.")
                    .secondFont().foregroundStyle(Quiet.ink2).modifier(WorkRow())
            }
            ForEach(cards) { card in
                // One not confirmed stands where it is.
                let place = card.actions.contains(.edit) ? items.firstIndex { $0.id == card.id } : nil
                let moves = Moves(
                    up: place.flatMap { place in away || place == 0 ? nil : { move(card.id, to: place - 1) } },
                    down: place.flatMap { place in away || place + 1 >= items.count ? nil : { move(card.id, to: place + 1) } })
                QueuedCardView(topic: topic, card: card, lines: 4, headed: true, moves: moves) { editing = card }
                    .modifier(WorkRow())
                    .moveDisabled(away || place == nil || items.count < 2)
            }
            .onMove { from, to in
                guard let source = from.first, cards.indices.contains(source) else { return }
                let id = cards[source].id
                // The place among the queue's own items after the moved one is taken out, as the server expects.
                let before = cards[..<to].filter { card in card.id != id && items.contains { $0.id == card.id } }.count
                move(id, to: before)
            }
            if items.count > 1, !away {
                HStack {
                    Text("Hold one and drag it to change the order.").font(.footnote).foregroundStyle(Quiet.muted)
                    Spacer(minLength: 8)
                    Button("Clear queue", role: .destructive) { Task { await model.queue("clear", topic: topic) } }
                        .buttonStyle(QueueAction(tone: Quiet.alarmInk))
                }
                .modifier(WorkRow())
            }
        } header: {
            header("Queued", items.isEmpty && cards.isEmpty ? "" : "sent in order, each after a turn ends")
        }
    }

    private func move(_ id: String, to place: Int) {
        Task { await model.queue("move", topic: topic, id: id, index: place) }
    }
}

/// A row of the work sheet: on the sheet's ground, at the margin its title keeps.
private struct WorkRow: ViewModifier {
    func body(content: Content) -> some View {
        content
            .listRowBackground(Color.clear)
            .listRowInsets(EdgeInsets(top: 8, leading: 16, bottom: 8, trailing: 16))
            .listRowSeparatorTint(Quiet.rule)
    }
}

/// A word that acts, in a list or under a card: no box, a finger's height.
struct QueueAction: ButtonStyle {
    var tone: Color = Quiet.ink

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .secondFont(.medium)
            .foregroundStyle(tone.opacity(configuration.isPressed ? 0.5 : 1))
            .fixedSize()
            .frame(minHeight: 36)
            .contentShape(Rectangle().inset(by: -4))
    }
}

/// A message that waits: its words, then what can be done with it, where the kit says its place allows.
struct QueuedCardView: View {
    @Environment(AppModel.self) private var model
    let topic: String
    let card: QueuedCard
    var lines = 2
    /// Its list stands under its own "Queued".
    var headed = false
    var moves = Moves()
    let edit: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(card.text).secondFont().foregroundStyle(Quiet.ink).lineLimit(lines)
                .frame(maxWidth: .infinity, alignment: .leading)
                .modifier(moves)
            let actions = card.waits == .device || model.outOfReach(model.feed(topic).topic) == nil ? card.actions : []
            HStack(spacing: 20) {
                if card.reason != nil || !headed {
                    Text(card.reason ?? "Queued").font(.footnote).foregroundStyle(Quiet.muted)
                }
                Spacer(minLength: 0)
                ForEach(actions, id: \.self) { action in
                    Button(label(action)) { run(action) }
                        .buttonStyle(QueueAction(tone: action == .remove ? Quiet.ink2 : Quiet.ink))
                        .accessibilityIdentifier("queued-\(action.rawValue)")
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("queued-card")
    }

    private func label(_ action: QueuedCard.Action) -> String {
        switch action {
        case .sendNow: "Send now"
        case .edit: "Edit"
        case .again: "Send again"
        // A prompt its harness holds is cancelled, as its mark in the chat then says.
        case .remove: card.waits == .queue ? "Remove" : "Cancel"
        }
    }

    private func run(_ action: QueuedCard.Action) {
        Haptics.select()
        switch (action, card.waits) {
        case (.edit, _): edit()
        case (.again, _): Task { await model.queue("again", topic: topic, id: card.id) }
        case (.remove, .queue): Task { await model.queue("remove", topic: topic, id: card.id) }
        case (.remove, .device):
            if let message = model.state.find(topic, id: card.id) { model.cancelWaiting(message) }
        case (.remove, .harness): model.pressWaiting(card.id, topic: topic, data: "n:cancel")
        case (.sendNow, _): model.pressWaiting(card.id, topic: topic, data: "n:now")
        }
    }
}

/// What a drag does to a queued message, as actions of its words: one place up or down where there is one.
struct Moves: ViewModifier {
    var up: (() -> Void)?
    var down: (() -> Void)?

    func body(content: Content) -> some View {
        switch (up, down) {
        case (let up?, let down?):
            content.accessibilityAction(named: "Move up", up).accessibilityAction(named: "Move down", down)
        case (let up?, nil): content.accessibilityAction(named: "Move up", up)
        case (nil, let down?): content.accessibilityAction(named: "Move down", down)
        case (nil, nil): content
        }
    }
}

/// The message queued last while this chat is open, above the message box until it goes; those before
/// it are in the strip's sheet.
struct NewlyQueued: View {
    @Environment(AppModel.self) private var model
    let topic: String
    /// What waited when the chat opened: nil until its state has come.
    @State private var known: Set<String>?
    @State private var editing: QueuedCard?

    var body: some View {
        let cards = model.feed(topic).cards?.cards ?? []
        let newest = known.flatMap { known in cards.last { !known.contains($0.id) } }
        Group {
            if let newest {
                QueuedCardView(topic: topic, card: newest) { editing = newest }
                    .padding(.horizontal, 12)
                    .padding(.top, 10)
                    .chatCard(Quiet.owner, edge: Quiet.ownerEdge)
                    .padding(.horizontal, 12)
                    .padding(.top, 6)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            } else {
                Color.clear.frame(height: 0)
            }
        }
        .animation(.quietMotion, value: newest?.id)
        .onChange(of: model.synced, initial: true) { _, synced in
            guard synced, known == nil else { return }
            known = Set(cards.map(\.id))
            #if DEBUG
            // `MUX_NEWLY_QUEUED=1` shows the last one as if queued just now.
            if ProcessInfo.processInfo.environment["MUX_NEWLY_QUEUED"] != nil { known = [] }
            #endif
        }
        .modifier(EditsQueued(topic: topic, editing: $editing))
    }
}

/// Changing a queued message's words.
struct EditsQueued: ViewModifier {
    @Environment(AppModel.self) private var model
    let topic: String
    @Binding var editing: QueuedCard?
    @State private var text = ""
    /// The message asked about: the alert closes before its button acts.
    @State private var card: QueuedCard?

    func body(content: Content) -> some View {
        content.modifier(AsksWords(
            title: "Edit queued message", form: "queued \(editing?.id ?? "")", start: editing?.text ?? "", text: $text,
            isPresented: Binding(get: { editing != nil }, set: { if !$0 { editing = nil } })
        ) {
            TextField("Message", text: $text, axis: .vertical)
            Button("Save") {
                guard let card else { return }
                // The agent still gets the references for the names the edit keeps.
                let item = model.feed(topic).queue?.items.first { $0.id == card.id }
                let edited = item?.edited(text) ?? text
                Task { await model.queue("edit", topic: topic, id: card.id, text: edited) }
            }
            Button("Cancel", role: .cancel) {}
        } message: {})
        .onChange(of: editing?.id, initial: true) { if let editing { card = editing } }
    }
}

extension AppModel {
    /// A button on a message the harness holds while the agent works (`press`).
    func pressWaiting(_ message: String, topic: String, data: String) {
        send(.object([
            "type": "press", "topic": .string(topic), "message": .string(message), "data": .string(data),
            "request": .string(UUID().uuidString),
        ]))
    }
}
