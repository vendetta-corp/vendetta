import VendettaKit
import SwiftUI

// Plugin UI's figures (docs/dev/plugin-ui.md, Elements and Figures): meters,
// sparklines, and tables, and a section's title line with its subtitle, state
// dot, and gauges, on the Quiet pieces. Labels are sans, figures mono with
// tabular digits, so a value that updates never moves what is beside it;
// colour only means something: no tone is ink, `ask` a warning, `muted` dimmed.

extension UiScope {
    /// Whether a section's title line keeps room for a state dot: it has a
    /// tone, or a section beside it does, so the titles of a list line up.
    func dotColumn(_ key: String) -> Bool {
        let toned: (String) -> Bool = { UiSectionHead.tones.contains(page.nodes[$0]?["tone"].string ?? "") }
        if toned(key) { return true }
        for parent in page.nodes.values where page.keys(parent).contains(key) {
            if page.keys(parent).contains(where: { page.nodes[$0]?["kind"] == "section" && toned($0) }) { return true }
        }
        return false
    }
}

/// A section's title line when it says more than its title: its state dot,
/// its subtitle beside it (under it on a phone), and its compact meters at
/// the end of the line (under it on a phone); a chevron leads one that opens.
struct UiSectionHead: View {
    @Environment(\.horizontalSizeClass) private var sizeClass
    var node: JSON
    var scope: UiScope
    var depth = 0
    /// Open or closed, for one that opens; nil when it has nothing to open.
    var open: Bool?
    var dotColumn = false

    static let tones: Set<String> = ["ask", "alarm", "ok", "accent", "muted"]

    /// Whether a section's head draws this way, rather than as its title alone.
    static func rich(_ node: JSON) -> Bool {
        node["subtitle"].string != nil || tones.contains(node["tone"].string ?? "") || !(node["trailing"].array ?? []).isEmpty
    }

    var body: some View {
        let narrow = sizeClass == .compact
        let tone = node["tone"].string
        let subtitle = node["subtitle"].string.flatMap { $0.isEmpty ? nil : $0 }
        let gauges = scope.shown(node, "trailing").filter { scope.node($0)["kind"] == "meter" }
        let lead: CGFloat = (open != nil ? 18 : 0) + (dotColumn ? 13 : 0)
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .center, spacing: 6) {
                if let open {
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Quiet.muted)
                        .rotationEffect(.degrees(open ? 90 : 0))
                        .frame(width: 12)
                }
                if dotColumn {
                    Circle().fill(UiTone.color(tone) ?? .clear).frame(width: 7, height: 7)
                }
                Text(node["title"].string ?? "")
                    .font(depth > 0 ? Quiet.Fonts.meta.weight(.semibold) : Quiet.Fonts.section)
                    .foregroundStyle(tone == "muted" ? Quiet.muted : Quiet.ink)
                    .lineLimit(1)
                    .layoutPriority(1)
                if !narrow, let subtitle {
                    Text(subtitle).font(Quiet.Fonts.meta).monospacedDigit().foregroundStyle(Quiet.muted).lineLimit(1)
                        .padding(.leading, 6)
                }
                Spacer(minLength: 12)
                if !narrow { UiGauges(keys: gauges, scope: scope) }
            }
            if narrow, let subtitle {
                Text(subtitle).font(Quiet.Fonts.meta).monospacedDigit().foregroundStyle(Quiet.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, lead)
            }
            if narrow, !gauges.isEmpty {
                UiGauges(keys: gauges, scope: scope).padding(.leading, lead).padding(.top, 6)
            }
        }
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
    }
}

/// A section's compact meters in a row, each the same width, so a list of them lines up.
struct UiGauges: View {
    var keys: [String]
    var scope: UiScope

    var body: some View {
        if !keys.isEmpty {
            HStack(spacing: 16) {
                ForEach(keys, id: \.self) { UiMeterView(meter: UiMeter(scope.node($0))) }
            }
        }
    }
}

/// A thin bar filled to a value: the track a rule, the fill its tone or ink.
struct UiMeterBar: View {
    var value: Double
    var tone: String?
    var height: CGFloat

    var body: some View {
        let fill = tone == "muted" ? Quiet.faint : (UiTone.color(tone) ?? Quiet.ink2)
        let shape = RoundedRectangle(cornerRadius: height / 2, style: .continuous)
        shape.fill(Quiet.rule)
            .frame(height: height)
            .overlay(alignment: .leading) {
                GeometryReader { proxy in
                    shape.fill(fill).frame(width: max(value > 0 ? height : 0, proxy.size.width * value))
                }
            }
            .accessibilityHidden(true)
    }
}

