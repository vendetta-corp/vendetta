import SwiftUI
import UIKit
import VendettaKit

/// Hold to record and release to send; slide left to cancel, or up to lock and
/// keep recording without holding. In a locked recording the button sends.
/// While held, a large button follows the finger, the cancel
/// hint slides with it, and the lock above closes as the finger nears it.
struct VoiceButton: View {
    let recorder: VoiceRecorder
    @Binding var cancelling: Bool
    @Binding var slide: CGFloat
    /// The seconds this recording may take; nil for Vendetta's whole limit.
    var limit: Int? = nil
    /// At rest, a disc of the message box's row.
    var boxed = false
    /// Called with the recording when it ends, by hand or at its limit.
    var send: (OutgoingAttachment) -> Void
    @State private var press: Press?
    /// This button started the recording under way, so its limit ends here.
    @State private var owns = false
    /// Where the held button sits, relative to its place: under the finger.
    @State private var offset: CGSize = .zero
    @Environment(AppModel.self) private var model

    static let cancelDistance: CGFloat = 120
    static let lockDistance: CGFloat = 100
    static let tapDuration: TimeInterval = 0.3

    /// One finger-down to finger-up.
    struct Press {
        var began = Date()
        /// The press started on a locked recording: releasing sends it.
        var sendsLocked = false
        /// Cancelled or locked mid-gesture: releasing does nothing more.
        var settled = false
    }

    private var holding: Bool { press != nil && !(press?.sendsLocked ?? false) && !recorder.locked }
    /// How far the finger has slid toward locking, 0 to 1.
    private var lift: CGFloat { min(1, max(0, -offset.height / Self.lockDistance)) }
    @ScaledMetric(relativeTo: .title) private var base: CGFloat = 34

    var body: some View {
        let base = min(base, 56)
        let big = min(base * 2.6, 96)
        let tint = cancelling ? Quiet.alarm : Color.app
        // While held, the large button and the lock draw beyond the small one's bounds.
        ZStack {
            if holding {
                LockHint(progress: lift)
                    .offset(y: -big - 34)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                ZStack {
                    Circle()
                        .fill(tint.opacity(0.22))
                        .frame(width: big * 1.3, height: big * 1.3)
                        .scaleEffect(0.8 + CGFloat(recorder.level) * 0.6)
                        .animation(.easeOut(duration: 0.12), value: recorder.level)
                    Circle()
                        .fill(tint)
                        .frame(width: big, height: big)
                    Image(systemName: "mic.fill")
                        .font(.system(size: big * 0.36, weight: .semibold))
                        .foregroundStyle(cancelling ? .white : Color.onApp)
                }
                .offset(offset)
                .transition(.scale(scale: base / big).combined(with: .opacity))
            } else if boxed {
                // Locked, it sends: filled as Send is.
                Circle()
                    .fill(recorder.locked ? Color.app : Quiet.paper3)
                    .frame(width: 34, height: 34)
                Image(systemName: recorder.locked ? "arrow.up" : "mic")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(recorder.locked ? Color.onApp : Quiet.ink)
                    .contentTransition(.symbolEffect(.replace))
            } else {
                Circle()
                    .fill(Color.app)
                    .frame(width: base, height: base)
                Image(systemName: recorder.locked ? "arrow.up" : "mic.fill")
                    .font(.system(size: 0.47 * base, weight: .semibold))
                    .foregroundStyle(Color.onApp)
                    .contentTransition(.symbolEffect(.replace))
            }
        }
        .frame(width: boxed ? 40 : max(44, base), height: boxed ? 44 : max(44, base))
        .animation(.spring(response: 0.32, dampingFraction: 0.72), value: holding)
        .animation(.easeOut(duration: 0.15), value: cancelling)
        .animation(.snappy, value: recorder.locked)
        .zIndex(1)
        .contentShape(Circle().inset(by: -8))
        .gesture(
            // Measured in the window: the button's row moving under a still
            // finger (the keyboard hiding as recording starts) is no slide.
            DragGesture(minimumDistance: 0, coordinateSpace: .global)
                .onChanged(changed)
                .onEnded { _ in ended() }
        )
        .accessibilityElement()
        .accessibilityLabel(recorder.locked ? "Send voice message" : "Record a voice message")
        .accessibilityHint(recorder.locked ? "" : "Double-tap to start recording hands-free.")
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { recorder.locked ? sendLocked() : begin(locked: true) }
        .accessibilityIdentifier("record")
        // At its limit the recording ends as if released: what was recorded is kept.
        .onChange(of: recorder.limitReached) { _, reached in
            guard reached, owns, let note = recorder.finish() else { return }
            owns = false
            press = nil
            withAnimation(.spring(response: 0.3, dampingFraction: 0.8)) { reset() }
            send(note)
        }
        .onChange(of: recorder.active) { _, active in
            if !active { owns = false }
        }
    }

