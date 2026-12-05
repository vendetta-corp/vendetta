import SwiftUI
import VendettaKit

/// A voice call: whom it talks to, an orb that follows whoever is speaking, what is
/// happening, the last words, and Mute, Talk To, and End. In its chat it takes the
/// composer's place; elsewhere it floats over the app.
struct VoiceCallBar: View {
    @Environment(AppModel.self) private var model
    let call: VoiceCall
    /// Shows whom the call talks to, for the panel outside that chat.
    var showsChat = false
    @State private var drag: CGFloat = 0

    var body: some View {
        let phase = call.phase
        VStack(spacing: 12) {
            Capsule().fill(Color.secondary.opacity(0.4)).frame(width: 36, height: 5)
                .accessibilityHidden(true)
            if showsChat {
                Button { model.show(.topic(model.voiceCallTopic)) } label: {
                    Text(name).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary).lineLimit(1)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("voice-call-chat")
            }
            orb(phase)
            VStack(spacing: 4) {
                Text(status(phase)).font(.headline).accessibilityIdentifier("voice-call-status")
                if let hint = hint(phase) {
                    Text(hint).font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center)
                }
            }
            if let caption = caption(phase) {
                Text("“\(caption)”")
                    .font(.subheadline)
                    .lineLimit(3)
                    .multilineTextAlignment(.center)
                    .foregroundStyle(phase == .speaking ? .primary : .secondary)
                    .accessibilityIdentifier("voice-call-caption")
            }
            controls
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 16)
        .padding(.top, 8)
        .padding(.bottom, 18)
        .overlay(alignment: .topTrailing) {
            Button {
                Haptics.select()
                model.endVoiceCall()
            } label: {
                Image(systemName: "xmark")
                    .font(.subheadline.weight(.bold))
                    .foregroundStyle(.secondary)
                    .frame(width: 32, height: 32)
                    .background(Color(uiColor: .tertiarySystemFill), in: Circle())
            }
            .frame(minWidth: 44, minHeight: 44)
            .padding(10)
            .accessibilityLabel("End Voice Mode")
            .accessibilityIdentifier("voice-end")
        }
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
        .offset(y: max(0, drag))
        // Swiping the panel down ends the call.
        .gesture(
            DragGesture(minimumDistance: 10)
                .onChanged { drag = $0.translation.height }
                .onEnded { value in
                    if value.translation.height > 90 || value.predictedEndTranslation.height > 220 {
                        Haptics.select()
                        model.endVoiceCall()
                    }
                    withAnimation(.snappy) { drag = 0 }
                })
        .animation(.snappy, value: phase)
        .accessibilityAction(named: "End Call") { model.endVoiceCall() }
    }

    private var name: String { voiceCallName(model) }

    private func orb(_ phase: VoiceCall.Phase) -> some View {
        ZStack {
            Circle()
                .fill(color(phase).opacity(0.18))
                .frame(width: 104, height: 104)
                .scaleEffect(moving(phase) ? 1 + CGFloat(min(1, call.level * 3)) * 0.35 : 1)
                .animation(.easeOut(duration: 0.12), value: call.level)
            Circle().fill(color(phase).gradient).frame(width: 72, height: 72)
            Image(systemName: Self.symbol(phase)).font(.system(size: 28, weight: .semibold)).foregroundStyle(.white)
                .contentTransition(.symbolEffect(.replace))
        }
        .accessibilityElement()
        .accessibilityLabel(status(phase))
        .accessibilityIdentifier("voice-call")
    }

    private func moving(_ phase: VoiceCall.Phase) -> Bool {
        phase == .listening || phase == .hearing || phase == .speaking
    }

    /// What was last said: the owner's while they speak or wait, the voice's while it speaks.
    private func caption(_ phase: VoiceCall.Phase) -> String? {
        let text = phase == .speaking ? call.spoken : phase == .hearing || phase == .thinking ? call.said : nil
        return text?.isEmpty == false ? text : nil
    }

    private var controls: some View {
        HStack(spacing: 12) {
            Button {
                Haptics.select()
                call.setMuted(!call.muted)
            } label: {
                Label(call.muted ? "Unmute" : "Mute", systemImage: call.muted ? "mic.slash.fill" : "mic.fill")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .accessibilityIdentifier("voice-call-mute")
            VoiceCallFocusMenu(call: call)
            Button(role: .destructive) {
                Haptics.select()
                model.endVoiceCall()
            } label: {
                Label("End", systemImage: "phone.down.fill").frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .tint(.red)
            .accessibilityIdentifier("voice-call-end")
        }
        .controlSize(.large)
        .labelStyle(.titleAndIcon)
    }

    private func color(_ phase: VoiceCall.Phase) -> Color {
        switch phase {
        case .listening: .app
        case .hearing: .red
        case .speaking: .green
        default: .gray
        }
    }

    static func symbol(_ phase: VoiceCall.Phase) -> String {
        switch phase {
        case .starting, .connecting: "phone.connection.fill"
        case .listening, .hearing: "mic.fill"
        case .speaking: "speaker.wave.2.fill"
        case .muted: "mic.slash.fill"
        case .thinking, .ended: "ellipsis"
        }
    }

    private func status(_ phase: VoiceCall.Phase) -> String { voiceCallStatus(phase) }

    private func hint(_ phase: VoiceCall.Phase) -> String? {
        let working = call.agent == .running
        switch phase {
        case .starting, .connecting: return "Allow the microphone if asked."
        case .hearing: return "Pause when you’re done."
        case .thinking: return working ? "\(name) is working." : nil
        case .speaking: return "Talk over it to cut in."
        case .muted: return "It doesn’t hear you. It still speaks."
        case .ended: return nil
        case .listening: return working ? "\(name) is working. Ask how it’s going." : "Talk any time."
        }
    }
}

func voiceCallStatus(_ phase: VoiceCall.Phase) -> String {
    switch phase {
    case .starting, .connecting: "Connecting"
    case .listening, .hearing: "Listening"
    case .thinking: "Thinking"
    case .speaking: "Speaking"
    case .muted: "Muted"
    case .ended: "Ended"
    }
}

/// The call's agent by name, the Master's as Master.
@MainActor
func voiceCallName(_ model: AppModel) -> String {
    guard let topic = model.voiceCall?.topic, model.listing.topics[topic]?.master != true else { return "Master" }
    return model.listing.displayName(topic)
}

/// Moves the call to another agent: the Master, then the agents working, then the rest.
private struct VoiceCallFocusMenu: View {
    @Environment(AppModel.self) private var model
    let call: VoiceCall

    var body: some View {
        Menu {
            ForEach(choices, id: \.id) { topic in
                Button {
                    call.focus(topic.master ? nil : topic.id)
                } label: {
                    Text(topic.master ? "Master" : model.listing.displayName(topic.id))
                    Text(topic.state.label)
                }
                .disabled(model.callTalks(to: topic.id))
            }
        } label: {
            Label("Talk To", systemImage: "arrow.left.arrow.right").frame(maxWidth: .infinity)
        }
        .buttonStyle(.bordered)
        .disabled(call.session == nil)
        .accessibilityIdentifier("voice-call-focus")
    }

    private var choices: [Topic] {
        let topics = model.listing.topics.values.filter { $0.state != .exited }
        let master = topics.filter(\.master)
        let rest = topics.filter { !$0.master }.sorted { a, b in
            let (ar, br) = (a.state == .running, b.state == .running)
            return ar != br ? ar : model.listing.displayName(a.id) < model.listing.displayName(b.id)
        }
        return Array((master + rest).prefix(12))
    }
}

/// The call, small, in another chat: its state, Mute, a way back, and End.
struct VoiceCallPill: View {
    @Environment(AppModel.self) private var model
    let call: VoiceCall

    var body: some View {
        let phase = call.phase
        HStack(spacing: 10) {
            Image(systemName: VoiceCallBar.symbol(phase))
                .font(.body.weight(.semibold))
                .foregroundStyle(Color.app)
                .frame(width: 36, height: 36)
                .background(Color.app.opacity(0.15), in: Circle())
                .accessibilityHidden(true)
            Button {
                model.show(.topic(model.voiceCallTopic))
            } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text(voiceCallName(model)).font(.subheadline.weight(.semibold)).lineLimit(1)
                    Text(voiceCallStatus(phase)).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens the conversation")
            Button {
                Haptics.select()
                call.setMuted(!call.muted)
            } label: {
                Image(systemName: call.muted ? "mic.slash.fill" : "mic.fill").frame(width: 36, height: 36)
            }
            .buttonStyle(.plain)
            .frame(minWidth: 44, minHeight: 44)
            .accessibilityLabel(call.muted ? "Unmute" : "Mute")
            Button {
                Haptics.select()
                model.endVoiceCall()
            } label: {
                Image(systemName: "phone.down.fill")
                    .foregroundStyle(.white)
                    .frame(width: 36, height: 36)
                    .background(Color.red, in: Circle())
            }
            .buttonStyle(.plain)
            .frame(minWidth: 44, minHeight: 44)
            .accessibilityLabel("End Call")
        }
        .padding(.leading, 8)
        .padding(.trailing, 6)
        .padding(.vertical, 4)
        .background(Quiet.paper2, in: Capsule())
        .overlay(Capsule().strokeBorder(Quiet.rule2, lineWidth: 1))
        .padding(.horizontal, 10)
        .accessibilityIdentifier("voice-call-pill")
    }
}
