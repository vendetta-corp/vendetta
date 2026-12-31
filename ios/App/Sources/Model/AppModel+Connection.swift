import Foundation
import ShareQueue
import VendettaKit
import UIKit
import UserNotifications

extension AppModel {
    func forgetReach() {
        reach = [:]
    }

    /// iOS started the app with no window: it is away, not on screen, until a scene says otherwise.
    func launchedInBackground() {
        foreground = false
        presenceRenewal?.cancel()
        presenceRenewal = nil
        backgrounded = backgrounded ?? Date()
    }

    func start() {
        paths?.start { [weak self] path in self?.pathChanged(path) }
        // Rows fill spans of time and colours from the kit's tables as they draw: asked once, here.
        Spans.warm()
        ProjectColor.warm()
        // Sends the agent accepted while the app was away settle from the saved state.
        if !markSends.isEmpty { settleAcceptedMarks() }
        if !VendettaApp.testing {
            liveActivities.begin { [weak self, weak computers] in
                if let computers { computers.tokensChanged() } else { self?.sendLiveActivities() }
            }
        }
        guard session == nil, let credentials = keychain.load() else { return }
        connect(url: address(credentials), credentials: .token(credentials.token))
    }

    /// Whether this is a chosen computer other than the paired server.
    var away: Bool { chosen?.isPaired == false }

    /// Whether this is the computer on screen, not one connected behind it.
    var shown: Bool { computers.map { $0.model === self } ?? true }

    /// Where this device's token is taken: the chosen computer, else the paired server.
    func address(_ credentials: StoredCredentials) -> URL { away ? chosen?.url ?? credentials.server : credentials.server }

    /// Connects to the computer the owner chose, and stays with it.
    func hold(_ computer: Computer) {
        if session != nil { linkChanged(.idle) }
        (misses, wasOnline) = (0, false)
        chosen = computer
        session.map { session in Task { await session.stop() } }
        session = nil
        KnownHarnesses.current = harnesses
        badge = nil
        start()
    }

    /// Another computer is chosen: this one's link ends, with what is kept of it saved. Its messages wait here
    /// for when it is chosen again; a stop would come too late then, so it is not asked again.
    func leave() {
        left = left ?? Date()
        leaveCommand()
        endVoiceMode()
        endVoiceCall()
        speaker.stop()
        setForeground(false)
        // The share sheet offers no chat of the computer left; what it was given for one waits for that computer.
        if shown, let queue = computers?.shares() {
            computers?.keepShares(in: queue, for: self)
            try? queue.saveTargets(ShareTargets(master: nil, recent: [], projects: []))
        }
        linkChanged(.idle)
        clearMoving()
        for id in Array(requests.keys) { settle(id, .uncertain(Self.droppedReply)) }
        sendsOut.keys.forEach(letSleep)
        session.map { session in Task { await session.stop() } }
        session = nil
        pendingPush?.expiry.cancel()
        pendingPush = nil
        (toast, pushNotice, alertNotice) = (nil, nil, nil)
        flush()
    }

    /// Pairs with a link or code, whatever this device holds: a token the server
    /// refused, or none. Another server's pairing starts afresh; the same server's
    /// keeps this device's history, and its token serves again if the code is refused.
    func pair(_ link: PairingLink, deviceName: String) {
        if away, let computers { return computers.paired().pair(link, deviceName: deviceName) }
        if hasCredentials, server != link.url { unpair() }
        pairingError = nil
        session.map { session in Task { await session.stop() } }
        session = nil
        server = link.url
        connect(url: link.url, credentials: .pairing(code: link.code, deviceName: deviceName))
    }

    /// Whether a web link is to the paired server: at the address this device uses, or at the
    /// one the server says is its own. What a message says of a server never counts.
    func isOwn(_ url: URL) -> Bool {
        [server, webBase].contains { $0.map { PageLink.isTo($0, url) } == true }
    }

    static let endpointsKey = "endpoints"

    /// What the server says of its workers, as kept from the last run.
    private func endpoints(_ url: URL) -> KitEndpoints {
        let endpoints = KitEndpoints(server: url.absoluteString)
        if let saved = defaults.string(forKey: Self.endpointsKey) { _ = endpoints.load(json: saved) }
        return endpoints
    }

    func connect(url: URL, credentials: Credentials) {
        let endpoints = endpoints(url)
        self.endpoints = endpoints
        workerLinks = [:]
        pairedWorker = endpoints.pairedWorker()
        sessions += 1
        let run = sessions
        let session = Session(
            factory: factory, url: url, credentials: credentials,
            resume: { [weak self] in
                await MainActor.run { (self?.state.epoch ?? "", self?.state.seq ?? 0) }
            },
            endpoints: endpoints,
            onWorkers: { [weak self] in await self?.of(run) { $0.workersChanged(endpoints) } },
            liveDiffs: { Self.liveDiffsOn },
            onFrame: { [weak self] frame, text in await self?.take(frame, text: text, from: run) },
            onState: { [weak self] state in await self?.of(run) { $0.linkChanged(state) } })
        self.session = session
        Task { await session.start() }
    }

