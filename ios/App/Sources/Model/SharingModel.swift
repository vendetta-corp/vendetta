import Foundation
import MuxscopeKit

/// People, container projects, shares, and the Claude login: the app's side of
/// docs/app-protocol.md's "People" to "Claude login". Nothing here is retried;
/// an uncertain reply says to check before trying again.
extension AppModel {
    enum SharingOutcome: Equatable {
        case done(JSON)
        /// Refused, with the worker's reason when it gave one; nothing happened.
        case refused(String, WireRefusal?)
        case uncertain(String)

        var value: JSON? {
            if case .done(let value) = self { return value }
            return nil
        }
    }

    /// One request, with the reason a refusal carried.
    func sharing(_ request: SharingRequest) async -> SharingOutcome {
        let id = UUID().uuidString
        let outcome = await self.request(request.fields, id: id, timeout: request.timeout)
        let refusal = refusals.removeValue(forKey: id)
        switch outcome {
        case .done(let value): return .done(value)
        case .failed(let message): return .refused(message, refusal)
        case .uncertain(let message): return .uncertain(message)
        }
    }

    /// A change's request, with a toast for what went wrong.
    @discardableResult
    func change(_ request: SharingRequest, success: String? = nil) async -> SharingOutcome {
        let outcome = await sharing(request)
        switch outcome {
        case .done:
            Haptics.success()
            if let success { toast = Toast(text: success) }
        case .refused(let message, _):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have happened; check before trying again.", isError: true)
        }
        return outcome
    }

    /// A container project of this person's is gone: its screens close, so
    /// none is left on "not a container project" or an empty page.
    func projectRemoved(_ project: String) {
        let showsIt: (Route) -> Bool = { route in
            switch route {
            case .project(let name), .projectTasks(let name), .projectSchedules(let name): name == project
            default: false
            }
        }
        path.removeAll(where: showsIt)
        if let selection, showsIt(selection) { self.selection = nil }
        Task { await refreshContainerProjects() }
    }

    /// Whether a project is one of this person's container projects, or runs
    /// in a machine as its group says.
    func isContainerProject(_ name: String) -> Bool {
        containerProjects[""]?.contains { $0.name == name } == true
            || listing.groups.values.contains { $0.name == name && $0.machine != nil }
    }

    /// Whether to speak of panes and Agents windows for a project: only for
    /// the admin's own projects on this computer. A container project, or a
    /// person with only the apps, gets plain words.
    func speaksTerminal(_ project: String?) -> Bool {
        guard state.admin else { return false }
        return project.map { !isContainerProject($0) } ?? true
    }

    /// What resuming a conversation does, in words for whoever reads it.
    func resumeWording(_ project: String?) -> String {
        if speaksTerminal(project) {
            return "Restores the conversation in a new pane of \(project ?? "its project")'s Agents window."
        }
        return "Resumes the conversation in \(project ?? "its project")."
    }

    // MARK: Reading

    /// The people, shares, and jobs, asked for on each connection; their events keep them.
    func refreshSharing() async {
        async let people = sharing(.people)
        async let shares = sharing(.shares)
        async let jobs = refreshJobs()
        // Home lists every container project, those without agents too.
        async let containers: Void = refreshContainerProjects()
        let (who, what, _, _) = await (people, shares, jobs, containers)
        adoptSharing(people: who.value.map(People.init(json:)), shares: what.value.map(WireShares.init(json:)))
    }

    /// Every job now; a jobs event since it was asked for is newer than the reply.
    func refreshJobs() async {
        let before = jobs
        guard let value = await sharing(.jobs).value, jobs == before else { return }
        jobs = Jobs(json: value)
    }

    func refreshPeople() async {
        if let value = await sharing(.people).value { adoptSharing(people: People(json: value)) }
    }

    func refreshShares() async {
        if let value = await sharing(.shares).value { adoptSharing(shares: WireShares(json: value)) }
    }

    func refreshInstances() async {
        switch await sharing(.instances) {
        case .done(let value):
            instances = WireInstance.list(value)
            instancesError = nil
            capabilitySwitches.reread(jobs: jobs)
        case .refused(let message, _), .uncertain(let message):
            instancesError = message
        }
    }

