import Foundation

/// The owner's Home Screen pins as the app hands them to its widget through their App Group:
/// one JSON file the app writes whenever the server's `home` list changes, and the widget reads
/// for each timeline. Plain Foundation, so the widget links it without the Rust kit.
public struct HomePin: Codable, Equatable, Hashable, Sendable, Identifiable {
    /// The page's name, as `vendetta://pin/PAGE` opens it.
    public var page: String
    public var title: String
    /// The SF Symbol the app drew for its icon.
    public var symbol: String
    /// One short line the page keeps, such as today's sets.
    public var glance: String?
    /// `SOURCE/ID` when the page is an app in use.
    public var app: String?

    public var id: String { page }

    public init(page: String, title: String, symbol: String, glance: String? = nil, app: String? = nil) {
        self.page = page
        self.title = title
        self.symbol = symbol
        self.glance = glance
        self.app = app
    }

    /// `vendetta://pin/PAGE`, which opens the page full screen in the app.
    public var link: URL { HomePinLink.url(page) }
}

/// The deep link a pin opens: `vendetta://pin/PAGE`.
public enum HomePinLink {
    public static let scheme = "vendetta"
    public static let host = "pin"

    public static func url(_ page: String) -> URL {
        var allowed = CharacterSet.urlPathAllowed
        allowed.remove("/")
        let path = page.addingPercentEncoding(withAllowedCharacters: allowed) ?? page
        return URL(string: "\(scheme)://\(host)/\(path)") ?? URL(string: "\(scheme)://\(host)")!
    }

    /// The page a link names, or nil when it is not a pin link.
    public static func page(_ url: URL) -> String? {
        guard url.scheme == scheme, url.host == host else { return nil }
        let parts = url.pathComponents.filter { $0 != "/" }
        guard parts.count == 1, let page = parts.first, !page.isEmpty else { return nil }
        return page
    }
}

/// The file the app writes and the widget reads.
public struct HomePinsFile: Codable, Equatable, Sendable {
    public var pins: [HomePin]
    /// When the app wrote it, in milliseconds since 1970.
    public var updated_ms: Int64

    public init(pins: [HomePin], updated: Date = Date()) {
        self.pins = pins
        self.updated_ms = Int64((updated.timeIntervalSince1970 * 1000).rounded())
    }
}

/// The pins file in a folder: the App Group's in the app and the widget, a scratch folder in tests.
public struct HomePinStore: Sendable {
    public static let fileName = "home-pins.json"

    public let root: URL

    public init(root: URL) {
        self.root = root
    }

    /// The store in the App Group the app and its extensions share, or nil when the build has
    /// none: unsigned, a simulator without one, or a widget whose profile has no App Group yet.
    public static func shared(bundleIdentifier: String? = Bundle.main.bundleIdentifier) -> HomePinStore? {
        #if os(Linux)
            return nil
        #else
            guard let bundleIdentifier,
                let container = FileManager.default.containerURL(
                    forSecurityApplicationGroupIdentifier: groupIdentifier(bundleIdentifier: bundleIdentifier))
            else { return nil }
            return HomePinStore(root: container.appendingPathComponent("Home", isDirectory: true))
        #endif
    }

    /// `group.` and the app's bundle ID, from the app's or one of its extensions' bundle IDs.
    public static func groupIdentifier(bundleIdentifier: String) -> String {
        var app = bundleIdentifier
        for suffix in [".widgets", ".share"] where app.hasSuffix(suffix) {
            app = String(app.dropLast(suffix.count))
        }
        return "group." + app
    }

    public var file: URL { root.appendingPathComponent(Self.fileName) }

    /// The pins the app last wrote; nil before it ever wrote them, or when unreadable.
    public func read() -> HomePinsFile? {
        guard let data = try? Data(contentsOf: file) else { return nil }
        return try? JSONDecoder().decode(HomePinsFile.self, from: data)
    }

    /// Replaces the file whole, so the widget never reads half of it.
    public func write(_ pins: [HomePin], now: Date = Date()) throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        try encoder.encode(HomePinsFile(pins: pins, updated: now)).write(to: file, options: .atomic)
    }
}

/// The widget's sizes, as WidgetKit names its families.
public enum HomePinFamily: String, CaseIterable, Sendable {
    case systemSmall, systemMedium, systemLarge, accessoryCircular, accessoryRectangular, accessoryInline

    /// How many pins it shows. Small and the accessories are one tap target, so one pin.
    public var capacity: Int {
        switch self {
        case .systemSmall, .accessoryCircular, .accessoryRectangular, .accessoryInline: 1
        case .systemMedium: 4
        case .systemLarge: 6
        }
    }

    /// Whether it has room for a pin's glance.
    public var showsGlance: Bool {
        switch self {
        case .systemMedium, .systemLarge, .accessoryRectangular, .systemSmall: true
        case .accessoryCircular, .accessoryInline: false
        }
    }
}

/// What a widget shows: the pins it has room for, none yet, or no shared file to read.
public enum HomePinsContent: Equatable, Sendable {
    /// No App Group: the widget cannot read what the app wrote.
    case unavailable
    /// The app has written no pins yet, or the owner has none.
    case empty
    case pins([HomePin])

    /// From the store (nil without an App Group), the pages the owner picked for this widget
    /// (nil or empty: the first pins), and the widget's size.
    public static func load(_ store: HomePinStore?, picked: [String]?, family: HomePinFamily) -> HomePinsContent {
        guard let store else { return .unavailable }
        let chosen = choose(store.read()?.pins ?? [], picked: picked, family: family)
        return chosen.isEmpty ? .empty : .pins(chosen)
    }

    /// The pins a widget shows: those picked that are still pinned, in the order picked, else
    /// the first pins; as many as the size holds.
    public static func choose(_ pins: [HomePin], picked: [String]?, family: HomePinFamily) -> [HomePin] {
        var seen = Set<String>()
        let byPage = Dictionary(pins.map { ($0.page, $0) }, uniquingKeysWith: { first, _ in first })
        let found = (picked ?? []).compactMap { page -> HomePin? in
            guard seen.insert(page).inserted else { return nil }
            return byPage[page]
        }
        return Array((found.isEmpty ? pins : found).prefix(family.capacity))
    }
}

public enum HomePinWidget {
    /// The widget's kind, which the app names to reload it.
    public static let kind = "dev.gngeorgiev.vendetta.home-pins"
    /// How long a timeline stands before the widget reads the file again on its own; the app
    /// reloads it whenever the pins change.
    public static let refresh: TimeInterval = 30 * 60
    /// What a widget without an App Group says.
    public static let unavailableText = "Open Vendetta to show your pins"
    /// What a widget with no pins says.
    public static let emptyText = "Add a page to the Home Screen from its menu in Vendetta"
}
