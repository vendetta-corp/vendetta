import MuxscopeKit
import SwiftUI

// MARK: Marks

/// Another person shares this chat or project: two people and their name,
/// dimmed while their Muxscope is not reachable.
struct SharedMark: View {
    var shared: WireSharedFrom?
    /// Without the name, where a row's project header already says it.
    var name = true

    var body: some View {
        if let shared {
            HStack(spacing: 3) {
                Image(systemName: "person.2.fill").imageScale(.small)
                if name { Text(shared.by).lineLimit(1) }
            }
            .font(.caption2.weight(.medium))
            .foregroundStyle(.secondary)
            .padding(.horizontal, 5)
            .padding(.vertical, 1)
            .overlay(Capsule().strokeBorder(Color.secondary.opacity(0.5), lineWidth: 0.5))
            .opacity(shared.state == .linked ? 1 : 0.55)
            .fixedSize()
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(shared.accessibilityLabel)
            .accessibilityIdentifier("shared-mark")
        }
    }
}

/// This person shares the chat or project: a share glyph and how many see it.
struct SharesMark: View {
    var shares: [WireShareTo]

    var body: some View {
        if !shares.isEmpty {
            HStack(spacing: 2) {
                Image(systemName: "person.2").imageScale(.small)
                Text("\(Set(shares.map(\.name)).count)")
            }
            .font(.caption2.weight(.medium))
            .foregroundStyle(.secondary)
            .fixedSize()
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(sharedWith(shares) ?? "")
            .accessibilityIdentifier("shares-mark")
        }
    }
}

/// In place of the composer, for a chat this person cannot prompt.
struct SharedComposerNote: View {
    var note: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "eye")
            Text(note).fixedSize(horizontal: false, vertical: true)
        }
        .font(.footnote)
        .foregroundStyle(.secondary)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(.bar)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("shared-composer-note")
    }
}

// MARK: Share sheet

/// Shares a container project, in full, with a person, and lists whom it is
/// shared with, each with Remove. A host project says only container projects
/// can be shared.
struct ShareSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var project: String
    @State private var person = ""
    @State private var removing: WireShare?

    var body: some View {
        let shared = Set(current.map(\.person))
        let people = (model.people?.others ?? []).filter { !shared.contains($0.name) }
        NavigationStack {
            Form {
                if !shareable {
                    Section {
                        Label(onlyContainersShare, systemImage: "shippingbox")
                            .foregroundStyle(.secondary)
                            .accessibilityIdentifier("share-host-note")
                    }
                } else {
                    Section {
                        if model.people == nil {
                            Text("Loading people…").foregroundStyle(.secondary)
                        } else if people.isEmpty {
                            Text(shared.isEmpty ? "Nobody else uses Muxscope on this computer." : "Everyone here has it already.")
                                .foregroundStyle(.secondary)
                        } else {
                            Picker("Person", selection: $person) {
                                Text("Choose").tag("")
                                ForEach(people, id: \.name) { person in
                                    Text(person.state == .linked ? person.display_name : "\(person.display_name) (not reachable)")
                                        .tag(person.name)
                                }
                            }
                            .accessibilityIdentifier("share-person")
                            Button {
                                guard let chosen = people.first(where: { $0.name == person }) else { return }
                                Task {
                                    if await model.share(project: project, with: chosen) { person = "" }
                                }
                            } label: {
                                HStack {
                                    Text("Share")
                                    if model.sharingBusy.contains("project:\(project)") { Spacer(); ProgressView() }
                                }
                            }
                            .disabled(person.isEmpty || model.sharingBusy.contains("project:\(project)"))
                            .accessibilityIdentifier("share-button")
                        }
                    } header: {
                        Text("Share \(project)")
                    } footer: {
                        Text(shareSummary)
                    }
                    if !current.isEmpty {
                        Section("Shared With") {
                            ForEach(current, id: \.id) { share in
                                ShareRow(share: share, detail: nil) { removing = share }
                            }
                        }
                    }
                }
            }
            .navigationTitle("Share")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .task {
                await model.refreshPeople()
                await model.refreshShares()
            }
            .modifier(UnshareDialog(share: $removing))
        }
    }

    private var shareable: Bool { model.listing.groups.values.contains { $0.name == project && $0.shareable } }

    private var current: [WireShare] {
        (model.shares?.given(project: project) ?? []).sorted { $0.name < $1.name }
    }
}

