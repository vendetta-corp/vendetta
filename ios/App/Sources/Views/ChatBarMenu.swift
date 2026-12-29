import SwiftUI
import UIKit
import VendettaKit

/// The menu under the open chat's title: the whole title, however long, with what is known of what its agent
/// is for, then the kit's list (`ChatAction.items(.bar, …)`), in sections with a rule between each.
@MainActor
struct ChatBarMenu {
    let model: AppModel
    let topic: String?
    let title: String
    @Binding var photos: Bool
    @Binding var refreshes: Int
    @Binding var finds: Int
    @Binding var inspecting: AgentInfoPage?
    @Binding var mode: String
    @Binding var changes: Bool
    @Binding var renaming: Bool
    @Binding var moving: Bool
    @Binding var choosingManagers: Bool
    @Binding var choosingTeam: Bool
    @Binding var addingToTeam: Bool
    @Binding var picturing: Bool
    @Binding var confirmStop: Bool
    @Binding var confirmForceStop: Bool
    @Binding var restartAsking: RestartAsk?
    @Binding var confirmDelete: Bool

    /// What it holds as it opens.
    func items() -> [UIMenuElement] {
        let feed = model.feed(topic)
        let info = feed.topic
        let chat = topic.map { info ?? Topic(id: $0, title: "", state: .unknown) }
        let pending: [ChatAction] = topic.map { topic in
            (model.interrupting.contains(topic) ? [.interrupt] : []) + (model.muting.contains(topic) ? [.mute] : [])
                + (model.teamUpdating.contains(topic) ? [.teamUpdatesOn] : [])
                + (model.keeping.contains(topic) ? [.keep] : []) + (model.restarting.contains(topic) ? [.restart] : [])
                + (model.takingBack.contains(topic) ? [.takeBack] : [])
        } ?? []
        let canMove = topic.map { !model.movingChats.keys.contains($0) } == true
            && !model.moveUnsupported
            && ChatMove.harnessMoves(provider: info?.provider, harnesses: model.harnesses)
            && !ChatMove.targets(workers: model.workers, topicWorkerId: info?.worker?.id, selfWorker: model.pairedWorker).isEmpty
        let sections = ChatAction.items(
            .bar, for: chat, voiceMode: model.voiceModeOn, unread: topic.map { model.hasUnread(chats: [$0]) } ?? false,
            unreachable: model.outOfReach(info) != nil, hostAway: model.unreachableWorker(info) != nil, pinned: topic.map { model.pins.pinned(agent: $0) } ?? false,
            pending: pending, canMove: canMove,
            harnessHeadless: info?.headless == true || (info?.provider.flatMap { model.launchOptions?.canHeadless(on: info?.worker?.name, own: model.ownWorkerName, provider: $0) } ?? false),
            restartHeadless: model.listing.restartHeadless)
        var head = [UIAction("Copy title", symbol: "doc.on.doc") { UIPasteboard.general.string = title }]
        if info != nil { head.insert(UIAction("Details", symbol: "info.circle") { inspecting = .agent }, at: 0) }
        var menu = [
            section(head, title: ([title] + [Self.line(feed, model)].compactMap { $0 }).joined(separator: "\n")),
            section(ChatViewMode.allCases.map { each in
                UIAction(each.label, symbol: each.symbol, on: each.rawValue == mode) { mode = each.rawValue }
            }),
        ]
        if topic != nil {
            // The diff plugin's own item below reads "Changes".
            menu.append(section([UIAction("Edited files", symbol: "plusminus", id: "chat-changes") { changes = true }]))
        }
        // The harness's build it runs, over the Restart that takes the new one.
        if let line = model.updateLine(info) { menu.append(section([UIAction(title: line, attributes: .disabled) { _ in }])) }
        for actions in sections {
            // A plugin's items are a section of their own among the others.
            for part in actions.split(whereSeparator: { $0.action == .plugins }) { menu.append(section(part.map { item($0, info: info) })) }
            if actions.contains(where: { $0.action == .plugins }) { menu.append(section(plugins(live: (info?.state ?? .unknown) != .exited))) }
        }
        return menu
    }

    private func section(_ items: [UIMenuElement], title: String = "") -> UIMenu {
        UIMenu(title: title, options: .displayInline, children: items)
    }

    static func line(_ feed: ChatFeed, _ model: AppModel) -> String? {
        let project = feed.topic.flatMap { $0.group == nil ? nil : model.listing.projectName($0) }
        let words = [project, feed.place.first { $0.kind == .manager }?.text].compactMap { $0 }
        return words.isEmpty ? nil : words.joined(separator: " · ")
    }

