import AppIntents
import HomePins
import SwiftUI
import WidgetKit

/// The owner's Home Screen pins as a widget: each page or app an icon with its name, and
/// its glance where there is room; a tap opens it full screen in the app
/// (`vendetta://pin/PAGE`). It reads what the app wrote into their App Group (HomePins).
struct HomePinsWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: HomePinWidget.kind, intent: PinsIntent.self, provider: PinsProvider()) { entry in
            PinsView(entry: entry)
                .containerBackground(for: .widget) { Color(uiColor: .systemBackground) }
        }
        .configurationDisplayName("Pins")
        .description("Pages and apps you put on the Home Screen in Vendetta.")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge, .accessoryCircular, .accessoryRectangular, .accessoryInline])
    }
}

// MARK: Configuration

/// A pin the owner can pick for a widget.
struct PinEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Pin"
    static let defaultQuery = PinQuery()

    let id: String
    let title: String

    init(_ pin: HomePin) {
        id = pin.page
        title = pin.title
    }

    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(title)") }
}

/// The pins the app last wrote, to pick from.
struct PinQuery: EntityQuery {
    private var pins: [HomePin] { HomePinStore.shared()?.read()?.pins ?? [] }

    func entities(for identifiers: [PinEntity.ID]) async throws -> [PinEntity] {
        let pins = pins
        return identifiers.compactMap { id in pins.first { $0.page == id }.map(PinEntity.init) }
    }

    func suggestedEntities() async throws -> [PinEntity] { pins.map(PinEntity.init) }
}

/// Which pins a widget shows; none picked shows the first ones.
struct PinsIntent: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Pins"
    static let description = IntentDescription("Choose the pages and apps this widget opens.")

    @Parameter(title: "Pins")
    var pins: [PinEntity]?

    init() {}
}

// MARK: Timeline

struct PinsEntry: TimelineEntry {
    let date: Date
    let content: HomePinsContent
}

struct PinsProvider: AppIntentTimelineProvider {
    /// What the gallery shows before the owner has pins.
    static let sample: [HomePin] = [
        HomePin(page: "gym-log", title: "Gym log", symbol: "list.bullet", glance: "Arms + Core · 9/22 sets", app: "vendetta/gym-log"),
        HomePin(page: "meals", title: "Meal log", symbol: "fork.knife", glance: "1,840 kcal today", app: "vendetta/meal-log"),
        HomePin(page: "plan", title: "Release plan", symbol: "doc.richtext"),
        HomePin(page: "board", title: "Board", symbol: "rectangle.split.3x1", glance: "3 in review"),
    ]

    func placeholder(in context: Context) -> PinsEntry {
        PinsEntry(date: Date(), content: .pins(HomePinsContent.choose(Self.sample, picked: nil, family: family(context))))
    }

    func snapshot(for configuration: PinsIntent, in context: Context) async -> PinsEntry {
        let entry = entry(configuration, context)
        if context.isPreview, case .pins = entry.content { return entry }
        return context.isPreview ? placeholder(in: context) : entry
    }

    func timeline(for configuration: PinsIntent, in context: Context) async -> Timeline<PinsEntry> {
        // The app reloads it whenever the pins change; this catches a glance written meanwhile.
        Timeline(entries: [entry(configuration, context)], policy: .after(Date().addingTimeInterval(HomePinWidget.refresh)))
    }

    private func entry(_ configuration: PinsIntent, _ context: Context) -> PinsEntry {
        let picked = configuration.pins?.map(\.id)
        return PinsEntry(date: Date(), content: HomePinsContent.load(HomePinStore.shared(), picked: picked, family: family(context)))
    }

    private func family(_ context: Context) -> HomePinFamily { HomePinFamily(context.family) }
}

extension HomePinFamily {
    init(_ family: WidgetFamily) {
        switch family {
        case .systemSmall: self = .systemSmall
        case .systemMedium: self = .systemMedium
        case .accessoryCircular: self = .accessoryCircular
        case .accessoryRectangular: self = .accessoryRectangular
        case .accessoryInline: self = .accessoryInline
        default: self = .systemLarge
        }
    }
}

// MARK: Views

struct PinsView: View {
    @Environment(\.widgetFamily) private var widgetFamily
    let entry: PinsEntry

    /// The list of pins in the app, for a widget with nothing to open.
    private static let list = URL(string: "vendetta://home-pins")!

