import SwiftUI

/// The chevron before a line of a chat that opens what is under it, down while open.
struct LineChevron: View {
    let open: Bool

    var body: some View {
        Image(systemName: "chevron.right")
            .symbolSize(10, .semibold)
            .foregroundStyle(Quiet.muted)
            .rotationEffect(.degrees(open ? 90 : 0))
            .frame(minWidth: 10)
            .accessibilityHidden(true)
    }
}

/// What is over in a chat, as one quiet line: its mark, how it ended, then about what. Tapped,
/// it opens to what it was; without `toggle` it says all there is, on as many lines as it takes.
struct QuietLine: View {
    /// An outlined symbol, in the colour of how it ended.
    let symbol: String
    var tone: Color = Quiet.muted
    let lead: String
    var what = ""
    /// What was picked, which keeps its room beside a long `what`.
    var pick: String?
    /// How many more were answered with it.
    var more = 0
    var open = false
    var toggle: (() -> Void)?
    @Environment(\.chatScroll) private var scroll
    @Environment(\.chatRowID) private var rowID
    @Environment(\.dynamicTypeSize) private var type
    /// On the canvas, nothing takes a touch.
    @Environment(\.staticMessages) private var staticMessages

    var body: some View {
        if let toggle, !staticMessages {
            Button {
                Haptics.select()
                scroll?.holdPlace(in: rowID)
                withAnimation(.quietMotion) { toggle() }
            } label: {
                line
            }
            .buttonStyle(.plain)
        } else {
            line
        }
    }

    /// Large letters, and a line nothing opens, wrap instead of being cut.
    private var wraps: Bool { type.isAccessibilitySize || toggle == nil }

    private var line: some View {
        HStack(alignment: wraps ? .firstTextBaseline : .center, spacing: 6) {
            if toggle != nil, !staticMessages { LineChevron(open: open) }
            Image(systemName: symbol)
                .symbolSize(13)
                .foregroundStyle(tone)
                .accessibilityHidden(true)
            if wraps {
                (Text(lead).fontWeight(.medium) + Text(rest.isEmpty ? "" : " " + rest))
                    .unhyphenated()
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                Text(lead).fontWeight(.medium).fixedSize()
                if !what.isEmpty { Text(what).lineLimit(1) }
                if let pick {
                    if !what.isEmpty { Text("·") }
                    Text(pick).foregroundStyle(Quiet.ink).lineLimit(1)
                }
                if more > 0 { Text("+\(more)").monospacedDigit().fixedSize() }
            }
        }
        .font(.footnote)
        .foregroundStyle(Quiet.ink2)
        .frame(maxWidth: .infinity, minHeight: 32, alignment: .leading)
        .tapArea(above: 3, below: 3)
    }

    private var rest: String {
        [what, pick ?? ""].filter { !$0.isEmpty }.joined(separator: " · ") + (more > 0 ? " +\(more)" : "")
    }
}
