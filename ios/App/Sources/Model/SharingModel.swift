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

    // MARK: Reading

    /// The people and shares, asked for on each connection; their events keep them.
    func refreshSharing() async {
        async let people = sharing(.people)
        async let shares = sharing(.shares)
        let (who, what) = await (people, shares)
        adoptSharing(people: who.value.map(People.init(json:)), shares: what.value.map(WireShares.init(json:)))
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
        case .refused(let message, _), .uncertain(let message):
            instancesError = message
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

    /// Shares a container project, or one of its chats, with a person.
    @discardableResult
    func share(project: String? = nil, topic: String? = nil, with person: WirePerson, role: WireShareRole) async -> Bool {
        let key = topic.map { "topic:\($0)" } ?? "project:\(project ?? "")"
        sharingBusy.insert(key)
        defer { sharingBusy.remove(key) }
        let request: SharingRequest =
            if let topic { .shareChat(topic: topic, person: person.name, role: role) } else {
                .shareProject(project: project ?? "", person: person.name, role: role)
            }
        let outcome = await change(request, success: "Shared with \(person.display_name) as \(role.label)")
        await refreshShares()
        if case .done = outcome { return true }
        return false
    }

    func setRole(_ share: WireShare, _ role: WireShareRole) async {
        sharingBusy.insert(share.id)
        defer { sharingBusy.remove(share.id) }
        await change(.setRole(id: share.id, role: role), success: "\(share.name) is now a \(role.label)")
        await refreshShares()
    }

    func unshare(_ share: WireShare) async {
        sharingBusy.insert(share.id)
        defer { sharingBusy.remove(share.id) }
        await change(.unshare(id: share.id), success: "No longer shared with \(share.name)")
        await refreshShares()
    }

    /// Leaves a share another person gave: its chats go from this person's devices.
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
        let outcome = await change(.leave(id: share.id), success: "Left \(share.by)'s \(share.kind == .chat ? "chat" : share.project)")
        await refreshShares()
        if case .done = outcome {
            if let topic = share.topic, case .topic(topic) = current { path.removeAll() }
            return true
        }
        return false
    }

    /// The received share behind a chat, for its Leave.
    func receivedShare(topic: Topic) -> WireReceivedShare? {
        state.shares?.received(topic: topic.id, group: topic.group)
    }

    // MARK: Jobs

    /// Starts a job; its `jobs` events report each step. Returns its ID.
    func startJob(_ request: SharingRequest) async -> SharingOutcome {
        let outcome = await sharing(request)
        switch outcome {
        case .done: Haptics.success()
        case .refused(let message, let refusal):
            // A folder that is not a git repository is asked about, not toasted.
            if refusal != .notGit {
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
