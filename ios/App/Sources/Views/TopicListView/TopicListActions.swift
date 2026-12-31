import PhotosUI
import SwiftUI
import VendettaKit

/// A chat's action chosen from a menu drawn elsewhere, as the board's own
/// long-press menu, for `ChatActions` to carry out the way its own menu does.
struct ChatActionRequest: Equatable {
    let id = UUID()
    var action: ChatAction
}

extension ChatAction {
    var symbol: String {
        switch self {
        case .open: "bubble.left"
        case .interrupt: "hand.raised"
        case .voiceNote: "mic"
        case .read: "envelope.open"
        case .pin: "pin"
        case .unpin: "pin.slash"
        case .mute: "bell.slash"
        case .unmute: "bell"
        case .teamUpdatesOn: "bell.badge"
        case .teamUpdatesOff: "bell.slash"
        case .snooze: "moon"
        case .unsnooze: "moon.zzz"
        case .settle: "checkmark.circle"
        case .unsettle: "arrow.uturn.backward.circle"
        case .keep: "bookmark"
        case .unkeep: "bookmark.slash"
        case .ephemeral: "flame"
        case .notEphemeral: "infinity"
        case .usage: "gauge.with.dots.needle.50percent"
        case .terminal: "apple.terminal"
        case .voiceMode: "waveform"
        case .rename: "pencil"
        case .move: "arrow.left.arrow.right"
        case .picture: "face.smiling"
        case .removeFromManager: "person.badge.minus"
        case .managers: "person.2.badge.gearshape"
        case .teamChoices: "slider.horizontal.3"
        case .stopManaging: "person.2.slash"
        case .retry: "arrow.clockwise"
        case .start: "play.circle"
        case .restart: RestartSymbol.name
        case .goHeadless: "cloud"
        case .goTerminal: "apple.terminal"
        case .pause: "pause.circle"
        case .stop: "stop.circle"
        case .delete: "trash"
        case .leaveGroup: "rectangle.portrait.and.arrow.right"
        case .takeBack: "arrow.uturn.backward"
        case .photos: "photo.on.rectangle"
        case .refresh: "arrow.clockwise"
        case .search: "magnifyingglass"
        case .agents: "person.3"
        case .newInTeam: "person.badge.plus"
        case .plugins: ""
        }
    }
}

/// A chat's actions wherever it is listed: swipe left to delete, stop, pin, or
/// record a voice note, right to mark read, and the same in its context menu.
/// As a `.menu`, the content is instead a button that opens the same actions;
/// as `.requests`, the content is left alone and carries out the actions
/// `request` names, chosen from a menu drawn elsewhere. `interrupt` puts
/// Interrupt first, where the agent's terminal shows. `stop` asks before stopping.
@MainActor
@Observable
final class ChatModalPresenter {
    enum Sheet: Identifiable {
        case managers(String)
        case picture(String)
        case record(topic: String, title: String)
        case team(String)
        case usage(String)

        var id: String {
            switch self {
            case .managers(let topic): "managers:\(topic)"
            case .picture(let topic): "picture:\(topic)"
            case .record(let topic, _): "record:\(topic)"
            case .team(let topic): "team:\(topic)"
            case .usage(let topic): "usage:\(topic)"
            }
        }
    }

    enum Dialog: Equatable {
        case delete(topic: String, title: String)
        case leave(topic: String, title: String)
        case dissolve(topic: String, title: String)
        case restart(RestartAsk)
    }

    var sheet: Sheet?
    var dialog: Dialog?
    var rename: (topic: String, title: String)?
}

private struct ChatModalPresenterKey: EnvironmentKey {
    static let defaultValue: ChatModalPresenter? = nil
}

extension EnvironmentValues {
    var chatModals: ChatModalPresenter? {
        get { self[ChatModalPresenterKey.self] }
        set { self[ChatModalPresenterKey.self] = newValue }
    }
}

/// Hosts one shared sheet, alert, and confirmation-dialog presenter for a whole screen
/// of chat rows so individual rows carry zero modal state or presentation modifiers.
struct ChatModalHost: ViewModifier {
    @Environment(AppModel.self) private var model
    @State private var presenter = ChatModalPresenter()