    private func plugins(live: Bool) -> [UIMenuElement] {
        guard let topic else { return [] }
        return model.uiSlot("chat_menu").filter { $0.shows(live: live) }.map { item in
            if let away = item.away {
                return UIAction(
                    title: item.label, subtitle: away, image: UIImage(systemName: UiSymbol.system(item.symbol)),
                    identifier: UIAction.Identifier("chat-menu-\(item.name)"), attributes: .disabled
                ) { _ in }
            }
            return UIAction(item.label, symbol: UiSymbol.system(item.symbol), id: "chat-menu-\(item.name)") {
                model.run(item, context: ["topic": .string(topic)])
            }
        }
    }

    private func item(_ item: ChatMenuItem, info: Topic?) -> UIMenuElement {
        let action = item.action
        if action == .stop || action == .pause {
            let control = stopControl(info, now: Date())
            if control.phase == "stop" {
                return UIAction(item.title, symbol: action.symbol, attributes: item.enabled ? .destructive : [.destructive, .disabled]) { confirmStop = true }
            }
            // Stopping counts, then Force stop, which asks first.
            var attributes: UIMenuElement.Attributes = control.destructive ? .destructive : []
            if control.action == nil { attributes.insert(.disabled) }
            return UIAction(control.label, symbol: StopControlSymbol.of(control), id: "chat-force-stop", attributes: attributes) { confirmForceStop = true }
        }
        var attributes: UIMenuElement.Attributes = item.destructive ? .destructive : []
        if !item.enabled { attributes.insert(.disabled) }
        // A menu item draws no badge: the update's Restart wears the title's "1".
        return UIAction(item.title, symbol: item.badge != nil ? "1.circle.fill" : action.symbol, id: Self.identifier(action), attributes: attributes) {
            perform(action)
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
        case .goHeadless: "chat-go-headless"
        case .goTerminal: "chat-go-terminal"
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
        case .move: moving = true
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
        case .goHeadless: requestRestart(topic, headless: true, asking: $restartAsking, model: model)
        case .goTerminal: requestRestart(topic, headless: false, asking: $restartAsking, model: model)
        default: break
        }
    }
}

/// A menu over what is drawn beneath it, its items worked out as it opens. While open it stays as it is, whatever
/// changes meanwhile: SwiftUI's own `Menu` is built anew with each change of what it reads, and starts over at its top.
struct MenuAsOpened: UIViewRepresentable {
    let label: String
    let hint: String
    let identifier: String
    var value: String? = nil
    /// The items from the top down, wherever the menu opens.
    var fixed = false
    /// Opens it for what is drawn beneath, which VoiceOver reads in its place.
    var opener: Opener? = nil
    let items: () -> [UIMenuElement]

    final class Items {
        var make: () -> [UIMenuElement] = { [] }
    }

    @MainActor
    final class Opener {
        weak var button: UIButton?
    }

    /// Opens the menu for VoiceOver; before iOS 17.4 its touch reaches the button by itself.
    struct Opens: ViewModifier {
        let opener: Opener

        func body(content: Content) -> some View {
            if #available(iOS 17.4, *) {
                content.accessibilityAction { opener.button?.performPrimaryAction() }
            } else {
                content
            }
        }
    }

    func makeCoordinator() -> Items { Items() }

    func makeUIView(context: Context) -> UIButton {
        let button = UIButton(type: .custom)
        let items = context.coordinator
        button.menu = UIMenu(children: [UIDeferredMenuElement.uncached { done in done(items.make()) }])
        button.showsMenuAsPrimaryAction = true
        if fixed { button.preferredMenuElementOrder = .fixed }
        if let opener {
            opener.button = button
            button.isAccessibilityElement = false
        }
        return button
    }

    func updateUIView(_ button: UIButton, context: Context) {
        context.coordinator.make = items
        button.accessibilityLabel = label
        button.accessibilityHint = hint
        button.accessibilityValue = value
        button.isEnabled = context.environment.isEnabled
        button.accessibilityIdentifier = identifier
    }
}

extension UIAction {
    /// An action with its symbol, as a UI test finds it.
    convenience init(_ title: String, symbol: String, id: String? = nil, attributes: UIMenuElement.Attributes = [], on: Bool = false, run: @escaping () -> Void) {
        self.init(title: title, image: UIImage(systemName: symbol), attributes: attributes, state: on ? .on : .off) { _ in run() }
        accessibilityIdentifier = id
    }
}
