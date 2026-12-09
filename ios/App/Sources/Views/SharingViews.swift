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

// MARK: Sandbox panel

/// A project's sandbox: its state, where it came from, and Start,
/// Stop, Fetch, Recreate, Update, and Remove. For another person's, the admin's.
struct SandboxPanel: View {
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
    @State private var change: SandboxChange?
    /// What the worker said a fetch did, shown under the actions.
    @State private var said: String?
    /// Why the worker refused the removal, shown where it was asked.
    @State private var removeRefused: String?
    @State private var finishJob: String?

    var body: some View {
        let list = model.sandboxProjects[person ?? ""]
        let sandbox = list?.first { $0.name == project }
        let error = model.sandboxProjectsError[person ?? ""]
        // Simple mode's words for updating its sandbox.
        let update = SandboxUpdateConfirm(project: project, running: sandbox?.state == .running)
        // Made again on a new image: nothing to do with it until it runs, whatever the list read meanwhile.
        let updating = sandbox?.updating(jobs: model.jobs, person: person) == true
        let hosts = model.sandboxHosts[person ?? ""] ?? []
        NavigationStack {
            Form {
                if let sandbox {
                    Section {
                        LabeledContent {
                            HStack(spacing: 6) {
                                if updating || change.map({ !$0.settled(sandbox.state) }) == true {
                                    ProgressView().controlSize(.mini)
                                } else {
                                    Circle().fill(color(sandbox.state)).frame(width: 8, height: 8)
                                }
                                Text(updating ? WireSandboxProjectState.updating.label : sandbox.shownState(change))
                            }
                        } label: {
                            Text("State")
                        }
                        .accessibilityIdentifier("sandbox-state")
                        // Where it runs: an SSH host by name; this host said only where hosts are set up.
                        if let place = sandbox.hostLabel ?? (hosts.isEmpty ? nil : "This host") {
                            LabeledContent("Runs on", value: place)
                                .accessibilityIdentifier("sandbox-host")
                        }
                        // Simple mode shows how it runs, not what it is made of.
                        if !model.simple {
                            LabeledContent("Repository", value: sandbox.repo)
                            LabeledContent("Began", value: sandbox.originLabel)
                            if let memory = sandbox.memory {
                                LabeledContent("Memory", value: memory)
                            }
                        }
                        LabeledContent("Agents", value: "\(sandbox.agents)")
                        // While its image is replaced: no warning, and no error from the moment it was gone.
                        if updating {
                            EmptyView()
                        } else if !sandbox.image_current && sandbox.state != .absent && model.simple {
                            Label("A newer sandbox is ready. Update it when it suits you.", systemImage: "arrow.triangle.2.circlepath")
                                .font(.footnote).foregroundStyle(.orange)
                                .accessibilityIdentifier("sandbox-image-stale")
                        } else if !sandbox.image_current && sandbox.state != .absent {
                            Label("Its image is older than this Vendetta's. Recreate it to rebuild after the update.", systemImage: "arrow.triangle.2.circlepath")
                                .font(.footnote).foregroundStyle(.orange)
                                .accessibilityIdentifier("sandbox-image-stale")
                        }
                        if !updating, let error = sandbox.shownError(change) {
                            Text(error).font(.footnote).foregroundStyle(.red)
                        }
                    } header: {
                        Text(person.map { "\(model.people?.displayName($0) ?? $0)'s \(project)" } ?? project)
                    }
                    if !model.simple, let unfetched = sandbox.unfetched, !unfetched.isEmpty {
                        Section {
                            ForEach(unfetched, id: \.self) { Text($0).font(.body.monospaced()) }
                        } header: {
                            Text("Not Fetched")
                        } footer: {
                            Text("Branches in the sandbox not yet fetched into \(sandbox.repo). Fetch brings them over.")
                        }
                    }
                    if updating {
                        // Its progress in place of the actions: the recreate's, else the update of every sandbox.
                        let job = recreateJob.flatMap { model.jobs[$0] }.flatMap { $0.running ? $0 : nil }
                            ?? model.jobs.all.first {
                                $0.kind == .sandboxRecreate && $0.running && $0.target == project && $0.person == person
                            }
                            ?? model.jobs.all.first { $0.kind == .sandboxesUpdate && $0.running }
                        Section {
                            if let job {
                                JobProgressView(job: job)
                            } else {
                                HStack { ProgressView(); Text("Its sandbox is being made again.").foregroundStyle(.secondary) }
                            }
                        } header: {
                            Text("Updating")
                        } footer: {
                            Text("It moves to the new image; its volumes and clone stay. Its conversations resume once it runs.")
                                .accessibilityIdentifier("sandbox-updating")
                        }
                    } else if sandbox.state == .absent {
                        // Recorded with no sandbox: being made while its create runs, else never finished.
                        let creating = model.jobs.all.contains {
                            $0.kind == .projectCreate && $0.running && $0.target == project && $0.person == person
                        }
                        Section {
                            if let id = finishJob, let job = model.jobs[id] {
                                JobProgressView(job: job) { finish() }
                            } else if creating {
                                HStack { ProgressView(); Text("Its sandbox is being made.").foregroundStyle(.secondary) }
                            } else {
                                Text("Its sandbox was never finished. Finish creating it, or remove it.")
                                    .foregroundStyle(.red)
                                Button { finish() } label: { Label("Finish Creating", systemImage: "play.fill") }
                                    .disabled(busy != nil)
                                    .accessibilityIdentifier("sandbox-finish")
                            }
                        }
                    } else {
                    Section {
                        // While a start or stop settles, neither is offered again.
                        if sandbox.canStart && change.map({ $0.settled(sandbox.state) }) ?? true {
                            action("Start", "play.fill", "start")
                        }
                        if sandbox.canStop && change.map({ $0.settled(sandbox.state) }) ?? true {
                            action("Stop", "stop.fill", "stop")
                        }
                        if model.simple {
                            // Recreating, offered only when there is something newer to run.
                            if !sandbox.image_current {
                                Button { confirmRecreate = true } label: {
                                    Label("Update the Sandbox…", systemImage: "arrow.triangle.2.circlepath")
                                }
                                .disabled(busy != nil)
                                .accessibilityIdentifier("sandbox-update-simple")
                            }
                        } else {
                            if sandbox.canFetch { action("Fetch Branches", "arrow.down.circle", "fetch") }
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
                                    .accessibilityIdentifier("sandbox-said")
                            }
                            if !model.simple {
                                Text("Recreating makes a new sandbox from the current image; the volumes and clone stay.")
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
                            if sandbox.origin == .existing {
                                Toggle("Also delete \(ProjectSession(name: project, cwd: sandbox.repo).shortPath)", isOn: $deleteFolder)
                                    .accessibilityIdentifier("sandbox-delete-folder")
                            }
                            Button(role: .destructive) { Task { await planRemoval() } } label: {
                                Label(model.simple ? "Remove Project…" : "Remove Sandbox Project…", systemImage: "trash")
                            }
                            .disabled(busy != nil)
                            .accessibilityIdentifier("sandbox-remove")
                        } footer: {
                            VStack(alignment: .leading, spacing: 6) {
                                if let removeRefused {
                                    Text(removeRefused).foregroundStyle(.red).accessibilityIdentifier("sandbox-remove-refused")
                                }
                                Text(
                                    sandbox.origin == .existing
                                        ? "Its sandbox, volumes, and clone go; your folder stays unless you say so. Anyone it is shared with loses it first."
                                        : "Its sandbox, volumes, clone, and folder go. Anyone it is shared with loses it first.")
                            }
                        }
                    }
                } else if let error {
                    Section { Text(error).foregroundStyle(.red) }
                } else if list != nil {
                    Section { Text("\(project) is not a sandbox project.").foregroundStyle(.secondary) }
                } else {
                    Section { HStack { ProgressView(); Text("Loading…").foregroundStyle(.secondary) } }
                }
            }
            .navigationTitle("\(project) sandbox")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .refreshable { await model.refreshSandboxProjects(person: person) }
            .task { await model.refreshSandboxProjects(person: person) }
            .onChange(of: model.jobs.all.filter { !$0.running }.count) {
                // A finished job changed the sandbox: read it again until it shows.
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
                    model.simple ? update.button : (sandbox?.state == .running ? "Stop and Recreate" : "Recreate"),
                    role: .destructive
                ) { recreate() }
            } message: {
                if model.simple {
                    Text(update.message)
                } else {
                    Text(
                        sandbox?.state == .running
                            ? "It stops first, so its agents end; their conversations stay and resume in the new sandbox."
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

    private func color(_ state: WireSandboxProjectState) -> Color {
        switch state {
        case .running: .green
        case .stopped: .gray
        case .absent, .updating, .starting: .secondary
        case .unreachable, .unavailable: .orange
        }
    }

    private func action(_ title: String, _ symbol: String, _ name: String) -> some View {
        Button {
            Task {
                busy = name
                let asked: SandboxChange? = name == "start" ? .starting : name == "stop" ? .stopping : nil
                if asked != nil { change = asked }
                let outcome = await model.change(.sandbox(name, person: person, name: project), success: success(name, title))
                busy = nil
                // Fetch says what it brought over, in the worker's words.
                if name == "fetch", case .done(let value) = outcome {
                    said = value["said"].string ?? "Fetched"
                }
                if case .done = outcome {
                    await settle()
                } else {
                    change = nil
                    await model.refreshSandboxProjects(person: person)
                }
            }
        } label: {
            HStack {
                Label(title, systemImage: symbol)
                if busy == name { Spacer(); ProgressView() }
            }
        }
        .disabled(busy != nil)
        .accessibilityIdentifier("sandbox-\(name)")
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

    /// Reads the sandbox again until a start or stop asked for shows, the
    /// worker relinking it within seconds; at most about 30 seconds.
    private func settle() async {
        for _ in 0..<20 {
            await model.refreshSandboxProjects(person: person)
            let state = model.sandboxProjects[person ?? ""]?.first { $0.name == project }?.state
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

// MARK: New sandbox project

/// Makes a sandbox project: an existing folder ("Run in a sandbox"), an
/// empty repository, or a clone; the admin picks whose. Then each step's
/// progress, and Retry if one fails. A folder that is not a git repository is
/// made one only when the person says so.
struct NewSandboxProjectSheet: View {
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
    /// The folder of the project to run in a sandbox; nil for a new one.
    var folder: String?
    @State private var source = Source.new
    @State private var name = ""
    @State private var url = ""
    @State private var path = ""
    /// The person whose project it is; "" for this person's own.
    @State private var person = ""
    /// The SSH host it runs on, one of the listed hosts; "" for this host.
    @State private var host = ""
    @State private var job: String?
    @State private var sent: ProjectSource?
    @State private var askGit = false
    @State private var starting = false
    /// Why the worker refused the last Create, shown under the fields until something changes.
    @State private var refused: String?
    /// A `new_project` source whose projects are being picked from.
    @State private var picking: UiContribution?
    /// The runtime it runs on, one `runtimes` lists; "" until they are read.
    @State private var runtime = ""
    @State private var cpus = 2
    @State private var memoryGB = 2
    @State private var diskGB = 20

    var body: some View {
        NavigationStack {
            Form {
                if let id = job, let job = model.jobs[id] {
                    Section {
                        JobProgressView(job: job) { if let sent { create(sent, makeGit: false) } }
                    } header: {
                        Text(model.jobs.title(job))
                    } footer: {
                        if job.state == .done { Text("\(job.target) is ready. New agents in it start in its sandbox.") }
                    }
                } else if job != nil {
                    Section { HStack { ProgressView(); Text("Starting…").foregroundStyle(.secondary) } }
                } else {
                    form
                }
            }
            .navigationTitle(folder != nil ? "Run in a Sandbox" : "New Project")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(job == nil ? "Cancel" : "Done") { dismiss() } }
                if job == nil {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Create") { if let chosen { create(chosen, makeGit: false) } }
                            .disabled(chosen == nil || chosen?.name == nil || starting)
                            .accessibilityIdentifier("sandbox-create")
                    }
                }
            }
            .onAppear {
                if let folder {
                    source = .existing
                    path = folder
                }
            }
            .onChange(of: [name, url, path, person, host, source.rawValue]) { refused = nil }
            .task {
                if model.sandboxHosts[""] == nil { await model.refreshSandboxProjects() }
                if model.listing.admin { await model.refreshPeople() }
                await model.refreshSandboxRuntimes()
                if runtime.isEmpty { runtime = model.sandboxRuntimes?.initial?.runtime ?? "" }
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
                Text("\(path) is not a git repository. Vendetta runs git init and commits what is there, once, so the sandbox can clone it.")
            }
        }
    }

    @ViewBuilder private var form: some View {
        // Simple mode makes this person's own, empty or copied from a URL.
        if !model.simple, model.listing.admin, let people = model.people, !people.others.isEmpty {
            Section {
                Picker("For", selection: $person) {
                    Text(people.me?.display_name ?? "Me").tag("")
                    ForEach(people.others, id: \.name) { Text($0.display_name).tag($0.name) }
                }
                .accessibilityIdentifier("sandbox-person")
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
                .accessibilityIdentifier("sandbox-source")
            }
        }
        Section {
            switch source {
            case .existing:
                TextField("~/projects/name", text: $path)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                    .font(.body.monospaced())
                    .accessibilityIdentifier("sandbox-folder")
            case .new:
                TextField("Name", text: $name)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                    .accessibilityIdentifier("sandbox-name")
            case .clone:
                TextField("https://… or git@…", text: $url)
                    .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                    .accessibilityIdentifier("sandbox-url")
                TextField(url.isEmpty ? "Name" : ProjectSource.cloneName(url), text: $name)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                    .accessibilityIdentifier("sandbox-clone-name")
            }
            if folder == nil && model.simple {
                Button(source == .clone ? "Start empty instead" : "Copy from a Git URL instead") {
                    Haptics.select()
                    source = source == .clone ? .new : .clone
                }
                .accessibilityIdentifier("sandbox-simple-source")
            }
        } footer: {
            // What the worker will make of it: it folds the name the same way and is the one rule.
            let folded = chosen?.name
            if chosen != nil, folded == nil {
                Text(source == .existing ? "Its folder name has no letters or digits a project name can use." : "Use some letters or digits.")
                    .foregroundStyle(.red)
                    .accessibilityIdentifier("sandbox-name-preview")
            } else {
                switch source {
                case .existing:
                    let sandbox = folded.flatMap { $0 == chosen?.typed ? nil : $0 }
                    Text("The sandbox\(sandbox.map { ", \($0)," } ?? "") clones this repository; its own agents keep running here, and new ones start in the sandbox.")
                case .new:
                    Text(folded.map { "Makes ~/projects/\($0), an empty repository with one empty commit." } ?? "An empty repository in ~/projects, under the name you type, with one empty commit.")
                        .accessibilityIdentifier("sandbox-name-preview")
                case .clone:
                    Text("\(folded.map { "Makes ~/projects/\($0)" } ?? "Cloned into ~/projects"), with \(person.isEmpty ? "your" : "their") git credentials.")
                        .accessibilityIdentifier("sandbox-name-preview")
                }
            }
        }
        // Where it runs, once SSH hosts are set up: here unless one is picked. One's own only.
        if person.isEmpty, let hosts = model.sandboxHosts[""], !hosts.isEmpty {
            Section {
                Picker("Runs on", selection: $host) {
                    Text("This host").tag("")
                    ForEach(hosts, id: \.name) { Text($0.name).tag($0.name) }
                }
                .accessibilityIdentifier("sandbox-host-picker")
            } footer: {
                Text(host.isEmpty ? "Its sandbox runs on this host." : "Its sandbox runs on the host \(host), over SSH.")
            }
        }
        // Container, VM, or Micro VM, on this host and for one's own only.
        if let runtimes = offeredRuntimes {
            SandboxRuntimeSection(runtimes: runtimes, runtime: $runtime, cpus: $cpus, memoryGB: $memoryGB, diskGB: $diskGB)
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
                    .accessibilityIdentifier("sandbox-refused")
            }
        }
        Section {
            EmptyView()
        } footer: {
            Text("The first sandbox builds its image, which takes a few minutes. You can close this; the progress stays here.")
        }
    }

    /// The runtimes to choose from: one's own project on this host, outside Simple mode, where a VM runtime is listed.
    private var offeredRuntimes: SandboxRuntimes? {
        guard !model.simple, person.isEmpty, host.isEmpty, let runtimes = model.sandboxRuntimes, runtimes.offersVMs else { return nil }
        return runtimes
    }

    /// The runtime and VM size Create sends: none unless the choice shows.
    private var chosenRuntime: (runtime: String?, size: VmSize?) {
        guard let runtimes = offeredRuntimes, let picked = runtimes.available.first(where: { $0.runtime == runtime }) else { return (nil, nil) }
        guard picked.isVM, let defaults = picked.defaults else { return (picked.runtime, nil) }
        return (picked.runtime, VmSize.chosen(cpus: cpus, memoryGB: memoryGB, diskGB: diskGB, defaults: defaults))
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
        let (runtime, size) = chosenRuntime
        Task {
            defer { starting = false }
            switch await model.startJob(
                .createProject(
                    person: person.isEmpty ? nil : person, from: from, makeGit: makeGit,
                    host: person.isEmpty && !host.isEmpty ? host : nil, runtime: runtime, size: size), inline: true)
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

/// A project's group: its sandbox, the person who shares it, and how many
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
                } else if group.sandbox != nil {
                    let shares = model.shares?.given(project: project) ?? []
                    SharesMark(shares: shares.map { WireShareTo(id: $0.id, name: $0.name) })
                }
            }
        }
    }
}
