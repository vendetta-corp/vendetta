import SwiftUI
import VendettaKit

/// The menu under the open chat's title as the kit lists it (`ChatAction.items(.bar, …)`),
/// in sections with a rule between each: SwiftUI builds it with the chat's
/// bar, and the kit is asked once per state (`ChatAction.items` keeps each).
struct ChatBarMenuItems: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    let stopNow: Date
    @Binding var photos: Bool
    @Binding var refreshes: Int
    @Binding var finds: Int
    @Binding var inspecting: AgentInfoPage?
    @Binding var mode: String
    @Binding var changes: Bool
    @Binding var renaming: Bool
    @Binding var choosingManagers: Bool
    @Binding var choosingTeam: Bool
    @Binding var addingToTeam: Bool
    @Binding var picturing: Bool
    @Binding var confirmStop: Bool
    @Binding var confirmForceStop: Bool
    @Binding var restartAsking: String?
    @Binding var confirmDelete: Bool

    var body: some View {
        let info = model.feed(topic).topic
        let chat = topic.map { info ?? Topic(id: $0, title: "", state: .unknown) }
        let pending: [ChatAction] = topic.map { topic in
            (model.interrupting.contains(topic) ? [.interrupt] : []) + (model.muting.contains(topic) ? [.mute] : [])
                + (model.teamUpdating.contains(topic) ? [.teamUpdatesOn] : [])
                + (model.keeping.contains(topic) ? [.keep] : []) + (model.restarting.contains(topic) ? [.restart] : [])
                + (model.takingBack.contains(topic) ? [.takeBack] : [])
        } ?? []
        let sections = ChatAction.items(
            .bar, for: chat, voiceMode: model.voiceModeOn, unread: topic.map { model.hasUnread(chats: [$0]) } ?? false,
            unreachable: model.outOfReach(info) != nil, hostAway: model.unreachableWorker(info) != nil, pinned: topic.map { model.pins.pinned(agent: $0) } ?? false,
            pending: pending)
        Picker("View", selection: $mode) {
            ForEach(ChatViewMode.allCases) { mode in
                Label(mode.label, systemImage: mode.symbol).tag(mode.rawValue)
            }
        }
        .pickerStyle(.inline)
        .accessibilityIdentifier("chat-view-mode")
        if topic != nil {
            Section {
                // The diff plugin's own item below reads "Changes".
                Button { changes = true } label: { Label("Edited files", systemImage: "plusminus") }
                    .accessibilityIdentifier("chat-changes")
            }
        }
        // The harness's build it runs, over the Restart that takes the new one.
        if let line = model.updateLine(info) { Text(line) }
        ForEach(Array(sections.enumerated()), id: \.offset) { index, section in
            if index > 0 { Divider() }
            ForEach(section, id: \.action) { item in
                self.item(item, info: info)
            }
        }
    }

    @ViewBuilder
    private func item(_ item: ChatMenuItem, info: Topic?) -> some View {
        let action = item.action
        switch action {
        case .plugins:
            if let topic { PluginMenuItems(topic: topic, live: (info?.state ?? .unknown) != .exited) }
        case .stop, .pause:
            let control = stopControl(info, now: stopNow)
            if control.phase == "stop" {
                Button(role: .destructive) { confirmStop = true } label: { Label(item.title, systemImage: action.symbol) }
                    .disabled(!item.enabled)
            } else {
                // Stopping counts, then Force stop, which asks first.
                Button(role: control.destructive ? .destructive : nil) { confirmForceStop = true } label: {
                    Label(control.label, systemImage: StopControlSymbol.of(control))
                }
                .disabled(control.action == nil)
                .accessibilityIdentifier("chat-force-stop")
            }
        default:
            Button(role: item.destructive ? .destructive : nil) { perform(action) } label: {
                // A menu item draws no badge: the update's Restart wears the title's "1".
                Label(item.title, systemImage: item.badge != nil ? "1.circle.fill" : action.symbol)
            }
            .disabled(!item.enabled)
            .accessibilityIdentifier(Self.identifier(action))
        }
    }

    private static func identifier(_ action: ChatAction) -> String {
        switch action {
        case .pin: "chat-pin"
        case .unpin: "chat-unpin"
        case .mute: "chat-mute"
        case .unmute: "chat-unmute"
        case .read: "chat-read"
        case .keep: "chat-keep"
        case .unkeep: "chat-unkeep"
        case .ephemeral: "chat-ephemeral"
        case .notEphemeral: "chat-not-ephemeral"
        case .managers: "chat-managers"
        case .teamChoices: "chat-team-choices"
        case .newInTeam: "chat-new-in-team"
        case .start: "chat-start-declared"
        case .restart: "chat-restart"
        default: "chat-\(action.rawValue)"
        }
    }

    private func perform(_ action: ChatAction) {
        switch action {
        case .voiceMode: model.startVoiceMode(topic: topic)
        case .photos: photos = true
        case .refresh: refreshes += 1
        case .search: finds += 1
        case .usage: inspecting = .usage
        case .agents: model.send(text: "/agents", topic: nil)
        case .rename: renaming = true
        case .managers: choosingManagers = true
        case .teamChoices: choosingTeam = true
        case .newInTeam: addingToTeam = true
        case .picture: picturing = true
        case .delete: confirmDelete = true
        default: break
        }
        guard let topic else { return }
        switch action {
        case .interrupt: Task { await model.interrupt(topic: topic) }
        case .terminal: model.inspect(topic: topic)
        case .pin, .unpin: Task { await model.setPinned(topic: topic, action == .pin) }
        case .mute, .unmute: Task { await model.setMuted(topic: topic, action == .mute) }
        case .read: model.markRead(chats: [topic])
        case .snooze: model.askSnooze(topic)
        case .unsnooze: Task { await model.setSnoozed(topic: topic, until: nil) }
        case .settle, .unsettle: Task { await model.setSettled(topic: topic, action == .settle) }
        case .teamUpdatesOn, .teamUpdatesOff: Task { await model.setTeamUpdates(topic: topic, action == .teamUpdatesOn) }
        case .keep, .unkeep: Task { await model.setKept(topic: topic, action == .keep) }
        case .ephemeral, .notEphemeral: Task { await model.setEphemeral(topic: topic, action == .ephemeral) }
        case .start:
            if let declared = model.feed(topic).topic?.declared {
                Task { await model.startDeclared(declared) }
            }
        case .takeBack: Task { await model.takeBackDeletion(topic: topic) }
        case .restart: requestRestart(topic, asking: $restartAsking, model: model)
        default: break
        }
    }
}
