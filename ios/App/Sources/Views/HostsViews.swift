import SwiftUI
import VendettaKit

// MARK: Hosts

/// The fleet's workers, each with the hosts it made as VMs; `+` makes another.
struct HostsView: View {
    @Environment(AppModel.self) private var model
    @State private var making = false

    var body: some View {
        List {
            if !model.fleetHostsRead {
                HStack {
                    ProgressView()
                    Text("Reading the fleet…").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                }
                .quietSettingsRow(separator: false)
            }
            ForEach(model.fleetHosts) { worker in
                SectionLabel(title: worker.title) {
                    Text(worker.linked ? "Linked" : "Not linked")
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(worker.linked ? Quiet.muted : Quiet.alarm)
                }
                .quietSettingsRow(separator: false)
                .accessibilityIdentifier("hosts-worker-\(worker.title)")
                ForEach(worker.hosts) { host in
                    NavigationLink(value: Route.madeHost(at: worker.at, name: host.name)) {
                        HStack(spacing: Quiet.Metrics.markGap) {
                            RowMark(state: nil, symbol: host.kind == "microvm" ? "bolt.horizontal" : "server.rack", size: Quiet.Metrics.markNested)
                            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                                Text(host.name).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(1)
                                Text("\(host.kindName) · \(host.stateName)").font(Quiet.Fonts.rowSecondary).foregroundStyle(tone(host))
                                Text(host.sizes).font(Quiet.Fonts.figure).foregroundStyle(Quiet.muted)
                            }
                            Spacer(minLength: 8)
                        }
                        .padding(.vertical, Quiet.Metrics.rowPad)
                        .contentShape(Rectangle())
                        .accessibilityElement(children: .combine)
                    }
                    .accessibilityIdentifier("host-row-\(host.name)")
                    .quietSettingsRow()
                }
                if let note = note(worker) {
                    Text(note).peopleNote().accessibilityIdentifier("hosts-note-\(worker.title)")
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle("Hosts")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button("New Host", systemImage: "plus") { making = true }
                    .disabled(model.hostMakers.isEmpty)
                    .accessibilityIdentifier("hosts-new")
            }
        }
        .task { await model.refreshFleetHosts() }
        .refreshable { await model.refreshFleetHosts() }
        .sheet(isPresented: $making) { NewHostSheet().environment(model) }
    }

    private func tone(_ host: MadeHost) -> Color {
        host.state == "missing" ? Quiet.alarm : Quiet.muted
    }

    /// What a worker's section says under its hosts: why it makes none, none made, or why it could not be read.
    private func note(_ worker: FleetHostsWorker) -> String? {
        if let error = worker.error { return error }
        guard let options = worker.options else { return nil }
        var lines: [String] = []
        if worker.hosts.isEmpty && options.makesHosts { lines.append("None made here.") }
        if let why = options.whyNone { lines.append(why) }
        if options.makesHosts || !worker.hosts.isEmpty, let budget = options.budget.line { lines.append(budget) }
        return lines.isEmpty ? nil : lines.joined(separator: "\n")
    }
}

// MARK: Sizes

/// CPUs, memory, and disk steppers for a VM, their figures mono.
struct VmSizeFields: View {
    @Binding var cpus: Int
    @Binding var memoryGB: Int
    @Binding var diskGB: Int
    /// The accessibility identifiers' prefix: `sandbox` or `host`.
    var prefix: String

    var body: some View {
        Stepper(value: $cpus, in: 1...32) { row("CPUs", "\(cpus)") }
            .accessibilityIdentifier("\(prefix)-cpus")
        Stepper(value: $memoryGB, in: 1...64) { row("Memory", "\(memoryGB) GB") }
            .accessibilityIdentifier("\(prefix)-memory")
        Stepper(value: $diskGB, in: 5...500, step: 5) { row("Disk", "\(diskGB) GB") }
            .accessibilityIdentifier("\(prefix)-disk")
    }

    private func row(_ label: String, _ value: String) -> some View {
        HStack {
            Text(label)
            Spacer()
            Text(value).font(Quiet.Fonts.figure).monospacedDigit().foregroundStyle(Quiet.muted)
        }
    }
}

