import MuxscopeKit
import SwiftUI

struct ChatView: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    @State private var replyTo: Message?
    /// How many of the newest messages are laid out; earlier ones load on request.
    @State private var shown = ChatView.page
    /// The message at the bottom edge of the viewport.
    @State private var position: String?
    static let page = 60
    @State private var confirmStop = false
    @State private var confirmDelete = false
    @State private var reading: Message?
    @State private var photos = false
    @Environment(\.dynamicTypeSize) private var typeSize

    private var info: Topic? { topic.flatMap { model.state.topics[$0] } }
    private var messages: [Message] { model.state.messages[ChatState.key(topic)] ?? [] }
    private var chatImages: [Blob] { messages.flatMap(\.images) }

    private var atBottom: Bool {
        position == nil || position == "bottom" || position == messages.last?.id
    }

    var body: some View {
        let all = messages
        let start = max(0, all.count - shown)
        let running = info?.state == .running
        let expanded = all[start...].flatMap(\.displayed)
        // A finished turn's empty status says nothing; a running one shows it is working.
        // A turn's working state and plan live in a bar above the composer, not in the list.
        let status = running ? expanded.last(where: \.isStatus) : nil
        let messages = Message.groupingImages(expanded.filter { !$0.isStatus })
        ScrollViewReader { proxy in
            ScrollView {
                // Eager, not lazy: exact heights keep the bottom anchor where it belongs.
                VStack(spacing: 2) {
                    if start > 0 {
                        Button {
                            shown += Self.page
                        } label: {
                            Label("Show earlier messages", systemImage: "arrow.up.circle")
                                .font(.subheadline.weight(.medium))
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .padding(.vertical, 8)
                    }
                    if messages.isEmpty {
                        ContentUnavailableView(
                            "No messages yet", systemImage: "bubble.left.and.bubble.right",
                            description: Text("Send a prompt to start."))
                            .padding(.top, 80)
                    }
                    let byId = Dictionary(messages.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
                    ForEach(Array(messages.enumerated()), id: \.element.id) { index, message in
                        if index == 0 || !Calendar.current.isDate(messages[index - 1].date, inSameDayAs: message.date) {
                            DayHeader(date: message.date)
                        }
                        let first = index == 0 || !Self.sameRun(messages[index - 1], message)
                        let last = index == messages.count - 1 || !Self.sameRun(message, messages[index + 1])
                        MessageRow(
                            message: message, target: message.replyTo.flatMap { byId[$0] },
                            latest: index == messages.count - 1, running: info?.state == .running,
                            lastInRun: last, reply: { replyTo = $0 }, open: { reading = $0 },
                            toggle: { toggleCollapsed(message.id, proxy) }
                        )
                        .padding(.top, first ? 8 : 0)
                        .id(message.id)
                    }
                    Color.clear.frame(height: 1).id("bottom")
                }
                .scrollTargetLayout()
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
            }
            .scrollPosition(id: $position, anchor: .bottom)
            .defaultScrollAnchor(.bottom)
            .onAppear { proxy.scrollTo("bottom", anchor: .bottom) }
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: messages.last?.id) { previous, _ in
                // The position still names the old last message when a new one arrives.
                let wasAtBottom = position == nil || position == "bottom" || position == previous
                if wasAtBottom || messages.last?.from == .owner {
                    follow(proxy)
                }
                if model.isViewing(topic) { model.markRead(topic) }
            }
            .onChange(of: messages.last?.text) { _, _ in
                // A growing last message (live progress) keeps the bottom in view.
                if atBottom { follow(proxy, animated: false) }
            }
            .overlay(alignment: .bottomTrailing) {
                if !atBottom {
                    JumpButton(unread: model.state.unread(topic)) {
                        withAnimation(.snappy) { proxy.scrollTo("bottom", anchor: .bottom) }
                    }
                    .padding(16)
                    .transition(.scale.combined(with: .opacity))
                }
            }
            .safeAreaInset(edge: .top, spacing: 0) {
                VStack(spacing: 0) {
                    ConnectionBanner()
                    if let info, info.state == .approval { ApprovalBanner() }
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                VStack(spacing: 0) {
                    if running {
                        WorkingBar(plan: status?.footer)
                            .transition(.move(edge: .bottom).combined(with: .opacity))
                    }
                    Composer(topic: topic, replyTo: $replyTo)
                }
                .animation(.snappy, value: running)
            }
        }
        .sheet(item: $reading) { MessageReader(message: $0) }
        .sheet(isPresented: $photos) { ChatPhotos(images: chatImages) }
        .environment(\.chatImages, chatImages)
        .navigationTitle(model.state.displayName(topic))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 0) {
                    Text(model.state.displayName(topic)).font(.headline).lineLimit(1).minimumScaleFactor(0.7)
                    if let info, !typeSize.isAccessibilitySize {
                        HStack(spacing: 4) {
                            Circle().fill(info.state.color).frame(width: 7, height: 7)
                            Text(info.state.label)
                        }
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .contentTransition(.opacity)
                    }
                }
                // Like system bars, the title stops growing before accessibility sizes.
                .dynamicTypeSize(...DynamicTypeSize.xLarge)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("chat-title")
            }
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    QuickActions(topic: topic, state: info?.state ?? .unknown)
                    Button { photos = true } label: { Label("Photos", systemImage: "photo.on.rectangle") }
                    if topic == nil {
                        Button { model.send(text: "/agents", topic: nil) } label: { Label("Agents", systemImage: "person.3") }
                    }
                    if topic != nil {
                        Divider()
                        Button(role: .destructive) { confirmStop = true } label: {
                            Label("Stop agent", systemImage: "stop.circle")
                        }
                        Button(role: .destructive) { confirmDelete = true } label: {
                            Label("Delete agent and topic…", systemImage: "trash")
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
                .accessibilityIdentifier("chat-actions")
            }
        }
        .confirmationDialog("Stop this agent?", isPresented: $confirmStop, titleVisibility: .visible) {
            Button("Stop agent", role: .destructive) { model.send(text: "/stop", topic: topic) }
        } message: {
            Text("The agent process exits; its conversation is kept and resumes with your next prompt.")
        }
        .confirmationDialog("Delete this agent?", isPresented: $confirmDelete, titleVisibility: .visible) {
            Button("Ask to delete", role: .destructive) { model.send(text: "/delete", topic: topic) }
        } message: {
            Text("Muxscope will ask you to confirm once more before ending the agent and removing this topic.")
        }
        .onAppear {
            model.markRead(topic)
            model.sendPresence()
        }
        .onDisappear { model.sendPresence() }
        .sensoryFeedback(.impact(weight: .light), trigger: messages.last?.id)
    }
}

