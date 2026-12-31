import SwiftUI
import VendettaKit

/// A group chat's own parts: who wrote a message, how it stands with each agent it asks, what the group is at, and the
/// sheet that shows and changes who is in it. What each says and offers is the kit's (`GroupView`).

/// Who wrote a message, over the first of a run of theirs; it opens their own chat.
struct WriterLine: View {
    @Environment(AppModel.self) private var model
    var writer: Writer

    var body: some View {
        if let topic = writer.topic, model.feed(topic).topic != nil {
            Button {
                Haptics.select()
                model.push(.topic(topic))
            } label: {
                named(model.feed(topic).topic?.picture).tapArea(above: 8, below: 6, sides: 4)
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens its own chat")
            .accessibilityIdentifier("writer-\(topic)")
        } else {
            named(nil)
        }
    }

    private func named(_ picture: ChatPicture?) -> some View {
        HStack(spacing: 5) {
            if let picture { TitlePicture(picture: picture, size: 16) }
            Text(writer.name).secondFont(.semibold).foregroundStyle(Quiet.ink2).lineLimit(1)
        }
    }
}

/// An ask's line as the chat's list draws it, with what of its card its height goes by.
struct AskLook: Hashable {
    /// What of a member's own chat its card shows.
    struct Card: Hashable {
        var request: String?
        var text: String?
    }

    var line: VendettaKit.AskLine
    var card: Card?

    @MainActor init(_ line: VendettaKit.AskLine, _ own: ChatFeed?) {
        self.line = line
        card = own.map { Card(request: $0.asking, text: $0.asksText) }
    }

    /// Its entry among the chat's.
    var item: ChatItem {
        ChatItem(
            id: "~ask \(line.row) \(line.member)", revision: UInt64(bitPattern: Int64(hashValue)), look: .ask(self),
            asks: card?.request != nil)
    }
}

/// Under a message, how it stands with one agent it asks that has not answered, and what can be done about it.
struct AskRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dynamicTypeSize) private var typeSize
    var topic: String
    var ask: VendettaKit.AskLine
    @State private var busy = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            let layout = typeSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 14))
            layout {
                Text(ask.words).secondLine()
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityIdentifier("ask-words-\(ask.row)-\(ask.member)")
                if ask.title != nil || ask.cancels {
                    HStack(spacing: 14) {
                        if let title = ask.title {
                            Button(title) { act(.askAgain(ask)) }
                                .buttonStyle(QueueAction())
                                .accessibilityLabel("\(title): \(ask.name)")
                                .accessibilityIdentifier("ask-again-\(ask.row)-\(ask.member)")
                        }
                        if ask.cancels {
                            Button("Cancel") { act(.cancel(ask)) }
                                .buttonStyle(QueueAction(tone: Quiet.muted))
                                .accessibilityLabel("Cancel: \(ask.name)")
                                .accessibilityIdentifier("ask-cancel-\(ask.row)-\(ask.member)")
                        }
                    }
                    .disabled(busy)
                    .opacity(busy ? 0.5 : 1)
                }
            }
            if let card = ask.card { MemberAskCard(topic: card, name: ask.name) }
        }
        .padding(.leading, 10)
        .overlay(alignment: .leading) { RoundedRectangle(cornerRadius: 1).fill(Quiet.rule2).frame(width: 2) }
        .padding(.top, 6)
    }

    private func act(_ change: AppModel.GroupChange) {
        busy = true
        Task {
            await model.changeGroup(topic, change)
            busy = false
        }
    }
}

/// What one agent asks the owner in its own chat, answered here as on its card in Home; what can't be is answered there.
struct MemberAskCard: View {
    @Environment(AppModel.self) private var model
    var topic: String
    var name: String
    @State private var fold = AskFold()
    /// The request answered here, until it closes or takes too long.
    @State private var answered: String?

    private var key: String { "group \(topic)" }