extension VmSize {
    /// The steppers' starting values: these sizes, else 2 CPUs, 2 GB, 20 GB.
    var steps: (cpus: Int, memoryGB: Int, diskGB: Int) {
        (cpus ?? 2, memoryGB ?? 2, diskGB.map { max(5, $0) } ?? 20)
    }
}

// MARK: New host

/// Makes a host on a fleet worker: which worker, its name, VM or Micro VM, its size and tags;
/// then the job's steps until its worker links.
struct NewHostSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// The maker's `at`; "" for the worker the app is relayed through.
    @State private var maker = ""
    @State private var name = ""
    @State private var kind = "vm"
    @State private var cpus = 2
    @State private var memoryGB = 2
    @State private var diskGB = 20
    @State private var tags = ""
    @State private var job: String?
    @State private var startedAt: String?
    @State private var starting = false
    @State private var refused: String?

    private var worker: FleetHostsWorker? {
        model.hostMakers.first { ($0.at ?? "") == maker } ?? model.hostMakers.first
    }
    private var options: HostOptions? { worker?.options }
    private var chosenKind: HostOptions.Kind? { options?.available.first { $0.kind == kind } ?? options?.available.first }

    var body: some View {
        NavigationStack {
            Form {
                if let id = job, let job = model.jobs(at: startedAt)[id] {
                    Section {
                        JobProgressView(job: job) { create() }
                    } header: {
                        Text(model.jobs.title(job))
                    } footer: {
                        if job.state == .done { Text("\(job.target) is linked. Its agents show with the fleet's.") }
                    }
                } else if job != nil {
                    Section { HStack { ProgressView(); Text("Starting…").foregroundStyle(.secondary) } }
                } else {
                    form
                }
            }
            .navigationTitle("New Host")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(job == nil ? "Cancel" : "Done") { dismiss() } }
                if job == nil {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Create") { create() }
                            .disabled(hostName(name) == nil || chosenKind == nil || starting)
                            .accessibilityIdentifier("host-create")
                    }
                }
            }
            .onAppear { pick(worker) }
            .onChange(of: maker) { pick(worker) }
            .onChange(of: kind) { sizes(chosenKind) }
            .onChange(of: [name, tags, maker, kind]) { refused = nil }
        }
    }

    @ViewBuilder private var form: some View {
        if model.hostMakers.count > 1 {
            Section {
                Picker("Made by", selection: $maker) {
                    ForEach(model.hostMakers) { Text($0.title).tag($0.at ?? "") }
                }
                .accessibilityIdentifier("host-worker")
            }
        }
        Section {
            TextField("Name", text: $name)
                .textInputAutocapitalization(.never).autocorrectionDisabled()
                .accessibilityIdentifier("host-name")
        } footer: {
            if !name.isEmpty && hostName(name) == nil {
                Text("Use a-z, 0-9 and -.").foregroundStyle(Quiet.alarm).accessibilityIdentifier("host-name-problem")
            } else {
                Text("Its VM's, hostname's, and worker's name.")
            }
        }
        if let options {
            Section {
                if options.available.count > 1 {
                    Picker("Kind", selection: $kind) {
                        ForEach(options.available) { Text($0.name).tag($0.kind) }
                    }
                    .accessibilityIdentifier("host-kind")
                }
                VmSizeFields(cpus: $cpus, memoryGB: $memoryGB, diskGB: $diskGB, prefix: "host")
            } header: {
                if options.available.count == 1, let only = chosenKind { Text(only.name) }
            } footer: {
                VStack(alignment: .leading, spacing: 4) {
                    Text(kind == "microvm" ? "Micro VM: starts in seconds, runs agents only." : "VM: runs agents and container sandboxes.")
                    ForEach(options.kinds.filter { !$0.available }) { other in
                        Text("\(other.name) can't run on \(worker?.title ?? "this worker"): \(reason(other.reason)).")
                    }
                    if let budget = options.budget.line { Text(budget) }
                }
                .accessibilityIdentifier("host-kind-note")
            }
        }
        Section {
            TextField("gpu, lab", text: $tags)
                .textInputAutocapitalization(.never).autocorrectionDisabled()
                .accessibilityIdentifier("host-tags")
        } header: {
            Text("Tags")
        } footer: {
            Text("Its worker's tags, as [worker] tags.")
        }
        if let refused {
            Section {
                Label(refused, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Quiet.alarm)
                    .accessibilityIdentifier("host-refused")
            }
        }
    }

    private func reason(_ text: String?) -> String {
        (text?.isEmpty == false ? text! : "not installed").trimmingCharacters(in: CharacterSet(charactersIn: ". "))
    }

    private func pick(_ worker: FleetHostsWorker?) {
        maker = worker?.at ?? ""
        if let first = worker?.options?.available.first, !(worker?.options?.available.contains { $0.kind == kind } ?? false) {
            kind = first.kind
        }
        sizes(chosenKind)
    }

    private func sizes(_ kind: HostOptions.Kind?) {
        let steps = (kind?.defaults ?? VmSize()).steps
        (cpus, memoryGB, diskGB) = steps
    }

    private func create() {
        guard let host = hostName(name), let chosen = chosenKind else { return }
        refused = nil
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        let at = worker?.at
        let size = VmSize.chosen(cpus: cpus, memoryGB: memoryGB, diskGB: diskGB, defaults: chosen.defaults)
        starting = true
        Task {
            defer { starting = false }
            switch await model.startHostJob(.hostCreate(name: host, kind: chosen.kind, size: size, tags: hostTags(tags), at: at), at: at) {
            case .done(let value):
                startedAt = at
                job = startedJob(value) ?? ""
            case .refused(let message, _): refused = message
            case .uncertain(let message): refused = "\(message) It may have started; check Hosts before trying again."
            }
        }
    }
}