/// One share: who, what, and Remove.
struct ShareRow: View {
    @Environment(AppModel.self) private var model
    var share: WireShare
    var detail: String?
    var remove: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            AgentAvatar(name: share.name, state: nil, size: 34)
            VStack(alignment: .leading, spacing: 2) {
                Text(share.name).font(.body.weight(.medium))
                if let detail { Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
            }
            Spacer(minLength: 4)
            if model.sharingBusy.contains(share.id) {
                ProgressView()
            } else {
                Button("Remove", role: .destructive, action: remove)
                    .buttonStyle(.borderless)
                    .accessibilityIdentifier("unshare-\(share.person)")
            }
        }
        .swipeActions { Button("Remove", role: .destructive, action: remove) }
        .accessibilityIdentifier("share-\(share.id)")
    }
}

/// Asks before a share ends.
struct UnshareDialog: ViewModifier {
    @Environment(AppModel.self) private var model
    @Binding var share: WireShare?

    func body(content: Content) -> some View {
        content.confirmationDialog(
            "Stop sharing \(share?.project ?? "") with \(share?.name ?? "")?",
            isPresented: Binding(get: { share != nil }, set: { if !$0 { share = nil } }), titleVisibility: .visible
        ) {
            if let share { Button("Remove", role: .destructive) { Task { await model.unshare(share) } } }
        } message: {
            Text("Its chats go from their devices at once. A turn they started runs on.")
        }
    }
}

// MARK: Shares in Settings

/// Every share: the projects this person shares and with whom, and those
/// others share with them, with Leave.
struct SharesView: View {
    @Environment(AppModel.self) private var model
    @State private var leaving: WireReceivedShare?
    @State private var removing: WireShare?

    var body: some View {
        let shares = model.shares ?? .none
        List {
            Section {
                if shares.received.isEmpty {
                    Text("Nobody shares a project with you yet.").foregroundStyle(.secondary)
                }
                ForEach(shares.received, id: \.id) { share in
                    Button {
                        if let group = share.group, let name = model.listing.groups[group]?.name { model.push(.project(name)) }
                    } label: {
                        HStack(spacing: 12) {
                            AgentAvatar(name: share.by, state: nil, size: 34)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(share.project).font(.body.weight(.medium)).foregroundStyle(.primary)
                                Text("Shared by \(share.by)" + (share.state == .linked ? "" : " · not reachable"))
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                        }
                    }
                    .swipeActions { Button("Leave", role: .destructive) { leaving = share } }
                    .contextMenu { Button("Leave", systemImage: "rectangle.portrait.and.arrow.right", role: .destructive) { leaving = share } }
                    .accessibilityIdentifier("received-\(share.id)")
                }
            } header: {
                Text("Shared with Me")
            }
            Section {
                if shares.given.isEmpty {
                    Text("Share a container project from its menu.").foregroundStyle(.secondary)
                }
                ForEach(shares.given, id: \.id) { share in
                    ShareRow(share: share, detail: share.project) { removing = share }
                }
            } header: {
                Text("Shared by Me")
            }
        }
        .navigationTitle("Sharing")
        .refreshable { await model.refreshShares() }
        .task { await model.refreshSharing() }
        .modifier(LeaveShareDialog(share: leaving, isPresented: Binding(get: { leaving != nil }, set: { if !$0 { leaving = nil } })))
        .modifier(UnshareDialog(share: $removing))
        .accessibilityIdentifier("shares-view")
    }
}

/// Leaves a project another person shares, after asking.
struct LeaveShareDialog: ViewModifier {
    @Environment(AppModel.self) private var model
    var share: WireReceivedShare?
    @Binding var isPresented: Bool

