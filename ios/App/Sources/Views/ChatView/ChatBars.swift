import SwiftUI
import VendettaKit

/// The response being read aloud, as a compact player: what it reads, where
/// it is, and the controls to scrub, skip, pause, change speed, or stop.
struct ListenBar: View {
    @Environment(AppModel.self) private var model
    let text: String
    @State private var scrubbing: Double?

    var body: some View {
        let speaker = model.speaker
        VStack(spacing: 10) {
            HStack(spacing: 10) {
                Image(systemName: "waveform")
                    .font(.system(size: 17, weight: .medium))
                    .foregroundStyle(Quiet.mine)
                    .frame(width: 24)
                    .symbolEffect(.variableColor.iterative, isActive: !speaker.paused && !speaker.loading)
                VStack(alignment: .leading, spacing: 1) {
                    Text(speaker.loading ? "Preparing the voice…" : "Reading aloud").secondFont(.semibold)
                    Text(text).font(.footnote).foregroundStyle(Quiet.ink2).lineLimit(1)
                }
                Spacer(minLength: 0)
                Button {
                    Haptics.select()
                    speaker.stop()
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(Quiet.ink2)
                        .composerDisc(Quiet.paper3)
                }
                .frame(minWidth: 44, minHeight: 44)
                .accessibilityLabel("Stop")
            }
            if speaker.seekable, let duration = speaker.duration {
                VStack(spacing: 2) {
                    Slider(
                        value: Binding(
                            get: { scrubbing ?? speaker.progress },
                            set: { scrubbing = $0 }),
                        in: 0...1,
                        onEditingChanged: { editing in
                            if !editing, let fraction = scrubbing {
                                speaker.seek(to: fraction)
                                scrubbing = nil
                            }
                        })
                    HStack {
                        Text(Self.time((scrubbing ?? speaker.progress) * duration))
                        Spacer()
                        Text("-" + Self.time(duration * (1 - (scrubbing ?? speaker.progress))))
                    }
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(Quiet.ink2)
                }
            } else {
                ProgressView(value: speaker.loading ? nil : speaker.progress)
                    .tint(Quiet.ink)
            }
            HStack(spacing: 28) {
                Button { speaker.seekable ? speaker.skip(-15) : speaker.replay() } label: {
                    Image(systemName: speaker.seekable ? "gobackward.15" : "backward.end.fill").font(.title3)
                }
                .accessibilityLabel(speaker.seekable ? "Back 15 seconds" : "From the start")
                Button {
                    Haptics.select()
                    speaker.togglePause()
                } label: {
                    Image(systemName: speaker.paused ? "play.fill" : "pause.fill")
                        .font(.title2)
                        .foregroundStyle(Quiet.paper)
                        .frame(width: 48, height: 48)
                        .background(Quiet.ink, in: Circle())
                        .contentTransition(.symbolEffect(.replace))
                }
                .disabled(speaker.loading)
                .accessibilityLabel(speaker.paused ? "Play" : "Pause")
                Button { speaker.skip(15) } label: {
                    Image(systemName: "goforward.15").font(.title3)
                }
                .disabled(!speaker.seekable)
                .accessibilityLabel("Forward 15 seconds")
            }
            .frame(maxWidth: .infinity)
            .overlay(alignment: .trailing) {
                Button { speaker.cycleRate() } label: {
                    Text(String(format: "%g×", speaker.rate))
                        .font(.footnote.weight(.semibold).monospacedDigit())
                        .padding(.horizontal, 10)
                        .padding(.vertical, 6)
                        .background(Quiet.paper3, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
                }
                .frame(minWidth: 44, minHeight: 44)
                .accessibilityLabel("Speed \(String(format: "%g", speaker.rate)) times")
            }
            .buttonStyle(.plain)
            .foregroundStyle(Quiet.ink)
        }
        .padding(14)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 22, style: .continuous).strokeBorder(Quiet.rule2))
        .padding(.horizontal, 12)
        .padding(.top, 6)
        .accessibilityIdentifier("listen-bar")
    }

    static func time(_ seconds: TimeInterval) -> String {
        let total = Int(max(0, seconds).rounded())
        return String(format: "%d:%02d", total / 60, total % 60)
    }
}

/// Talking with the agent instead of typing: an orb that follows your voice,
/// what is happening now, and controls to pause or leave.
struct VoiceModeBar: View {
    @Environment(AppModel.self) private var model
    let voice: VoiceMode
    /// Shows whom voice mode talks to, for the panel outside that chat.
    var showsChat = false
    @State private var drag: CGFloat = 0