// MARK: A made host

/// A host a fleet worker made: its state and sizes, Start, Stop, Update, and Destroy.
struct MadeHostView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var at: String?
    var name: String
    @State private var confirmUpdate = false
    @State private var confirmDestroy = false
    /// The agents a refused Destroy named.
    @State private var busyAgents: [String]?
    @State private var asking = false
    /// The job this page started, followed until it ends.
    @State private var started: String?

    private var job: WireJob? {
        let jobs = model.jobs(at: at)
        if let started, let job = jobs[started] { return job }
        return jobs.host(name).flatMap { $0.running ? $0 : nil }
    }

    var body: some View {
        let host = model.madeHost(at: at, name: name)
        let parent = model.fleetHosts.first { $0.at == at }?.title ?? at ?? "This worker"
        List {
            if let host {
                RuledTable {
                    RuledRow("State", host.stateName).accessibilityIdentifier("host-state")
                    RuledRow("Kind", host.kindName).accessibilityIdentifier("host-kind")
                    RuledRow("Made by", parent).accessibilityIdentifier("host-parent")
                    RuledRow("Worker", host.linked ? "Linked" : "Not linked").accessibilityIdentifier("host-linked")
                    RuledRow("CPUs", "\(host.cpus)", mono: true).accessibilityIdentifier("host-cpus")
                    RuledRow("Memory", vmBytes(host.memory), mono: true).accessibilityIdentifier("host-memory")
                    RuledRow("Disk", vmBytes(host.disk), mono: true).accessibilityIdentifier("host-disk")
                    RuledRow(label: "Disk used", divider: false) {
                        Text(vmBytes(host.diskUsed)).font(Quiet.Fonts.figure) + Text(" of ").font(Quiet.Fonts.value)
                            + Text(vmBytes(host.disk)).font(Quiet.Fonts.figure)
                    }
                    .accessibilityIdentifier("host-disk-used")
                }
                .quietSettingsRow(separator: false)

                if let job {
                    SectionLabel(title: model.jobs.title(job)).quietSettingsRow(separator: false)
                    JobProgressView(job: job, retry: retry(job))
                        .quietSettingsRow(separator: false)
                }
                if job?.running != true {
                    actions(host)
                }
            } else if model.fleetHostsRead {
                Text("\(name) is no longer here.").peopleNote()
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle(name)
        .navigationBarTitleDisplayMode(.inline)
        .task { if !model.fleetHostsRead { await model.refreshFleetHosts() } }
        .refreshable { await model.refreshFleetHosts() }
        // Changed elsewhere, on another worker: its job is asked of that worker and followed.
        .task(id: host?.state) {
            if let host, ["creating", "updating", "busy"].contains(host.state), job == nil {
                await model.followHostJob(at: at, name: name)
            }
        }
        .onChange(of: job?.state) { _, state in
            if state == .done, job?.kind == .hostDestroy { dismiss() }
        }
        .confirmationDialog("Update \(name)?", isPresented: $confirmUpdate, titleVisibility: .visible) {
            Button("Update") { run("update") }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("A new OS disk on this install's host image. Its home disk stays. A running host stops and starts again.")
        }
        .confirmationDialog("Destroy \(name)?", isPresented: $confirmDestroy, titleVisibility: .visible) {
            Button("Destroy \(name)", role: .destructive) { run("destroy") }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Its worker leaves the fleet, and its VM and every disk of it are deleted.")
        }
        .alert(
            "Agents run on \(name)",
            isPresented: Binding(get: { busyAgents != nil }, set: { if !$0 { busyAgents = nil } })
        ) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(((busyAgents ?? []) + ["", "Stop them first."]).joined(separator: "\n"))
        }
    }

    @ViewBuilder private func actions(_ host: MadeHost) -> some View {
        Color.clear.frame(height: Quiet.Metrics.sectionAbove).quietSettingsRow(separator: false)
        if host.canStart {
            action("Start", id: "host-start") { run("start") }
        }
        if host.canStop {
            action("Stop", id: "host-stop") { run("stop") }
        }
        if host.canChange {
            action("Update", id: "host-update") { confirmUpdate = true }
            action("Destroy", id: "host-destroy", tone: Quiet.alarm) { confirmDestroy = true }
        }
    }

    private func action(_ title: String, id: String, tone: Color = Color.accentColor, _ perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            Text(title)
                .font(Quiet.Fonts.rowTitle)
                .foregroundStyle(tone)
                .padding(.vertical, Quiet.Metrics.rowPad)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(asking)
        .accessibilityIdentifier(id)
        .quietSettingsRow()
    }

    private func retry(_ job: WireJob) -> (() -> Void)? {
        let actions: [WireJobKind: String] = [.hostStart: "start", .hostStop: "stop", .hostUpdate: "update", .hostDestroy: "destroy"]
        guard let action = actions[job.kind] else { return nil }
        return { run(action) }
    }

    private func run(_ action: String) {
        asking = true
        Task {
            defer { asking = false }
            switch await model.startHostJob(.host(action, name: name, at: at), at: at) {
            case .done(let value): started = startedJob(value)
            case .refused(let message, _):
                if let agents = hostBusyAgents(message) {
                    busyAgents = agents
                } else {
                    model.toast = .init(text: message, isError: true)
                }
            case .uncertain(let message):
                model.toast = .init(text: "\(message) It may have started; check its state before trying again.", isError: true)
            }
            await model.refreshFleetHosts()
        }
    }
}

