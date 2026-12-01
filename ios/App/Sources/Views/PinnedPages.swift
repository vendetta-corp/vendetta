import VendettaKit
import SwiftUI

/// The pages pinned to a chat, under its header, as Telegram shows pinned
/// messages: one opens at a tap; several show their count and the newest,
/// and a tap lists them all. Its height never changes with what it shows, so
/// the messages below stay where they are.
struct PinnedPagesBar: View {
    let pins: [PagePin]
    var expanded: Bool
    var tap: () -> Void
    var unpin: (PagePin) -> Void

    var body: some View {
        let newest = pins[pins.count - 1]
        Button {
            Haptics.select()
            tap()
        } label: {
            HStack(spacing: 10) {
                PinTicks(count: pins.count)
                VStack(alignment: .leading, spacing: 1) {
                    Text(pins.count == 1 ? "Pinned page" : "\(pins.count) pinned pages")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.tint)
                        .lineLimit(1)
                    Text(newest.title)
                        .font(.subheadline)
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                }
                Spacer(minLength: 0)
                Image(systemName: pins.count == 1 ? "arrow.up.left.and.arrow.down.right" : "chevron.down")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(.secondary)
                    .rotationEffect(.degrees(expanded ? 180 : 0))
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 6)
            .frame(minHeight: 48)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .background(.bar)
        .overlay(alignment: .bottom) { Divider() }
        .contextMenu {
            ForEach(pins.reversed()) { pin in
                Button(role: .destructive) { unpin(pin) } label: {
                    Label(pins.count == 1 ? "Unpin" : "Unpin \(pin.title)", systemImage: "pin.slash")
                }
            }
            if pins.count == 1 { HomeScreenButton(page: newest.page) }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(pins.count == 1 ? "Pinned page, \(newest.title)" : "\(pins.count) pinned pages, newest \(newest.title)")
        .accessibilityHint(pins.count == 1 ? "Opens the page" : expanded ? "Hides the list" : "Lists them")
        .accessibilityIdentifier("pinned-pages")
    }
}

/// Telegram's mark for pinned messages: one line, or a segment for each of
/// the first few with the newest lit.
struct PinTicks: View {
    var count: Int
    static let height: CGFloat = 32

    var body: some View {
        let shown = min(max(count, 1), 4)
        VStack(spacing: 2) {
            ForEach(0..<shown, id: \.self) { index in
                Capsule()
                    .fill(index == shown - 1 ? Color.app : Color.app.opacity(0.3))
            }
        }
        .frame(width: 3, height: Self.height)
        .accessibilityHidden(true)
    }
}

/// Every page pinned to a chat, newest first, opened from its bar: tap one to
/// open it, or unpin it. It lies over the messages, which never move for it.
struct PinnedPagesList: View {
    @Environment(AppModel.self) private var model
    let topic: String
    let pins: [PagePin]
    var open: (PagePin) -> Void
    var close: () -> Void

    var body: some View {
        ZStack(alignment: .top) {
            Color.black.opacity(0.2)
                .contentShape(Rectangle())
                .onTapGesture(perform: close)
                .accessibilityLabel("Close the list")
                .accessibilityAddTraits(.isButton)
            VStack(spacing: 0) {
                ForEach(pins.reversed()) { pin in
                    HStack(spacing: 0) {
                        Button {
                            Haptics.select()
                            open(pin)
                        } label: {
                            HStack(spacing: 12) {
                                Image(systemName: "doc.richtext")
                                    .foregroundStyle(.tint)
                                    .frame(width: 28)
                                Text(pin.title)
                                    .font(.body)
                                    .foregroundStyle(.primary)
                                    .lineLimit(1)
                                Spacer(minLength: 0)
                            }
                            .padding(.leading, 16)
                            .frame(minHeight: 50)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .contextMenu { HomeScreenButton(page: pin.page) }
                        .accessibilityIdentifier("pinned-page")
                        Group {
                            if model.pinning.contains(pin.blob) {
                                ProgressView().frame(width: 52, height: 50)
                            } else {
                                Button {
                                    Task { await model.unpin(pin, topic: topic) }
                                } label: {
                                    Image(systemName: "pin.slash")
                                        .foregroundStyle(.secondary)
                                        .frame(width: 52, height: 50)
                                        .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("Unpin \(pin.title)")
                                .accessibilityIdentifier("unpin-page")
                            }
                        }
                    }
                    if pin != pins.first { Divider().padding(.leading, 56) }
                }
            }
            .background(Color(uiColor: .systemBackground))
            .clipShape(UnevenRoundedRectangle(bottomLeadingRadius: 18, bottomTrailingRadius: 18, style: .continuous))
            .shadow(color: .black.opacity(0.15), radius: 12, y: 6)
        }
        .accessibilityIdentifier("pinned-pages-list")
    }
}
