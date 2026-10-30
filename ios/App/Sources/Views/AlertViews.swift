import MuxscopeKit
import SwiftUI

extension AlertSound {
    /// Calm to urgent: the alarm is red.
    var tint: Color {
        switch self {
        case .ping: .blue
        case .chime: .teal
        case .bell: .orange
        case .alarm: .red
        }
    }
}

/// A bell on its sound's color.
struct AlertIcon: View {
    let sound: AlertSound
    var size: CGFloat = 34

    var body: some View {
        Image(systemName: "bell.fill")
            .font(.system(size: size * 0.45, weight: .semibold))
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(sound.tint.gradient, in: Circle())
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
                    .font(.body.weight(.semibold))
                Text("Alert · \(sound.label)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.leading, 10)
        .padding(.trailing, 14)
        .padding(.vertical, 9)
        .background(sound.tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(sound.tint.opacity(0.5), lineWidth: 1))
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Alert: \(message.text)")
        .accessibilityIdentifier("alert-row")
    }
}

/// An agent's alert over a screen that hides its chat; a tap opens the chat,
/// and it leaves by itself or with a swipe up.
struct AlertBannerView: View {
    @Environment(AppModel.self) private var model
    /// Closes the screen it shows over before the chat opens, as a page full screen.
    var leave: (() -> Void)? = nil

    var body: some View {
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
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                        Text(notice.message.text)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.primary)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                    }
                    Spacer(minLength: 0)
                }
                .padding(12)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 22, style: .continuous).strokeBorder(sound.tint.opacity(0.5), lineWidth: 1))
                .shadow(color: .black.opacity(0.18), radius: 14, y: 4)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(.horizontal, 12)
            .padding(.top, 6)
            .frame(maxWidth: 560)
            .transition(.move(edge: .top).combined(with: .opacity))
            .simultaneousGesture(
                DragGesture(minimumDistance: 12).onEnded { value in
                    if value.translation.height < -16 { withAnimation(.snappy) { model.alertNotice = nil } }
                }
            )
            .task(id: notice.id) {
                try? await Task.sleep(nanoseconds: 8_000_000_000)
                guard !Task.isCancelled, model.alertNotice?.id == notice.id else { return }
                withAnimation(.snappy) { model.alertNotice = nil }
            }
            .accessibilityElement(children: .combine)
            .accessibilityLabel("Alert from \(notice.chat): \(notice.message.text)")
            .accessibilityHint("Opens the chat")
            .accessibilityIdentifier("alert-banner")
        }
    }
}
