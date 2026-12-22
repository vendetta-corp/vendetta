import SwiftUI

/// Where a day's hours and its timed items stand, in points from the top. An hour is as tall as asked, and
/// taller where what starts in it needs the room.
struct DayHours {
    struct Item {
        var minute: Int
        var height: CGFloat
    }

    static let gap: CGFloat = 4
    /// The top of each hour, and of each item as they came.
    private(set) var hours: [CGFloat] = []
    private(set) var tops: [CGFloat] = []
    private(set) var height: CGFloat = 0
    /// The minutes whose place is set, and where the time after them goes on.
    private var marks: [(minute: Int, top: CGFloat, bottom: CGFloat)] = []

    /// Items beside the hours: what starts at a time stands at its line, and ends before the line an hour on.
    init(beside items: [Item], hour: CGFloat) {
        let starts = items.map(\.minute)
        let minutes = Set((0...24).map { $0 * 60 } + starts + starts.map { $0 + 60 }.filter { $0 <= 24 * 60 }).sorted()
        var tops: [Int: CGFloat] = [:], y: CGFloat = 0, last = 0
        for minute in minutes {
            y += CGFloat(minute - last) / 60 * hour
            for item in items where item.minute + 60 <= minute { y = max(y, (tops[item.minute] ?? 0) + item.height + Self.gap) }
            tops[minute] = y
            last = minute
            marks.append((minute, y, y))
        }
        hours = (0..<24).map { tops[$0 * 60] ?? 0 }
        self.tops = starts.map { tops[$0] ?? 0 }
        height = zip(self.tops, items).map { $0 + $1.height }.reduce(y, max)
    }

    /// Items between the hours, each on lines of its own and none beside another. In the order of their times.
    init(between items: [Item], hour: CGFloat, label: CGFloat) {
        var free: CGFloat = 0
        for index in 0..<24 {
            let top = max(free, (hours.last ?? -hour) + hour)
            hours.append(top)
            free = top + label + Self.gap
            marks.append((index * 60, top, free - Self.gap / 2))
            for item in items where item.minute / 60 == index {
                let place = max(free, top + CGFloat(item.minute % 60) / 60 * hour)
                tops.append(place)
                free = place + item.height + Self.gap
                marks.append((item.minute, place - Self.gap / 2, free - Self.gap / 2))
            }
        }
        height = max(free, (hours.last ?? 0) + hour)
        marks.append((24 * 60, height, height))
    }

    /// Where a time stands: in proportion between what is set before and after it, in the gap beside an item between the hours.
    func place(_ minute: Int) -> CGFloat {
        guard let at = marks.lastIndex(where: { $0.minute <= minute }) else { return 0 }
        guard at + 1 < marks.count else { return marks[at].bottom }
        let (from, to) = (marks[at], marks[at + 1])
        return from.bottom + CGFloat(minute - from.minute) / CGFloat(to.minute - from.minute) * (to.top - from.bottom)
    }
}

/// A day's hours on their lines, its items and the line of the time now, each placed by its own time.
struct DayGrid: Layout {
    enum Part: LayoutValueKey {
        case hour, now(Int), item(minute: Int, column: Int, of: Int)
        static let defaultValue = Part.hour
    }

    /// An hour's height beside its items; between them it is twice its label's.
    var hour: CGFloat
    /// The hours' column with the gap after it.
    var lead: CGFloat
    /// How far an hour's label stands above its line.
    var rise: CGFloat
    /// An item's own height; nil gives each what its words need, beside the hours four fifths of one at least.
    var itemHeight: CGFloat?
    /// Items on lines of their own between the hours, across the whole width.
    var between: Bool

    private struct Plan {
        var hours: DayHours
        var heights: [CGFloat]
    }

    private func frame(_ column: Int, of count: Int, in width: CGFloat) -> (x: CGFloat, width: CGFloat) {
        if between { return (0, width) }
        let share = (width - lead - 8) / CGFloat(count)
        return (lead + 4 + share * CGFloat(column), max(0, share - 4))
    }

    private func plan(_ width: CGFloat, _ subviews: Subviews) -> Plan {
        let items = subviews.compactMap { view -> DayHours.Item? in
            guard case .item(let minute, let column, let count) = view[Part.self] else { return nil }
            let room = frame(column, of: count, in: width).width
            let own = itemHeight ?? view.sizeThatFits(ProposedViewSize(width: room, height: nil)).height
            return .init(minute: minute, height: between ? own : itemHeight ?? max(own, hour * 0.8))
        }
        guard between else { return Plan(hours: DayHours(beside: items, hour: hour), heights: items.map(\.height)) }
        let label = subviews.first { if case .hour = $0[Part.self] { true } else { false } }?
            .sizeThatFits(ProposedViewSize(width: width, height: nil)).height ?? 0
        return Plan(hours: DayHours(between: items, hour: label * 2, label: label), heights: items.map(\.height))
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? 0
        return CGSize(width: width, height: plan(width, subviews).hours.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let plan = plan(bounds.width, subviews)
        var hours = plan.hours.hours.makeIterator()
        var items = zip(plan.hours.tops, plan.heights).makeIterator()
        for view in subviews {
            switch view[Part.self] {
            case .hour:
                guard let y = hours.next() else { continue }
                view.place(at: CGPoint(x: bounds.minX, y: bounds.minY + y - rise), proposal: ProposedViewSize(width: bounds.width, height: nil))
            case .now(let minute):
                let x = between ? 0 : lead
                view.place(
                    at: CGPoint(x: bounds.minX + x, y: bounds.minY + plan.hours.place(minute)),
                    proposal: ProposedViewSize(width: bounds.width - x, height: nil))
            case .item(_, let column, let count):
                guard let (y, height) = items.next() else { continue }
                let (x, width) = frame(column, of: count, in: bounds.width)
                view.place(at: CGPoint(x: bounds.minX + x, y: bounds.minY + y), proposal: ProposedViewSize(width: width, height: height))
            }
        }
    }
}