    private var confirmationTitle: String {
        switch presenter.dialog {
        case .delete(let topic, let title): AgentDeletion.question([.chat(topic, title: title)])
        case .leave(_, let title): "Leave \(title)?"
        case .dissolve(_, let title): "Stop managing \(title)'s team?"
        case .restart(let ask):
            restartQuestion(name: model.listing.displayName(ask.topic), headless: ask.headless, login: ask.login?.label)
        case nil: ""
        }
    }

    func body(content: Content) -> some View {
        content
            .environment(\.chatModals, presenter)
            .sheet(item: $presenter.sheet) { sheet in
                switch sheet {
                case .managers(let topic):
                    ManagersSheet(topic: topic).environment(model)
                case .picture(let topic):
                    ChatPictureSheet(topic: topic).environment(model)
                case .record(let topic, let title):
                    QuickVoiceNote(topic: topic, title: title)
                        .environment(model)
                        .presentationDetents([.height(250)])
                        .presentationDragIndicator(.visible)
                case .team(let topic):
                    TeamChoicesSheet(topic: topic).environment(model)
                case .usage(let topic):
                    ChatInfoSheet(topic: topic).environment(model)
                }
            }
            .confirmationDialog(
                confirmationTitle,
                isPresented: Binding(
                    get: { presenter.dialog != nil }, set: { if !$0 { presenter.dialog = nil } }),
                titleVisibility: .visible
            ) {
                switch presenter.dialog {
                case .delete(let topic, let title):
                    Button("Delete", role: .destructive) { Task { await model.delete([.chat(topic, title: title)]) } }
                case .leave(let topic, _):
                    Button("Leave", role: .destructive) { Task { await model.changeGroup(topic, .leave) } }
                case .dissolve(let topic, _):
                    Button("Stop managing", role: .destructive) { Task { await model.release([topic]) } }
                case .restart(let ask):
                    Button(
                        ask.headless == true ? "Go on headless" : ask.headless == false ? "Go on in a terminal" : "Restart",
                        role: .destructive
                    ) { Task { await model.restart(topic: ask.topic, force: true, headless: ask.headless, login: ask.login) } }
                case nil:
                    EmptyView()
                }
            } message: {
                switch presenter.dialog {
                case .delete(let topic, let title):
                    Text(model.deletionMessage([.chat(topic, title: title)]))
                case .leave: Text(GroupWords.kit.leaving)
                case .dissolve(_, let title):
                    Text("Its members keep running, each on its own. Vendetta tells \(title).")
                case .restart(let ask):
                    Text(ask.headless.map { forceSwitchPrompt(headless: $0) } ?? forceRestartPrompt())
                case nil:
                    EmptyView()
                }
            }
            .modifier(
                RenameAlert(
                    topic: presenter.rename?.topic ?? "",
                    title: presenter.rename?.title ?? "",
                    isPresented: Binding(get: { presenter.rename != nil }, set: { if !$0 { presenter.rename = nil } })))
    }
}

struct ChatActions: ViewModifier {
    enum Placement { case row, menu, requests }

    @Environment(AppModel.self) private var model
    @Environment(AudioPlayback.self) private var playback
    @Environment(\.chatModals) private var modals
    var topic: Topic
    var title: String
    var stop: (Topic) -> Void
    var placement = Placement.row
    /// With `.requests`, the action to carry out; it is cleared as it starts, so it never runs twice.
    var request: Binding<ChatActionRequest?>? = nil
    /// The manager the chat is drawn beneath: Remove from manager takes it out
    /// of that team alone. Elsewhere it leaves every team.
    var under: String? = nil
    @State private var moreOpen = false

    func body(content: Content) -> some View {
        Group {
            switch placement {
            case .row: row(content)
            case .menu: Menu { items } label: { content }
            case .requests: content
            }
        }
        .onChange(of: request?.wrappedValue?.id, initial: true) {
            guard let chosen = request?.wrappedValue else { return }
            request?.wrappedValue = nil
            perform(chosen.action)
        }
    }