    /// What a session says once it was stopped or replaced comes too late: a welcome then would send again what waits
    /// for the next one.
    private func of(_ run: Int, _ hear: @MainActor (AppModel) -> Void) {
        if session != nil, run == sessions { hear(self) }
    }

    func take(_ frame: JSON, text: String?, from run: Int) {
        of(run) { $0.handle(frame, text: text) }
    }

    /// Tells this server the tokens it reaches this iPhone by, while another computer is on screen: over a connection
    /// of its own, so nothing that waits here is sent and no chat changes. True once the server has them.
    func report(_ push: (token: String, sandbox: Bool)?) async -> Bool {
        guard let credentials = keychain.load() else { return false }
        let (frames, feed) = AsyncStream.makeStream(of: JSON.self)
        let session = Session(
            factory: factory, url: credentials.server, credentials: .token(credentials.token),
            resume: { [weak self] in await MainActor.run { (self?.state.epoch ?? "", self?.state.seq ?? 0) } },
            onFrame: { frame, _ in feed.yield(frame) },
            onState: { if case .refused = $0 { feed.finish() } })
        await session.start()
        let limit = Task {
            try? await Task.sleep(for: .seconds(10))
            feed.finish()
        }
        defer {
            limit.cancel()
            Task { await session.stop() }
        }
        for await frame in frames {
            for event in frame["type"] == "events" ? frame["events"].array ?? [] : [frame] {
                switch event["type"].string {
                case "snapshot", "welcome":
                    if let push, await !session.send(Self.pushFrame(push), saysLost: true) { return false }
                    liveSupported = event["features"]["live_activities"].bool == true
                    if liveSupported {
                        guard await session.send(liveActivities.frame, saysLost: true) else { return false }
                    } else if push == nil {
                        return true
                    }
                case "push_registered" where !liveSupported: return true
                case "live_registered":
                    takeLiveRegistration(event)
                    return true
                default: break
                }
            }
        }
        return false
    }

    private func takeLiveRegistration(_ frame: JSON) {
        liveRegistration = (frame["start"].bool == true, frame["status"].bool != false)
    }

    static func pushFrame(_ push: (token: String, sandbox: Bool)) -> JSON {
        ["type": "push_token", "token": .string(push.token), "sandbox": .bool(push.sandbox), "bundle": .string(Bundle.main.bundleIdentifier ?? "")]
    }

    /// Reloads everything from the server, for a reply the app may have
    /// missed; local history stays. True once the full state arrived.
    func refreshAll() async -> Bool {
        guard let session else { return false }
        return await withCheckedContinuation { continuation in
            let first = refreshing.isEmpty
            refreshing.append(continuation)
            guard first else { return }
            refreshes += 1
            let refresh = refreshes
            Task { await session.resync() }
            Task { @MainActor [weak self] in
                try? await Task.sleep(nanoseconds: 10_000_000_000)
                guard let self, refresh == self.refreshes, !self.refreshing.isEmpty else { return }
                self.refreshing.forEach { $0.resume(returning: false) }
                self.refreshing = []
            }
        }
    }

    /// The network changed: when it came back or moved to other interfaces,
    /// replace the link at once with the backoff reset, instead of waiting
    /// out a backoff or a dead link's ping timeout.
    func pathChanged(_ next: NetworkPath) {
        defer { networkPath = next }
        guard next.reconnects(from: networkPath), let session else { return }
        Task { await session.reconnect() }
    }

    func reconnectNow() {
        guard let session else {
            start()
            return
        }
        Task { await session.nudge() }
    }

    func unpair() {
        if away, let computers { return computers.paired().unpair() }
        session.map { session in Task { await session.stop() } }
        session = nil
        dropUnanswered()
        clearMoving()
        moveUnsupported = false
        keychain.clear()
        persistence.clear()
        log.clear()
        blobs.clear()
        replace(ChatState())
        history = []
        historyEtag = nil
        historyError = nil
        historyLoaded = false
        tasks = nil
        schedules = nil
        colors = nil
        answered = [:]
        answerErrors = [:]
        uiSlots = []
        navPages = []
        leftPage = nil
        navKnown = false
        defaults.removeObject(forKey: NavPage.storageKey)
        uiPages = [:]
        uiOpen = [:]
        uiAsked = [:]
        endVoiceMode()
        speaker.stop()
        drafts = [:]
        draftAttached = [:]
        draftKept = [:]
        draftStore.clearAll()
        defaults.removeObject(forKey: Self.draftAttachedKey)
        collapsed = []
        markDrafts = [:]
        markSends = [:]
        defaults.removeObject(forKey: Self.markSendsKey)
        mediaGrants.clear()
        refreshGone()
        takeWorkers(.null)
        knownWorkerNames = [:]
        workerLinks = [:]
        workersAway = []
        pairedWorker = nil
        Posters.clear()
        videoCache.clear()
        subtitles.clear()
        MarkedFrames.clear()
        SoundPeaks.kept = [:]
        defaults.removeObject(forKey: Self.markDraftsKey)
        defaults.removeObject(forKey: Self.draftsKey)
        newAgentDraft = ""
        defaults.removeObject(forKey: Self.collapsedKey)
        defaults.removeObject(forKey: Self.endpointsKey)
        chosen = nil
        computers?.forget()
        server = nil
        hasCredentials = false
        link = .idle
        (misses, wasOnline) = (0, false)
        path = []
        stacks = [:]
        homeCovered = false
        selection = nil
        tab = startTab()
        UNUserNotificationCenter.current().setBadgeCount(0)
        sendsOut.keys.forEach(letSleep)
    }