    /// Turns one of the admin's capabilities on or off for a person and
    /// follows its job; a refusal is shown under their switches, which show
    /// the registry again once the job ended and `instances` was read.
    func shareCapability(_ share: CapabilityShare) async {
        capabilitySwitches.asked(share)
        switch await sharing(share.request) {
        case .done(let value):
            guard let job = startedJob(value) else {
                capabilitySwitches.refused(share, "Muxscope started no job to change it.")
                return await refreshInstances()
            }
            capabilitySwitches.began(share, job: job)
            // A job that ended before its reply came was read past already.
            if let found = jobs[job], !found.running { await refreshInstances() }
        case .refused(let message, _):
            Haptics.error()
            capabilitySwitches.refused(share, message)
            await refreshInstances()
        case .uncertain(let message):
            Haptics.error()
            capabilitySwitches.refused(share, "\(message) It may have started; check before switching again.")
            await refreshInstances()
        }
    }

    /// A person's container projects; nil for this person's own.
    func refreshContainerProjects(instance: String? = nil) async {
        let key = instance ?? ""
        switch await sharing(.projects(instance: instance)) {
        case .done(let value):
            containerProjects[key] = WireContainerProject.list(value)
            containerProjectsError[key] = nil
        case .refused(let message, _), .uncertain(let message):
            containerProjectsError[key] = message
        }
    }

    func refreshClaudeLogin() async {
        switch await sharing(.claudeLogin) {
        case .done(let value):
            claudeLogin = ClaudeLogin(value)
            claudeLoginError = claudeLogin == nil ? "Muxscope sent a status this app cannot read" : nil
        case .refused(let message, _), .uncertain(let message):
            claudeLoginError = message
        }
    }

    // MARK: Shares

    /// Shares a container project, in full, with a person.
    @discardableResult
    func share(project: String, with person: WirePerson) async -> Bool {
        let key = "project:\(project)"
        sharingBusy.insert(key)
        defer { sharingBusy.remove(key) }
        let outcome = await change(.share(project: project, person: person.name), success: "Shared \(project) with \(person.display_name)")
        await refreshShares()
        if case .done = outcome { return true }
        return false
    }

    func unshare(_ share: WireShare) async {
        sharingBusy.insert(share.id)
        defer { sharingBusy.remove(share.id) }
        await change(.unshare(id: share.id), success: "\(share.project) is no longer shared with \(share.name)")
        await refreshShares()
    }

    /// Leaves a project another person shares: its chats go from this person's devices.
    @discardableResult
    func leave(_ share: WireReceivedShare) async -> Bool {
        sharingBusy.insert(share.id)
        leftShares.insert(share.id)
        defer {
            sharingBusy.remove(share.id)
            // Its chats' removals have come by the time the reply did.
            Task { @MainActor [weak self] in
                try? await Task.sleep(nanoseconds: 3_000_000_000)
                self?.leftShares.remove(share.id)
            }
        }
        let outcome = await change(.leave(id: share.id), success: "Left \(share.by)'s \(share.project)")
        await refreshShares()
        if case .done = outcome { return true }
        return false
    }

    /// Agents start in a project for its owner, and in one another person
    /// shares while that person's Muxscope answers.
    func startsAgents(in project: String) -> Bool {
        guard let group = listing.groups.values.first(where: { $0.name == project && $0.sharedBy != nil }) else { return true }
        return shares?.received(group: group.id)?.state != .unreachable
    }

    // MARK: Jobs

    /// Starts a job; its `jobs` events report each step. Returns its ID.
    /// `inline`: the caller shows a refusal where it was asked, so it is not toasted too.
    func startJob(_ request: SharingRequest, inline: Bool = false) async -> SharingOutcome {
        let outcome = await sharing(request)
        switch outcome {
        case .done: Haptics.success()
        case .refused(let message, let refusal):
            // A folder that is not a git repository is asked about, not toasted.
            if inline {
                Haptics.error()
            } else if refusal != .notGit {
                Haptics.error()
                toast = Toast(text: message, isError: true)
            }
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have started; check its progress before trying again.", isError: true)
        }
        return outcome
    }
}
