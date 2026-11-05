import MuxscopeKit
import SwiftUI

/// Shared look: avatars, bubble shapes, and the agent palette.
enum Theme {
    /// Gradient pairs for avatars, picked by a stable hash of the name.
    static let palettes: [(Color, Color)] = [
        (Color(red: 0.36, green: 0.55, blue: 0.98), Color(red: 0.27, green: 0.35, blue: 0.93)),
        (Color(red: 0.98, green: 0.58, blue: 0.36), Color(red: 0.94, green: 0.36, blue: 0.40)),
        (Color(red: 0.42, green: 0.80, blue: 0.62), Color(red: 0.16, green: 0.62, blue: 0.56)),
        (Color(red: 0.74, green: 0.52, blue: 0.98), Color(red: 0.52, green: 0.34, blue: 0.92)),
        (Color(red: 0.98, green: 0.76, blue: 0.32), Color(red: 0.96, green: 0.55, blue: 0.20)),
        (Color(red: 0.36, green: 0.80, blue: 0.94), Color(red: 0.18, green: 0.56, blue: 0.86)),
        (Color(red: 0.96, green: 0.48, blue: 0.70), Color(red: 0.84, green: 0.30, blue: 0.56)),
        (Color(red: 0.55, green: 0.62, blue: 0.70), Color(red: 0.38, green: 0.45, blue: 0.54)),
    ]

    static func palette(for name: String) -> (Color, Color) {
        // FNV-1a, stable across launches unlike `hashValue`.
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in name.utf8 {
            hash = (hash ^ UInt64(byte)) &* 0x100_0000_01b3
        }
        return palettes[Int(hash % UInt64(palettes.count))]
    }

    static let master = (Color(red: 0.98, green: 0.74, blue: 0.24), Color(red: 0.93, green: 0.45, blue: 0.18))
}

/// Up to two initials from a name, skipping emoji and punctuation.
func initials(_ name: String) -> String {
    let words = name.split(whereSeparator: { !$0.isLetter && !$0.isNumber })
    let letters = words.prefix(2).compactMap { $0.first }.map { String($0).uppercased() }
    return letters.isEmpty ? "?" : letters.joined()
}

/// A round avatar with the chat's picture, else initials or a symbol, and the
/// agent's state in a corner dot.
struct AgentAvatar: View {
    var name: String
    var state: AgentState?
    var symbol: String? = nil
    var colors: (Color, Color)? = nil
    var picture: ChatPicture? = nil
    var size: CGFloat = 44
    /// Grows with the text size, up to twice the base size.
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    var body: some View {
        let size = size * min(scale, 2)
        let colors = colors ?? Theme.palette(for: name)
        ZStack(alignment: .bottomTrailing) {
            Circle()
                .fill(LinearGradient(colors: [colors.0, colors.1], startPoint: .topLeading, endPoint: .bottomTrailing))
                .overlay {
                    switch picture {
                    case .emoji(let emoji):
                        Circle().fill(Color(uiColor: .secondarySystemBackground))
                            .overlay { Text(emoji).font(.system(size: size * 0.55)) }
                    case .image(let id):
                        PictureImage(id: id) { mark(size) }
                            .clipShape(Circle())
                    case nil:
                        mark(size)
                    }
                }
                .frame(width: size, height: size)
            if let state {
                StateDot(state: state, size: size * 0.34)
                    .offset(x: size * 0.04, y: size * 0.04)
            }
        }
        .accessibilityHidden(true)
    }

    @ViewBuilder private func mark(_ size: CGFloat) -> some View {
        if let symbol {
            Image(systemName: symbol)
                .font(.system(size: size * 0.42, weight: .semibold))
                .foregroundStyle(.white)
        } else {
            Text(initials(name))
                .font(.system(size: size * 0.38, weight: .semibold, design: .rounded))
                .foregroundStyle(.white)
                .minimumScaleFactor(0.6)
        }
    }
}

/// A chat's picture filling its circle, with `placeholder` until it loads.
struct PictureImage<Placeholder: View>: View {
    let id: String
    @ViewBuilder var placeholder: Placeholder
    /// Avatars are at most about a hundred points across, at three pixels a point.
    static var pixels: Int { 320 }

    var body: some View {
        BlobLoader(blob: Blob(id: id, mime: "image/jpeg", size: 0), thumbnail: Self.pixels) { url, _ in
            if let url, let image = Thumbnails.image(url, pixels: Self.pixels) {
                Image(uiImage: image).resizable().scaledToFill()
            } else {
                placeholder
            }
        }
    }
}

/// Something loading: an arc turning in the state's color, at any size.
struct Spinner: View {
    var color: Color = .secondary
    var lineWidth: CGFloat = 2
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var turning = false

