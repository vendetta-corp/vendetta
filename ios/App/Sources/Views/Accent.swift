import MuxscopeKit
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
    static let matchKey = "accentMatchProjects"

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

    /// Whether the accent takes the colour of the project or team on screen.
    var matchProjects: Bool {
        didSet { UserDefaults.standard.set(matchProjects, forKey: Self.matchKey) }
    }

    /// The board colour of the project or team on screen, nil where none is.
    var context: UInt32?

    /// The context's colour while matching, else the chosen one.
    var contextColor: UIColor? {
        guard matchProjects, let context else { return nil }
        return Self.uiColor(context)
    }

    var color: Color { contextColor.map(Color.init(uiColor:)) ?? choice.preset ?? custom }

    /// What reads drawn on the accent, such as Send's arrow: white on the
    /// chosen accent as always, white or black by contrast on a context's.
    var foreground: Color {
        guard matchProjects, let context else { return .white }
        return Color(UIColor { trait in
            let rgb = ContextAccent.foreground(on: ContextAccent.rgb(context, dark: trait.userInterfaceStyle == .dark))
            return rgb.r == 0 ? .black : .white
        })
    }

    static func uiColor(_ index: UInt32) -> UIColor {
        UIColor { trait in
            let rgb = ContextAccent.rgb(index, dark: trait.userInterfaceStyle == .dark)
            return UIColor(red: CGFloat(rgb.r) / 255, green: CGFloat(rgb.g) / 255, blue: CGFloat(rgb.b) / 255, alpha: 1)
        }
    }

    /// UIKit draws some controls itself, such as the back button; they follow
    /// the window's tint. The default leaves the asset's light and dark pair.
    func applyToWindows() {
        let tint: UIColor? = contextColor ?? (choice == .teal ? nil : {
            let resolved = color.resolve(in: EnvironmentValues())
            return UIColor(red: CGFloat(resolved.red), green: CGFloat(resolved.green), blue: CGFloat(resolved.blue), alpha: 1)
        }())
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
            for window in scene.windows { window.tintColor = tint }
        }
    }

    private init() {
        matchProjects = UserDefaults.standard.object(forKey: Self.matchKey) as? Bool ?? true
        choice = UserDefaults.standard.string(forKey: Self.choiceKey).flatMap(AccentChoice.init) ?? .teal
        let parts = (UserDefaults.standard.string(forKey: Self.customKey) ?? "")
            .split(separator: ",").compactMap { Double($0) }
        custom = parts.count == 3 ? Color(.sRGB, red: parts[0], green: parts[1], blue: parts[2]) : Color("AccentColor")
    }
}

extension Color {
    /// The accent: the project's or team's on screen while matching, else
    /// the one the owner chose in Settings.
    @MainActor static var app: Color { AccentStore.shared.color }

    /// Text and icons drawn on `app`.
    @MainActor static var onApp: Color { AccentStore.shared.foreground }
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
            .fill(color)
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

extension AppModel {
    /// The board colour `route` takes the accent from: a chat's team, else
    /// its project; a project's own screens, that project. Nil elsewhere.
    func accentContext(_ route: Route?) -> UInt32? {
        switch route {
        case .topic(let id?):
            guard let topic = listing.topics[id] else { return nil }
            if let team = topic.manager ? managerColor(topic) : managerColor(id: topic.managers.first) { return team }
            return projectColor(listing.projectName(topic), group: topic.group)
        case .project(let name), .projectTasks(let name), .projectSchedules(let name):
            // The group the project's page shows, a shared one's included.
            return projectColor(name, group: listing.groups.values.first { $0.name == name }?.id)
        default:
            return nil
        }
    }
}
