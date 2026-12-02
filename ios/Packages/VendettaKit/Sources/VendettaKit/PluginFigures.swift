import Foundation

// Plugin UI's figures (docs/dev/plugin-ui.md, Elements): a `nav` entry's
// `status`, and the `meter`, `sparkline`, and `table` elements as the app reads
// them, so the views only draw.

/// A `nav` entry's status: a short figure in a tone, drawn where its count goes.
public struct UiStatus: Equatable, Hashable, Sendable {
    /// The most characters a status shows.
    public static let most = 12

    public var text: String
    public var tone: String?

    public init(text: String, tone: String? = nil) {
        self.text = text
        self.tone = tone
    }

    /// A contribution's `status`; nil without text.
    public init?(_ json: JSON) {
        guard let text = json["text"].string?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        self.text = String(text.prefix(Self.most))
        tone = json["tone"].string
    }

    /// Whether a dot of its tone goes before it: it asks for the owner, or is past that.
    public var dot: Bool { tone == "ask" || tone == "alarm" }
}

/// A `meter`: a title, its figure at the end of the line, a thin bar filled to
/// `value`, and a quieter caption; `compact` is a section's title-line gauge.
public struct UiMeter: Equatable, Sendable {
    public var title: String
    /// From 0 to 1.
    public var value: Double
    public var text: String?
    public var caption: String?
    public var tone: String?
    public var compact: Bool

    public init(_ node: JSON) {
        title = node["title"].string ?? ""
        let value = node["value"].number ?? 0
        self.value = value.isFinite ? min(max(value, 0), 1) : 0
        text = node["text"].string.flatMap { $0.isEmpty ? nil : $0 }
        caption = node["caption"].string.flatMap { $0.isEmpty ? nil : $0 }
        tone = node["tone"].string
        compact = node["style"] == "compact"
    }

    /// What it says to a screen reader: its title and its figure, else the percent.
    public var spoken: String { "\(title), \(text ?? "\(Int((value * 100).rounded()))%")" }
}

/// A `sparkline`: a calm line (or `bars`, one per point) of at most 240
/// points, oldest first, scaled to `max` or the largest point; a `null` is a gap.
public struct UiSparkline: Equatable, Sendable {
    /// The most points a sparkline draws: its newest.
    public static let most = 240

    public var title: String?
    public var points: [Double?]
    public var max: Double?
    public var bars: Bool
    public var text: String?
    public var caption: String?
    public var tone: String?

    public init(_ node: JSON) {
        title = node["title"].string.flatMap { $0.isEmpty ? nil : $0 }
        points = (node["points"].array ?? []).suffix(Self.most).map { point in
            point.number.flatMap { $0.isFinite ? $0 : nil }
        }
        max = node["max"].number.flatMap { $0.isFinite && $0 > 0 ? $0 : nil }
        bars = node["style"] == "bars"
        text = node["text"].string.flatMap { $0.isEmpty ? nil : $0 }
        caption = node["caption"].string.flatMap { $0.isEmpty ? nil : $0 }
        tone = node["tone"].string
    }

    /// What the points are scaled to: `max`, else the largest point; 1 when none is above 0.
    public var scale: Double {
        if let max { return max }
        let largest = points.compactMap { $0 }.max() ?? 0
        return largest > 0 ? largest : 1
    }

    /// Each point's height from 0 to 1, nil for a gap.
    public var heights: [Double?] {
        let scale = self.scale
        return points.map { point in point.map { Swift.min(Swift.max($0 / scale, 0), 1) } }
    }

    /// The line's unbroken runs: each point's place in the whole and its height, a gap between runs.
    public var runs: [[(index: Int, height: Double)]] {
        var runs: [[(index: Int, height: Double)]] = []
        var run: [(index: Int, height: Double)] = []
        for (index, height) in heights.enumerated() {
            if let height {
                run.append((index, height))
            } else if !run.isEmpty {
                runs.append(run)
                run = []
            }
        }
        if !run.isEmpty { runs.append(run) }
        return runs
    }
}

/// A `table`: a ruled grid of at most 8 columns and 64 rows. `end` columns
/// are figures; `narrow: false` ones hide on a phone; a `muted` row is dimmed.
public struct UiTable: Equatable, Sendable {
    public struct Column: Equatable, Sendable {
        public var label: String
        /// `align: end`: figures, end-aligned in mono.
        public var end: Bool
        /// `narrow: false`: hidden on a phone.
        public var wideOnly: Bool
    }

    /// A cell: a string, or a span with its tone, mono, and faint.
    public struct Cell: Equatable, Sendable {
        public var text: String
        public var tone: String?
        public var mono: Bool
        public var faint: Bool

        public init(_ json: JSON) {
            text = json.string ?? json["text"].string ?? ""
            tone = json["tone"].string
            mono = json["mono"] == true
            faint = json["faint"] == true
        }
    }

    public struct Row: Equatable, Sendable {
        public var cells: [Cell]
        public var muted: Bool
    }

    public static let mostColumns = 8
    public static let mostRows = 64

    public var title: String?
    public var columns: [Column]
    public var rows: [Row]
    public var empty: String?

    public init(_ node: JSON) {
        title = node["title"].string.flatMap { $0.isEmpty ? nil : $0 }
        columns = (node["columns"].array ?? []).prefix(Self.mostColumns).map { column in
            Column(label: column["label"].string ?? "", end: column["align"] == "end", wideOnly: column["narrow"] == false)
        }
        let width = columns.count
        rows = (node["rows"].array ?? []).prefix(Self.mostRows).map { row in
            var cells = (row["cells"].array ?? []).prefix(width).map(Cell.init)
            // A short row's missing cells are blank, so every row fills the grid.
            while cells.count < width { cells.append(Cell(.string(""))) }
            return Row(cells: cells, muted: row["tone"] == "muted")
        }
        empty = node["empty"].string.flatMap { $0.isEmpty ? nil : $0 }
    }

    /// The columns drawn at this width, by their place.
    public func shown(narrow: Bool) -> [Int] {
        columns.indices.filter { !(narrow && columns[$0].wideOnly) }
    }
}
