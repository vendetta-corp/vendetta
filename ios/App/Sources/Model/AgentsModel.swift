import Foundation
import VendettaKit
import SwiftUI
import UIKit

extension AppModel.Toast {
    /// A toast in the kit's words, tone and time.
    init(_ said: AgentToast) {
        self.init(text: said.text, isError: said.tone == "error", isWarning: said.tone == "warning", stays: said.stays)
    }
}

/// Agents: history, the overview, project files, references, new agents, and
/// each agent's actions.
extension AppModel {
    // MARK: Agents

    /// The project lists title `title`: one another person shares names its sharer (`ProjectGroup.title`).
    func projectGroup(_ title: String) -> ProjectGroup? { listing.roll.groups[title] }

    /// Whether New agent starts one in the project titled `title`: at its sharer's only while they answer.
    func startsAgents(in title: String) -> Bool { projectGroup(title)?.startsAgents ?? true }

    /// Whether a project runs in a sandbox, as its group or its record says.
    func isSandboxProject(_ name: String) -> Bool {
        // By its chats' sandbox, or with none yet, by its record starting in one.
        projectGroup(name)?.sandbox != nil
            || record(name).map { record in record.places.first { $0.place == record.defaultPlace }?.kind == .sandbox } ?? false
    }

    /// Whether to speak of panes and Agents windows for a project: only for
    /// the admin's own projects on this host. A sandbox project, or a
    /// person with only the apps, gets plain words.
    func speaksTerminal(_ project: String?) -> Bool {
        guard state.admin else { return false }
        return project.map { projectGroup($0)?.sharedBy == nil && !isSandboxProject($0) } ?? true
    }

    /// What resuming a conversation does, in words for whoever reads it.
    func resumeWording(_ project: String?) -> String {
        if speaksTerminal(project) {
            return "Restores the conversation in a new pane of \(project ?? "its project")'s Agents window."
        }
        return "Resumes the conversation in \(project ?? "its project")."
    }

    /// A harness's name as the kit words it. Reading `harnesses` here redraws
    /// a view that asks once the list changes.
    func harnessName(_ id: String) -> String {
        _ = harnesses
        return KnownHarnesses.name(id)
    }

    /// Live and exited conversations, as Vendetta's activity history lists them.
    @discardableResult
    func refreshHistory(timeout: Double = 45) async -> Bool {
        switch await request("agents", "history", ["etag": .string(historyEtag ?? "")], timeout: timeout) {
        case .done(let value):
            if value["unchanged"].bool != true || historyEtag == nil { history = HistoryEntry.list(value["value"]) }
            historyEtag = value["etag"].string
            historyError = nil
            historyLoaded = true
            return true
        case .failed(let message), .uncertain(let message):
            historyError = message
            historyLoaded = true
            return false
        }
    }

    /// The projects' colours; a failure keeps the last ones shown.
    func refreshColors() async {
        switch await request("agents", "project_colors") {
        case .done(let value):
            if let read = try? value.decode(WireProjectColors.self), read != colors { colors = read }
        case .failed, .uncertain:
            break
        }
    }

    // MARK: Project files

    /// Every project's vendetta.toml and its agents' states.
    func refreshProjectFiles() async {
        if case .done(let value) = await request("agents", "project_files") {
            // Not through the state: a read changes nothing the chats show.
            let files = ProjectFiles(json: value)
            if files != projectFiles { projectFiles = files }
        }
    }

    /// Trusts or untrusts a project file's folder as the owner was shown it.
    func trust(_ file: ProjectFile, _ trusted: Bool = true) async {
        await decide(file.id, "trust_project", file.trust(trusted), done: trusted ? "Trusted \(file.project)" : "No longer trusting \(file.project)")
    }

    /// Approves an agent or schedule the trusted file added, as the owner was shown it.
    func approve(_ item: ProjectFile.Pending, in file: ProjectFile) async {
        await decide(file.id + "#" + item.kind + ":" + item.id, "approve_project_item", file.approve(item), done: "Approved \(item.id)")
    }

    /// Starts a paused or failed declared agent, by its file or by what its chat says declares it.
    func startDeclared(_ agent: ProjectFile.Agent, in file: ProjectFile) async {
        await decide(file.id + "#" + agent.id, "start_declared", file.start(agent), done: "Starting \(agent.id)")
    }

    func startDeclared(_ declared: WireDeclared) async {
        let file = ProjectFile.id(folder: declared.folder, worker: declared.worker)
        await decide(file + "#" + declared.id, "start_declared", ProjectFile.start(declared), done: "Starting \(declared.id)")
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
                toast = Toast(text: Kit.constants.changedMessage, isError: true)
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
        /// Looked for once the chat is read, as one drawn from the message log is only then.
        var anchor: String?
    }

    /// Opens what a reference link names: its chat, as the linking message's
    /// `refs` say, or a chat here is known by, or else the server finds, and
    /// with an anchor the newest reply carrying it, which the chat
    /// scrolls to and highlights. A reply it cannot find opens the chat at its
    /// end; a chat it cannot find opens nothing. Either says so in a toast.
    /// `from` is the chat the link was tapped in: another chat opens over it,
    /// so going back returns there.
    func openReference(_ reference: Reference, refs: [WireRef]? = nil, from: String? = nil) async {
        let tapped = here()
        // Asked of the server, it may take a while: the owner may have gone elsewhere.
        guard let topic = await chat(for: reference, refs: refs), stayed(tapped) else { return }
        var target = ReferenceTarget(topic: topic, message: nil)
        if let anchor = reference.anchor {
            if state.drawsLog(topic) {
                target.anchor = anchor
            } else {
                target.message = reply(anchored: anchor, in: topic)
            }
        }
        referenceTarget = target
        if case .topic(topic)? = current { return closeCovers() }
        if let from, case .topic(from)? = current { push(.topic(topic)) } else { show(.topic(topic)) }
    }