    private func changed(_ value: DragGesture.Value) {
        guard var current = press else {
            press = Press(sendsLocked: recorder.locked)
            if !recorder.locked { begin(locked: false) }
            return
        }
        guard !current.sendsLocked, !current.settled, recorder.active else { return }
        // Tracks the finger directly, one axis at a time, so nothing lags behind it.
        let x = min(0, value.translation.width)
        let y = min(0, value.translation.height)
        offset = -x > -y ? CGSize(width: x, height: 0) : CGSize(width: 0, height: max(y, -Self.lockDistance))
        slide = offset.width
        let cancel = offset.width < -Self.cancelDistance / 2
        if cancel != cancelling {
            cancelling = cancel
            Haptics.select()
        }
        if offset.width < -Self.cancelDistance {
            current.settled = true
            withAnimation(.spring(response: 0.3, dampingFraction: 0.8)) { reset() }
            _ = recorder.finish(cancel: true)
            Haptics.error()
        } else if offset.height <= -Self.lockDistance {
            current.settled = true
            withAnimation(.spring(response: 0.35, dampingFraction: 0.7)) {
                recorder.locked = true
                reset()
            }
            Haptics.success()
        }
        press = current
    }

    private func reset() {
        offset = .zero
        slide = 0
        cancelling = false
    }

    private func ended() {
        guard let current = press else { return }
        withAnimation(.spring(response: 0.3, dampingFraction: 0.8)) { reset() }
        press = nil
        if current.sendsLocked {
            sendLocked()
        } else if current.settled {
            return
        } else if Date().timeIntervalSince(current.began) < Self.tapDuration {
            // Too short to be a hold: drop it and say how recording works.
            _ = recorder.finish(cancel: true)
            model.toast = .init(text: "Hold to record. Slide up to lock.")
        } else if let note = recorder.finish() {
            send(note)
        }
    }

    private func begin(locked: Bool) {
        let seconds = limit ?? model.voiceLimit
        guard TimeInterval(seconds) >= VoiceRecorder.minDuration else {
            // A send's recordings already take all of its time.
            press?.settled = true
            Haptics.error()
            model.toast = .init(
                text: "No recording time left: this send's recordings already take \(MarkFormat.duration(model.voiceLimit * 1000)).",
                isError: true)
            return
        }
        Haptics.select()
        recorder.limit = TimeInterval(seconds)
        owns = true
        recorder.prepare()
        Task {
            if await !recorder.start() {
                press?.settled = true
                model.toast = .init(text: "Microphone access is needed for voice notes.", isError: true)
            } else if locked {
                recorder.locked = true
            }
        }
    }

    private func sendLocked() {
        if let note = recorder.finish() {
            send(note)
        } else {
            model.toast = .init(text: "Too short to send.", isError: true)
        }
    }
}

/// Above the held button: slide up to keep recording hands-free. The pill
/// shrinks as the finger nears it and the lock closes on arrival.
struct LockHint: View {
    var progress: CGFloat = 0
    @State private var nudge = false

