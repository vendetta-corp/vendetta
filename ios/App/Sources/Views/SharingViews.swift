import VendettaKit
import SwiftUI

// MARK: Marks

/// Another person shares this chat or project: two people and their name,
/// dimmed while their Vendetta is not reachable.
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

// MARK: Leaving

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
    var person: String?
    var project: String
    @State private var busy: String?
    /// For a folder the person brought: whether it goes too; one Vendetta made always does.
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
        let list = model.containerProjects[person ?? ""]
        let machine = list?.first { $0.name == project }
        let error = model.containerProjectsError[person ?? ""]
        // Simple mode's words for updating its machine.
        let update = MachineUpdateConfirm(project: project, running: machine?.state == .running)
        // Made again on a new image: nothing to do with it until it runs, whatever the list read meanwhile.
        let updating = machine?.updating(jobs: model.jobs, person: person) == true
        let boxes = model.containerBoxes[person ?? ""] ?? []
        NavigationStack {
            Form {
                if let machine {
                    Section {
                        LabeledContent {
                            HStack(spacing: 6) {
                                if updating || change.map({ !$0.settled(machine.state) }) == true {
                                    ProgressView().controlSize(.mini)
                                } else {
                                    Circle().fill(color(machine.state)).frame(width: 8, height: 8)
                                }
                                Text(updating ? WireContainerState.updating.label : machine.shownState(change))
                            }
                        } label: {
                            Text("State")
                        }
                        .accessibilityIdentifier("machine-state")
                        // Where it runs: a box by name; this computer said only where boxes are set up.
                        if let place = machine.boxLabel ?? (boxes.isEmpty ? nil : "This computer") {
                            LabeledContent("Runs on", value: place)
                                .accessibilityIdentifier("machine-box")
                        }
                        // Simple mode shows how it runs, not what it is made of.
                        if !model.simple {
                            LabeledContent("Repository", value: machine.repo)
                            LabeledContent("Began", value: machine.originLabel)
                            LabeledContent("Memory", value: machine.memory)
                        }
                        LabeledContent("Agents", value: "\(machine.agents)")
                        // While its image is replaced: no warning, and no error from the moment it was gone.
                        if updating {
                            EmptyView()
                        } else if !machine.image_current && machine.state != .absent && model.simple {
                            Label("A newer container is ready. Update it when it suits you.", systemImage: "arrow.triangle.2.circlepath")
                                .font(.footnote).foregroundStyle(.orange)
                                .accessibilityIdentifier("machine-image-stale")
                        } else if !machine.image_current && machine.state != .absent {
                            Label("Its image is older than this Vendetta's. Recreate it to rebuild after the update.", systemImage: "arrow.triangle.2.circlepath")
                                .font(.footnote).foregroundStyle(.orange)
                                .accessibilityIdentifier("machine-image-stale")
                        }
                        if !updating, let error = machine.shownError(change) {
                            Text(error).font(.footnote).foregroundStyle(.red)
                        }
                    } header: {
                        Text(person.map { "\(model.people?.displayName($0) ?? $0)'s \(project)" } ?? project)
                    }
                    if !model.simple, let unfetched = machine.unfetched, !unfetched.isEmpty {
                        Section {
                            ForEach(unfetched, id: \.self) { Text($0).font(.body.monospaced()) }
                        } header: {
                            Text("Not Fetched")
                        } footer: {
                            Text("Branches in the container not yet fetched into \(machine.repo). Fetch brings them over.")
                        }
                    }
                    if updating {
                        // Its progress in place of the actions: the recreate's, else the update of every machine.
                        let job = recreateJob.flatMap { model.jobs[$0] }.flatMap { $0.running ? $0 : nil }
                            ?? model.jobs.all.first {
                                $0.kind == .machineRecreate && $0.running && $0.target == project && $0.person == person
                            }
                            ?? model.jobs.all.first { $0.kind == .machinesUpdate && $0.running }
                        Section {
                            if let job {
                                JobProgressView(job: job)
                            } else {
                                HStack { ProgressView(); Text("Its container is being made again.").foregroundStyle(.secondary) }
                            }
                        } header: {
                            Text("Updating")
                        } footer: {
                            Text("It moves to the new image; its volumes and clone stay. Its conversations resume once it runs.")
                                .accessibilityIdentifier("machine-updating")
                        }
                    } else if machine.state == .absent {
                        // Recorded with no machine: being made while its create runs, else never finished.
                        let creating = model.jobs.all.contains {
                            $0.kind == .projectCreate && $0.running && $0.target == project && $0.person == person
                        }
                        Section {
                            if let id = finishJob, let job = model.jobs[id] {
                                JobProgressView(job: job) { finish() }
                            } else if creating {
                                HStack { ProgressView(); Text("Its container is being made.").foregroundStyle(.secondary) }
                            } else {
                                Text("Its container was never finished. Finish creating it, or remove it.")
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
                                    Label("Update the Container…", systemImage: "arrow.triangle.2.circlepath")
                                }
                                .disabled(busy != nil)
                                .accessibilityIdentifier("machine-update-simple")
                            }
                        } else {
                            if machine.canFetch { action("Fetch Branches", "arrow.down.circle", "fetch") }
                            action("Update Vendetta Inside", "arrow.up.circle", "update")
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
                    if !updating, let id = recreateJob, let job = model.jobs[id] {
                        Section(model.simple ? "Updating" : "Recreating") { JobProgressView(job: job) { recreate() } }
                    }
                    if let id = removeJob, let job = model.jobs[id] {
                        Section("Removing") { JobProgressView(job: job) { if let plan { remove(plan) } } }
                    } else if !updating {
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
                                        ? "Its container, volumes, and clone go; your folder stays unless you say so. Anyone it is shared with loses it first."
                                        : "Its container, volumes, clone, and folder go. Anyone it is shared with loses it first.")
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
            .navigationTitle("\(project) container")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .refreshable { await model.refreshContainerProjects(person: person) }
            .task { await model.refreshContainerProjects(person: person) }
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
                            if person == nil {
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
                            : "It starts again on Vendetta's current image, keeping its login, conversations, and clone.")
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
        case .absent, .updating: .secondary
        case .unreachable, .unavailable: .orange
        }
    }

    private func action(_ title: String, _ symbol: String, _ name: String) -> some View {
        Button {
            Task {
                busy = name
                let asked: MachineChange? = name == "start" ? .starting : name == "stop" ? .stopping : nil
                if asked != nil { change = asked }
                let outcome = await model.change(.machine(name, person: person, name: project), success: success(name, title))
                busy = nil
                // Fetch says what it brought over, in the worker's words.
                if name == "fetch", case .done(let value) = outcome {
                    said = value["said"].string ?? "Fetched"
                }
                if case .done = outcome {
                    await settle()
                } else {
                    change = nil
                    await model.refreshContainerProjects(person: person)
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
            await model.refreshContainerProjects(person: person)
            let state = model.containerProjects[person ?? ""]?.first { $0.name == project }?.state
            guard let wanted = change, let state, !wanted.settled(state) else { break }
            try? await Task.sleep(nanoseconds: 1_500_000_000)
        }
        change = nil
    }

    private func recreate() {
        Task {
            if case .done(let value) = await model.startJob(.recreate(person: person, name: project)) {
                recreateJob = startedJob(value)
            }
        }
    }

    private func planRemoval() async {
        busy = "remove"
        defer { busy = nil }
        switch await model.sharing(.removeProjectPlan(person: person, name: project, deleteFolder: deleteFolder)) {
        case .done(let value):
            if let plan = RemovalPlan(value) { self.plan = plan } else {
                model.toast = .init(text: "Vendetta sent a plan this app cannot read", isError: true)
            }
        case .refused(let message, _), .uncertain(let message):
            model.toast = .init(text: message, isError: true)
        }
    }

    private func remove(_ plan: RemovalPlan) {
        removeRefused = nil
        Task {
            switch await model.startJob(.removeProject(person: person, plan: plan.plan), inline: true) {
            case .done(let value): removeJob = startedJob(value)
            case .refused(let message, _): removeRefused = message
            case .uncertain(let message): removeRefused = "\(message) It may have started; look before trying again."
            }
        }
    }

    private func finish() {
        Task {
            if case .done(let value) = await model.startJob(.finish(person: person, name: project)) {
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
    @State private var person = ""
    /// The box it runs on, one of the listed boxes; "" for this computer.
    @State private var box = ""
    @State private var job: String?
    @State private var sent: ProjectSource?
    @State private var askGit = false
    @State private var starting = false
    /// Why the worker refused the last Create, shown under the fields until something changes.
    @State private var refused: String?
    /// A `new_project` source whose projects are being picked from.
    @State private var picking: UiContribution?

    var body: some View {
        NavigationStack {
            Form {
                if let id = job, let job = model.jobs[id] {
                    Section {
                        JobProgressView(job: job) { if let sent { create(sent, makeGit: false) } }
                    } header: {
                        Text(model.jobs.title(job))
                    } footer: {
                        if job.state == .done { Text("\(job.target) is ready. New agents in it start in its container.") }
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
            .onChange(of: [name, url, path, person, box, source.rawValue]) { refused = nil }
            .task {
                if model.containerBoxes[""] == nil { await model.refreshContainerProjects() }
                if model.state.admin { await model.refreshPeople() }
            }
            .sheet(item: $picking) { offer in
                SourceItemsPicker(source: offer) { item in
                    // As the URL path does: a clone named after its URL.
                    source = .clone
                    url = item.cloneURL
                    name = ""
                    create(item.source, makeGit: false)
                }
                .environment(model)
            }
            .alert("Make it a git repository?", isPresented: $askGit) {
                Button("Make it a git repository") { if let sent { create(sent, makeGit: true) } }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("\(path) is not a git repository. Vendetta runs git init and commits what is there, once, so the container can clone it.")
            }
        }
    }

    @ViewBuilder private var form: some View {
        // Simple mode makes this person's own, empty or copied from a URL.
        if !model.simple, model.state.admin, let people = model.people, !people.others.isEmpty {
            Section {
                Picker("For", selection: $person) {
                    Text(people.me?.display_name ?? "Me").tag("")
                    ForEach(people.others, id: \.name) { Text($0.display_name).tag($0.name) }
                }
                .accessibilityIdentifier("container-person")
            } footer: {
                Text("As the admin, you can make one in anyone's Vendetta.")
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
                    Text("The container\(machine.map { ", \($0)," } ?? "") clones this repository; its own agents keep running here, and new ones start in the container.")
                case .new:
                    Text(folded.map { "Makes ~/projects/\($0), an empty repository with one empty commit." } ?? "An empty repository in ~/projects, under the name you type, with one empty commit.")
                        .accessibilityIdentifier("container-name-preview")
                case .clone:
                    Text("\(folded.map { "Makes ~/projects/\($0)" } ?? "Cloned into ~/projects"), with \(person.isEmpty ? "your" : "their") git credentials.")
                        .accessibilityIdentifier("container-name-preview")
                }
            }
        }
        // Where it runs, once boxes are set up: here unless a box is picked. One's own only.
        if person.isEmpty, let boxes = model.containerBoxes[""], !boxes.isEmpty {
            Section {
                Picker("Runs on", selection: $box) {
                    Text("This computer").tag("")
                    ForEach(boxes, id: \.name) { Text($0.name).tag($0.name) }
                }
                .accessibilityIdentifier("container-box")
            } footer: {
                Text(box.isEmpty ? "Its container runs on this computer." : "Its container runs on \(box), over SSH.")
            }
        }
        // Each `new_project` source, beside the URL: this person's own projects only.
        let sources = model.uiSlot("new_project").filter { if case .action = $0.on { true } else { false } }
        if folder == nil, person.isEmpty, source != .existing, !sources.isEmpty {
            Section {
                ForEach(sources) { contribution in
                    ProjectSourceButton(source: contribution) {
                        Haptics.select()
                        picking = contribution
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
            Text("The first container builds its image, which takes a few minutes. You can close this; the progress stays here.")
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
                .createProject(
                    person: person.isEmpty ? nil : person, from: from, makeGit: makeGit,
                    box: person.isEmpty && !box.isEmpty ? box : nil), inline: true)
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