    var body: some View {
        let feed = model.feed(topic)
        let state = feed.look.state
        let answer = feed.topic.map { _ in AnswerShown(model.cardAnswer(feed)) } ?? .open
        VStack(alignment: .leading, spacing: 7) {
            HStack(alignment: .top, spacing: 8) {
                StateGlyph(state: state, size: Quiet.Metrics.icon)
                AskText(text: feed.cardWords.ask ?? state.label, request: feed.asking, fold: $fold, opensBelow: answer.asksApproval)
            }
            AnswerGuard(request: answer.asked(fold)) {
                CardAnswers(answer: answer, key: key, fold: $fold) { button, message in press(button, message) }
            }
            .disabled(answered != nil && answered == feed.asking)
            .opacity(answered != nil && answered == feed.asking ? 0.5 : 1)
            if let error = model.answerErrors[key] {
                Text(error).font(Quiet.Fonts.meta).foregroundStyle(Quiet.alarmInk)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .chatCard(Quiet.paper, edge: Quiet.rule2)
        .contentShape(Rectangle())
        .onTapGesture {
            Haptics.select()
            model.push(.topic(topic))
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(name)
        .accessibilityIdentifier("ask-card-\(topic)")
        .onChange(of: feed.asking) { model.answerErrors[key] = nil }
    }

    private func press(_ button: Choice, _ message: Message) {
        answered = message.id
        Task {
            guard await model.answer(asked: key, button, on: message) else { return answered = nil }
            try? await Task.sleep(for: .seconds(AppModel.answerPatience))
            guard answered == message.id else { return }
            answered = nil
            if model.feed(topic).asking == message.id { model.answerErrors[key] = AppModel.notAnswered }
        }
    }
}

/// What the group is at, on the message box; it opens the group's agents.
struct GroupStrip: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    let topic: String
    let group: GroupView
    let state: AgentState
    @State private var open = false

    var body: some View {
        // The sheet outlives the strip.
        VStack(spacing: 0) {
            if let says = group.says {
                Button {
                    Haptics.select()
                    open = true
                } label: {
                    HStack(spacing: 8) {
                        if state == .idle {
                            Image(systemName: "clock").symbolSize(12).foregroundStyle(Quiet.muted).symbolFrame(14).accessibilityHidden(true)
                        } else {
                            StateGlyph(state: state, size: 14)
                        }
                        // Two lines: after a long name comes what it waits for.
                        Text(says).secondFont(.medium).foregroundStyle(Quiet.ink).lineLimit(typeSize.isAccessibilitySize ? 3 : 2)
                            .multilineTextAlignment(.leading)
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.up").symbolSize(11, .semibold).foregroundStyle(Quiet.muted)
                    }
                    .padding(.vertical, 8)
                    .padding(.horizontal, 14)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isButton)
                .accessibilityHint("Opens its agents")
                .accessibilityIdentifier("group-strip")
                Hairline()
            }
        }
        .sheet(isPresented: $open) { GroupSheet(topic: topic) }
    }
}

/// What a group's owner should know before the message goes: that it waits here, or that nobody will answer.
struct GroupNote: View {
    var note: String?
    var asksNobody: Bool

    var body: some View {
        let says = [note, asksNobody ? GroupWords.kit.asksNobody : nil].compactMap { $0 }
        if !says.isEmpty {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: note == nil ? "info.circle" : "clock").accessibilityHidden(true)
                Text(says.joined(separator: " ")).fixedSize(horizontal: false, vertical: true)
            }
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.muted)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 14)
            .padding(.top, 10)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("group-note")
        }
    }
}

/// What a chat's Details opens: an agent's info, or who is in a group.
struct ChatInfoSheet: View {
    @Environment(AppModel.self) private var model
    let topic: String
    var page = AgentInfoPage.agent

    var body: some View {
        if model.feed(topic).group != nil { GroupSheet(topic: topic) } else { AgentInfoSheet(topic: topic, page: page) }
    }
}