    /// The chat's menu, swipes and Stop, worked out with its model; Stop counts there while stopping.
    private var menu: RowMenu { model.feed(topic.id).menu }

    private func row(_ content: Content) -> some View {
        let menu = menu
        return content
            // The kit's swipe actions, as the chat's model holds them.
            .swipeActions(edge: .leading) {
                ChatSwipes(items: menu.swipes[0], stopShown: menu.stop, perform: perform, stop: { stop(topic) }, more: { moreOpen = true })
            }
            .swipeActions(edge: .trailing) {
                ChatSwipes(items: menu.swipes[1], stopShown: menu.stop, perform: perform, stop: { stop(topic) }, more: { moreOpen = true })
            }
            // More on a swipe: what did not fit the row, as the row's own menu.
            .confirmationDialog(title, isPresented: $moreOpen, titleVisibility: .visible) { items }
            .contextMenu {
                items
            } preview: {
                ChatPreview(topic: topic.id).environment(model).environment(playback)
            }
    }

    /// The kit's menu, as the chat's model holds it.
    private var items: some View {
        let menu = menu
        return ChatMenuSections(
            topic: topic, sections: menu.sections(under: under), stopShown: menu.stop, under: under,
            row: placement == .row, perform: perform)
    }

    /// Carries out a chosen action; stopping and deleting ask first.
    private func perform(_ action: ChatAction) {
        switch action {
        case .open: model.push(.topic(topic.id))
        case .interrupt:
            guard topic.state == .running, !model.interrupting.contains(topic.id) else { return }
            Task { await model.interrupt(topic: topic.id) }
        case .voiceNote: modals?.sheet = .record(topic: topic.id, title: title)
        case .read: model.markRead(chats: [topic.id])
        case .pin, .unpin: Task { await model.setPinned(topic: topic.id, action == .pin) }
        case .mute, .unmute: Task { await model.setMuted(topic: topic.id, action == .mute) }
        case .teamUpdatesOn, .teamUpdatesOff: Task { await model.setTeamUpdates(topic: topic.id, action == .teamUpdatesOn) }
        case .keep, .unkeep: Task { await model.setKept(topic: topic.id, action == .keep) }
        case .ephemeral, .notEphemeral: Task { await model.setEphemeral(topic: topic.id, action == .ephemeral) }
        case .snooze: model.askSnooze(topic.id)
        case .unsnooze: Task { await model.setSnoozed(topic: topic.id, until: nil) }
        case .settle, .unsettle: Task { await model.setSettled(topic: topic.id, action == .settle) }
        case .terminal: model.inspect(topic: topic.id)
        case .usage: modals?.sheet = .usage(topic.id)
        case .voiceMode: model.startVoiceMode(topic: topic.id)
        case .rename: modals?.rename = (topic.id, title)
        case .picture: modals?.sheet = .picture(topic.id)
        case .removeFromManager:
            // Beneath one of its managers, that one's team; elsewhere, its only one's or every team.
            let from = chatLeaving(managers: topic.managers, under: under)
            Task { await model.release([topic.id], from: from) }
        case .managers: modals?.sheet = .managers(topic.id)
        case .teamChoices: modals?.sheet = .team(topic.id)
        case .stopManaging: modals?.dialog = .dissolve(topic: topic.id, title: title)
        case .retry: Task { await model.retryStart(topic: topic.id) }
        case .start:
            if let declared = topic.declared { Task { await model.startDeclared(declared) } }
        case .restart:
            Task {
                if await model.restart(topic: topic.id) { modals?.dialog = .restart(RestartAsk(topic: topic.id)) }
            }
        case .goHeadless:
            Task {
                if await model.restart(topic: topic.id, headless: true) {
                    modals?.dialog = .restart(RestartAsk(topic: topic.id, headless: true))
                }
            }
        case .goTerminal:
            Task {
                if await model.restart(topic: topic.id, headless: false) {
                    modals?.dialog = .restart(RestartAsk(topic: topic.id, headless: false))
                }
            }
        case .stop, .pause: stop(topic)
        case .delete: modals?.dialog = .delete(topic: topic.id, title: title)
        case .leaveGroup: modals?.dialog = .leave(topic: topic.id, title: title)
        case .takeBack: Task { await model.takeBackDeletion(topic: topic.id) }
        // Only in the open chat's bar.
        case .photos, .refresh, .search, .agents, .newInTeam, .plugins, .move: break
        }
    }
}