/// A `meter`: its title and figure over a thin bar, its caption under it; compact, a fixed width over a short bar.
struct UiMeterView: View {
    var meter: UiMeter

    /// A compact meter's width, the same for every one.
    static let compactWidth: CGFloat = 76

    var body: some View {
        let figure = meter.tone == "muted" ? Quiet.muted : (UiTone.color(meter.tone) ?? Quiet.ink)
        Group {
            if meter.compact {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline, spacing: 4) {
                        Text(meter.title).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).lineLimit(1)
                        Spacer(minLength: 2)
                        if let text = meter.text {
                            Text(text).font(Quiet.Fonts.time).monospacedDigit().foregroundStyle(figure).lineLimit(1)
                                .contentTransition(.numericText())
                        }
                    }
                    UiMeterBar(value: meter.value, tone: meter.tone, height: 3)
                }
                .frame(width: Self.compactWidth)
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(meter.title).font(Quiet.Fonts.label).foregroundStyle(Quiet.ink2).lineLimit(1)
                        Spacer(minLength: 8)
                        if let text = meter.text {
                            Text(text).font(Quiet.Fonts.figure).monospacedDigit().foregroundStyle(figure).lineLimit(1)
                                .contentTransition(.numericText())
                        }
                    }
                    UiMeterBar(value: meter.value, tone: meter.tone, height: 4)
                    if let caption = meter.caption {
                        Text(caption).font(Quiet.Fonts.meta).monospacedDigit().foregroundStyle(Quiet.muted).lineLimit(1)
                    }
                }
                .padding(.vertical, 10)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(meter.spoken)
        .accessibilityValue(meter.caption ?? "")
    }
}

/// A `sparkline`: its title, caption, and figure over a calm line with a
/// faint fill, or a bar per point; a gap where a point is missing.
struct UiSparklineView: View {
    var line: UiSparkline

    /// The most room a bar takes, so a few cores are not slabs.
    static let barPitch: CGFloat = 27

    var body: some View {
        let color = line.tone == "muted" ? Quiet.faint : (UiTone.color(line.tone) ?? Quiet.ink2)
        VStack(alignment: .leading, spacing: 8) {
            if line.title != nil || line.text != nil || line.caption != nil {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    if let title = line.title {
                        Text(title).font(Quiet.Fonts.label).foregroundStyle(Quiet.ink2).lineLimit(1)
                    }
                    if let caption = line.caption {
                        Text(caption).font(Quiet.Fonts.meta).foregroundStyle(Quiet.faint).lineLimit(1)
                    }
                    Spacer(minLength: 8)
                    if let text = line.text {
                        Text(text).font(Quiet.Fonts.figure).monospacedDigit()
                            .foregroundStyle(line.tone == "muted" ? Quiet.muted : (UiTone.color(line.tone) ?? Quiet.ink)).lineLimit(1)
                            .contentTransition(.numericText())
                    }
                }
            }
            if line.bars {
                UiSparkBars(heights: line.heights, color: color).frame(height: 28)
            } else {
                ZStack {
                    UiSparkPath(runs: line.runs, count: line.points.count, closed: true).fill(color.opacity(0.1))
                    UiSparkPath(runs: line.runs, count: line.points.count, closed: false)
                        .stroke(color, style: StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round))
                }
                .frame(height: 40)
            }
        }
        .padding(.vertical, 10)
        .frame(maxWidth: line.bars ? max(240, CGFloat(line.points.count) * Self.barPitch) : .infinity, alignment: .leading)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([line.title, line.text].compactMap { $0 }.joined(separator: ", "))
        .accessibilityValue(line.caption ?? "")
    }
}

/// A sparkline's runs as one path: each a line through its points, or,
/// `closed`, the area under it; a run of one point is a short dash.
struct UiSparkPath: Shape {
    var runs: [[(index: Int, height: Double)]]
    var count: Int
    var closed: Bool

