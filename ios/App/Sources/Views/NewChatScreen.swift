import ShareQueue
import VendettaKit
import SwiftUI

/// New agent: mostly one big composer, under it in one flow of quiet choices
/// where the agent starts, its project and computer, and what it runs on. Start
/// starts it with the text as its first message; To Master sends the text to
/// the Master's chat instead and opens it.
struct NewChatScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dismiss) private var dismiss
    /// What the first message starts with, from a page (`new_agent.draft`).
    var draft: String? = nil
    /// Called once the agent is on its way.
    var started: () -> Void = {}
    /// A manager's chat: the new agent starts in its team.
    @State private var inTeam: String?
    /// The project, place and team it opened on.
    private let opened: [String?]

    @State private var text = ""
    /// Its photos and files; one still being prepared as a link closes the form joins those kept.
    @State private var carried = Carried()
    /// Where it starts and what it runs on, as picked.
    @State private var form: NewAgentForm
    /// A voice note whose start was refused, kept to be sent once one can.
    @State private var note: OutgoingAttachment?
    @State private var ephemeral = false
    @State private var kind: NewAgentSheet.Kind = .agent
    @State private var typingModel = false
    /// The model being typed is the team's, not the agent's own.
    @State private var typingTeam = false
    @State private var typedModel = TypedModel()
    @State private var starting = false
    @State private var failure: String?
    @State private var pickingProject = false
    @State private var choicesHeight: CGFloat = 0
    @State private var pickingPlace = false
    @State private var readingProjects = false
    /// How far the first message's videos and large files have uploaded, while they do.
    @State private var uploading: Double?
    @State private var work: Task<Void, Never>?

    /// Projects past this many open in a searchable list instead of a menu.
    static let menuProjects = 10
    private var managing: Bool { kind == .manager }
    /// Groups are made here, but never in a manager's team.
    private var groups: Bool { model.listing.groupChats && inTeam == nil }
    private var grouping: Bool { kind == .group && groups }

    init(
        project: String? = nil, draft: String? = nil, started: @escaping () -> Void = {}, inTeam: String? = nil
    ) {
        self.draft = draft
        self.started = started
        _inTeam = State(initialValue: inTeam)
        opened = [project, inTeam]
        _form = State(initialValue: NewAgentForm(opened: project))
    }

    private var session: ProjectSession? { form.project }

    @MainActor @Observable
    fileprivate final class Carried {
        var attachments: [OutgoingAttachment] = []
        /// How many more are being prepared.
        var preparing = 0
        var isEmpty: Bool { attachments.isEmpty && preparing == 0 }
        /// The shares its files came in, kept on disk until it is done with them.
        var taken: [(queue: ShareQueue, share: TakenShare)] = []

        func finishShares() {
            taken.forEach { $0.queue.finish($0.share) }
            taken = []
        }
    }

    private var attachments: [OutgoingAttachment] {
        get { carried.attachments }
        nonmutating set { carried.attachments = newValue }
    }

    /// Why nothing starts there as picked, typed or spoken; nil when it can.
    private var refusal: String? { form.shown.refused }

    private var typed: Bool { !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachments.isEmpty }

    /// A held voice note and something written: one of them goes first.
    private var both: Bool { note != nil && typed }

    /// Why the microphone waits.
    private var voiceWaits: String? {
        starting ? "It is starting" : note != nil ? "Send or remove the voice note first" : refusal
    }

    /// The Master the chat list heads with: the most recently active, as an
    /// earlier, exited Master's chat may still be listed.
    private var master: Topic? { model.listing.tree().master }

    var body: some View {
        VStack(spacing: 0) {
            if grouping {
                topBar
                NewGroupForm { dismiss() }
            } else {
                editor
            }
        }
        .frame(maxWidth: 760)
        .frame(maxWidth: .infinity)
        .background(Quiet.paper)
        .animation(.quietMotion, value: ephemeral)
        .animation(.quietMotion, value: failure)
        .animation(.quietMotion, value: form.shown)
        .animation(.quietMotion, value: note == nil)
        .animation(.quietMotion, value: uploading == nil)
        .onChange(of: model.newAgentKnown, initial: true) { _, known in form.know(known) }
        .onChange(of: kind) { form.manager = managing }
        // What a start was refused for may be past once it starts elsewhere, or what refuses it changes.
        .onChange(of: form.create) { failure = nil }
        .onChange(of: refusal) { failure = nil }
        .modifier(TypesModel(
            title: typingTeam ? "Other team model" : "Other model", harness: model.harnessName(form.shown.runs),
            typed: $typedModel, isPresented: $typingModel
        ) { typed in
            if typingTeam { form.teamPick.model = typed } else { form.agentPick.model = typed }
        })
        .sheet(isPresented: $pickingProject) {
            ProjectPickerSheet(form: form) { form.pick(project: $0) }.presentationDetents([.medium, .large])
        }
        .sheet(isPresented: $pickingPlace) {
            PlacePickerSheet(form: form) { form.pick(place: $0) }.presentationDetents([.medium, .large])
        }
        .onAppear {
            #if DEBUG
            // `MUX_NEW_GROUP=t-a,t-b` opens it on Group with those agents picked.
            if ProcessInfo.processInfo.environment["MUX_NEW_GROUP"] != nil { kind = .group }
            #endif
            load()
            takeShared()
        }
        .keepsDraft(Draft.form) { held }
        // What a page wrote is not the owner's until they change it.
        .onChange(of: text) { model.newAgentDraft = text == draft ? "" : text }
        .onDisappear {
            // Being sent, it is done with them once that went.
            if !starting, !model.forms.moving || carried.isEmpty { carried.finishShares() }
            // What didn't fit here opens a form of its own.
            if !model.forms.moving { model.openShared() }
        }
        .onChange(of: model.sharesCame) { if model.forms.takes(Draft.form) { takeShared() } }
        // Again once connected: a form opened before that has no projects.
        .task(id: model.isOnline) {
            guard model.isOnline || !model.projectsLoaded else { return }
            if model.launchOptions == nil { await model.refreshLaunchOptions() }
            await model.refreshProjects()
        }
        .task(id: [inTeam, model.isOnline ? "" : nil]) {
            guard let inTeam else {
                form.teamUnread = false
                return form.joins = nil
            }
            form.teamUnread = form.joins == nil
            guard model.isOnline, case .success(let choices) = await model.teamChoices(topic: inTeam) else { return }
            form.joins = choices
            form.teamUnread = false
        }
    }

    private var editor: some View {
        FullEditor(
            text: $text, attachments: Bindable(carried).attachments, preparing: Bindable(carried).preparing,
            placeholder: managing ? "What should the team get done?" : "What should it do?",
            voice: { spoken in
                // Kept until its start is taken, so a refusal loses nothing.
                note = spoken
                start()
            },
            voiceWaits: voiceWaits,
            keptVoice: { model.forms.keep($0, for: Draft.spoken) },
            sending: starting,
            beside: { canSend in AnyView(toMasterButton((canSend || note != nil) && !both)) },
            actionsStay: true
        ) {
            topBar
            if let inTeam {
                Text("Joins \(model.listing.displayName(inTeam))'s team")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.bottom, 4)
                    .accessibilityIdentifier("new-chat-in-team")
            }
            if ephemeral {
                Text("Deletes after \(model.ephemeralAfter) idle")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.bottom, 6)
                    .accessibilityIdentifier("new-chat-ephemeral-note")
                    .transition(.opacity)
            }
        } middle: {
            if let note, !starting { heldNote(note) }
            Hairline()
            // As tall as what it holds; where the screen has less, at a large text size, it scrolls.
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    choices
                    notes
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, Quiet.Metrics.side)
                .padding(.top, 6)
                .padding(.bottom, 4)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { choicesHeight = $0 }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxHeight: choicesHeight)
            .layoutPriority(1)
            if let uploading {
                HStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Uploading \(Int((uploading * 100).rounded(.down)))%")
                            .font(.footnote.monospacedDigit())
                            .foregroundStyle(Quiet.muted)
                        ProgressView(value: uploading).progressViewStyle(.linear).tint(Color.app)
                    }
                    Button("Stop", action: stopUploading)
                        .font(Quiet.Fonts.chip)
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
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.alarmInk)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.top, 8)
                    .accessibilityIdentifier("new-chat-error")
            }
        } actions: { canSend in
            Button { start() } label: {
                // As wide while it starts.
                Text("Start").opacity(starting ? 0 : 1).overlay { if starting { ProgressView().tint(Color.onApp) } }
            }
            .buttonStyle(StartButtonStyle())
            .disabled(!(canSend || note != nil) || both || refusal != nil || starting)
            .padding(.leading, 4)
            .accessibilityLabel(session.map { "Start the \(managing ? "manager" : "agent") in \($0.name)" } ?? "Start")
            .accessibilityIdentifier(managing ? "start-manager" : "start-agent")
        }
    }

    // MARK: Draft

    /// What the form held as a link closed it.
    private struct Draft {
        static let form = FormDrafts.newAgent
        /// The voice note being recorded then.
        static let spoken = "new agent voice"
        var text: String
        var carried: Carried
        var note: OutgoingAttachment?
        var ephemeral: Bool
        var kind: NewAgentSheet.Kind
        var form: NewAgentForm
        var opened: [String?]
        var inTeam: String?
    }

    /// What it holds now; nil with nothing typed.
    private var held: Draft? {
        // What a page wrote is not the owner's until they change it.
        let words = text != draft && !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        guard words || note != nil || !carried.isEmpty else { return nil }
        return Draft(text: words ? text : "", carried: carried, note: note, ephemeral: ephemeral, kind: kind, form: form, opened: opened, inTeam: inTeam)
    }

    /// The manager whose team a kept request joins, while there is one: with it gone, the agent starts on its own.
    static func standing(_ manager: String?, in listing: Listing) -> String? {
        manager.flatMap { listing.topics[$0] }.flatMap { $0.state == .exited ? nil : $0.id }
    }

    private func load() {
        guard text.isEmpty, attachments.isEmpty, note == nil else { return }
        note = model.forms.take(Draft.spoken)
        let kept = model.forms.take(Draft.form, as: Draft.self)
        // One on its way to its agent is offered to no other form.
        text = Self.opening(draft, kept: kept?.text ?? (model.forms.sends(Draft.form) ? "" : model.newAgentDraft))
        guard let kept else { return }
        carried = kept.carried
        note = note ?? kept.note
        // Opened with a page's words, or from elsewhere, it starts as that says.
        if draft == nil { (ephemeral, kind) = (kept.ephemeral, kept.kind) }
        if Self.resumes(kept.opened, in: opened, paged: draft != nil) {
            form = kept.form
            inTeam = inTeam ?? Self.standing(kept.inTeam, in: model.listing)
        }
        form.manager = managing
        form.know(model.newAgentKnown)
    }

    /// Files shared from another app join the first message, with their caption, in the project they came for;
    /// what it has no room for waits for a form of its own.
    private func takeShared() {
        guard !starting, let waiting = model.shared else { return }
        let fit = model.takeShared(
            room: ShareQueue.maxFiles - attachments.count - carried.preparing,
            bytes: OutgoingAttachment.maxUploadBytes - OutgoingAttachment.uploadBytes(attachments))
        // Its words and project stay with the files when none fits.
        if waiting.isEmpty || !fit.isEmpty {
            if let caption = model.sharedCaption { text = text.isEmpty ? caption : text + "\n" + caption }
            if let project = model.sharedProject { form.open(from: project) }
            (model.sharedCaption, model.sharedProject) = (nil, nil)
            attachments += fit
        }
        if let left = model.shared {
            model.toast = .init(
                text: "One message has no room for \(left.count == 1 ? "1 more file" : "\(left.count) more files"). A new form opens for \(left.count == 1 ? "it" : "them") after this one.",
                isWarning: true)
        } else {
            carried.taken += model.sharedTaken
            model.sharedTaken = []
        }
    }

    /// Whether what was kept starts where it was to, in its project and team: opened from the same place,
    /// or, but with a page's words (`paged`), from one that names none.
    static func resumes(_ kept: [String?], in opened: [String?], paged: Bool) -> Bool {
        kept == opened || (!paged && opened.allSatisfy { $0 == nil })
    }

    /// The first message a page's `draft` opens it with: the draft, then what was typed before,
    /// unless that starts with it already.
    static func opening(_ draft: String?, kept: String) -> String {
        guard let draft else { return kept }
        if kept.hasPrefix(String(draft.reversed().drop(while: \.isWhitespace).reversed())) { return kept }
        return kept.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? draft : draft + kept
    }

    // MARK: Top bar

    /// What it starts, which its name's menu changes, between Cancel and Ephemeral.
    private var topBar: some View {
        ZStack {
            Menu {
                Picker("Type", selection: $kind) {
                    ForEach([NewAgentSheet.Kind.agent, .manager]) { Text($0.rawValue).tag($0) }
                    if groups {
                        VStack {
                            Text(NewAgentSheet.Kind.group.rawValue)
                            Text("Several agents in one chat")
                        }
                        .tag(NewAgentSheet.Kind.group)
                    }
                }
            } label: {
                HStack(spacing: 5) {
                    Text(grouping ? "New group" : managing ? "New manager" : "New agent").font(Quiet.Fonts.rowTitleUnread).foregroundStyle(Quiet.ink)
                    MenuChevron()
                }
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .accessibilityLabel("Type")
            .accessibilityValue(kind.rawValue)
            .accessibilityIdentifier("new-chat-kind")
            HStack(spacing: 4) {
                Button("Cancel") {
                    if !starting { carried.finishShares() }
                    dismiss()
                }
                .font(.body)
                .padding(.horizontal, 12)
                .frame(minHeight: 44)
                .accessibilityIdentifier("new-chat-cancel")
                Spacer(minLength: 8)
                if !grouping {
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
                }
            }
        }
        .padding(.leading, 4)
        .padding(.trailing, 10)
        .padding(.top, 4)
        // As a chat's title: larger, its name would run under Cancel and the flame.
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
    }

    /// A voice note waiting for a start that takes it.
    private func heldNote(_ note: OutgoingAttachment) -> some View {
        HStack(spacing: 6) {
            Image(systemName: "mic").font(.system(size: 13, weight: .medium)).foregroundStyle(Quiet.ink2).accessibilityHidden(true)
            Text("Voice note, \(ListenBar.time(TimeInterval(note.duration ?? 0)))").secondLine()
                .accessibilityIdentifier("new-chat-voice-note")
            Spacer(minLength: 8)
            Button {
                Haptics.select()
                self.note = nil
            } label: {
                Image(systemName: "xmark").font(.system(size: 13, weight: .semibold)).foregroundStyle(Quiet.muted)
                    .frame(width: 44, height: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Remove the voice note")
            .accessibilityIdentifier("new-chat-voice-note-remove")
        }
        .padding(.leading, 16)
        .padding(.trailing, 6)
        .transition(.opacity)
    }

    // MARK: Choices

    /// Project, computer, harness, login where there is a choice, model and effort: a line takes each that fits.
    /// A manager's team has a line of its own.
    private var choices: some View {
        VStack(alignment: .leading, spacing: 0) {
            FlowLayout(spacing: 16, lineSpacing: 0) {
                projectChoice
                if session != nil {
                    HostChoice(form: form) { pickingPlace = true }.accessibilityIdentifier("new-chat-place")
                }
                // As wide as the screen, so on a line of its own.
                RunNameField(form: $form).disabled(starting)
                ChoiceChip(
                    label: "Harness", value: model.harnessWords(form),
                    provider: form.shown.runs, id: "new-chat-provider"
                ) {
                    HarnessItems(form: $form)
                }
                .id(model.logos.generation)
                .task(id: model.harnesses) { model.logos.want(model.harnesses.launchable, dark: scheme == .dark) }
                if form.shown.logins.count > 1 {
                    LoginChoice(form: $form) { value, items in
                        ChoiceChip(label: "Login", value: value, id: "new-chat-login") { items }
                    }
                }
                if form.reading {
                    ForEach(["Model", "Effort"], id: \.self) { label in
                        ChoiceWords(chevron: true) { Text("\(label) …") }.readingChoice(label)
                    }
                }
                if !form.reading, let choices = form.choices { runs(choices, $form.agentPick) }
            }
            HeadlessChoice(form: $form).disabled(starting)
            if managing, let choices = form.choices {
                FlowLayout(spacing: 16, lineSpacing: 0) {
                    Text("Its team runs on").secondLine().frame(minHeight: choiceHeight).accessibilityHidden(true)
                    runs(choices, $form.teamPick, team: true)
                }
            }
        }
    }

    /// A model and an effort of `choices`, the agent's or its team's.
    @ViewBuilder
    private func runs(_ choices: LaunchChoices, _ pick: Binding<LaunchPick>, team: Bool = false) -> some View {
        let id = team ? "new-chat-team" : "new-chat"
        if let models = form.models(choices, team: team) {
            ChoiceChip(label: team ? "Team model" : "Model", value: models.value, id: "\(id)-model") {
                Picker("Model", selection: Binding { models.selected } set: { pick.wrappedValue.model = $0 }) {
                    ForEach(models.items, id: \.self) { Text($0.name).tag($0.id) }
                }
                Button {
                    typedModel.text = pick.wrappedValue.model.flatMap { choices.suggests($0) ? nil : $0 } ?? ""
                    typingTeam = team
                    typingModel = true
                } label: {
                    Label("Other…", systemImage: "keyboard")
                }
            }
        }
        if let efforts = form.efforts(team: team) {
            ChoiceChip(label: team ? "Team effort" : "Effort", value: efforts.value, id: "\(id)-effort") {
                Picker("Effort", selection: Binding { efforts.selected } set: { pick.wrappedValue.effort = $0 }) {
                    ForEach(efforts.items, id: \.self) { Text($0.name).tag($0.id) }
                }
            }
        }
    }

    @ViewBuilder
    private var projectChoice: some View {
        let label = ChoiceWords(chevron: true, ink: Quiet.ink) {
            if let session, let color = model.projectColor(session.name, group: session.group) {
                RoundedRectangle(cornerRadius: 2, style: .continuous).fill(Quiet.project(color)).frame(width: 9, height: 9).accessibilityHidden(true)
            }
            Text(session?.name ?? (model.projectsLoaded ? "Choose a project" : "Projects…"))
                .fontWeight(.medium).truncationMode(.middle)
        }
        let projects = form.known.projects
        Group {
            if projects.count > Self.menuProjects {
                Button { pickingProject = true } label: { label }.buttonStyle(.plain)
            } else {
                Menu {
                    ForEach(projects) { project in
                        let row = form.rows[project.id]
                        Button {
                            Haptics.select()
                            form.pick(project: project)
                        } label: {
                            if project.id == session?.id {
                                Label(project.name, systemImage: "checkmark")
                            } else {
                                Text(project.name)
                            }
                            Text(row?.noPick ?? row?.line ?? "")
                        }
                        .disabled(row?.noPick != nil)
                    }
                } label: {
                    label
                }
            }
        }
        .accessibilityLabel("Project")
        .accessibilityValue(session?.name ?? "None")
        .accessibilityIdentifier("new-chat-project")
    }

    // MARK: Notes

    /// Under the choices: what starting there brings about first or why it cannot, what the place refuses,
    /// and, with the projects never read, why not.
    @ViewBuilder
    private var notes: some View {
        if !model.projectsLoaded, let error = model.projectsError {
            HStack(spacing: 6) {
                line("Projects unavailable: \(error)", refused: true).lineLimit(2).accessibilityIdentifier("new-chat-places-error")
                if readingProjects {
                    ProgressView().frame(minWidth: 44, minHeight: 44)
                } else {
                    Button("Try again") {
                        Haptics.select()
                        readingProjects = true
                        Task {
                            await model.refreshProjects()
                            readingProjects = false
                        }
                    }
                    .font(Quiet.Fonts.chip)
                    .frame(minHeight: 44)
                    .accessibilityIdentifier("new-chat-places-retry")
                }
            }
            .transition(.opacity)
        } else if !form.shown.note.isEmpty {
            line(form.shown.note, refused: form.blocked).accessibilityIdentifier("new-chat-place-note")
        }
        if !form.shown.notes.isEmpty {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(form.shown.notes, id: \.self) { line($0) }
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("new-chat-placement")
        }
        if both {
            line("A voice note goes alone: clear the message, or remove the note.", refused: true)
                .accessibilityIdentifier("new-chat-both")
        }
    }

    private func line(_ text: String, refused: Bool = false) -> some View {
        Text(text)
            .font(Quiet.Fonts.meta)
            .foregroundStyle(refused ? Quiet.alarmInk : Quiet.ink2)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 2)
    }

    // MARK: Sending

    private func start() {
        guard !starting, !both else { return }
        // Said already where the place itself is why.
        failure = form.blocked ? nil : refusal
        guard refusal == nil else { return }
        starting = true
        let first = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let sent = attachments + (note.map { [$0] } ?? [])
        let launch = form.create
        let manager = managing
        let files = sent.filter(\.uploads)
        let (from, going, draft, typed) = (model.here(), model.forms.send(Draft.form), held, text)
        // Closed meanwhile, it says so in a toast and is back as it opens next.
        func refused(_ why: String?) {
            starting = false
            failure = why
            if let draft { model.forms.giveBack(draft, of: going, for: Draft.form) }
            if let why, !model.forms.stands(going) { model.toast = .init(text: why, isError: true) }
            model.forms.settle(going, taken: false)
            // Shared while it was being sent.
            if model.forms.takes(Draft.form) { takeShared() } else { model.openShared() }
        }
        work = Task {
            // Videos and large files go first, in pieces, while this screen shows how far.
            if !files.isEmpty {
                uploading = 0
                let failed = await model.upload(files) { uploading = $0 }
                uploading = nil
                if Task.isCancelled { return refused(nil) }
                if let failed { return refused(failed) }
            }
            // Vendetta answers at once with the new chat, which opens and shows the start.
            let ok = await model.startAgent(
                launch, manager: manager, task: manager ? first : "", prompt: manager ? "" : first, ephemeral: ephemeral,
                attachments: sent, inTeam: inTeam, from: from)
            if ok {
                starting = false
                model.forms.settle(going, taken: true)
                if model.newAgentDraft == typed { model.newAgentDraft = "" }
                // Vendetta holds what it was given now.
                model.cancelUploads(files.compactMap(\.upload))
                files.forEach { Staging.remove($0.file) }
                carried.finishShares()
                started()
                dismiss()
            } else {
                refused(model.toast.flatMap { $0.isError ? $0.text : nil })
            }
        }
    }

    /// Stops the upload before the agent starts; nothing was started.
    private func stopUploading() {
        work?.cancel()
        work = nil
        for id in attachments.compactMap(\.upload) { model.settleUpload(id, nil) }
    }

    /// To Master always shows for an agent while there is a Master, dimmed
    /// until there is something to send.
    @ViewBuilder
    private func toMasterButton(_ canSend: Bool) -> some View {
        if let master, !managing, inTeam == nil {
            Button {
                toMaster(master)
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "crown").font(.system(size: 13, weight: .semibold))
                    Text(NewAgentForm.words.toMaster).secondFont(.medium)
                }
                .lineLimit(1)
                .foregroundStyle(Quiet.ink2)
                .padding(.horizontal, 8)
                .frame(height: 44)
                .opacity(canSend ? 1 : 0.5)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!canSend || starting)
            .accessibilityLabel(NewAgentForm.words.toMasterSaid)
            .accessibilityIdentifier("send-to-master")
        }
    }

    private func toMaster(_ master: Topic) {
        model.send(text: text, topic: master.id, attachments: attachments + (note.map { [$0] } ?? []))
        model.forms.settle(model.forms.send(Draft.form), taken: true)
        model.newAgentDraft = ""
        carried.finishShares()
        dismiss()
        model.push(.topic(master.id))
    }
}

