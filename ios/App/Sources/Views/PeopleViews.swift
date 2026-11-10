import CoreImage
import MuxscopeKit
import SwiftUI

/// The admin's people: one row per instance with its worker up or down, its
/// version, and its projects with their machines; Add, New Pairing Code,
/// Update, Rename, and Remove. A project opens its machine panel, never its chats.
struct PeopleView: View {
    @Environment(AppModel.self) private var model
    @State private var adding = false
    @State private var pairing: PairingFor?
    @State private var renaming: WireInstance?
    @State private var newName = ""
    @State private var removal: PersonRemoval?
    @State private var machine: MachineFor?
    @State private var updateJob: String?

    struct PairingFor: Identifiable {
        var name: String
        var displayName: String
        var id: String { name }
    }

    struct PersonRemoval: Identifiable {
        var person: WireInstance
        var plan: RemovalPlan
        var id: String { plan.plan }
    }

    struct MachineFor: Identifiable {
        var instance: String
        var project: String
        var id: String { instance + "/" + project }
    }

    var body: some View {
        let instances = model.instances
        let jobs = model.jobs.all.filter { [.instanceAdd, .instanceUpdate, .instanceRemove].contains($0.kind) }
        List {
            if !jobs.filter({ $0.running || $0.state == .failed }).isEmpty {
                Section("In Progress") {
                    ForEach(jobs.filter { $0.running || $0.state == .failed }, id: \.id) { job in
                        VStack(alignment: .leading, spacing: 6) {
                            Text(title(job)).font(.body.weight(.medium))
                            JobProgressView(job: job) { retry(job) }
                        }
                    }
                }
            }
            if let instances {
                if instances.isEmpty {
                    ContentUnavailableView {
                        Label("Nobody Yet", systemImage: "person.2")
                    } description: {
                        Text("Add a person to give them their own Muxscope on this computer, with their own agents and chats.")
                    } actions: {
                        Button("Add Person") { adding = true }.buttonStyle(.borderedProminent)
                    }
                    .listRowBackground(Color.clear)
                }
                ForEach(instances, id: \.name) { person in
                    Section {
                        PersonRow(person: person, simple: model.simple)
                        ForEach(person.capabilities, id: \.name) { capability in
                            CapabilityToggle(person: person, capability: capability, simple: model.simple)
                        }
                        if let refusal = model.capabilitySwitches.refusals[person.name] {
                            Text(refusal)
                                .font(.footnote)
                                .foregroundStyle(.red)
                                .fixedSize(horizontal: false, vertical: true)
                                .accessibilityIdentifier("person-capability-refusal-\(person.name)")
                        }
                        // Simple mode counts their projects instead of listing each machine.
                        ForEach(model.simple ? [] : person.projects, id: \.name) { project in
                            Button {
                                if project.machine != nil { machine = MachineFor(instance: person.name, project: project.name) }
                            } label: {
                                HStack {
                                    Image(systemName: project.machine == nil ? "folder" : "shippingbox")
                                        .foregroundStyle(.secondary).frame(width: 22)
                                    Text(project.name).foregroundStyle(.primary)
                                    Spacer()
                                    if let machine = project.machine {
                                        Text(machine.stateLabel ?? "running").font(.caption).foregroundStyle(.secondary)
                                        Image(systemName: "chevron.right").font(.caption).foregroundStyle(.tertiary)
                                    }
                                }
                            }
                            .disabled(project.machine == nil)
                            .accessibilityIdentifier("person-project-\(person.name)-\(project.name)")
                        }
                    } footer: {
                        if person.projects.isEmpty {
                            Text("No projects yet.")
                        } else if model.simple {
                            Text(person.projects.count == 1 ? "1 project" : "\(person.projects.count) projects")
                                .accessibilityIdentifier("person-projects-\(person.name)")
                        }
                    }
                    .contextMenu { menu(person) }
                }
            } else if let error = model.instancesError {
                Section { Text(error).foregroundStyle(.red) }
            } else {
                Section { HStack { ProgressView(); Text("Loading…").foregroundStyle(.secondary) } }
            }
            Section {
                EmptyView()
            } footer: {
                Text("A paired admin device can add and remove people, which runs sudo on this computer. Revoke a lost one at once with muxscope-messaging app revoke.")
            }
        }
        .navigationTitle("People")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu {
                    Button("Add Person…", systemImage: "person.badge.plus") { adding = true }
                    if !model.simple {
                        Button("Update Everyone", systemImage: "arrow.up.circle") { update(nil) }
                            .disabled(instances?.isEmpty ?? true)
                    }
                } label: {
                    Image(systemName: "plus")
                }
                .accessibilityIdentifier("people-add")
            }
        }
        .refreshable { await model.refreshInstances() }
        .task { await model.refreshInstances() }
        // A finished job changed someone: read them again.
        .onChange(of: model.jobs.all.filter { !$0.running }.count) { Task { await model.refreshInstances() } }
        .sheet(isPresented: $adding) { AddPersonSheet().environment(model) }
        .sheet(item: $pairing) { PairingSheet(name: $0.name, displayName: $0.displayName).environment(model) }
        .sheet(item: $machine) { MachinePanel(instance: $0.instance, project: $0.project).environment(model) }
        .sheet(item: $removal) { removal in
            RemovalSheet(
                title: "Remove \(removal.person.display_name)?", warning: nil,
                lines: removal.plan.lines, confirmName: removal.person.name, action: "Remove \(removal.person.display_name)"
            ) {
                Task { await model.startJob(.removePerson(plan: removal.plan.plan)) }
            }
        }
        .alert(
            "Rename \(renaming?.display_name ?? "")", isPresented: Binding(get: { renaming != nil }, set: { if !$0 { renaming = nil } })
        ) {
            TextField("Display name", text: $newName)
            Button("Rename") {
                guard let person = renaming else { return }
                let name = newName.trimmingCharacters(in: .whitespaces)
                if let problem = displayNameProblem(name) {
                    model.toast = .init(text: problem, isError: true)
                    return
                }
                Task {
                    await model.change(.rename(name: person.name, displayName: name), success: "\(person.display_name) is now \(name)")
                    await model.refreshInstances()
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Shown wherever they are named: share sheets, sender labels, and “shared by”.")
        }
        .accessibilityIdentifier("people-view")
    }

    @ViewBuilder
    private func menu(_ person: WireInstance) -> some View {
        Button("New Pairing Code", systemImage: "qrcode") {
            pairing = PairingFor(name: person.name, displayName: person.display_name)
        }
        if !model.simple {
            Button("Update", systemImage: "arrow.up.circle") { update(person.name) }
        }
        Button("Rename…", systemImage: "pencil") {
            newName = person.display_name
            renaming = person
        }
        Button("Remove…", systemImage: "person.badge.minus", role: .destructive) {
            Task {
                switch await model.sharing(.removePersonPlan(name: person.name)) {
                case .done(let value):
                    if let plan = RemovalPlan(value) { removal = PersonRemoval(person: person, plan: plan) }
                case .refused(let message, _), .uncertain(let message):
                    model.toast = .init(text: message, isError: true)
                }
            }
        }
    }

    private func update(_ name: String?) {
        Task { await model.startJob(.update(name: name)) }
    }

    /// A share job started here says what it switches; the worker calls it an update.
    private func title(_ job: WireJob) -> String {
        guard let share = model.capabilitySwitches.started[job.id] else { return job.title }
        return share.title(model.instances?.first { $0.name == share.instance }?.display_name ?? share.instance)
    }

    private func retry(_ job: WireJob) {
        Task {
            if let share = model.capabilitySwitches.started[job.id] { return await model.shareCapability(share) }
            switch job.kind {
            case .instanceAdd: await model.startJob(.addPerson(name: job.target, displayName: nil))
            case .instanceUpdate: await model.startJob(.update(name: job.target.isEmpty ? nil : job.target))
            default: break
            }
        }
    }
}

