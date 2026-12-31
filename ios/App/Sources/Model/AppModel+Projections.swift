import Foundation
import VendettaKit

extension AppModel {
    /// Shows `list` until its `releaseList`, whatever lists the server sends meanwhile.
    func holdList(_ list: KitChatList) {
        holding += 1
        heldList = list
        listing = Listing(chat, list: list)
    }

    /// Shows the server's newest list again once no reorder is out.
    func releaseList() {
        holding -= 1
        guard holding == 0 else { return }
        heldList = nil
        listing = Listing(chat)
    }

    /// Shows `pins` at once, before the server answers; its `pinned` event, or
    /// a refusal putting the last back, follows.
    func setLocalPins(_ pins: Pins) {
        chat.pins = pins
        listing = Listing(chat, list: heldList)
    }

    /// What a row reads of the kit once for each value, its harness's name, a manager's
    /// colour and why a declared agent is stopped, and the listing's tree a manager's header counts its team
    /// in, asked as the listing, history, harnesses or colours change: never as a
    /// row first draws.
    func warmRows() {
        listing.warm()
        _ = listing.tree()
        for topic in listing.topics.values {
            if let provider = topic.provider { _ = KnownHarnesses.name(provider) }
            _ = managerColor(topic)
            _ = topic.declared?.stateLabel
        }
        for entry in history {
            _ = KnownHarnesses.name(entry.provider)
            _ = entry.place
        }
    }
    /// Groups the list again when the next snooze ends, so the chat comes back to its section.
    func wakeSnoozed() {
        snoozeWake?.cancel()
        snoozeWake = nil
        let now = Date().timeIntervalSince1970 * 1000
        guard let next = listing.topics.values.compactMap(\.snoozedUntilMs).map(Double.init).filter({ $0 > now }).min() else { return }
        let snoozed = listing.topics.values.filter { $0.snoozedUntilMs != nil }.map(\.id)
        snoozeWake = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(max(0, next - now) * 1_000_000) + 500_000_000)
            guard !Task.isCancelled else { return }
            self?.summarize()
            self?.regroup()
            self?.refreshWords(snoozed)
        }
    }
    /// Every chat's right column worded again, as each minute passes, and when a limit resets.
    func refreshRights() {
        for feed in feeds.values {
            feed.refreshRight(force: true)
            if feed.group != nil { feed.regroup(chat, force: true) }
        }
        refreshWords(feeds.values.compactMap { $0.topic?.state == .limited ? $0.id : nil })
    }
    func show(_ next: Listing) {
        if next.differsOnlyInActivity(from: listing) {
            lateListing = next
            let wait = listingShown.addingTimeInterval(Self.activityEvery).timeIntervalSinceNow
            if wait <= 0 { return showLateListing() }
            guard lateListingTask == nil else { return }
            lateListingTask = Task { @MainActor [weak self] in
                try? await Task.sleep(nanoseconds: UInt64(wait * 1e9))
                self?.lateListingTask = nil
                self?.showLateListing()
            }
            return
        }
        if !history.isEmpty && next.historyMoved(since: listing) { historySoon() }
        listing = next
        listingShown = .now
    }

    func showLateListing() {
        guard let late = lateListing else { return }
        listing = late
        listingShown = .now
    }

    // MARK: Projections

    /// What a chat draws of its messages, from the state as it is: a view
    /// that calls it redraws with the chat's feed, not with every change.
    func rows(_ topic: String?, _ options: RowsOptions) -> ChatRows {
        chat.rows(topic, options)
    }

    /// Asks for the chat's messages before the oldest held, as the owner
    /// scrolls up to it; nothing while some are on their way.
    func loadOlder(_ topic: String?) {
        let feed = feed(topic)
        if feed.isLogged { return feed.log.map(log.older) ?? () }
        var effects: [Effect] = []
        change { state in
            let asked = state.loadOlder(topic)
            effects = asked.effects
            return asked.changes
        }
        for case .older(let topic, let before) in effects { askOlder(topic, before: before) }
    }

    /// Its `older_result` answers on this connection; a new one asks again for a gap.
    func askOlder(_ topic: String?, before: String) {
        send([
            "type": "older", "request": .string("older-\(UUID().uuidString.prefix(8))"),
            "topic": topic.map(JSON.string) ?? .null, "before": .string(before), "limit": 50,
        ])
    }

    /// How many rows a chat's messages from `index` on draw.
    func rowCount(_ topic: String?, from index: Int, _ options: RowsOptions) -> Int {
        chat.rowCount(topic, from: index, options)
    }

    /// A chat's part of the state, which its views read so they redraw only
    /// when that chat changes.
    func feed(_ topic: String?) -> ChatFeed {
        let key = ChatState.key(topic)
        if let feed = feeds[key] { return feed }
        let feed = ChatFeed(topic: topic, state: state)
        feeds[key] = feed
        refreshLooks([key], regroup: false)
        return feed
    }


    /// Works out the rows of chats `ids` again, in one crossing for those whose facts changed:
    /// their chat, the unread count the home list shows, their worker's reach, and the owner's
    /// changes on their way.
    func refreshLooks(_ ids: some Sequence<String>, regroup again: Bool = true) {
        let chats = Array(ids)
        var changed: [(ChatFeed, RowLook.Facts)] = []
        var headers: [(ChatFeed, RowLook.Facts)] = []
        for id in chats {
            guard let feed = feeds[id], let topic = feed.topic else { continue }
            var facts = RowLook.Facts(topic)
            // One this device just resumed is starting, as the trees draw it.
            facts.state = shownState(topic)
            facts.away = unreachableWorker(topic) != nil
            facts.teamWorks = teamsAtWork.contains(id)
            facts.unread = feed.homeUnread
            facts.deleting = deletingAgents.contains(id)
            facts.stopping = facts.stopping || stopping.contains(id)
            facts.forceStopping = forceStopping.contains(id)
            facts.restarting = restarting.contains(id)
            facts.interrupting = interrupting.contains(id)
            facts.renaming = renaming.contains(id)
            facts.muting = muting.contains(id)
            facts.keeping = keeping.contains(id)
            facts.teamUpdating = teamUpdating.contains(id)
            // The chat's header: what is on its way and a failed start alone, until it starts again.
            var header = facts
            header.header = true
            if header.starting { header.failed = nil }
            header.starting = false
            header.unread = 0
            if headerFacts[id] != header {
                headerFacts[id] = header
                headers.append((feed, header))
            }
            guard lookFacts[id] != facts else { continue }
            lookFacts[id] = facts
            changed.append((feed, facts))
        }
        defer { if again && (!changed.isEmpty || !headers.isEmpty) { regroup() } }
        guard !changed.isEmpty || !headers.isEmpty else { return refreshMenus(chats) }
        // One crossing for the rows and headers whose facts changed.
        let looks = RowLook.looks(changed.map(\.1) + headers.map(\.1))
        for ((feed, _), look) in zip(changed, looks) { feed.show(look) }
        for ((feed, _), look) in zip(headers, looks.dropFirst(changed.count)) {
            feed.showHead(look.mark)
        }
        refreshMenus(chats)
    }

    /// The agents `manager` manages directly, by id.
    func members(of manager: String) -> [Topic] {
        let topics = listing.topics
        return (listing.roll.members[manager] ?? []).filter { $0 != manager }.compactMap { topics[$0] }.sorted { $0.id < $1.id }
    }

    /// The states of everyone in `manager`'s team, at any depth; ended ones left out. It walks that
    /// team alone.
    func teamStates(_ manager: String) -> [String] {
        let topics = listing.topics
        let members = listing.roll.members
        guard var below = members[manager] else { return [] }
        var seen: Set<String> = []
        var states: [String] = []
        while let id = below.popLast() {
            guard seen.insert(id).inserted, let topic = topics[id] else { continue }
            if topic.state != .exited { states.append(topic.state.rawValue) }
            below += members[id] ?? []
        }
        return states.sorted()
    }

    /// Words again where chats `ids` run, what waits there, their teams and their message box's
    /// line, for those whose facts changed: never while drawing.
    func refreshWords(_ ids: some Sequence<String>) {
        // Only a limit's words count down, and by the minute.
        let minute = Int64(Date().timeIntervalSince1970) / 60 * 60_000
        var asked = false
        for id in ids {
            guard let feed = feeds[id], let topic = feed.topic else { continue }
            let away = unreachableWorker(topic)
            let state = shownState(topic)
            var place = PlacePart.Facts()
            // Until its agent runs, its start says where it will.
            let to = topic.start?.goes(among: workers)
            place.host = to?.host ?? away?.name ?? hostName(topic)
            place.away = away != nil
            place.sandbox = topic.sandbox?.name ?? to?.sandbox
            place.sandboxDown = topic.sandbox?.stateLabel
            let project = topic.group.flatMap { listing.groups[$0] }
            place.project = project?.name
            place.sharedBy = project?.sharedBy
            place.branch = topic.checkout?.branch
            place.members = topic.groupChat.map { $0.members ?? [] }
            // The Master manages everyone: it goes unsaid.
            place.manager = topic.managers.lazy.compactMap { [listing] in listing.topics[$0] }.first { !$0.master }?.title
            let shown = feed.look.state
            let asks = shown == .question || shown == .approval
            let asking = asks ? chat.asking(id, state: shown) : nil
            if feed.asks(asking) { asked = true }
            var words = RowWords.Facts(state: shown)
            words.master = topic.master
            words.unread = feed.look.unread
            words.starting = topic.starting || topic.declared?.failed != nil
            words.putAway = topic.settled != nil || (topic.snoozedUntilMs ?? 0) > Int64(Date().timeIntervalSince1970 * 1000)
            words.preview = asks ? asking?.row : feed.lines.said
            words.team = teamStates(id)
            words.subagents = feed.subagents.count
            var strip = StripLine.Facts(state: state)
            strip.away = away?.name
            strip.sandbox = topic.sandbox?.name
            strip.sandboxDown = topic.sandbox?.stateLabel
            strip.asked = asking?.message != nil
            strip.sharer = topic.shared?.by
            strip.step = feed.plan?.stepStatus == .running ? feed.plan?.step : nil
            // Only a call still in flight.
            strip.call = feed.tool.flatMap { $0.call.done ? nil : $0 }.map { .init(name: $0.call.name, detail: $0.call.detail) }
            strip.member = topic.teamMember
            strip.jobs = Int(topic.background?.jobs ?? 0)
            strip.jobsSinceMs = topic.background?.since_ms
            strip.compactingMs = topic.compactingMs
            strip.sinceMs = state == .running ? feed.turnSinceMs : feed.lines.sinceMs
            strip.over = topic.ended != nil
            if state == .limited {
                (words.resetsMs, words.nowMs) = (topic.limitResetsMs, minute)
                (strip.resetsMs, strip.nowMs) = (topic.limitResetsMs, minute)
            }
            feed.say(.init(place: place, run: to?.host == nil ? runKind(topic) : to?.run, words: words, strip: strip, jobs: topic.runningJobs))
        }
        // A card answered comes back at once for what its chat asks next.
        if asked { settleAnswers() }
    }

    /// Works out the menus, swipes and Stop of chats `ids` and their managers
    /// again, for those whose facts changed: the chat, its unread, its agent's
    /// reach, its pin, voice, its managers' names, and the owner's changes on
    /// their way.
    func refreshMenus(_ ids: some Sequence<String>) {
        var all = Set(ids)
        for id in Array(all) { all.formUnion(feeds[id]?.topic?.managers ?? []) }
        refreshWords(all)
        var changed: [(ChatFeed, RowMenu.Facts)] = []
        for id in all {
            guard let feed = feeds[id], let topic = feed.topic else { continue }
            let facts = RowMenu.Facts(
                topic: topic, unread: feed.homeUnread > 0, marked: hasUnread(chats: [id]),
                away: outOfReach(topic) != nil, hostAway: unreachableWorker(topic) != nil, pinned: pins.pinned(agent: id), voice: listing.transcription,
                voiceMode: voiceModeOn,
                names: Dictionary(
                    topic.managers.compactMap { manager in listing.topics[manager].map { (manager, $0.title) } },
                    uniquingKeysWith: { first, _ in first }),
                pending: (interrupting.contains(id) ? [.interrupt] : []) + (restarting.contains(id) ? [.restart] : [])
                    + (teamUpdating.contains(id) ? [.teamUpdatesOn] : []) + (takingBack.contains(id) ? [.takeBack] : []),
                harnessHeadless: topic.headless || (topic.provider.flatMap { launchOptions?.canHeadless(on: topic.worker?.name, own: ownWorkerName, provider: $0) } ?? false),
                restartHeadless: listing.restartHeadless)
            guard menuFacts[id] != facts else { continue }
            menuFacts[id] = facts
            changed.append((feed, facts))
        }
        guard !changed.isEmpty else { return }
        // One crossing for every chat whose facts changed.
        let menus = Dictionary(
            chat.rowMenus(changed.map { $0.1.ask }).map { ($0.topic, $0) }, uniquingKeysWith: { first, _ in first })
        for (feed, facts) in changed {
            guard let id = feed.id, let kit = menus[id] else { continue }
            feed.show(RowMenu(kit))
            tickStop(id, since: facts.topic.stoppingMs)
        }
    }


    /// While a chat's agent is stopping, its row's Stop counts ("Stopping 0:07",
    /// then Force stop): filled from the kit's shapes each time its label
    /// changes, so no row asks the kit as it draws.
    private func tickStop(_ id: String, since stoppingMs: Int64?) {
        guard stopTicks[id]?.since != stoppingMs else { return }
        stopTicks.removeValue(forKey: id)?.task.cancel()
        guard let stoppingMs else { return }
        let task = Task.detached(priority: .utility) { [weak self] in
            while !Task.isCancelled {
                let control = Spans.stop(stoppingMs)
                let shown = StopShown(control)
                await self?.showStop(shown, for: id)
                guard let wait = control.redrawInMs else { return }
                try? await Task.sleep(for: .milliseconds(max(wait, 20)))
            }
        }
        stopTicks[id] = (stoppingMs, task)
    }

    private func showStop(_ shown: StopShown, for id: String) {
        guard let feed = feeds[id], feed.topic?.stoppingMs != nil, feed.menu.stop != shown else { return }
        var menu = feed.menu
        menu.stop = shown
        feed.show(menu)
    }

    /// An owner's change went out or was answered for some chats: their rows' marks.
    func busyChanged(_ before: Set<String>, _ after: Set<String>) {
        if before != after { refreshLooks(before.symmetricDifference(after)) }
    }


    /// Whether a chat of the home list or Notices can be marked read, for its menu.
    func findUnread() {
        let any = homeListing.topics.keys.contains { feeds[$0]?.homeMarkable == true }
            || notices.items.contains(where: \.unread)
        if hasHomeUnreadChats != any { hasHomeUnreadChats = any }
    }

    /// Counts the projects again, from the home list's chats and history's ended conversations.
    func summarize() {
        let layout = HomeGroups.byProject(homeListing, model: self)
        if layout != projectLayout { projectLayout = layout }
        let next = Dictionary(
            ProjectSummary.list(tree: layout.tree, history: history, held: Array(homeListing.topics.keys)).map { ($0.name, $0) },
            uniquingKeysWith: { first, _ in first })
        if next != summaries { summaries = next }
    }


    /// Places the declared agents again, in every project that declares some.
    func placeDeclared() {
        var next: [String: TreeSection] = [:]
        for project in Set(projectFiles.files.filter { !$0.agents.isEmpty }.map(\.project)) {
            let listed = listing.tree(starting: resumingTopics, project: project).sections.first { $0.title == project }
            next[project] = projectFiles.placing(listed, project: project, history: history)
        }
        if next != placed { placed = next }
    }

    /// Changes the state in place, as `body` does through the engine, and
    /// brings up to date only the feeds and listing of what it reports changed.
    /// `quiet`: the change may be none at all, as a reply's, which tells only
    /// those reading the whole state, and only when the engine says it changed.
    @discardableResult
    func change(quiet: Bool = false, _ body: (inout ChatState) -> Changes) -> Changes {
        var changes = Changes()
        if quiet {
            changes = body(&chat)
            if !changes.isEmpty { withMutation(keyPath: \.state) {} }
        } else {
            withMutation(keyPath: \.state) { changes = body(&chat) }
        }
        let settings = chat.personalHub != listing.personalHub || chat.transcription != listing.transcription
            || chat.transcriptionAway != listing.transcriptionAway || chat.admin != listing.admin
        // A working agent's tool calls change its chat every few seconds; the
        // listing leaves them out, so it stays unless something else changed.
        let stays = !changes.groups && !changes.list && !changes.pins && changes.chats.isEmpty && !settings && listing.holds(changes.topics, of: chat)
        project(changes, listing: !changes.topics.isEmpty || changes.groups || changes.list || changes.pins || !changes.chats.isEmpty || settings, stays: stays)
        return changes
    }

    /// Replaces the state, as a load or unpairing does, and checks everything.
    func replace(_ next: ChatState) {
        withMutation(keyPath: \.state) { chat = next }
        projectAll()
    }

    /// Brings every feed and the listing up to the state.
    func projectAll() {
        var all = Changes()
        all.topics = Set(chat.topics.keys)
        all.chats = Set(chat.messages.keys).union(feeds.keys)
        all.queues = true
        all.unplaced = true
        project(all, listing: true)
    }

    /// Whether a chat's agent takes Send now: its harness does, or it runs without a
    /// terminal, where what keeps it sends what waits.
    func deliversNow(_ topic: String) -> Bool {
        if chat.topics[topic]?.headless == true { return true }
        return (chat.topics[topic]?.provider ?? providerByTopic[topic]).map { harnesses.has($0, "delivers_now") } ?? false
    }

    /// Every chat's cards, as the harnesses or the agents' providers become known.
    func refreshCards() {
        for (key, feed) in feeds { feed.refreshCards(chat, deliversNow: deliversNow(key)) }
    }

    /// Brings the feeds and the listing up to what changed, setting only what
    /// differs, so only the views showing it redraw.
    private func project(_ changes: Changes, listing changed: Bool, stays: Bool = false) {
        // Every chat has its feed before a view asks, so asking never reads the state.
        for id in chat.topics.keys where feeds[id] == nil { feeds[id] = ChatFeed(topic: id, state: chat) }
        if feeds[ChatState.rootKey] == nil { feeds[ChatState.rootKey] = ChatFeed(topic: nil, state: chat) }
        let every = changes.queues
        var updated: [String] = []
        var marked = false
        for (key, feed) in feeds where every || changes.chats.contains(key) || changes.topics.contains(key) || key == ChatState.rootKey {
            let before = feed.homeMarkable
            feed.update(
                chat, messages: changes.chats.contains(key), home: !homeCovered || isViewing(feed.id),
                deliversNow: deliversNow(key))
            if feed.homeMarkable != before { marked = true }
            updated.append(key)
        }
        log.changed(messages: changes.chats, topics: changes.topics)
        if every || changes.chats.contains(ChatState.rootKey) {
            let own = chat.waitingCards()
            if own != ownCards { ownCards = own }
        }
        if every || changes.chats.contains(ChatState.rootKey) || changes.topics.contains(ChatState.rootKey) {
            let nextNotices = chat.notices()
            if nextNotices != notices {
                notices = nextNotices
                marked = true
            }
        }
        if every || !changes.topics.isEmpty {
            // A member that starts or ends its turn changes its managers' mark, at any depth.
            let working = chat.teamsAtWork
            updated += working.symmetricDifference(teamsAtWork)
            teamsAtWork = working
        }
        // Every screen's rows, a pushed project's too: their unread is the home list's (`homeUnread`).
        refreshLooks(updated)
        if !changes.topics.isEmpty || changes.groups || changes.list { covers = [:] }
        if changed {
            let next = stays ? listing : Listing(chat, list: heldList)
            if next != listing { show(next) } else if !stays { lateListing = nil }
            let many = Self.onWorkers(chat.topics.values)
            if many != onWorkers { onWorkers = many }
        }
        if marked { findUnread() }
        if changes.unplaced, unplaced != chat.unplaced { unplaced = chat.unplaced }
        if synced != !chat.epoch.isEmpty { synced = !chat.epoch.isEmpty }
        if chat.epoch != goneEpoch { refreshGone() }
        // A pushed list replaces the one shown; a read sets it directly.
        if changes.projectFiles { projectFiles = chat.projectFiles }
    }

    /// Reads the history held again shortly, once for a burst of chat changes.
    private func historySoon() {
        guard historyRereading == nil else { return }
        historyRereading = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(300))
            guard let self else { return }
            historyRereading = nil
            if link == .online { await refreshHistory() }
        }
    }

    /// Renders the newest messages of the chats most likely opened next in the
    /// background, so opening one finds them ready.
    func prerenderRecent(chats: Int = 8) {
        let recent = state.topics.values.sorted { state.activity($0) > state.activity($1) }.prefix(chats)
        var messages = chat.rows(nil, Prerender.options).shown
        for topic in recent { messages += chat.rows(topic.id, Prerender.options).shown }
        Prerender.soon(messages)
    }
}