    var body: some View {
        VStack(spacing: 14) {
            Capsule().fill(Quiet.rule2).frame(width: 36, height: 5)
                .accessibilityHidden(true)
            if showsChat {
                Text(model.listing.displayName(voice.topic)).secondFont(.semibold)
                    .foregroundStyle(Quiet.ink2)
            }
            ZStack {
                Circle()
                    .fill(color.opacity(0.18))
                    .frame(width: 96, height: 96)
                    .scaleEffect(voice.phase == .listening ? 1 + CGFloat(voice.level) * 0.35 : 1)
                    .animation(.easeOut(duration: 0.12), value: voice.level)
                Circle().fill(color).frame(width: 64, height: 64)
                Image(systemName: symbol).font(.system(size: 26, weight: .semibold)).foregroundStyle(Quiet.onTone)
                    .contentTransition(.symbolEffect(.replace))
            }
            .accessibilityElement()
            .accessibilityLabel(status)
            .accessibilityIdentifier("voice-orb")
            Text(status).font(.callout.weight(.semibold)).foregroundStyle(Quiet.ink)
            Text(hint).font(.footnote).foregroundStyle(Quiet.ink2).multilineTextAlignment(.center)
            if voice.phase == .listening {
                Button {
                    voice.sendNow()
                } label: {
                    Label("Send now", systemImage: "arrow.up.circle.fill")
                }
                .buttonStyle(ChatButtonStyle(primary: true, fills: false))
                .accessibilityIdentifier("voice-send")
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 8)
        .padding(.bottom, 18)
        .overlay(alignment: .topTrailing) {
            Button {
                Haptics.select()
                model.endVoiceMode()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Quiet.ink2)
                    .composerDisc(Quiet.paper3)
            }
            .frame(minWidth: 44, minHeight: 44)
            .padding(10)
            .accessibilityLabel("End voice mode")
            .accessibilityIdentifier("voice-end")
        }
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 22, style: .continuous).strokeBorder(Quiet.rule2))
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .offset(y: max(0, drag))
        // Swiping the panel down ends voice mode.
        .gesture(
            DragGesture(minimumDistance: 10)
                .onChanged { drag = $0.translation.height }
                .onEnded { value in
                    if value.translation.height > 90 || value.predictedEndTranslation.height > 220 {
                        Haptics.select()
                        model.endVoiceMode()
                    }
                    withAnimation(.snappy) { drag = 0 }
                })
        .animation(.snappy, value: voice.phase)
        .accessibilityAction(named: "End voice mode") { model.endVoiceMode() }
    }

    private var color: Color { VoiceSound(voice.phase, heard: voice.heard).tone }

    private var symbol: String {
        switch voice.phase {
        case .listening: return "mic.fill"
        case .sending, .waiting: return "ellipsis"
        case .speaking: return "speaker.wave.2.fill"
        case .paused, .muted: return "mic.slash.fill"
        case .needsScreen: return "hand.raised.fill"
        }
    }

    private var status: String {
        switch voice.phase {
        case .listening: return voice.heard ? "Listening…" : "Speak now"
        case .sending: return "Sending"
        case .waiting: return "The agent is working"
        case .speaking: return "The agent is speaking"
        case .paused: return "Paused"
        case .muted: return "Muted"
        case .needsScreen: return "The agent needs you on screen"
        }
    }

    private var hint: String {
        switch voice.phase {
        case .listening:
            return voice.heard ? "Pause when you're done; it sends by itself." : "Start talking."
        case .speaking: return "Swipe down or tap ✕ to stop."
        case .paused: return "Allow the microphone to talk."
        case .muted: return "Unmute to talk."
        case .needsScreen: return "Answer on screen."
        case .sending, .waiting: return "Its reply will be read aloud."
        }
    }
}

/// Where the owner interrupted the agent's turn, under the turn's last message.
struct InterruptedMark: View {
    var body: some View {
        Label("Interrupted", systemImage: "stop.circle")
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.ink2)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, 6)
            .accessibilityIdentifier("interrupted")
    }
}

/// Under what was said in a chat of the message log, which never got it.
struct UnloggedMark: View {
    var body: some View {
        Text("Not in the message log")
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.ink2)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, 4)
            .accessibilityIdentifier("unlogged")
    }
}

/// In the message box for an exited chat whose conversation can't continue: why, and Delete.
struct EndedComposerNote: View {
    var note: String
    var delete: () -> Void

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            Text(note)
                .secondFont()
                .foregroundStyle(Quiet.ink2)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier("ended-composer-note")
            Button("Delete", role: .destructive, action: delete)
                .buttonStyle(QueueAction(tone: Quiet.alarmInk))
                .accessibilityIdentifier("ended-delete")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .frame(minHeight: 52)
    }
}

/// What a chat says of its deletion that waits for its computer: in the message field's place while
/// it waits, over it once that computer kept the chat.
struct DeletionComposerNote: View {
    var note: KitDeletionNote
    var busy = false
    var takeBack: () -> Void

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            Text(note.text)
                .secondFont()
                .foregroundStyle(Quiet.ink2)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier("deletion-note")
            if let button = note.button {
                Button(button, action: takeBack)
                    .buttonStyle(QueueAction(tone: Quiet.ink))
                    .disabled(busy)
                    .accessibilityIdentifier("deletion-take-back")
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .frame(minHeight: 52)
    }
}

/// What a chat says while it moves to another computer, with its trouble below and "Stay on NAME".
struct MovingComposerNote: View {
    var banner: KitMoveBanner
    var canCancel: Bool
    var busy = false
    var stay: () -> Void

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(banner.title)
                    .secondFont()
                    .foregroundStyle(Quiet.ink)
                    .accessibilityIdentifier("moving-note")
                if let trouble = banner.trouble {
                    Text(trouble)
                        .secondFont()
                        .foregroundStyle(Quiet.ink2)
                        .accessibilityIdentifier("moving-trouble")
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if canCancel {
                Button(banner.cancel, action: stay)
                    .buttonStyle(QueueAction(tone: Quiet.ink))
                    .disabled(busy)
                    .accessibilityIdentifier("moving-stay")
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .frame(minHeight: 52)
    }
}

/// In the message box while nothing reaches the chat's agent (`AppModel.outOfReach`).
struct UnreachableComposerNote: View {
    var note: String

    var body: some View {
        Text(note)
            .secondFont()
            .foregroundStyle(Quiet.ink2)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .accessibilityIdentifier("unreachable-composer-note")
    }
}