    func body(content: Content) -> some View {
        content.confirmationDialog("Leave \(share?.project ?? "")?", isPresented: $isPresented, titleVisibility: .visible) {
            if let share { Button("Leave", role: .destructive) { Task { await model.leave(share) } } }
        } message: {
            Text("Its chats go from your devices. \(share?.by ?? "They") can share it again.")
        }
    }
}

// MARK: Jobs

/// A job's steps: done, the one it is on with a spinner, the failed one with
/// its error, and those to come; Retry reruns it, every step checking first.
struct JobProgressView: View {
    @Environment(AppModel.self) private var model
    var job: WireJob
    var retry: (() -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if job.running && job.step == nil {
                HStack(spacing: 10) {
                    ProgressView().controlSize(.small).frame(width: 20)
                    Text("Starting…").foregroundStyle(.secondary)
                }
                .font(.subheadline)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("job-starting")
            }
            ForEach(job.progress) { step in
                HStack(spacing: 10) {
                    Group {
                        switch step.status {
                        case .done: Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                        case .running: ProgressView().controlSize(.small)
                        case .failed: Image(systemName: "xmark.circle.fill").foregroundStyle(.red)
                        case .waiting: Image(systemName: "circle").foregroundStyle(.tertiary)
                        }
                    }
                    .frame(width: 20)
                    Text(step.title)
                        .foregroundStyle(step.status == .waiting ? .secondary : .primary)
                }
                .font(.subheadline)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("job-step-\(step.id)")
            }
            if job.state == .failed {
                if model.simple && job.kind == .projectCreate {
                    // Simple says what went wrong; the step's log waits behind Details.
                    Text(plainJobFailure(kind: job.kind, error: job.error))
                        .font(.subheadline)
                        .foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("job-failure")
                    if let error = job.error {
                        DisclosureGroup("Details") { log(error) }
                            .font(.footnote)
                            .accessibilityIdentifier("job-details")
                    }
                } else if let error = job.error {
                    log(error)
                }
                if let retry {
                    Button("Retry", systemImage: "arrow.clockwise", action: retry)
                        .buttonStyle(.bordered)
                        .accessibilityIdentifier("job-retry")
                }
            }
        }
        .padding(.vertical, 4)
    }

    private func log(_ error: String) -> some View {
        Text(error)
            .font(.caption.monospaced())
            .foregroundStyle(.secondary)
            .textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityIdentifier("job-error")
    }
}

// MARK: Machine panel

