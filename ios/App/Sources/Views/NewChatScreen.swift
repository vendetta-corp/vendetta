import VendettaKit
import SwiftUI

/// A new chat: mostly one big composer, its project and whether it is
/// ephemeral at the top, under them the project's place (its default, or any
/// other it lists), the agent's choices as chips on a row of their own. Send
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
    /// A manager's chat: the new agent starts in its team.
    var inTeam: String? = nil

    @State private var text = ""
    @State private var attachments: [OutgoingAttachment] = []
    @State private var chosen: String?
    /// The place picked for the project; nil is its default.
    @State private var chosenPlace: String?
    @State private var ephemeral = false
    @State private var kind: NewAgentSheet.Kind = .agent
    @State private var provider = ""
    @State private var pick = LaunchPick()
    /// The login picked (a `LaunchLogin` id); nil takes the row's preselected one.
    @State private var login: String?
    @State private var typingModel = false
    @State private var typedModel = ""
    @State private var starting = false
    @State private var failure: String?
    @State private var pickingProject = false
    @State private var pickingPlace = false
    @State private var makingProject = false
    @State private var readingProjects = false
    /// How far the first message's videos and large files have uploaded, while they do.
    @State private var uploading: Double?
    @State private var work: Task<Void, Never>?

    /// Projects past this many open in a searchable list instead of a menu.
    static let menuProjects = 10
    private var managing: Bool { kind == .manager }

    private var launchProjects: [ProjectSession] {
        ProjectSession.launchable(
            model.projects, sandboxes: model.sandboxProjects[""] ?? [],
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
    /// nil for a project that lists no places, and for Chats with only this worker's.
    private var place: WireProjectPlace? {
        guard let session, !session.isChats || session.picksPlace else { return nil }
        return session.place(chosenPlace)
    }

    /// Whether the place refuses the start, which then waits for another.
    private var placeRefuses: Bool { place.map { !ProjectPlace.starts($0, chats: session?.isChats == true) } ?? false }

    /// The Master the chat list heads with: the most recently active, as an
    /// earlier, exited Master's chat may still be listed.
    private var master: Topic? { model.listing.tree(exited: true, starting: model.resumingTopics).master }

    private func inSandbox(_ session: ProjectSession) -> Bool {
        session.group != nil || model.isSandboxProject(session.name)
    }

    /// What a launch in `session` names: in a sandbox, one it runs.
    private func provider(for session: ProjectSession) -> String? {
        inSandbox(session) ? model.sandboxProvider(provider) : (provider.isEmpty ? nil : provider)
    }

    /// The place placement rules read: the project's picked or default one;
    /// nil for a project at another person's.
    private var placeName: String? {
        guard let session, session.group == nil else { return nil }
        return session.place(chosenPlace)?.place
    }

    /// The chosen harness's Login row there; none in a sandbox project, whose logins its Sharing decides.
    private var loginRow: LoginRow? {
        guard let options = model.launchOptions, session.map(inSandbox) != true else { return nil }
        let row = options.loginRow(provider, place: placeName)
        return row.logins.isEmpty ? nil : row
    }

    /// The login a start takes.
    private var pickedLogin: LaunchLogin? { loginRow?.login(login) }

    private var effectiveProvider: String {
        if let session, inSandbox(session) { return model.sandboxProvider(provider) ?? "" }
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
            if let inTeam {
                Text("Joins \(model.listing.displayName(inTeam))’s team")
                    .font(.footnote)
                    .foregroundStyle(Quiet.muted)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.bottom, 4)
                    .accessibilityIdentifier("new-chat-in-team")
            }
            placeLine
            placementLines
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
            // A harness the place refuses takes no pick, wherever a menu lets it through.
            if options?.harnessDenied(new, place: placeName) != nil, options?.harnessDenied(old, place: placeName) == nil {
                provider = old
                return
            }
            pick = pick.kept(from: options?.choices(for: old), to: options?.choices(for: new))
            // Another harness starts on its own default login.
            login = nil
        }
        // Another place re-grays: a harness or login it refuses gives way to the default allowed one.
        .onChange(of: PlacementKey(place: placeName, options: model.launchOptions != nil), initial: true) {
            guard let options = model.launchOptions, session.map(inSandbox) != true else { return }
            provider = options.allowedProvider(provider, place: placeName)
            if options.loginRow(provider, place: placeName).refuses(login) { login = nil }
        }
        // Models follow the login: one the picked login does not run gives way to Default.
        .onChange(of: pickedLogin) {
            guard let options = model.launchOptions, let id = pick.model, options.choices(for: provider)?.suggests(id) == true
            else { return }
            if options.choices(for: provider, on: pickedLogin)?.suggests(id) != true { pick.model = nil }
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
        .sheet(isPresented: $makingProject, onDismiss: refreshProjects) { NewSandboxProjectSheet() }
        .sheet(isPresented: $pickingPlace) {
            if let session, let place {
                PlacePickerSheet(project: session, chosen: place.place) { picked in
                    chosenPlace = picked == session.defaultPlace ? nil : picked
                }
                .presentationDetents([.medium, .large])
            }
        }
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
            async let sandboxes: Void = model.refreshSandboxProjects()
            await model.refreshProjects()
            await sandboxes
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

    /// What the place refuses, one muted line each: harnesses, then the chosen one's logins.
    @ViewBuilder
    private var placementLines: some View {
        if let options = model.launchOptions, session.map(inSandbox) != true {
            let notes = options.placementNotes(provider, place: placeName, name: model.harnessName)
            if !notes.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(notes, id: \.self) { Text($0) }
                }
                .font(.footnote)
                .foregroundStyle(Quiet.muted)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16)
                .padding(.bottom, 4)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("new-chat-placement")
            }
        }
    }

    /// Where the agent starts, under the project: its place, which opens the
    /// project's places; beside it what starting there does, or why it cannot.
    /// With the projects never read, why not, and Try Again.
    @ViewBuilder
    private var placeLine: some View {
        if !model.projectsLoaded, let error = model.projectsError {
            HStack(spacing: 6) {
                Text("Places unavailable: \(error)")
                    .font(.footnote)
                    .foregroundStyle(Quiet.alarm)
                    .lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityIdentifier("new-chat-places-error")
                if readingProjects {
                    ProgressView().frame(minWidth: 44, minHeight: 44)
                } else {
                    Button("Try Again") {
                        Haptics.select()
                        readingProjects = true
                        Task {
                            await model.refreshProjects()
                            readingProjects = false
                        }
                    }
                    .font(.footnote.weight(.medium))
                    .frame(minHeight: 44)
                    .accessibilityIdentifier("new-chat-places-retry")
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 2)
            .transition(.opacity)
        } else if let session, let place, !session.places.isEmpty {
            let refused = placeRefuses
            HStack(spacing: 6) {
                Button {
                    Haptics.select()
                    pickingPlace = true
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: ProjectPlace.symbol(place))
                            .font(.system(size: 11, weight: .semibold))
                        Text(ProjectPlace.chip(place, project: session.name)).lineLimit(1)
                        Image(systemName: "chevron.down").font(.system(size: 9, weight: .bold)).foregroundStyle(Quiet.muted)
                    }
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(Quiet.ink)
                    .padding(.horizontal, 10)
                    .frame(height: 30)
                    .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius).strokeBorder(Quiet.rule2, lineWidth: 1))
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Place")
                .accessibilityValue(ProjectPlace.title(place.place))
                .accessibilityIdentifier("new-chat-place")
                Text(ProjectPlace.note(place, project: session.name, chats: session.isChats))
                    .font(.footnote)
                    .foregroundStyle(refused ? Quiet.alarm : Quiet.muted)
                    .lineLimit(2)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityIdentifier("new-chat-place-note")
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 2)
            .transition(.opacity)
        }
    }

    // MARK: Choices

    /// Provider · model · effort, and Agent or Manager, as chips: each opens its picker.
    private var choices: some View {
        let options = model.launchOptions
        let sandbox = session.map(inSandbox) ?? false
        let current = options?.choices(for: sandbox ? effectiveProvider : provider, on: pickedLogin)
        return ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ChoiceChip(value: kind.rawValue, id: "new-chat-kind") {
                    Picker("Type", selection: $kind) {
                        ForEach(NewAgentSheet.Kind.allCases) { Text($0.rawValue).tag($0) }
                    }
                }
                ChoiceChip(
                    value: sandbox || !provider.isEmpty ? model.harnessName(effectiveProvider)
                        : options.map { model.harnessName($0.defaultProvider) } ?? "Default",
                    provider: sandbox || !provider.isEmpty ? effectiveProvider : options?.defaultProvider, id: "new-chat-provider"
                ) {
                    Picker("Provider", selection: $provider) {
                        if sandbox {
                            // A sandbox runs only the harnesses with `sandboxes`: those are all it offers,
                            // the one it would run marked as chosen.
                            ForEach(model.harnesses.inSandboxes.map(\.id), id: \.self) {
                                ProviderIcon.item($0, in: model).tag($0 == effectiveProvider ? provider : $0)
                            }
                        } else {
                            HarnessItems(options: options, place: placeName)
                        }
                    }
                }
                .id(model.logos.generation)
                .task(id: model.harnesses) { model.logos.want(model.harnesses.launchable, dark: scheme == .dark) }
                if let loginRow {
                    LoginChoice(row: loginRow, picked: $login) { value, items in
                        ChoiceChip(value: value, prefix: "Login", id: "new-chat-login") { items }
                    }
                }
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
                in: session, place: chosenPlace, provider: provider(for: session), pick: pick,
                login: pickedLogin?.wire, manager: manager,
                task: manager ? first : "", prompt: manager ? "" : first, ephemeral: ephemeral,
                attachments: manager ? notes : sent, inTeam: inTeam)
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
        if let master, !managing, inTeam == nil {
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

/// A project's places, its default first, for a new agent to start on.
struct PlacePickerSheet: View {
    @Environment(\.dismiss) private var dismiss
    var project: ProjectSession
    var chosen: String
    var choose: (String) -> Void

    var body: some View {
        NavigationStack {
            let groups = ProjectPlace.groups(project.places)
            List {
                Section {
                    ForEach(groups.hosts, id: \.place) { row($0) }
                } header: {
                    if !groups.sandboxes.isEmpty { Text("Hosts") }
                } footer: {
                    if !project.isChats && groups.sandboxes.isEmpty { Text("Change the default in the project's settings.") }
                }
                if !groups.sandboxes.isEmpty {
                    Section {
                        ForEach(groups.sandboxes, id: \.place) { row($0) }
                    } header: {
                        Text("Sandboxes").accessibilityIdentifier("new-chat-places-sandboxes")
                    } footer: {
                        if !project.isChats { Text("Change the default in the project's settings.") }
                    }
                }
            }
            .navigationTitle("Start \(project.name) on")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }

    private func row(_ option: WireProjectPlace) -> some View {
        PlaceRow(
            place: option, project: project.name, isDefault: option.place == project.defaultPlace,
            chosen: option.place == chosen, chats: project.isChats
        ) {
            choose(option.place)
            dismiss()
        }
        .accessibilityIdentifier("new-chat-place-\(option.place)")
    }
}

/// A place as the pickers list it: its icon and name, Default, where a
/// sandbox is, its system and tags, and its checkout, a clone, or, quietly,
/// why it cannot be picked.
struct PlaceRow: View {
    var place: WireProjectPlace
    /// The project's name, for a sandbox not made yet.
    var project: String
    var isDefault: Bool
    var chosen: Bool
    /// A place for a chat in Chats, which needs no checkout.
    var chats = false
    var pick: () -> Void

    var body: some View {
        let starts = ProjectPlace.starts(place, chats: chats)
        Button {
            Haptics.select()
            pick()
        } label: {
            HStack(spacing: 12) {
                Image(systemName: ProjectPlace.symbol(place))
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(starts ? Quiet.ink2 : Quiet.faint)
                    .frame(width: 24)
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        // A long name truncates; the badge keeps its word whole.
                        Text(ProjectPlace.name(place, project: project)).foregroundStyle(starts ? Quiet.ink : Quiet.muted)
                            .lineLimit(1).truncationMode(.middle)
                        if isDefault {
                            Text("Default")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(Quiet.muted)
                                .lineLimit(1)
                                .fixedSize()
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(Quiet.paper2, in: Capsule())
                                .layoutPriority(1)
                        }
                    }
                    let detail = ProjectPlace.detail(place)
                    if !detail.isEmpty {
                        Text(detail).font(.caption).foregroundStyle(Quiet.muted)
                    }
                    // A place that cannot take it says why quietly: nothing there to fix.
                    Text(ProjectPlace.status(place, chats: chats)).font(.caption)
                        .foregroundStyle(Quiet.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 4)
                if chosen {
                    Image(systemName: "checkmark").font(.body.weight(.semibold)).foregroundStyle(Color.app)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!starts && !chosen)
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }
}

/// A project's place as a list row: where an agent starts, and what starting
/// there does or why it cannot; a tap opens the project's places.
struct PlaceButton: View {
    var project: ProjectSession
    var place: WireProjectPlace
    var open: () -> Void

    var body: some View {
        let refused = !ProjectPlace.starts(place)
        Button {
            Haptics.select()
            open()
        } label: {
            HStack(spacing: 12) {
                Image(systemName: ProjectPlace.symbol(place))
                    .foregroundStyle(.tint).frame(width: 28)
                VStack(alignment: .leading, spacing: 2) {
                    Text(ProjectPlace.chip(place, project: project.name)).font(.body.weight(.medium)).foregroundStyle(Color.primary)
                    Text(ProjectPlace.note(place, project: project.name))
                        .font(.caption)
                        .foregroundStyle(refused ? Quiet.alarm : .secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 4)
                Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
            }
            .contentShape(Rectangle())
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Place: \(ProjectPlace.title(place.place))")
        .accessibilityIdentifier("new-agent-place")
    }
}
