import ImageIO
import SwiftUI
import UniformTypeIdentifiers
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

/// A kind of run's own mark, in the text's colour: the plugin's PNG, of which only the shape is drawn. A rack where it is
/// no picture of a mark's size.
struct RunMark: View {
    var run: WireRunKind
    /// Its side at the standard text size.
    var size: CGFloat = 12
    /// Whether it grows with the text; not where it stands in a column of symbols that keep their size.
    var grows = true
    @ScaledMetric(relativeTo: .footnote) private var scale: CGFloat = 1

    /// Each kind's mark as last read, with the PNG it is of: rows draw it without decoding it again.
    private static var read: [String: (png: String, image: UIImage?)] = [:]

    static func image(_ run: WireRunKind) -> UIImage? {
        if let known = read[run.kind], known.png == run.png { return known.image }
        let image = decode(run.png)
        read[run.kind] = (run.png, image)
        return image
    }

    /// Its size is read first: a few KB can claim a picture that fills the memory.
    private static func decode(_ png: String) -> UIImage? {
        guard let data = Data(base64Encoded: png), let source = CGImageSourceCreateWithData(data as CFData, nil),
            CGImageSourceGetType(source) as String? == UTType.png.identifier,
            let facts = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
            let width = facts[kCGImagePropertyPixelWidth] as? Int, let height = facts[kCGImagePropertyPixelHeight] as? Int,
            (1...256).contains(width), (1...256).contains(height), let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
        else { return nil }
        let mark = UIImage(cgImage: image)
        return mark.preparingForDisplay() ?? mark
    }

    var body: some View {
        let side = grows ? size * scale : size
        Group {
            if let image = Self.image(run) {
                Image(uiImage: image).renderingMode(.template).resizable().interpolation(.high).scaledToFit()
            } else {
                Image(systemName: "server.rack").resizable().scaledToFit()
            }
        }
        .frame(width: side, height: side)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(run.name)
        .accessibilityAddTraits(.isImage)
    }
}

/// Where an agent runs and on what, in words: its harness's logo, its host, a run's behind its mark, its sandbox behind a box,
/// its project and its branch. One line of text, so what comes last is cut first and the host stays.
struct PlaceLine: View {
    var parts: [PlacePart]
    /// The harness, its logo first; nil draws none.
    var provider: String? = nil
    /// The pieces to leave out, where a heading or another line already says them.
    var without: Set<PlacePart.Kind> = []
    var font: Font = Quiet.Fonts.meta
    var logo: CGFloat = 13

    var body: some View {
        let shown = parts.filter { !without.contains($0.kind) }
        HStack(spacing: 5) {
            if let provider, !provider.isEmpty { ProviderIcon(provider: provider, size: logo) }
            // The host is the line's first piece.
            if let run = shown.first?.run { RunMark(run: run, size: logo - 1).foregroundStyle(Quiet.ink2) }
            Self.text(shown)
                .font(font)
                .lineLimit(1)
                .truncationMode(.tail)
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
