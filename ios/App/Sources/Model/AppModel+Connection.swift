import Foundation
import ShareQueue
import VendettaKit
import UIKit
import UserNotifications

extension AppModel {
    func forgetReach() {
        directWorker = nil
        reach = [:]
    }

    /// The worker serving directly, as the endpoints say.
    var directId: String? {
        if let known = directWorker { return known }
        let id = endpoints?.direct()?.id
        directWorker = .some(id)
        return id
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
        // Direct to a worker until now, the chats and drafts have its ids: they move over as when it answers again.
        if direct != nil { carry.switched(from: EndpointCarry.topics(state.topics.values)) }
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

    static let endpointsKey = "endpoints"

    /// A pairing's endpoints, with the coordinator's workers kept from the last run.
    private func endpoints(_ url: URL) -> KitEndpoints {
        var fallback: Int64 = 10_000
        var retry: Int64 = 30_000
        #if DEBUG
            let environment = ProcessInfo.processInfo.environment
            fallback = environment["VENDETTA_TEST_FALLBACK_MS"].flatMap(Int64.init) ?? fallback
            retry = environment["VENDETTA_TEST_RETRY_MS"].flatMap(Int64.init) ?? retry
        #endif
        // Chosen by the owner, it is never left by itself.
        if chosen != nil { fallback = .max / 4 }
        let endpoints = KitEndpoints(coordinator: url.absoluteString, fallbackMs: fallback, retryMs: retry)
        if let saved = defaults.string(forKey: Self.endpointsKey) { _ = endpoints.load(json: saved) }
        return endpoints
    }

    func connect(url: URL, credentials: Credentials) {
        let endpoints = endpoints(url)
        self.endpoints = endpoints
        direct = nil
        workerLinks = [:]
        pairedWorker = endpoints.pairedWorker()
        sessions += 1
        let run = sessions
        let session = Session(
            factory: factory, url: url, credentials: credentials,
            resume: { [weak self] in
                await MainActor.run { (self?.state.epoch ?? "", self?.state.seq ?? 0) }
            },
            known: { [weak self] in
                // The state is taken on the main actor and its keys listed away from it.
                let state = await MainActor.run { self?.chat.reading }
                return state?.knownKeys() ?? []
            },
            endpoints: endpoints,
            onEndpoint: { [weak self] worker in await self?.of(run) { $0.endpointChanged(worker, endpoints) } },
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
            known: { [weak self] in
                let state = await MainActor.run { self?.chat.reading }
                return state?.knownKeys() ?? []
            },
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
        defaults.removeObject(forKey: Self.collapsedKey)
        defaults.removeObject(forKey: Self.endpointsKey)
        direct = nil
        chosen = nil
        computers?.forget()
        server = nil
        hasCredentials = false
        link = .idle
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
        let worker = namedWorker(topic)
        return AgentPlace(
            worker: worker.map { Self.displayName($0, names: knownWorkerNames) }, sandbox: topic.sandbox?.name,
            icon: worker.flatMap { listedWorkerIcon($0.id) })
    }

    /// The worker a chat names. Off a fleet only the chat itself says one: no endpoint lookup for each row's draw.
    private func namedWorker(_ topic: Topic) -> WireTopicWorker? {
        topic.worker ?? (onWorkers ? worker(of: topic) : nil)
    }

    /// The name of the host a chat's agent runs on; nil off a coordinator, where there is one.
    func hostName(_ topic: Topic) -> String? {
        namedWorker(topic).map { Self.displayName($0, names: knownWorkerNames) }
    }

    /// The OS of the host a chat's agent runs on, as people name it; nil while the workers list lacks it.
    func hostSystem(_ topic: Topic) -> String? {
        guard let worker = namedWorker(topic), let os = workers.first(where: { $0.id == worker.id })?.os, !os.isEmpty else { return nil }
        return osName(os: os)
    }

    /// The kind of run that host is; nil for any other.
    func runKind(_ topic: Topic) -> WireRunKind? {
        namedWorker(topic).flatMap { worker in workers.first { $0.id == worker.id }?.run }
    }

    /// Whether a chat names the worker its place says, not another its start will run on: that one's agents are not known.
    func names(_ host: PlacePart, _ topic: Topic) -> Bool { topic.start == nil || hostName(topic) == host.text }

    /// A chat's sandbox's state in a word; nil until the server says one, as while the sandbox is made.
    func sandboxState(_ topic: Topic) -> String? { topic.sandbox.map { $0.stateLabel ?? "running" } }

    /// The icon that host is drawn with.
    func hostIcon(_ topic: Topic) -> String? { namedWorker(topic).flatMap { listedWorkerIcon($0.id) } }

    /// A worker's name as a person reads it: never its id, which a server names a worker
    /// by when it has no name for it yet; the coordinator's list's name, else none known.
    static func displayName(_ worker: WireTopicWorker, names: [String: String]) -> String {
        if worker.name != worker.id && !worker.name.isEmpty { return worker.name }
        return names[worker.id] ?? "another host"
    }

    /// Whether the chats run on more than one worker, one naming none counting as one.
    static func onWorkers(_ topics: some Sequence<Topic>, worker: (Topic) -> WireTopicWorker? = \.worker) -> Bool {
        var workers = Set<String>()
        for topic in topics {
            workers.insert(worker(topic)?.id ?? "")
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
        // Read so a view redraws as the app goes direct, the pairing turns out a worker's, or the worker drops off.
        _ = direct
        _ = pairedWorker
        guard let topic, let worker = worker(of: topic) else { return nil }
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
        _ = direct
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
            guard let worker = worker(of: topic) else { continue }
            let name = Self.displayName(worker, names: knownWorkerNames)
            if seen.index(forKey: name) == nil { seen[name] = .some(listedWorkerIcon(worker.id)) }
        }
        return seen.map { ShownWorker(name: $0.key, icon: $0.value) }.sorted { $0.name < $1.name }
    }

    static let fleetWorkersKey = "fleetWorkers"

    static func savedFleetWorkers(_ defaults: UserDefaults = .standard) -> [String: WireTopicWorker] {
        let saved = defaults.dictionary(forKey: fleetWorkersKey) as? [String: [String]] ?? [:]
        return saved.compactMapValues { pair in pair.count == 2 ? WireTopicWorker(id: pair[0], name: pair[1]) : nil }
    }

    /// On the coordinator: each chat's worker, kept for when the app is direct to one.
    func rememberFleetWorkers(_ topics: some Sequence<Topic>) {
        var next = fleetWorkers
        for topic in topics {
            if let key = topic.fleetKey, let worker = topic.worker { next[key] = worker }
        }
        guard next != fleetWorkers else { return }
        fleetWorkers = next
        defaults.set(next.mapValues { [$0.id, $0.name] }, forKey: Self.fleetWorkersKey)
    }

    /// The worker `topic` runs on: as its endpoint names it, else, direct to a worker,
    /// the other worker the coordinator named it by (never the direct one, whose own it is).
    func worker(of topic: Topic) -> WireTopicWorker? {
        Self.worker(of: topic, direct: directId, fleet: fleetWorkers)
    }

    static func worker(of topic: Topic, direct: String?, fleet: [String: WireTopicWorker]) -> WireTopicWorker? {
        if let worker = topic.worker { return worker }
        guard let direct, let key = topic.fleetKey, let worker = fleet[key], worker.id != direct else { return nil }
        return worker
    }

    private func endpointChanged(_ worker: KitWorker?, _ endpoints: KitEndpoints) {
        forgetReach()
        defaults.set(endpoints.save(), forKey: Self.endpointsKey)
        let away = Set(workers.map(\.id).filter { endpoints.workerUnreachable(worker: $0) })
        if away != workersAway { workersAway = away }
        guard direct != worker else { return }
        // Each endpoint gives a chat its own id: the chats as they were, until the
        // new endpoint's snapshot is in and the open chats and drafts move over.
        carry.switched(from: EndpointCarry.topics(state.topics.values))
        direct = worker
    }


    /// Once the new endpoint's snapshot is in: each open chat shows its counterpart
    /// there, or the list when it has none, and each draft waits in its counterpart. A chat
    /// the new endpoint names by no `fleet_key` yet, as a coordinator just back does until its
    /// worker lists the chat again, stays open with its draft until it does (`carryNamed`).
    private func carryOver() {
        guard let moves = carry.landed(on: EndpointCarry.topics(state.topics.values), drafts: drafts) else { return }
        apply(moves)
        guard carry.isWaiting else { return }
        carryWait?.cancel()
        carryWait = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(EndpointCarry.waitLimit * 1_000_000_000))
            guard !Task.isCancelled, let self else { return }
            // Still named by none: gone from this endpoint, so the list shows instead.
            let gone = carry.giveUp().filter { self.state.topics[$0] == nil }
            movingScreens {
                path.removeAll { if case .topic(let id?) = $0 { return gone.contains(id) } else { return false } }
                if case .topic(let id?) = selection, gone.contains(id) { selection = nil }
            }
        }
    }


