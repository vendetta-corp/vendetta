import Foundation
import Observation
import VendettaKit

/// An agent's background jobs while a view shows them, or one of them in full: read from its worker
/// each time, held in memory by that view alone, and gone with it.
@MainActor @Observable
final class JobsReader {
    let topic: String
    /// The job read in full; nil for the list.
    let job: KitJob?
    /// The list, once read.
    private(set) var list: KitJobs?
    /// The open job, once read.
    private(set) var open: KitJobRead?
    /// The read that is out, which another joins rather than doubles.
    @ObservationIgnored private var reading: Task<Void, Never>?

    static let listPause: UInt64 = 5_000_000_000
    static let jobPause: UInt64 = 2_000_000_000

    init(topic: String, job: KitJob? = nil) {
        self.topic = topic
        self.job = job
    }

    /// Reads now and again after each answer until its task is cancelled, or the job ended.
    func follow(_ model: AppModel) async {
        while !Task.isCancelled, open?.ended != true {
            await read(model)
            try? await Task.sleep(nanoseconds: job == nil ? Self.listPause : Self.jobPause)
        }
    }

    func read(_ model: AppModel) async {
        if let reading { return await reading.value }
        let task = Task {
            await fetch(model)
            reading = nil
        }
        reading = task
        await task.value
    }

    private func fetch(_ model: AppModel) async {
        var fields: [String: JSON] = ["type": "agent_jobs", "topic": .string(topic)]
        if let job { fields["job"] = .string(job.id) }
        var jobs: String?
        var failed: String?
        switch await model.request(fields, timeout: 15) {
        case .done(let frame):
            jobs = (try? JSONEncoder().encode(frame["jobs"])).map { String(decoding: $0, as: UTF8.self) }
        case .failed(let why), .uncertain(let why):
            failed = why
        }
        if let job {
            let next = jobRead(held: open ?? jobOpened(job: job), jobs: jobs, failed: failed)
            if open != next { open = next }
        } else {
            let feed = model.feed(topic)
            let harness = feed.topic?.provider.map(model.harnessName) ?? "Its harness"
            let next = jobsView(held: list, jobs: jobs, failed: failed, harness: harness, subagents: !feed.subagents.isEmpty)
            if list != next { list = next }
        }
    }
}