    /// The coordinator's workers by name, each with whether it hears it; none off a coordinator.
    var fleetWorkerNames: [(name: String, linked: Bool)] {
        knownWorkerNames.map { (name: $0.value, linked: workerLinks[$0.key] ?? false) }.sorted { $0.name < $1.name }
    }

    /// Where a chat's agent runs: its worker, named as the coordinator names it, with the icon
    /// it is drawn with while the workers list has it, and its sandbox; nil off a coordinator
    /// for a host's own agent (#381).
    func place(of topic: Topic) -> AgentPlace? {
        let worker = topic.worker
        return AgentPlace(
            worker: worker.map { Self.displayName($0, names: knownWorkerNames) }, sandbox: topic.sandbox?.name,
            icon: worker.flatMap { listedWorkerIcon($0.id) })
    }

    /// The name of the host a chat's agent runs on; nil off a coordinator, where there is one.
    func hostName(_ topic: Topic) -> String? {
        topic.worker.map { Self.displayName($0, names: knownWorkerNames) }
    }

    /// The OS of the host a chat's agent runs on, as people name it; nil while the workers list lacks it.
    func hostSystem(_ topic: Topic) -> String? {
        guard let worker = topic.worker, let os = workers.first(where: { $0.id == worker.id })?.os, !os.isEmpty else { return nil }
        return osName(os: os)
    }

    /// The kind of run that host is; nil for any other.
    func runKind(_ topic: Topic) -> WireRunKind? {
        topic.worker.flatMap { worker in workers.first { $0.id == worker.id }?.run }
    }

    /// A chat's sandbox's state in a word; nil until the server says one, as while the sandbox is made.
    func sandboxState(_ topic: Topic) -> String? { topic.sandbox.map { $0.stateLabel ?? "running" } }

    /// The icon that host is drawn with.
    func hostIcon(_ topic: Topic) -> String? { topic.worker.flatMap { listedWorkerIcon($0.id) } }

    /// A worker's name as a person reads it: never its id, which a server names a worker
    /// by when it has no name for it yet; the coordinator's list's name, else none known.
    static func displayName(_ worker: WireTopicWorker, names: [String: String]) -> String {
        if worker.name != worker.id && !worker.name.isEmpty { return worker.name }
        return names[worker.id] ?? "another host"
    }

    /// Whether the chats run on more than one worker, one naming none counting as one.
    static func onWorkers(_ topics: some Sequence<Topic>) -> Bool {
        var workers = Set<String>()
        for topic in topics {
            workers.insert(topic.worker?.id ?? "")
            if workers.count > 1 { return true }
        }
        return false
    }

    /// Why a chat's agent hears nothing from here; none in reach. As its shown state (`headState`): an ended
    /// one runs nowhere, so its sandbox down says nothing of it, and a message starts it again.
    func outOfReach(_ topic: Topic?) -> OutOfReach? {
        guard let topic else { return nil }
        if let host = unreachableWorker(topic) { return .host(host) }
        if let note = topic.access.composerNote { return .share(note: note) }
        if let sandbox = topic.sandbox, sandbox.stateLabel != nil, shownState(topic) != .exited {
            return .sandbox(name: sandbox.name)
        }
        return nil
    }

    /// The worker a chat's agent runs on while it is out of reach (`workerUnreachable`).
    func unreachableWorker(_ topic: Topic?) -> WireTopicWorker? {
        // Read so a view redraws as the pairing turns out a worker's, or the worker drops off.
        _ = pairedWorker
        guard let topic, let worker = topic.worker else { return nil }
        _ = workerLinks[worker.id]
        _ = workersAway
        let unreachable = reach[worker.id] ?? {
            let unreachable = endpoints?.workerUnreachable(worker: worker.id) == true
            reach[worker.id] = unreachable
            return unreachable
        }()
        guard unreachable else { return nil }
        return WireTopicWorker(id: worker.id, name: Self.displayName(worker, names: knownWorkerNames))
    }

    /// The hosts out of reach, by ID: the kit's cards leave out what their agents ask.
    var hostsAway: [String] {
        Set(state.topics.values.compactMap { unreachableWorker($0)?.id }).sorted()
    }