/// How tall a line of a new agent's choices is, a finger's reach with the lines beside it.
private let choiceHeight: CGFloat = 40

/// One of a new agent's choices: its words, quiet as the message box's settings line.
struct ChoiceWords<Words: View>: View {
    /// It opens a menu.
    var chevron: Bool
    var ink: Color = Quiet.ink2
    @ViewBuilder var words: Words

    var body: some View {
        HStack(spacing: 6) {
            words
            if chevron { MenuChevron() }
        }
        .lineLimit(1)
        .secondLine(ink)
        .frame(minHeight: choiceHeight)
        .contentShape(Rectangle())
    }
}

/// What marks words as a menu's.
struct MenuChevron: View {
    var body: some View {
        Image(systemName: "chevron.down").font(.system(size: 9, weight: .bold)).foregroundStyle(Quiet.muted).accessibilityHidden(true)
    }
}

/// One of a new agent's choices opening its picker.
struct ChoiceChip<Items: View>: View {
    var label: String
    var value: String
    /// A provider whose mark leads the value.
    var provider: String? = nil
    var id: String
    @ViewBuilder var items: Items

    var body: some View {
        Menu {
            items
        } label: {
            ChoiceWords(chevron: true) {
                if let provider { ProviderIcon(provider: provider, size: 14).accessibilityHidden(true) }
                Text(value)
            }
        }
        .accessibilityLabel(label)
        .accessibilityValue(value)
        .accessibilityIdentifier(id)
    }
}

