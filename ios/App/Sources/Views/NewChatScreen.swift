import VendettaKit
import SwiftUI

/// A new chat: mostly one big composer, its project and whether it is
/// ephemeral at the top, the agent's choices as chips on a row of their own,
/// where a project's place leads: its default, or any other it lists. Send
/// starts an agent there with the text as its first message; To Master sends
/// the text to the Master's chat instead and opens it.
struct NewChatScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dismiss) private var dismiss
    /// The project it opened from, chosen at first.
    var project: String?
    /// What the first message starts with, from a page (`new_agent.draft`).
    var draft: String? = nil
    /// Called once the agent is on its way.
    var started: () -> Void = {}

    @State private var text = ""
    @State private var attachments: [OutgoingAttachment] = []
    @State private var chosen: String?
    /// The place picked for the project; nil is its default.
    @State private var chosenPlace: String?
    @State private var ephemeral = false
    @State private var kind: NewAgentSheet.Kind = .agent
    @State private var provider = ""
    @State private var pick = LaunchPick()
    @State private var typingModel = false
    @State private var typedModel = ""
    @State private var starting = false
    @State private var failure: String?
    @State private var pickingProject = false
    @State private var makingProject = false
    /// How far the first message's videos and large files have uploaded, while they do.
    @State private var uploading: Double?
    @State private var work: Task<Void, Never>?

    /// Projects past this many open in a searchable list instead of a menu.
    static let menuProjects = 10
    private var managing: Bool { kind == .manager }

    private var launchProjects: [ProjectSession] {
        ProjectSession.launchable(
            model.projects, containers: model.containerProjects[""] ?? [],
            received: managing ? [] : (model.shares?.received ?? []), jobs: model.jobs)
    }

    /// The chosen project, else the one it opened from, else Chats.
    private var session: ProjectSession? {
        let all = launchProjects
        return all.first { $0.name == chosen } ?? Self.defaultProject(all, opened: project)
    }

    /// Opened from a project it cannot start in, none: the owner picks, rather
    /// than starting elsewhere.
    static func defaultProject(_ projects: [ProjectSession], opened: String?) -> ProjectSession? {
        if let opened { return projects.first { $0.name == opened } }
        return projects.first(where: \.isChats) ?? projects.first
    }

    /// Where the agent starts: the project's place picked, else its default;
    /// nil for Chats and a project that lists no places.
    private var place: WireProjectPlace? {
        guard let session, !session.isChats else { return nil }
        return session.place(chosenPlace)
    }

    /// Whether the place refuses the start, which then waits for another.
    private var placeRefuses: Bool { place.map { !ProjectPlace.starts($0) } ?? false }

    /// The Master the chat list heads with: the most recently active, as an
    /// earlier, exited Master's chat may still be listed.
    private var master: Topic? { model.listing.tree(exited: true, starting: model.resumingTopics).master }

    private func inMachine(_ session: ProjectSession) -> Bool {
        session.group != nil || model.isContainerProject(session.name)
    }

    /// What a launch in `session` names: in a machine, one it runs.
    private func provider(for session: ProjectSession) -> String? {
        inMachine(session) ? model.machineProvider(provider) : (provider.isEmpty ? nil : provider)
    }

    private var effectiveProvider: String {
        if let session, inMachine(session) { return model.machineProvider(provider) ?? "" }
        return provider.isEmpty ? (model.launchOptions?.defaultProvider ?? "") : provider
    }

    var body: some View {
        FullEditor(
            text: $text, attachments: $attachments,
            placeholder: managing ? "What should it get done?" : "What should it do?",
            attaches: !managing,
            voice: { note in start(with: [note]) },
            beside: { canSend in AnyView(toMasterButton(canSend)) }
        ) {
            topBar
            placeNote
            if ephemeral {
                Text("Deletes after \(model.ephemeralAfter) idle")
                    .font(.footnote)
                    .foregroundStyle(Quiet.muted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.bottom, 6)
                    .accessibilityIdentifier("new-chat-ephemeral-note")
                    .transition(.opacity)
            }
            Hairline()
            if let uploading {
                HStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Uploading \(Int((uploading * 100).rounded(.down)))%")
                            .font(.footnote.monospacedDigit())
                            .foregroundStyle(Quiet.muted)
                        ProgressView(value: uploading).progressViewStyle(.linear).tint(Color.app)
                    }
                    Button("Stop", action: stopUploading)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(Quiet.ink2)
                        .frame(minHeight: 44)
                        .accessibilityIdentifier("new-chat-upload-cancel")
                }
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .accessibilityIdentifier("new-chat-upload")
            }
            if let failure {
                Text(failure)
                    .font(.footnote)
                    .foregroundStyle(Quiet.alarm)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.top, 8)
                    .accessibilityIdentifier("new-chat-error")
            }
        } middle: {
            if !model.simple { choices.padding(.bottom, 4) }
        } actions: { canSend in
            HStack(spacing: 6) {
                SendArrow(
                    enabled: canSend && session != nil && !placeRefuses, busy: starting,
                    label: session.map { "Start \(managing ? "a manager" : "an agent") in \($0.name)" } ?? "Start",
                    id: managing ? "start-manager" : "start-agent"
                ) { start(with: []) }
            }
        }
        .frame(maxWidth: 760)
        .frame(maxWidth: .infinity)
        .background(Quiet.paper)
        .animation(.quietMotion, value: ephemeral)
        .animation(.quietMotion, value: failure)
        .animation(.quietMotion, value: place?.place)
        // Another project starts on its own default.
        .onChange(of: session?.id) { chosenPlace = nil }
        .animation(.quietMotion, value: uploading == nil)
        .onChange(of: provider) { old, new in
            let options = model.launchOptions
            pick = pick.kept(from: options?.choices(for: old), to: options?.choices(for: new))
        }
        .alert("Other Model", isPresented: $typingModel) {
            TextField("Model", text: $typedModel)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
            Button("Use") { if let typed = LaunchPick.model(typedModel) { pick.model = typed } }
                .disabled(LaunchPick.model(typedModel) == nil)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Any model \(model.harnessName(effectiveProvider)) takes: one word, as its --model flag names it.")
        }
        .sheet(isPresented: $pickingProject) {
            ProjectPickerSheet(projects: launchProjects, chosen: session?.name) { chosen = $0 } newProject: {
                makingProject = true
            }
            .presentationDetents([.medium, .large])
        }
        .sheet(isPresented: $makingProject, onDismiss: refreshProjects) { NewContainerProjectSheet() }
        .onAppear {
            if text.isEmpty, let draft { text = draft }
        }
        // Files shared from another app join the first message.
        .onChange(of: model.shared != nil, initial: true) { _, shared in
            guard shared, let files = model.shared else { return }
            model.shared = nil
            if let caption = model.sharedCaption {
                text = text.isEmpty ? caption : text + "\n" + caption
            }
            if let project = model.sharedProject { chosen = project }
            model.sharedCaption = nil
            model.sharedProject = nil
            if managing {
                model.toast = .init(text: "A manager's first message takes no attachments.", isError: true)
                return
            }
            let room = max(0, 10 - attachments.count)
            attachments += files.prefix(room)
            if files.count > room { model.toast = AttachButton.tooMany }
        }
        .task {
            chosen = project
            if model.launchOptions == nil { await model.refreshLaunchOptions() }
            refreshProjects()
        }
    }

    private func refreshProjects() {
        Task {
            async let containers: Void = model.refreshContainerProjects()
            await model.refreshProjects()
            await containers
        }
    }

    // MARK: Top bar

    private var topBar: some View {
        HStack(spacing: 4) {
            Button("Cancel") { dismiss() }
                .font(.body)
                .padding(.horizontal, 12)
                .frame(minHeight: 44)
                .accessibilityIdentifier("new-chat-cancel")
            Spacer(minLength: 8)
            Button {
                Haptics.select()
                ephemeral.toggle()
            } label: {
                Image(systemName: "flame")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(ephemeral ? Color.app : Quiet.ink2)
                    .frame(width: 40, height: 36)
                    .background(ephemeral ? Quiet.paper3 : Color.clear, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Ephemeral")
            .accessibilityValue(ephemeral ? "On" : "Off")
            .accessibilityAddTraits(ephemeral ? .isSelected : [])
            .accessibilityIdentifier("new-chat-ephemeral")
            projectButton
        }
        .padding(.trailing, 10)
        .padding(.top, 4)
    }

    @ViewBuilder
    private var projectButton: some View {
        let label = HStack(spacing: 4) {
            Image(systemName: "folder").font(.system(size: 12, weight: .semibold))
            Text(session?.name ?? (model.projectsLoaded ? "No project" : "Projects…")).lineLimit(1).truncationMode(.middle)
            Image(systemName: "chevron.down").font(.system(size: 10, weight: .bold))
        }
        .font(.subheadline.weight(.medium))
        .foregroundStyle(Quiet.ink)
        .padding(.horizontal, 10)
        .frame(height: 34)
        .frame(maxWidth: 200)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
        .frame(minHeight: 44)
        .contentShape(Rectangle())
        let projects = launchProjects
        Group {
            if projects.count > Self.menuProjects {
                Button { pickingProject = true } label: { label }.buttonStyle(.plain)
            } else {
                Menu {
                    ForEach(projects) { project in
                        Button {
                            Haptics.select()
                            chosen = project.name
                        } label: {
                            if project.name == session?.name {
                                Label(project.name, systemImage: "checkmark")
                            } else {
                                Text(project.name)
                            }
                        }
                    }
                    Divider()
                    Button { makingProject = true } label: { Label("New Project…", systemImage: "plus") }
                } label: {
                    label
                }
            }
        }
        .accessibilityLabel("Project")
        .accessibilityValue(session?.name ?? "None")
        .accessibilityIdentifier("new-chat-project")
    }

    /// What starting on the place does when it is more than starting: a
    /// clone first, or why it cannot start there.
    @ViewBuilder
    private var placeNote: some View {
        if let place, let session, placeRefuses || place.checkout == nil {
            let refused = placeRefuses
            Label {
                Text(refused
                    ? "Can't start on \(ProjectPlace.title(place.place)): \(ProjectPlace.status(place))"
                    : "Clones \(session.name) on \(ProjectPlace.title(place.place)) first")
            } icon: {
                Image(systemName: refused ? "exclamationmark.triangle" : "arrow.down.circle")
            }
            .font(.footnote)
            .foregroundStyle(refused ? Quiet.alarm : Quiet.muted)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.bottom, 6)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("new-chat-place-note")
            .transition(.opacity)
        }
    }

    /// The project's places, its default first: each with its system, tags,
    /// and checkout or clone; one that refuses says why and cannot be picked.
    @ViewBuilder
    private var placeChip: some View {
        if let session, let place, session.places.count > 0 {
            ChoiceChip(value: ProjectPlace.title(place.place), prefix: "On", id: "new-chat-place") {
                ForEach(session.places, id: \.place) { option in
                    let picked = option.place == place.place
                    let detail = [
                        option.place == session.defaultPlace ? "Default" : nil,
                        ProjectPlace.detail(option), ProjectPlace.status(option),
                    ].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
                    Button {
                        Haptics.select()
                        chosenPlace = option.place == session.defaultPlace ? nil : option.place
                    } label: {
                        if picked {
                            Label(ProjectPlace.title(option.place), systemImage: "checkmark")
                        } else {
                            Text(ProjectPlace.title(option.place))
                        }
                        Text(detail)
                    }
                    .disabled(!ProjectPlace.starts(option) && !picked)
                }
            }
        }
    }

    // MARK: Choices

    /// Provider · model · effort, and Agent or Manager, as chips: each opens its picker.
    private var choices: some View {
        let options = model.launchOptions
        let machine = session.map(inMachine) ?? false
        let current = options?.choices(for: machine ? effectiveProvider : provider)
        return ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                placeChip
                ChoiceChip(value: kind.rawValue, id: "new-chat-kind") {
                    Picker("Type", selection: $kind) {
                        ForEach(NewAgentSheet.Kind.allCases) { Text($0.rawValue).tag($0) }
                    }
                }
                ChoiceChip(
                    value: machine || !provider.isEmpty ? model.harnessName(effectiveProvider)
                        : options.map { model.harnessName($0.defaultProvider) } ?? "Default",
                    provider: machine || !provider.isEmpty ? effectiveProvider : options?.defaultProvider, id: "new-chat-provider"
                ) {
                    Picker("Provider", selection: $provider) {
                        if machine {
                            // A machine runs only the harnesses with `machines`: those are all it offers,
                            // the one it would run marked as chosen.
                            ForEach(model.harnesses.inMachines.map(\.id), id: \.self) {
                                ProviderIcon.item($0, in: model).tag($0 == effectiveProvider ? provider : $0)
                            }
                        } else {
                            Text(options.map { "Default (\(model.harnessName($0.defaultProvider)))" } ?? "Default").tag("")
                            ForEach(options?.providers.map(\.provider) ?? model.harnesses.launchable.map(\.id), id: \.self) {
                                ProviderIcon.item($0, in: model).tag($0)
                            }
                        }
                    }
                }
                .id(model.logos.generation)
                .task(id: model.harnesses) { model.logos.want(model.harnesses.launchable, dark: scheme == .dark) }
                if let current {
                    ChoiceChip(value: pick.model.map(current.name) ?? LaunchPick.defaultLabel(nil), id: "new-chat-model") {
                        Picker("Model", selection: $pick.model) {
                            Text(LaunchPick.defaultLabel(nil)).tag(String?.none)
                            ForEach(current.models, id: \.id) { Text($0.name).tag(Optional($0.id)) }
                            if let typed = pick.model, !current.suggests(typed) { Text(typed).tag(Optional(typed)) }
                        }
                        Button {
                            typedModel = pick.model.flatMap { current.suggests($0) ? nil : $0 } ?? ""
                            typingModel = true
                        } label: {
                            Label("Other…", systemImage: "keyboard")
                        }
                    }
                    if !current.efforts.isEmpty {
                        ChoiceChip(value: pick.effort ?? LaunchPick.defaultLabel(nil), prefix: "Effort", id: "new-chat-effort") {
                            Picker("Effort", selection: $pick.effort) {
                                Text(LaunchPick.defaultLabel(nil)).tag(String?.none)
                                ForEach(current.efforts, id: \.self) { Text($0).tag(Optional($0)) }
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, 12)
        }
        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
        .frame(height: 44)
        // Chips scrolled out of view take no taps meant for the buttons beside them.
        .clipped()
        .contentShape(Rectangle())
    }

    // MARK: Sending

    private func start(with notes: [OutgoingAttachment]) {
        guard let session, !starting else { return }
        failure = nil
        starting = true
        let first = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let sent = attachments + notes
        let manager = managing
        let files = manager ? [] : sent.filter(\.uploads)
        work = Task {
            // Videos and large files go first, in pieces, while this screen shows how far.
            if !files.isEmpty {
                uploading = 0
                let failed = await model.upload(files) { uploading = $0 }
                uploading = nil
                if Task.isCancelled {
                    starting = false
                    return
                }
                if let failed {
                    starting = false
                    failure = failed
                    return
                }
            }
            // Vendetta answers at once with the new chat, which opens and shows the start.
            let ok = await model.startAgent(
                in: session, place: chosenPlace, provider: provider(for: session), pick: pick, manager: manager,
                task: manager ? first : "", prompt: manager ? "" : first, ephemeral: ephemeral,
                attachments: manager ? notes : sent)
            starting = false
            if ok {
                // Vendetta holds what it was given now.
                model.cancelUploads(files.compactMap(\.upload))
                files.forEach { Staging.remove($0.file) }
                started()
                dismiss()
            } else if let toast = model.toast, toast.isError {
                failure = toast.text
            }
        }
    }

    /// Stops the upload before the agent starts; nothing was started.
    private func stopUploading() {
        work?.cancel()
        work = nil
        for id in attachments.compactMap(\.upload) { model.settleUpload(id, nil) }
    }

    /// To Master always shows for an agent while there is a Master: beside the
    /// mic, dimmed, until there is something to send, then beside Send.
    @ViewBuilder
    private func toMasterButton(_ canSend: Bool) -> some View {
        if let master, !managing {
            Button {
                toMaster(master)
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "crown").font(.system(size: 13, weight: .semibold))
                    Text("To Master").font(.subheadline.weight(.medium))
                }
                .foregroundStyle(canSend ? Quiet.ink : Quiet.muted)
                .padding(.horizontal, 10)
                .frame(height: 44)
                .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
                .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius).strokeBorder(Quiet.rule2, lineWidth: Quiet.Metrics.hairline))
                .opacity(canSend ? 1 : 0.6)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!canSend || starting)
            .accessibilityLabel("Send to Master")
            .accessibilityIdentifier("send-to-master")
        }
    }

    private func toMaster(_ master: Topic) {
        model.send(text: text, topic: master.id, attachments: attachments)
        dismiss()
        model.push(.topic(master.id))
    }
}

