import Foundation
import LiveActivity
import ShareQueue
import VendettaKit
import SwiftUI
import UserNotifications

extension AppModel {

    func openSearch(_ query: String = "") {
        searchQuery = query
        searchOpen = true
    }

    /// The visit key of the screen shown now: a chat's or a project's.
    var currentVisit: String? { Self.visit(current) }

    static func visit(_ route: Route?) -> String? {
        switch route {
        case .topic(let id?): Switcher.chatVisit(id)
        case .project(let name): Switcher.projectVisit(name)
        default: nil
        }
    }

    /// Notes the screen shown now as visited, for the search's order.
    func noteVisit(_ route: Route?, at: Date = .now) {
        guard let key = Self.visit(route) else { return }
        visits = Switcher.withVisit(visits, key, at: Int64(at.timeIntervalSince1970 * 1000))
        if let data = try? JSONEncoder().encode(visits) {
            defaults.set(String(decoding: data, as: UTF8.self), forKey: Self.visitsKey)
        }
    }

    static func readVisits(_ defaults: UserDefaults = .standard) -> [String: Int64] {
        guard let text = defaults.string(forKey: visitsKey) else { return [:] }
        return (try? JSONDecoder().decode([String: Int64].self, from: Data(text.utf8))) ?? [:]
    }

    /// A chat is on screen, which shows voice mode within its own layout.
    var showingChat: Bool {
        if case .topic = current { return true }
        return false
    }

    /// A file another app shared or opened in Vendetta: a new chat opens with
    /// it attached, or the reason it can't be attached shows. It waits in `queue`
    /// as the extension's shares do, so the app may end meanwhile.
    func receiveShared(_ url: URL, queue: ShareQueue? = .shared()) {
        preparing += 1
        Task {
            defer {
                preparing -= 1
                if url.path.contains("/Inbox/") { try? FileManager.default.removeItem(at: url) }
            }
            if let queue, await Task.detached(operation: { Self.keepShared(url, in: queue) }).value { return takeShares(from: queue) }
            do {
                let attachment = try await FilePreparation.attachment(at: url)
                shared = (shared ?? []) + [attachment]
            } catch {
                toast = Toast(text: "\(url.lastPathComponent): \(error.localizedDescription)", isError: true)
            }
        }
    }

    /// Leaves the file in `queue` for a new chat; false when it can't, as when it is too large.
    nonisolated static func keepShared(_ url: URL, in queue: ShareQueue) -> Bool {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard let share = try? queue.begin() else { return false }
        do {
            try share.add(file: url)
            try share.commit(target: .newChat(project: nil), caption: "")
            return true
        } catch {
            share.discard()
            return false
        }
    }

    // MARK: Collapsed messages

    static let collapsedKey = "collapsed"
    static let maxCollapsed = 1_000

    func isCollapsed(_ id: String) -> Bool { collapsed.contains(id) }

    func toggleCollapsed(_ id: String) {
        if let index = collapsed.firstIndex(of: id) {
            collapsed.remove(at: index)
        } else {
            collapsed.append(id)
            if collapsed.count > Self.maxCollapsed { collapsed.removeFirst(collapsed.count - Self.maxCollapsed) }
        }
        defaults.set(collapsed, forKey: Self.collapsedKey)
    }

    // MARK: Drafts

    static let markDraftsKey = "markDrafts"

    static let draftsKey = "drafts"

    func draft(_ topic: String?) -> String { drafts[ChatState.key(topic)] ?? "" }

    static let draftAttachedKey = "draftAttached"

    /// The chat's unsent attachments, as the device kept them.
    func draftAttachments(_ topic: String?) -> [OutgoingAttachment] {
        let key = ChatState.key(topic)
        guard draftAttached[key] != nil else { return [] }
        let attachments = draftStore.load(key)
        draftKept[key] = DraftAttachments.fingerprint(attachments)
        if attachments.isEmpty { noteDraftAttached(0, key: key) }
        return attachments
    }

    /// Keeps these as the chat's unsent attachments; none lets them go, as a send does.
    func setDraftAttachments(_ attachments: [OutgoingAttachment], for topic: String?) {
        let key = ChatState.key(topic)
        let print = DraftAttachments.fingerprint(attachments)
        guard draftKept[key] != print || (attachments.isEmpty && draftAttached[key] != nil) else { return }
        draftKept[key] = print
        draftStore.save(attachments, key: key)
        noteDraftAttached(attachments.count, key: key)
    }

