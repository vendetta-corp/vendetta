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
/// its project and its branch. One line of text, so what comes last is cut first and the host stays.
struct PlaceLine: View {
    var parts: [PlacePart]
    /// The harness, its logo first; nil draws none.
    var provider: String? = nil
    /// The pieces to leave out, where a heading or another line already says them.
    var without: Set<PlacePart.Kind> = []
    var font: Font = Quiet.Fonts.meta
    var logo: CGFloat = 13
    /// Whether a sandbox on another computer says its state; not in a chat's title, whose strip says it.
    var states = true

    var body: some View {
        let shown = parts.filter { !without.contains($0.kind) }
        HStack(spacing: 5) {
            if let provider, !provider.isEmpty { ProviderIcon(provider: provider, size: logo) }
            if let pair = shown.firstIndex(where: { $0.on != nil }) {
                PlacePair(parts: Array(shown[...pair]), rest: Array(shown[(pair + 1)...]), states: states).font(font)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(shown.map { $0.kind == .sandbox ? "sandbox \($0.text)" : $0.text }.joined(separator: ", "))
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

    /// "arch · ⬚ home · vendetta · fix-login"; a host or sandbox that is down in the alarm ink.
    static func text(_ parts: [PlacePart]) -> Text {
        var line = Text(verbatim: "")
        for (at, part) in parts.enumerated() {
            if at > 0 { line = line + Text(verbatim: " · ").foregroundStyle(Quiet.faint) }
            let ink = part.down ? Quiet.alarmInk : Quiet.ink2
            if part.kind == .sandbox { line = line + Text(Image(systemName: "shippingbox")).foregroundStyle(ink) + Text(verbatim: " ") }
            line = line + Text(verbatim: part.text).foregroundStyle(ink)
        }
        return line
    }
}

/// A computer and a sandbox on another one: "desk · ⬚ groceries starting on lab". The three names give way
/// alike: the sandbox's at its end, the computers' in their middle, as those alike differ at their ends. None
/// goes, and the project and branch after them show only where there is room.
private struct PlacePair: View {
    var parts: [PlacePart]
    var rest: [PlacePart]
    var states: Bool

    var body: some View {
        if rest.isEmpty {
            names
        } else {
            let after = Text(verbatim: " · ").foregroundStyle(Quiet.faint) + PlaceLine.text(rest)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 0) { names.fixedSize(); after.lineLimit(1).fixedSize() }
                HStack(spacing: 0) {
                    names.fixedSize()
                    after.lineLimit(1).truncationMode(.tail).frame(minWidth: 56, idealWidth: 56, maxWidth: .infinity, alignment: .leading)
                }
                names
            }
        }
    }

    private var names: some View {
        HStack(spacing: 0) {
            ForEach(parts, id: \.kind) { part in
                let ink = part.down ? Quiet.alarmInk : Quiet.ink2
                if part.kind != parts.first?.kind { word(" · ", Quiet.faint) }
                if part.kind == .sandbox {
                    Image(systemName: "shippingbox").foregroundStyle(ink).padding(.trailing, 3).accessibilityHidden(true)
                }
                name(part.name, ink, cut: part.kind == .sandbox ? .tail : .middle)
                if states, let state = part.word { word(" " + state, ink) }
                if let on = part.on {
                    word(" on ", Quiet.ink2)
                    name(on, Quiet.ink2)
                }
            }
        }
    }

    private func name(_ text: String, _ ink: Color, cut: Text.TruncationMode = .middle) -> some View {
        Text(verbatim: text).foregroundStyle(ink).lineLimit(1).truncationMode(cut)
    }

    private func word(_ text: String, _ ink: Color) -> some View {
        Text(verbatim: text).foregroundStyle(ink).lineLimit(1).fixedSize()
    }
}
