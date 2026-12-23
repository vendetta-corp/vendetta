import SwiftUI
import VendettaKit

/// A block of an info window, parted from the one above by a hairline across it; some under a name,
/// with a word on it at the edge.
struct InfoGroup<Content: View>: View {
    var title: String? = nil
    var note: Text? = nil
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Hairline()
            VStack(alignment: .leading, spacing: 0) {
                if let title {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(title).font(Quiet.Fonts.section).foregroundStyle(Quiet.ink2).accessibilityAddTraits(.isHeader)
                        Spacer(minLength: 8)
                        note?.font(Quiet.Fonts.time).foregroundStyle(Quiet.muted)
                    }
                    .padding(.top, 6)
                }
                content
            }
            .padding(.horizontal, Quiet.Metrics.side)
            .padding(.vertical, 6)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// One fact: its name in the second grey in a column of its own, what it says beside it in ink. Its name
/// stands over it in the accessibility text sizes.
struct FactRow<Value: View>: View {
    let label: String
    /// What it says is a control, which VoiceOver reads by itself.
    var control = false
    @ViewBuilder var value: Value
    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .subheadline) private var column: CGFloat = 88

    var body: some View {
        let stacks = typeSize.isAccessibilitySize
        let row = stacks
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2)) : AnyLayout(HStackLayout(alignment: .center, spacing: 4))
        row {
            Text(label).secondLine().fixedSize().frame(width: stacks ? nil : column, alignment: .leading)
            HStack(spacing: 8) { value }.secondLine(Quiet.ink).frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(minHeight: 40)
        .tapArea(above: 2, below: 2)
        .accessibilityElement(children: control ? .contain : .combine)
    }
}

extension FactRow where Value == Text {
    init(_ label: String, _ value: String) { self.init(label: label) { Text(value) } }
}

/// A row that opens what it names.
struct InfoOpens: View {
    var body: some View {
        Image(systemName: "chevron.right").symbolSize(11, .semibold).foregroundStyle(Quiet.faint)
            .accessibilityHidden(true)
    }
}

/// What can be picked where it shows: its words in a control's edge, a finger's height around it, and
/// the same gap around more than one line.
struct InfoPick<Words: View>: View {
    @ViewBuilder var words: Words
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous)
        HStack(spacing: 6) {
            words
            Image(systemName: "chevron.down").symbolSize(9, .bold).foregroundStyle(Quiet.muted)
                .accessibilityHidden(true)
        }
        .lineLimit(1)
        .secondLine(Quiet.ink)
        .padding(.horizontal, 10)
        .frame(minHeight: 32)
        .overlay(shape.strokeBorder(Quiet.rule2, lineWidth: 1))
        .padding(.vertical, typeSize.isAccessibilitySize ? 0 : 6)
        .frame(minHeight: 44)
        .contentShape(Rectangle())
    }
}

/// How much of a limit or a context window is used, as its colour says: calm, amber, or red. The
/// kit's bands, on the percent as written.
enum UsageBand: Equatable {
    case calm, amber, red

    private static let from = usageBands()

    init(_ used: Double) {
        let percent = Self.percent(used)
        self = percent >= Int(Self.from[1]) ? .red : percent >= Int(Self.from[0]) ? .amber : .calm
    }

    static func percent(_ used: Double) -> Int { Int((used * 100).rounded()) }

    var fill: Color {
        switch self {
        case .calm: Quiet.bar
        case .amber: Quiet.ask
        case .red: Quiet.alarm
        }
    }
}

/// A share used, as a bar that fills in its band's colour.
struct InfoBar: View {
    let used: Double

    var body: some View {
        Capsule().fill(Quiet.paper3).frame(height: 5)
            .overlay(alignment: .leading) {
                GeometryReader { bar in Capsule().fill(UsageBand(used).fill).frame(width: used > 0 ? max(5, bar.size.width * min(used, 1)) : 0) }
            }
            .accessibilityHidden(true)
    }

    static func percent(_ used: Double) -> String { "\(UsageBand.percent(used))%" }
}

/// How full the agent's context window is: a bar, its share, and its tokens.
struct InfoContext: View {
    let context: AgentInfo.Context?

    var body: some View {
        FactRow(label: "Context") {
            if let used = context?.used {
                if let fraction = context?.fraction, let window = context?.window {
                    InfoBar(used: fraction).frame(minWidth: 40)
                    Text(InfoBar.percent(fraction)).monospacedDigit().fixedSize()
                    Text("\(AgentInfo.tokens(used)) of \(AgentInfo.tokens(window))").monospacedDigit().foregroundStyle(Quiet.muted).fixedSize()
                } else {
                    Text("\(AgentInfo.tokens(used)) tokens in context").monospacedDigit()
                }
            } else {
                Text("Not recorded").foregroundStyle(Quiet.muted)
            }
        }
    }
}

/// A plan's limits, a line each: how much of it is used, and when it starts again. In the accessibility
/// text sizes each is a block of its own.
struct InfoLimits: View {
    let title: String
    let limits: [AgentInfo.Limit]
    @Environment(\.dynamicTypeSize) private var typeSize

    /// Past this a limit says how old its figure is.
    static let fresh: Int64 = 2 * 60_000

