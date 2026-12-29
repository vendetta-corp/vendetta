import SwiftUI
import VendettaKit

/// The Notices screen: what waits for a decision stands on top with its buttons;
/// below it, alerts and settled notices newest first, each naming its computer or
/// program and opening what it is about on a tap. No message box.
struct NoticesView: View {
    @Environment(AppModel.self) private var model
    var focus: String?
    @State private var expanded: Set<String> = []
    @State private var askedOlderAt = -1
    @ScaledMetric(relativeTo: .body) private var iconSize: CGFloat = 14
    @ScaledMetric(relativeTo: .body) private var iconCircle: CGFloat = 32

    private var rootFeed: ChatFeed {
        model.feed(nil)
    }

    private var rootMessages: [String: Message] {
        Dictionary(uniqueKeysWithValues: rootFeed.messages.map { ($0.id, $0) })
    }

    private var waitingMessages: [Message] {
        let lookup = rootMessages
        return model.notices.waiting.compactMap { id in
            guard let msg = lookup[id], msg.secret != nil else { return nil }
            return msg
        }
    }

    private var items: [KitNoticeItem] {
        model.notices.items
    }

    private var isEmpty: Bool {
        waitingMessages.isEmpty && items.isEmpty
    }

    var body: some View {
        ScrollViewReader { proxy in
            Group {
                if isEmpty {
                    EmptyState("No notices", "Alerts from your computers and programs show here.")
                } else {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 20) {
                            if !waitingMessages.isEmpty {
                                VStack(alignment: .leading, spacing: 8) {
                                    Text("WAITING ON YOU")
                                        .font(Quiet.Fonts.meta.weight(.semibold))
                                        .foregroundStyle(Quiet.muted)
                                        .padding(.horizontal, 4)
                                    ForEach(waitingMessages, id: \.id) { message in
                                        if let card = message.secret {
                                            SecretCardView(card: card, message: message)
                                                .overlay(focusRing(for: message.id))
                                                .id(message.id)
                                        }
                                    }
                                }
                            }
                            if !items.isEmpty {
                                VStack(alignment: .leading, spacing: 8) {
                                    if !waitingMessages.isEmpty {
                                        Text("RECENT")
                                            .font(Quiet.Fonts.meta.weight(.semibold))
                                            .foregroundStyle(Quiet.muted)
                                            .padding(.horizontal, 4)
                                    }
                                    let lookup = rootMessages
                                    VStack(spacing: 0) {
                                        ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                                            if index > 0 {
                                                Divider().overlay(Quiet.rule)
                                            }
                                            noticeRow(item, message: lookup[item.id])
                                                .id(item.id)
                                        }
                                    }
                                    .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                                            .strokeBorder(Quiet.rule, lineWidth: 1)
                                    )
                                    if rootFeed.hasOlder {
                                        Button("Show earlier") {
                                            model.loadOlder(nil)
                                        }
                                        .font(Quiet.Fonts.meta.weight(.medium))
                                        .foregroundStyle(Quiet.ink2)
                                        .frame(maxWidth: .infinity)
                                        .padding(.top, 6)
                                    }
                                }
                            }
                        }
                        .padding(.horizontal, Quiet.Metrics.side)
                        .padding(.vertical, 14)
                    }
                    .background(Quiet.paper)
                }
            }
            .onAppear {
                if model.isViewing(nil) { model.markRead(nil) }
                loadOlderIfNeeded()
                if let focus, rootMessages[focus] != nil {
                    expanded.insert(focus)
                    DispatchQueue.main.async {
                        withAnimation(.quietMotion) { proxy.scrollTo(focus, anchor: .center) }
                    }
                }
            }
            .onChange(of: model.notices.unread) { _, _ in
                if model.isViewing(nil) { model.markRead(nil) }
            }
            .onChange(of: rootFeed.messages.count) { _, _ in
                if let focus, rootMessages[focus] != nil {
                    expanded.insert(focus)
                    DispatchQueue.main.async {
                        withAnimation(.quietMotion) { proxy.scrollTo(focus, anchor: .center) }
                    }
                } else {
                    loadOlderIfNeeded()
                }
            }
        }
        .navigationTitle("Notices")
        .navigationBarTitleDisplayMode(.inline)
        .accessibilityIdentifier("notices-screen")
    }

    private func loadOlderIfNeeded() {
        guard let focus, rootMessages[focus] == nil, rootFeed.hasOlder else { return }
        let count = rootFeed.messages.count
        guard askedOlderAt != count else { return }
        askedOlderAt = count
        model.loadOlder(nil)
    }

    @ViewBuilder
    private func noticeRow(_ item: KitNoticeItem, message: Message?) -> some View {
        if item.settledSecret, let message, let card = message.secret {
            SecretCardView(card: card, message: message)
                .padding(10)
                .overlay(focusRing(for: item.id))
        } else if let message, let timer = message.timer {
            TimerCard(message: message, timer: timer)
                .padding(12)
                .overlay(focusRing(for: item.id))
        } else if item.unknownTarget {
            rowContent(item, tappable: false)
                .overlay(focusRing(for: item.id))
        } else {
            Button {
                Haptics.select()
                if let target = item.target {
                    open(target)
                } else {
                    withAnimation(.quietMotion) {
                        if expanded.contains(item.id) { expanded.remove(item.id) }
                        else { expanded.insert(item.id) }
                    }
                }
            } label: {
                rowContent(item, tappable: item.target != nil)
            }
            .buttonStyle(.plain)
            .overlay(focusRing(for: item.id))
            .accessibilityIdentifier("notice-row-\(item.id)")
        }
    }

    private func rowContent(_ item: KitNoticeItem, tappable: Bool) -> some View {
        let isAlarm = item.alert == "alarm"
        let isTimer = item.timerEndsMs != nil
        let isExpanded = expanded.contains(item.id) && item.target == nil && !item.unknownTarget
        let rel = RelativeDateTimeFormatter.shortNotice(ts: item.ts)
        let meta = [item.source, rel].compactMap { $0 }.joined(separator: " · ")

        return HStack(alignment: .top, spacing: 12) {
            Image(systemName: isTimer ? "clock" : (isAlarm ? "bell.badge" : "bell"))
                .font(.system(size: iconSize, weight: .medium))
                .foregroundStyle(isAlarm ? Quiet.alarm : Quiet.ink2)
                .frame(width: iconCircle, height: iconCircle)
                .background(Quiet.paper3, in: Circle())
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    if item.unread {
                        Circle()
                            .fill(Quiet.mine)
                            .frame(width: 7, height: 7)
                    }
                    Text(item.text)
                        .font(Quiet.Fonts.rowTitle)
                        .foregroundStyle(Quiet.ink)
                        .multilineTextAlignment(.leading)
                }
                if !meta.isEmpty {
                    Text(meta)
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                }
                if isExpanded {
                    Text(Date(timeIntervalSince1970: Double(item.ts) / 1000).formatted(date: .abbreviated, time: .shortened))
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.ink2)
                        .padding(.top, 2)
                }
            }
            Spacer(minLength: 0)
            if tappable {
                Image(systemName: "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(Quiet.muted)
                    .padding(.top, 9)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private func focusRing(for id: String) -> some View {
        if focus == id {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(Quiet.mine, lineWidth: 2)
        }
    }

    private func open(_ target: KitNoticeTarget) {
        switch target.kind {
        case "resources":
            model.show(.plugin(plugin: "resources", page: "resources", section: target.name.map { "host:\($0)" }))
        case "project":
            if let name = target.name { model.show(.project(name)) }
        case "topic":
            if let id = target.name { model.show(.topic(id)) }
        default:
            break
        }
    }
}

private extension RelativeDateTimeFormatter {
    static func shortNotice(ts: Int64) -> String {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let seconds = max(0, (now - ts) / 1000)
        if seconds < 45 { return "now" }
        let minutes = seconds / 60
        if minutes < 60 { return "\(minutes)m" }
        let hours = minutes / 60
        if hours < 24 { return "\(hours)h" }
        let days = hours / 24
        if days < 7 { return "\(days)d" }
        return Date(timeIntervalSince1970: Double(ts) / 1000).formatted(.dateTime.day().month(.abbreviated))
    }
}