/// Who is in the group: what each is at, Stop for one or all, and adding, naming and taking out.
struct GroupSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var typeSize
    /// As `StateGlyph` grows.
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1
    let topic: String
    @State private var adding = false
    @State private var stopping: Set<UInt32> = []
    @State private var renaming: MemberRow?
    @State private var name = ""
    @State private var removing: MemberRow?

    var body: some View {
        let group = model.feed(topic).group ?? GroupView(members: [], asks: [], says: nil, stops: false, note: nil, closed: true, full: nil)
        let works = group.note == nil
        NavigationStack {
            List {
                if let note = group.note { lead(note) }
                if group.members.isEmpty {
                    lead("No agent is in this group.")
                } else {
                    Section { ForEach(group.members, id: \.no) { row($0, works: works) } }.quietFormRows()
                }
                if works, let full = group.full { lead("\(full).") }
            }
            .contentMargins(.top, 8, for: .scrollContent)
            .quietForm()
            .navigationTitle(GroupWords.kit.agents)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .navigationDestination(isPresented: $adding) { AddAgent(topic: topic) }
            .safeAreaInset(edge: .bottom, spacing: 0) { if works { foot(group) } }
        }
        #if DEBUG
        // `MUX_ADD_AGENT=1`: the sheet opens at the agents to add.
        .onAppear { if ProcessInfo.processInfo.environment["MUX_ADD_AGENT"] != nil { adding = true } }
        #endif
        .presentationDetents(typeSize.isAccessibilitySize ? [.large] : [.medium, .large])
        .modifier(AsksWords(
            title: "Rename \(renaming?.name ?? "")", form: "rename \(topic) \(renaming?.no ?? 0)", start: renaming?.name ?? "", text: $name,
            isPresented: Binding { renaming != nil } set: { if !$0 { renaming = nil } }
        ) {
            TextField("Name", text: $name).accessibilityIdentifier("group-member-name")
            if let member = renaming {
                Button("Save") {
                    let typed = name.trimmingCharacters(in: .whitespacesAndNewlines)
                    Task { await model.changeGroup(topic, .rename(member.no, typed)) }
                }
                .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Only this group calls it so.")
        })
        .confirmationDialog(
            "Remove \(removing?.name ?? "")?", isPresented: Binding { removing != nil } set: { if !$0 { removing = nil } },
            titleVisibility: .visible
        ) {
            if let member = removing {
                Button("Remove", role: .destructive) { Task { await model.changeGroup(topic, .remove(member.no)) } }
            }
        } message: {
            Text("What it wrote stays here, and it keeps its own chat.")
        }
    }

    private func lead(_ text: String) -> some View {
        Text(text).secondLine().fixedSize(horizontal: false, vertical: true)
            .listRowBackground(Color.clear).listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top: 4, leading: 4, bottom: 4, trailing: 4))
    }

    private func row(_ member: MemberRow, works: Bool) -> some View {
        let own = member.topic.flatMap { model.feed($0).topic }
        let title = own.map { model.listing.displayName($0.id) }
        // What it is at for the group, else which chat goes by another name here.
        let says: String? = !member.words.isEmpty ? member.words : own == nil ? "Its chat is gone" : title == member.name ? nil : title
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 10))
        return layout {
            Button {
                guard let own else { return }
                Haptics.select()
                dismiss()
                model.push(.topic(own.id))
            } label: {
                HStack(alignment: .top, spacing: Quiet.Metrics.iconGap) {
                    StateGlyph(state: own.map { model.headState($0) } ?? .unknown, size: Quiet.Metrics.icon).padding(.top, 2)
                    VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                        HStack(spacing: 6) {
                            if let picture = own?.picture { TitlePicture(picture: picture, size: 20) }
                            Text(member.name).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(typeSize.isAccessibilitySize ? 4 : 2)
                        }
                        if let says { Text(says).secondLine().lineLimit(2) }
                    }
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(own == nil)
            .accessibilityElement(children: .combine)
            .accessibilityHint(own == nil ? "" : "Opens its own chat")
            .accessibilityIdentifier("group-member-\(member.no)")
            if works {
                HStack(spacing: 10) {
                    if member.stops {
                        Button("Stop") { stop(member) }
                            .buttonStyle(QueueAction())
                            .disabled(stopping.contains(member.no))
                            .opacity(stopping.contains(member.no) ? 0.5 : 1)
                            .accessibilityLabel("Stop \(member.name)")
                            .accessibilityIdentifier("group-stop-\(member.no)")
                    }
                    Menu {
                        Button { renaming = member } label: { Label("Rename…", systemImage: "pencil") }
                        Button(role: .destructive) { removing = member } label: {
                            Label("Remove from group", systemImage: "person.badge.minus")
                        }
                    } label: {
                        Image(systemName: "ellipsis").symbolSize(15, .semibold).foregroundStyle(Quiet.ink2)
                            .frame(minWidth: 36, minHeight: 44, alignment: typeSize.isAccessibilitySize ? .leading : .center).contentShape(Rectangle())
                    }
                    .accessibilityLabel("More for \(member.name)")
                    .accessibilityIdentifier("group-more-\(member.no)")
                }
                .buttonStyle(.borderless)
                .padding(.leading, typeSize.isAccessibilitySize ? Quiet.Metrics.icon * min(scale, 2) + Quiet.Metrics.iconGap : 0)
            }
        }
    }

    private func stop(_ member: MemberRow) {
        stopping.insert(member.no)
        Task {
            await model.changeGroup(topic, .stop(member.no))
            stopping.remove(member.no)
        }
    }

    private func foot(_ group: GroupView) -> some View {
        let layout = typeSize.isAccessibilitySize ? AnyLayout(VStackLayout(spacing: 8)) : AnyLayout(HStackLayout(spacing: 10))
        return VStack(spacing: 0) {
            Hairline()
            layout {
                if group.stops {
                    SheetButton(title: "Stop all", busy: model.interrupting.contains(topic)) { Task { await model.interrupt(topic: topic) } }
                        .accessibilityIdentifier("group-stop-all")
                }
                SheetButton(title: "Add agent") { adding = true }
                    .disabled(group.full != nil)
                    .accessibilityIdentifier("group-add")
            }
            .padding(.horizontal, Quiet.Metrics.side)
            .padding(.vertical, 10)
        }
        .background(Quiet.paper)
    }
}