/// A person's row: their name, whether their worker is up and current, and
/// the actions as a menu.
struct PersonRow: View {
    var person: WireInstance
    /// Simple mode: their name and whether their Muxscope is up, without the Linux name or version.
    var simple = false

    var body: some View {
        HStack(spacing: 12) {
            AgentAvatar(name: person.display_name, state: nil, size: 44)
                .opacity(person.up ? 1 : 0.55)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(person.display_name).font(.body.weight(.semibold))
                    if !simple {
                        Text(person.name).font(.caption.monospaced()).foregroundStyle(.secondary)
                    }
                }
                HStack(spacing: 5) {
                    Circle().fill(person.up ? Color.green : Color.orange).frame(width: 7, height: 7)
                    if simple {
                        Text(person.up ? "Up" : "Not reachable").font(.caption).foregroundStyle(.secondary)
                    } else {
                        Text(person.status).font(.caption).foregroundStyle(person.current ? Color.secondary : Color.orange)
                    }
                }
                // Simple shows a person's address only while it needs the admin.
                if let address = person.address, !simple || address.waiting || address.state == "unavailable" {
                    Text(address.shown)
                        .font(.caption)
                        .foregroundStyle(address.waiting ? Color.orange : Color.secondary)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("person-address-\(person.name)")
                    if !simple, let policy = address.policy {
                        Text(policy)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                            .accessibilityLabel("Policy snippet for every name")
                    }
                }
            }
            Spacer()
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("person-\(person.name)")
    }
}