    private func noteDraftAttached(_ count: Int, key: String) {
        let value = count == 0 ? nil : count
        guard draftAttached[key] != value else { return }
        draftAttached[key] = value
        defaults.set(draftAttached, forKey: Self.draftAttachedKey)
    }

    func setDraft(_ text: String, for topic: String?) {
        let key = ChatState.key(topic)
        // The message box of a chat the owner deleted closes with its words still in it: they went with the chat.
        let value = text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || deletedChats.contains(key) ? nil : text
        guard drafts[key] != value else { return }
        drafts[key] = value
        defaults.set(drafts, forKey: Self.draftsKey)
    }

    /// Unsent words or files kept for a chat the server doesn't list: no chat's message box shows them.
    struct LostDraft: Identifiable, Equatable {
        /// The key they are kept under, its chat's id.
        var id: String
        var text: String
        var files: Int
    }

    /// Those the owner puts in a chat or discards, over the list; none until the server's chats are known.
    var lostDrafts: [LostDraft] {
        guard synced, !drafts.isEmpty || !draftAttached.isEmpty else { return [] }
        return Set(drafts.keys).union(draftAttached.keys)
            .filter { $0 != ChatState.key(nil) && listing.topics[$0] == nil }.sorted()
            .map { LostDraft(id: $0, text: drafts[$0] ?? "", files: draftAttached[$0] ?? 0) }
    }

    /// Puts a lost draft in `topic`'s message box, after what it holds, and opens the chat. Files past what one
    /// message takes stay lost, to put in another.
    func place(draft id: String, in topic: String) {
        let (held, files) = (draftAttachments(topic), draftAttachments(id))
        let fit = files.prefix(max(0, ShareQueue.maxFiles - held.count))
        if !fit.isEmpty {
            setDraftAttachments(held + fit, for: topic)
            // Written before their own folder goes: they are linked from there.
            draftStore.flush()
            setDraftAttachments(Array(files.dropFirst(fit.count)), for: id)
        }
        let text = draft(id)
        setDraft("", for: id)
        if text.isEmpty {
            draftForward = DraftForward(topic: ChatState.key(topic), text: draft(topic))
            push(.topic(topic))
        } else {
            forward(text, to: topic)
        }
    }

    func discard(draft id: String) {
        setDraft("", for: id)
        setDraftAttachments([], for: id)
    }

    /// The conversations' names of the chats with a draft, before a snapshot that may list them by other ids.
    func draftNames() -> [String: String] {
        Set(drafts.keys).union(draftAttached.keys).reduce(into: [:]) { $0[$1] = state.topics[$1]?.fleetKey }
    }

    /// Moves the drafts of chats the server lists by another id now, as what an earlier version typed on another
    /// server is, to those chats, unless they have one of their own.
    func moveDrafts(_ names: [String: String]) {
        for (id, name) in names where state.topics[id] == nil {
            guard let to = state.topics.values.first(where: { $0.fleetKey == name })?.id,
                drafts[to] == nil, draftAttached[to] == nil
            else { continue }
            if draftAttached[id] != nil {
                setDraftAttachments(draftAttachments(id), for: to)
                draftStore.flush()
                setDraftAttachments([], for: id)
            }
            setDraft(draft(id), for: to)
            setDraft("", for: id)
        }
    }

    static let newAgentDraftKey = "newAgentDraft"

    /// The first message typed for an agent not started yet, kept on this device until it is started or cleared.
    var newAgentDraft: String {
        get { defaults.string(forKey: Self.newAgentDraftKey) ?? "" }
        set {
            let blank = newValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            defaults.set(blank ? nil : newValue, forKey: Self.newAgentDraftKey)
        }
    }

    // MARK: Reading and presence

    func isViewing(_ topic: String?) -> Bool {
        if foreground, let command { return topic == command.master || topic == command.lookingAt?.topic }
        if foreground, pageViewAsk != nil, let chat = pageViewChat { return topic == chat }
        guard foreground else { return false }
        if case .notices = current { return topic == nil }
        guard case .topic(let open)? = current else { return false }
        return open == topic
    }

    func markRead(_ topic: String?) {
        // Checked first: marking changes the state, which redraws every view.
        guard state.isMarkable(topic) else { return }
        var mark: ReadMark?
        // One of the message log can have something unread that is not drawn here yet: nothing changes.
        change(quiet: topic.flatMap { state.topics[$0]?.log } != nil) { state in
            let marked = state.markAllRead(topic)
            mark = marked.mark
            return marked.changes
        }
        guard let mark else { return }
        send(.object(mark.fields.merging(["type": "read", "topic": topic.map(JSON.string) ?? .null]) { $1 }))
        updateBadge()
        scheduleSave()
    }