/// One of a new chat's choices as a compact chip opening its picker.
struct ChoiceChip<Items: View>: View {
    var value: String
    var prefix: String? = nil
    /// A provider whose mark leads the value.
    var provider: String? = nil
    var id: String
    @ViewBuilder var items: Items

    var body: some View {
        Menu {
            items
        } label: {
            HStack(spacing: 3) {
                if let prefix { Text(prefix).foregroundStyle(Quiet.muted) }
                if let provider { ProviderIcon(provider: provider).foregroundStyle(Quiet.ink2).accessibilityHidden(true) }
                Text(value).foregroundStyle(Quiet.ink).lineLimit(1)
                Image(systemName: "chevron.down").font(.system(size: 9, weight: .bold)).foregroundStyle(Quiet.muted)
            }
            .font(.footnote.weight(.medium))
            .padding(.horizontal, 10)
            .frame(height: 30)
            .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius).strokeBorder(Quiet.rule2, lineWidth: 1))
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .accessibilityLabel(prefix ?? id.replacingOccurrences(of: "new-chat-", with: "").capitalized)
        .accessibilityValue(value)
        .accessibilityIdentifier(id)
    }
}

/// A long project list, searchable, for the new chat's project.
struct ProjectPickerSheet: View {
    @Environment(\.dismiss) private var dismiss
    var projects: [ProjectSession]
    var chosen: String?
    var choose: (String) -> Void
    var newProject: () -> Void
    @State private var query = ""

