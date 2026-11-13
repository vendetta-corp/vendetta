import Foundation
import MuxscopeKit
import SwiftUI

/// Agents: history, the overview, project files, references, launches, and
/// each agent's actions.
extension AppModel {
    // MARK: Agents

    static let pinsKey = "pins"

    func updatePins(_ change: (inout Pins) -> Void) {
        change(&pins)
        if let data = try? JSONEncoder().encode(pins) { UserDefaults.standard.set(data, forKey: Self.pinsKey) }
    }

    /// Live and exited conversations, as Muxscope's activity history lists them.
    @discardableResult
    func refreshHistory(timeout: Double = 45) async -> Bool {
        switch await request("agents", "history", timeout: timeout) {
        case .done(let value):
            history = HistoryEntry.list(value)
            historyError = nil
            return true
        case .failed(let message), .uncertain(let message):
            historyError = message
            return false
        }
    }

    /// The server's overview; a failure keeps the last one shown. Cards move
    /// to their new lanes as one change, and those answered here settle.
    func refreshOverview() async {
        switch await request("agents", "overview") {
        case .done(let value):
            if let parsed = Overview.parse(value) {
                if parsed != overview { withAnimation(.dashboardMove) { overview = parsed } }
                overviewError = nil
                settleAnswers()
            } else {
                overviewError = "The server sent an overview this app cannot read"
            }
        case .failed(let message), .uncertain(let message):
            overviewError = message
        }
    }

    // MARK: Project files

    /// Every project's muxscope.toml and its agents' states.
    func refreshProjectFiles() async {
        if case .done(let value) = await request("agents", "project_files") {
            // Not through the state: a read changes nothing the chats show.
            let files = ProjectFiles(json: value)
            if files != projectFiles { projectFiles = files }
        }
    }

    /// Trusts or untrusts a project file's folder as the owner was shown it.
    func trust(_ file: ProjectFile, _ trusted: Bool = true) async {
        await decide(file.folder, "trust_project", file.trust(trusted), done: trusted ? "Trusted \(file.project)" : "No longer trusting \(file.project)")
    }

    /// Approves an agent or schedule the trusted file added, as the owner was shown it.
    func approve(_ item: ProjectFile.Pending, in file: ProjectFile) async {
        await decide(file.folder + "#" + item.kind + ":" + item.id, "approve_project_item", file.approve(item), done: "Approved \(item.id)")
    }

    /// Starts a paused or failed declared agent.
    func startDeclared(folder: String, id: String) async {
        await decide(folder + "#" + id, "start_declared", ProjectFile.start(folder: folder, id: id), done: "Starting \(id)")
    }

    /// One owner decision about a project file at a time each; one refused
    /// because the file changed reads the files again and says so.
    private func decide(_ key: String, _ action: String, _ args: JSON, done: String) async {
        guard projectBusy.insert(key).inserted else { return }
        defer { projectBusy.remove(key) }
        switch await request("agents", action, args, timeout: 30) {
        case .done:
            Haptics.success()
            toast = Toast(text: done)
            await refreshProjectFiles()
        case .failed(let message):
            Haptics.error()
            if ProjectFile.changed(message) {
                toast = Toast(text: ProjectFile.changedMessage, isError: true)
                await refreshProjectFiles()
            } else {
                toast = Toast(text: message, isError: true)
            }
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            await refreshProjectFiles()
        }
    }

    /// A reply a reference link names, in the chat it opened.
    struct ReferenceTarget: Equatable {
        let id = UUID()
        var topic: String
        /// The message to scroll to, the newest carrying the reply's anchor;
        /// nil for the chat's end.
        var message: String?
    }

