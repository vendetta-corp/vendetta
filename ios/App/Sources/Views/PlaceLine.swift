import SwiftUI
import VendettaKit

/// Its one view at its own width up to `width`, where it is cut.
struct AtMost: Layout {
    var width: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let view = subviews.first else { return .zero }
        let own = view.sizeThatFits(.unspecified)
        return own.width <= width ? own : view.sizeThatFits(ProposedViewSize(width: width, height: proposal.height))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }

    func explicitAlignment(of guide: VerticalAlignment, in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGFloat? {
        subviews.first.map { bounds.minY + $0.dimensions(in: ProposedViewSize(bounds.size))[guide] }
    }
}

/// Where an agent runs and on what, in words: its harness's logo, its host, its sandbox behind a box,
/// its project and its branch. One line of text, so what comes last is cut first and the host stays; one that
/// names two computers is cut so that both stay (`FittedPlace`), and in large letters takes the lines it needs.
struct PlaceLine: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .footnote) private var meta: CGFloat = 13
    var parts: [PlacePart]
    /// The harness, its logo first; nil draws none.
    var provider: String? = nil
    /// The pieces to leave out, where a heading or another line already says them.
    var without: Set<PlacePart.Kind> = []
    /// Its size in points; nil, a row's.
    var size: CGFloat? = nil
    var logo: CGFloat = 13
    /// A chat's title: always one line, over a message box that says the state too.
    var title = false

    var body: some View {
        let shown = parts.filter { !without.contains($0.kind) }
        let font = size.map { Font.system(size: $0) } ?? Quiet.Fonts.meta
        let pair = shown.contains { $0.on != nil }
        let wraps = pair && !title && typeSize.isAccessibilitySize
        HStack(alignment: wraps ? .firstTextBaseline : .center, spacing: 5) {
            if let provider, !provider.isEmpty { ProviderIcon(provider: provider, size: logo) }
            if wraps {
                Self.text(shown).font(font).lineLimit(nil).fixedSize(horizontal: false, vertical: true)
            } else if pair {
                FittedPlace(parts: shown, size: size ?? meta, title: title)
            } else {
                Self.text(shown)
                    .font(font)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("place-line")
    }

    /// "arch · ⬚ home · vendetta · fix-login"; a host or sandbox that is down in the alarm ink, not the computer it is on.
    static func text(_ parts: [PlacePart], ink: Color = Quiet.ink2) -> Text {
        var line = Text(verbatim: "")
        for (at, part) in parts.enumerated() {
            if at > 0 { line = line + Text(verbatim: " · ").foregroundStyle(Quiet.faint) }
            let own = part.down ? Quiet.alarmInk : ink
            if part.kind == .sandbox { line = line + Text(Image(systemName: "shippingbox")).foregroundStyle(own) + Text(verbatim: " ") }
            let on = part.on.map { " on \($0)" } ?? ""
            line = line + Text(verbatim: String(part.text.dropLast(on.count))).foregroundStyle(own) + Text(verbatim: on).foregroundStyle(ink)
        }
        return line
    }
}

/// A line that names a sandbox on another computer, cut to the room it has: the kit decides what gives way
/// (`place_fit`), here each letter is measured. Read aloud it is always whole.
struct FittedPlace: View {
    var parts: [PlacePart]
    /// Its size in points, as large as it is drawn.
    var size: CGFloat
    var weight: UIFont.Weight = .regular
    var ink: Color = Quiet.ink2
    var title = false

    var body: some View {
        let font = UIFont.systemFont(ofSize: size, weight: weight)
        let whole = PlaceLetters.whole(parts, font: font)
        // Unseen, it gives the line its height and baseline, and the room the whole line needs, up to what there is.
        PlaceLine.text(parts, ink: ink).font(Font(font)).lineLimit(1).hidden()
            .frame(minWidth: 0, idealWidth: whole, maxWidth: whole, alignment: .leading)
            .overlay {
                GeometryReader { room in
                    // Letters so large that even the shortest is too long lose its end.
                    PlaceLine.text(PlaceLetters.cut(parts, font: font, room: room.size.width, title: title), ink: ink)
                        .font(Font(font)).lineLimit(1).truncationMode(.tail)
                        .frame(width: room.size.width, alignment: .leading)
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(parts.map { $0.kind == .sandbox ? "sandbox \($0.text)" : $0.text }.joined(separator: ", "))
    }
}

/// How wide each letter is, by its font, and the lines cut to them: each is worked out once.
@MainActor private enum PlaceLetters {
    private static var widths: [UIFont: [String: Double]] = [:]
    private static var kept: [PlacePart.Fit: [PlacePart]] = [:]

    /// How wide the line is when nothing is cut, in whole points.
    static func whole(_ parts: [PlacePart], font: UIFont) -> CGFloat {
        let (advances, box) = measured(parts, font: font)
        let words = parts.map(\.text).joined(separator: " · ").reduce(0.0) { $0 + (advances[String($1)] ?? 0) }
        return (words + box * Double(parts.count { $0.kind == .sandbox })).rounded(.up)
    }

    static func cut(_ parts: [PlacePart], font: UIFont, room: CGFloat, title: Bool) -> [PlacePart] {
        let (advances, box) = measured(parts, font: font)
        let fit = PlacePart.Fit(parts: parts, room: room.rounded(.down), advances: advances, box: box, title: title)
        if let done = kept[fit] { return done }
        if kept.count >= 512 { kept.removeAll() }
        let cut = fit.cut
        kept[fit] = cut
        return cut
    }

    /// The width of each letter of `parts`, and of a sandbox's box with the space after it.
    private static func measured(_ parts: [PlacePart], font: UIFont) -> (advances: [String: Double], box: Double) {
        var known = widths[font] ?? [:]
        var advances: [String: Double] = [:]
        for letter in Set(" · … on " + parts.map(\.text).joined()) {
            let letter = String(letter)
            let width = known[letter] ?? Double((letter as NSString).size(withAttributes: [.font: font]).width)
            (known[letter], advances[letter]) = (width, width)
        }
        widths[font] = known
        let box = UIImage(systemName: "shippingbox", withConfiguration: UIImage.SymbolConfiguration(font: font))?.size.width ?? font.pointSize * 1.3
        return (advances, box + (advances[" "] ?? 0))
    }
}