    /// The reply an anchor names in a chat, or nil with a toast that says so.
    func reply(anchored anchor: String, in topic: String) -> String? {
        let message = state.reply(anchored: anchor, in: topic)
        if message == nil { toast = Toast(text: "Couldn't find that reply; showing the latest.", isError: true) }
        return message
    }

    /// The chat a reference link names, or nil with a toast saying why. One
    /// no chat here is known by, as a link written before links read the same
    /// everywhere, the server finds.
    private func chat(for reference: Reference, refs: [WireRef]?) async -> String? {
        if let topic = state.topic(for: reference, linkedFrom: refs) { return topic }
        // A tap often wakes the app before its connection is back, so a request
        // no answer came to is asked again; an answer, a refusal too, ends it.
        let deadline = Date().addingTimeInterval(30)
        var named: Date?
        while Date() < deadline {
            if isOnline {
                switch await request("agents", "conversation", ["hash": .string(reference.hash)], timeout: 8) {
                case .done(let value):
                    let topic = value["topic"].string
                    if let topic, state.topics[topic] != nil { return topic }
                    // Its `topic` event may be on its way; a chat this phone is never told of can't open here.
                    let since = named ?? Date()
                    named = since
                    if topic == nil || Date().timeIntervalSince(since) >= 5 {
                        toast = Toast(text: value["reason"].string ?? "Vendetta can't find that conversation", isError: true)
                        return nil
                    }
                case .failed(let message) where message != Self.words.offline:
                    toast = Toast(text: message, isError: true)
                    return nil
                case .failed, .uncertain:
                    break
                }
            }
            try? await Task.sleep(nanoseconds: 500_000_000)
            if let topic = state.topic(for: reference, linkedFrom: refs) { return topic }
        }
        toast = Toast(text: "Couldn't reach Vendetta to open that conversation", isError: true)
        return nil
    }

    /// The chat scrolled to the reply a reference opened.
    func reachedReference(_ id: UUID) {
        if referenceTarget?.id == id { referenceTarget = nil }
    }

    /// What the message box can @mention: every chat, and the open tasks. History supplies the harness a chat lacks.
    /// In a `group` its agents go by their names there, and what would read as one of them is left out.
    func mentionable(in group: (topic: String, members: [MemberRow])? = nil) -> Mentionable {
        let listing = listing
        let joined = Set(group?.members.compactMap(\.topic) ?? [])
        let chats = listing.topics.values.compactMap { topic -> MentionChat? in
            let master = topic.id == listing.list.master
            guard topic.groupChat == nil, !joined.contains(topic.id) else { return nil }
            // One Master, as the list has it.
            guard master || !topic.master else { return nil }
            let manager = topic.managers.lazy.compactMap { $0 == topic.id ? nil : listing.topics[$0] }.first { !$0.master }
            return MentionChat(
                topic: topic.id, title: master ? "Master" : topic.title, project: topic.group.flatMap { listing.groups[$0] == nil ? nil : $0 },
                projectTitle: listing.projectName(topic), computer: place(of: topic)?.full ?? "", manager: manager?.title ?? "",
                harness: (topic.provider ?? historyProvider(for: topic.id)).map(harnessName) ?? "",
                state: (topic.start == nil ? topic.state : .starting).rawValue, activeMs: listing.lastActive(topic))
        }
        let open = (tasks?.tasks ?? []).filter { $0.status != .done && $0.status != .canceled }
        let sections = listing.list.sections.map(\.id)
        guard let group else { return Mentionable(sections: sections, chats: chats, tasks: open) }
        let offered = Set(
            chat.offered(in: group.topic, chats.map { .agent(topic: $0.topic, name: $0.title) } + open.map(Mention.task)).map {
                "\($0.kind) \($0.id)"
            })
        return Mentionable(
            sections: sections, chats: chats.filter { offered.contains("agent \($0.topic)") },
            tasks: open.filter { offered.contains("task \($0.id)") })
    }

    /// The projects a new agent can start in, and what it can run with.
    func refreshProjects() async {
        async let options: Void = refreshLaunchOptions()
        switch await request("agents", "projects", ["etag": .string(projectsEtag ?? "")]) {
        case .done(let value):
            if value["unchanged"].bool != true || projectsEtag == nil { projects = ProjectSession.list(value["value"]) }
            projectsEtag = value["etag"].string
            projectsLoaded = true
            projectsError = nil
        case .failed(let message), .uncertain(let message):
            projectsError = message
        }
        await options
    }

    /// The record a project's screen shows: by its group's record, else by name; none for another person's.
    func record(_ project: String) -> ProjectSession? {
        let group = projectGroup(project)
        guard group?.sharedBy == nil else { return nil }
        let id = group?.projectId
        return projects.first { $0.record != nil && ($0.record == id || $0.name == project) }
    }

    /// Sets a project record's name, colour, and default place, each given
    /// one that differs (`project_set`), then reads the projects and colours
    /// again; a refusal or an unknown outcome says so in a toast.
    @discardableResult
    func setProject(_ project: ProjectSession, name: String? = nil, color: UInt32? = nil, defaultPlace: String? = nil) async -> Bool {
        guard let id = project.record else { return false }
        var args: [String: JSON] = ["id": .string(id)]
        if let name = name?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty, name != project.name {
            args["name"] = .string(name)
        }
        if let color, color != project.color { args["color"] = .number(Double(color)) }
        if let defaultPlace, defaultPlace != project.defaultPlace { args["default_place"] = .string(defaultPlace) }
        guard args.count > 1 else { return true }
        let outcome = await request("agents", "project_set", .object(args), timeout: 20)
        if case .done = outcome { Haptics.success() } else { Haptics.error() }
        say("project_set", outcome)
        async let colors: Void = refreshColors()
        await refreshProjects()
        await colors
        if case .done = outcome { return true }
        return false
    }