    /// Opens what a reference link names: its chat, as the linking message's
    /// `refs` say or else the history entry whose conversation key hashes to
    /// it, and with an anchor the newest reply carrying it, which the chat
    /// scrolls to and highlights. A reply it cannot find opens the chat at its
    /// end; a chat it cannot find opens nothing. Either says so in a toast.
    /// `from` is the chat the link was tapped in: another chat opens over it,
    /// so going back returns there.
    func openReference(_ reference: Reference, refs: [WireRef]? = nil, from: String? = nil) async {
        guard let topic = await chat(for: reference, refs: refs) else { return }
        var target = ReferenceTarget(topic: topic, message: nil)
        if let anchor = reference.anchor {
            target.message = state.reply(anchored: anchor, in: topic)?.id
            if target.message == nil {
                toast = Toast(text: "Couldn't find that reply; showing the latest.", isError: true)
            }
        }
        referenceTarget = target
        if case .topic(topic)? = current { return }
        if let from, case .topic(from)? = current { push(.topic(topic)) } else { show(.topic(topic)) }
    }

    /// The chat a reference link names, or nil with a toast saying why.
    private func chat(for reference: Reference, refs: [WireRef]?) async -> String? {
        if let topic = state.topic(for: reference, linkedFrom: refs) { return topic }
        let hash = reference.hash
        func named(_ entry: HistoryEntry) -> Bool {
            !entry.conversationKey.isEmpty && SHA256Hex.of(entry.conversationKey).prefix(32) == hash
        }
        func chat() -> String? {
            history.first(where: named)?.topic.flatMap { state.topics[$0] != nil ? $0 : nil }
        }
        // History already loaded usually names it, with no round trip.
        if let topic = chat() { return topic }
        // A tap often wakes the app before its connection is back, so a
        // failed request is retried; only a loaded history decides it's gone.
        let deadline = Date().addingTimeInterval(30)
        var loaded = false
        while !loaded, Date() < deadline {
            if isOnline {
                loaded = await refreshHistory(timeout: 8)
            }
            if !loaded { try? await Task.sleep(nanoseconds: 500_000_000) }
        }
        if let topic = chat() { return topic }
        if !loaded {
            toast = .init(text: "Couldn't reach Muxscope to open that conversation", isError: true)
        } else {
            toast = .init(
                text: history.contains(where: named)
                    ? "That conversation has no chat in the app" : "That conversation is no longer in Muxscope's history",
                isError: true)
        }
        return nil
    }

    /// The chat scrolled to the reply a reference opened.
    func reachedReference(_ id: UUID) {
        if referenceTarget?.id == id { referenceTarget = nil }
    }

    /// Agents and open tasks the message box can @mention. History supplies
    /// each chat's provider.
    func mentions() -> [Mention] {
        let tree = state.tree(filter: "")
        let entries = Dictionary(history.compactMap { entry in entry.topic.map { ($0, entry) } }, uniquingKeysWith: { first, _ in first })
        var found: [Mention] = []
        if let master = tree.master {
            let entry = entries[master.id]
            found.append(.agent(topic: master.id, name: "Master", project: nil, provider: entry?.provider))
        }
        for section in tree.sections {
            for topic in section.topics {
                let entry = entries[topic.id]
                found.append(
                    .agent(
                        topic: topic.id, name: state.displayName(topic.id), project: state.projectName(topic),
                        provider: entry?.provider))
            }
        }
        found += (tasks?.tasks ?? []).filter { $0.status != .done && $0.status != .canceled }.map(Mention.task)
        return found
    }

    /// The projects a new agent can start in, and what it can run with.
    func refreshProjects() async {
        async let options: Void = refreshLaunchOptions()
        switch await request("agents", "projects") {
        case .done(let value):
            projects = ProjectSession.list(value)
            projectsLoaded = true
            projectsError = nil
        case .failed(let message), .uncertain(let message):
            projectsError = message
        }
        await options
    }

    /// The `create` argument a new agent's photos and voice notes go in, as a send's attachments.
    static let createAttachmentsKey = "attachments"

    /// What a new agent can run with, and what a manager's agents run with
    /// unless it chose.
    func refreshLaunchOptions() async {
        if case .done(let value) = await request("agents", "options"), let options = LaunchOptions(value) {
            launchOptions = options
        }
    }