// MARK: A new sandbox project's runtime

/// Container, VM, or Micro VM for a new sandbox project, the ones that run here; a VM's sizes.
struct SandboxRuntimeSection: View {
    var runtimes: SandboxRuntimes
    @Binding var runtime: String
    @Binding var cpus: Int
    @Binding var memoryGB: Int
    @Binding var diskGB: Int

    private var chosen: SandboxRuntimes.Runtime? { runtimes.available.first { $0.runtime == runtime } }

    var body: some View {
        Section {
            if runtimes.available.count > 1 {
                Picker("Runtime", selection: $runtime) {
                    ForEach(runtimes.available) { Text($0.name).tag($0.runtime) }
                }
                .accessibilityIdentifier("sandbox-runtime-picker")
            }
            if chosen?.isVM == true {
                VmSizeFields(cpus: $cpus, memoryGB: $memoryGB, diskGB: $diskGB, prefix: "sandbox")
            }
        } footer: {
            VStack(alignment: .leading, spacing: 4) {
                switch chosen?.kind {
                case "vm": Text("VM: a full VM on this host.")
                case "microvm": Text("Micro VM: starts in seconds.")
                default: EmptyView()
                }
                ForEach(runtimes.unavailable) { Text(SandboxRuntimes.whyNot($0)) }
                if chosen?.isVM == true, let budget = runtimes.budget.line { Text(budget) }
            }
            .accessibilityIdentifier("sandbox-runtime-note")
        }
        .onChange(of: runtime) { size() }
        .onAppear { size() }
    }

    private func size() {
        guard let defaults = chosen?.defaults else { return }
        (cpus, memoryGB, diskGB) = defaults.steps
    }
}