    var body: some View {
        NavigationStack {
            List {
                let found = ProjectSession.search(projects, query)
                if found.isEmpty {
                    Text("No project matches “\(query.trimmingCharacters(in: .whitespaces))”.").foregroundStyle(.secondary)
                }
                ForEach(found) { project in
                    Button {
                        Haptics.select()
                        choose(project.name)
                        dismiss()
                    } label: {
                        HStack(spacing: 12) {
                            Image(systemName: "folder.fill").foregroundStyle(.tint).frame(width: 24)
                            VStack(alignment: .leading, spacing: 1) {
                                Text(project.name).foregroundStyle(Color.primary).lineLimit(1)
                                if let by = project.sharedBy {
                                    Text("Shared by \(by)").font(.caption).foregroundStyle(.secondary)
                                }
                            }
                            Spacer(minLength: 4)
                            if project.name == chosen {
                                Image(systemName: "checkmark").font(.body.weight(.semibold)).foregroundStyle(.tint)
                            }
                        }
                        .contentShape(Rectangle())
                    }
                    .accessibilityAddTraits(project.name == chosen ? .isSelected : [])
                    .accessibilityIdentifier("new-chat-project-\(project.id)")
                }
                Button {
                    dismiss()
                    newProject()
                } label: {
                    Label("New Project…", systemImage: "plus").font(.subheadline.weight(.medium))
                }
            }
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Projects")
            .navigationTitle("Project")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}