/// A container project's machine: its state, where it came from, and Start,
/// Stop, Fetch, Recreate, Update, and Remove. For another person's, the admin's.
struct MachinePanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// The person whose project it is; nil for this person's own.
    var instance: String?
    var project: String
    @State private var busy: String?
    /// For a folder the person brought: whether it goes too; one Muxscope made always does.
    @State private var deleteFolder = false
    @State private var plan: RemovalPlan?
    @State private var removeJob: String?
    @State private var recreateJob: String?
    @State private var confirmRecreate = false
    /// A start or stop asked for here, until the listed state shows it.
    @State private var change: MachineChange?
    /// What the worker said a fetch did, shown under the actions.
    @State private var said: String?
    /// Why the worker refused the removal, shown where it was asked.
    @State private var removeRefused: String?
    @State private var finishJob: String?

    var body: some View {
        let list = model.containerProjects[instance ?? ""]
        let machine = list?.first { $0.name == project }
        let error = model.containerProjectsError[instance ?? ""]
        // Simple mode's words for updating its machine.
        let update = MachineUpdateConfirm(project: project, running: machine?.state == .running)
        NavigationStack {
            Form {
                if let machine {
                    Section {
                        LabeledContent {
                            HStack(spacing: 6) {
                                if let change, !change.settled(machine.state) {
                                    ProgressView().controlSize(.mini)
                                } else {
                                    Circle().fill(color(machine.state)).frame(width: 8, height: 8)
                                }
                                Text(machine.shownState(change))
                            }
                        } label: {
                            Text("State")
                        }
                        .accessibilityIdentifier("machine-state")
                        // Simple mode shows how it runs, not what it is made of.
                        if !model.simple {
                            LabeledContent("Repository", value: machine.repo)
                            LabeledContent("Began", value: machine.originLabel)
                            LabeledContent("Memory", value: machine.memory)
                        }
                        LabeledContent("Agents", value: "\(machine.agents)")
                        if !machine.image_current && machine.state != .absent && model.simple {
                            Label("A newer machine is ready. Update it when it suits you.", systemImage: "arrow.triangle.2.circlepath")
                                .font(.footnote).foregroundStyle(.orange)
                                .accessibilityIdentifier("machine-image-stale")
                        } else if !machine.image_current && machine.state != .absent {
                            Label("Its image is older than this Muxscope's. Recreate it to rebuild after the update.", systemImage: "arrow.triangle.2.circlepath")
                                .font(.footnote).foregroundStyle(.orange)
                                .accessibilityIdentifier("machine-image-stale")
                        }
                        if let error = machine.shownError(change) {
                            Text(error).font(.footnote).foregroundStyle(.red)
                        }
                    } header: {
                        Text(instance.map { "\(model.people?.displayName($0) ?? $0)'s \(project)" } ?? project)
                    }
                    if !model.simple, let unfetched = machine.unfetched, !unfetched.isEmpty {
                        Section {
                            ForEach(unfetched, id: \.self) { Text($0).font(.body.monospaced()) }
                        } header: {
                            Text("Not Fetched")
                        } footer: {
                            Text("Branches in the machine not yet fetched into \(machine.repo). Fetch brings them over.")
                        }
                    }
                    if machine.state == .absent {
                        // Recorded with no machine: being made while its create runs, else never finished.
                        let creating = model.jobs.all.contains {
                            $0.kind == .projectCreate && $0.running && $0.target == project && $0.instance == instance
                        }
                        Section {
                            if let id = finishJob, let job = model.jobs[id] {
                                JobProgressView(job: job) { finish() }
                            } else if creating {
                                HStack { ProgressView(); Text("Its machine is being made.").foregroundStyle(.secondary) }
                            } else {
                                Text("Its machine was never finished. Finish creating it, or remove it.")
                                    .foregroundStyle(.red)
                                Button { finish() } label: { Label("Finish Creating", systemImage: "play.fill") }
                                    .disabled(busy != nil)
                                    .accessibilityIdentifier("machine-finish")
                            }
                        }
                    } else {
                    Section {
                        // While a start or stop settles, neither is offered again.
                        if machine.canStart && change.map({ $0.settled(machine.state) }) ?? true {
                            action("Start", "play.fill", "start")
                        }
                        if machine.canStop && change.map({ $0.settled(machine.state) }) ?? true {
                            action("Stop", "stop.fill", "stop")
                        }
                        if model.simple {
                            // Recreating, offered only when there is something newer to run.
                            if !machine.image_current {
                                Button { confirmRecreate = true } label: {
                                    Label("Update the Machine…", systemImage: "arrow.triangle.2.circlepath")
                                }
                                .disabled(busy != nil)
                                .accessibilityIdentifier("machine-update-simple")
                            }
                        } else {
                            if machine.canFetch { action("Fetch Branches", "arrow.down.circle", "fetch") }
                            action("Update Muxscope Inside", "arrow.up.circle", "update")
                            Button { confirmRecreate = true } label: { Label("Recreate…", systemImage: "arrow.triangle.2.circlepath") }
                                .disabled(busy != nil)
                        }
                    } footer: {
                        VStack(alignment: .leading, spacing: 6) {
                            // What the last action said, here: a toast would be behind this sheet.
                            if let said {
                                Label(said, systemImage: "checkmark.circle")
                                    .foregroundStyle(Quiet.ink2)
                                    .accessibilityIdentifier("machine-said")
                            }
                            if !model.simple {
                                Text("Recreating makes a new container from the current image; the volumes and clone stay.")
                            }
                        }
                    }
                    }
                    if let id = recreateJob, let job = model.jobs[id] {
                        Section(model.simple ? "Updating" : "Recreating") { JobProgressView(job: job) { recreate() } }
                    }
                    if let id = removeJob, let job = model.jobs[id] {
                        Section("Removing") { JobProgressView(job: job) { if let plan { remove(plan) } } }
                    } else {
                        Section {
                            // A folder the person brought is theirs to keep.
                            if machine.origin == .existing {
                                Toggle("Also delete \(ProjectSession(name: project, cwd: machine.repo).shortPath)", isOn: $deleteFolder)
                                    .accessibilityIdentifier("machine-delete-folder")
                            }
                            Button(role: .destructive) { Task { await planRemoval() } } label: {
                                Label(model.simple ? "Remove Project…" : "Remove Container Project…", systemImage: "trash")
                            }
                            .disabled(busy != nil)
                            .accessibilityIdentifier("machine-remove")
                        } footer: {
                            VStack(alignment: .leading, spacing: 6) {
                                if let removeRefused {
                                    Text(removeRefused).foregroundStyle(.red).accessibilityIdentifier("machine-remove-refused")
                                }
                                Text(
                                    machine.origin == .existing
                                        ? "Its machine, volumes, and clone go; your folder stays unless you say so. Anyone it is shared with loses it first."
                                        : "Its machine, volumes, clone, and folder go. Anyone it is shared with loses it first.")
                            }
                        }
                    }
                } else if let error {
                    Section { Text(error).foregroundStyle(.red) }
                } else if list != nil {
                    Section { Text("\(project) is not a container project.").foregroundStyle(.secondary) }
                } else {
                    Section { HStack { ProgressView(); Text("Loading…").foregroundStyle(.secondary) } }
                }
            }
            .navigationTitle("Machine")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .refreshable { await model.refreshContainerProjects(instance: instance) }
            .task { await model.refreshContainerProjects(instance: instance) }
            .onChange(of: model.jobs.all.filter { !$0.running }.count) {
                // A finished job changed the machine: read it again until it shows.
                Task { await settle() }
            }
            .task(id: removeJob) {
                // Removed: nothing of it is left open, this sheet or its project's page.
                guard let id = removeJob else { return }
                while !Task.isCancelled {
                    if let state = model.jobs[id]?.state, state != .running {
                        if state == .done {
                            // The sheet goes first: its project's page presents it.
                            dismiss()
                            if instance == nil {
                                // Not this view's task, which ends with the sheet.
                                let model = model, project = project
                                Task { @MainActor in
                                    try? await Task.sleep(nanoseconds: 500_000_000)
                                    model.projectRemoved(project)
                                }
                            }
                        }
                        return
                    }
                    try? await Task.sleep(nanoseconds: 300_000_000)
                }
            }
            .confirmationDialog(
                model.simple ? update.title : "Recreate \(project)?", isPresented: $confirmRecreate,
                titleVisibility: .visible
            ) {
                Button(
                    model.simple ? update.button : (machine?.state == .running ? "Stop and Recreate" : "Recreate"),
                    role: .destructive
                ) { recreate() }
            } message: {
                if model.simple {
                    Text(update.message)
                } else {
                    Text(
                        machine?.state == .running
                            ? "It stops first, so its agents end; their conversations stay and resume in the new container."
                            : "It starts again on Muxscope's current image, keeping its login, conversations, and clone.")
                }
            }
            .sheet(item: $plan) { plan in
                RemovalSheet(
                    title: "Remove \(project)?", warning: nil, lines: plan.plainLines, confirmName: nil,
                    losses: plan.warnings, action: plan.warnings.isEmpty ? "Remove" : "Remove and Lose It"
                ) {
                    self.plan = plan
                    remove(plan)
                }
            }
        }
    }

    private func color(_ state: WireContainerState) -> Color {
        switch state {
        case .running: .green
        case .stopped: .gray
        case .absent: .secondary
        case .unreachable, .unavailable: .orange
        }
    }

    private func action(_ title: String, _ symbol: String, _ name: String) -> some View {
        Button {
            Task {
                busy = name
                let asked: MachineChange? = name == "start" ? .starting : name == "stop" ? .stopping : nil
                if asked != nil { change = asked }
                let outcome = await model.change(.machine(name, instance: instance, name: project), success: success(name, title))
                busy = nil
                // Fetch says what it brought over, in the worker's words.
                if name == "fetch", case .done(let value) = outcome {
                    said = value["said"].string ?? "Fetched"
                }
                if case .done = outcome {
                    await settle()
                } else {
                    change = nil
                    await model.refreshContainerProjects(instance: instance)
                }
            }
        } label: {
            HStack {
                Label(title, systemImage: symbol)
                if busy == name { Spacer(); ProgressView() }
            }
        }
        .disabled(busy != nil)
        .accessibilityIdentifier("machine-\(name)")
    }

    /// What a done action says; Fetch's own sentence follows its reply.
    private func success(_ name: String, _ title: String) -> String? {
        switch name {
        case "start": "\(project) is starting"
        case "stop": "\(project) is stopping"
        case "fetch": nil
        default: "\(project): \(title.lowercased()) done"
        }
    }

    /// Reads the machine again until a start or stop asked for shows, the
    /// worker relinking it within seconds; at most about 30 seconds.
    private func settle() async {
        for _ in 0..<20 {
            await model.refreshContainerProjects(instance: instance)
            let state = model.containerProjects[instance ?? ""]?.first { $0.name == project }?.state
            guard let wanted = change, let state, !wanted.settled(state) else { break }
            try? await Task.sleep(nanoseconds: 1_500_000_000)
        }
        change = nil
    }

    private func recreate() {
        Task {
            if case .done(let value) = await model.startJob(.recreate(instance: instance, name: project)) {
                recreateJob = startedJob(value)
            }
        }
    }

    private func planRemoval() async {
        busy = "remove"
        defer { busy = nil }
        switch await model.sharing(.removeProjectPlan(instance: instance, name: project, deleteFolder: deleteFolder)) {
        case .done(let value):
            if let plan = RemovalPlan(value) { self.plan = plan } else {
                model.toast = .init(text: "Muxscope sent a plan this app cannot read", isError: true)
            }
        case .refused(let message, _), .uncertain(let message):
            model.toast = .init(text: message, isError: true)
        }
    }

    private func remove(_ plan: RemovalPlan) {
        removeRefused = nil
        Task {
            switch await model.startJob(.removeProject(instance: instance, plan: plan.plan), inline: true) {
            case .done(let value): removeJob = startedJob(value)
            case .refused(let message, _): removeRefused = message
            case .uncertain(let message): removeRefused = "\(message) It may have started; look before trying again."
            }
        }
    }

    private func finish() {
        Task {
            if case .done(let value) = await model.startJob(.finish(instance: instance, name: project)) {
                finishJob = startedJob(value)
            }
        }
    }
}

