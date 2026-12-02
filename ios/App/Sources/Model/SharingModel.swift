import Foundation
import VendettaKit

/// People, container projects, and shares: the app's side of
/// docs/app-protocol.md's "People" to "Shares". Nothing here is retried;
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
        // The admin's people and every list they get; a person's own view on their devices.
        async let overview: Void = refreshOverview()
        // Home lists every container project, those without agents too.
        async let containers: Void = refreshContainerProjects()
        let (who, what, _, _, _) = await (people, shares, jobs, containers, overview)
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

    // MARK: People and sharing

    /// People, Everyone, and every project's sharing in one read.
    func refreshOverview() async {
        switch await sharing(.overview) {
        case .done(let value): adoptOverview(value)
        case .refused(let message, _), .uncertain(let message): peopleOverviewError = message
        }
    }

    /// An overview as read or pushed; one the app cannot read keeps the last.
    func adoptOverview(_ value: JSON) {
        guard let overview = try? value.decode(PeopleOverview.self) else {
            peopleOverviewError = "Vendetta sent people this app cannot read"
            return
        }
        peopleOverviewError = nil
        if peopleOverview != overview { peopleOverview = overview }
    }

    /// One thing shared or not with `target`; the overview that follows shows it.
    /// Claude from any source (`claude@own`) is one: off sends the item's own `what`.
    @discardableResult
    func setSharing(_ target: ShareTarget, _ what: String, on: Bool) async -> Bool {
        let key = Self.sharingKey(target, what)
        sharingBusy.insert(key)
        defer { sharingBusy.remove(key) }
        let outcome = await change(.sharingSet(to: target.to, what: what, on: on))
        if case .done = outcome {
            await refreshOverview()
            return true
        }
        return false
    }

    func sharingBusy(_ target: ShareTarget, _ what: String) -> Bool { sharingBusy.contains(Self.sharingKey(target, what)) }

    private static func sharingKey(_ target: ShareTarget, _ what: String) -> String {
        "set:\(target.to)|\(what.hasPrefix("claude@") ? "claude" : what)"
    }

    /// Where `target`'s Claude login comes from: a source, or nil for the worker's default.
    @discardableResult
    func setClaudeLogin(_ target: ShareTarget, _ source: WireLoginSource?) async -> Bool {
        let key = "login:\(target.to)"
        sharingBusy.insert(key)
        defer { sharingBusy.remove(key) }
        let outcome = await change(.sharingLogin(to: target.to, source: source))
        if case .done = outcome {
            await refreshOverview()
            return true
        }
        return false
    }

    func claudeLoginBusy(_ target: ShareTarget) -> Bool { sharingBusy.contains("login:\(target.to)") }

    /// What a picker offers for `target`.
    func sharingSources(_ row: ShareRow, _ target: ShareTarget) async -> Result<WireSharingSources, SharingError> {
        guard let kind = row.sourceKind else { return .success(WireSharingSources(plugin: .running, items: [])) }
        switch await sharing(.sharingSources(kind: kind, to: target.to)) {
        case .done(let value):
            guard let sources = try? value.decode(WireSharingSources.self) else { return .failure(SharingError("Vendetta sent a list this app cannot read")) }
            return .success(sources)
        case .refused(let message, _), .uncertain(let message): return .failure(SharingError(message))
        }
    }

    /// Single password items by title.
    func searchSharingItems(_ query: String, _ target: ShareTarget) async -> [SharingSource] {
        guard let found = try? await sharing(.sharingSearch(query: query, to: target.to)).value?.decode(WireSharingSearch.self) else { return [] }
        return found.items.map { SharingSource(what: $0.what, title: $0.title, detail: $0.detail, state: .ok, reason: nil, on: $0.on, sources: nil) }
    }

    /// A fresh code for a person's devices.
    func connect(_ name: String) async -> Result<ConnectCard, SharingError> {
        switch await sharing(.connect(name: name)) {
        case .done(let value):
            guard let card = try? value.decode(ConnectCard.self) else { return .failure(SharingError("Vendetta sent a code this app cannot read")) }
            return .success(card)
        case .refused(let message, _), .uncertain(let message): return .failure(SharingError(message))
        }
    }

    /// A person's container projects; nil for this person's own.
    func refreshContainerProjects(person: String? = nil) async {
        let key = person ?? ""
        switch await sharing(.projects(person: person)) {
        case .done(let value):
            containerProjects[key] = WireContainerProject.list(value)
            containerBoxes[key] = WireContainerBox.list(value)
            containerProjectsError[key] = nil
        case .refused(let message, _), .uncertain(let message):
            containerProjectsError[key] = message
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
    /// shares while that person's Vendetta answers.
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