    var body: some View {
        Circle()
            .trim(from: 0.12, to: 0.82)
            .stroke(color, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))
            .rotationEffect(.degrees(turning ? 360 : 0))
            .animation(.linear(duration: reduceMotion ? 2.4 : 0.9).repeatForever(autoreverses: false), value: turning)
            .onAppear { turning = true }
            .accessibilityLabel("Loading")
    }
}

/// The agent's state as a small badge: running pulses, attention states carry
/// a glyph, and a starting agent's spins.
struct StateDot: View {
    var state: AgentState
    var size: CGFloat = 14
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var pulse = false

    var body: some View {
        ZStack {
            if state == .starting {
                Circle().fill(Color(uiColor: .systemBackground))
                Spinner(color: state.color, lineWidth: max(1.5, size * 0.16)).padding(size * 0.14)
            } else if state == .running && !reduceMotion {
                Circle()
                    .fill(state.color.opacity(0.35))
                    .scaleEffect(pulse ? 1.7 : 1)
                    .opacity(pulse ? 0 : 1)
                    .animation(.easeOut(duration: 1.4).repeatForever(autoreverses: false), value: pulse)
                    .onAppear { pulse = true }
            }
            if state != .starting {
                Circle().fill(state.color)
            }
            if let glyph = state.dotGlyph {
                Image(systemName: glyph)
                    .font(.system(size: size * 0.55, weight: .heavy))
                    .foregroundStyle(.white)
            }
        }
        .frame(width: size, height: size)
        .overlay(Circle().stroke(Color(uiColor: .systemBackground), lineWidth: max(1.5, size * 0.14)))
    }
}

extension AgentState {
    var dotGlyph: String? {
        switch self {
        case .question: return "questionmark"
        case .approval: return "exclamationmark"
        case .exited: return "stop.fill"
        default: return nil
        }
    }
}

/// A capsule naming a state that needs the owner.
struct StateChip: View {
    var state: AgentState

    var body: some View {
        // Primary text keeps contrast on the tint; the colored icon carries the state.
        // Not a Label: its icon column is as wide as the widest symbol, which leaves
        // a narrow one like the question mark far from its text.
        HStack(spacing: 4) {
            Image(systemName: state.symbol).foregroundStyle(state.color)
            Text(state.label).foregroundStyle(.primary)
        }
        .font(.caption.weight(.semibold))
        .accessibilityElement(children: .combine)
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(state.color.opacity(0.15), in: Capsule())
    }
}

/// Chat bubbles: round, with a smaller corner pointing at the sender on the last of a run.
struct BubbleShape: Shape {
    var owner: Bool
    var tail: Bool

    func path(in rect: CGRect) -> Path {
        let big: CGFloat = 20
        let small: CGFloat = tail ? 6 : big
        return UnevenRoundedRectangle(
            topLeadingRadius: big, bottomLeadingRadius: owner ? big : small,
            bottomTrailingRadius: owner ? small : big, topTrailingRadius: big, style: .continuous
        ).path(in: rect)
    }
}

/// A native checklist with progress for the agent's todo list.
struct PlanView: View {
    var plan: WirePlan

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Label(plan.title, systemImage: "list.bullet.clipboard")
                    .font(.footnote.weight(.semibold))
                Spacer()
                Text("\(plan.done)/\(plan.total)")
                    .font(.footnote.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
            ProgressView(value: Double(plan.done), total: Double(max(plan.total, 1)))
                .tint(.green)
            ForEach(Array(plan.phases.enumerated()), id: \.offset) { _, phase in
                VStack(alignment: .leading, spacing: 6) {
                    if plan.phases.count > 1 {
                        Text(phase.name).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    }
                    ForEach(Array(phase.items.enumerated()), id: \.offset) { _, item in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Group {
                                switch item.status {
                                case .done: Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                                case .active: Image(systemName: "circle.dotted.circle.fill").foregroundStyle(.blue)
                                case .pending: Image(systemName: "circle").foregroundStyle(.tertiary)
                                case .blocked: Image(systemName: "exclamationmark.circle").foregroundStyle(.orange)
                                case .abandoned: Image(systemName: "minus.circle").foregroundStyle(.tertiary)
                                }
                            }
                            .font(.footnote)
                            let finished = item.status == .done || item.status == .abandoned
                            Text(item.text)
                                .font(.subheadline)
                                .foregroundStyle(finished ? .secondary : .primary)
                                .strikethrough(finished, color: .secondary)
                        }
                    }
                }
            }
        }
        .padding(12)
        .background(Color(uiColor: .tertiarySystemBackground), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .accessibilityElement(children: .combine)
    }
}

/// Side by side at ordinary text sizes; stacked at accessibility sizes, so words never break.
struct AdaptiveStack<Content: View>: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    var alignment: VerticalAlignment = .center
    var spacing: CGFloat? = nil
    @ViewBuilder var content: Content

    var body: some View {
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: spacing))
            : AnyLayout(HStackLayout(alignment: alignment, spacing: spacing))
        layout { content }
    }
}