    /// What the limits belong to: the plan by its name.
    static func title(_ plan: String?) -> String { plan.map { "\(AgentInfo.planName($0)) plan" } ?? "Plan limits" }

    var body: some View {
        TimelineView(.everyMinute) { context in
            let now = Int64(context.date.timeIntervalSince1970 * 1000)
            if typeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: 14) {
                    heading(shared(now))
                    ForEach(limits) { block($0, now) }
                }
                .padding(.vertical, 6)
            } else {
                Grid(alignment: .trailing, horizontalSpacing: 12, verticalSpacing: 0) {
                    GridRow(alignment: .firstTextBaseline) {
                        heading(shared(now)).frame(maxWidth: .infinity, alignment: .leading)
                            .gridColumnAlignment(.leading).gridCellColumns(2)
                        // Each line says both itself.
                        Text("used").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).accessibilityHidden(true)
                        Text("resets in").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).accessibilityHidden(true)
                    }
                    .padding(.top, 6)
                    ForEach(limits) { line($0, now) }
                }
            }
        }
    }

    private func heading(_ age: String?) -> some View {
        (Text(title).font(Quiet.Fonts.section).foregroundStyle(Quiet.ink2)
            + Text(age.map { " · \($0)" } ?? "").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted))
            .lineLimit(1).minimumScaleFactor(0.8)
            .accessibilityAddTraits(.isHeader)
    }

    /// The age all the figures share, said once beside the plan's name.
    private func shared(_ now: Int64) -> String? {
        let ages = Set(limits.map { age($0, now) })
        return ages.count == 1 ? ages.first ?? nil : nil
    }

    @ViewBuilder private func line(_ limit: AgentInfo.Limit, _ now: Int64) -> some View {
        let used = limit.usedPercent.map { $0 / 100 }
        let old = shared(now) == nil ? age(limit, now) : nil
        GridRow(alignment: .center) {
            Text(name(limit)).lineLimit(1)
            InfoBar(used: used ?? 0).frame(minWidth: 40)
            Text(used.map(InfoBar.percent) ?? "–").monospacedDigit().fixedSize()
            Text(resets(limit) ?? "").monospacedDigit().foregroundStyle(Quiet.muted).fixedSize()
        }
        .secondLine(Quiet.ink)
        .padding(.top, 9)
        .padding(.bottom, old == nil ? 9 : 2)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(spoken(limit, now))
        if let old {
            GridRow {
                Text(old).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).padding(.bottom, 8)
                    .gridCellColumns(4).frame(maxWidth: .infinity, alignment: .leading)
            }
            .accessibilityHidden(true)
        }
    }

    private func block(_ limit: AgentInfo.Limit, _ now: Int64) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(name(limit)).secondLine(Quiet.ink)
            InfoBar(used: (limit.usedPercent ?? 0) / 100)
            Text(words(limit, now, aged: shared(now) == nil).joined(separator: " · ")).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(spoken(limit, now))
    }

    private func name(_ limit: AgentInfo.Limit) -> String { [limit.name, limit.scope].compactMap { $0 }.joined(separator: " · ") }
    private func resets(_ limit: AgentInfo.Limit) -> String? { limit.resetsAtMs.map { AgentInfo.countdown(to: $0) } }
    private func age(_ limit: AgentInfo.Limit, _ now: Int64) -> String? {
        limit.asOfMs.flatMap { now - $0 > Self.fresh ? "as of \(wordsRecordedAgo(atMs: $0, nowMs: now))" : nil }
    }

    private func words(_ limit: AgentInfo.Limit, _ now: Int64, aged: Bool = true) -> [String] {
        [
            limit.usedPercent.map { "\(InfoBar.percent($0 / 100)) used" } ?? "Not known",
            resets(limit).map { $0 == "now" ? "resets now" : "resets in \($0)" }, aged ? age(limit, now) : nil,
        ].compactMap { $0 }
    }

    private func spoken(_ limit: AgentInfo.Limit, _ now: Int64) -> String { ([name(limit)] + words(limit, now)).joined(separator: ", ") }
}

/// Nothing read yet: a spinner, or why it could not be.
struct InfoUnread: View {
    let reader: AgentInfoReader

    var body: some View {
        if let failure = reader.failure {
            Text(failure).foregroundStyle(Quiet.muted)
        } else {
            Spinner(color: Quiet.muted, lineWidth: 1.5).frame(width: 13, height: 13).accessibilityLabel("Reading the agent's records")
        }
    }
}

/// When the figures shown were read, and from what.
struct InfoSource: View {
    let reader: AgentInfoReader

    var body: some View {
        if let readAt = reader.readAt {
            let time = readAt.formatted(.dateTime.hour().minute().second())
            VStack(alignment: .leading, spacing: 2) {
                Text(reader.stale ? "Not updated since \(time)" : "Updated \(time)").monospacedDigit().accessibilityIdentifier("usage-updated")
                if reader.info?.supported != false {
                    TimelineView(.everyMinute) { context in
                        let now = Int64(context.date.timeIntervalSince1970 * 1000)
                        let old = reader.info?.asOfMs.map { " · as of \(wordsRecordedAgo(atMs: $0, nowMs: now))" } ?? ""
                        Text("From the agent's own records\(old)")
                    }
                }
            }
            .font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
        }
    }
}