    var body: some View {
        let closed = progress > 0.9
        VStack(spacing: 6) {
            Image(systemName: closed ? "lock.fill" : "lock.open.fill")
                .font(.body.weight(.semibold))
                .contentTransition(.symbolEffect(.replace))
            if progress < 0.6 {
                Image(systemName: "chevron.up")
                    .font(.caption.weight(.bold))
                    .offset(y: nudge ? -4 : 2)
                    .opacity(1 - progress / 0.6)
                    .transition(.opacity)
            }
        }
        .foregroundStyle(closed ? Quiet.mine : Quiet.ink2)
        .frame(width: 40, height: 76 - 34 * progress)
        .background(Quiet.paper2, in: Capsule())
        .overlay(Capsule().strokeBorder(Quiet.rule2))
        .offset(y: -12 * progress)
        .animation(.snappy(duration: 0.2), value: closed)
        .onAppear {
            withAnimation(.easeInOut(duration: 0.6).repeatForever(autoreverses: true)) { nudge = true }
        }
        .accessibilityHidden(true)
    }
}

struct RecordingBar: View {
    let recorder: VoiceRecorder
    var cancelling: Bool
    /// How far the held button has slid left.
    var slide: CGFloat = 0
    /// Inside the composer's box, which is its background.
    var boxed = false
    var discard: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            if recorder.locked {
                Button(role: .destructive, action: discard) {
                    Image(systemName: "trash")
                        .font(.title3)
                        .foregroundStyle(Quiet.alarmInk)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Delete recording")
                .accessibilityIdentifier("discard-recording")
                .transition(.scale.combined(with: .opacity))
            }
            Circle().fill(Quiet.alarm).frame(width: 8, height: 8)
                .opacity(recorder.phase == .recording && Int(recorder.elapsed * 2) % 2 == 0 ? 1 : 0.35)
            Text(Duration.seconds(recorder.elapsed), format: .time(pattern: .minuteSecond))
                .font(.body.monospacedDigit())
                .foregroundStyle(Quiet.ink)
            TimeLeft(recorder: recorder)
            Waveform(levels: recorder.levels, tint: cancelling ? Quiet.alarm : .app)
                .frame(maxWidth: .infinity)
            if !recorder.locked {
                // Slides with the finger and fades out as it nears cancelling.
                SlideToCancel(cancelling: cancelling)
                    .offset(x: slide * 0.8)
                    .opacity(1 + slide / VoiceButton.cancelDistance * 0.7)
            }
        }
        .padding(.horizontal, boxed ? 6 : 12)
        .frame(minHeight: 44)
        .background(boxed ? Color.clear : Quiet.paper2, in: Capsule())
        .animation(.snappy, value: recorder.locked)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Recording")
    }
}

/// The time a recording has left, in its last minute: it is sent as the time runs out.
struct TimeLeft: View {
    let recorder: VoiceRecorder

    var body: some View {
        if let left = recorder.remaining {
            Text(VoiceLimit.label(left))
                .font(.caption.weight(.semibold).monospacedDigit())
                .foregroundStyle(left <= 10 ? Quiet.alarmInk : Quiet.askInk)
                .padding(.horizontal, 7)
                .padding(.vertical, 2)
                .background((left <= 10 ? Quiet.alarm : Quiet.ask).opacity(0.14), in: Capsule())
                .fixedSize()
                .contentTransition(.numericText(countsDown: true))
                .accessibilityLabel("\(left) seconds left; it sends when the time runs out")
                .accessibilityIdentifier("voice-time-left")
        }
    }
}