/// A row's swipe actions on one edge, as the chat's model holds them.
private struct ChatSwipes: View {
    var items: [ChatMenuItem]
    var stopShown: StopShown?
    var perform: (ChatAction) -> Void
    var stop: () -> Void
    var more: () -> Void

    /// What a phone's row fits: Delete, Stop and Pin, then More for the rest, so a full swipe still deletes.
    static let fits = 4

    var body: some View {
        let shown = items.count > Self.fits ? Array(items.prefix(Self.fits - 1)) : items
        ForEach(shown, id: \.action) { item in
            switch item.action {
            case .read:
                Button { perform(.read) } label: { Label(item.title, systemImage: "envelope.open") }.tint(Quiet.ready)
            case .delete:
                Button { perform(.delete) } label: { Label(item.title, systemImage: "trash") }.tint(Quiet.alarm)
            case .leaveGroup:
                Button { perform(.leaveGroup) } label: { Label(item.title, systemImage: item.action.symbol) }.tint(Quiet.alarm)
            case .stop, .pause:
                Button { stop() } label: {
                    if let stopShown, stopShown.phase != "stop" {
                        Label(stopShown.label, systemImage: stopShown.symbol)
                    } else {
                        Label(item.title, systemImage: item.action == .pause ? "pause.circle" : "stop.circle")
                    }
                }
                .tint(stopShown?.destructive == true ? Quiet.alarm : Quiet.muted)
                .disabled(stopShown?.acts == false)
            case .takeBack:
                Button { perform(.takeBack) } label: { Label(item.title, systemImage: item.action.symbol) }.tint(Quiet.muted)
                    .disabled(!item.enabled)
            case .pin, .unpin:
                Button { perform(item.action) } label: { Label(item.title, systemImage: item.action.symbol) }.tint(Quiet.muted)
            case .snooze, .unsnooze:
                Button { perform(item.action) } label: { Label(item.title, systemImage: item.action.symbol) }.tint(Quiet.muted)
            case .settle, .unsettle:
                Button { perform(item.action) } label: { Label(item.title, systemImage: item.action.symbol) }.tint(Quiet.muted)
            case .voiceNote:
                Button {
                    Haptics.select()
                    perform(.voiceNote)
                } label: {
                    Label(item.title, systemImage: "mic.fill")
                }
                .tint(Quiet.ready)
            default:
                EmptyView()
            }
        }
        if items.count > Self.fits {
            Button(action: more) { Label("More", systemImage: "ellipsis.circle") }
                .tint(Quiet.muted)
                .accessibilityIdentifier("swipe-more")
        }
    }
}

/// A chat's menu in sections with a rule between each, the plugins' items
/// before the last, as the chat's model holds it.
struct ChatMenuSections: View {
    @Environment(AppModel.self) private var model
    var topic: Topic
    var sections: [[ChatMenuItem]]
    var stopShown: StopShown?
    var under: String?
    /// On a chat row: a member's Open manager items after the first section.
    var row: Bool
    var perform: (ChatAction) -> Void

    var body: some View {
        let away = model.outOfReach(topic) != nil
        ForEach(Array(sections.enumerated()), id: \.offset) { index, section in
            if index > 0 { Divider() }
            if index == sections.count - 1 && !away {
                PluginMenuItems(topic: topic.id, live: topic.state != .exited, trailing: true)
            }
            ForEach(section, id: \.self) { item in
                if item.action == .stop || item.action == .pause, let stopShown, stopShown.phase != "stop" {
                    // Stopping counts, then Force stop, which asks first as Stop does.
                    Button(role: stopShown.destructive ? .destructive : nil) { perform(item.action) } label: {
                        Label(stopShown.label, systemImage: stopShown.symbol)
                    }
                    .disabled(!stopShown.acts)
                } else {
                    Button(role: item.destructive ? .destructive : nil) { perform(item.action) } label: {
                        Label(item.title, systemImage: item.action.symbol)
                    }
                    .disabled(!item.enabled)
                }
            }
            if index == 0 && row { ManagerMenuItems(topic: topic, under: under) }
        }
    }
}