    /// Whether Mark as read for these would mark anything.
    func hasUnread(chats: [String] = [], projects: [String] = []) -> Bool {
        // A chat with no team covers itself: no need to ask the kit.
        // Read from the chats' feeds, not the state: a row asking this
        // redraws for its own chat's messages, not for every chat's.
        if projects.isEmpty && chats.allSatisfy({ feed($0).topic?.manager != true }) {
            return chats.contains { feed($0).homeMarkable }
        }
        let key = chats.joined(separator: "\u{1}") + "\u{2}" + projects.joined(separator: "\u{1}")
        let covered = covers[key] ?? chat.readCovers(chats: chats, projects: projects)
        covers[key] = covered
        return covered.contains { feed($0).homeMarkable }
    }

    /// Mark as read for chats, managers, projects, or a selection: every chat
    /// they cover, each once, as `ChatState.readCovers` says, sent in one
    /// `read`. The toast says how many had anything unread.
    @discardableResult
    func markRead(chats: [String] = [], projects: [String] = []) -> Int {
        markRead(covering: state.readCovers(chats: chats, projects: projects))
    }

    /// Mark all as read: every chat with anything unread, teams, shared chats,
    /// and notices included.
    @discardableResult
    func markAllRead() -> Int { markRead(covering: state.readAll(), includeRoot: true) }

    private func markRead(covering topics: [String], includeRoot: Bool = false) -> Int {
        var reads: [JSON] = []
        var rootRead: JSON?
        let marked = topics.filter(state.isMarkable)
        let markRoot = includeRoot && state.isMarkable(nil)
        if !marked.isEmpty || markRoot {
            change { state in
                var changes = Changes()
                for topic in marked {
                    let read = state.markAllRead(topic, all: true)
                    changes.formUnion(read.changes)
                    if let mark = read.mark { reads.append(.object(mark.fields.merging(["topic": .string(topic)]) { $1 })) }
                }
                if markRoot {
                    let read = state.markAllRead(nil, all: true)
                    changes.formUnion(read.changes)
                    if let mark = read.mark { rootRead = .object(mark.fields.merging(["type": "read", "topic": .null]) { $1 }) }
                }
                return changes
            }
        }
        let total = reads.count + (rootRead != nil ? 1 : 0)
        if total > 0 {
            if !reads.isEmpty { send(["type": "read", "reads": .array(reads)]) }
            if let rootRead { send(rootRead) }
            updateBadge()
            scheduleSave()
        }
        Haptics.select()
        toast = Toast(
            text: total == 0
                ? "Nothing unread"
                : reads.isEmpty && rootRead != nil
                    ? "Marked notices as read"
                    : total == 1
                        ? "Marked 1 chat as read"
                        : "Marked \(total) chats as read")
        return total
    }

    /// How new a link may be, in seconds, to be checked rather than replaced as the app comes back.
    nonisolated(unsafe) static var freshLink = 5.0

    /// The scene's phase. Away begins as it goes to the background: inactive comes on the way back
    /// too, just before active, and must not make the time away look like none.
    func sceneChanged(_ phase: ScenePhase) {
        if phase == .background { backgrounded = backgrounded ?? Date() }
        setForeground(VendettaApp.isForeground(phase))
    }

    func setForeground(_ value: Bool) {
        foreground = value
        sendPresence()
        log.syncLiveText()
        presenceRenewal?.cancel()
        presenceRenewal = nil
        if value {
            // What came to the open chat while away is seen now.
            if case .topic(let open)? = current, isViewing(open) { markRead(open) }
            else if case .notices = current { markRead(nil) }
            startPresenceRenewal()
            // Away long enough to be suspended, the link is likely dead without
            // knowing it: replace it at once instead of waiting for it to fail.
            let away = backgrounded.map { Date().timeIntervalSince($0) } ?? 0
            backgrounded = nil
            takeShares()
            ensureLiveStatus()
            computers?.report()
            if away > 5, let session {
                let known = offersKnown
                offersKnown = false
                // A call, voice mode or command mode kept its link up meanwhile, and a call ends with it.
                let inUse = voiceCall != nil || voiceMode != nil || command != nil
                Task { [weak self] in
                    guard await session.back(inUse: inUse, fresh: Self.freshLink), known, let self, link == .online else { return }
                    offersKnown = true
                    runAsked()
                }
            } else {
                reconnectNow()
            }
            runAsked()
        } else {
            flush()
            saveShareTargets()
            // In the background the Live Activity is the line's remote: without one, the line ends.
            if command != nil, !liveActivities.commandShowing { leaveCommand() }
        }
    }