/// Records a voice note for a chat from the list, without opening it:
/// recording starts at once, Send sends it, and Delete or swiping away drops it.
struct QuickVoiceNote: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let topic: String
    let title: String
    @State private var recorder = VoiceRecorder()

    var body: some View {
        VStack(spacing: 18) {
            VStack(spacing: 2) {
                Text("Voice note").font(.headline)
                Text(title).secondFont().foregroundStyle(Quiet.ink2).lineLimit(1)
            }
            HStack(spacing: 10) {
                Circle().fill(Quiet.alarm).frame(width: 8, height: 8)
                    .opacity(recorder.phase == .recording && Int(recorder.elapsed * 2) % 2 == 0 ? 1 : 0.35)
                Text(Duration.seconds(recorder.elapsed), format: .time(pattern: .minuteSecond))
                    .font(.body.monospacedDigit())
                TimeLeft(recorder: recorder)
                Waveform(levels: recorder.levels, tint: .app)
                    .frame(maxWidth: .infinity)
            }
            .padding(.horizontal, 14)
            .frame(minHeight: 48)
            .background(Quiet.paper2, in: Capsule())
            .accessibilityElement(children: .combine)
            .accessibilityLabel("Recording")
            HStack(spacing: 48) {
                Button(role: .destructive) {
                    _ = recorder.finish(cancel: true)
                    dismiss()
                } label: {
                    Image(systemName: "trash")
                        .font(.title3)
                        .foregroundStyle(Quiet.alarmInk)
                        .frame(width: 56, height: 56)
                        .background(Quiet.paper2, in: Circle())
                }
                .accessibilityLabel("Delete recording")
                Button(action: send) {
                    Image(systemName: "arrow.up")
                        .font(.title2.weight(.semibold))
                        .foregroundStyle(Color.onApp)
                        .frame(width: 64, height: 64)
                        .background(Color.app, in: Circle())
                }
                .disabled(recorder.phase != .recording)
                .accessibilityLabel("Send voice note")
                .accessibilityIdentifier("send-quick-voice")
            }
            .buttonStyle(.plain)
        }
        .padding(20)
        .task {
            recorder.limit = TimeInterval(model.voiceLimit)
            if await !recorder.start() {
                model.toast = .init(text: "Microphone access is needed for voice notes.", isError: true)
                dismiss()
            }
        }
        .onChange(of: recorder.limitReached) { _, reached in
            if reached { send() }
        }
        .asLinkCloses {
            if let note = recorder.finish() { model.send(text: "", topic: topic, attachments: [note], held: true) }
        }
        .onDisappear { _ = recorder.finish(cancel: true) }
    }

    private func send() {
        defer { dismiss() }
        guard let note = recorder.finish() else {
            model.toast = .init(text: "Too short to send.", isError: true)
            return
        }
        // A note that fails waits in the chat, ready to send again.
        model.toast = model.isOnline
            ? .init(text: "Voice note sent to \(title)")
            : .init(text: "Offline: the voice note waits unsent in \(title).", isError: true)
        model.send(text: "", topic: topic, attachments: [note])
    }
}

/// "‹ Slide to cancel", with a chevron that keeps pointing the way.
struct SlideToCancel: View {
    var cancelling: Bool
    @State private var nudge = false

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: "chevron.left")
                .font(.footnote.weight(.bold))
                .offset(x: nudge ? -3 : 1)
            Text("Slide to cancel")
                .font(.footnote.weight(.medium))
        }
        .foregroundStyle(cancelling ? Quiet.alarmInk : Quiet.ink2)
        .fixedSize()
        .onAppear {
            withAnimation(.easeInOut(duration: 0.7).repeatForever(autoreverses: true)) { nudge = true }
        }
    }
}

/// The recent input levels as bars, newest on the right.
struct Waveform: View {
    var levels: [Float]
    var tint: Color
    @ScaledMetric(relativeTo: .body) private var height: CGFloat = 22

    var body: some View {
        Canvas { context, size in
            let count = levels.count
            guard count > 0 else { return }
            let step = size.width / CGFloat(count)
            let width = max(1.5, step * 0.55)
            for (index, level) in levels.enumerated() {
                let height = max(3, CGFloat(level) * size.height)
                let rect = CGRect(
                    x: CGFloat(index) * step + (step - width) / 2, y: (size.height - height) / 2,
                    width: width, height: height)
                let fade = 0.35 + 0.65 * Double(index) / Double(count)
                context.fill(Path(roundedRect: rect, cornerRadius: width / 2), with: .color(tint.opacity(fade)))
            }
        }
        .frame(height: height)
        .accessibilityHidden(true)
    }
}