/// The filled button that starts an agent, as tall as the discs beside it.
struct StartButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .secondFont(.semibold)
            .lineLimit(1)
            .fixedSize()
            .foregroundStyle(Color.onApp)
            .padding(.horizontal, 14)
            .frame(minHeight: 34)
            .background(Color.app, in: Capsule())
            .opacity(!enabled ? 0.45 : configuration.isPressed ? 0.7 : 1)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
    }
}

extension AppModel {
    /// The worker the app talks to, which its server calls `host`, by name; nil when nothing names it.
    var ownWorkerName: String? {
        guard let id = pairedWorker else { return nil }
        return knownWorkerNames[id]
    }

    /// The computer a new agent starts on, drawn as an agent's Host row draws it.
    func hostIcon(_ form: NewAgentForm) -> String {
        let own = pairedWorker
        let view = form.shown.place
        if view?.run != nil { return "server" }
        let worker = workers.first { view?.host == nil ? $0.id == own : $0.name == view?.host }
        // A sandbox's system says nothing of its computer's.
        let os = view?.sandbox == true ? nil : form.place?.os
        return worker.map { VendettaKit.workerIcon(os: $0.os ?? "", icon: $0.icon) }
            ?? os.flatMap { $0.isEmpty ? nil : VendettaKit.workerIcon(os: $0, icon: nil) } ?? "desktop"
    }

