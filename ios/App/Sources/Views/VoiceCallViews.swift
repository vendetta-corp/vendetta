import SwiftUI
import VendettaKit

/// A voice call: whom it talks to, an orb that follows whoever is speaking, what is
/// happening, the last words, and Mute, Talk to, and End. In its chat it takes the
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
            Capsule().fill(Quiet.rule2).frame(width: 36, height: 5)
                .accessibilityHidden(true)
            if showsChat {
                Button { model.show(.topic(model.voiceCallTopic)) } label: {
                    Text(name).secondFont(.semibold).foregroundStyle(Quiet.ink2).lineLimit(1)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("voice-call-chat")
            }
            orb(phase)
            VStack(spacing: 4) {
                Text(status(phase)).font(.headline).accessibilityIdentifier("voice-call-status")
                if let hint = hint(phase) {
                    Text(hint).font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2).multilineTextAlignment(.center)
                }
            }
            if let caption = caption(phase) {
                Text("“\(caption)”")
                    .secondFont()
                    .lineLimit(3)
                    .multilineTextAlignment(.center)
                    .foregroundStyle(phase == .speaking ? Quiet.ink : Quiet.ink2)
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
                    .secondFont(.bold)
                    .foregroundStyle(Quiet.ink2)
                    .frame(width: 32, height: 32)
                    .background(Quiet.paper3, in: Circle())
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .padding(10)
            .accessibilityLabel("End voice mode")
            .accessibilityIdentifier("voice-end")
        }
        .background(Quiet.paper)
        .overlay(alignment: .top) { Hairline() }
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
        .accessibilityAction(named: "End call") { model.endVoiceCall() }
    }

    private var name: String { voiceCallName(model) }

    private func orb(_ phase: VoiceCall.Phase) -> some View {
        ZStack {
            Circle()
                .fill(color(phase).opacity(0.18))
                .frame(width: 104, height: 104)
                .scaleEffect(moving(phase) ? 1 + CGFloat(min(1, call.level * 3)) * 0.35 : 1)
                .animation(.easeOut(duration: 0.12), value: call.level)
            Circle().fill(color(phase)).frame(width: 72, height: 72)
            Image(systemName: Self.symbol(phase)).font(.system(size: 28, weight: .semibold)).foregroundStyle(Quiet.onTone)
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
        SharedRow(spacing: 12) {
            Button {
                Haptics.select()
                call.setMuted(!call.muted)
            } label: {
                Label(call.muted ? "Unmute" : "Mute", systemImage: call.muted ? "mic.slash.fill" : "mic.fill")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .tint(Quiet.ink)
            .accessibilityIdentifier("voice-call-mute")
            VoiceCallFocusMenu(call: call)
            Button(role: .destructive) {
                Haptics.select()
                model.endVoiceCall()
            } label: {
                Label("End", systemImage: "phone.down.fill").foregroundStyle(Quiet.onTone).frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .tint(Quiet.alarm)
            .accessibilityIdentifier("voice-call-end")
        }
        .controlSize(.large)
        .labelStyle(.titleAndIcon)
        .lineLimit(1)
    }

    private func color(_ phase: VoiceCall.Phase) -> Color { VoiceSound(phase).tone }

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
        case .hearing: return "Pause when you're done."
        case .thinking: return working ? "\(name) is working." : nil
        case .speaking: return "Talk over it to cut in."
        case .muted: return "It doesn't hear you. It still speaks."
        case .ended: return nil
        case .listening: return working ? "\(name) is working. Ask how it's going." : "Talk any time."
        }
    }
}

/// Views side by side over the whole width, each on a line of its own length and an equal part of the
/// room over; with too little, the longest shortens first.
struct SharedRow: Layout {
    var spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let own = subviews.map { $0.sizeThatFits(.unspecified) }
        let width = proposal.width ?? own.reduce(0) { $0 + $1.width } + spacing * CGFloat(max(0, own.count - 1))
        return CGSize(width: width, height: own.map(\.height).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let room = bounds.width - spacing * CGFloat(max(0, subviews.count - 1))
        var x = bounds.minX
        for (view, width) in zip(subviews, Self.widths(subviews.map { $0.sizeThatFits(.unspecified).width }, in: room)) {
            view.place(at: CGPoint(x: x, y: bounds.midY), anchor: .leading, proposal: ProposedViewSize(width: width, height: bounds.height))
            x += width + spacing
        }
    }