    /// Starts an agent in a project's Agents window; its chat appears once
    /// Muxscope sees it. A manager starts with `members` as its team and is
    /// briefed with `task`; Muxscope answers once it took its brief, which can
    /// take minutes, so it shows as starting from the moment it is asked for.
    /// A model or effort left out is the provider's own. A manager's `team`
    /// is what the agents it creates of its provider run with; a part left
    /// out is the config's. An agent's `prompt` is its first message, sent
    /// once it takes input, with `attachments`, photos and voice notes. An
    /// `ephemeral` one goes once idle for the server's `ephemeral_after_ms`.
    @discardableResult
    func startAgent(
        in project: ProjectSession, provider: String?, pick: LaunchPick = LaunchPick(), manager: Bool = false,
        members: [String] = [], task: String = "", team: LaunchPick = LaunchPick(), prompt: String = "",
        ephemeral: Bool = false, attachments: [OutgoingAttachment] = [], created: ((WireCreatedAgent) -> Void)? = nil
    ) async -> Bool {
        var args: [String: JSON] = ["project": .string(project.name), "cwd": .string(project.cwd)]
        // A received shared project starts it at its sharer's, by its group.
        if let group = project.group {
            args["group"] = .string(group)
        } else if let shared = listing.groups.values.first(where: { $0.name == project.name && $0.sharedBy != nil }) {
            args["group"] = .string(shared.id)
        }
        if let provider { args["provider"] = .string(provider) }
        if let model = pick.model { args["model"] = .string(model) }
        if let effort = pick.effort { args["effort"] = .string(effort) }
        let task = task.trimmingCharacters(in: .whitespacesAndNewlines)
        let prompt = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        if !manager && !prompt.isEmpty { args["prompt"] = .string(prompt) }
        if ephemeral { args["ephemeral"] = true }
        if !manager && !attachments.isEmpty { args[Self.createAttachmentsKey] = .array(attachments.map(\.wire)) }
        if manager {
            args["manager"] = true
            if !members.isEmpty { args["members"] = .array(members.map(JSON.string)) }
            if !task.isEmpty { args["task"] = .string(task) }
            if let named = provider ?? launchOptions?.defaultProvider, let team = TeamChoices.create(provider: named, team) {
                args["team"] = team
            }
        }
        // Its chat opens once it appears; a manager shows as starting at once.
        let pending = launches.start(
            project: project.name, provider: provider, manager: manager, chats: state.topics.keys, opens: chatsOpened,
            shown: manager || !prompt.isEmpty || !attachments.isEmpty)
        // Its chat appears once the agent names its conversation, if ever.
        func expire(after seconds: UInt64) {
            Task { @MainActor [weak self] in
                try? await Task.sleep(nanoseconds: seconds * 1_000_000_000)
                self?.launches.remove(pending)
            }
        }
        let first = !prompt.isEmpty || !attachments.isEmpty
        switch await request("agents", "create", .object(args), timeout: manager ? 210 : first ? 120 : 90) {
        case .done(let value):
            Haptics.success()
            if let created, let reply = try? value.decode(WireCreatedAgent.self) { created(reply) }
            if manager, value["briefed"].bool == false {
                let reason = value["brief_error"].string ?? "it did not take input in time"
                toast = Toast(text: "The manager started in \(project.name) without its brief: \(reason)", isWarning: true)
            } else if !manager, first, value["prompted"].bool == false {
                let reason = value["prompt_error"].string ?? "it did not take input in time"
                toast = Toast(text: "The agent started in \(project.name) without your message: \(reason)", isWarning: true)
            } else {
                toast = Toast(text: manager ? "Started a manager in \(project.name)" : "Starting an agent in \(project.name)")
            }
            launches.show(pending)
            expire(after: 120)
            return true
        case .failed(let message):
            Haptics.error()
            launches.remove(pending)
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            // Its chat still opens if it started after all.
            expire(after: 120)
            toast = Toast(text: "\(message) It may have started; check the project before trying again.", isError: true)
        }
        return false
    }