/// One of the admin's capabilities for a person: on, they take it from the
/// admin. Switching sends `share` and waits for its job; the switch shows the
/// registry again once the job ended.
struct CapabilityToggle: View {
    @Environment(AppModel.self) private var model
    var person: WireInstance
    var capability: WireInstanceCapability
    /// Simple: the label and its hint, without what it gives.
    var simple = false

    var body: some View {
        let shown = model.capabilitySwitches.shown(capability, instance: person.name, jobs: model.jobs)
        Toggle(isOn: Binding(get: { shown.on }, set: { on in
            let share = CapabilityShare(instance: person.name, capability: capability.name, on: on)
            Task { await model.shareCapability(share) }
        })) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(capability.name.label)
                    if shown.busy { ProgressView().controlSize(.mini) }
                }
                if !simple {
                    Text(capability.name.detail).font(.caption).foregroundStyle(.secondary)
                }
                if !shown.busy, let hint = capability.hint {
                    Text(hint).font(.caption).foregroundStyle(.secondary)
                }
            }
        }
        .disabled(shown.busy)
        .accessibilityIdentifier("person-capability-\(person.name)-\(capability.name.rawValue)")
    }
}

/// Adds a person: their Linux name and display name, then each step's
/// progress, then the pairing code to hand over.
struct AddPersonSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var displayName = ""
    @State private var job: String?
    @State private var starting = false

    var body: some View {
        let added = job.flatMap { model.jobs[$0] }
        NavigationStack {
            Form {
                if let added {
                    Section(added.title) {
                        JobProgressView(job: added) { start() }
                    }
                    if added.state == .done {
                        PairingSection(
                            name: name, displayName: shownName, given: added.pairing, waitForTap: added.pairing == nil)
                    }
                } else if job != nil {
                    Section { HStack { ProgressView(); Text("Starting…").foregroundStyle(.secondary) } }
                } else {
                    Section {
                        TextField("Display name", text: $displayName)
                            .accessibilityIdentifier("person-display-name")
                        TextField("Linux name", text: $name)
                            .textInputAutocapitalization(.never).autocorrectionDisabled()
                            .font(.body.monospaced())
                            .accessibilityIdentifier("person-name")
                    } footer: {
                        Text(problem ?? "They get their own Linux user with Muxscope, its web client, and pairing for their phone. Nothing of yours is theirs to see unless you share it.")
                            .foregroundStyle(problem == nil ? Color.secondary : Color.red)
                    }
                }
            }
            .navigationTitle("Add Person")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(job == nil ? "Cancel" : "Done") { dismiss() } }
                if job == nil {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Add") { start() }
                            .disabled(name.isEmpty || problem != nil || starting)
                            .accessibilityIdentifier("person-add")
                    }
                }
            }
            .task { if model.people == nil { await model.refreshPeople() } }
            .onChange(of: displayName) { old, new in
                // The Linux name follows the display name until it is typed.
                if name == Self.suggest(old) { name = Self.suggest(new) }
            }
        }
    }

    private var shownName: String {
        let trimmed = displayName.trimmingCharacters(in: .whitespaces)
        return trimmed.isEmpty ? name : trimmed
    }

    private var problem: String? {
        if !name.isEmpty, let problem = instanceNameProblem(name) { return problem }
        if !displayName.isEmpty, let problem = displayNameProblem(displayName) { return problem }
        // Refused as typed, before Add: someone has that name already.
        let people = model.people?.all ?? [], instances = model.instances ?? []
        if personNameTaken(name, people: people, instances: instances)
            || personNameTaken(displayName, people: people, instances: instances) {
            return personNameTakenProblem
        }
        return nil
    }

    static func suggest(_ display: String) -> String {
        let folded = display.folding(options: [.diacriticInsensitive, .caseInsensitive], locale: nil).lowercased()
        let kept = folded.unicodeScalars.filter { CharacterSet.lowercaseLetters.contains($0) || CharacterSet.decimalDigits.contains($0) }
        return String(String.UnicodeScalarView(kept).prefix(32))
    }

    private func start() {
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        starting = true
        Task {
            defer { starting = false }
            let display = displayName.trimmingCharacters(in: .whitespaces)
            if case .done(let value) = await model.startJob(.addPerson(name: name, displayName: display.isEmpty ? nil : display)) {
                job = startedJob(value) ?? ""
            }
        }
    }
}