    func startPresenceRenewal() {
        guard presenceRenewal == nil else { return }
        let interval = presenceRenewalInterval
        presenceRenewal = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: interval)
                guard !Task.isCancelled, let self, self.foreground else { return }
                self.sendPresence()
            }
        }
    }

    /// Whether this device shows live diffs (Settings → Chats); the server sends them only then.
    nonisolated static var liveDiffsOn: Bool {
        UserDefaults.standard.object(forKey: ChatView.liveDiffsKey) as? Bool ?? true
    }

    /// Tells the server whether to send live diffs on this connection.
    func setLiveDiffs(_ on: Bool) {
        if let frame = try? JSON.parse(linkLiveDiffsFrame(on: on)) { send(frame) }
    }

    func sendPresence() {
        var frame: [String: JSON] = ["type": "presence", "foreground": .bool(foreground)]
        if let command {
            frame["topic"] = .string(command.lookingAt?.topic ?? command.master)
        } else if case .topic(let topic)? = current {
            frame["topic"] = topic.map(JSON.string) ?? .null
        } else if case .notices = current {
            frame["topic"] = .null
        }
        send(.object(frame))
    }

    /// Unread across the chats that notify, as `ChatState.totalUnread`, added up from the feeds: they hold
    /// each chat's count, and asking the engine counts every chat's messages again at each event.
    var unreadCount: Int { feeds.values.reduce(0) { $1.topic?.muted == false ? $0 + $1.unread : $0 } }

    func updateBadge() {
        let count = unreadCount
        guard count != badge else { return }
        badge = count
        UNUserNotificationCenter.current().setBadgeCount(count)
    }

    // MARK: Media and tasks




    /// A live alert sounds and buzzes wherever the owner is, and shows over
    /// any screen but its own chat.
    func announce(_ message: Message, _ sound: AlertSound) {
        alerts.announce(sound)
        guard foreground, !isViewing(message.topic) || pagesOpen > 0 else { return }
        // A root-chat alert says what sounded it in place of the chat's name.
        let source = message.topic == nil ? message.alertSource : nil
        alertNotice = AlertNotice(message: message, chat: source ?? state.displayName(message.topic))
    }


    /// Whether the system shows a push that came while the app is open: never
    /// as a banner. A push for another chat shows in the app; an agent's alert
    /// already sounded and showed through the live connection, or, offline,
    /// shows in the app and plays its sound.
    func presentPush(
        topic: String?, fleetKey: String? = nil, message: String? = nil, sender: PushTarget.Sender = .here, title: String, body: String, alert: Bool
    ) -> UNNotificationPresentationOptions {
        let target = PushTarget(topic: topic, fleetKey: fleetKey, message: message, sender: sender)
        let foreign = computers?.sender(of: target) != nil
        // Its chat as listed here, when it is.
        let topic: String? = if case .open(let id) = listed(target, foreign: foreign) { id } else { foreign ? nil : topic }
        let elsewhere = foreign && topic == nil
        if !elsewhere, isViewing(topic) { return [] }
        if !elsewhere, alert && isOnline { return [] }
        if !alert, let topic, state.topics[topic]?.muted == true { return [] }
        let text = body.isEmpty ? title : body
        guard !text.isEmpty else { return alert ? [.sound] : [] }
        let chat = topic.flatMap { state.topics[$0]?.title } ?? (title.isEmpty ? "Vendetta" : title)
        if !alert { Haptics.send() }
        withAnimation(.quietMotion) { pushNotice = PushNotice(topic: topic, target: target, chat: chat, text: text) }
        return alert ? [.sound] : []
    }

    // MARK: Narration

    /// The server's voice service reading text aloud, each piece's audio handed
    /// over as it arrives with the whole reading's estimated length; true once

    func registerPush(token: Data, sandbox: Bool) {
        let hex = token.map { String(format: "%02x", $0) }.joined()
        pushToken = (hex, sandbox)
        if isOnline { send(Self.pushFrame((hex, sandbox))) }
        if away { computers?.tokensChanged() }
    }

    /// The `live` frame, once the server says it takes it (`features.live_activities`).
    func sendLiveActivities() {
        if isOnline, liveSupported, !away, !VendettaApp.testing { send(liveActivities.frame) }
    }

    #if DEBUG
        /// The mock's stand-in for a server that registered this device.
        func debugLiveRegistered() {
            liveSupported = true
            liveRegistration = (true, liveStatusOn)
        }
    #endif

    /// Settings' switch: off ends the status activity here and has the
    /// server stop starting it for this device.
    func setLiveStatus(_ on: Bool) {
        liveStatusOn = on
        liveActivities.setStatus(on)
        if on { ensureLiveStatus() }
    }

    /// In the foreground, the status activity always shows: started here when
    /// none runs, with what the app holds, until the server updates it.
    func ensureLiveStatus() {
        guard foreground, liveSupported, !away, !VendettaApp.testing else { return }
        liveActivities.ensureStatus(
            LiveActivities.status(Array(chat.topics.values)) { chat.activity($0) })
    }

    func open(topic: String?) {
        if let topic { show(.topic(topic)) }
        else { show(.notices(nil)) }
    }

    /// A tapped push: the chat it names, an agent's alert its agent's; a
    /// root-chat push, without one, opens the root chat.
    func openPush(_ info: [AnyHashable: Any]) {
        openPush(PushTarget(info))
    }

    /// The live chat of a saved one, by their conversation's name.
    func liveChat(_ chat: LoggedChat) -> String? {
        guard let key = chat.fleetKey else { return nil }
        return listing.topics.first { $0.value.fleetKey == key }?.key
    }

    /// Opens a push's chat, by its `fleet_key` first, since the push may come from
    /// another endpoint of the fleet. A chat not listed yet, as at launch or for a chat
    /// just started, opens once it is, unless the owner went elsewhere meanwhile.
    func openPush(_ target: PushTarget) {
        // Another computer's: its chat as listed here, else there.
        let sender = computers?.sender(of: target)
        pendingPush?.expiry.cancel()
        pendingPush = nil
        if case .open(let topic) = listed(target, foreign: sender != nil) {
            if let topic { show(.topic(topic)) }
            else { show(.notices(target.message)) }
            return
        }
        // Its id is the sender's own: without a key it can never be listed here.
        if let sender, target.fleetKey == nil { computers?.follow(target, to: sender); return }
        let from = here()
        let expiry = Task { [weak self] in
            if sender == nil, self?.pairedWorker == nil {
                try? await Task.sleep(nanoseconds: Self.pushWaitLimit)
            } else {
                // A chat just started may be this computer's too, which lists it in a moment, once connected. A
                // worker lists no other computer's.
                let limit = Date(timeIntervalSinceNow: Double(Self.pushWaitLimit) / 1_000_000_000)
                while self?.isOnline == false, Date() < limit, !Task.isCancelled { try? await Task.sleep(nanoseconds: 100_000_000) }
                try? await Task.sleep(nanoseconds: Self.pushMoment)
            }
            guard !Task.isCancelled, let self, self.pendingPush?.target == target else { return }
            self.pendingPush = nil
            guard self.stayed(from) else { return }
            if let sender { self.computers?.follow(target, to: sender); return }
            let elsewhere = self.endpoints?.elsewhereNote()
            self.toast = Toast(
                text: self.isOnline ? elsewhere ?? "That chat is no longer in Vendetta" : "Couldn't reach Vendetta to open that chat",
                isError: true, stays: self.isOnline && elsewhere != nil)
        }
        pendingPush = (target, from, expiry)
    }

    /// Where a push leads among the chats here. Another computer's `topic` is no id of this one's: only its key finds it.
    private func listed(_ target: PushTarget, foreign: Bool) -> PushTarget.Resolution {
        guard foreign || computers?.unknown(target) == true else { return target.resolve(in: state) }
        return target.fleetKey == nil ? .wait : PushTarget(topic: "", fleetKey: target.fleetKey).resolve(in: state)
    }

    /// Opens a link's screen, a chat's as a push's: once it is listed.
    func openLink(_ route: Route, sender: PushTarget.Sender = .here) {
        guard case .topic(let topic?) = route else { return show(route) }
        openPush(PushTarget(topic: topic, fleetKey: nil, sender: sender))
    }

    /// A voice link: talks to an agent in its chat, to the Master from wherever you are. `input` as `startVoiceMode` takes it.
    func openVoice(topic: String?, input: (any VoiceInput)? = nil) {
        if let topic { openLink(.topic(topic)) } else { closeCovers() }
        whenReady { [weak self] in
            // Its chat did not open, or the owner left it meanwhile.
            guard let self, topic.map({ (self.wide || self.tab == .inbox) && self.current == .topic($0) }) ?? true else { return }
            self.startVoiceMode(topic: topic ?? self.listing.tree().master?.id, input: input)
        }
    }

    /// Command mode, asked for from outside the app.
    func openCommand(input: (any VoiceInput)? = nil) {
        guard command == nil else { return }
        closeCovers()
        whenReady { [weak self] in self?.enterCommand(input: input) }
    }

    /// Starts what a link or Siri asked for. What listens now ends at once: what is said next is meant for another.
    /// The new one starts once the server has said what it offers and the app's own screen is in sight: not at launch
    /// or while reconnecting, nor beneath a sheet or a picture opened since, where nobody would see the microphone start. Within as
    /// long as a tapped push waits, or not at all.
    private func whenReady(_ run: @escaping () -> Void) {
        leaveCommand()
        endVoiceMode()
        let until = Date(timeIntervalSinceNow: Double(Self.pushWaitLimit) / 1_000_000_000)
        let looking = Task { [weak self] in
            // A sheet says nothing as it closes: looked at again meanwhile.
            while !Task.isCancelled, until > Date() {
                self?.runAsked()
                try? await Task.sleep(nanoseconds: 200_000_000)
            }
            guard !Task.isCancelled, let self, self.asked != nil else { return }
            self.asked = nil
            // A chat that did not open says so itself.
            guard self.foreground, !self.offersKnown, self.pendingPush == nil, self.toast == nil else { return }
            self.toast = Toast(text: "Couldn't reach Vendetta to start listening", isError: true)
        }
        asked = (run, until, looking)
        runAsked()
    }

    /// The server has said what it offers, the app is on screen again, or what stood over it closed: what waited for
    /// all three starts.
    func runAsked() {
        guard foreground, let asked else { return }
        // A suspended app's clock runs late.
        guard asked.until > Date() else { return forgetAsked() }
        guard offersKnown, !UIApplication.shared.covered else { return }
        forgetAsked()
        asked.run()
    }

    /// What was asked for starts no more: it did, or the owner started or ended something themselves.
    func forgetAsked() {
        asked?.looking.cancel()
        asked = nil
    }

    /// How long a tapped push waits for its chat to be listed.
    static var pushWaitLimit: UInt64 = 30_000_000_000

    /// How long the chosen computer has to list the chat of another's push before the app switches.
    nonisolated(unsafe) static var pushMoment: UInt64 = 3_000_000_000

    /// A waiting push's chat is listed now.
    func openPendingPush() {
        guard let pending = pendingPush else { return }
        guard case .open(let topic) = listed(pending.target, foreign: computers?.sender(of: pending.target) != nil) else { return }
        pending.expiry.cancel()
        pendingPush = nil
        if stayed(pending.from) {
            if let topic { show(.topic(topic)) }
            else { show(.notices(pending.target.message)) }
        }
    }

    /// Where the owner is now, for what opens a screen only later (`stayed`).
    func here() -> PushFrom {
        let from = PushFrom(place: place)
        tapped.add(from)
        return from
    }

    /// The owner opened no other screen, sheet or dialog since a push was tapped.
    func stayed(_ from: PushFrom) -> Bool { place == from.place && from.uncovered }

    /// Moves what is open for the app's own reasons, as another layout:
    /// the owner went nowhere, and what waits to open a screen still does.
    func movingScreens(_ move: () -> Void) {
        let stayed = tapped.allObjects.filter { $0.place == place }
        move()
        for from in stayed { from.place = place }
    }

    /// Opens a route in whichever layout is active, closing what stands over it; unknown topics are ignored.
    func show(_ route: Route) {
        if case .topic(let id?) = route, state.topics[id] == nil { return }
        closeCovers()
        if wide { selection = route } else if opensOnTab(route) {
            stacks[tab] = [route]
        } else {
            tab = .inbox
            path = [route]
        }
    }

    /// Opens a route over the screen shown, so going back returns to it; wide
    /// layouts show it beside the list. What stands over the screen closes.
    func push(_ route: Route) {
        if case .topic(let id?) = route, state.topics[id] == nil { return }
        closeCovers()
        if wide { selection = route } else if opensOnTab(route) {
            stacks[tab, default: []].append(route)
        } else {
            tab = .inbox
            path.append(route)
        }
    }

    /// A screen opened from another tab than Inbox stays on its stack; chats open on Inbox's.
    private func opensOnTab(_ route: Route) -> Bool {
        if case .topic = route { return false }
        return tab != .inbox
    }
}