/// Adds one agent to the group at a tap.
private struct AddAgent: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let topic: String
    @State private var query = ""
    @State private var busy: String?

    var body: some View {
        List {
            Section {
                AgentPicker(group: topic, query: query, busy: busy) { agent in
                    busy = agent
                    Task {
                        let added = await model.changeGroup(topic, .add(agent: agent))
                        busy = nil
                        if added { dismiss() }
                    }
                }
            } header: {
                Text(GroupWords.kit.adding).secondLine().textCase(nil).padding(.bottom, 4)
            }
            .quietFormRows()
        }
        .quietForm()
        .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Find an agent")
        .navigationTitle("Add agent")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// Agents to pick from, those that can't join greyed with the reason, as rows of a list. `picked` shows which are in already.
struct AgentPicker: View {
    @Environment(AppModel.self) private var model
    /// The group they join; nil for a new one.
    var group: String?
    var query: String
    var picked: [String]?
    var busy: String?
    var pick: (String) -> Void
    @State private var worked = WorkedOut<Asked, (any: Bool, shown: [Joins])>()

    private struct Asked: Equatable {
        var chats: Listing.Shown, group: String?, picked: [String], harnesses: [WireHarness], query: String
    }

    var body: some View {
        let found = worked(Asked(chats: model.listing.shown, group: group, picked: picked ?? [], harnesses: model.harnesses, query: query)) { asked in
            let joins = model.state.groupJoins(asked.group, picked: asked.picked, harnesses: asked.harnesses)
            let sought = asked.query.trimmingCharacters(in: .whitespaces)
            let shown = joins.filter { join in
                guard let topic = asked.chats.listing.topics[join.topic] else { return false }
                return sought.isEmpty || [asked.chats.listing.displayName(topic.id), asked.chats.listing.projectName(topic) ?? ""]
                    .contains { $0.localizedCaseInsensitiveContains(sought) }
            }
            return (!joins.isEmpty, shown)
        }
        if found.shown.isEmpty {
            Text(found.any ? "No agent matches." : "There is no agent to add.").secondLine()
        }
        ForEach(found.shown, id: \.topic) { join in
            if let topic = model.listing.topics[join.topic] { row(topic, why: join.why) }
        }
    }

    private func row(_ topic: Topic, why: String?) -> some View {
        let on = picked?.contains(topic.id) == true
        return Button {
            Haptics.select()
            pick(topic.id)
        } label: {
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                AgentRow(topic: topic, title: model.listing.displayName(topic.id)) {
                    if busy == topic.id {
                        ProgressView().accessibilityLabel("Adding")
                    } else if picked != nil {
                        Image(systemName: on ? "checkmark.circle.fill" : "circle").font(.title3).foregroundStyle(on ? Quiet.ready : Quiet.faint)
                    }
                }
                if let why {
                    Text(why).font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2).fixedSize(horizontal: false, vertical: true)
                        .padding(.leading, Quiet.Metrics.icon + Quiet.Metrics.iconGap)
                }
            }
            .opacity(why == nil ? 1 : 0.5)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(why != nil || busy != nil)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier("group-pick-\(topic.id)")
    }
}