    /// The kind of run a place makes, was, or is, by whose mark it is drawn; `runs` are its project's.
    func runKind(_ view: PlaceView?, of runs: [WireRunKind]) -> WireRunKind? {
        if let kind = view?.run { return runs.first { $0.kind == kind } }
        return view?.host.flatMap { host in workers.first { $0.name == host }?.run }
    }

    /// A place as a list of them names it.
    func placeName(_ view: PlaceView) -> String {
        view.place == ProjectPlace.host ? ownWorkerName ?? view.name : view.name
    }
}

/// A computer's icon and name, then its sandbox's; a shared project's agent starts in its sharer's sandbox.
struct HostLabel: View {
    @Environment(AppModel.self) private var model
    var form: NewAgentForm

    var body: some View {
        let host = form.shown.host
        if form.project?.group != nil {
            Image(systemName: "shippingbox").font(.system(size: 12)).accessibilityHidden(true)
            Text(host.host)
        } else {
            WorkerGlyph(icon: model.hostIcon(form), run: model.runKind(form.shown.place, of: form.runs), size: 13).accessibilityHidden(true)
            Text(host.host).layoutPriority(1)
            if let box = host.sandbox {
                Image(systemName: "shippingbox").font(.system(size: 12)).accessibilityHidden(true)
                Text(box)
            }
        }
    }
}