extension RemovalPlan: Identifiable {
    public var id: String { plan }
}

/// Confirms a removal with its plan's lines; with `confirmName`, only once the
/// name is typed; with `force`, only once dropping unfetched branches is chosen.
struct RemovalSheet: View {
    @Environment(\.dismiss) private var dismiss
    var title: String
    var warning: String?
    var lines: [String]
    var confirmName: String?
    /// What would be lost, said plainly before the button.
    var losses: [String] = []
    var action: String
    var remove: () -> Void
    @State private var typed = ""

    var body: some View {
        NavigationStack {
            Form {
                if let warning {
                    Section { Text(warning).font(.body.weight(.medium)).foregroundStyle(.red) }
                }
                Section("What Goes") {
                    ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                        Text(line).font(.callout).fixedSize(horizontal: false, vertical: true)
                    }
                }
                if !losses.isEmpty {
                    Section {
                        ForEach(Array(losses.enumerated()), id: \.offset) { _, loss in
                            Label(loss, systemImage: "exclamationmark.triangle.fill")
                                .font(.callout.weight(.medium))
                                .foregroundStyle(.red)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    } header: {
                        Text("Will Be Lost")
                    }
                    .accessibilityIdentifier("removal-losses")
                }
                if let confirmName {
                    Section {
                        TextField(confirmName, text: $typed)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .accessibilityIdentifier("removal-name")
                    } header: {
                        Text("Type \(confirmName) to confirm")
                    }
                }
                Section {
                    Button(action, role: .destructive) {
                        remove()
                        dismiss()
                    }
                    .disabled(confirmName != nil && typed != confirmName)
                    .accessibilityIdentifier("removal-confirm")
                }
            }
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}

// MARK: New container project

/// Makes a container project: an existing folder ("Run in a container"), an
/// empty repository, or a clone; the admin picks whose. Then each step's
/// progress, and Retry if one fails. A folder that is not a git repository is
/// made one only when the person says so.
struct NewContainerProjectSheet: View {
    enum Source: String, CaseIterable, Identifiable {
        case existing, new, clone
        var id: Self { self }
        var title: String {
            switch self {
            case .existing: "Folder"
            case .new: "Empty"
            case .clone: "Clone"
            }
        }
    }

    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// The folder of the project to run in a container; nil for a new one.
    var folder: String?
    @State private var source = Source.new
    @State private var name = ""
    @State private var url = ""
    @State private var path = ""
    /// The person whose project it is; "" for this person's own.
    @State private var instance = ""
    @State private var job: String?
    @State private var sent: ProjectSource?
    @State private var askGit = false
    @State private var starting = false
    /// Why the worker refused the last Create, shown under the fields until something changes.
    @State private var refused: String?
    /// A provider's project source whose items are being picked from.
    @State private var picking: ProviderSource?

    var body: some View {
        NavigationStack {
            Form {
                if let id = job, let job = model.jobs[id] {
                    Section {
                        JobProgressView(job: job) { if let sent { create(sent, makeGit: false) } }
                    } header: {
                        Text(job.title)
                    } footer: {
                        if job.state == .done { Text("\(job.target) is ready. New agents in it start in its machine.") }
                    }
                } else if job != nil {
                    Section { HStack { ProgressView(); Text("Starting…").foregroundStyle(.secondary) } }
                } else {
                    form
                }
            }
            .navigationTitle(folder != nil ? "Run in a Container" : "New Project")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(job == nil ? "Cancel" : "Done") { dismiss() } }
                if job == nil {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Create") { if let chosen { create(chosen, makeGit: false) } }
                            .disabled(chosen == nil || chosen?.name == nil || starting)
                            .accessibilityIdentifier("container-create")
                    }
                }
            }
            .onAppear {
                if let folder {
                    source = .existing
                    path = folder
                }
            }
            .onChange(of: [name, url, path, instance, source.rawValue]) { refused = nil }
            .task { if model.state.admin { await model.refreshPeople() } }
            .task { if model.providers == nil { await model.refreshProviders() } }
            .sheet(item: $picking) { offer in
                ProviderItemsPicker(source: offer) { item in
                    // As the URL path does: a clone named after its URL.
                    source = .clone
                    url = item.clone_url
                    name = ""
                    create(item.source, makeGit: false)
                }
                .environment(model)
            }
            .alert("Make it a git repository?", isPresented: $askGit) {
                Button("Make it a git repository") { if let sent { create(sent, makeGit: true) } }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("\(path) is not a git repository. Muxscope runs git init and commits what is there, once, so the machine can clone it.")
            }
        }
    }

    @ViewBuilder private var form: some View {
        // Simple mode makes this person's own, empty or copied from a URL.
        if !model.simple, model.state.admin, let people = model.people, !people.others.isEmpty {
            Section {
                Picker("For", selection: $instance) {
                    Text(people.me?.display_name ?? "Me").tag("")
                    ForEach(people.others, id: \.name) { Text($0.display_name).tag($0.name) }
                }
                .accessibilityIdentifier("container-instance")
            } footer: {
                Text("As the admin, you can make one in anyone's Muxscope.")
            }
        }
        if folder == nil && !model.simple {
            Section {
                Picker("From", selection: $source) {
                    ForEach(Source.allCases) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
                .accessibilityIdentifier("container-source")
            }
        }
        Section {
            switch source {
            case .existing:
                TextField("~/projects/name", text: $path)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                    .font(.body.monospaced())
                    .accessibilityIdentifier("container-folder")
            case .new:
                TextField("Name", text: $name)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                    .accessibilityIdentifier("container-name")
            case .clone:
                TextField("https://… or git@…", text: $url)
                    .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                    .accessibilityIdentifier("container-url")
                TextField(url.isEmpty ? "Name" : ProjectSource.cloneName(url), text: $name)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                    .accessibilityIdentifier("container-clone-name")
            }
            if folder == nil && model.simple {
                Button(source == .clone ? "Start empty instead" : "Copy from a Git URL instead") {
                    Haptics.select()
                    source = source == .clone ? .new : .clone
                }
                .accessibilityIdentifier("container-simple-source")
            }
        } footer: {
            // What the worker will make of it: it folds the name the same way and is the one rule.
            let folded = chosen?.name
            if chosen != nil, folded == nil {
                Text(source == .existing ? "Its folder name has no letters or digits a project name can use." : "Use some letters or digits.")
                    .foregroundStyle(.red)
                    .accessibilityIdentifier("container-name-preview")
            } else {
                switch source {
                case .existing:
                    let machine = folded.flatMap { $0 == chosen?.typed ? nil : $0 }
                    Text("The machine\(machine.map { ", \($0)," } ?? "") clones this repository; its own agents keep running here, and new ones start in the machine.")
                case .new:
                    Text(folded.map { "Makes ~/projects/\($0), an empty repository with one empty commit." } ?? "An empty repository in ~/projects, under the name you type, with one empty commit.")
                        .accessibilityIdentifier("container-name-preview")
                case .clone:
                    Text("\(folded.map { "Makes ~/projects/\($0)" } ?? "Cloned into ~/projects"), with \(instance.isEmpty ? "your" : "their") git credentials.")
                        .accessibilityIdentifier("container-name-preview")
                }
            }
        }
        // Each connected provider's project source, beside the URL: this person's own projects only.
        if folder == nil, instance.isEmpty, source != .existing, let sources = model.providers?.projectSources, !sources.isEmpty {
            Section {
                ForEach(sources) { provider in
                    ProjectSourceButton(source: provider) {
                        Haptics.select()
                        picking = provider
                    }
                }
            }
        }
        if let refused {
            Section {
                Label(refused, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Quiet.alarm)
                    .accessibilityIdentifier("container-refused")
            }
        }
        Section {
            EmptyView()
        } footer: {
            Text("The first machine builds its image, which takes a few minutes. You can close this; the progress stays here.")
        }
    }

    private var chosen: ProjectSource? {
        func clean(_ text: String) -> String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
        switch source {
        case .existing: return clean(path).isEmpty ? nil : .existing(clean(path))
        case .new: return clean(name).isEmpty ? nil : .new(clean(name))
        case .clone:
            guard !clean(url).isEmpty else { return nil }
            return .clone(clean(url), name: clean(name).isEmpty ? nil : clean(name))
        }
    }

    private func create(_ from: ProjectSource, makeGit: Bool) {
        refused = nil
        // The keyboard goes, so the progress, or the git question, shows whole.
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        sent = from
        starting = true
        Task {
            defer { starting = false }
            switch await model.startJob(
                .createProject(instance: instance.isEmpty ? nil : instance, from: from, makeGit: makeGit), inline: true)
            {
            case .done(let value): job = startedJob(value) ?? ""
            case .refused(_, let refusal) where refusal == .notGit: askGit = true
            // Every other refusal says why, here: the toast is behind this sheet.
            case .refused(let message, _): refused = message
            case .uncertain(let message): refused = "\(message) It may have started; check its progress before trying again."
            }
        }
    }
}

/// A project's group: its machine, the person who shares it, and how many
/// this person shares it with.
struct GroupMark: View {
    @Environment(AppModel.self) private var model
    /// The project's name, as its section is titled.
    var project: String

    var body: some View {
        if let group = model.listing.groups.values.first(where: { $0.name == project }) {
            HStack(spacing: 5) {
                if let by = group.sharedBy {
                    let received = model.shares?.received(group: group.id)
                    SharedMark(shared: WireSharedFrom(by: by, state: received?.state ?? .linked))
                } else if group.machine != nil {
                    let shares = model.shares?.given(project: project) ?? []
                    SharesMark(shares: shares.map { WireShareTo(id: $0.id, name: $0.name) })
                }
            }
        }
    }
}