extension ChatView {
    /// Collapsing shrinks the content under the reader; keep the message in view.
    func toggleCollapsed(_ id: String, _ proxy: ScrollViewProxy) {
        let collapsing = !model.isCollapsed(id)
        model.toggleCollapsed(id)
        guard collapsing else { return }
        Task { @MainActor in
            await Task.yield()
            withAnimation(.snappy) { proxy.scrollTo(id, anchor: .center) }
        }
    }

    /// Scrolls to the end once the new content is laid out.
    func follow(_ proxy: ScrollViewProxy, animated: Bool = true) {
        Task { @MainActor in
            await Task.yield()
            if animated {
                withAnimation(.snappy) { proxy.scrollTo("bottom", anchor: .bottom) }
            } else {
                proxy.scrollTo("bottom", anchor: .bottom)
            }
        }
    }

    /// Consecutive messages from one sender, a few minutes apart, on one day.
    static func sameRun(_ a: Message, _ b: Message) -> Bool {
        a.from == b.from && abs(b.ts - a.ts) < 5 * 60 * 1000
            && Calendar.current.isDate(a.date, inSameDayAs: b.date)
            && a.format != .progress && b.format != .progress
    }
}

struct DayHeader: View {
    var date: Date

    var body: some View {
        Text(date, format: .dateTime.weekday(.wide).day().month())
            .font(.caption.weight(.semibold))
            .foregroundStyle(.secondary)
            .padding(.horizontal, 10)
            .padding(.vertical, 4)
            .background(.thinMaterial, in: Capsule())
            .padding(.vertical, 8)
    }
}

struct JumpButton: View {
    var unread: Int
    var action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: "chevron.down")
                .font(.body.weight(.semibold))
                .frame(width: 44, height: 44)
                .background(.regularMaterial, in: Circle())
                .overlay(alignment: .topTrailing) {
                    if unread > 0 { UnreadBadge(count: unread).offset(x: 6, y: -6) }
                }
                .shadow(color: .black.opacity(0.15), radius: 8, y: 2)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Jump to latest")
    }
}

/// Approvals are human-only and happen in the provider terminal.
struct ApprovalBanner: View {
    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "hand.raised.fill")
                .font(.title3)
                .foregroundStyle(.red)
                .symbolEffect(.pulse, options: .repeating)
            VStack(alignment: .leading, spacing: 2) {
                Text("Approval required").font(.subheadline.bold())
                Text("Review it in the agent's terminal. The app never approves provider dialogs.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .padding(12)
        .background(Color.red.opacity(0.1))
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("approval-banner")
        .onAppear { Haptics.attention() }
    }
}

/// The agent's working state above the composer: one line with the plan's
/// progress, expanding to the whole plan. The choice is remembered.
struct WorkingBar: View {
    var plan: Styled?
    @AppStorage("workingBarExpanded") private var expanded = false

    var body: some View {
        let summary = plan.flatMap { PlanSummary($0.text) }
        VStack(alignment: .leading, spacing: 10) {
            Button {
                Haptics.select()
                withAnimation(.snappy) { expanded.toggle() }
            } label: {
                HStack(spacing: 8) {
                    WorkingDots()
                    Text("Working").font(.subheadline.weight(.semibold)).foregroundStyle(.tint)
                    if let summary, !summary.items.isEmpty {
                        Text("\(summary.done)/\(summary.items.count)")
                            .font(.subheadline.monospacedDigit()).foregroundStyle(.secondary)
                        if let current = summary.items.first(where: { $0.status == .active })
                            ?? summary.items.first(where: { $0.status == .pending })
                        {
                            Text(current.title).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                    Spacer(minLength: 0)
                    if plan != nil {
                        Image(systemName: "chevron.up")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .rotationEffect(.degrees(expanded ? 180 : 0))
                    }
                }
                .frame(minHeight: 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(plan == nil)
            .accessibilityHint(plan == nil ? "" : expanded ? "Hides the plan" : "Shows the plan")
            .accessibilityIdentifier("working-bar")
            if expanded, let plan {
                ScrollView {
                    if let summary {
                        PlanView(plan: summary)
                    } else {
                        Text(styled(plan.text, bold: plan.bold)).font(.callout)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                .frame(maxHeight: 260)
                .fixedSize(horizontal: false, vertical: true)
                .transition(.opacity.combined(with: .move(edge: .bottom)))
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
    }
}