/// Ticks `now` while a chat's agent is stopping, each time its Stop control's
/// label changes ("Stopping 0:07", then Force stop); idle otherwise.
struct StopTicker: ViewModifier {
    var stoppingMs: Int64?
    @Binding var now: Date

    func body(content: Content) -> some View {
        content.task(id: stoppingMs) {
            while !Task.isCancelled {
                now = Date()
                guard let wait = Spans.stop(stoppingMs, now: now).redrawInMs
                else { return }
                try? await Task.sleep(for: .milliseconds(max(wait, 20)))
            }
        }
    }
}

enum StopControlSymbol {
    /// The symbol beside Stop's label once stopped: a clock while stopping, then Force stop's.
    static func of(_ control: KitStopControl) -> String {
        control.phase == "stopping" ? "hourglass" : "xmark.octagon"
    }
}

/// Asks before stopping the chat `topic` holds, cleared as it closes: Stop
/// (Pause for a declared agent), or once its agent ran on after a Stop past the
/// kit's wait, Force stop, which ends that process.
struct StopConfirmation: ViewModifier {
    @Environment(AppModel.self) private var model
    @Binding var topic: Topic?

    func body(content: Content) -> some View {
        let force = topic.map { stopControl($0).phase == "force_stop" } ?? false
        content.confirmationDialog(
            force ? StopWording.forceTitle : "\(StopWording(topic).verb) \(topic.map { model.listing.displayName($0.id) } ?? "")?",
            isPresented: Binding(get: { topic != nil }, set: { if !$0 { topic = nil } }), titleVisibility: .visible
        ) {
            if let topic {
                if force {
                    Button(StopWording.forceButton, role: .destructive) { Task { await model.forceStop(topic: topic.id) } }
                } else {
                    Button(StopWording(topic).button, role: .destructive) { Task { await model.stop(topic: topic.id) } }
                }
            }
        } message: {
            Text(force ? StopWording.forceMessage : StopWording(topic).message)
        }
    }
}

enum RestartSymbol {
    static let name = "arrow.triangle.2.circlepath"
}

/// A restart, or a switch to headless, a terminal or another login, waiting for force confirmation.
struct RestartAsk: Equatable {
    var topic: String
    var headless: Bool? = nil
    var login: KitLoginEntry? = nil
}

/// Restarts the chat `topic`'s agent; a refusal as busy sets `asking`, for
/// `RestartConfirmation` to ask before forcing it.
@MainActor func requestRestart(
    _ topic: String, headless: Bool? = nil, login: KitLoginEntry? = nil, asking: Binding<RestartAsk?>, model: AppModel
) {
    Task {
        if await model.restart(topic: topic, headless: headless, login: login) {
            asking.wrappedValue = RestartAsk(topic: topic, headless: headless, login: login)
        }
    }
}

/// Asks before forcing a Restart the worker refused as busy (its agent works,
/// or a question or approval is open), cleared as it closes.
struct RestartConfirmation: ViewModifier {
    @Environment(AppModel.self) private var model
    @Binding var ask: RestartAsk?

    private var title: String {
        ask.map { restartQuestion(name: model.listing.displayName($0.topic), headless: $0.headless, login: $0.login?.label) } ?? ""
    }

    func body(content: Content) -> some View {
        content.confirmationDialog(
            title,
            isPresented: Binding(get: { ask != nil }, set: { if !$0 { ask = nil } }), titleVisibility: .visible
        ) {
            if let ask {
                Button(
                    ask.headless == true ? "Go on headless" : ask.headless == false ? "Go on in a terminal" : "Restart",
                    role: .destructive
                ) { Task { await model.restart(topic: ask.topic, force: true, headless: ask.headless, login: ask.login) } }
            }
        } message: {
            Text(ask?.headless.map { forceSwitchPrompt(headless: $0) } ?? forceRestartPrompt())
        }
    }
}

