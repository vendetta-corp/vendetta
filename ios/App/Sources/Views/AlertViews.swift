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
        .frame(maxWidth: 520, alignment: .leading)
        .chatCard()
        .accessibilityElement(children: .combine)
        .accessibilityLabel(["Alert: \(message.text)", message.alertSource].compactMap { $0 }.joined(separator: ", "))
        .accessibilityIdentifier("alert-row")
    }
}

/// An agent's alert, or a push for another chat, over a screen that hides its
/// chat; a tap opens the chat, and it leaves by itself or with a swipe up.
struct AlertBannerView: View {
    @Environment(AppModel.self) private var model
    /// Closes the screen it shows over before the chat opens, as a page full screen.
    var leave: (() -> Void)? = nil
    /// Over the navigation stack, which spans the whole screen.
    var overStack = false

    private struct Shown {
        var id: UUID
        var topic: String?
        var messageId: String?
        var chat: String
        var text: String
        /// An alert's sound; nil for a push.
        var sound: AlertSound?
    }

    private var shown: Shown? {
        if let notice = model.alertNotice {
            let message = notice.message
            return Shown(
                id: notice.id, topic: message.topic, messageId: message.id, chat: notice.chat, text: message.text, sound: message.alert ?? .ping)
        }
        if let notice = model.pushNotice {
            return Shown(id: notice.id, topic: notice.topic, messageId: notice.target.message, chat: notice.chat, text: notice.text)
        }
        return nil
    }

    private func clear(_ id: UUID) {
        if model.alertNotice?.id == id { model.alertNotice = nil }
        if model.pushNotice?.id == id { model.pushNotice = nil }
    }

    var body: some View {
        if overStack { banner.belowStatusBar() } else { banner }
    }

    @ViewBuilder private var banner: some View {
        if let shown {
            Button {
                Haptics.select()
                leave?()
                let push = model.pushNotice?.id == shown.id ? model.pushNotice?.target : nil
                clear(shown.id)
                if let push { model.openPush(push) }
                else if let topic = shown.topic { model.show(.topic(topic)) }
                else { model.show(.notices(shown.messageId)) }
            } label: {
                HStack(spacing: 12) {
                    if let sound = shown.sound {
                        AlertIcon(sound: sound, size: 38)
                    } else {
                        Image(systemName: "bubble.left")
                            .font(.system(size: 16, weight: .medium))
                            .foregroundStyle(Quiet.ink2)
                            .frame(width: 38, height: 38)
                            .background(Quiet.paper3, in: Circle())
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        Text(shown.chat)
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(Quiet.muted)
                            .lineLimit(1)
                        Text(shown.text)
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
                    if value.translation.height < -16 { withAnimation(.quietMotion) { clear(shown.id) } }
                }
            )
            .task(id: shown.id) {
                try? await Task.sleep(nanoseconds: shown.sound == nil ? 5_000_000_000 : 8_000_000_000)
                guard !Task.isCancelled else { return }
                withAnimation(.quietMotion) { clear(shown.id) }
            }
            .accessibilityElement(children: .combine)
            .accessibilityLabel("\(shown.sound == nil ? "Message" : "Alert"), \(shown.chat): \(shown.text)")
            .accessibilityHint("Opens the chat")
            .accessibilityIdentifier(shown.sound == nil ? "push-banner" : "alert-banner")
        }
    }
}