/// A fresh pairing code for a person, from the admin's People.
struct PairingSheet: View {
    @Environment(\.dismiss) private var dismiss
    var name: String
    var displayName: String

    var body: some View {
        NavigationStack {
            Form { PairingSection(name: name, displayName: displayName) }
                .navigationTitle("Pair \(displayName)")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}

/// Asks the person's Muxscope for a pairing code, then shows it with its QR,
/// the web address, when it expires, and the tailnet reminder.
struct PairingSection: View {
    @Environment(AppModel.self) private var model
    var name: String
    var displayName: String
    /// The code an added person's job brought; without one, their Muxscope
    /// was still starting, and a code is made when asked.
    var given: WirePairing?
    var waitForTap = false
    @State private var pairing: WirePairing?
    @State private var error: String?
    @State private var loading = false

    var body: some View {
        Section {
            if let pairing {
                VStack(spacing: 12) {
                    if let image = QRCode.image(pairing.qr) {
                        Image(uiImage: image)
                            .interpolation(.none)
                            .resizable()
                            .scaledToFit()
                            .frame(maxWidth: 220)
                            .accessibilityLabel("Pairing QR code")
                    }
                    Text(pairing.code)
                        .font(.title2.monospaced().weight(.semibold))
                        .textSelection(.enabled)
                        .accessibilityIdentifier("pairing-code")
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 6)
                LabeledContent {
                    Text(pairing.web_url).font(.footnote.monospaced()).textSelection(.enabled)
                } label: {
                    Text("Web client")
                }
                LabeledContent("Expires", value: Date(timeIntervalSince1970: TimeInterval(pairing.expires_ms) / 1000).formatted(date: .omitted, time: .shortened))
                ShareLink(item: "Muxscope for \(displayName)\nCode: \(pairing.code)\nWeb: \(pairing.web_url)") {
                    Label("Send to \(displayName)", systemImage: "square.and.arrow.up")
                }
                Button("New Code", systemImage: "arrow.clockwise") { Task { await load() } }
                    .disabled(loading)
            } else if let error {
                Text(error).foregroundStyle(.red)
                Button("Try Again") { Task { await load() } }
            } else if waitForTap && !loading {
                Text("\(displayName)'s Muxscope is still starting. Make a pairing code once it is up.")
                    .foregroundStyle(.secondary)
                Button("New Pairing Code", systemImage: "qrcode") { Task { await load() } }
                    .accessibilityIdentifier("pairing-new")
            } else {
                HStack { ProgressView(); Text("Making a pairing code…").foregroundStyle(.secondary) }
            }
        } header: {
            Text("Pairing for \(displayName)")
        } footer: {
            Text("They scan the code in the Muxscope app or type it in the web client. Their phone needs access to this computer's tailnet.")
        }
        .task {
            if let given, pairing == nil { pairing = given }
            if pairing == nil && !waitForTap { await load() }
        }
    }

    private func load() async {
        loading = true
        defer { loading = false }
        switch await model.sharing(.pair(name: name)) {
        case .done(let value):
            pairing = try? value.decode(WirePairing.self)
            error = pairing == nil ? "Muxscope sent a code this app cannot read" : nil
        case .refused(let message, _), .uncertain(let message):
            error = message
        }
    }
}

enum QRCode {
    /// The QR code of `text`, sharp at any size, or nil where Core Image cannot make one.
    static func image(_ text: String) -> UIImage? {
        guard let filter = CIFilter(name: "CIQRCodeGenerator") else { return nil }
        filter.setValue(Data(text.utf8), forKey: "inputMessage")
        filter.setValue("M", forKey: "inputCorrectionLevel")
        guard let output = filter.outputImage?.transformed(by: CGAffineTransform(scaleX: 8, y: 8)),
            let cgImage = CIContext().createCGImage(output, from: output.extent)
        else { return nil }
        return UIImage(cgImage: cgImage)
    }
}

// MARK: Claude login

/// The admin's Claude login as machines and people use it: when it expires,
/// its refresh, and each target's state and use. Never a token.
struct ClaudeLoginView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        List {
            if let login = model.claudeLogin {
                Section {
                    Label(login.sourceLine(), systemImage: login.present == true && login.refresh != "failed" ? "checkmark.seal" : "exclamationmark.triangle")
                        .foregroundStyle(login.present == true && login.refresh != "failed" ? Color.primary : Color.orange)
                        .accessibilityIdentifier("claude-login-source")
                } header: {
                    Text("Your Login")
                } footer: {
                    Text("Machines and people's Claude reach your login through Muxscope's proxy, which swaps in your current token. Only your own Claude refreshes it; nothing holds a copy.")
                }
                Section("Used By") {
                    if login.targets.isEmpty {
                        Text("No machines or people use it yet.").foregroundStyle(.secondary)
                    }
                    ForEach(login.targets) { target in
                        VStack(alignment: .leading, spacing: 3) {
                            HStack {
                                Image(systemName: target.kind == "instance" ? "person" : "shippingbox")
                                    .foregroundStyle(.secondary).frame(width: 22)
                                Text(target.title(model.people ?? People())).font(.body.weight(.medium))
                                Spacer()
                                Text(target.stateLabel).font(.subheadline)
                                    .foregroundStyle(target.trouble ? Color.red : Color.secondary)
                            }
                            if let usage = target.usage {
                                Text(usage + (target.lastUsedMs.map { Overview.ago($0) == "now" ? " · used just now" : " · used \(Overview.ago($0)) ago" } ?? ""))
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                            if let error = target.error {
                                Text(error).font(.caption).foregroundStyle(.red)
                            }
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("claude-login-target-\(target.id)")
                    }
                }
            } else if let error = model.claudeLoginError {
                Section { Text(error).foregroundStyle(.red) }
            } else {
                Section { HStack { ProgressView(); Text("Loading…").foregroundStyle(.secondary) } }
            }
        }
        .navigationTitle("Claude Login")
        .refreshable { await model.refreshClaudeLogin() }
        .task {
            await model.refreshPeople()
            await model.refreshClaudeLogin()
        }
        .accessibilityIdentifier("claude-login-view")
    }
}