/// The computer a new agent starts on, always in words: a menu's button where another can be picked,
/// else the words alone.
struct HostChoice: View {
    var form: NewAgentForm
    var open: () -> Void

    var body: some View {
        if form.picksPlace {
            Button {
                Haptics.select()
                open()
            } label: {
                ChoiceWords(chevron: true, ink: form.blocked ? Quiet.alarmInk : Quiet.ink2) { HostLabel(form: form) }
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Host")
            .accessibilityValue(form.shown.host.said)
        } else {
            ChoiceWords(chevron: false) { HostLabel(form: form) }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Host")
                .accessibilityValue(form.shown.host.said)
        }
    }
}

/// The name of the new run the place makes, and why one typed cannot be; nothing for any other place.
struct RunNameField: View {
    @Binding var form: NewAgentForm
    /// In a list, whose row is its box and whose `HostRow` says why a name cannot be.
    var row = false
    @FocusState private var focused: Bool

    var body: some View {
        if let run = form.shown.run {
            VStack(alignment: .leading, spacing: 4) {
                TextField(run.placeholder, text: $form.runName)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .keyboardType(.asciiCapable)
                    .submitLabel(.done)
                    .focused($focused)
                    .padding(.horizontal, row ? 0 : 12)
                    .frame(minHeight: 44)
                    // The room around the text writes too.
                    .contentShape(Rectangle())
                    .onTapGesture { focused = true }
                    .background(row ? .clear : Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
                    .accessibilityLabel(run.label)
                    .accessibilityHint(run.problem ?? "")
                    .accessibilityIdentifier("new-agent-run-name")
                if !row, let problem = run.problem {
                    Text(problem)
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.alarmInk)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("new-agent-run-problem")
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, row ? 0 : 4)
        }
    }
}

/// Regular or Headless, with one line under it saying what the chosen one means.
struct HeadlessChoice: View {
    @Binding var form: NewAgentForm

