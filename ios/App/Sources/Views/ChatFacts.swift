import SwiftUI
import VendettaKit

/// What a chat's agent records about its model, effort and context window, read
/// as its `Moment` changes and, while no model is known, as its `Progress` does:
/// the composer's chips and context ring read it, never the chat's rows.
@MainActor
@Observable
final class ChatFacts {
    private(set) var info: AgentInfo?
    private var reading: Task<Void, Never>?
    private var readingTopic: String?
    private var shownTopic: String?
    /// Asked again while the read was out, whose answer may be older than what asked.
    private var again = false
    /// The chat moved on while the read was out: once more only if no model came.
    private var movedOn = false
    /// The harness records none of this: progress asks no more.
    private var unsupported = false

    /// When to read: as the chat opens, its agent's start finishes, the agent is bound to the chat,
    /// its turns begin and end, the server says its model or effort changed, and back online: a read
    /// the connection took with it is never sent again.
    struct Moment: Equatable {
        var topic: String?
        var conversation: String?
        var starting: Bool
        var running: Bool
        var choiceMs: Int64?
        var online: Bool

        init(topic: String?, info: Topic?, running: Bool, online: Bool = true) {
            self.topic = topic
            conversation = info?.conversation
            starting = info?.starting == true
            self.running = running
            choiceMs = info?.choiceMs
            self.online = online
        }
    }

    /// What a new agent does before it records its model, which it may only once it answers.
    struct Progress: Equatable {
        var message: String?
        var tool: ToolCall?

        /// Off the feed, which keeps the tools apart from its topic.
        @MainActor init(_ feed: ChatFeed?) {
            message = feed?.messages.last?.id
            tool = feed?.tools.last
        }
    }

    func progressed(_ model: AppModel, topic: String?) {
        guard modelName == nil, !unsupported else { return }
        if reading != nil, readingTopic == topic {
            movedOn = true
        } else {
            read(model, topic: topic)
        }
    }

    /// The model's short name, `Opus 5.5`.
    var modelName: String? { info?.model?.name ?? info?.model?.id }
    var effort: String? { info?.model?.effort }
    /// The share of the context window in use, 0...1.
    var context: Double? { info?.context?.fraction }
    /// Whether the harness may say it: one that counts tokens and names no window doesn't. After a
    /// compaction it has no count yet.
    private var tells: Bool { !unsupported && (info?.context?.used == nil || context != nil) }

    /// How often a turn on screen is read again.
    static var rereadNanoseconds: UInt64 = 30_000_000_000

    /// Reads again while a turn runs on screen, until its task ends.
    func follow(_ model: AppModel, topic: String?) async {
        while !Task.isCancelled {
            try? await Task.sleep(nanoseconds: Self.rereadNanoseconds)
            guard !Task.isCancelled else { return }
            if tells, UIApplication.shared.applicationState != .background { read(model, topic: topic) }
        }
    }

    /// Reads the figures unless this chat's read is out; a read of another chat is dropped. A failed
    /// read keeps what was known; another chat's figures never stand for this one.
    func read(_ model: AppModel, topic: String?) {
        guard let topic else { return }
        if reading != nil, readingTopic == topic {
            again = true
            return
        }
        again = false
        movedOn = false
        reading?.cancel()
        if readingTopic != topic { unsupported = false }
        if shownTopic != topic { info = nil }
        readingTopic = topic
        reading = Task {
            let result = await model.agentInfo(topic: topic)
            guard !Task.isCancelled, readingTopic == topic else { return }
            if case .success(let value) = result {
                unsupported = value.supported == false
                if !unsupported {
                    info = value
                    shownTopic = topic
                }
            }
            reading = nil
            if again || movedOn && modelName == nil && !unsupported { read(model, topic: topic) }
        }
    }
}

/// What the agent runs with, in the message box, and how full its context is: "Opus 5.6 · high · 42%",
/// the permission mode before the figure where it fits. A tap opens its info sheet, where they change.
struct ComposerSettings: View {
    let facts: ChatFacts
    /// The agent's permission mode as its harness names it.
    var mode: String?
    var open: () -> Void

    /// The permission mode in words, from the kit: the default one reads as nothing. Each name crosses
    /// once, so drawing never calls the kit.
    @MainActor private static var worded: [String: String?] = [:]

    @MainActor static func words(_ mode: String?) -> String? {
        guard let mode, !mode.isEmpty else { return nil }
        if let known = worded[mode] { return known }
        let label = permissionModeLabel(mode: mode)
        worded[mode] = .some(label)
        return label
    }

    /// How full a context is, as it shows and as VoiceOver says it, from the kit: asked once a percent.
    struct Context: Equatable {
        let figure: String
        let label: String
        let band: UsageBand
    }

    @MainActor private static var contexts: [Int: Context] = [:]

    @MainActor static func context(_ used: Double?) -> Context? {
        guard let used else { return nil }
        let percent = max(0, UsageBand.percent(used))
        if let known = contexts[percent] { return known }
        let context = Context(
            figure: contextFigure(percent: UInt32(percent)), label: contextLabel(percent: UInt32(percent)), band: UsageBand(used))
        contexts[percent] = context
        return context
    }

    /// What it shows, widest first: the figure stays, the permission mode goes first, then the effort.
    static func fits(name: String, effort: String?, mode: String?) -> [String] {
        let all = [[name, effort, mode], [name, effort], [name]].map { $0.compactMap { $0 }.joined(separator: " · ") }
        return all.enumerated().filter { $0.offset == 0 || all[$0.offset - 1] != $0.element }.map(\.element)
    }

    var body: some View {
        if let name = facts.modelName {
            let context = Self.context(facts.context)
            let fits = Self.fits(name: name, effort: facts.effort, mode: Self.words(mode))
            Button {
                Haptics.select()
                open()
            } label: {
                ViewThatFits(in: .horizontal) {
                    ForEach(fits, id: \.self) { line($0, context).fixedSize() }
                    line(name, context)
                }
                .font(.footnote)
                .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel([fits[0], context?.label].compactMap { $0 }.joined(separator: ", "))
            .accessibilityAddTraits(.isButton)
            .accessibilityHint("Opens the agent's info, where they change")
            .accessibilityIdentifier("composer-settings")
        }
    }

    private func line(_ settings: String, _ context: Context?) -> some View {
        HStack(spacing: 0) {
            Text(settings).foregroundStyle(Quiet.ink2).lineLimit(1)
            if let context {
                // Whole: the name before it gives way.
                (Text(" · ").foregroundColor(Quiet.ink2) + Text(context.figure).foregroundColor(Self.ink(context.band)))
                    .monospacedDigit().fixedSize()
            }
        }
    }

    private static func ink(_ band: UsageBand) -> Color {
        switch band {
        case .red: Quiet.alarmInk
        case .amber: Quiet.askInk
        case .calm: Quiet.muted
        }
    }
}
