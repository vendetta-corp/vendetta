import SwiftUI
import VendettaKit

/// New chat's Group, under its bar: its name, the agents picked for it with what the group calls each, and the list to
/// pick from.
struct NewGroupForm: View {
    @Environment(AppModel.self) private var model
    var created: () -> Void
    @State private var title = ""
    /// The chats picked, in order, with the name typed for each.
    @State private var agents: [Picked] = []
    @State private var query = ""
    @State private var busy = false
    @State private var failure: String?
    @State private var ids = GroupIds()
    @State private var stands = Stands()
    @State private var worked = WorkedOut<Asked, Bool>()

    struct Picked: Equatable, Identifiable {
        let topic: String
        var name: String?
        var id: String { topic }
        var typed: String { name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "" }
    }

    /// Whether the form is still open as its group's answer comes.
    private final class Stands { var open = true }

    private struct Asked: Equatable { var chats: Listing.Shown, topics: [String], harnesses: [WireHarness] }

    /// What the group calls it: as typed, else its chat's own title.
    private func name(_ agent: Picked) -> String { agent.typed.isEmpty ? model.listing.displayName(agent.topic) : agent.typed }
    private var suggested: String { agents.isEmpty ? "" : groupTitleOf(names: agents.map(name)) }

    /// One that can't join any more, such as a chat deleted meanwhile, holds the group up with its reason in the list.
    private var ready: Bool {
        !agents.isEmpty && worked(Asked(chats: model.listing.shown, topics: agents.map(\.topic), harnesses: model.harnesses)) { asked in
            let able = Set(model.state.groupJoins(nil, picked: asked.topics, harnesses: asked.harnesses).filter { $0.why == nil }.map(\.topic))
            return able.isSuperset(of: asked.topics)
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            List {
                Section(label: "Name") {
                    TextField(suggested.isEmpty ? "Named after its agents" : suggested, text: Self.oneLine($title), axis: .vertical)
                        .lineLimit(1...4)
                        .accessibilityLabel("Name")
                        .accessibilityIdentifier("new-group-name")
                }
                .quietFormRows()
                if !agents.isEmpty {
                    Section(label: "Agents of the group") { ForEach($agents) { agent in row(agent) } }.quietFormRows()
                }
                Section {
                    HStack(spacing: 8) {
                        Image(systemName: "magnifyingglass").foregroundStyle(Quiet.muted).accessibilityHidden(true)
                        TextField("Find an agent", text: $query).autocorrectionDisabled().submitLabel(.search)
                            .accessibilityIdentifier("new-group-find")
                    }
                    AgentPicker(group: nil, query: query, picked: agents.map(\.topic), pick: toggle)
                } header: {
                    Text(GroupWords.kit.adding).secondLine().textCase(nil).padding(.bottom, 4)
                }
                .quietFormRows()
            }
            .quietForm()
            .scrollDismissesKeyboard(.interactively)
            .disabled(busy)
            foot
        }
        .onAppear {
            stands.open = true
            #if DEBUG
            if agents.isEmpty, let picked = ProcessInfo.processInfo.environment["MUX_NEW_GROUP"] {
                agents = picked.split(separator: ",").map { Picked(topic: String($0)) }
            }
            #endif
        }
        .onDisappear { stands.open = false }
    }

    private var foot: some View {
        VStack(spacing: 0) {
            Hairline()
            HStack(alignment: .center, spacing: 12) {
                Text(failure ?? "").font(Quiet.Fonts.meta).foregroundStyle(Quiet.alarmInk)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityHidden(failure == nil)
                    .accessibilityIdentifier("new-group-error")
                Button(action: create) {
                    // As wide while it is made.
                    Text("Create").opacity(busy ? 0 : 1).overlay { if busy { ProgressView().tint(Color.onApp) } }
                }
                .buttonStyle(StartButtonStyle())
                .disabled(!ready || busy || !model.isOnline)
                .accessibilityLabel(busy ? "Creating" : "Create the group")
                .accessibilityIdentifier("new-group-create")
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 6)
        }
        .background(Quiet.paper)
    }

    /// A name that shows whole on several lines, and is one: Return and pasted line ends don't go in it.
    private static func oneLine(_ name: Binding<String>) -> Binding<String> {
        Binding { name.wrappedValue } set: { name.wrappedValue = $0.components(separatedBy: .newlines).joined(separator: " ") }
    }

    private func row(_ agent: Binding<Picked>) -> some View {
        let topic = agent.wrappedValue.topic
        let own = model.listing.displayName(topic)
        return HStack(spacing: 8) {
            if let chat = model.listing.topics[topic] {
                StateGlyph(state: model.headState(chat), size: Quiet.Metrics.icon)
                if let picture = chat.picture { TitlePicture(picture: picture, size: 20) }
            }
            TextField(own, text: Self.oneLine(Binding { agent.wrappedValue.name ?? own } set: { typed in
                agent.wrappedValue.name = typed
                failure = nil
            }), axis: .vertical)
            .lineLimit(1...4)
            .autocorrectionDisabled()
            .accessibilityLabel("What the group calls \(own)")
            .accessibilityIdentifier("new-group-calls-\(topic)")
            Button { toggle(topic) } label: {
                Image(systemName: "xmark").symbolSize(13, .semibold).foregroundStyle(Quiet.muted)
                    .frame(minWidth: 36, minHeight: 36).contentShape(Rectangle())
            }
            .buttonStyle(.borderless)
            .accessibilityLabel("Leave out \(own)")
            .accessibilityIdentifier("new-group-leave-\(topic)")
        }
    }

    private func toggle(_ topic: String) {
        failure = nil
        withAnimation(.quietMotion) {
            if agents.contains(where: { $0.topic == topic }) {
                agents.removeAll { $0.topic == topic }
            } else {
                agents.append(Picked(topic: topic))
            }
        }
    }

    private func create() {
        guard ready, !busy else { return }
        busy = true
        failure = nil
        let named = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let id = ids.id(title: title, agents: agents.map { ($0.topic, $0.typed) })
        let joining = agents.map { (topic: $0.topic, name: name($0)) }
        let title = named.isEmpty ? suggested : named
        Task {
            let why = await model.createGroup(id, title: title, agents: joining)
            busy = false
            if let why {
                // Closed meanwhile, it says so in a toast.
                if stands.open { failure = why } else { model.toast = .init(text: why, isError: true) }
            } else if stands.open {
                created()
            }
        }
    }
}