    var body: some View {
        if let choice = form.shown.headless {
            VStack(alignment: .leading, spacing: 4) {
                Picker("Terminal", selection: Binding(get: { choice.headless }, set: { form.pick(headless: $0) })) {
                    Text("Regular").tag(false)
                    Text("Headless").tag(true)
                }
                .pickerStyle(.segmented)
                .controlSize(.small)
                .fixedSize()
                .accessibilityIdentifier("new-agent-headless")
                Text(choice.note)
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("new-agent-headless-note")
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 6)
        }
    }
}

/// A long project list, searchable, for a new agent's project.
struct ProjectPickerSheet: View {
    @Environment(\.dismiss) private var dismiss
    var form: NewAgentForm
    var choose: (ProjectSession) -> Void
    @State private var query = ""
    /// The projects the query finds, found as either changes.
    @State private var search = ProjectSearch()

    var body: some View {
        NavigationStack {
            List {
                let found = search.found
                if found.isEmpty {
                    Text("No project matches “\(query.trimmingCharacters(in: .whitespaces))”.").foregroundStyle(Quiet.ink2)
                }
                ForEach(found) { project in
                    let row = form.rows[project.id]
                    let refused = row?.noPick
                    let chosen = project.id == form.project?.id
                    Button {
                        Haptics.select()
                        choose(project)
                        dismiss()
                    } label: {
                        HStack(spacing: 12) {
                            Image(systemName: "folder").foregroundStyle(refused == nil ? Quiet.ink2 : Quiet.faint).frame(width: Quiet.Metrics.icon)
                            VStack(alignment: .leading, spacing: 1) {
                                Text(project.name).font(Quiet.Fonts.rowTitle).foregroundStyle(refused == nil ? Quiet.ink : Quiet.muted).lineLimit(1)
                                Text(refused ?? row?.line ?? "").font(Quiet.Fonts.meta).foregroundStyle(refused == nil ? Quiet.ink2 : Quiet.muted)
                                    .lineLimit(refused == nil ? 1 : nil)
                            }
                            Spacer(minLength: 4)
                            if chosen {
                                Image(systemName: "checkmark").secondFont(.semibold).foregroundStyle(Quiet.ink)
                            }
                        }
                        .contentShape(Rectangle())
                    }
                    .disabled(refused != nil)
                    .accessibilityAddTraits(chosen ? .isSelected : [])
                    .accessibilityIdentifier("new-chat-project-\(project.id)")
                }
            }
            .quietForm()
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Projects")
            .onChange(of: query, initial: true) { search.query = query }
            .onChange(of: form.known.projects, initial: true) { search.projects = form.known.projects }
            .navigationTitle("Project")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}

/// A project's places, its default first, for a new agent to start on, with one picked that is gone.
struct PlacePickerSheet: View {
    @Environment(\.dismiss) private var dismiss
    var form: NewAgentForm
    var choose: (String) -> Void

    var body: some View {
        NavigationStack {
            List {
                let hosts = form.places.filter { !$0.sandbox }, sandboxes = form.places.filter(\.sandbox)
                let both = !hosts.isEmpty && !sandboxes.isEmpty
                // A record has a default to change.
                let foot = form.project?.record == nil ? nil : NewAgentForm.words.defaultPlace
                if !hosts.isEmpty {
                    Section {
                        ForEach(hosts, id: \.place) { row($0) }
                    } header: {
                        if both { ListLabel("Hosts") }
                    } footer: {
                        if !both, let foot { Text(foot) }
                    }
                }
                if !sandboxes.isEmpty {
                    Section {
                        ForEach(sandboxes, id: \.place) { row($0) }
                    } header: {
                        if both { ListLabel("Sandboxes").accessibilityIdentifier("new-chat-places-sandboxes") }
                    } footer: {
                        if let foot { Text(foot) }
                    }
                }
            }
            .quietForm()
            .navigationTitle("Start \(form.project?.name ?? "") on")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }

    private func row(_ option: PlaceView) -> some View {
        PlaceRow(
            view: option, runs: form.runs, isDefault: option.place == form.project?.defaultPlace, chosen: option.place == form.shown.place?.place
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
    @Environment(AppModel.self) private var model
    /// The place as its project words it (`ProjectSession.view`).
    var view: PlaceView
    /// The kinds of run its project's places make.
    var runs: [WireRunKind]
    var isDefault: Bool
    var chosen: Bool
    var pick: () -> Void

    var body: some View {
        let starts = view.starts
        Button {
            Haptics.select()
            pick()
        } label: {
            HStack(spacing: 12) {
                Group {
                    if !view.sandbox, let run = model.runKind(view, of: runs) {
                        RunMark(run: run, size: 16, grows: false).accessibilityHidden(true)
                    } else {
                        Image(systemName: ProjectPlace.symbol(view)).font(.system(size: 15, weight: .medium))
                    }
                }
                .foregroundStyle(starts ? Quiet.ink2 : Quiet.faint)
                .frame(width: Quiet.Metrics.icon)
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        // A long name truncates; the badge keeps its word whole.
                        Text(model.placeName(view)).font(Quiet.Fonts.rowTitle).foregroundStyle(starts ? Quiet.ink : Quiet.muted)
                            .lineLimit(1).truncationMode(.middle)
                        if isDefault {
                            Text("Default")
                                .font(Quiet.Fonts.chip)
                                .foregroundStyle(Quiet.muted)
                                .lineLimit(1)
                                .fixedSize()
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(Quiet.paper2, in: Capsule())
                                .layoutPriority(1)
                        }
                    }
                    if !view.detail.isEmpty {
                        Text(view.detail).font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2)
                    }
                    // A place that cannot take it says why quietly: nothing there to fix.
                    Text(view.status).font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 4)
                if chosen {
                    Image(systemName: "checkmark").secondFont(.semibold).foregroundStyle(Quiet.ink)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(PlaceRowStyle())
        .disabled(!starts && !chosen)
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }
}

/// The plain style without its dimming of a row that is off: the row grays its name itself, and why it is off stays readable.
private struct PlaceRowStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.opacity(configuration.isPressed ? 0.7 : 1)
    }
}

/// The computer a new agent starts on as a list row, and under it what starting
/// there brings about first or why it cannot; a tap opens the project's places
/// where it has several.
struct HostRow: View {
    var form: NewAgentForm
    var open: () -> Void

    var body: some View {
        // The keyboard can cover what is below the name's field.
        let problem = form.shown.run?.problem
        let note = problem ?? form.shown.note
        Button {
            Haptics.select()
            open()
        } label: {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 8) { HostLabel(form: form) }
                        .lineLimit(1)
                        .font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                    if !note.isEmpty {
                        Text(note)
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(form.blocked || problem != nil ? Quiet.alarmInk : Quiet.ink2)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 4)
                if form.picksPlace { RowChevron() }
            }
            .contentShape(Rectangle())
        }
        // Words alone, not a control that is off.
        .allowsHitTesting(form.picksPlace)
        .accessibilityElement(children: .ignore)
        .accessibilityAddTraits(form.picksPlace ? .isButton : .isStaticText)
        .accessibilityLabel("Host: \(form.shown.host.said)")
        .accessibilityValue(note)
        .accessibilityIdentifier("new-agent-place")
    }
}
