import HomePins
import SwiftUI
import VendettaKit

/// Add to Home Screen, or Remove from Home Screen, for a page's menu.
struct HomeScreenButton: View {
    @Environment(AppModel.self) private var model
    let page: String

    var body: some View {
        if model.isOnHomeScreen(page) {
            Button(role: .destructive) { Task { await model.removeFromHomeScreen(page) } } label: {
                Label("Remove from Home Screen", systemImage: "minus.square")
            }
            .accessibilityIdentifier("page-home-remove")
        } else {
            Button { Task { await model.addToHomeScreen(page) } } label: {
                Label("Add to Home Screen", systemImage: "plus.square.on.square")
            }
            .accessibilityIdentifier("page-home-add")
        }
    }
}

/// A Home Screen pin opened by its link (`vendetta://pin/PAGE`): the page full screen as
/// the chat's viewer shows it, live, sending to its chat, without the chat around it.
struct HomePinScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let page: String
    /// What `open` said, for a page the pins do not hold (yet).
    @State private var opened: Result<PageView.Opened, PageOpenFailure>?

    /// The page and its chat: the pin's, else `open`'s.
    private var resolved: (page: PageRef, topic: String?)? {
        if let pin = model.homePin(page) { return (PageRef(blob: pin.blob, title: pin.title, page: page), pin.topic) }
        if case .success(let found)? = opened { return (PageRef(blob: found.blob, title: found.title, page: page), found.topic) }
        return nil
    }

    var body: some View {
        Group {
            if let resolved {
                PageViewer(page: resolved.page, topic: resolved.topic, pinned: true)
                    // A rewritten page is new content: it loads again.
                    .id(resolved.page.blob)
            } else {
                NavigationStack {
                    Group {
                        if case .failure(let failure)? = opened {
                            Label(failure.message, systemImage: "exclamationmark.triangle")
                                .foregroundStyle(Quiet.muted)
                                .accessibilityIdentifier("pin-failed")
                        } else {
                            ProgressView()
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Quiet.paper)
                    .navigationTitle(PageCard.title(page))
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("Done") { dismiss() }.accessibilityIdentifier("pin-close")
                        }
                    }
                }
            }
        }
        .accessibilityIdentifier("pin-screen")
        // Asked again whenever the link comes back before it opened.
        .task(id: model.link == .online) {
            guard model.link == .online, model.homePin(page) == nil, (try? opened?.get()) == nil else { return }
            opened = await model.openPage(named: page)
        }
    }
}

/// A pin's icon: its symbol on the quiet circle rows use.
struct HomePinMark: View {
    let pin: WireHomePin

    var body: some View {
        RowMark(state: nil, symbol: AppModel.homeSymbol(pin))
    }
}

/// Settings → Home Screen: the pins every device shares, each opening its page; Remove
/// takes one off. The widget shows them.
struct HomePinsView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        List {
            if model.homePins.isEmpty {
                Text("Nothing pinned yet. In a page's or app's menu, choose Add to Home Screen.")
                    .font(Quiet.Fonts.rowSecondary)
                    .foregroundStyle(Quiet.muted)
                    .padding(.vertical, 12)
                    .quietSettingsRow(separator: false)
                    .accessibilityIdentifier("home-pins-empty")
            }
            ForEach(model.homePins, id: \.page) { pin in
                row(pin).quietSettingsRow()
            }
            Text("Add the Vendetta widget to your Home Screen or Lock Screen to open these with one tap.")
                .font(Quiet.Fonts.meta)
                .foregroundStyle(Quiet.muted)
                .padding(.vertical, 12)
                .quietSettingsRow(separator: false)
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle("Home Screen")
        .accessibilityIdentifier("home-pins")
    }

    private func row(_ pin: WireHomePin) -> some View {
        HStack(spacing: Quiet.Metrics.markGap) {
            Button {
                Haptics.select()
                model.openHomePin(pin.page)
            } label: {
                HStack(spacing: Quiet.Metrics.markGap) {
                    HomePinMark(pin: pin)
                    VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                        Text(pin.title)
                            .font(Quiet.Fonts.rowTitle)
                            .foregroundStyle(Quiet.ink)
                            .lineLimit(1)
                        if let glance = pin.glance {
                            Text(glance)
                                .font(Quiet.Fonts.rowSecondary)
                                .foregroundStyle(Quiet.ink2)
                                .lineLimit(1)
                        }
                    }
                    Spacer(minLength: 0)
                }
                .frame(minHeight: Quiet.Metrics.row2)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("home-pin-open-\(pin.page)")
            if model.homePinning.contains(pin.page) {
                ProgressView().frame(width: 44, height: 44)
            } else {
                Button {
                    Task { await model.removeFromHomeScreen(pin.page) }
                } label: {
                    Image(systemName: "minus.circle")
                        .foregroundStyle(Quiet.muted)
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Remove \(pin.title) from Home Screen")
                .accessibilityIdentifier("home-pin-remove-\(pin.page)")
            }
        }
    }
}
