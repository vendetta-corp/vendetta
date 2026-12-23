import VendettaKit
import Observation
import SwiftUI
import UIKit

/// The app's color: buttons and highlights. The default is the ink of the text.
enum AccentChoice: String, CaseIterable, Identifiable {
    case `default`, teal, blue, indigo, purple, pink, red, orange, green, graphite, custom

    var id: Self { self }

    var title: String { rawValue.capitalized }

    /// The preset, or nil for the custom color.
    var preset: Color? {
        switch self {
        case .default: return Quiet.ink
        case .teal: return Self.tealPair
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

    private static let tealPair = Color(uiColor: UIColor {
        $0.userInterfaceStyle == .dark
            ? UIColor(red: 0.369, green: 0.851, blue: 0.831, alpha: 1) : UIColor(red: 0.051, green: 0.541, blue: 0.659, alpha: 1)
    })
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
        didSet {
            UserDefaults.standard.set(choice.rawValue, forKey: Self.choiceKey)
            foreground = readable()
        }
    }

    /// A color picked with the color picker, kept as RGB.
    var custom: Color {
        didSet {
            let resolved = custom.resolve(in: EnvironmentValues())
            UserDefaults.standard.set("\(resolved.red),\(resolved.green),\(resolved.blue)", forKey: Self.customKey)
            foreground = readable()
        }
    }

    /// Whether the accent takes the colour of the project or team on screen.
    var matchProjects: Bool {
        didSet {
            UserDefaults.standard.set(matchProjects, forKey: Self.matchKey)
            foreground = readable()
        }
    }

    /// The board colour of the project or team on screen, nil where none is.
    var context: UInt32? {
        didSet { if context != oldValue { foreground = readable() } }
    }

    /// The context's colour while matching, else the chosen one.
    var contextColor: UIColor? {
        guard matchProjects, let context else { return nil }
        return Self.uiColor(context)
    }

    var color: Color { contextColor.map(Color.init(uiColor:)) ?? choice.preset ?? custom }

    /// What reads drawn on the accent, such as Send's arrow: white or black, by contrast. Worked out when the
    /// accent changes and kept, as views ask while they draw.
    private(set) var foreground = Color.white

    private func readable() -> Color {
        Color(uiColor: inEachLook { accent in
            let byte = { (part: Float) in UInt8(min(255, max(0, part * 255))) }
            let ink = ContextAccent.foreground(on: .init(r: byte(accent.red), g: byte(accent.green), b: byte(accent.blue)))
            return ink.r == 0 ? .black : .white
        })
    }

    /// What `make` gives of the accent in light and in dark, as one colour.
    private func inEachLook(_ make: (Color.Resolved) -> UIColor) -> UIColor {
        func shown(_ scheme: ColorScheme) -> UIColor {
            var environment = EnvironmentValues()
            environment.colorScheme = scheme
            return make(color.resolve(in: environment))
        }
        let (light, dark) = (shown(.light), shown(.dark))
        return UIColor { $0.userInterfaceStyle == .dark ? dark : light }
    }

    static func uiColor(_ index: UInt32) -> UIColor {
        UIColor { trait in
            let rgb = ContextAccent.rgb(index, dark: trait.userInterfaceStyle == .dark)
            return UIColor(red: CGFloat(rgb.r) / 255, green: CGFloat(rgb.g) / 255, blue: CGFloat(rgb.b) / 255, alpha: 1)
        }
    }

    /// UIKit draws some controls itself, such as the back button; they follow
    /// the window's tint. The default leaves the asset's ink.
    func applyToWindows() {
        let tint: UIColor? = contextColor ?? (choice == .default ? nil : inEachLook {
            UIColor(red: CGFloat($0.red), green: CGFloat($0.green), blue: CGFloat($0.blue), alpha: 1)
        })
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
            for window in scene.windows where window.tintColor != tint {
                window.tintColor = tint
            }
        }
    }

    private init() {
        matchProjects = UserDefaults.standard.object(forKey: Self.matchKey) as? Bool ?? true
        choice = UserDefaults.standard.string(forKey: Self.choiceKey).flatMap(AccentChoice.init) ?? .default
        let parts = (UserDefaults.standard.string(forKey: Self.customKey) ?? "")
            .split(separator: ",").compactMap { Double($0) }
        custom = parts.count == 3 ? Color(.sRGB, red: parts[0], green: parts[1], blue: parts[2]) : AccentChoice.teal.preset ?? .teal
        foreground = readable()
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
        VStack(alignment: .leading, spacing: 4) {
            SettingsLabel("Color", symbol: "swatchpalette").accessibilityHidden(true)
            swatches
        }
        ColorPicker(
            selection: Binding(get: { store.custom }, set: { store.custom = $0; store.choice = .custom }),
            supportsOpacity: false
        ) { SettingsLabel("Custom color", symbol: "eyedropper") }
        .accessibilityIdentifier("accent-custom")
    }

    private var swatches: some View {
        // As many beside each other as a finger can tell apart, the rest beneath.
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 44), spacing: 0)], spacing: 0) {
            ForEach(AccentChoice.allCases.filter { $0 != .custom }) { choice in
                Button {
                    Haptics.select()
                    store.choice = choice
                } label: {
                    swatch(choice.preset ?? .gray, check: choice == .default ? Quiet.paper : .white, selected: store.choice == choice)
                }
                // Several buttons share this row; each must take its own taps.
                .buttonStyle(.borderless)
                .accessibilityLabel(choice.title)
                .accessibilityAddTraits(store.choice == choice ? .isSelected : [])
            }
        }
        // The first swatch on the rows' left edge.
        .padding(.horizontal, -6)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Color")
    }

    private func swatch(_ color: Color, check: Color, selected: Bool) -> some View {
        Circle()
            .fill(color)
            .frame(width: 26, height: 26)
            .overlay {
                if selected {
                    Image(systemName: "checkmark").font(.system(size: 13, weight: .bold)).foregroundStyle(check)
                }
            }
            .padding(3)
            .overlay(Circle().strokeBorder(selected ? color : .clear, lineWidth: 2))
            .frame(maxWidth: .infinity, minHeight: 44)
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
            return projectColor(name, group: projectGroup(name)?.id)
        default:
            return nil
        }
    }
}