    /// What each of `own` widths gets of `room`.
    static func widths(_ own: [CGFloat], in room: CGFloat) -> [CGFloat] {
        guard !own.isEmpty else { return [] }
        let over = room - own.reduce(0, +)
        if over >= 0 { return own.map { $0 + over / CGFloat(own.count) } }
        // The widest a view may be: what is left once the shorter ones have theirs.
        var (left, most) = (room, CGFloat(0))
        for (index, width) in own.sorted().enumerated() {
            most = left / CGFloat(own.count - index)
            if width > most { break }
            left -= width
        }
        return own.map { min($0, max(0, most)) }
    }
}

/// What a conversation by voice is at, a call's phase or voice mode's, and its colour on every voice view.
enum VoiceSound {
    /// It waits for the owner to speak, hears them, or speaks itself; it needs them on screen; or nothing sounds.
    case listening, hearing, speaking, needsScreen, still

    init(_ phase: VoiceCall.Phase) {
        self = switch phase {
        case .listening: .listening
        case .hearing: .hearing
        case .speaking: .speaking
        case .starting, .connecting, .thinking, .muted, .ended: .still
        }
    }

    init(_ phase: VoiceMode.Phase, heard: Bool) {
        self = switch phase {
        case .listening: heard ? .hearing : .listening
        case .speaking: .speaking
        case .needsScreen: .needsScreen
        case .sending, .waiting, .paused, .muted: .still
        }
    }

    /// Blue while it is the owner's turn, green while either speaks.
    var tone: Color {
        switch self {
        case .listening: Quiet.ready
        case .hearing, .speaking: Quiet.live
        case .needsScreen: Quiet.ask
        case .still: Quiet.muted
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
    @State private var worked = WorkedOut<Listing.Shown, [Topic]>()

    var body: some View {
        let choices = worked(model.listing.shown) { Self.choices($0.listing) }
        Menu {
            ForEach(choices, id: \.id) { topic in
                Button {
                    call.focus(topic.master ? nil : topic.id)
                } label: {
                    Text(topic.master ? "Master" : model.listing.displayName(topic.id))
                    Text(model.headState(topic).label)
                }
                .disabled(model.callTalks(to: topic.id))
            }
        } label: {
            Label("Talk to", systemImage: "arrow.left.arrow.right").frame(maxWidth: .infinity)
        }
        .buttonStyle(.bordered)
        .tint(Quiet.ink)
        .disabled(call.session == nil)
        .accessibilityIdentifier("voice-call-focus")
    }

    private static func choices(_ listing: Listing) -> [Topic] {
        let topics = listing.topics.values.filter { $0.state != .exited }
        let master = topics.filter(\.master)
        let rest = topics.filter { !$0.master }.sorted { a, b in
            let (ar, br) = (a.state == .running, b.state == .running)
            return ar != br ? ar : listing.displayName(a.id) < listing.displayName(b.id)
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
                .foregroundStyle(Quiet.ink2)
                .frame(width: 36, height: 36)
                .accessibilityHidden(true)
            Button {
                model.show(.topic(model.voiceCallTopic))
            } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text(voiceCallName(model)).secondFont(.semibold).lineLimit(1)
                    Text(voiceCallStatus(phase)).font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2).lineLimit(1)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens the conversation")
            Button {
                Haptics.select()
                call.setMuted(!call.muted)
            } label: {
                Image(systemName: call.muted ? "mic.slash.fill" : "mic.fill")
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(call.muted ? "Unmute" : "Mute")
            Button {
                Haptics.select()
                model.endVoiceCall()
            } label: {
                Image(systemName: "phone.down.fill")
                    .foregroundStyle(Quiet.onTone)
                    .frame(width: 36, height: 36)
                    .background(Quiet.alarm, in: Circle())
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("End call")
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