    func path(in rect: CGRect) -> Path {
        // The line's width inside the frame, top and bottom.
        let area = rect.insetBy(dx: 1, dy: 1)
        let step = count > 1 ? area.width / CGFloat(count - 1) : 0
        func point(_ index: Int, _ height: Double) -> CGPoint {
            CGPoint(x: area.minX + CGFloat(index) * step, y: area.maxY - CGFloat(height) * area.height)
        }
        var path = Path()
        for run in runs {
            guard let first = run.first, let last = run.last else { continue }
            if run.count == 1 {
                let at = point(first.index, first.height)
                let half = min(step / 2, 2)
                if closed {
                    path.addRect(CGRect(x: at.x - half, y: at.y, width: half * 2, height: area.maxY - at.y))
                } else {
                    path.move(to: CGPoint(x: at.x - half, y: at.y))
                    path.addLine(to: CGPoint(x: at.x + half, y: at.y))
                }
                continue
            }
            path.move(to: point(first.index, first.height))
            for item in run.dropFirst() { path.addLine(to: point(item.index, item.height)) }
            if closed {
                path.addLine(to: CGPoint(x: point(last.index, 0).x, y: rect.maxY))
                path.addLine(to: CGPoint(x: point(first.index, 0).x, y: rect.maxY))
                path.closeSubpath()
            }
        }
        return path
    }
}

/// A bar per point side by side, each on its track; a missing point is the track alone.
struct UiSparkBars: View {
    var heights: [Double?]
    var color: Color

    var body: some View {
        HStack(alignment: .bottom, spacing: 3) {
            ForEach(Array(heights.enumerated()), id: \.offset) { _, height in
                let shape = RoundedRectangle(cornerRadius: 1.5, style: .continuous)
                shape.fill(Quiet.rule)
                    .overlay(alignment: .bottom) {
                        GeometryReader { proxy in
                            let filled = proxy.size.height * CGFloat(height ?? 0)
                            shape.fill(color)
                                .frame(height: height == nil ? 0 : max(filled, 1.5))
                                .frame(maxHeight: .infinity, alignment: .bottom)
                        }
                    }
                    .frame(maxWidth: UiSparklineView.barPitch - 3)
            }
        }
        .accessibilityHidden(true)
    }
}

/// A `table`: a ruled grid, its labels sans, its figures end-aligned in mono;
/// columns not for a phone hidden on one; a muted row dimmed; `empty` with no rows.
struct UiTableView: View {
    @Environment(\.horizontalSizeClass) private var sizeClass
    var table: UiTable

    var body: some View {
        let columns = table.shown(narrow: sizeClass == .compact)
        VStack(alignment: .leading, spacing: 0) {
            if let title = table.title {
                Text(title).font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                    .padding(.top, 14).padding(.bottom, 4)
                    .accessibilityAddTraits(.isHeader)
            }
            if table.rows.isEmpty {
                if let empty = table.empty {
                    Hairline()
                    Text(empty).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.faint).padding(.vertical, 10)
                }
            } else {
                Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 0) {
                    GridRow(alignment: .firstTextBaseline) {
                        ForEach(columns, id: \.self) { index in
                            let column = table.columns[index]
                            Text(column.label).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).lineLimit(1)
                                .modifier(UiTableCell(first: index == columns.first, end: column.end))
                        }
                    }
                    .padding(.vertical, 6)
                    Hairline().gridCellUnsizedAxes(.horizontal)
                    ForEach(Array(table.rows.enumerated()), id: \.offset) { at, row in
                        GridRow(alignment: .firstTextBaseline) {
                            ForEach(columns, id: \.self) { index in
                                cell(row.cells[index], row: row, column: table.columns[index])
                                    .modifier(UiTableCell(first: index == columns.first, end: table.columns[index].end))
                            }
                        }
                        .padding(.vertical, 8)
                        .accessibilityElement(children: .combine)
                        if at < table.rows.count - 1 { Hairline().gridCellUnsizedAxes(.horizontal) }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(table.title ?? "")
    }

    private func cell(_ cell: UiTable.Cell, row: UiTable.Row, column: UiTable.Column) -> some View {
        let mono = column.end || cell.mono
        let color: Color =
            cell.faint ? Quiet.faint : row.muted ? Quiet.muted : (UiTone.color(cell.tone) ?? (column.end ? Quiet.ink : Quiet.ink))
        return Text(cell.text)
            .font(mono ? Quiet.Fonts.time : Quiet.Fonts.rowSecondary)
            .monospacedDigit()
            .foregroundStyle(color)
            .lineLimit(1)
    }
}

/// A table cell's room: the first column takes what is left and cuts its
/// words; the others keep theirs whole; figures end-aligned.
private struct UiTableCell: ViewModifier {
    var first: Bool
    var end: Bool

    func body(content: Content) -> some View {
        if first {
            content.frame(maxWidth: .infinity, alignment: end ? .trailing : .leading)
                .gridColumnAlignment(end ? .trailing : .leading)
        } else {
            content.fixedSize().gridColumnAlignment(end ? .trailing : .leading)
        }
    }
}
