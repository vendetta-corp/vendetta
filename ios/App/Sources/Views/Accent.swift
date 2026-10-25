import Observation
import SwiftUI
import UIKit

/// The app's color: buttons, links, the owner's bubbles, and highlights.
enum AccentChoice: String, CaseIterable, Identifiable {
    case teal, blue, indigo, purple, pink, red, orange, green, graphite, custom

    var id: Self { self }

    var title: String { rawValue.capitalized }

    /// The preset, or nil for the custom color.
    var preset: Color? {
        switch self {
        case .teal: return Color("AccentColor")
        case .blue: return .blue
        case .indigo: return .indigo
        case .purple: return .purple
        case .pink: return .pink
        case .red: return .red
        case .orange: return .orange
        case .green: return .green
        case .graphite: return .gray
        case .custom: return nil
        }
    }
}

/// The chosen accent, read by every view that colors with it; changing it
/// redraws them.
@MainActor
@Observable
final class AccentStore {
    static let shared = AccentStore()
    private static let choiceKey = "accentChoice"
    private static let customKey = "accentCustom"

    var choice: AccentChoice {
        didSet { UserDefaults.standard.set(choice.rawValue, forKey: Self.choiceKey) }
    }

    /// A color picked with the color picker, kept as RGB.
    var custom: Color {
        didSet {
            let resolved = custom.resolve(in: EnvironmentValues())
            UserDefaults.standard.set("\(resolved.red),\(resolved.green),\(resolved.blue)", forKey: Self.customKey)
        }
    }

    var color: Color { choice.preset ?? custom }

    /// UIKit draws some controls itself, such as the back button; they follow
    /// the window's tint. The default leaves the asset's light and dark pair.
    func applyToWindows() {
        let tint: UIColor? = choice == .teal ? nil : {
            let resolved = color.resolve(in: EnvironmentValues())
            return UIColor(red: CGFloat(resolved.red), green: CGFloat(resolved.green), blue: CGFloat(resolved.blue), alpha: 1)
        }()
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
            for window in scene.windows { window.tintColor = tint }
        }
    }

    private init() {
        choice = UserDefaults.standard.string(forKey: Self.choiceKey).flatMap(AccentChoice.init) ?? .teal
        let parts = (UserDefaults.standard.string(forKey: Self.customKey) ?? "")
            .split(separator: ",").compactMap { Double($0) }
        custom = parts.count == 3 ? Color(.sRGB, red: parts[0], green: parts[1], blue: parts[2]) : Color("AccentColor")
    }
}

extension Color {
    /// The accent the owner chose in Settings.
    @MainActor static var app: Color { AccentStore.shared.color }
}

/// Swatches for every preset plus a picker for any other color.
struct AccentPicker: View {
    @Bindable private var store = AccentStore.shared

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 44), spacing: 12)], spacing: 12) {
            ForEach(AccentChoice.allCases.filter { $0 != .custom }) { choice in
                Button {
                    Haptics.select()
                    store.choice = choice
                } label: {
                    swatch(choice.preset ?? .gray, selected: store.choice == choice)
                }
                // Several buttons share this row; each must take its own taps.
                .buttonStyle(.borderless)
                .accessibilityLabel(choice.title)
                .accessibilityAddTraits(store.choice == choice ? .isSelected : [])
            }
        }
        .padding(.vertical, 6)
        ColorPicker(
            "Custom Color",
            selection: Binding(get: { store.custom }, set: { store.custom = $0; store.choice = .custom }),
            supportsOpacity: false)
        .accessibilityIdentifier("accent-custom")
    }

    private func swatch(_ color: Color, selected: Bool) -> some View {
        Circle()
            .fill(color.gradient)
            .frame(width: 36, height: 36)
            .overlay {
                if selected {
                    Image(systemName: "checkmark").font(.footnote.weight(.bold)).foregroundStyle(.white)
                }
            }
            .padding(3)
            .overlay(Circle().strokeBorder(selected ? color : .clear, lineWidth: 2))
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(Circle())
    }
}
