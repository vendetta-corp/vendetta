import Foundation

/// Terminal screens as `screens` sends them: rows of styled runs, drawn in a
/// palette that suits the theme. A screen is untrusted output: only its text
/// is shown, and only colors this module recognizes reach a style.
public typealias Screen = WireScreen

extension WireScreen {
    /// The `screens` reply: one entry per chat asked about.
    public static func list(_ value: JSON) -> [WireScreen]? {
        struct Reply: Decodable { var screens: [WireScreen] }
        return (try? value.decode(Reply.self))?.screens
    }

    /// Its width in columns: as sent, else its widest row.
    public var columns: Int {
        if let cols, cols > 0 { return Int(cols) }
        return max(1, (lines ?? []).map { $0.reduce(0) { $0 + TermWidth.columns($1.t) } }.max() ?? 1)
    }
}

/// How many terminal columns text takes: a screen sends one character per
/// column, and a wide one, as CJK or an emoji, once for its two.
public enum TermWidth {
    public static func columns(_ text: String) -> Int {
        text.reduce(0) { $0 + columns($1) }
    }

    public static func columns(_ character: Character) -> Int {
        guard let scalar = character.unicodeScalars.first else { return 0 }
        return isWide(scalar) ? 2 : 1
    }

    /// East Asian wide and fullwidth characters, and emoji shown as emoji.
    static func isWide(_ scalar: Unicode.Scalar) -> Bool {
        if scalar.properties.isEmojiPresentation { return true }
        switch scalar.value {
        case 0x1100...0x115F, 0x2E80...0x303E, 0x3041...0x33FF, 0x3400...0x4DBF, 0x4E00...0x9FFF, 0xA000...0xA4CF,
            0xA960...0xA97F, 0xAC00...0xD7A3, 0xF900...0xFAFF, 0xFE10...0xFE19, 0xFE30...0xFE6F, 0xFF00...0xFF60,
            0xFFE0...0xFFE6, 0x1B000...0x1B2FF, 0x20000...0x3FFFD:
            return true
        default:
            return false
        }
    }
}

/// The screens the app last read, by chat, and the hashes to send back so
/// unchanged ones come back without their lines.
public struct ScreenStore: Equatable, Sendable {
    public private(set) var screens: [String: Screen] = [:]

    public init() {}

    public subscript(topic: String) -> Screen? { screens[topic] }

    /// The `screens` request for these chats, each with the hash last read.
    public func request(_ topics: [String]) -> JSON {
        ["topics": .array(Array(topics.prefix(Board.screensPerPoll)).map { topic in
            var entry: [String: JSON] = ["topic": .string(topic)]
            if let hash = screens[topic]?.hash { entry["hash"] = .string(hash) }
            return .object(entry)
        })]
    }

    /// Takes a reply in: a screen with lines replaces the one shown, one
    /// without lines is unchanged, and one that is unavailable says why.
    /// Returns the chats whose screen changed.
    @discardableResult
    public mutating func apply(_ replies: [Screen]) -> [String] {
        var changed: [String] = []
        for reply in replies {
            let known = screens[reply.topic]
            let next: Screen?
            if reply.lines != nil {
                next = reply
            } else if let unavailable = reply.unavailable {
                next = known?.unavailable == unavailable
                    ? known : Screen(topic: reply.topic, hash: nil, cols: nil, rows: nil, lines: nil, unavailable: unavailable)
            } else {
                next = known
            }
            guard let next, next != known else { continue }
            screens[reply.topic] = next
            changed.append(reply.topic)
        }
        return changed
    }

    /// Forgets the chats no longer on the board.
    public mutating func keep(_ topics: Set<String>) {
        screens = screens.filter { topics.contains($0.key) }
    }
}

/// A color as red, green, and blue bytes.
public struct TermColor: Hashable, Sendable, CustomStringConvertible {
    public var r: UInt8
    public var g: UInt8
    public var b: UInt8

    public init(r: UInt8, g: UInt8, b: UInt8) {
        self.r = r
        self.g = g
        self.b = b
    }

    /// `#rrggbb`, in either case; nothing for anything else.
    public init?(hex: String) {
        guard hex.count == 7, hex.first == "#" else { return nil }
        let digits = hex.dropFirst()
        guard digits.allSatisfy(\.isHexDigit), let value = UInt32(digits, radix: 16) else { return nil }
        self.init(r: UInt8((value >> 16) & 255), g: UInt8((value >> 8) & 255), b: UInt8(value & 255))
    }

    public var description: String { String(format: "#%02x%02x%02x", r, g, b) }

