import MuxscopeKit
import SwiftUI

// MARK: Marks

/// Another person shares this chat or project: two people and their name,
/// with the role when `role`; dimmed while their Muxscope is not reachable.
struct SharedMark: View {
    var shared: WireSharedFrom?
    var role = false
    /// Without the name, where a row's project header already says it.
    var name = true

    var body: some View {
        if let shared {
            HStack(spacing: 3) {
                Image(systemName: "person.2.fill").imageScale(.small)
                if name { Text(shared.by).lineLimit(1) }
                if role { Text("· \(shared.role.label)").lineLimit(1).fixedSize() }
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

/// What is being shared: a container project, or one of its chats.
enum ShareTarget: Identifiable, Hashable {
    case project(String)
    case chat(topic: String, project: String?)

    var id: String {
        switch self {
        case .project(let name): "project:\(name)"
        case .chat(let topic, _): "topic:\(topic)"
        }
    }
}

/// Shares a container project or chat with a person in a role, and lists the
/// shares it has, each with its role to change and Remove. Host projects and
/// chats say only container projects can be shared.
struct ShareSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var target: ShareTarget
    @State private var person = ""
    @State private var role = WireShareRole.viewer
    @State private var removing: WireShare?

    var body: some View {
        let people = model.state.people?.others ?? []
        let shareable = shareable
        let shares = current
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
                        if people.isEmpty {
                            Text(model.state.people == nil ? "Loading people…" : "Nobody else uses Muxscope on this computer.")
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
                            Picker("Role", selection: $role) {
                                Text(WireShareRole.viewer.label).tag(WireShareRole.viewer)
                                Text(WireShareRole.collaborator.label).tag(WireShareRole.collaborator)
                            }
                            .pickerStyle(.segmented)
                            .accessibilityIdentifier("share-role")
                            Button {
                                guard let chosen = people.first(where: { $0.name == person }) else { return }
                                Task {
                                    if await share(chosen) { person = "" }
                                }
                            } label: {
                                HStack {
                                    Text("Share")
                                    if model.sharingBusy.contains(target.id) { Spacer(); ProgressView() }
                                }
                            }
                            .disabled(person.isEmpty || model.sharingBusy.contains(target.id))
                            .accessibilityIdentifier("share-button")
                        }
                    } header: {
                        Text(title)
                    } footer: {
                        Text(role.summary + footer)
                    }
                    if !shares.isEmpty {
                        Section("Shared With") {
                            ForEach(shares, id: \.id) { share in
                                ShareRow(share: share, covers: covers(share)) { removing = share }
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
            .confirmationDialog(
                "Stop sharing with \(removing?.name ?? "")?", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
                titleVisibility: .visible
            ) {
                if let share = removing {
                    Button("Remove", role: .destructive) { Task { await model.unshare(share) } }
                }
            } message: {
                Text("Its chats go from their devices at once. A turn they started runs on.")
            }
        }
    }

    private var title: String {
        switch target {
        case .project(let name): "Share \(name)"
        case .chat(let topic, _): "Share “\(model.state.displayName(topic))”"
        }
    }

    private var footer: String {
        switch target {
        case .project: " They see every chat of this project, now and later."
        case .chat: " They see this chat only."
        }
    }

    private var shareable: Bool {
        switch target {
        case .project(let name): model.listing.groups.values.contains { $0.name == name && $0.machine != nil && $0.sharedBy == nil }
        case .chat(let topic, _): model.state.topics[topic]?.shareable ?? false
        }
    }

    private var current: [WireShare] {
        guard let shares = model.state.shares else { return [] }
        switch target {
        case .project(let name): return shares.given(project: name).sorted { ($0.kind == .project ? 0 : 1, $0.name) < ($1.kind == .project ? 0 : 1, $1.name) }
        case .chat(let topic, let project): return shares.given(topic: topic, project: project)
        }
    }

    /// A chat's sheet lists its project's shares too, which this chat cannot change alone.
    private func covers(_ share: WireShare) -> String? {
        switch target {
        case .project: share.kind == .chat ? "Chat: \(share.topic.map { model.state.displayName($0) } ?? share.conversation_key ?? "")" : nil
        case .chat: share.kind == .project ? "Shares all of \(share.project)" : nil
        }
    }

    private func share(_ person: WirePerson) async -> Bool {
        switch target {
        case .project(let name): await model.share(project: name, with: person, role: role)
        case .chat(let topic, _): await model.share(topic: topic, with: person, role: role)
        }
    }
}

/// One share: who, what it covers, its role to change, and Remove.
struct ShareRow: View {
    @Environment(AppModel.self) private var model
    var share: WireShare
    var covers: String?
    var remove: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            AgentAvatar(name: share.name, state: nil, size: 34)
            VStack(alignment: .leading, spacing: 2) {
                Text(share.name).font(.body.weight(.medium))
                if let covers { Text(covers).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
            }
            Spacer(minLength: 4)
            if model.sharingBusy.contains(share.id) { ProgressView() }
            Menu {
                Picker("Role", selection: Binding(get: { share.role }, set: { role in Task { await model.setRole(share, role) } })) {
                    Text(WireShareRole.viewer.label).tag(WireShareRole.viewer)
                    Text(WireShareRole.collaborator.label).tag(WireShareRole.collaborator)
                }
                Button("Remove", systemImage: "person.badge.minus", role: .destructive, action: remove)
            } label: {
                HStack(spacing: 3) {
                    Text(share.role.label)
                    Image(systemName: "chevron.up.chevron.down").imageScale(.small)
                }
                .font(.subheadline)
            }
            .disabled(model.sharingBusy.contains(share.id))
            .accessibilityIdentifier("share-role-\(share.person)")
        }
        .swipeActions { Button("Remove", role: .destructive, action: remove) }
        .accessibilityIdentifier("share-\(share.id)")
    }
}

// MARK: Shares in Settings

/// Every share: what this person shares and with whom, and what others share
/// with them, with Leave.
struct SharesView: View {
    @Environment(AppModel.self) private var model
    @State private var leaving: WireReceivedShare?
    @State private var removing: WireShare?

    var body: some View {
        let shares = model.state.shares ?? .none
        List {
            Section {
                if shares.received.isEmpty {
                    Text("Nobody shares anything with you yet.").foregroundStyle(.secondary)
                }
                ForEach(shares.received, id: \.id) { share in
                    Button {
                        if let topic = share.topic, model.state.topics[topic] != nil {
                            model.push(.topic(topic))
                        } else if let group = share.group, let name = model.listing.groups[group]?.name {
                            model.push(.project(name))
                        }
                    } label: {
                        HStack(spacing: 12) {
                            AgentAvatar(name: share.by, state: nil, size: 34)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(receivedTitle(share)).font(.body.weight(.medium)).foregroundStyle(.primary)
                                Text(
                                    "Shared by \(share.by) · \(share.role.label)"
                                        + (share.state == .linked ? "" : " · not reachable")
                                )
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
                    Text("Share a container project or one of its chats from its menu.").foregroundStyle(.secondary)
                }
                ForEach(shares.given, id: \.id) { share in
                    ShareRow(share: share, covers: givenTitle(share)) { removing = share }
                }
            } header: {
                Text("Shared by Me")
            }
        }
        .navigationTitle("Sharing")
        .refreshable { await model.refreshShares() }
        .task { await model.refreshSharing() }
        .confirmationDialog(
            "Leave \(leaving.map(receivedTitle) ?? "")?", isPresented: Binding(get: { leaving != nil }, set: { if !$0 { leaving = nil } }),
            titleVisibility: .visible
        ) {
            if let share = leaving { Button("Leave", role: .destructive) { Task { await model.leave(share) } } }
        } message: {
            Text("Its chats go from your devices. \(leaving?.by ?? "They") can share it again.")
        }
        .confirmationDialog(
            "Stop sharing with \(removing?.name ?? "")?", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
            titleVisibility: .visible
        ) {
            if let share = removing { Button("Remove", role: .destructive) { Task { await model.unshare(share) } } }
        }
        .accessibilityIdentifier("shares-view")
    }

    private func receivedTitle(_ share: WireReceivedShare) -> String {
        if share.kind == .chat, let topic = share.topic { return model.state.displayName(topic) }
        return share.project
    }

    private func givenTitle(_ share: WireShare) -> String {
        if share.kind == .chat { return "Chat: \(share.topic.map { model.state.displayName($0) } ?? share.project)" }
        return "Project: \(share.project)"
    }
}

/// Leaves a chat or project another person shares, after asking.
struct LeaveShareDialog: ViewModifier {
    @Environment(AppModel.self) private var model
    var share: WireReceivedShare?
    var name: String
    @Binding var isPresented: Bool

    func body(content: Content) -> some View {
        content.confirmationDialog("Leave \(name)?", isPresented: $isPresented, titleVisibility: .visible) {
            if let share { Button("Leave", role: .destructive) { Task { await model.leave(share) } } }
        } message: {
            Text("It goes from your devices. \(share?.by ?? "They") can share it again.")
        }
    }
}

// MARK: Jobs

/// A job's steps: done, the one it is on with a spinner, the failed one with
/// its error, and those to come; Retry reruns it, every step checking first.
struct JobProgressView: View {
    var job: WireJob
    var retry: (() -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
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
                if let error = job.error {
                    Text(error)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("job-error")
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
    @State private var purge = false
    @State private var plan: RemovalPlan?
    @State private var removeJob: String?
    @State private var recreateJob: String?
    @State private var confirmRecreate = false

    var body: some View {
        let list = model.containerProjects[instance ?? ""]
        let machine = list?.first { $0.name == project }
        let error = model.containerProjectsError[instance ?? ""]
        NavigationStack {
            Form {
                if let machine {
                    Section {
                        LabeledContent {
                            HStack(spacing: 6) {
                                Circle().fill(color(machine.state)).frame(width: 8, height: 8)
                                Text(machine.state.label)
                            }
                        } label: {
                            Text("State")
                        }
                        .accessibilityIdentifier("machine-state")
                        LabeledContent("Repository", value: machine.repo)
                        LabeledContent("Began", value: machine.originLabel)
                        LabeledContent("Memory", value: machine.memory)
                        LabeledContent("Agents", value: "\(machine.agents)")
                        if !machine.image_current {
                            Label("Its image is older than this Muxscope's. Recreate it to rebuild after the update.", systemImage: "arrow.triangle.2.circlepath")
                                .font(.footnote).foregroundStyle(.orange)
                                .accessibilityIdentifier("machine-image-stale")
                        }
                        if let error = machine.error {
                            Text(error).font(.footnote).foregroundStyle(.red)
                        }
                    } header: {
                        Text(instance.map { "\(model.state.people?.displayName($0) ?? $0)'s \(project)" } ?? project)
                    }
                    if let unfetched = machine.unfetched, !unfetched.isEmpty {
                        Section {
                            ForEach(unfetched, id: \.self) { Text($0).font(.body.monospaced()) }
                        } header: {
                            Text("Not Fetched")
                        } footer: {
                            Text("Branches in the machine not yet fetched into \(machine.repo). Fetch brings them over.")
                        }
                    }
                    Section {
                        if machine.canStart { action("Start", "play.fill", "start") }
                        if machine.canStop { action("Stop", "stop.fill", "stop") }
                        if machine.canFetch { action("Fetch Branches", "arrow.down.circle", "fetch") }
                        action("Update Muxscope Inside", "arrow.up.circle", "update")
                        Button { confirmRecreate = true } label: { Label("Recreate…", systemImage: "arrow.triangle.2.circlepath") }
                            .disabled(busy != nil)
                    } footer: {
                        Text("Recreating makes a new container from the current image; the volumes and clone stay.")
                    }
                    if let id = recreateJob, let job = model.state.jobs[id] {
                        Section("Recreating") { JobProgressView(job: job) { recreate() } }
                    }
                    if let id = removeJob, let job = model.state.jobs[id] {
                        Section("Removing") { JobProgressView(job: job) { if let plan { remove(plan) } } }
                    } else {
                        Section {
                            Toggle("Also delete volumes and clone", isOn: $purge)
                            Button(role: .destructive) { Task { await planRemoval() } } label: {
                                Label("Remove Container Project…", systemImage: "trash")
                            }
                            .disabled(busy != nil)
                            .accessibilityIdentifier("machine-remove")
                        } footer: {
                            Text("Its shares end first. \(machine.repo) itself is never touched.")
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
            .onChange(of: model.state.jobs) {
                // A finished job changed the machine: read it again.
                Task { await model.refreshContainerProjects(instance: instance) }
            }
            .confirmationDialog("Recreate \(project)?", isPresented: $confirmRecreate, titleVisibility: .visible) {
                Button("Recreate", role: .destructive) { recreate() }
            } message: {
                Text("Its running agents stop; their conversations stay and resume in the new container.")
            }
            .sheet(item: $plan) { plan in
                RemovalSheet(
                    title: "Remove \(project)?", warning: nil, lines: plan.lines, confirmName: nil,
                    force: !(machine?.unfetched ?? []).isEmpty, action: "Remove"
                ) { force in
                    self.plan = plan
                    remove(plan, force: force)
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
                await model.change(.machine(name, instance: instance, name: project), success: "\(project): \(title.lowercased()) done")
                busy = nil
                await model.refreshContainerProjects(instance: instance)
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

    private func recreate() {
        Task {
            if case .done(let value) = await model.startJob(.machine("recreate", instance: instance, name: project)) {
                recreateJob = startedJob(value)
            }
        }
    }

    private func planRemoval() async {
        busy = "remove"
        defer { busy = nil }
        switch await model.sharing(.removeProjectPlan(instance: instance, name: project, purge: purge)) {
        case .done(let value):
            if let plan = RemovalPlan(value) { self.plan = plan } else {
                model.toast = .init(text: "Muxscope sent a plan this app cannot read", isError: true)
            }
        case .refused(let message, _), .uncertain(let message):
            model.toast = .init(text: message, isError: true)
        }
    }

    private func remove(_ plan: RemovalPlan, force: Bool = false) {
        Task {
            if case .done(let value) = await model.startJob(.removeProject(instance: instance, plan: plan.plan, force: force)) {
                removeJob = startedJob(value)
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
    var force = false
    var action: String
    var remove: (_ force: Bool) -> Void
    @State private var typed = ""
    @State private var dropBranches = false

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
                if force {
                    Section {
                        Toggle("Drop the unfetched branches", isOn: $dropBranches)
                            .accessibilityIdentifier("removal-force")
                    } footer: {
                        Text("Fetch them first to keep them.")
                    }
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
                        remove(dropBranches)
                        dismiss()
                    }
                    .disabled((confirmName != nil && typed != confirmName) || (force && !dropBranches))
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

    var body: some View {
        NavigationStack {
            Form {
                if let id = job, let job = model.state.jobs[id] {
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
            .navigationTitle(folder == nil ? "New Container Project" : "Run in a Container")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(job == nil ? "Cancel" : "Done") { dismiss() } }
                if job == nil {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Create") { if let chosen { create(chosen, makeGit: false) } }
                            .disabled(chosen == nil || starting)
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
            .task { if model.state.admin { await model.refreshPeople() } }
            .alert("Make it a git repository?", isPresented: $askGit) {
                Button("Make it a git repository") { if let sent { create(sent, makeGit: true) } }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("\(path) is not a git repository. Muxscope runs git init and commits what is there, once, so the machine can clone it.")
            }
        }
    }

    @ViewBuilder private var form: some View {
        if model.state.admin, let people = model.state.people, !people.others.isEmpty {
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
        if folder == nil {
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
        } footer: {
            switch source {
            case .existing: Text("The machine clones this repository; its own agents keep running here, and new ones start in the machine.")
            case .new: Text("An empty repository in ~/projects/\(name.isEmpty ? "name" : name), with one empty commit.")
            case .clone: Text("Cloned into ~/projects/\(chosen?.name ?? "name") with \(instance.isEmpty ? "your" : "their") git credentials.")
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
        // The keyboard goes, so the progress, or the git question, shows whole.
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        sent = from
        starting = true
        Task {
            defer { starting = false }
            switch await model.startJob(.createProject(instance: instance.isEmpty ? nil : instance, from: from, makeGit: makeGit)) {
            case .done(let value): job = startedJob(value) ?? ""
            case .refused(_, let refusal) where refusal == .notGit: askGit = true
            default: break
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
                    let received = model.state.shares?.received(topic: nil, group: group.id)
                    SharedMark(
                        shared: WireSharedFrom(
                            by: by, role: received?.role ?? .viewer, kind: .project, state: received?.state ?? .linked),
                        role: received != nil)
                } else if group.machine != nil {
                    let shares = model.state.shares?.given(project: project).filter { $0.kind == .project } ?? []
                    SharesMark(shares: shares.map { WireShareTo(id: $0.id, name: $0.name, role: $0.role, kind: $0.kind) })
                }
            }
        }
    }
}