    /// The project's screens follow its new name.
    func renamedProject(from old: String, to new: String) {
        let renamed = { (route: Route) -> Route in
            switch route {
            case .project(old): .project(new)
            case .projectTasks(old): .projectTasks(new)
            case .projectSchedules(old): .projectSchedules(new)
            default: route
            }
        }
        selection = selection.map(renamed)
        widened = widened.map(renamed)
        path = path.map(renamed)
        stacks = stacks.mapValues { $0.map(renamed) }
    }

    /// The `create` argument a new agent's photos and voice notes go in, as a send's attachments.
    static let createAttachmentsKey = "attachments"

    /// What a new agent can run with, and what a manager's agents run with
    /// unless it chose.
    func refreshLaunchOptions() async {
        if case .done(let value) = await request("agents", "options"), let options = LaunchOptions(value, harnesses: harnesses) {
            launchOptions = options.naming(from: launchOptions)
            refreshMenus(feeds.keys)
        }
    }

    /// What a new agent's form chooses from.
    var newAgentKnown: NewAgentForm.Known {
        NewAgentForm.Known(
            projects: offeredProjects, listed: projectsLoaded,
            sandboxed: Set(listing.groups.values.filter { $0.sharedBy == nil && $0.sandbox != nil }.map(\.name)),
            away: Set(listing.groups.values.filter { !$0.startsAgents }.map(\.id)), options: launchOptions, harnesses: harnesses,
            runWorkers: workers.filter { $0.run != nil }.map(\.name), own: ownWorkerName)
    }

    /// Starts an agent as its form says: `launch` is `NewAgentForm.create`, the project, place, harness, login, model,
    /// effort, and team it names. Vendetta answers at once
    /// with its new chat, which opens here and shows how the start goes; a
    /// refusal starts nothing. A manager starts with `members` as its team and
    /// is briefed with `task`. An agent's `prompt` is its
    /// first message, shown in the chat at once and sent once it takes input,
    /// with `attachments`: photos, files or a voice note, as a manager's `task` has them too. An `ephemeral` one goes
    /// once idle for the server's `ephemeral_after_ms`. `from` is where Start was tapped, when it was before this.
    @discardableResult
    func startAgent(
        _ launch: [String: JSON], manager: Bool = false, members: [String] = [], task: String = "", prompt: String = "",
        ephemeral: Bool = false, attachments: [OutgoingAttachment] = [], inTeam: String? = nil, from: PushFrom? = nil
    ) async -> Bool {
        var args = launch
        let task = task.trimmingCharacters(in: .whitespacesAndNewlines)
        let prompt = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        if !manager && !prompt.isEmpty { args["prompt"] = .string(prompt) }
        if ephemeral { args["ephemeral"] = true }
        // A manager's chat: the new agent, or sub-manager, starts in its team.
        if let inTeam { args["in_team"] = .string(inTeam) }
        if !attachments.isEmpty { args[Self.createAttachmentsKey] = .array(attachments.map(\.wire)) }
        if manager {
            args["manager"] = true
            if !members.isEmpty { args["members"] = .array(members.map(JSON.string)) }
            if !task.isEmpty { args["task"] = .string(task) }
        }
        let asked = from ?? here()
        switch await request("agents", "create", .object(args)) {
        case .done(let value):
            Haptics.success()
            guard let created = try? value.decode(WireCreatedAgent.self) else {
                say("create", "unread")
                return false
            }
            opening = (created.topic, asked)
            openCreated()
            return true
        case .failed(let message):
            Haptics.error()
            // "harness_denied: claude may not run on mac: …" reads without its code.
            say("create", "failed", message)
        case .uncertain(let message):
            Haptics.error()
            say("create", "uncertain", message)
        }
        return false
    }

    /// Opens the chat Create answered with once it is listed, unless the owner
    /// went elsewhere meanwhile: over a project's screen, so going back returns to it.
    func openCreated() {
        guard let (topic, from) = opening, state.topics[topic] != nil else { return }
        opening = nil
        guard stayed(from) else { return }
        if case .topic = current { show(.topic(topic)) } else { push(.topic(topic)) }
    }

    /// Runs a failed start again in the same chat (`agents retry`); the chat
    /// shows the new start.
    func retryStart(topic: String) async {
        guard !retryingStarts.contains(topic) else { return }
        retryingStarts.insert(topic)
        defer { retryingStarts.remove(topic) }
        switch await request("agents", "retry", ["topic": .string(topic)]) {
        case .done:
            Haptics.success()
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        }
    }