    /// WCAG relative luminance.
    public var luminance: Double {
        func channel(_ c: UInt8) -> Double {
            let v = Double(c) / 255
            return v <= 0.03928 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }

    /// WCAG contrast ratio, 1 to 21.
    public func contrast(_ other: TermColor) -> Double {
        let (x, y) = (luminance, other.luminance)
        return (max(x, y) + 0.05) / (min(x, y) + 0.05)
    }

    /// This color moved `t` of the way to `other`.
    public func mix(_ other: TermColor, _ t: Double) -> TermColor {
        func channel(_ a: UInt8, _ b: UInt8) -> UInt8 { UInt8((Double(a) + (Double(b) - Double(a)) * t).rounded()) }
        return TermColor(r: channel(r, other.r), g: channel(g, other.g), b: channel(b, other.b))
    }
}

/// The colors a terminal screen is drawn in.
public struct TermPalette: Equatable, Sendable {
    /// The default background and text.
    public var bg: TermColor
    public var fg: TermColor
    /// Colors "0" to "15": black, red, green, yellow, blue, magenta, cyan, white, then their bright forms.
    public var ansi: [TermColor]

    public init(bg: String, fg: String, ansi: [String]) {
        self.bg = TermColor(hex: bg)!
        self.fg = TermColor(hex: fg)!
        self.ansi = ansi.map { TermColor(hex: $0)! }
    }

    /// A near-black ground at night and a near-white sheet by day, each with
    /// hues that read on it.
    public static let dark = TermPalette(
        bg: "#0d0d10", fg: "#e2e2e7",
        ansi: [
            "#2c2c33", "#ff6b6e", "#5fd27d", "#e8c15e", "#6aa8ff", "#d08cf0", "#58d0d6", "#c7c7cc",
            "#737379", "#ff8a8c", "#89e29d", "#f6d476", "#8dc1ff", "#e2acfa", "#82e0e5", "#f5f5f7",
        ])
    public static let light = TermPalette(
        bg: "#fcfcfd", fg: "#1c1c1e",
        ansi: [
            "#1c1c1e", "#c22d35", "#14773a", "#9a6700", "#245fc0", "#8a3ca6", "#007a85", "#6e6e73",
            "#55555b", "#d0434a", "#2b8a4b", "#b07803", "#3c74d0", "#9c52b9", "#008b97", "#98989d",
        ])

    /// A run's color: "0" to "15" from this palette, `#rrggbb` as sent, anything else the default.
    public func color(_ value: String?) -> TermColor? {
        guard let value else { return nil }
        if let index = Int(value), (0...15).contains(index), String(index) == value { return ansi[index] }
        return TermColor(hex: value)
    }

    /// Text at least this readable on the terminal's own ground; programs pick colors for some other theme.
    public static let minContrast = 3.0

    /// A foreground nudged toward `toward` until it reads on `ground`.
    static func readable(_ color: TermColor, on ground: TermColor, toward: TermColor) -> TermColor {
        var shown = color
        var t = 0.15
        while shown.contrast(ground) < minContrast && t <= 1 {
            shown = color.mix(toward, t)
            t += 0.15
        }
        return shown
    }

    /// How a run looks in this palette: inverse swaps its colors (the defaults
    /// standing in for missing ones), dim fades its text toward its ground, and
    /// colors that would not read on the theme's ground are brought closer to its text.
    public func style(_ run: WireScreenRun) -> RunStyle {
        var fg = color(run.fg)
        var bg = color(run.bg)
        if run.v == true { (fg, bg) = (bg ?? self.bg, fg ?? self.fg) }
        if let shown = fg, bg == nil { fg = Self.readable(shown, on: self.bg, toward: self.fg) }
        if fg == nil, let ground = bg, self.fg.contrast(ground) < Self.minContrast {
            fg = self.bg.contrast(ground) > self.fg.contrast(ground) ? self.bg : self.fg
        }
        if run.d == true { fg = (fg ?? self.fg).mix(bg ?? self.bg, 0.45) }
        return RunStyle(
            fg: fg == self.fg ? nil : fg, bg: bg == self.bg ? nil : bg,
            bold: run.b == true, italic: run.i == true, underline: run.u == true)
    }
}

/// A run's look; nil colors are the terminal's own.
public struct RunStyle: Hashable, Sendable {
    public var fg: TermColor?
    public var bg: TermColor?
    public var bold = false
    public var italic = false
    public var underline = false

    public init(fg: TermColor? = nil, bg: TermColor? = nil, bold: Bool = false, italic: Bool = false, underline: Bool = false) {
        self.fg = fg
        self.bg = bg
        self.bold = bold
        self.italic = italic
        self.underline = underline
    }

    public var isPlain: Bool { self == RunStyle() }

    /// The font size at which `cols` monospace columns fill `width`; `advance`
    /// is a character's width per point of size.
    public static func fontSize(cols: Int, width: Double, advance: Double = 0.6) -> Double {
        width / (Double(max(1, cols)) * advance)
    }
}