    /// What the agents of the manager behind a chat run with, by provider.
    func teamChoices(topic: String) async -> Result<TeamChoices, AgentInfoFailure> {
        switch await request("agents", "team_choices", ["topic": .string(topic)]) {
        case .done(let value):
            guard let choices = TeamChoices(value) else {
                return .failure(AgentInfoFailure(message: "Muxscope's answer could not be read."))
            }
            return .success(choices)
        case .failed(let message), .uncertain(let message):
            return .failure(AgentInfoFailure(message: message))
        }
    }

    /// Sets what the agents of the manager behind a chat run with for one
    /// provider, the whole pair: a part left out is the config's. The answer
    /// is every provider's choice; a refusal or an unknown outcome says so in
    /// a toast and gives nil, `uncertain` saying it may have changed. Never resent.
    func setTeamChoice(topic: String, provider: String, _ pick: LaunchPick) async -> (TeamChoices?, uncertain: Bool) {
        let name = NewAgentSheet.providerName(provider)
        switch await request("agents", "set_team_choice", TeamChoices.set(topic: topic, provider: provider, pick), timeout: 20) {
        case .done(let value):
            guard let choices = TeamChoices(value) else {
                Haptics.error()
                toast = Toast(text: "Muxscope's answer could not be read; the choices may have changed.", isError: true)
                return (nil, true)
            }
            Haptics.success()
            let fallback = launchOptions?.choices(for: provider)?.team
            toast = Toast(text: "\(state.displayName(topic))'s \(name) agents run on \(choices.summary(provider, fallback: fallback))")
            return (choices, false)
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return (nil, false)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have changed.", isError: true)
            return (nil, true)
        }
    }