    var body: some View {
        let family = HomePinFamily(widgetFamily)
        switch entry.content {
        case .pins(let pins) where !pins.isEmpty:
            pinned(pins, family)
        case .unavailable:
            note(HomePinWidget.unavailableText, family).widgetURL(Self.list)
        default:
            note(HomePinWidget.emptyText, family).widgetURL(Self.list)
        }
    }

    @ViewBuilder
    private func pinned(_ pins: [HomePin], _ family: HomePinFamily) -> some View {
        let first = pins[0]
        switch family {
        case .systemSmall:
            VStack(alignment: .leading, spacing: 6) {
                PinMark(symbol: first.symbol, size: 40)
                Spacer(minLength: 0)
                Text(first.title).font(.headline).lineLimit(2)
                if let glance = first.glance {
                    Text(glance).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
            .widgetURL(first.link)
        case .systemMedium:
            Grid(horizontalSpacing: 12, verticalSpacing: 12) {
                ForEach(0..<2, id: \.self) { row in
                    GridRow {
                        ForEach(0..<2, id: \.self) { column in
                            let index = row * 2 + column
                            if index < pins.count {
                                Link(destination: pins[index].link) { PinRow(pin: pins[index], compact: true) }
                            } else {
                                Color.clear
                            }
                        }
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .systemLarge:
            VStack(alignment: .leading, spacing: 0) {
                Text("Pins").font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.bottom, 6)
                ForEach(pins) { pin in
                    Link(destination: pin.link) { PinRow(pin: pin, compact: false) }
                        .frame(maxHeight: 56)
                    if pin != pins.last { Divider().padding(.leading, 48) }
                }
                Spacer(minLength: 0)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        case .accessoryCircular:
            ZStack {
                AccessoryWidgetBackground()
                VStack(spacing: 1) {
                    Image(systemName: first.symbol).font(.system(size: 18, weight: .medium))
                    Text(first.title).font(.system(size: 9, weight: .semibold)).lineLimit(1).minimumScaleFactor(0.7)
                        .padding(.horizontal, 6)
                }
            }
            .widgetAccentable()
            .widgetURL(first.link)
        case .accessoryRectangular:
            HStack(spacing: 8) {
                Image(systemName: first.symbol).font(.title3).widgetAccentable()
                VStack(alignment: .leading, spacing: 1) {
                    Text(first.title).font(.headline).lineLimit(1).widgetAccentable()
                    if let glance = first.glance {
                        Text(glance).font(.caption).lineLimit(2)
                    }
                }
                Spacer(minLength: 0)
            }
            .widgetURL(first.link)
        case .accessoryInline:
            Label(first.title, systemImage: first.symbol).widgetURL(first.link)
        }
    }

    @ViewBuilder
    private func note(_ text: String, _ family: HomePinFamily) -> some View {
        switch family {
        case .accessoryInline:
            Label("Vendetta", systemImage: "square.grid.2x2")
        case .accessoryCircular:
            ZStack {
                AccessoryWidgetBackground()
                Image(systemName: "square.grid.2x2").font(.title3)
            }
        default:
            VStack(alignment: .leading, spacing: 6) {
                Image(systemName: "square.grid.2x2").font(.title3).foregroundStyle(.secondary)
                Text(text).font(family == .accessoryRectangular ? .caption : .subheadline).foregroundStyle(.secondary)
                Spacer(minLength: 0)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }
}

/// A pin's icon: its symbol on a quiet circle, as the app's rows draw it.
struct PinMark: View {
    let symbol: String
    var size: CGFloat = 36

    var body: some View {
        Circle()
            .fill(Color(uiColor: .secondarySystemFill))
            .overlay {
                Image(systemName: symbol)
                    .font(.system(size: size * 0.42, weight: .medium))
                    .foregroundStyle(.primary)
            }
            .frame(width: size, height: size)
    }
}

/// A pin's icon, name, and glance in a line.
struct PinRow: View {
    let pin: HomePin
    var compact: Bool

    var body: some View {
        HStack(spacing: 10) {
            PinMark(symbol: pin.symbol, size: compact ? 32 : 36)
            VStack(alignment: .leading, spacing: 1) {
                Text(pin.title).font(compact ? .subheadline.weight(.semibold) : .body.weight(.semibold)).lineLimit(1)
                if let glance = pin.glance {
                    Text(glance).font(.caption).foregroundStyle(.secondary).lineLimit(compact ? 1 : 2)
                }
            }
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
        .contentShape(Rectangle())
    }
}
