import Foundation
import VendettaKit

/// One fleet worker as Hosts shows it: what it can make and what it made.
struct FleetHostsWorker: Identifiable, Equatable {
    /// Its name as `at` takes it; nil for the worker the app is relayed through.
    var at: String?
    /// Its name as the fleet shows it; nil when the server named none ("This worker").
    var name: String?
    var linked: Bool
    var options: HostOptions?
    var hosts: [MadeHost] = []
    /// Why it could not be read.
    var error: String?
    var id: String { at ?? "" }
    var title: String { name ?? "This worker" }
}

/// Hosts the fleet's workers make as VMs, and the runtimes a new sandbox project
/// takes: docs/app-protocol.md "Hosts", and docs/hosts.md.
extension AppModel {
    /// Reads what each fleet worker can make and made: the one the app is relayed through,
    /// then each linked worker by name, once each.
    func refreshFleetHosts() async {
        struct Read: Sendable {
            var at: String?
            var options: SharingOutcome
            var list: SharingOutcome
        }
        let fleet = fleetWorkerNames
        let reads = await withTaskGroup(of: Read.self) { group in
            for at in [nil] + fleet.filter(\.linked).map({ Optional($0.name) }) {
                group.addTask { @MainActor in
                    async let options = self.sharing(.hostOptions(at: at))
                    async let list = self.sharing(.hostList(at: at))
                    return await Read(at: at, options: options, list: list)
                }
            }
            var all: [Read] = []
            for await read in group { all.append(read) }
            return all
        }
        func worker(_ read: Read, linked: Bool) -> FleetHostsWorker {
            var worker = FleetHostsWorker(at: read.at, name: read.at, linked: linked)
            switch read.options {
            case .done(let value):
                let options = HostOptions(json: value)
                worker.options = options
                if worker.name == nil { worker.name = options.worker }
            case .refused(let message, _), .uncertain(let message): worker.error = message
            }
            if case .done(let value) = read.list { worker.hosts = MadeHost.list(value, parent: worker.name) }
            return worker
        }
        var next: [FleetHostsWorker] = []
        if let here = reads.first(where: { $0.at == nil }) { next.append(worker(here, linked: true)) }
        let hereName = next.first?.name
        for entry in fleet where entry.name != hereName {
            if let read = reads.first(where: { $0.at == entry.name }) {
                next.append(worker(read, linked: true))
            } else {
                next.append(FleetHostsWorker(at: entry.name, name: entry.name, linked: false, error: "Can't reach \(entry.name) now."))
            }
        }
        // Off a coordinator, or a worker that makes none and has none: only its line.
        fleetHosts = next
        fleetHostsRead = true
    }

    /// The fleet workers a new host can be made on.
    var hostMakers: [FleetHostsWorker] { fleetHosts.filter { $0.options?.makesHosts == true } }

    /// Every host the fleet's workers made.
    var madeHostCount: Int { fleetHosts.reduce(0) { $0 + $1.hosts.count } }

    func madeHost(at: String?, name: String) -> MadeHost? {
        fleetHosts.first { $0.at == at }?.hosts.first { $0.name == name }
    }

    /// A worker's jobs: this one's from its events, another's as last polled.
    func jobs(at: String?) -> Jobs {
        guard let at else { return jobs }
        return remoteJobs[at] ?? Jobs()
    }

    /// Follows another worker's jobs until `job` ends, every 2 s: its events do not reach here.
    func followJobs(at: String?, job: String) {
        guard let at else { return }
        followingJobs[at]?.cancel()
        followingJobs[at] = Task { [weak self] in
            var misses = 0
            while !Task.isCancelled {
                guard let self else { return }
                if let value = await self.sharing(.jobsAt(at)).value {
                    let next = Jobs(json: value)
                    let changed = next.hostJobsChanged(since: self.remoteJobs[at] ?? Jobs())
                    self.remoteJobs[at] = next
                    if changed { await self.refreshFleetHosts() }
                    if let found = next[job] {
                        if !found.running { return }
                    } else {
                        misses += 1
                        if misses > 5 { return }
                    }
                }
                try? await Task.sleep(nanoseconds: 2_000_000_000)
            }
        }
    }

    /// Starts a host job on its worker and follows it; the job's ID, or the refusal.
    func startHostJob(_ request: SharingRequest, at: String?) async -> SharingOutcome {
        let outcome = await startJob(request, inline: true)
        if case .done(let value) = outcome, let id = startedJob(value) { followJobs(at: at, job: id) }
        return outcome
    }

    /// A host on another worker that a job changes now (another device's, say): its running job,
    /// found by name in that worker's jobs, followed as one started here. Its own worker's come as events.
    func followHostJob(at: String?, name: String) async {
        guard let at, remoteJobs[at]?.host(name)?.running != true,
            let value = await sharing(.jobsAt(at)).value
        else { return }
        let jobs = Jobs(json: value)
        remoteJobs[at] = jobs
        if let job = jobs.host(name), job.running { followJobs(at: at, job: job.id) }
    }

    func refreshSandboxRuntimes() async {
        if let value = await sharing(.runtimes).value { sandboxRuntimes = SandboxRuntimes(json: value) }
    }
}
