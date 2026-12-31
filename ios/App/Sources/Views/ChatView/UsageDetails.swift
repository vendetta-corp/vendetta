import SwiftUI
import VendettaKit

/// The agent's own figures as they are read: while a sheet shows them they are read again every
/// 10 seconds, and on returning to the app.
@MainActor
@Observable
final class AgentInfoReader {
    let topic: String
    private(set) var info: AgentInfo?
    private(set) var failure: String?
    /// When the figures shown arrived.
    private(set) var readAt: Date?
    /// The last read failed, so the figures shown are older than it.
    private(set) var stale = false
    /// The owner asked for the read that is out: it shows, and its failure says so.
    private(set) var asked = false
    /// The read that is out, which another joins rather than doubles.
    @ObservationIgnored private var reading: Task<Void, Never>?

    static let rereadNanoseconds: UInt64 = 10_000_000_000

    init(topic: String) { self.topic = topic }

    /// Reads the agent's figures, or waits for the read already out. A failed
    /// read keeps the figures shown and the sheet says since when; one the owner
    /// asked for also shows for at least a moment, and its failure is a toast.
    func read(_ model: AppModel, asked: Bool) async {
        let tapped = Date()
        if asked { self.asked = true }
        if let reading {
            await reading.value
        } else {
            // Its last step, so nobody who waited for it finds it still out.
            let task = Task {
                await fetch(model)
                reading = nil
            }
            reading = task
            await task.value
        }
        guard asked else { return }
        let left = 0.4 - Date().timeIntervalSince(tapped)
        if left > 0 { try? await Task.sleep(nanoseconds: UInt64(left * 1_000_000_000)) }
        self.asked = false
    }

    /// The agent's model or effort changed: a read already out may be from before that.
    func changed(_ model: AppModel) async {
        await reading?.value
        await read(model, asked: false)
    }

    private func fetch(_ model: AppModel) async {
        switch await model.agentInfo(topic: topic) {
        case .success(let value):
            info = value
            failure = nil
            readAt = Date()
            stale = false
        case .failure(let error):
            if info == nil {
                failure = error.message
                return
            }
            stale = true
            if asked {
                Haptics.error()
                model.toast = .init(text: error.message, isError: true)
            }
        }
    }
}

/// The logins an agent's details show, asked of the kit only when what decides them changes.
struct AgentLogins {
    struct Asked: Equatable {
        var info: AgentInfo?
        var topic: Topic?
        var options: LaunchOptions?
        var unreachable, restartLogin: Bool
        var own, host: String?

        @MainActor init(_ model: AppModel, _ topic: Topic?, _ info: AgentInfo?) {
            self.info = info
            self.topic = topic
            options = model.launchOptions
            unreachable = model.outOfReach(topic) != nil
            restartLogin = model.listing.restartLogin
            own = model.ownWorkerName
            host = topic.flatMap(model.hostName) ?? own
        }
    }

    /// Those it can go on with; empty where it takes no other.
    var entries: [KitLoginEntry] = []
    /// What the choice says under it.
    var note = ""
    /// Its logins in words.
    var line: String?
    var current: KitLoginEntry? { entries.first(where: \.selected) }

    init() {}

    init(_ asked: Asked) {
        guard let info = asked.info, info.supported != false else { return }
        line = info.loginsLine(on: asked.host)
        guard let topic = asked.topic, let options = asked.options,
            topic.offersLogin(unreachable: asked.unreachable, restartLogin: asked.restartLogin) else { return }
        entries = options.logins(for: info, worker: topic.worker?.name, own: asked.own, host: asked.host)
        note = loginRestarts()
    }
}

/// All an agent records about itself: its model, who serves it and its logins, its context, its plan
/// and credits, and the session's tokens.
struct UsageDetails: View {
    @Environment(AppModel.self) private var model
    let reader: AgentInfoReader

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let info = reader.info {
                    if info.supported == false {
                        Text("Vendetta can't read usage for \(info.providerName) agents yet.").secondLine()
                            .padding(.horizontal, Quiet.Metrics.side).padding(.top, 16)
                    } else {
                        content(info)
                    }
                    InfoSource(reader: reader).padding(.horizontal, Quiet.Metrics.side).padding(.top, 14)
                } else {
                    HStack { InfoUnread(reader: reader) }.secondLine().frame(maxWidth: .infinity).padding(24)
                }
            }
            .padding(.bottom, 24)
        }
        .background { Quiet.paper.ignoresSafeArea() }
        .navigationTitle("Usage details")
        .navigationBarTitleDisplayMode(.inline)
    }

    @ViewBuilder private func content(_ info: AgentInfo) -> some View {
        InfoGroup {
            FactRow(label: "Model") {
                Text(info.model?.name ?? info.model?.id ?? "Not recorded")
                if let effort = info.model?.effort { Text(effort).foregroundStyle(Quiet.ink2) }
            }
            FactRow(label: "Harness") {
                ProviderIcon(provider: info.provider ?? "", size: 14).accessibilityHidden(true)
                Text(info.providerName)
                // Who serves its model, where that is another.
                if info.modelProviderName != info.providerName { Text(info.modelProviderName).foregroundStyle(Quiet.muted) }
            }
            if let detail = info.model?.detail { FactRow("Detail", detail) }
            let host = model.listing.topics[reader.topic].flatMap(model.hostName) ?? model.ownWorkerName
            if let logins = info.loginsLine(on: host) { FactRow("Logins", logins).accessibilityIdentifier("agent-info-logins") }
            InfoContext(context: info.context)
        }
        let limits = info.limits ?? []
        if !limits.isEmpty || info.plan != nil || info.credits?.said != nil {
            InfoGroup(title: limits.isEmpty ? InfoLimits.title(info.plan) : nil) {
                if limits.isEmpty {
                    Text("No limits yet: they come with the next answer").secondLine().padding(.vertical, 9)
                } else {
                    InfoLimits(title: InfoLimits.title(info.plan), limits: limits)
                }
                if let credits = info.credits?.said { FactRow("Credits", credits) }
            }
        }
        if let session = info.session {
            InfoGroup(title: "This session") {
                ForEach(rows(session), id: \.label) { row in
                    FactRow(label: row.label) {
                        Text(row.value).monospacedDigit()
                        if let note = row.note { Text(note).monospacedDigit().foregroundStyle(Quiet.muted) }
                    }
                }
            }
        }
    }

    private struct Figure {
        var label: String, value: String, note: String? = nil
    }

    private func rows(_ session: AgentInfo.Session) -> [Figure] {
        [
            session.input.map { Figure(label: "Input", value: AgentInfo.tokens($0)) },
            session.output.map { output in
                let thinking = session.reasoning.flatMap { $0 > 0 ? "\(AgentInfo.tokens($0)) reasoning" : nil }
                return Figure(label: "Output", value: AgentInfo.tokens(output), note: thinking)
            },
            session.cacheRead.map { Figure(label: "Cache read", value: AgentInfo.tokens($0)) },
            session.cacheWrite.map { Figure(label: "Cache write", value: AgentInfo.tokens($0)) },
            session.responses.map { Figure(label: "Responses", value: $0.formatted()) },
            session.costUSD.map { Figure(label: "Cost", value: $0.formatted(.currency(code: "USD"))) },
        ].compactMap { $0 }
    }
}

extension AgentInfo.Credits {
    /// "Unlimited", or what is left; nil where neither is known.
    var said: String? { unlimited == true ? "Unlimited" : balance }
}