    /// The new endpoint named chats that waited since its snapshot: they move to their counterparts.
    private func carryNamed() {
        guard carry.isWaiting, let moves = carry.named(on: EndpointCarry.topics(state.topics.values), drafts: drafts) else { return }
        apply(moves)
        if !carry.isWaiting { carryWait?.cancel() }
    }

    private func apply(_ moves: EndpointCarry.Moves) {
        let carried = moves.drafts
        if carried != drafts {
            drafts = carried
            defaults.set(drafts, forKey: Self.draftsKey)
        }
        let routes = path.compactMap { route -> Route? in
            guard case .topic(let id?) = route else { return route }
            return moves.waits(id) ? route : moves.open(id).map { .topic($0) }
        }
        movingScreens {
            if routes != path { path = routes }
            if case .topic(let id?) = selection, !moves.waits(id) {
                let to = moves.open(id)
                if to != id { selection = to.map { .topic($0) } }
            }
        }
    }

    private func linkChanged(_ state: LinkState) {
        link = state
        switch state {
        case .waiting: missed = ""
        case .refused(_, let message): missed = message
        case .online, .idle: missed = nil
        case .connecting: break
        }
        if state != .online {
            offersKnown = false
            // Sends the old connection carried will hear nothing more. One not
            // yet sent again stays on its way, to go once more under its ID when
            // the app reconnects; any other waits as failed for the owner,
            // cleared if Vendetta had it after all. A link that changes and
            // leaves nothing unconfirmed redraws no view. One still uploading
            // goes on with the next link.
            let again = Set(unanswered.filter { !$0.value.resent }.keys)
            var unconfirmed: [String] = []
            change { state in
                let failed = state.failingUnconfirmed(except: again.union(uploadTasks.keys).sorted())
                unconfirmed = failed.clients
                return failed.changes
            }
            unanswered = unanswered.filter { again.contains($0.key) }
            for client in again { unanswered[client]?.due = true }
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
            for id in Array(sendWaiters.keys) where !again.contains(id) {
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
        // Applied in place; only what the engine says changed redraws, so a
        // frame that changes nothing redraws no view.
        let (epoch, seq) = (chat.epoch, chat.seq)
        // A snapshot, a resumed connection's welcome, and a harnesses event each
        // list the harnesses, whose efforts and live changes the launch choices
        // take, and whose names the frame's secret cards say: known before it applies.
        var reworded = false
        if let latest = events.last(where: { ["snapshot", "welcome", "harnesses"].contains($0["type"].string ?? "") }) {
            let listed = VendettaKit.harnesses(latest["harnesses"])
            if listed != harnesses {
                harnesses = listed
                KnownHarnesses.current = listed
                refreshCards()
                launchOptions = launchOptions?.with(harnesses: harnesses)
                reworded = true
                warmRows()
            }
            logos.list(harnesses)
        }
        var effects: [Effect] = []
        // Replies to requests pass through the engine, all but older messages unchanged:
        // a read the app keeps apart, such as project files, redraws no view of the state.
        let replies = events.allSatisfy { $0["type"].string?.hasSuffix("_result") == true }
        let changes = change(quiet: replies) { state in
            let applied = state.applying(frame, text: text)
            effects = applied.effects
            return applied.changes
        }
        // Cards already held, read back or from before, name the new harnesses too.
        if reworded { change { $0.rewordSecrets() } }
        if events.contains(where: { $0["type"] == "snapshot" }) {
            carryOver()
            openPendingPush()
        } else if !changes.topics.isEmpty {
            carryNamed()
            openPendingPush()
        }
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
        if let latest = events.last(where: { ["snapshot", "welcome", "workers"].contains($0["type"].string ?? "") }) {
            // An empty list keeps the links and names known, as the session's endpoints do.
            let listed = Session.workers(latest["workers"])
            let links = Dictionary(listed.map { ($0.id, $0.linked) }, uniquingKeysWith: { a, _ in a })
            if !links.isEmpty, links != workerLinks { workerLinks = links }
            for worker in listed where worker.name != worker.id { knownWorkerNames[worker.id] = worker.name }
            takeWorkers(latest["workers"])
            if !away, directId == nil, endpoints?.pairedWorker() == nil { computers?.remember(workers) }
        }
        // The session told the endpoints first: a server naming `self_worker` is a worker's pairing.
        if events.contains(where: { ["snapshot", "welcome"].contains($0["type"].string ?? "") }) {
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
            offersKnown = true
            runAsked()
        }
        if opening != nil && !changes.topics.isEmpty { openCreated() }
        // What failed while a worker restarted or the relay moved stays failed until a reconnect (or a new blob ID).
        if events.contains(where: { $0["type"] == "welcome" }) {
            offerFetchesAgain()
        }
        if !markSends.isEmpty, !changes.isEmpty { settleAcceptedMarks() }
        if !uploadSends.isEmpty, !changes.isEmpty { settleAcceptedUploads() }
        if !heldSends.isEmpty, !changes.isEmpty { settleHeldSends() }
        if !attempts.isEmpty, !changes.isEmpty { settleAttempts() }
        for event in events {
            guard event["type"] == "message", event["message"]["from"] == "owner",
                let client = event["message"]["client_id"].string,
                let sent = event["message"]["blobs"].array, !sent.isEmpty
            else { continue }
            // Our own uploads are cached under their server IDs without a
            // download. The copies kept under the client ID stay until
            // Vendetta passes it on, so one a restart lost goes again. A voice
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
            // Refused because its chat's agent is still starting: queued instead.
            case .sendFailed(let client, _, "starting") where queueStarting(client):
                unanswered[client] = nil
                forgetAttempt(client)
                letSleep(client)
                settleSend(client, .accepted(client))
            case .sendFailed(let client, let message, _):
                unanswered[client] = nil
                forgetAttempt(client)
                toast = Toast(text: message, isError: true)
                Haptics.error()
                letSleep(client)
                settleSend(client, .failed(message))
            case .sent(let client, let id):
                unanswered[client] = nil
                forgetAttempt(client)
                letSleep(client)
                settleSend(client, .accepted(id))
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
                // What the last connection carried unanswered goes once more, under its own ID.
                sendUnansweredAgain()
                // Changes made while away are not replayed: a new connection,
                // with a snapshot or only the missed events, asks again.
                Task { await refreshProjectFiles() }
                reopenUiPages()
                rewatchPages()
                // The server's config may have changed: options read before are read again.
                if launchOptions != nil { Task { await refreshLaunchOptions() } }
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
        // Sends a restart lost, after this connection's own sent again.
        takeLost(events)
        // Voice mode reads the chat as this frame left it.
        voiceMode?.update()
        command?.update(topics: !changes.topics.isEmpty || changes.list || changes.dropped)
        guard !changes.isEmpty || chat.seq != seq else { return }
        updateBadge()
        scheduleSave()
    }

    func scheduleSave() {
        saveTask?.cancel()
        saveTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 800_000_000)
            guard !Task.isCancelled, let self else { return }
            self.persistence.save(self.chat.reading)
        }
    }

    func flush() {
        saveTask?.cancel()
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

    /// Sends a message the owner wrote, checking a silent link first.
    /// Offline, it fails at once as not sent. Written, it waits for
    /// Vendetta's answer; if its connection drops first, it goes once more
    /// under its own ID on the next (`sendUnansweredAgain`), with `files`
    /// uploaded again first, and fails as unconfirmed only if that too goes
    /// unanswered.
    func sendOwned(_ frame: JSON, clientId: String, files: [OutgoingAttachment] = []) {
        if unanswered[clientId] == nil {
            unansweredCount += 1
            unanswered[clientId] = Unanswered(frame: frame, server: directId, files: files, order: unansweredCount)
        }
        write(clientId)
    }

    private func write(_ clientId: String) {
        guard let frame = unanswered[clientId]?.frame else { return }
        let session = session
        Task(priority: .userInitiated) { [weak self] in
            let delivery =
                await session?.sendChecked(frame) { [weak self] server in await self?.went(clientId, to: server) } ?? .notSent
            guard let self, let entry = unanswered[clientId] else { return }
            switch delivery {
            case .written:
                return
            case .notSent where entry.resent, .unconfirmed where entry.resent:
                // Its first time may have reached Vendetta.
                failLocal(clientId: clientId, message: ChatState.unconfirmed)
            case .notSent where left != nil:
                // It waited for a link as another computer was chosen: it waits for this one.
                unanswered[clientId]?.due = true
            case .notSent:
                failLocal(clientId: clientId, message: "Offline. Not sent.")
            case .unconfirmed:
                // Its connection is gone: it goes once more on the next.
                unanswered[clientId]?.due = true
            }
        }
    }

    /// Notes the server a send is written to, the only one that knows its ID.
    private func went(_ clientId: String, to server: String?) {
        attempted(clientId)
        unanswered[clientId]?.server = server
        change(quiet: true) { $0.wentTo(clientId: clientId, server: server) }
        scheduleSave()
    }

    /// Nothing on its way to the server paired until now goes to the next one.
    private func dropUnanswered() {
        for client in Array(uploadTasks.keys) { stopUploading(client) }
        unanswered = [:]
        lostUploading = []
        attempts = [:]
        defaults.removeObject(forKey: Self.attemptsKey)
        for id in Array(unansweredRequests.keys) { settle(id, .uncertain(Self.droppedReply)) }
        for id in Array(sendWaiters.keys) { settleSend(id, .uncertain(Self.sendDropped)) }
    }

    /// Sends once more, under the same IDs, what the last connection carried
    /// and never heard answered: sends in the order they were made (their
    /// files uploaded again first, resumed when Vendetta holds them whole),
    /// then stops and interrupts. Each goes again once. Another server never
    /// had them, and would run what the last one ran already, as this one would
    /// after a day or a new pairing (`knownAgain`): there they are not confirmed.
    private func sendUnansweredAgain() {
        // Connected behind another computer for a moment only: what waits here waits for this one to be chosen.
        guard shown else { return }
        left = nil
        for (client, entry) in unanswered.filter({ $0.value.due }).sorted(by: { $0.value.order < $1.value.order }) {
            guard entry.server == directId, knownAgain(client) else {
                failLocal(clientId: client, message: ChatState.unconfirmed)
                continue
            }
            unanswered[client]?.due = false
            unanswered[client]?.resent = true
            if sendsOut[client] == nil { holdAwake(client) }
            if entry.files.isEmpty {
                write(client)
            } else {
                sendAfterUploading(entry.frame, clientId: client, files: entry.files, topic: entry.frame["topic"].string)
            }
        }
        for (id, entry) in unansweredRequests where entry.due {
            guard entry.server == directId else {
                settle(id, .uncertain(Self.droppedReply))
                continue
            }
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
