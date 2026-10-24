import MuxscopeKit
import SwiftUI

struct TopicListView: View {
    @Environment(AppModel.self) private var model
    @State private var query = ""
    @State private var collapsed: Set<String> = []

    var body: some View {
        let state = model.state
        let tree = state.tree(filter: query)
        List {
            if query.count >= 2 {
                let hits = state.search(query)
                if !hits.isEmpty {
                    Section("Messages") {
                        ForEach(hits) { hit in
                            NavigationLink(value: Route.topic(hit.topic)) {
                                SearchHitRow(hit: hit, query: query)
                            }
                        }
                    }
                }
            }
            Section {
                if let master = tree.master {
                    NavigationLink(value: Route.topic(master.id)) {
                        TopicRow(topic: master, title: "Master", icon: "crown.fill")
                    }
                    .accessibilityIdentifier("topic-master")
                }
                if query.isEmpty || "muxscope".contains(query.lowercased()) {
                    NavigationLink(value: Route.topic(nil)) {
                        RootRow()
                    }
                    .accessibilityIdentifier("topic-root")
                }
            }
            ForEach(tree.sections) { section in
                Section(isExpanded: expansion(section.id)) {
                    ForEach(section.topics) { topic in
                        NavigationLink(value: Route.topic(topic.id)) {
                            TopicRow(topic: topic, title: topic.title(in: section.title))
                        }
                        .accessibilityIdentifier("topic-\(topic.id)")
                        .swipeActions(edge: .leading) {
                            if state.unread(topic.id) > 0 {
                                Button {
                                    model.markRead(topic.id)
                                } label: {
                                    Label("Read", systemImage: "envelope.open")
                                }
                                .tint(.blue)
                            }
                        }
                        .contextMenu { QuickActions(topic: topic.id, state: topic.state) }
                    }
                } header: {
                    ProjectHeader(section: section, state: state)
                }
            }
            if tree.master == nil && tree.sections.isEmpty && query.isEmpty {
                ContentUnavailableView(
                    "No agents yet", systemImage: "terminal",
                    description: Text("Agents appear here when Muxscope sees them."))
                    .listRowBackground(Color.clear)
            }
        }
        .listStyle(.sidebar)
        .searchable(text: $query, prompt: "Agents and messages")
        .navigationTitle("Muxscope")
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                NavigationLink(value: Route.settings) {
                    Image(systemName: "gearshape")
                }
                .accessibilityLabel("Settings")
            }
            if state.personalHub {
                ToolbarItem(placement: .topBarTrailing) {
                    NavigationLink(value: Route.tasks) {
                        Image(systemName: "checklist")
                    }
                    .accessibilityLabel("Tasks")
                    .accessibilityIdentifier("tasks")
                }
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) { ConnectionBanner() }
        .refreshable { model.reconnectNow() }
        .animation(.snappy, value: tree)
    }

    private func expansion(_ id: String) -> Binding<Bool> {
        Binding(
            get: { !collapsed.contains(id) },
            set: { expanded in
                if expanded { collapsed.remove(id) } else { collapsed.insert(id) }
            })
    }
}

struct ProjectHeader: View {
    var section: TreeSection
    var state: ChatState

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "folder.fill")
                .foregroundStyle(.secondary)
            Text(section.title)
            Spacer()
            let attention = section.topics.filter(\.state.needsAttention).count
            if attention > 0 {
                Text("\(attention)")
                    .font(.caption2.bold())
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(Color.orange.opacity(0.2), in: Capsule())
                    .foregroundStyle(.orange)
                    .accessibilityLabel("\(attention) need attention")
            }
        }
        .accessibilityIdentifier("project-\(section.title)")
    }
}

struct TopicRow: View {
    @Environment(AppModel.self) private var model
    var topic: Topic
    var title: String
    var icon: String?