    /// What the agents of the manager behind a chat run with, by provider.
    func teamChoices(topic: String) async -> Result<TeamChoices, AgentInfoFailure> {
        switch await request("agents", "team_choices", ["topic": .string(topic)]) {
        case .done(let value):
            guard let choices = TeamChoices(value) else {
                return .failure(AgentInfoFailure(message: "Vendetta's answer could not be read."))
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
        let name = harnessName(provider)
        switch await request("agents", "set_team_choice", TeamChoices.set(topic: topic, provider: provider, pick), timeout: 20) {
        case .done(let value):
            guard let choices = TeamChoices(value) else {
                Haptics.error()
                say("set_team_choice", "unread")
                return (nil, true)
            }
            Haptics.success()
            let project = state.topics[topic]?.group.flatMap { state.groups[$0] }.flatMap { $0.sharedBy == nil ? $0.name : nil }
            let fallback = launchOptions?.offer(provider, model: choices[provider].model, team: project ?? "", own: ownWorkerName).default
            say("set_team_choice", "done", subject: .about("\(state.displayName(topic))'s \(name)", detail: choices.summary(provider, fallback: fallback)))
            return (choices, false)
        case .failed(let message):
            Haptics.error()
            say("set_team_choice", "failed", message)
            return (nil, false)
        case .uncertain(let message):
            Haptics.error()
            say("set_team_choice", "uncertain", message)
            return (nil, true)
        }
    }

    /// Adds a manager to agents, which keep the managers they had; Vendetta
    /// tells the manager. True once the team changed, told or not.
    @discardableResult
    func assign(_ members: [String], to manager: String) async -> Bool {
        let args: [String: JSON] = ["manager": .string(manager), "members": .array(members.map(JSON.string))]
        switch await request("agents", "assign", .object(args)) {
        case .done(let value):
            Haptics.success()
            say("assign", "done", subject: .about(state.displayName(manager), count: UInt32(members.count), unnotified: Self.unnotified(value)))
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    /// Takes agents out of `manager`'s team, or without it out of every team,
    /// ending the teams of managers among `topics` that are in none; Vendetta
    /// tells their managers. True once done, told or not.
    @discardableResult
    func release(_ topics: [String], from manager: String? = nil) async -> Bool {
        var args: [String: JSON] = ["topics": .array(topics.map(JSON.string))]
        if let manager { args["manager"] = .string(manager) }
        switch await request("agents", "release", .object(args)) {
        case .done(let value):
            Haptics.success()
            let dismissed = value["dismissed"].array?.count ?? 0
            say(
                "release", "done",
                subject: .about(
                    manager.map(state.displayName) ?? "", on: manager != nil, detail: dismissed > 0 ? "dismissed" : "",
                    unnotified: Self.unnotified(value)))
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
            say(
                "managers", "done",
                subject: .about(managers.first.map(state.displayName) ?? "", count: UInt32(managers.count), unnotified: Self.unnotified(value)))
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

    /// Outcome of stopping an agent, distinguishing an already-in-flight stop and an uncertain reply.
    enum StopOutcome: Equatable {
        case done
        case alreadyStopping
        case failed(String)
        case uncertain(String)
    }

    /// Ends a chat's agent process with the provider's signal; nothing is typed
    /// to the agent or added to the chat. Its conversation stays and resumes
    /// with the next prompt.
    @discardableResult
    func stop(topic: String) async -> StopOutcome {
        guard stopping.insert(topic).inserted else { return .alreadyStopping }
        defer { stopping.remove(topic) }
        switch await request("agents", "stop", ["topic": .string(topic)], timeout: Self.runTimeout) {
        case .done(let value):
            // Still running: the chat's `stopping_ms` shows it stopping, then Force stop.
            if value["stopping"].bool != true { Haptics.success() }
            // Why what it was doing goes on without it.
            if let why = value["continues"].string { toast = Toast(text: why, isWarning: true) }
            return .done
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return .failed(message)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return .uncertain(message)
        }
    }

    /// Ends with SIGKILL the agent process a Stop reached that ran on; its
    /// conversation stays and resumes with the next prompt.
    func forceStop(topic: String) async {
        guard forceStopping.insert(topic).inserted else { return }
        defer { forceStopping.remove(topic) }
        switch await request("agents", "force_stop", ["topic": .string(topic)], timeout: Self.runTimeout) {
        case .done:
            Haptics.success()
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        }
    }

    /// Restarts a chat's agent: it stops, and its conversation resumes in the
    /// same chat on the harness build a launch starts now; `headless` switches
    /// it to headless (`true`) or a terminal (`false`), `login` to another login. True when the worker
    /// refused it as busy (working, or a question or approval open): the caller
    /// asks with `forceRestartPrompt()` or `forceSwitchPrompt`, then sends it
    /// with `force`.
    @discardableResult
    func restart(topic: String, force: Bool = false, headless: Bool? = nil, login: KitLoginEntry? = nil) async -> Bool {
        guard restarting.insert(topic).inserted else { return false }
        defer { restarting.remove(topic) }
        var args: [String: JSON] = ["topic": .string(topic)]
        if force { args["force"] = .bool(true) }
        if let headless { args["headless"] = .bool(headless) }
        if let login { args["login"] = ["provider": .string(login.provider), "source": .string(login.source)] }
        switch await request("agents", "restart", .object(args), timeout: Self.runTimeout) {
        case .done(let value):
            Haptics.success()
            let why = value["continues"].string ?? ""
            say("restart", "done", subject: .about(state.displayName(topic), detail: why, headless: headless, login: login?.label))
            return false
        case .failed(let message):
            if !force && restartOffersForce(message: message) { return true }
            Haptics.error()
            say("restart", "failed", message)
            return false
        case .uncertain(let message):
            Haptics.error()
            say("restart", "uncertain", message)
            return false
        }
    }

    /// The toast after an `agents` action, in the kit's words (`agent_action_toast`).
    func say(_ action: String, _ outcome: RequestOutcome, subject: ToastSubject = .about()) {
        switch outcome {
        case .done: say(action, "done", subject: subject)
        case .failed(let message): say(action, "failed", message, subject: subject)
        case .uncertain(let message): say(action, "uncertain", message, subject: subject)
        }
    }

    /// The toast after an `agents` action went as `outcome`: `done`, `failed`, `uncertain`, or `unread`.
    func say(_ action: String, _ outcome: String, _ message: String = "", subject: ToastSubject = .about()) {
        guard let said = agentActionToast(action: action, outcome: outcome, message: message, subject: subject) else { return }
        toast = Toast(said)
    }

    /// A team change's answer when a manager was not told: why.
    static func unnotified(_ value: JSON) -> String? {
        value["notified"].bool == false ? value["notice_error"].string ?? "it did not take the message" : nil
    }

    /// What a chat whose agent runs an older build of its harness says, such
    /// as "Claude 2.1.330 · update available"; nil while it runs the newest.
    func updateLine(_ topic: Topic?) -> String? {
        guard let topic, let stale = topic.staleBuild, topic.state != .exited else { return nil }
        let provider = historyProvider(for: topic.id) ?? ""
        return VendettaKit.updateLabel(provider: provider.isEmpty ? "Agent" : harnessName(provider), running: stale.running)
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
            // A group's agents say themselves that theirs stopped.
            if state.topics[topic]?.groupChat == nil { interrupted[topic] = Date() }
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
            say("mute", "done", subject: .about(state.displayName(topic), on: muted))
        case .failed(let message):
            Haptics.error()
            say("mute", "failed", message)
        case .uncertain(let message):
            Haptics.error()
            say("mute", "uncertain", message)
        }
    }

    /// Sets whether a manager's replies to its team's updates alert the owner,
    /// for the manager behind a chat. The managers' topic events bring the change.
    func setTeamUpdates(topic: String, _ on: Bool) async {
        guard teamUpdating.insert(topic).inserted else { return }
        defer { teamUpdating.remove(topic) }
        switch await request("agents", "set_team_updates", ["topic": .string(topic), "on": .bool(on)]) {
        case .done(let value):
            Haptics.success()
            say("set_team_updates", "done", subject: .about(state.displayName(topic), on: value["on"].bool ?? on))
        case .failed(let message):
            Haptics.error()
            say("set_team_updates", "failed", message)
        case .uncertain(let message):
            Haptics.error()
            say("set_team_updates", "uncertain", message)
        }
    }

    /// The global Manager updates setting, nil when the server can't say.
    func teamUpdatesSetting() async -> Bool? {
        guard case .done(let value) = await request("agents", "team_updates", [:]) else { return nil }
        return value["on"].bool
    }

    /// Sets the global Manager updates setting; the settled value, nil when it failed
    /// (a toast says so).
    func setTeamUpdatesSetting(_ on: Bool) async -> Bool? {
        switch await request("agents", "set_team_updates", ["on": .bool(on)]) {
        case .done(let value):
            Haptics.success()
            return value["on"].bool ?? on
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return nil
        }
    }

    /// Snoozes a chat until `until`, or brings it back with nil, for every
    /// app (docs/app-protocol.md, Chat lifecycle). The chat's topic event brings the change.
    func setSnoozed(topic: String, until: Date?) async {
        let outcome: RequestOutcome
        if let until {
            let ms = Double((until.timeIntervalSince1970 * 1000).rounded())
            outcome = await request("agents", "snooze", ["topic": .string(topic), "until_ms": .number(ms)])
        } else {
            outcome = await request("agents", "unsnooze", ["topic": .string(topic)])
        }
        finish(lifecycle: outcome)
    }

    /// Settles a chat, or brings it back, for every app. The chat's topic event brings the change.
    func setSettled(topic: String, _ settled: Bool) async {
        finish(lifecycle: await request("agents", settled ? "settle" : "unsettle", ["topic": .string(topic)]))
    }

    private func finish(lifecycle outcome: RequestOutcome) {
        switch outcome {
        case .done: Haptics.success()
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        }
    }

    /// Reorders one row's siblings, `topics` in their new order, for every
    /// app: shown moved at once and held until the reply, before which the
    /// server sends its new list (docs/app-protocol.md, Chat list); then the
    /// server's newest list shows, the old order again when it refused.
    func reorderAgents(_ topics: [String]) async {
        guard !topics.isEmpty else { return }
        holdList(listMoved(list: listing.list, topics: topics))
        let result = await request("agents", "reorder", ["topics": .array(topics.map { .string($0) })])
        releaseList()
        switch result {
        case .done:
            Haptics.select()
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        }
    }

    /// Pins or unpins a chat's agent for every device: shown at once, put
    /// back when the server refuses; its `pinned` event brings the rest.
    func setPinned(topic: String, _ pinned: Bool) async {
        // Its row moves at once, held until the reply, as a reorder's does.
        let band: KitBand = listing.topics[topic]?.state == .exited ? .exited : .live
        holdList(listPinMoved(list: listing.list, topic: topic, pinned: pinned, band: band))
        await pin(change: { $0.set(agent: topic, pinned: pinned) }, "agents", ["topic": .string(topic), "pinned": .bool(pinned)])
        releaseList()
    }

    /// Pins, moves, or unpins a project for every device: `before` the pinned
    /// project to put it in front of, the project's own name to move it last.
    func setPinned(project: String, _ pinned: Bool, before: String? = nil) async {
        var args: [String: JSON] = ["project": .string(project), "pinned": .bool(pinned)]
        if let before { args["before"] = .string(before) }
        await pin(change: { $0.set(project: project, pinned: pinned, before: before) }, "projects", args)
    }

    /// Moves a pinned project as a list's move does: from `from` to before the
    /// one at `to` in `projects` as they were, or last.
    func movePinnedProject(_ projects: [String], from: IndexSet, to: Int) async {
        guard let first = from.first, from.count == 1, projects.indices.contains(first) else { return }
        let moved = projects[first]
        guard to != first && to != first + 1 else { return }
        await setPinned(project: moved, true, before: to < projects.count ? projects[to] : moved)
    }

    private func pin(change: (inout Pins) -> Void, _ type: String, _ args: [String: JSON]) async {
        let previous = pins
        var next = previous
        change(&next)
        guard next != previous else { return }
        Haptics.select()
        setLocalPins(next)
        switch await request(type, "pin", .object(args)) {
        case .done(let value):
            setLocalPins(
                Pins(
                    agents: value["agents"].array?.compactMap(\.string) ?? next.agents,
                    projects: value["projects"].array?.compactMap(\.string) ?? next.projects))
        case .failed(let message), .uncertain(let message):
            if pins == next { setLocalPins(previous) }
            Haptics.error()
            toast = Toast(text: message, isError: true)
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
            say("ephemeral", "done", subject: .about(name, on: ephemeral, detail: ephemeralAfter))
        case .failed(let message):
            Haptics.error()
            say("ephemeral", "failed", message)
        case .uncertain(let message):
            Haptics.error()
            say("ephemeral", "uncertain", message)
        }
        if case .failed = outcome { return }
        if !history.isEmpty { await refreshHistory() }
    }

    /// How long an ephemeral chat stays idle before it goes, in words: "30 min".
    var ephemeralAfter: String {
        Self.idleWords(launchOptions?.ephemeralAfterMs ?? 30 * 60_000)
    }

    nonisolated static func idleWords(_ ms: Int64) -> String { agentIdleWords(ms: ms) }

    private func keep(key: String, args: [String: JSON], name: String, _ kept: Bool, where shown: String) async {
        guard keeping.insert(key).inserted else { return }
        let outcome = await request("agents", "keep", .object(args), timeout: 20)
        keeping.remove(key)
        switch outcome {
        case .done:
            Haptics.success()
            say("keep", "done", subject: .about(name, on: kept))
        case .failed(let message):
            Haptics.error()
            say("keep", "failed", message)
        case .uncertain(let message):
            Haptics.error()
            say("keep", "uncertain", message, subject: .about(name, detail: shown))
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

    /// Moves the running agent behind a chat to another model or effort; the
    /// toast says what it runs on now, or when it will, or why not. Never resent.
    func setAgentChoice(topic: String, _ pick: LaunchPick, choices: LaunchChoices? = nil) async -> Bool {
        switch await request("agents", "set_choice", AgentChoice.set(topic: topic, pick), timeout: 20) {
        case .done(let value):
            guard let change = try? value.decode(WireAgentChoiceChange.self) else {
                Haptics.error()
                say("set_choice", "unread")
                return false
            }
            let switching = change.switching == true
            if switching { Haptics.select() } else { Haptics.success() }
            say("set_choice", "done", subject: .about(on: switching, detail: AgentChoice.summary(change, choices: choices)))
            return true
        case .failed(let message):
            Haptics.error()
            say("set_choice", "failed", message)
            return false
        case .uncertain(let message):
            Haptics.error()
            say("set_choice", "uncertain", message)
            return false
        }
    }

    /// What a chat's agent records about its model, context, and usage, or why
    /// it could not be read.
    func agentInfo(topic: String) async -> Result<AgentInfo, AgentInfoFailure> {
        switch await request("agents", "info", ["topic": .string(topic)]) {
        case .done(let value):
            guard let info = try? value.decode(AgentInfo.self) else {
                return .failure(AgentInfoFailure(message: "Vendetta's answer could not be read."))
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
                commandLists[topic] = SlashCommandList(json: value)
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
        switch await request("agents", "resume", ["id": .string(entry.id)], timeout: Self.runTimeout) {
        case .done:
            Haptics.success()
            say("resume", "done", subject: .about(entry.title))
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
            say("resume", "failed", message)
        case .uncertain(let message):
            Haptics.error()
            say("resume", "uncertain", message)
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
        var deleted: [DeletedChat] = []
        var waiting: [WaitingChat] = []
        var stayed: [StayedChat] = []
        for deletion in deletions {
            // A live agent is stopped first, which takes the server a while.
            // `waits`: this app shows a deletion that waits for its computer.
            let args = deletion.args.merging(["waits": .bool(true)]) { $1 }
            switch await request("agents", "delete", .object(args), timeout: Self.runTimeout) {
            case .done(let value) where value["waits"].bool == true:
                // Its computer is off: the chat stays, and says so itself.
                let kept = deletion.args["topic"]?.string.flatMap { state.topics[$0]?.kept } ?? false
                waiting.append(deletion.waits(for: value["computer"].string, kept: kept))
            case .done(let value):
                // Why what it was doing goes on without it.
                deleted.append(deletion.deleted(continues: value["continues"].string))
                history.removeAll { $0.id == deletion.id }
                // Its chat is gone: never left open with a composer that would send elsewhere.
                if let topic = deletion.args["topic"]?.string {
                    deletedChats.insert(topic)
                    discard(draft: topic)
                    if wide, selection == .topic(topic) { selection = nil }
                    path.removeAll { $0 == .topic(topic) }
                }
            case .failed(let message):
                stayed.append(deletion.stayed(message))
            case .uncertain(let message):
                let why = agentActionToast(action: "delete", outcome: "uncertain", message: message, subject: .about())?.text
                stayed.append(deletion.stayed(why ?? message, uncertain: true))
            }
        }
        let said = AgentDeletion.outcome(deleted: deleted, waiting: waiting, stayed: stayed)
        if stayed.isEmpty { Haptics.success() } else { Haptics.error() }
        toast = Toast(said)
        await refreshHistory()
        return stayed.isEmpty
    }

    /// Takes back a chat's deletion that waits for its computer; or, once that computer refused
    /// it, puts its note away. Never resent.
    func takeBackDeletion(topic: String) async {
        guard takingBack.insert(topic).inserted else { return }
        let refused = state.topics[topic]?.deletion?.state == "refused"
        let outcome = await request("agents", "take_back_deletion", ["topic": .string(topic)], timeout: 20)
        takingBack.remove(topic)
        if case .done = outcome { Haptics.success() } else { Haptics.error() }
        say("take_back_deletion", outcome, subject: .about(state.displayName(topic), on: refused))
    }

    /// Outcome of `agents move`.
    enum MoveOutcome: Equatable {
        case done
        case failed(reason: String?, message: String)
        case uncertain(message: String)
    }

    /// Cancels move status polls and drops moving state for one chat, or all chats when `topic` is nil.
    func clearMoving(topic: String? = nil) {
        if let topic {
            movePolls.removeValue(forKey: topic)?.cancel()
            movingChats.removeValue(forKey: topic)
            return
        }
        for task in movePolls.values { task.cancel() }
        movePolls.removeAll()
        movingChats.removeAll()
    }

    /// Moves a chat to another linked computer, or checks how a move stands when `to` is nil.
    func moveAgent(
        topic: String, to: String? = nil, from: String? = nil, knowing: String? = nil,
        project: String? = nil, onlyMoving: Bool = false, stop: String? = nil
    ) async -> MoveOutcome {
        var args: [String: JSON] = ["topic": .string(topic)]
        if let to { args["to"] = .string(to) }
        if let knowing { args["knowing"] = .string(knowing) }
        if let project { args["project"] = .string(project) }
        if onlyMoving { args["only_moving"] = .bool(true) }
        if let stop { args["stop"] = .string(stop) }
        let id = UUID().uuidString
        let outcome = await request(
            ["type": "agents", "action": "move", "args": .object(args)],
            id: id, timeout: to != nil ? 100 : 35)
        let refusal = refusals.removeValue(forKey: id)?.rawValue
        let schedulePoll = {
            self.movePolls.removeValue(forKey: topic)?.cancel()
            self.movePolls[topic] = Task { [weak self] in
                try? await Task.sleep(nanoseconds: ChatMove.movePollNs)
                guard !Task.isCancelled, let self, self.movingChats[topic] != nil else { return }
                _ = await self.moveAgent(topic: topic)
            }
        }
        switch outcome {
        case .done(let value):
            let state = value["state"].string
            let computer = value["computer"].string ?? to ?? ""
            let waiting = value["waiting"].string
            let trouble = value["trouble"].string
            let prevFrom = movingChats[topic]?.from
            movePolls.removeValue(forKey: topic)?.cancel()
            if state == "moving" || state == "waiting" {
                let rawFrom = from ?? prevFrom
                let cleanFrom = (rawFrom != nil && rawFrom != computer) ? rawFrom : nil
                movingChats[topic] = MovingChat(
                    to: computer, from: cleanFrom, state: state, waiting: waiting, trouble: trouble)
                schedulePoll()
            } else {
                movingChats.removeValue(forKey: topic)
            }
            return .done
        case .failed(let message):
            if message == "Unsupported agent action" {
                moveUnsupported = true
            } else if movingChats[topic] != nil && !moveUnsupported {
                schedulePoll()
            }
            return .failed(reason: refusal, message: message)
        case .uncertain(let message):
            if movingChats[topic] != nil && !moveUnsupported {
                schedulePoll()
            }
            return .uncertain(message: message)
        }
    }

    /// Gives up a move under way by moving the chat back to the computer it left.
    func giveUpMove(topic: String) async {
        guard var current = movingChats[topic], let from = current.from, !current.busy else { return }
        current.busy = true
        movingChats[topic] = current
        let outcome = await moveAgent(topic: topic, to: from, onlyMoving: true)
        switch outcome {
        case .done:
            Haptics.success()
        case .failed(_, let message):
            if var latest = movingChats[topic] {
                latest.busy = false
                movingChats[topic] = latest
            }
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            if var latest = movingChats[topic] {
                latest.busy = false
                movingChats[topic] = latest
            }
            Haptics.error()
            toast = Toast(
                text: "\(message) It may have happened; check the chat before trying again.",
                isError: true)
            _ = await moveAgent(topic: topic)
        }
    }

    func resumed(_ entry: HistoryEntry) {
        resumingConversations.remove(entry.conversationKey)
        if let topic = entry.topic { resumingTopics.remove(topic) }
    }

    /// A chat's state as this device shows it: one it just resumed is starting.
    func shownState(_ topic: Topic) -> AgentState {
        topic.state == .exited && resumingTopics.contains(topic.id) ? .starting : topic.state
    }

    /// What lists, projects and "next needing you" count it as: a member's question in a group counts in its own chat.
    func countedState(_ topic: Topic) -> AgentState {
        topic.state == .exited ? shownState(topic) : topic.counted
    }

    /// A history entry as its chat's newer topic events and this device's
    /// resuming show it: kept or not, and when auto-delete removes it.
    func shown(_ entry: HistoryEntry) -> HistoryEntry {
        entry.following(
            entry.topic.flatMap { listing.topics[$0] }, resuming: resumingConversations.contains(entry.conversationKey))
    }

    /// When a conversation was last active, as its row says it: its chat's activity, as the list counts it;
    /// without one, what history gives.
    func active(_ entry: HistoryEntry) -> Date {
        let chat = entry.topic.flatMap { listing.topics[$0] }.map { listing.lastActive($0) } ?? 0
        return chat == 0 ? entry.updated : Date(timeIntervalSince1970: Double(chat) / 1000)
    }

    /// History as its screen lists it, for a search or none.
    func historySections(_ query: String) -> HistorySections {
        let (live, ended, muted) = HistoryEntry.sections(history.filter { $0.matches(query) }.map(shown), active: active)
        return HistorySections(live: live, ended: ended, muted: muted)
    }

    /// What `keeping` holds while a history entry is being kept: its chat, or its conversation key.
    func keepKey(_ entry: HistoryEntry) -> String {
        entry.topic.flatMap { listing.topics[$0] != nil ? $0 : nil } ?? entry.conversationKey
    }

    /// A conversation's state in history: its chat's while that is live, newer than the history read.
    func shownState(_ entry: HistoryEntry) -> AgentState {
        if let chat = entry.topic.flatMap({ listing.topics[$0] }), chat.state != .exited { return headState(chat) }
        return entry.exited && resumingConversations.contains(entry.conversationKey) ? .starting : entry.state
    }
}

/// History's sections, each newest first; empty before its screen worked them out.
struct HistorySections: Equatable {
    var live: [HistoryEntry] = [], ended: [HistoryEntry] = [], muted: [HistoryEntry] = []
    var isEmpty: Bool { live.isEmpty && ended.isEmpty && muted.isEmpty }
}

/// The harnesses' logos: each PNG blob fetched once, the first time a view
/// draws it, and kept on disk with the other blobs under its ID, which names
/// its content; held as an image while a harness lists it.
@MainActor @Observable
final class HarnessLogos {
    /// Each loaded logo by blob ID.
    private var images: [String: UIImage] = [:] {
        didSet { generation += 1 }
    }
    /// Counts each change to the loaded logos: a menu, which keeps the items
    /// it was built with, takes it as its identity to show new ones.
    private(set) var generation = 0
    /// Menus draw images at their own size: each logo at a mark's side.
    @ObservationIgnored private var menuImages: [String: UIImage] = [:]
    /// The blob IDs the current harnesses list.
    @ObservationIgnored private var listed: Set<String> = []
    /// Logos asked for since the last fetch, and those being fetched.
    @ObservationIgnored private var wanted: Set<String> = []
    @ObservationIgnored private var loading: Set<String> = []
    @ObservationIgnored private let cache: BlobCache
    @ObservationIgnored private let fetch: @MainActor (String) async -> URL?

    /// The side, in points, of a logo in a menu.
    static let menuSide: CGFloat = 16

    init(cache: BlobCache, fetch: @escaping @MainActor (String) async -> URL?) {
        self.cache = cache
        self.fetch = fetch
    }

    /// The blob a harness's logo draws from: its dark one when `dark` and it has one.
    static func blob(_ harness: WireHarness?, dark: Bool) -> String? {
        guard let logo = harness?.logo else { return nil }
        return dark ? logo.png_dark ?? logo.png : logo.png
    }

    /// A harness's logo; nil while it loads, or for no harness or one without a logo.
    func image(_ harness: WireHarness?, dark: Bool) -> UIImage? {
        Self.blob(harness, dark: dark).flatMap { images[$0] }
    }

    /// The logo as a menu item draws it: a mark's side, its dark variant in
    /// dark mode. A menu's items have no `task`: its picker asks for them.
    func menuImage(_ harness: WireHarness?) -> UIImage? {
        guard let logo = harness?.logo, let light = images[logo.png] ?? logo.png_dark.flatMap({ images[$0] }) else { return nil }
        let key = logo.png + (logo.png_dark ?? "")
        if let made = menuImages[key] { return made }
        func sized(_ image: UIImage) -> UIImage {
            guard let cg = image.cgImage else { return image }
            return UIImage(cgImage: cg, scale: CGFloat(cg.width) / Self.menuSide, orientation: .up)
        }
        var made = sized(light)
        if let id = logo.png_dark, let dark = images[id] {
            let asset = UIImageAsset()
            asset.register(made, with: UITraitCollection(userInterfaceStyle: .light))
            asset.register(sized(dark), with: UITraitCollection(userInterfaceStyle: .dark))
            made = asset.image(with: UITraitCollection.current)
        }
        menuImages[key] = made
        return made
    }

    /// The harnesses changed: logos no harness lists are let go, and those
    /// already on disk are read, so most draw at once.
    func list(_ harnesses: [WireHarness]) {
        listed = Set(harnesses.compactMap(\.logo).flatMap { [$0.png, $0.png_dark].compactMap { $0 } })
        var next = images.filter { listed.contains($0.key) }
        for id in listed where next[id] == nil {
            if let url = cache.url(id), let image = Self.read(url) { next[id] = image }
        }
        if Set(next.keys) != Set(images.keys) {
            images = next
            menuImages = [:]
        }
    }

    /// Fetches a listed logo not loaded yet. Those asked in one turn go
    /// together and land as one change, so views redraw once; one that fails
    /// is asked again the next time a view draws it.
    func want(_ id: String) {
        guard listed.contains(id), images[id] == nil, !loading.contains(id), !wanted.contains(id) else { return }
        let first = wanted.isEmpty
        wanted.insert(id)
        guard first else { return }
        Task { await fetchWanted() }
    }

    /// Asks for the logo of each of these harnesses that `dark` draws: a
    /// picker does as it shows, since the menu it opens draws its items as
    /// they are then.
    func want(_ harnesses: [WireHarness], dark: Bool) {
        for harness in harnesses {
            if let blob = Self.blob(harness, dark: dark) { want(blob) }
        }
    }

    private func fetchWanted() async {
        let ids = wanted
        wanted = []
        loading.formUnion(ids)
        let urls = await withTaskGroup(of: (String, URL?).self) { group in
            for id in ids { group.addTask { @MainActor in (id, await self.fetch(id)) } }
            var urls: [String: URL] = [:]
            for await (id, url) in group { urls[id] = url }
            return urls
        }
        loading.subtract(ids)
        let fetched = urls.compactMapValues(Self.read).filter { listed.contains($0.key) }
        if !fetched.isEmpty {
            images.merge(fetched) { _, new in new }
            menuImages = [:]
        }
    }

    /// Decoded once here, so drawing it never decodes the PNG again.
    private static func read(_ url: URL) -> UIImage? {
        guard let image = (try? Data(contentsOf: url)).flatMap({ UIImage(data: $0) }) else { return nil }
        return image.preparingForDisplay() ?? image
    }
}

extension ToastSubject {
    /// What a toast is about; a part not named is empty.
    static func about(
        _ name: String = "", count: UInt32 = 0, on: Bool = false, detail: String = "", unnotified: String? = nil,
        headless: Bool? = nil, login: String? = nil
    ) -> ToastSubject {
        ToastSubject(name: name, count: count, on: on, detail: detail, unnotified: unnotified, headless: headless, login: login)
    }
}

/// The chats and tasks @ can name, as the kit's menu is made from them.
struct Mentionable {
    var sections: [String]
    var chats: [MentionChat]
    var tasks: [PersonalTask]
}