/// A chat whose agent runs an older build of its harness, in quiet text:
/// "Claude 2.1.330 · update available"; nothing while it runs the newest.
struct UpdateLine: View {
    @Environment(AppModel.self) private var model
    var topic: Topic
    var font: Font = Quiet.Fonts.meta

    var body: some View {
        if let text = model.updateLine(topic) {
            Text(text)
                .font(font)
                .foregroundStyle(Quiet.faint)
                .lineLimit(1)
                .accessibilityIdentifier("update-line-\(topic.id)")
                // The harness's name comes with the history.
                .task { if model.history.isEmpty { await model.refreshHistory() } }
        }
    }
}

/// Gives a chat a picture every app shows with it: an
/// emoji, or a photo's middle square.
struct ChatPictureSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let topic: String
    @State private var emoji = ""
    @State private var photo: PhotosPickerItem?
    @State private var saving = false

    /// Emoji to pick from by kind; the field takes any other.
    static let suggested: [(String, [String])] = [
        ("Smileys & people", [
            "😀", "😄", "😎", "🤓", "🧐", "🤔", "😴", "🤯", "🥳", "😇", "🤠", "🥷", "🧙", "🧑‍💻", "👩‍🔬", "👨‍🍳",
            "🧑‍🚀", "🕵️", "💂", "🦸", "🦹", "🧛", "🧜", "🧚", "👻", "💀", "👽", "🤖", "👾", "🎃", "😺", "🙈",
        ]),
        ("Animals & nature", [
            "🦊", "🐶", "🐱", "🐭", "🐹", "🐰", "🐻", "🐼", "🐨", "🐯", "🦁", "🐮", "🐷", "🐸", "🐵", "🐔",
            "🐧", "🐦", "🦉", "🦅", "🦆", "🐝", "🐛", "🦋", "🐌", "🐞", "🐢", "🐍", "🦎", "🐙", "🦑", "🦀",
            "🐬", "🐳", "🦈", "🐊", "🦒", "🐘", "🦔", "🦥", "🌵", "🌲", "🌴", "🌱", "🍀", "🍁", "🌸", "🌻",
            "🌙", "⭐️", "☀️", "🌈", "⚡️", "🔥", "❄️", "🌊",
        ]),
        ("Food", [
            "🍎", "🍊", "🍋", "🍌", "🍉", "🍇", "🍓", "🍒", "🥑", "🌶️", "🥕", "🌽", "🍞", "🧀", "🍕", "🍔",
            "🌮", "🍣", "🍜", "🍩", "🍪", "🎂", "🍫", "🍿", "☕️", "🍵", "🍺", "🍷",
        ]),
        ("Activities & travel", [
            "⚽️", "🏀", "🏈", "🎾", "🏓", "🎳", "♟️", "🎯", "🎮", "🎲", "🧩", "🎨", "🎸", "🎹", "🎧", "🎬",
            "🏋️", "🚴", "🏄", "🧗", "🚗", "🚕", "🚌", "🏎️", "🚲", "✈️", "🚀", "🛸", "🚢", "🚂", "🏠", "🏢",
            "🏰", "🗽", "🗻", "🏝️", "⛺️", "🌍",
        ]),
        ("Objects & tools", [
            "💡", "🔦", "🕯️", "💻", "🖥️", "⌨️", "🖱️", "📱", "📷", "🎥", "📺", "📻", "⏰", "⌛️", "🔋", "🔌",
            "🛠️", "🔧", "🔨", "⚙️", "🧰", "🧲", "🔬", "🔭", "🧪", "🧬", "💊", "🩺", "📚", "📖", "📝", "✏️",
            "📌", "📎", "📦", "📫", "🗂️", "📊", "📈", "🗓️", "💰", "💳", "🛒", "🎁", "🔑", "🔒", "🧹", "🧭",
        ]),
        ("Symbols", [
            "❤️", "🧡", "💛", "💚", "💙", "💜", "🖤", "🤍", "✨", "💫", "💥", "💬", "💭", "✅", "❌", "⚠️",
            "🚫", "♻️", "🔔", "🎵", "➕", "❓", "❗️", "💯", "🔴", "🟠", "🟡", "🟢", "🔵", "🟣", "⚫️", "🏁",
        ]),
    ]

    var body: some View {
        let info = model.listing.topics[topic]
        NavigationStack {
            Form {
                Section {
                    RowMark(symbol: info?.master == true ? "crown" : "person", picture: info?.picture, size: 96)
                    .frame(maxWidth: .infinity)
                    .listRowBackground(Color.clear)
                }
                Section {
                    PhotosPicker(selection: $photo, matching: .images) {
                        Label("Choose photo", systemImage: "photo")
                    }
                    // A picture Vendetta drew shows until the owner sets one; only theirs goes.
                    if info?.picture?.handSet == true {
                        Button(role: .destructive) { save() } label: { Label("Remove picture", systemImage: "trash") }
                    }
                }
                Section("Emoji") {
                    HStack {
                        TextField("Type any emoji", text: $emoji)
                            .submitLabel(.done)
                            .onSubmit { save(emoji: emoji) }
                            .accessibilityIdentifier("picture-emoji")
                        Button("Use") { save(emoji: emoji) }.disabled(emoji.isEmpty)
                    }
                }
                ForEach(Self.suggested, id: \.0) { kind, choices in
                    Section(kind) {
                        LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 4), count: 8), spacing: 10) {
                            ForEach(choices, id: \.self) { choice in
                                Button { save(emoji: choice) } label: { Text(choice).font(.title2) }
                                    .buttonStyle(.plain)
                            }
                        }
                        .padding(.vertical, 4)
                    }
                }
            }
            .disabled(saving)
            .overlay { if saving { ProgressView() } }
            .navigationTitle("Chat picture")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
            .onChange(of: emoji) { _, typed in
                // One emoji: the last one typed.
                let last = typed.last(where: \.isEmojiPicture).map(String.init) ?? ""
                if last != typed { emoji = last }
            }
            .onChange(of: photo) { _, item in
                guard let item else { return }
                photo = nil
                saving = true
                Task {
                    defer { saving = false }
                    do {
                        guard let data = try await item.loadTransferable(type: Data.self) else { throw MediaError.unreadable }
                        let square = try await Task.detached { try PhotoPreparation.picture(from: data) }.value
                        if await model.setPicture(topic: topic, image: square) { dismiss() }
                    } catch {
                        model.toast = .init(text: error.localizedDescription, isError: true)
                    }
                }
            }
        }
    }

    /// Sets the emoji, or with none removes the picture, closing once saved.
    private func save(emoji: String? = nil) {
        if let emoji, emoji.isEmpty { return }
        saving = true
        Task {
            defer { saving = false }
            if await model.setPicture(topic: topic, emoji: emoji) { dismiss() }
        }
    }
}

extension Character {
    /// Drawn as an emoji, not a letter or digit that also has an emoji form.
    var isEmojiPicture: Bool {
        guard let first = unicodeScalars.first else { return false }
        return first.properties.isEmojiPresentation || (first.properties.isEmoji && unicodeScalars.count > 1)
    }
}

/// Asks for an agent's new name, starting from its title. Every app shows the
/// name; saved empty, the agent's own title returns.
struct RenameAlert: ViewModifier {
    @Environment(AppModel.self) private var model
    var topic: String
    var title: String
    @Binding var isPresented: Bool
    @State private var name = ""

    func body(content: Content) -> some View {
        let group = model.feed(topic).topic?.groupChat != nil
        content.modifier(AsksWords(title: group ? "Rename group" : "Rename agent", form: "rename \(topic)", start: title, text: $name, isPresented: $isPresented) {
            TextField("Name", text: $name)
                .accessibilityIdentifier("rename-field")
            Button("Save") { Task { await model.rename(topic: topic, to: name) } }
                .disabled(group && name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(group ? "Every app shows this name." : "Every app shows this name. Leave it empty for the agent's own title.")
        })
    }
}