    /// The note in the composer's place of a chat out of reach.
    func note(_ gone: OutOfReach) -> String {
        switch gone {
        case .host(let worker): unreachableNote(worker.name)
        case .share(let note): note
        case .sandbox(let name): sandboxDownNote(name: name)
        }
    }

    /// The note in a read-only chat's composer's place, naming its worker and the one with no
    /// link to the coordinator.
    func unreachableNote(_ name: String) -> String {
        _ = pairedWorker
        _ = workerLinks
        return endpoints?.unreachableNote(name: name) ?? workerUnreachableNote(name: name, cutOff: nil)
    }

    /// The icon `worker` is drawn with (the kit's `workerIcon`): the owner's pick, else by its OS.
    func workerIcon(_ worker: String) -> String {
        let listed = workers.first { $0.id == worker }
        return VendettaKit.workerIcon(os: listed?.os ?? "", icon: listed?.icon)
    }

    /// The icon a chat's place draws for `worker` in its name's place: the owner's pick, else
    /// its OS's; nil for a worker the workers list lacks, whose name shows instead.
    func listedWorkerIcon(_ worker: String) -> String? {
        workers.first { $0.id == worker }.map { VendettaKit.workerIcon(os: $0.os ?? "", icon: $0.icon) }
    }

    static let workersKey = "workerList"

    static func savedWorkers(_ defaults: UserDefaults = .standard) -> [WireWorkerAddress] {
        guard let data = defaults.object(forKey: workersKey) as? Data else { return [] }
        return (try? JSONDecoder().decode([WireWorkerAddress].self, from: data)) ?? []
    }

    /// A snapshot's, welcome's, or `workers` event's list; none or an empty one is no fleet.
    func takeWorkers(_ value: JSON) {
        let listed = (try? value.decode([WireWorkerAddress].self)) ?? []
        guard listed != workers else { return }
        workers = listed
        if listed.isEmpty {
            defaults.removeObject(forKey: Self.workersKey)
        } else {
            defaults.set(try? JSONEncoder().encode(listed), forKey: Self.workersKey)
        }
        // One came, went, or dropped off.
        log.refresh()
    }

    func workerNames(_ topics: [Topic]) -> [String] {
        workerMarks(topics).map(\.name)
    }

    /// The workers a project's chats run on, in name order, each with the icon its mark draws
    /// (`listedWorkerIcon`); none off a fleet.
    func workerMarks(_ topics: [Topic]) -> [ShownWorker] {
        guard onWorkers else { return [] }
        var seen: [String: String?] = [:]
        for topic in topics {
            guard let worker = topic.worker else { continue }
            let name = Self.displayName(worker, names: knownWorkerNames)
            if seen.index(forKey: name) == nil { seen[name] = .some(listedWorkerIcon(worker.id)) }
        }
        return seen.map { ShownWorker(name: $0.key, icon: $0.value) }.sorted { $0.name < $1.name }
    }

    /// The server said something of its workers, or a connection to it was answered or failed.
    private func workersChanged(_ endpoints: KitEndpoints) {
        forgetReach()
        defaults.set(endpoints.save(), forKey: Self.endpointsKey)
        let away = Set(workers.map(\.id).filter { endpoints.workerUnreachable(worker: $0) })
        if away != workersAway { workersAway = away }
        sendWaiting()
    }

    private func linkChanged(_ state: LinkState) {
        // A wait counts down through many states: it is one try missed.
        if case .waiting = state { if case .waiting = link {} else { misses += 1 } }
        link = state
        switch state {
        // One that was online may only have blinked.
        case .waiting: if misses > (wasOnline ? 1 : 0) { missed = "" }
        case .refused(_, let message): missed = message
        case .online: (missed, misses, wasOnline) = (nil, 0, true)
        case .idle: missed = nil
        case .connecting: break
        }
        if state != .online {
            offersKnown = false
            // Sends the old connection carried will hear nothing more: each goes again on the
            // next, under its ID. A link that changes and leaves nothing unconfirmed redraws no
            // view. One still uploading goes on with the next link; one not written yet ends as it
            // finds no link, and waits (`sendOwned`).
            var unconfirmed: [String] = []
            change { state in
                let unwritten = writes.keys.filter { state.ago(clientId: $0) == nil }
                let failed = state.failingUnconfirmed(except: (unwritten + uploadTasks.keys).sorted())
                unconfirmed = failed.clients
                return failed.changes
            }
            if !unconfirmed.isEmpty {
                unconfirmed.forEach(letSleep)
                updateBadge()
                scheduleSave()
            }
            // A dropped connection ended the call on the server.
            voiceCall?.dropped()
            // Replies to fetches on the old connection will not arrive.
            for id in Array(blobWaiters.keys) { failFetch(id) }
            failMedia()
            failUploads()
            for id in Array(requests.keys) {
                if unansweredRequests[id]?.resent == false {
                    unansweredRequests[id]?.due = true
                    continue
                }
                settle(id, .uncertain(Self.droppedReply))
            }
            for id in Array(sendWaiters.keys) where !self.state.keeps(clientId: id) {
                settleSend(id, .uncertain(Self.sendDropped))
            }
        }
        log.linkChanged()
        switch state {
        case .online:
            onlineCount += 1
            commandLists = [:]
            sendPresence()
            if foreground { startPresenceRenewal() }
            // A dropped connection took this phone out of command mode.
            if command != nil { sendCommandFrame() }
            takeShares()
            if let pushToken { send(Self.pushFrame(pushToken)) }
            sendLiveActivities()
            if shown { computers?.report() }
        case .refused(let code, let message):
            let saved = hasCredentials ? keychain.load() : nil
            // Refused by a chosen computer, the pairing stays: it says so, and never goes back by itself.
            let refusal = linkRefusal(code: code, saved: (away ? server : saved?.server)?.absoluteString, tried: server?.absoluteString ?? "")
            if refusal == .savedToken, let saved {
                // A refused code leaves this device's pairing as it was.
                toast = Toast(text: message, isError: true)
                connect(url: saved.server, credentials: .token(saved.token))
            } else if refusal != .say {
                pairingError = message
                session = nil
            } else if toast?.isError != true {
                // The banner keeps saying it; a refused code's toast stays.
                toast = Toast(text: message, isError: true)
            }
        default:
            break
        }
    }

