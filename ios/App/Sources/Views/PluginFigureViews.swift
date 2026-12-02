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
        siblingSections(key).contains { UiSectionHead.tones.contains(node($0)["tone"].string ?? "") }
    }

    /// Whether a section's title line keeps room for a chevron: a section beside it opens,
    /// so one with nothing to open (a host that only says it is unreachable) lines up with it.
    func chevronColumn(_ key: String) -> Bool {
        siblingSections(key).contains { node($0)["collapsed"] == true && !page.keys(node($0)).isEmpty }
    }

    /// A section and the sections beside it in the layout that holds it.
    private func siblingSections(_ key: String) -> [String] {
        let parent = page.nodes.values.first { page.keys($0).contains(key) }
        return [key] + (parent.map { page.keys($0).filter { node($0)["kind"] == "section" } } ?? [])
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
    /// Room for a chevron when it has none, so its title lines up with those that open.
    var chevronColumn = false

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
        let lead: CGFloat = (open != nil || chevronColumn ? 18 : 0) + (dotColumn ? 13 : 0)
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .center, spacing: 6) {
                if let open {
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Quiet.muted)
                        .rotationEffect(.degrees(open ? 90 : 0))
                        .frame(width: 12)
                } else if chevronColumn {
                    Color.clear.frame(width: 12, height: 1)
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
                            Text(text).font(Quiet.Fonts.time).monospacedDigit().foregroundStyle(figure).lineLimit(1)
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

    /// The most room a bar takes with the gap after it, so a few cores are not slabs.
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
                        Text(text).font(Quiet.Fonts.time).monospacedDigit()
                            .foregroundStyle(line.tone == "muted" ? Quiet.muted : (UiTone.color(line.tone) ?? Quiet.ink)).lineLimit(1)
                            .contentTransition(.numericText())
                    }
                }
            }
            if line.bars {
                // Many bars side by side weigh more than a line: untoned, they are grey.
                UiSparkBars(heights: line.heights, color: line.tone == nil ? Quiet.muted : color).frame(height: 28)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                ZStack {
                    UiSparkPath(runs: line.runs, count: line.points.count, closed: true).fill(color.opacity(0.07))
                    UiSparkPath(runs: line.runs, count: line.points.count, closed: false)
                        .stroke(color, style: StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round))
                }
                .frame(height: 40)
            }
        }
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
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
/// Every column but the first is as wide as its widest cell, measured as drawn
/// and never narrower after, so a figure that changes moves nothing; the first
/// takes what is left and cuts its words.
struct UiTableView: View {
    @Environment(\.horizontalSizeClass) private var sizeClass
    var table: UiTable
    /// Each column's widest cell so far, by its place.
    @State private var widths: [Int: CGFloat] = [:]

    static let spacing: CGFloat = 14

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
                line(columns) { index in
                    Text(table.columns[index].label).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).lineLimit(1)
                }
                .padding(.vertical, 6)
                Hairline()
                ForEach(Array(table.rows.enumerated()), id: \.offset) { at, row in
                    line(columns) { index in cell(row.cells[index], row: row, column: table.columns[index]) }
                        .padding(.vertical, 8)
                        .accessibilityElement(children: .combine)
                    if at < table.rows.count - 1 { Hairline() }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(table.title ?? "")
    }

    /// One line of the grid: the first column's cell takes what is left, each other its column's width.
    private func line<Cell: View>(_ columns: [Int], @ViewBuilder _ cell: @escaping (Int) -> Cell) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: Self.spacing) {
            ForEach(columns, id: \.self) { index in
                let end = table.columns[index].end
                if index == columns.first {
                    cell(index).frame(maxWidth: .infinity, alignment: end ? .trailing : .leading)
                } else {
                    cell(index)
                        .fixedSize()
                        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width in
                            if width > widths[index] ?? 0 { widths[index] = width }
                        }
                        .frame(width: widths[index], alignment: end ? .trailing : .leading)
                }
            }
        }
    }

    private func cell(_ cell: UiTable.Cell, row: UiTable.Row, column: UiTable.Column) -> some View {
        let mono = column.end || cell.mono
        let color: Color = cell.faint ? Quiet.faint : row.muted ? Quiet.muted : (UiTone.color(cell.tone) ?? Quiet.ink)
        return Text(cell.text)
            .font(mono ? Quiet.Fonts.time : Quiet.Fonts.rowSecondary)
            .monospacedDigit()
            .foregroundStyle(color)
            .lineLimit(1)
    }
}
