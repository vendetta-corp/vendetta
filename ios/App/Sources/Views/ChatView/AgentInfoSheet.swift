import SwiftUI
import VendettaKit

/// What a chat's info sheet opens on: everything about the agent, or its usage in full.
enum AgentInfoPage: String, Identifiable, Hashable {
    case agent, usage
    var id: String { rawValue }
}

/// Everything about a chat's agent, opened by a tap on the chat's title: its state and since when,
/// where it runs, what it runs with and how much of it is used, changed in place, its subagents, its
/// managers and its team, and what else holds for the chat; at its foot the rest of its usage, Restart
/// and Stop.
struct AgentInfoSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.colorScheme) private var colorScheme
    let topic: String
    @Environment(\.dynamicTypeSize) private var type
    @State private var reader: AgentInfoReader
    @State private var path: [AgentInfoPage]
    /// A model or effort change is out.
    @State private var changing = false
    @State private var typingModel = false
    @State private var typedModel = TypedModel()
    @State private var subagent: String?
    @State private var jobs: JobsReader
    @State private var job: KitJob?
    @State private var changes = false
    /// The computer picked from Details → Host, awaiting confirmation to move.
    @State private var moveTarget: KitHostOption?
    @State private var said = InfoWords()
    @State private var everyone = false
    @State private var confirmStop = false
    @State private var confirmForceStop = false
    @State private var stopNow = Date()
    @State private var restartAsking: RestartAsk?
    @State private var logins = AgentLogins()
    @State private var detent: PresentationDetent

    /// Tall enough for its state, where it runs, what it runs with and its limits at once.
    private static let window = PresentationDetent.fraction(0.82)
    /// Team members listed before "Show all".
    private static let members = 6

    init(topic: String, page: AgentInfoPage = .agent) {
        self.topic = topic
        _reader = State(initialValue: AgentInfoReader(topic: topic))
        _jobs = State(initialValue: JobsReader(topic: topic))
        _path = State(initialValue: page == .usage ? [.usage] : [])
        var tall = page == .usage
        #if DEBUG
        // `MUX_OPEN_LARGE=1` opens it at its full height.
        if ProcessInfo.processInfo.environment["MUX_OPEN_LARGE"] != nil { tall = true }
        #endif
        _detent = State(initialValue: tall ? .large : Self.window)
    }

    private var feed: ChatFeed { model.feed(topic) }

    var body: some View {
        NavigationStack(path: $path) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if let info = feed.topic {
                        head(info)
                        place(info)
                        runs(info)
                        subagents
                        backgroundJobs(info)
                        team(info)
                        notes(info)
                        InfoSource(reader: reader).padding(.horizontal, Quiet.Metrics.side).padding(.top, 10)
                    }
                }
                .padding(.bottom, 20)
            }
            .background { Quiet.paper.ignoresSafeArea() }
            .safeAreaInset(edge: .bottom, spacing: 0) { if let info = feed.topic { foot(info) } }
            // Below the bar, clear of its buttons; the app's own toasts are under this sheet.
            .overlay(alignment: .top) { ToastView() }
            .navigationTitle(model.listing.displayName(topic))
            .navigationBarTitleDisplayMode(.inline)
            .navigationDestination(for: AgentInfoPage.self) { _ in
                UsageDetails(reader: reader).toolbar { refresh }.refreshable { await reader.read(model, asked: true) }
            }
            .toolbar {
                refresh
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
            .refreshable { await reader.read(model, asked: true) }
        }
        .tint(Quiet.ink)
        .presentationDetents([Self.window, .large], selection: $detent)
        .presentationDragIndicator(.visible)
        .sheet(item: Binding(get: { subagent.map(SubagentRef.init) }, set: { subagent = $0?.id })) { ref in
            SubagentSheet(feed: feed, id: ref.id)
        }
        .sheet(item: $job) { JobSheet(topic: topic, job: $0) }
        .modifier(ReadsJobs(reader: jobs, shows: job == nil && path.isEmpty))
        .fullScreenCover(isPresented: $changes) { ChangesScreen(topic: topic).environment(model) }
        .sheet(item: $moveTarget) { target in
            MoveChatSheet(topic: topic, target: target).environment(model)
        }
        .modifier(LimitClock(topic: topic))
        .modifier(StopDialogs(topic: topic, info: feed.topic, confirmStop: $confirmStop, confirmForceStop: $confirmForceStop))
        .modifier(StopTicker(stoppingMs: feed.topic?.stoppingMs, now: $stopNow))
        .modifier(RestartConfirmation(ask: $restartAsking))
        .modifier(TypesModel(
            title: "Other model", harness: reader.info?.providerName ?? "the agent", topic: topic,
            typed: $typedModel, isPresented: $typingModel
        ) { change(LaunchPick(model: $0)) })
        // Asked on every opening: a new model may have come since.
        .task { await model.refreshLaunchOptions() }
        // Details → Host checks local project checkouts and refreshes move state for another device.
        .task {
            if !model.projectsLoaded { await model.refreshProjects() }
            if let info = feed.topic, canMove(info) {
                let from = ChatMove.currentComputer(
                    workers: model.workers, topicWorkerId: info.worker?.id, topicWorkerName: info.worker?.name, selfWorker: model.pairedWorker)
                _ = await model.moveAgent(topic: topic, from: from)
            }
        }
        .onChange(of: feed.topic?.choiceMs) { Task { await reader.changed(model) } }
        .onChange(of: model.restarting.contains(topic)) { _, restarting in
            if !restarting { Task { await reader.changed(model) } }
        }
        .onChange(of: AgentLogins.Asked(model, feed.topic, reader.info), initial: true) { _, asked in logins = AgentLogins(asked) }
        // At once, then every 10 seconds while the sheet shows and the app is
        // active; again on coming back to the app or back online.
        .task(id: scenePhase == .active && model.link == .online) {
            guard scenePhase == .active else { return }
            while !Task.isCancelled {
                await reader.read(model, asked: false)
                try? await Task.sleep(nanoseconds: AgentInfoReader.rereadNanoseconds)
            }
        }
    }

    @ToolbarContentBuilder private var refresh: some ToolbarContent {
        ToolbarItem(placement: path.isEmpty ? .topBarLeading : .topBarTrailing) {
            // A tap while a read is out waits for that read.
            Button {
                Haptics.select()
                Task { await reader.read(model, asked: true) }
            } label: {
                if reader.asked {
                    Spinner(color: Quiet.ink).frame(width: 15, height: 15)
                } else {
                    Image(systemName: "arrow.clockwise")
                }
            }
            .accessibilityLabel(reader.asked ? "Refreshing" : "Refresh")
            .accessibilityIdentifier("usage-refresh")
        }
    }

    /// Opens another screen of the app: the sheet goes first.
    private func open(_ route: Route) {
        Haptics.select()
        dismiss()
        model.push(route)
    }

    // MARK: State

    /// Its state in words with what it does or waits for, and since when. A start's words move with the clock.
    @ViewBuilder private func head(_ info: Topic) -> some View {
        if let start = feed.start, model.outOfReach(info) == nil {
            TimelineView(.periodic(from: .now, by: startTick)) { context in head(info, start: start.view(at: context.date)) }
        } else {
            head(info, start: nil)
        }
    }

    private func head(_ info: Topic, start: StartView?) -> some View {
        let away = model.outOfReach(info)
        let state = model.headState(info)
        // As the strip leads, without the step in hand; where it says nothing, and once ended, its state.
        let words = start?.title ?? (state == .exited ? nil : feed.headline?.text) ?? state.label
        let detail = away == nil ? start?.detail ?? feed.words.ask ?? (state == .running ? feed.strip?.text : nil) : nil
        return VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 9) {
                if let picture = info.picture { TitlePicture(picture: picture, size: 32) }
                StateGlyph(state: state, team: feed.look.team, size: 18).accessibilityHidden(true)
                Text(words).font(.system(.callout, weight: .semibold)).foregroundStyle(Quiet.ink).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                if away == nil, start == nil { since(info, state) }
            }
            if let detail, detail != words {
                Text(detail).secondLine().lineLimit(3)
            } else if state == .unknown, feed.headline == nil, let stale = info.staleMs {
                // Nothing else says why it is unknown: its reports stopped.
                TimelineView(.everyMinute) { context in Text(staleFor(stale, now: context.date) ?? "").secondLine() }
            }
        }
        .padding(.horizontal, Quiet.Metrics.side)
        .padding(.top, 12)
        .padding(.bottom, 14)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(away == nil ? "agent-info-state" : "chat-unreachable")
    }

    /// How long it has been at it, or when it last was.
    @ViewBuilder private func since(_ info: Topic, _ state: AgentState) -> some View {
        let from = state == .exited ? nil : feed.headline?.sinceMs
        let last = model.listing.lastActive(info)
        if let from {
            RunningTime(since: Date(timeIntervalSince1970: TimeInterval(from) / 1000))
        } else if feed.headline == nil || state == .exited, last > 0 {
            TimelineView(.everyMinute) { context in
                Text("last active \(wordsRecordedAgo(atMs: last, nowMs: Int64(context.date.timeIntervalSince1970 * 1000)))")
            }
            .font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).lineLimit(1).fixedSize()
        }
    }

    // MARK: Where it runs

    @ViewBuilder private func place(_ info: Topic) -> some View {
        let host = feed.place.first { $0.kind == .host }
        let sandbox = feed.place.first { $0.kind == .sandbox }
        let folder = info.checkout.map { $0.cwd ?? $0.path }
        if host != nil || sandbox != nil || info.group != nil || info.checkout != nil {
            InfoGroup {
                if let host {
                    if canMove(info) {
                        FactRow(label: "Host", control: true) { self.host(host, info) }
                    } else {
                        FactRow(label: "Host") {
                            if let run = host.run {
                                RunMark(run: run, size: 13).accessibilityHidden(true)
                            } else if let icon = model.hostIcon(info) {
                                WorkerGlyph(icon: icon, size: 13).accessibilityHidden(true)
                            } else if let icon = model.workers.first(where: { $0.name == host.text }).flatMap({ model.listedWorkerIcon($0.id) }) {
                                WorkerGlyph(icon: icon, size: 13).accessibilityHidden(true)
                            }
                            Text(host.text).lineLimit(1)
                            if host.down {
                                Text("Unreachable").foregroundStyle(Quiet.alarmInk)
                            } else if let system = model.hostSystem(info) {
                                Text(system).foregroundStyle(Quiet.muted)
                            }
                        }
                    }
                }
                if let sandbox {
                    FactRow(label: "Sandbox") {
                        Text(info.sandbox?.name ?? sandbox.text).lineLimit(1)
                        if let state = model.sandboxState(info) {
                            Text(state).foregroundStyle(sandbox.down ? Quiet.alarmInk : Quiet.muted)
                        }
                    }
                }
                if info.group != nil {
                    let project = model.listing.projectName(info)
                    Button { open(.project(project)) } label: {
                        FactRow(label: "Project") {
                            Text(project).lineLimit(1)
                            Spacer(minLength: 0)
                            InfoOpens()
                        }
                        .frame(minHeight: 44)
                    }
                    .buttonStyle(.plain).accessibilityHint("Opens the project").accessibilityIdentifier("agent-info-project")
                }
                if let branch = info.checkout?.branch ?? (info.git != nil ? "None" : nil) {
                    Button {
                        Haptics.select()
                        changes = true
                    } label: {
                        FactRow(label: "Branch") { self.branch(branch, info.git) }.frame(minHeight: 44)
                    }
                    .buttonStyle(.plain).accessibilityHint("Opens its changes").accessibilityIdentifier("agent-info-branch")
                }
                if let folder { FactRow(label: "Folder", control: true) { self.folder(folder) } }
            }
        }
    }

    private func canMove(_ info: Topic) -> Bool {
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
    }

    /// The host as a dropdown for moving this chat to another of the owner's computers.
    @ViewBuilder private func host(_ host: PlacePart, _ info: Topic) -> some View {
        let moving = model.movingChats[topic]
        let shownName = moving?.to ?? host.text
        let shownIcon: String? = if let moving {
            model.workers.first(where: { $0.name == moving.to }).map { VendettaKit.workerIcon(os: $0.os ?? "", icon: $0.icon) }
                ?? model.hostIcon(info)
        } else {
            model.hostIcon(info)
        }
        InfoPick {
            if let shownIcon { WorkerGlyph(icon: shownIcon, run: moving == nil ? host.run : nil, size: 13).accessibilityHidden(true) }
            Text(shownName)
        }
        .accessibilityHidden(true)
        .overlay {
            MenuAsOpened(label: shownName, hint: "Changes host", identifier: "agent-info-host") { hostMenu(info) }
        }
        if let moving {
            Text(ChatMove.hostStatus(state: moving.state, waiting: moving.waiting)).foregroundStyle(Quiet.muted)
        } else if host.down {
            Text("Unreachable").foregroundStyle(Quiet.alarmInk)
        } else if let system = model.hostSystem(info) {
            Text(system).foregroundStyle(Quiet.muted)
        }
    }

    /// Computers listed in Details → Host, with the current one checked and any unavailable one disabled.
    private func hostMenu(_ info: Topic) -> [UIMenuElement] {
        let moving = model.movingChats[topic]
        let from = ChatMove.currentComputer(
            workers: model.workers, topicWorkerId: info.worker?.id, topicWorkerName: info.worker?.name, selfWorker: model.pairedWorker)
        Task { _ = await model.moveAgent(topic: topic, from: from) }
        let project: ProjectSession? = {
            guard info.group != nil, info.shared == nil else { return nil }
            let name = model.listing.projectName(info)
            return model.projects.first(where: { $0.group == nil && $0.name == name })
        }()
        let projectPlaces = project.flatMap { !$0.isChats && !$0.places.isEmpty ? $0.places : nil }
        let opts = ChatMove.hostOptions(
            workers: model.workers,
            topicWorkerId: info.worker?.id,
            selfWorker: model.pairedWorker,
            movingTo: moving?.to,
            projectId: project?.record,
            projectPlaces: projectPlaces)
        var items: [UIMenuElement] = []
        if let moving, let stayFrom = moving.from {
            items.append(
                UIMenu(
                    options: .displayInline,
                    children: [
                        UIAction(title: "Stay on \(stayFrom)", attributes: moving.busy ? .disabled : []) { _ in
                            Task { await model.giveUpMove(topic: topic) }
                        }
                    ]))
        }
        let hostActions = opts.map { opt in
            let icon = VendettaKit.workerIcon(os: opt.os, icon: opt.icon)
            let image = WorkerGlyph.symbol(icon).flatMap { UIImage(systemName: $0) }
            return UIAction(
                title: opt.name,
                subtitle: opt.reason,
                image: image,
                attributes: opt.reason != nil ? .disabled : [],
                state: opt.current ? .on : .off
            ) { _ in
                if !opt.current, opt.reason == nil { moveTarget = opt }
            }
        }
        items.append(contentsOf: hostActions)
        return items
    }

    @ViewBuilder private func branch(_ name: String, _ git: WireTopicGit?) -> some View {
        Text(name).lineLimit(1).truncationMode(.middle)
        Spacer(minLength: 0)
        if let git {
            if git.added > 0 || git.removed > 0 { LinesChanged(added: git.added, removed: git.removed) }
            if let pull = git.pr {
                HStack(spacing: 3) {
                    Image(systemName: "arrow.triangle.pull").symbolSize(11, .medium)
                    Text("#\(pull.number)").monospacedDigit()
                }
                .foregroundStyle(pull.state == .open ? Quiet.add : Quiet.ink2)
                .fixedSize()
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Pull request \(pull.number), \(pull.state.rawValue)")
            }
        }
        InfoOpens()
    }

    @ViewBuilder private func folder(_ path: String) -> some View {
        Text(said.folder(path)).font(Quiet.Fonts.code).lineLimit(1).truncationMode(.head)
        Spacer(minLength: 0)
        Button {
            UIPasteboard.general.string = path
            Haptics.success()
            model.toast = .init(text: "Copied")
        } label: {
            Image(systemName: "doc.on.doc").symbolSize(13).foregroundStyle(Quiet.ink2)
                .frame(width: 44, height: 40, alignment: .trailing).tapArea(above: 2, below: 2)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Copy folder")
    }

    // MARK: What it runs with

    @ViewBuilder private func runs(_ info: Topic) -> some View {
        let harness = reader.info?.provider ?? info.provider ?? model.historyProvider(for: topic) ?? ""
        InfoGroup {
            if !harness.isEmpty {
                FactRow(label: "Harness") {
                    ProviderIcon(provider: harness, size: 14).accessibilityHidden(true)
                    Text(model.harnessName(harness))
                    if info.headless { Text("Headless").foregroundStyle(Quiet.muted) }
                    if info.staleBuild != nil { Text("update available").foregroundStyle(Quiet.muted) }
                }
            }
            if let figures = reader.info, figures.supported != false {
                FactRow(label: "Model", control: true) { choices(figures) }
            } else {
                FactRow(label: "Model") {
                    if reader.info == nil { InfoUnread(reader: reader) } else { Text("Not recorded").foregroundStyle(Quiet.muted) }
                }
            }
            login
            if let mode = ComposerSettings.words(info.permissionMode) { FactRow("Permissions", mode) }
            if let figures = reader.info, figures.supported != false { InfoContext(context: figures.context) }
        }
        if let figures = reader.info, let limits = figures.limits, !limits.isEmpty {
            InfoGroup { InfoLimits(title: InfoLimits.title(figures.plan), limits: limits) }
        }
    }

    /// Its model and effort as menus that change it in place, a running turn finishing first; in words
    /// where its harness takes no change. The menus stand still until what it takes was read.
    @ViewBuilder private func choices(_ figures: AgentInfo) -> some View {
        let name = figures.model?.name ?? figures.model?.id ?? "Not recorded"
        if let choices = model.launchOptions?.choices(for: figures.provider ?? ""),
            AgentChoice.offered(model.listing.topics[topic], choices) {
            FlowLayout(spacing: 8, lineSpacing: 0) {
                InfoPick { Text(name) }.accessibilityHidden(true).overlay {
                    MenuAsOpened(label: name, hint: "Switches the model", identifier: "usage-model") {
                        choices.models.map { offered in
                            UIAction(title: offered.name) { _ in change(LaunchPick(model: offered.id), choices) }
                        } + [UIAction("Other…", symbol: "keyboard") {
                            typedModel.text = ""
                            typingModel = true
                        }]
                    }
                }
                // Its records name a model by its full id, a harness's list often by a short one.
                let running = (choices.models.first { $0.id == figures.model?.id } ?? choices.models.first { $0.name == name })?.id ?? figures.model?.id
                let efforts = running.flatMap { model.launchOptions?.offer(choices.provider, model: $0, own: model.ownWorkerName).efforts } ?? choices.efforts
                if !efforts.isEmpty {
                    let effort = figures.model?.effort ?? "Effort"
                    InfoPick { Text(effort) }.accessibilityHidden(true).overlay {
                        MenuAsOpened(label: effort, hint: "Switches the effort", identifier: "usage-effort") {
                            efforts.map { offered in
                                let current = offered == figures.model?.effort
                                return UIAction(title: offered, state: current ? .on : .off) { _ in
                                    if !current { change(LaunchPick(effort: offered)) }
                                }
                            }
                        }
                    }
                }
            }
            .buttonStyle(.plain)
            .disabled(changing)
            .opacity(changing ? 0.6 : 1)
        } else if model.launchOptions == nil, AgentChoice.possible(model.listing.topics[topic]) {
            FlowLayout(spacing: 8, lineSpacing: 0) {
                InfoPick { Text(name) }
                if let effort = figures.model?.effort { InfoPick { Text(effort) } }
            }
        } else {
            Text(name).lineLimit(1)
            if let effort = figures.model?.effort { Text(effort).foregroundStyle(Quiet.ink2) }
        }
    }

    /// The login it runs on: a menu of those it can go on with, each of which restarts it, else in words.
    @ViewBuilder private var login: some View {
        if let current = logins.current {
            FactRow(label: "Login", control: true) {
                VStack(alignment: .leading, spacing: 0) {
                    InfoPick { Text(current.label) }.accessibilityHidden(true).overlay {
                        MenuAsOpened(label: current.label, hint: logins.note, identifier: "agent-info-login") {
                            logins.entries.map { entry in
                                UIAction(
                                    title: entry.label, subtitle: entry.reason, attributes: entry.allowed ? [] : .disabled,
                                    state: entry.selected ? .on : .off
                                ) { _ in
                                    if !entry.selected { requestRestart(topic, login: entry, asking: $restartAsking, model: model) }
                                }
                            }
                        }
                    }
                    Text(logins.note).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                        .fixedSize(horizontal: false, vertical: true).padding(.bottom, 8)
                }
            }
            .buttonStyle(.plain)
            .disabled(model.restarting.contains(topic))
            .opacity(model.restarting.contains(topic) ? 0.6 : 1)
        } else if let line = logins.line {
            FactRow("Login", line)
        }
    }

    /// Sends one change and reads the agent again once it was taken.
    private func change(_ pick: LaunchPick, _ choices: LaunchChoices? = nil) {
        guard !changing else { return }
        Haptics.select()
        changing = true
        Task {
            if await model.setAgentChoice(topic: topic, pick, choices: choices) { await reader.read(model, asked: false) }
            changing = false
        }
    }

    // MARK: Who works with it

    @ViewBuilder private func backgroundJobs(_ info: Topic) -> some View {
        if info.runningJobs > 0 {
            InfoGroup(title: "Background jobs", note: Text("\(info.runningJobs)")) {
                ForEach(jobs.list?.jobs ?? []) { item in
                    if item.opens {
                        Button {
                            Haptics.select()
                            job = item
                        } label: {
                            JobRow(job: item).padding(.vertical, 8).frame(minHeight: 44)
                        }
                        .buttonStyle(.plain)
                    } else {
                        JobRow(job: item).padding(.vertical, 8).frame(minHeight: 44)
                    }
                }
                JobsNote(list: jobs.list).padding(.vertical, 8)
            }
        }
    }

    @ViewBuilder private var subagents: some View {
        let working = feed.subagents
        if !working.isEmpty {
            InfoGroup(title: "Subagents", note: Text("\(working.count)")) {
                ForEach(working) { item in
                    Button {
                        Haptics.select()
                        subagent = item.id
                    } label: {
                        SubagentRow(subagent: item).padding(.vertical, 8).frame(minHeight: 44)
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    @ViewBuilder private func team(_ info: Topic) -> some View {
        // The Master manages every agent: it is named only where no other agent does.
        let all = info.managers.compactMap { model.listing.topics[$0] }
        let others = all.filter { !$0.master }
        let managers = others.isEmpty ? all : others
        if !info.master, !managers.isEmpty {
            InfoGroup(title: managers.count == 1 ? "Manager" : "Managers") { ForEach(managers) { person($0) } }
        }
        let members = info.master ? [] : said.order(model.members(of: info.id))
        if !members.isEmpty {
            let shown = everyone || members.count <= Self.members + 1 ? members : Array(members.prefix(Self.members))
            InfoGroup(title: "Team", note: feed.words.team.map { Text($0.text).foregroundStyle($0.tone.ink) }) {
                ForEach(shown) { person($0) }
                if shown.count < members.count {
                    Button("Show all \(members.count)") { everyone = true }
                        .buttonStyle(.plain).secondLine().frame(minHeight: 44).padding(.leading, 28)
                }
            }
        }
    }

    /// Another agent of its team: its state, its name, and when it last did something; a tap opens its chat.
    private func person(_ agent: Topic) -> some View {
        let state = model.headState(agent)
        let last = model.listing.lastActive(agent)
        return Button { open(.topic(agent.id)) } label: {
            HStack(spacing: 10) {
                if agent.master, state == .idle {
                    Image(systemName: "crown").symbolSize(14, .medium).foregroundStyle(Quiet.ink2)
                        .symbolFrame(18).accessibilityLabel(state.label)
                } else {
                    StateGlyph(state: state, team: model.feed(agent.id).look.team, size: 18)
                }
                HStack(spacing: 6) {
                    if let picture = agent.picture { TitlePicture(picture: picture, size: 20) }
                    Text(agent.master ? "Master" : agent.title).lineLimit(1)
                }
                Spacer(minLength: 8)
                if last > 0 {
                    TimelineView(.everyMinute) { context in
                        Text(Spans.ago(last, now: context.date)).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted)
                    }
                }
            }
            .secondLine(Quiet.ink)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityHint("Opens its chat")
        .accessibilityIdentifier("agent-info-agent-\(agent.id)")
    }

    // MARK: What else holds

    /// How the chat is kept, shared and declared, a sentence each.
    @ViewBuilder private func notes(_ info: Topic) -> some View {
        TimelineView(.everyMinute) { context in
            let notes = said.notes(info, at: context.date)
            if !notes.isEmpty {
                InfoGroup {
                    VStack(alignment: .leading, spacing: 6) { ForEach(notes, id: \.self) { Text($0).fixedSize(horizontal: false, vertical: true) } }
                        .secondLine()
                        .padding(.vertical, 6)
                }
                .accessibilityIdentifier("agent-info-notes")
            }
        }
    }

    // MARK: Actions

    /// Every figure of its usage; its process started again, or ended.
    private func foot(_ info: Topic) -> some View {
        VStack(spacing: 0) {
            Hairline()
            Group {
                // Large letters leave no room for all three beside each other.
                if type.isAccessibilitySize {
                    VStack(spacing: 4) {
                        usage
                        HStack(spacing: 10) { process(info) }
                    }
                } else {
                    HStack(spacing: 10) {
                        usage
                        process(info)
                    }
                }
            }
            .padding(.horizontal, Quiet.Metrics.side)
            .padding(.vertical, 10)
        }
        .background(Quiet.paper)
    }

    @ViewBuilder private var usage: some View {
        if reader.info?.supported != false {
            Button { path = [.usage] } label: {
                Text("Usage details").secondLine(weight: .medium).lineLimit(1).frame(maxWidth: .infinity, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityIdentifier("agent-info-usage")
        }
    }

    @ViewBuilder private func process(_ info: Topic) -> some View {
        if info.state != .exited, !info.starting, info.access.manages, model.outOfReach(info) == nil {
            SheetButton(title: "Restart", busy: model.restarting.contains(topic)) {
                requestRestart(topic, asking: $restartAsking, model: model)
            }
            .accessibilityIdentifier("agent-info-restart")
            let control = stopControl(info, now: stopNow)
            SheetButton(
                title: control.phase == "stop" ? StopDialogs.button(info) : control.label,
                busy: model.stopping.contains(topic) || model.forceStopping.contains(topic), destructive: control.phase != "stop"
            ) {
                if control.phase == "stop" { confirmStop = true } else { confirmForceStop = true }
            }
            .disabled(control.phase != "stop" && control.action == nil)
            .accessibilityIdentifier("agent-info-stop")
        }
    }
}

/// The kit's words the sheet shows, asked again only as what they are worded from changes: a redraw
/// asks nothing.
@MainActor
private final class InfoWords {
    private var folder: (path: String, words: String)?
    private var team: (states: [String], names: [String], ids: [String], order: [Int])?
    private var notes: (chat: Topic, minute: Int64, words: [String])?

    func folder(_ path: String) -> String {
        if let folder, folder.path == path { return folder.words }
        let words = launchShortPath(path: path)
        folder = (path, words)
        return words
    }

    /// A team in the kit's order: who waits on the owner, then who works.
    func order(_ members: [Topic]) -> [Topic] {
        guard !members.isEmpty else { return [] }
        let (states, names, ids) = (members.map(\.state.rawValue), members.map(\.title), members.map(\.id))
        if let team, team.states == states, team.names == names, team.ids == ids { return team.order.map { members[$0] } }
        let order = teamOrder(states: states, names: names).map(Int.init)
        team = (states, names, ids, order)
        return order.map { members[$0] }
    }

    /// How the chat is kept, shared and declared; its times go by the minute.
    func notes(_ info: Topic, at date: Date) -> [String] {
        let minute = Int64(date.timeIntervalSince1970) / 60
        if let notes, notes.minute == minute, notes.chat == info { return notes.words }
        let holds = ChatHolds(
            muted: info.muted, kept: info.kept, ephemeral: info.ephemeral,
            deletesMs: info.starting ? nil : info.deletesMs,
            sharedBy: info.shared?.by, shares: info.shares.map(\.name),
            declared: info.declared.map { HeldDeclared(paused: $0.paused, idleStopped: $0.idle_stopped, failed: $0.failed) },
            reloadPending: info.reloadPending)
        let words = chatNotes(chat: holds, nowMs: Int64(date.timeIntervalSince1970 * 1000))
        notes = (info, minute, words)
        return words
    }
}

/// A sheet's action: its word in a control's edge, red where it ends something at once.
struct SheetButton: View {
    let title: String
    var busy = false
    var destructive = false
    let action: () -> Void
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        Button {
            Haptics.select()
            action()
        } label: {
            HStack(spacing: 6) {
                if busy { Spinner(color: Quiet.muted, lineWidth: 1.5).frame(width: 13, height: 13) }
                Text(title).lineLimit(1)
            }
            .secondLine(destructive ? Quiet.alarmInk : Quiet.ink, weight: .medium)
            .frame(maxWidth: .infinity, minHeight: 44)
            .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous).strokeBorder(Quiet.rule2, lineWidth: 1))
            .opacity(enabled ? 1 : 0.5)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(busy)
    }
}

/// Stop's and Force stop's questions, asked wherever they are pressed.
struct StopDialogs: ViewModifier {
    @Environment(AppModel.self) private var model
    let topic: String?
    let info: Topic?
    @Binding var confirmStop: Bool
    @Binding var confirmForceStop: Bool

    /// An agent its project declares pauses; any other stops.
    static func button(_ info: Topic?) -> String { info?.declared != nil ? "Pause agent" : "Stop agent" }

    func body(content: Content) -> some View {
        content
            .confirmationDialog(
                info?.declared != nil ? "Pause this agent?" : "Stop this agent?", isPresented: $confirmStop, titleVisibility: .visible
            ) {
                Button(Self.button(info), role: .destructive) {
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
    }
}

/// Reads the tapped file as the cover draws: its content closure can hold the value from before the tap.
private struct ChangesCover: View {
    let topic: String
    @Binding var target: ChangesTarget?

    var body: some View {
        ChangesScreen(topic: topic, file: target?.path, edit: target?.edit)
    }
}

struct ChatDialogs: ViewModifier {
    @Environment(AppModel.self) private var model
    let topic: String?
    let title: String
    let info: Topic?
    @Binding var picturing: Bool
    @Binding var inspecting: AgentInfoPage?
    @Binding var viewingChanges: Bool
    @Binding var changedFile: ChangesTarget?
    let facts: ChatFacts
    let running: Bool
    @Binding var choosingTeam: Bool
    @Binding var choosingManagers: Bool
    @Binding var addingToTeam: Bool
    @Binding var confirmStop: Bool
    @Binding var confirmForceStop: Bool
    @Binding var confirmDelete: Bool
    @Binding var confirmLeave: Bool

    func body(content: Content) -> some View {
        content
            .modifier(FactsReader(facts: facts, topic: topic, info: info, running: running))
            .fullScreenCover(isPresented: $viewingChanges, onDismiss: { changedFile = nil }) {
                if let topic { ChangesCover(topic: topic, target: $changedFile).environment(model) }
            }
            .sheet(isPresented: $picturing) {
                if let topic { ChatPictureSheet(topic: topic).environment(model) }
            }
            .sheet(item: $inspecting, onDismiss: { if info?.groupChat == nil { facts.read(model, topic: topic) } }) { page in
                if let topic { ChatInfoSheet(topic: topic, page: page).environment(model) }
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
            .modifier(StopDialogs(topic: topic, info: info, confirmStop: $confirmStop, confirmForceStop: $confirmForceStop))
            .confirmationDialog(
                confirmDelete ? AgentDeletion.question([.chat(topic ?? "", title: title)]) : "", isPresented: $confirmDelete,
                titleVisibility: .visible
            ) {
                Button("Delete", role: .destructive) {
                    if let topic { Task { await model.delete([.chat(topic, title: title)]) } }
                }
            } message: {
                Text(model.deletionMessage([.chat(topic ?? "", title: title)]))
            }
            .modifier(LeaveDialog(topic: topic ?? "", title: title, isPresented: $confirmLeave))
    }
}


/// Reads the agent's model and context at each of the chat's `ChatFacts.Moment`s, every 30 seconds
/// while its turn runs, and on its `Progress` while they are not known.
struct FactsReader: ViewModifier {
    @Environment(AppModel.self) private var model
    let facts: ChatFacts
    let topic: String?
    let info: Topic?
    let running: Bool

    func body(content: Content) -> some View {
        let progress = ChatFacts.Progress(topic.map { model.feed($0) })
        content
            .task(id: ChatFacts.Moment(topic: topic, info: info, running: running, online: model.isOnline)) {
                guard model.isOnline, info?.groupChat == nil else { return }
                facts.read(model, topic: topic)
                if running { await facts.follow(model, topic: topic) }
            }
            .onChange(of: progress) { if info?.groupChat == nil { facts.progressed(model, topic: topic) } }
    }
}


/// The chat's rename alert and restart question.
struct ChatAlerts: ViewModifier {
    let topic: String
    let title: String
    @Binding var renaming: Bool
    @Binding var restartAsking: RestartAsk?

    func body(content: Content) -> some View {
        content
            .modifier(RenameAlert(topic: topic, title: title, isPresented: $renaming))
            .modifier(RestartConfirmation(ask: $restartAsking))
    }
}