    private func handle(_ frame: JSON, text: String? = nil) {
        // A batch's events are applied in one pass, so views redraw once.
        let events = frame["type"] == "events" ? frame["events"].array ?? [] : [frame]
        // Plugin UI frames carry no chat state; the engine never sees them.
        if events.count == 1, takeUi(frame) || takePageState(frame) { return }
        for event in events {
            if takeUi(event) || takePageState(event) { continue }
            receiveUploadStatus(event)
            observeInspection(event)
            takeVoice(event)
            if event["type"] == "log" { log.told(event["worker"].string) }
            if let (request, grant) = MediaGrant.parse(event, endpoint: server) { settleMedia(request, grant) }
        }
        if frame["type"] == "reply_text" {
            let applied = chat.applying(frame, text: text)
            if !applied.changes.chats.isEmpty { log.changed(written: applied.changes.chats) }
            return
        }
        // Applied in place; only what the engine says changed redraws, so a
        // frame that changes nothing redraws no view.
        let (epoch, seq) = (chat.epoch, chat.seq)
        let closed = chat.topics.values.filter { $0.takesNothing }.map(\.id)
        let groups = chat.topics.values.filter { $0.groupChat != nil }.map(\.id)
        // A snapshot, a resumed connection's welcome, and a harnesses event each
        // list the harnesses, whose efforts and live changes the launch choices
        // take, and whose names the frame's secret cards say: known before it applies.
        var reworded = false
        if let latest = events.last(where: { ["snapshot", "welcome", "harnesses"].contains($0["type"].string ?? "") }) {
            let listed = VendettaKit.harnesses(latest["harnesses"])
            if listed != harnesses {
                let before = harnesses
                harnesses = listed
                KnownHarnesses.current = listed
                refreshCards()
                launchOptions = launchOptions?.with(harnesses: harnesses)
                // One that only now runs says what it starts with.
                if latest["type"] == "harnesses", launchOptions?.missesDefaults(before: before, own: ownWorkerName) == true {
                    Task { await refreshLaunchOptions() }
                }
                reworded = true
                warmRows()
            }
            logos.list(harnesses)
        }
        var effects: [Effect] = []
        // Replies to requests pass through the engine, all but older messages unchanged:
        // a read the app keeps apart, such as project files, redraws no view of the state.
        let replies = events.allSatisfy { $0["type"].string?.hasSuffix("_result") == true }
        let named = events.contains { $0["type"] == "snapshot" } ? draftNames() : [:]
        let changes = change(quiet: replies) { state in
            let applied = state.applying(frame, text: text)
            effects = applied.effects
            return applied.changes
        }
        moveDrafts(named)
        // A deleted group's id makes none again.
        if groups.contains(where: { chat.topics[$0] == nil }) { groupIds = GroupIds() }
        // Cards already held, read back or from before, name the new harnesses too.
        if reworded { change { $0.rewordSecrets() } }
        if events.contains(where: { $0["type"] == "snapshot" }) || !changes.topics.isEmpty { openPendingPush() }
        let deleted = Set(events.compactMap { $0["type"] == "topic_deleted" ? $0["topic"].string : nil })
        for id in deleted { clearMoving(topic: id) }
        if !deleted.isEmpty { pruneMarkDrafts(deleted: deleted) }
        // Read here or anywhere, or answered: those notifications are done.
        cleared.note(events)
        let clears = events.compactMap { event -> DeliveredNotices.Clear? in
            switch event["type"].string {
            case "read": DeliveredNotices.Clear(topic: event["topic"].string, upto: event["upto"].string)
            case "buttons_cleared": DeliveredNotices.Clear(topic: event["topic"].string, message: event["id"].string)
            default: nil
            }
        }
        if !clears.isEmpty, !VendettaApp.testing { DeliveredNotices.remove(clears) { [away, id = chosen?.id] in !away || $0 == id } }
        if let registered = events.last(where: { $0["type"] == "live_registered" }) {
            takeLiveRegistration(registered)
        }
        var workerCameBack = false
        if let latest = events.last(where: { ["snapshot", "welcome", "workers"].contains($0["type"].string ?? "") }) {
            // An empty list keeps the links and names known, as the session's endpoints do.
            let listed = Session.workers(latest["workers"])
            let links = Dictionary(listed.map { ($0.id, $0.linked) }, uniquingKeysWith: { a, _ in a })
            if !links.isEmpty, links != workerLinks {
                workerCameBack = links.contains { id, linked in linked && workerLinks[id] != true }
                workerLinks = links
            }
            for worker in listed where worker.name != worker.id { knownWorkerNames[worker.id] = worker.name }
            takeWorkers(latest["workers"])
            if !away, endpoints?.pairedWorker() == nil { computers?.remember(workers) }
        }
        // The session told the endpoints first: a server naming `self_worker` is a worker's pairing.
        if let latest = events.last(where: { ["snapshot", "welcome"].contains($0["type"].string ?? "") }) {
            webBase = latest["web_base"].string.flatMap(URL.init(string:))
            let paired = endpoints?.pairedWorker()
            // A worker that names no `self_worker` any more left its coordinator: its fleet goes.
            if pairedWorker != nil, paired == nil { takeWorkers(.null) }
            if paired != pairedWorker { pairedWorker = paired }
        }
        // A snapshot, a resumed connection's welcome, and a features event each
        // say whether the server takes the `live` frame.
        if let latest = events.last(where: { ["snapshot", "welcome", "features"].contains($0["type"].string ?? "") }) {
            voiceConversation = latest["features"]["voice_conversation"].bool == true
            workerOutdated = latest["features"]["worker_outdated"].bool == true
            let supported = latest["features"]["live_activities"].bool == true
            let turnedOn = supported && !liveSupported
            liveSupported = supported
            if turnedOn { ensureLiveStatus() }
            sendLiveActivities()
            log.syncLiveText()
            offersKnown = true
            runAsked()
        }
        if opening != nil && !changes.topics.isEmpty { openCreated() }
        // A chat back in the list, whose agent is ready now, or whose group is within reach again brings its messages
        // that waited for it.
        if changes.unplaced || closed.contains(where: { chat.topics[$0]?.takesNothing != true }) { sendWaiting() }
        // What failed while a worker restarted or the relay moved stays failed until a reconnect (or a new blob ID).
        if events.contains(where: { $0["type"] == "snapshot" || $0["type"] == "welcome" }) {
            moveUnsupported = false
        }
        if events.contains(where: { $0["type"] == "welcome" }) {
            offerFetchesAgain()
        }
        if !markSends.isEmpty, !changes.isEmpty { settleAcceptedMarks() }
        if !uploadSends.isEmpty, !changes.isEmpty { settleAcceptedUploads() }
        if !heldSends.isEmpty, !changes.isEmpty { settleHeldSends() }
        for event in events {
            guard event["type"] == "message", event["message"]["from"] == "owner",
                let client = event["message"]["client_id"].string,
                let sent = event["message"]["blobs"].array, !sent.isEmpty
            else { continue }
            // Our own uploads are cached under their server IDs without a
            // download. The copies kept under the client ID stay until
            // it is seen to have arrived, so one a restart lost goes again. A voice
            // note stays kept until Vendetta accepts it, so Send again finds it.
            let voice = event["message"]["kind"] == "voice"
            let topic = event["message"]["topic"].string
            let uploads = localUploads.removeValue(forKey: client)
            for (index, blob) in sent.enumerated() {
                guard let id = blob["id"].string else { continue }
                let local = "local-\(client)-\(index)"
                if id.hasPrefix("m-") || (uploads?.indices.contains(index) == true && uploads?[index].uploads == true) {
                    // An uploaded file: this device's copy becomes the blob's, never downloaded.
                    let message = state.sent(clientId: client, in: topic)
                    if let message, let named = message.blobs.first(where: { $0.id == id }) {
                        adoptUploaded(local, as: named, video: named.isVideo && message.kind != .document)
                    }
                } else if let uploads, uploads.indices.contains(index) {
                    blobs.store(id: id, data: uploads[index].data, mime: uploads[index].mime, keep: voice)
                } else if !blobs.has(id), let url = blobs.url(local), let data = try? Data(contentsOf: url) {
                    blobs.store(id: id, data: data, mime: blob["mime"].string ?? "application/octet-stream", keep: voice)
                }
            }
            hold(client, topic: topic, count: sent.count)
            if voice { keepVoiceNotesBounded() }
        }
        // Voice notes Vendetta accepted or transcribed need not be kept.
        for id in KeptVoice.settled(by: events, in: state) { blobs.unkeep(id) }
        for effect in effects {
            switch effect {
            case .paired(let device, let token):
                if let server {
                    keychain.save(.init(server: server, token: token, device: device))
                    hasCredentials = true
                    computers?.pairedAnew()
                    if computers == nil { pairedAnew() }
                }
            case .rejected(let code, let message):
                if code != "unauthorized" && code != "pairing" { toast = Toast(text: message, isError: true) }
            case .toast(let text, let warning):
                toast = Toast(text: text, isWarning: warning)
            case .sendFailed(let client, let message):
                keep(client)
                toast = Toast(text: message, isError: true)
                Haptics.error()
                letSleep(client)
                settleSend(client, .failed(message))
            case .sent(let client, let id):
                letSleep(client)
                settleSend(client, .accepted(id))
            case .sendAgain(let topic, let afterMs):
                sendAgain(topic, afterMs: afterMs)
            case .alerted(let message):
                // A new alert, or a timer's edit as it rings.
                if let sound = message.liveAlert(at: Date()) { announce(message, sound) }
            case .incoming(let message):
                lastIncoming = message
                // A finished turn's responses and reply, ready before the chat opens.
                Prerender.soon(chat.rows(message.topic, Prerender.options).shown)
                if isViewing(message.topic) {
                    markRead(message.topic)
                }
            case .blob(let id, let mime, let data, _):
                let url = blobs.store(id: id, data: data, mime: mime)
                unfetched.fetched(id: id)
                fetchLater.removeValue(forKey: id)?.cancel()
                blobWaiters.removeValue(forKey: id)?.forEach { $0.resume(returning: url) }
            case .tasks(let list):
                tasks = list
                tasksLoading = false
            case .requestFailed(let request, let message):
                if request == "fetch" {
                    // The server no longer holds this attachment.
                    for (id, waiters) in blobWaiters where !blobs.has(id) {
                        waiters.forEach { $0.resume(returning: nil) }
                        blobWaiters[id] = nil
                    }
                } else if request == "tasks" {
                    tasksLoading = false
                    tasks = TaskList(available: false, message: message)
                } else {
                    toast = Toast(text: message, isError: true)
                }
            case .result(let result) where result.request.hasPrefix(Self.fetchPrefix):
                // The server no longer holds this attachment.
                failFetch(String(result.request.dropFirst(Self.fetchPrefix.count)))
            case .result(let result):
                if let refusal = result.refusal { refusals[result.request] = refusal }
                if result.busy { busyRefused.insert(result.request) }
                let message = result.message ?? "Request failed"
                settle(
                    result.request,
                    result.ok ? .done(result.value) : result.uncertain ? .uncertain(message) : .failed(message))
            case .narrationPart(let request, _, let data, let length):
                narrations[request]?(data, length)
            case .connected:
                // What the last connection carried unanswered goes again, under its own ID.
                if shown { left = nil }
                sendWaiting()
                askAgain()
                // Changes made while away are not replayed: a new connection,
                // with a snapshot or only the missed events, asks again.
                Task { await refreshProjectFiles() }
                reopenUiPages()
                rewatchPages()
                // Launch options tell which computers and harnesses support headless switching, and stay fresh across reconnects.
                Task { await refreshLaunchOptions() }
            case .resynced:
                refreshing.forEach { $0.resume(returning: true) }
                refreshing = []
                prerenderRecent()
            case .unshared(let topic, let project, let by):
                // Its chat is gone: never left open with a composer that would send elsewhere.
                if wide, selection == .topic(topic) { selection = nil }
                path.removeAll { $0 == .topic(topic) }
                // One notice for a project's chats going together.
                let text = "\(by) no longer shares \(project) with you"
                if toast?.text != text { toast = Toast(text: text, isWarning: true) }
            case .projectsChanged:
                // Only once read: a screen that offers projects reads them when it opens.
                if projectsLoaded { Task { await refreshProjects() } }
            case .pushRegistered:
                break
            case .getMessage(let topic, let id):
                // Its `message_copy` answers on this connection; a new one replays what was missed.
                send(["type": "get_message", "topic": topic.map(JSON.string) ?? .null, "id": .string(id)])
            case .older(let topic, let before):
                askOlder(topic, before: before)
            }
        }
        // Runs when a previously offline worker comes back online, unless `.connected`
        // already refreshed launch options in this same batch.
        if workerCameBack, !effects.contains(where: { if case .connected = $0 { return true }; return false }) {
            Task { await refreshLaunchOptions() }
        }
        // Sends a restart lost go again on this connection.
        if events.contains(where: { $0["type"] == "lost" }) {
            keepCancelled(events)
            sendWaiting()
        }
        // Voice mode reads the chat as this frame left it.
        voiceMode?.update()
        command?.update(topics: !changes.topics.isEmpty || changes.list)
        guard !changes.isEmpty || chat.seq != seq else { return }
        updateBadge()
        scheduleSave()
    }