    var body: some View {
        let latest = model.state.latest(topic.id)
        let unread = model.state.unread(topic.id)
        HStack(spacing: 12) {
            StateBadge(state: topic.state, icon: icon)
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline) {
                    Text(title)
                        .font(.body.weight(unread > 0 ? .semibold : .regular))
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    if let latest {
                        Text(latest.date, format: .relative(presentation: .numeric, unitsStyle: .narrow))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                HStack {
                    Text(subtitle(latest))
                        .font(.subheadline)
                        .foregroundStyle(topic.state.needsAttention ? AnyShapeStyle(topic.state.color) : AnyShapeStyle(.secondary))
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    UnreadBadge(count: unread)
                }
            }
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
        .accessibilityValue("\(topic.state.label)\(unread > 0 ? ", \(unread) unread" : "")")
    }

    func subtitle(_ latest: Message?) -> String {
        if topic.state.needsAttention { return topic.state.label }
        return latest?.preview ?? topic.state.label
    }
}

struct RootRow: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let unread = model.state.unread(nil)
        HStack(spacing: 12) {
            ZStack {
                Circle().fill(Color.accentColor.opacity(0.15))
                Image(systemName: "terminal.fill").foregroundStyle(.tint)
            }
            .frame(width: 34, height: 34)
            VStack(alignment: .leading, spacing: 2) {
                Text("Muxscope").font(.body)
                Text(model.state.latest(nil)?.preview ?? "Commands and notices")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer()
            UnreadBadge(count: unread)
        }
    }
}

struct UnreadBadge: View {
    var count: Int

    var body: some View {
        if count > 0 {
            Text(count > 99 ? "99+" : "\(count)")
                .font(.caption2.bold().monospacedDigit())
                .foregroundStyle(.white)
                .padding(.horizontal, 7)
                .padding(.vertical, 3)
                .background(Color.accentColor, in: Capsule())
                .contentTransition(.numericText())
                .accessibilityLabel("\(count) unread")
        }
    }
}

struct StateBadge: View {
    var state: AgentState
    var icon: String?
    var size: CGFloat = 34

    var body: some View {
        ZStack {
            Circle().fill(state.color.opacity(0.16))
            Image(systemName: icon ?? state.symbol)
                .font(.system(size: size * 0.45, weight: .semibold))
                .foregroundStyle(state.color)
                .symbolEffect(.pulse, options: .repeating, isActive: state == .running || state == .approval)
            if icon != nil {
                Circle()
                    .fill(state.color)
                    .frame(width: size * 0.3, height: size * 0.3)
                    .overlay(Circle().stroke(Color(uiColor: .systemBackground), lineWidth: 2))
                    .offset(x: size * 0.36, y: size * 0.36)
            }
        }
        .frame(width: size, height: size)
        .accessibilityLabel(state.label)
    }
}

extension AgentState {
    var color: Color {
        switch self {
        case .running: return .blue
        case .idle: return .green
        case .question: return .orange
        case .approval: return .red
        case .unknown: return .gray
        case .exited: return .secondary
        }
    }

    var symbol: String {
        switch self {
        case .running: return "bolt.fill"
        case .idle: return "checkmark"
        case .question: return "questionmark"
        case .approval: return "hand.raised.fill"
        case .unknown: return "circle.dotted"
        case .exited: return "stop.fill"
        }
    }
}

struct SearchHitRow: View {
    @Environment(AppModel.self) private var model
    var hit: SearchHit
    var query: String

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(model.state.displayName(hit.topic)).font(.caption.weight(.semibold))
                Spacer()
                Text(hit.message.date, style: .date).font(.caption2).foregroundStyle(.secondary)
            }
            Text(highlighted).font(.subheadline).lineLimit(3)
        }
    }

    var highlighted: AttributedString {
        let text = hit.message.text
        var value = AttributedString(text)
        if let range = text.range(of: query, options: [.caseInsensitive, .diacriticInsensitive]),
            let start = AttributedString.Index(range.lowerBound, within: value),
            let end = AttributedString.Index(range.upperBound, within: value)
        {
            value[start..<end].backgroundColor = .yellow.opacity(0.4)
            value[start..<end].font = .subheadline.bold()
        }
        return value
    }
}

/// Read-only looks at an agent; the replies open in a sheet.
struct QuickActions: View {
    @Environment(AppModel.self) private var model
    var topic: String?
    var state: AgentState

    var body: some View {
        if let topic {
            Button { model.inspect(.status, topic: topic) } label: {
                Label("Check Status", systemImage: "info.circle")
            }
            Button { model.inspect(.plan, topic: topic) } label: {
                Label("Show Plan", systemImage: "list.bullet.clipboard")
            }
            Button { model.inspect(.terminal, topic: topic) } label: {
                Label("View Terminal", systemImage: "apple.terminal")
            }
        }
    }
}
