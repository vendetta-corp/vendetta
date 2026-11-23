import VendettaKit
import SwiftUI

extension AlertSound {
    /// Only the alarm is coloured, in the alarm tone; the calmer sounds are ink.
    var tint: Color {
        switch self {
        case .ping, .chime, .bell: Quiet.ink2
        case .alarm: Quiet.alarm
        }
    }
}

extension Message {
    /// What sounded a root-chat alert or timer, as its card says it: "From
    /// bambu-watch-p1p". Not a link: a process or plugin has no chat. An
    /// agent's own alerts are in its chat and carry none.
    var alertSource: String? {
        guard from != .owner, alert != nil || timer != nil, let origin else { return nil }
        return "From \(origin.name ?? (origin.kind == .process ? "a process" : "a plugin"))"
    }
}

extension View {
    /// A top overlay over the navigation stack, below the status bar and the
    /// island: the stack spans the whole screen, so the overlay starts at its
    /// top edge, padded by the window's top safe area.
    func belowStatusBar() -> some View {
        padding(.top, UIApplication.shared.windowTopInset).ignoresSafeArea(edges: .top)
    }
}

extension UIApplication {
    /// The key window's top safe area: the status bar and the island.
    var windowTopInset: CGFloat {
        connectedScenes.lazy.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first?.safeAreaInsets.top ?? 0
    }
}

/// A bell in a neutral circle, as a row's mark; red only for the alarm.
struct AlertIcon: View {
    let sound: AlertSound
    var size: CGFloat = 34

    var body: some View {
        Image(systemName: "bell")
            .font(.system(size: size * 0.42, weight: .medium))
            .foregroundStyle(sound.tint)
            .frame(width: size, height: size)
            .background(Quiet.paper3, in: Circle())
    }
}

/// An agent's alert in its chat: a bell and its text. Tapping the bell plays
/// its sound again.
struct AlertBubble: View {
    @Environment(AppModel.self) private var model
    let message: Message

    var body: some View {
        let sound = message.alert ?? .ping
        HStack(spacing: 10) {
            Button { model.alerts.play(sound) } label: { AlertIcon(sound: sound) }
                .buttonStyle(.plain)
                .accessibilityLabel("Play the alert's sound")
            VStack(alignment: .leading, spacing: 2) {
                RichText(Linkify.plain(message.text))
                    .font(Quiet.Fonts.rowTitle)
                    .foregroundStyle(Quiet.ink)
                MetaLine("Alert", sound.label, message.alertSource)
            }
        }
        .padding(.leading, 10)
        .padding(.trailing, 14)
        .padding(.vertical, 9)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
        .accessibilityElement(children: .combine)
        .accessibilityLabel(["Alert: \(message.text)", message.alertSource].compactMap { $0 }.joined(separator: ", "))
        .accessibilityIdentifier("alert-row")
    }
}

/// An agent's alert over a screen that hides its chat; a tap opens the chat,
/// and it leaves by itself or with a swipe up.
struct AlertBannerView: View {
    @Environment(AppModel.self) private var model
    /// Closes the screen it shows over before the chat opens, as a page full screen.
    var leave: (() -> Void)? = nil
    /// Over the navigation stack, which spans the whole screen.
    var overStack = false

    var body: some View {
        if overStack { banner.belowStatusBar() } else { banner }
    }

    @ViewBuilder private var banner: some View {
        if let notice = model.alertNotice {
            let sound = notice.message.alert ?? .ping
            Button {
                Haptics.select()
                leave?()
                model.alertNotice = nil
                model.show(.topic(notice.message.topic))
            } label: {
                HStack(spacing: 12) {
                    AlertIcon(sound: sound, size: 38)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(notice.chat)
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(Quiet.muted)
                            .lineLimit(1)
                        Text(notice.message.text)
                            .font(Quiet.Fonts.rowTitle)
                            .foregroundStyle(Quiet.ink)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                    }
                    Spacer(minLength: 0)
                }
                .padding(12)
                // Flat and opaque, outlined by a hairline: no glass and no shadow.
                .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Quiet.rule2, lineWidth: 1))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(.horizontal, 12)
            .padding(.top, 6)
            .frame(maxWidth: 560)
            .transition(.opacity)
            .simultaneousGesture(
                DragGesture(minimumDistance: 12).onEnded { value in
                    if value.translation.height < -16 { withAnimation(.quietMotion) { model.alertNotice = nil } }
                }
            )
            .task(id: notice.id) {
                try? await Task.sleep(nanoseconds: 8_000_000_000)
                guard !Task.isCancelled, model.alertNotice?.id == notice.id else { return }
                withAnimation(.quietMotion) { model.alertNotice = nil }
            }
            .accessibilityElement(children: .combine)
            .accessibilityLabel("Alert, \(notice.chat): \(notice.message.text)")
            .accessibilityHint("Opens the chat")
            .accessibilityIdentifier("alert-banner")
        }
    }
}