    /// The longest a change waits to be saved while others keep coming, in seconds. The server sends again what was
    /// not saved, so it is as long as the disk is spared (PERFORMANCE.md).
    nonisolated(unsafe) static var saveLimit = 60.0

    /// Saves what the server sent once it pauses, or `saveLimit` after the first change not saved yet.
    /// The owner's own messages are on disk before (`keep`): the server can't send those again.
    func scheduleSave() {
        let now = ProcessInfo.processInfo.systemUptime
        let first = unsavedSince ?? now
        guard now - first < Self.saveLimit else { return save() }
        unsavedSince = first
        saveTask?.cancel()
        saveTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(min(0.8, first + Self.saveLimit - now)))
            guard !Task.isCancelled else { return }
            self?.save()
        }
    }

    /// Has one of the owner's messages, as it is now or as gone, on disk before this returns, so before the screen
    /// shows it: the app can end any time after. With `draft`, the chat's draft it was goes in the same step.
    func keep(_ client: String, draft topic: String?? = nil) {
        var left: StatePersistence.LeftDraft?
        if let topic {
            let key = ChatState.key(topic)
            left = .init(chat: key, text: drafts[key] ?? "", files: draftAttached[key] ?? 0)
        }
        guard persistence.keep(client, message: chat.savedSend(client), draft: left), let topic else { return }
        setDraft("", for: topic)
        setDraftAttachments([], for: topic)
    }

    /// Saves the chats now, in the background.
    private func save() {
        saveTask?.cancel()
        unsavedSince = nil
        persistence.save(chat.reading)
    }

    func flush() {
        saveTask?.cancel()
        unsavedSince = nil
        persistence.saveNow(chat.reading)
        log.saveNow()
    }

    /// Frames go out in the order they are sent, all at one priority so none passes another on its way to the session.
    /// `saysLost`: false also when its link ended before it was written, for what nothing sends again.
    @discardableResult
    func send(_ frame: JSON, saysLost: Bool = false) -> Task<Bool, Never> {
        let session = session
        return Task(priority: .userInitiated) { await session?.send(frame, saysLost: saysLost) ?? false }
    }

    /// Sends a message the owner wrote, checking a silent link first, once its chat's one before was written.
    /// Offline, it waits for its server (`AppModel+Waiting`). Once written it is kept, and goes
    /// again at each connection, until it is seen to have arrived.
    func sendOwned(_ frame: JSON, clientId: String) {
        let session = session
        let topic = frame["topic"].string
        let before = lastWrite[topic]
        let write = Task(priority: .userInitiated) { [weak self] in
            await before?.value
            if let self, waits(clientId, files: false) {
                writes[clientId] = nil
                letSleep(clientId)
                return sendWaiting()
            }
            var aged = frame
            if let ago = self?.state.ago(clientId: clientId), case .object(var fields) = frame {
                fields["ago_ms"] = .number(Double(ago))
                aged = .object(fields)
            }
            let delivery =
                await session?.sendChecked(aged) { [weak self] in await self?.went(clientId, frame) } ?? .notSent
            guard let self else { return }
            writes[clientId] = nil
            // Its connection is gone: it goes on the next, which may have come before this one was given up.
            guard delivery != .written else { return }
            if waitForServer(clientId) { return sendWaiting() }
            failLocal(clientId: clientId, message: "Offline. Not sent.")
        }
        (writes[clientId], lastWrite[topic]) = (write, write)
    }

    /// Notes that a send is written to the server; a page's, which did not wait, is kept from here on.
    private func went(_ clientId: String, _ frame: JSON) {
        change(quiet: true) { state in
            var changes = state.keeps(clientId: clientId) ? Changes() : state.keepSend(clientId: clientId, frame: frame)
            changes.formUnion(state.wentTo(clientId: clientId))
            return changes
        }
        keep(clientId)
        scheduleSave()
    }

    /// Nothing on its way to the server paired until now goes to the next one.
    private func dropUnanswered() {
        for client in Array(uploadTasks.keys) { stopUploading(client) }
        for id in Array(unansweredRequests.keys) { settle(id, .uncertain(Self.droppedReply)) }
        for id in Array(sendWaiters.keys) { settleSend(id, .uncertain(Self.sendDropped)) }
    }

    /// Asks once more, under the same IDs, for the stops and interrupts the last connection
    /// carried and never heard answered.
    private func askAgain() {
        // Connected behind another computer for a moment only: what waits here waits for this one to be chosen.
        guard shown else { return }
        for (id, entry) in unansweredRequests where entry.due {
            unansweredRequests[id]?.due = false
            unansweredRequests[id]?.resent = true
            let sent = send(entry.frame)
            Task { [weak self] in
                if await sent.value == false { self?.settle(id, .uncertain(Self.droppedReply)) }
            }
        }
    }

    static let droppedReply = words.dropped

    // MARK: Sending

}

/// What keeps a chat's agent from hearing an answer given here: its host, the share, or its sandbox.
enum OutOfReach: Equatable {
    case host(WireTopicWorker)
    case share(note: String)
    case sandbox(name: String)

    var host: WireTopicWorker? {
        if case .host(let worker) = self { worker } else { nil }
    }
}