    /// Adds a manager to agents, which keep the managers they had; Muxscope
    /// tells the manager. True once the team changed, told or not.
    @discardableResult
    func assign(_ members: [String], to manager: String) async -> Bool {
        let args: [String: JSON] = ["manager": .string(manager), "members": .array(members.map(JSON.string))]
        switch await request("agents", "assign", .object(args)) {
        case .done(let value):
            Haptics.success()
            let name = state.displayName(manager)
            if value["notified"].bool == false {
                let reason = value["notice_error"].string ?? "it did not take the message"
                toast = Toast(text: "Added to \(name)'s team, but \(name) was not told: \(reason)", isWarning: true)
            } else {
                toast = Toast(text: members.count == 1 ? "Added to \(name)'s team" : "Added \(members.count) agents to \(name)'s team")
            }
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    /// Takes agents out of `manager`'s team, or without it out of every team,
    /// ending the teams of managers among `topics` that are in none; Muxscope
    /// tells their managers. True once done, told or not.
    @discardableResult
    func release(_ topics: [String], from manager: String? = nil) async -> Bool {
        var args: [String: JSON] = ["topics": .array(topics.map(JSON.string))]
        if let manager { args["manager"] = .string(manager) }
        switch await request("agents", "release", .object(args)) {
        case .done(let value):
            Haptics.success()
            let dismissed = value["dismissed"].array?.count ?? 0
            if value["notified"].bool == false {
                let reason = value["notice_error"].string ?? "it did not take the message"
                toast = Toast(text: "Done, but a manager was not told: \(reason)", isWarning: true)
            } else if let manager {
                toast = Toast(text: "Removed from \(state.displayName(manager))'s team")
            } else {
                toast = Toast(text: dismissed > 0 ? "Stopped managing" : "Removed from every team")
            }
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    /// Sets a chat's managers to exactly `managers`, oldest kept first; `[]`
    /// takes it out of every team. The server refuses a cycle, changing
    /// nothing, and the toast says why. True once changed, told or not.
    @discardableResult
    func setManagers(topic: String, _ managers: [String]) async -> Bool {
        let args: [String: JSON] = ["topic": .string(topic), "managers": .array(managers.map(JSON.string))]
        switch await request("agents", "managers", .object(args)) {
        case .done(let value):
            Haptics.success()
            if value["notified"].bool == false {
                let reason = value["notice_error"].string ?? "it did not take the message"
                toast = Toast(text: "Managers changed, but a manager was not told: \(reason)", isWarning: true)
            } else {
                let count = managers.count
                toast = Toast(text: count == 0 ? "No managers" : count == 1 ? "Managed by \(state.displayName(managers[0]))" : "\(count) managers")
            }
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    /// Names a chat's agent for every app; an empty name restores its own
    /// title. The new title arrives with the chat's next topic event.
    func rename(topic: String, to name: String) async {
        renaming.insert(topic)
        defer { renaming.remove(topic) }
        switch await request("agents", "rename", ["topic": .string(topic), "name": .string(name)]) {
        case .done:
            Haptics.success()
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        }
    }

    /// Ends a chat's agent process with the provider's signal; nothing is typed
    /// to the agent or added to the chat. Its conversation stays and resumes
    /// with the next prompt.
    func stop(topic: String) async {
        stopping.insert(topic)
        defer { stopping.remove(topic) }
        switch await request("agents", "stop", ["topic": .string(topic)]) {
        case .done:
            Haptics.success()
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        }
    }

    /// Ends a chat's agent's current turn, as Escape does in its terminal; the
    /// agent keeps running and nothing is added to the chat. Its topic event
    /// then shows it ready. One request at a time per chat.
    func interrupt(topic: String) async {
        guard interrupting.insert(topic).inserted else { return }
        defer { interrupting.remove(topic) }
        switch await request("agents", "interrupt", ["topic": .string(topic)]) {
        case .done:
            Haptics.success()
            interrupted[topic] = Date()
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        }
    }

    /// Mutes or unmutes a chat's agent for every app: a muted agent's chat
    /// still updates and counts unread, but notifies no one except for its
    /// alerts. The chat's topic event brings the change.
    func setMuted(topic: String, _ muted: Bool) async {
        guard muting.insert(topic).inserted else { return }
        defer { muting.remove(topic) }
        switch await request("agents", "mute", ["topic": .string(topic), "muted": .bool(muted)]) {
        case .done:
            Haptics.success()
            toast = Toast(text: muted ? "Muted \(state.displayName(topic))" : "Unmuted \(state.displayName(topic))")
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have changed; the chat shows which.", isError: true)
        }
    }

    /// Keeps a chat's conversation from auto-delete, or no longer, for every
    /// app. The chat's topic event brings the change; history is read again
    /// for its entries. Never resent.
    func setKept(topic: String, _ kept: Bool) async {
        await keep(key: topic, args: ["topic": .string(topic), "kept": .bool(kept)], name: state.displayName(topic), kept, where: "the chat")
    }

    /// Keeps a history entry's conversation from auto-delete, or no longer: by
    /// its chat when it has one here, otherwise by its conversation key.
    func setKept(_ entry: HistoryEntry, _ kept: Bool) async {
        if let topic = entry.topic, state.topics[topic] != nil { return await setKept(topic: topic, kept) }
        guard !entry.conversationKey.isEmpty else { return }
        await keep(
            key: entry.conversationKey, args: ["conversation_key": .string(entry.conversationKey), "kept": .bool(kept)],
            name: entry.title, kept, where: "History")
    }

    /// Makes a chat's conversation go once idle for the server's
    /// `ephemeral_after_ms`, or no longer, for every app; making it ephemeral
    /// stops keeping it. The chat's topic event brings the change. Never resent.
    func setEphemeral(topic: String, _ ephemeral: Bool) async {
        guard keeping.insert(topic).inserted else { return }
        let outcome = await request(
            "agents", "ephemeral", ["topic": .string(topic), "ephemeral": .bool(ephemeral)], timeout: 20)
        keeping.remove(topic)
        let name = state.displayName(topic)
        switch outcome {
        case .done:
            Haptics.success()
            toast = Toast(text: ephemeral ? "\(name) deletes after \(ephemeralAfter) idle" : "\(name) is no longer ephemeral")
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have changed; the chat shows which.", isError: true)
        }
        if case .failed = outcome { return }
        if !history.isEmpty { await refreshHistory() }
    }

    /// How long an ephemeral chat stays idle before it goes, in words: "30 min".
    var ephemeralAfter: String {
        Self.idleWords(launchOptions?.ephemeralAfterMs ?? 30 * 60_000)
    }

    nonisolated static func idleWords(_ ms: Int64) -> String {
        let minutes = max(1, Int((ms + 30_000) / 60_000))
        if minutes % (24 * 60) == 0 { return "\(minutes / (24 * 60)) d" }
        if minutes % 60 == 0 { return "\(minutes / 60) h" }
        return "\(minutes) min"
    }

    private func keep(key: String, args: [String: JSON], name: String, _ kept: Bool, where shown: String) async {
        guard keeping.insert(key).inserted else { return }
        let outcome = await request("agents", "keep", .object(args), timeout: 20)
        keeping.remove(key)
        switch outcome {
        case .done:
            Haptics.success()
            toast = Toast(text: kept ? "Keeping \(name)" : "No longer keeping \(name)")
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have changed; \(shown) shows which.", isError: true)
        }
        if case .failed = outcome { return }
        if !history.isEmpty { await refreshHistory() }
    }

    /// Gives a chat a picture for every app: an emoji, a square JPEG, or
    /// neither to remove it. The chat's topic event brings it back.
    @discardableResult
    func setPicture(topic: String, emoji: String? = nil, image: Data? = nil) async -> Bool {
        var args: [String: JSON] = ["topic": .string(topic)]
        if let emoji { args["emoji"] = .string(emoji) }
        if let image {
            args["image"] = .string(image.base64EncodedString())
            args["mime"] = "image/jpeg"
            // Named by its content, as the server names it, so it shows without a download.
            blobs.store(id: "avatar-" + SHA256Hex.of(image), data: image, mime: "image/jpeg")
        }
        switch await request("agents", "avatar", .object(args)) {
        case .done:
            Haptics.success()
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    /// What a chat's agent records about its model, context, and usage, or why
    /// it could not be read.
    func agentInfo(topic: String) async -> Result<AgentInfo, AgentInfoFailure> {
        switch await request("agents", "info", ["topic": .string(topic)]) {
        case .done(let value):
            guard let info = try? value.decode(AgentInfo.self) else {
                return .failure(AgentInfoFailure(message: "Muxscope's answer could not be read."))
            }
            return .success(info)
        case .failed(let message), .uncertain(let message):
            return .failure(AgentInfoFailure(message: message))
        }
    }

    struct AgentInfoFailure: Error {
        var message: String
    }

    enum SlashCommands: Equatable {
        case loading
        case loaded([SlashCommand], at: Date)
        case failed(at: Date)
    }

    /// A chat's slash commands while fresh: ten minutes once loaded, a
    /// minute after a failure; nil when they are to be fetched again.
    func slashCommands(topic: String) -> SlashCommands? {
        switch commandLists[topic] {
        case .loaded(_, let at) where Date().timeIntervalSince(at) < 600: commandLists[topic]
        case .failed(let at) where Date().timeIntervalSince(at) < 60: commandLists[topic]
        case .loading: .loading
        default: nil
        }
    }

    /// Fetches a chat's slash commands unless fresh ones are at hand.
    func loadSlashCommands(topic: String) {
        guard slashCommands(topic: topic) == nil else { return }
        commandLists[topic] = .loading
        Task { @MainActor in
            switch await request("agents", "commands", ["topic": .string(topic)]) {
            case .done(let value):
                commandLists[topic] = (try? value.decode(SlashCommandList.self))
                    .map { .loaded($0.commands, at: Date()) } ?? .failed(at: Date())
            case .failed, .uncertain:
                commandLists[topic] = .failed(at: Date())
            }
        }
    }

    /// Resumes an exited conversation from history; nothing is retried.
    @discardableResult
    func resume(_ entry: HistoryEntry) async -> Bool {
        resumingConversations.insert(entry.conversationKey)
        if let topic = entry.topic { resumingTopics.insert(topic) }
        Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: 60_000_000_000)
            self?.resumed(entry)
        }
        switch await request("agents", "resume", ["id": .string(entry.id)], timeout: 90) {
        case .done:
            Haptics.success()
            toast = Toast(text: "Resuming \(entry.title)")
            if let topic = entry.topic, state.messages[ChatState.key(topic)]?.isEmpty ?? true {
                awaitingHistory.insert(topic)
                // History may never come, such as for providers without transcripts.
                Task { @MainActor [weak self] in
                    try? await Task.sleep(nanoseconds: 30_000_000_000)
                    self?.awaitingHistory.remove(topic)
                }
            }
            await refreshHistory()
            return true
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have resumed; check before trying again.", isError: true)
        }
        resumed(entry)
        await refreshHistory()
        return false
    }

    /// Deletes the agents the owner confirmed deleting where they chose
    /// Delete, one after another: each stopped if live and idle, then gone
    /// with its chat, topics, and history; its files stay. Nothing is sent
    /// into a chat or retried. One toast says how it went; true when all went.
    @discardableResult
    func delete(_ deletions: [AgentDeletion]) async -> Bool {
        guard !deletions.isEmpty else { return true }
        for deletion in deletions { deletingAgents.insert(deletion.id) }
        defer { for deletion in deletions { deletingAgents.remove(deletion.id) } }
        var deleted: [AgentDeletion] = []
        var refusal: String?
        for deletion in deletions {
            // A live agent is stopped first, which takes the server a while.
            switch await request("agents", "delete", .object(deletion.args), timeout: 200) {
            case .done:
                deleted.append(deletion)
                history.removeAll { $0.id == deletion.id }
                // Its chat is gone: never left open with a composer that would send elsewhere.
                if let topic = deletion.args["topic"]?.string {
                    if wide, selection == .topic(topic) { selection = nil }
                    path.removeAll { $0 == .topic(topic) }
                }
            case .failed(let message):
                refusal = refusal ?? message
            case .uncertain(let message):
                refusal = refusal ?? "\(message) It may have been deleted; check before trying again."
            }
        }
        let text = AgentDeletion.outcome(deleted: deleted, of: deletions.count, error: refusal)
        if refusal == nil {
            Haptics.success()
            toast = Toast(text: text)
        } else {
            Haptics.error()
            toast = Toast(text: text, isError: true)
        }
        await refreshHistory()
        return refusal == nil
    }

    func resumed(_ entry: HistoryEntry) {
        resumingConversations.remove(entry.conversationKey)
        if let topic = entry.topic { resumingTopics.remove(topic) }
    }

    /// A chat's state as this device shows it: one it just resumed is starting.
    func shownState(_ topic: Topic) -> AgentState {
        topic.state == .exited && resumingTopics.contains(topic.id) ? .starting : topic.state
    }

    /// A history entry as its chat's newer topic events and this device's
    /// resuming show it: kept or not, and when auto-delete removes it.
    func shown(_ entry: HistoryEntry) -> HistoryEntry {
        entry.following(
            entry.topic.flatMap { listing.topics[$0] }, resuming: resumingConversations.contains(entry.conversationKey))
    }

    /// What `keeping` holds while a history entry is being kept: its chat, or its conversation key.
    func keepKey(_ entry: HistoryEntry) -> String {
        entry.topic.flatMap { listing.topics[$0] != nil ? $0 : nil } ?? entry.conversationKey
    }

    func shownState(_ entry: HistoryEntry) -> AgentState {
        entry.exited && resumingConversations.contains(entry.conversationKey) ? .starting : entry.state
    }

    /// New agents still without a chat in a project.
    func startingAgents(in project: String) -> [PendingAgent] {
        launches.starting(in: project)
    }

    /// Gives new chats to the agents this device started, and opens the
    /// first, unless the owner opened another chat since starting it.
    func arriveLaunches() {
        var next = launches
        let open = next.arrive(state.launchChats, opens: chatsOpened)
        if next != launches { launches = next }
        guard let open else { return }
        // Over a project's screen, so going back returns to it.
        if case .topic = current { show(.topic(open)) } else { push(.topic(open)) }
    }
}
