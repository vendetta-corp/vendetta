import Foundation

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

/// A project's own color: hue `45 + 30 × color` degrees, at a lightness that
/// reads on each theme.
public enum ProjectColor {
    /// The 12 colors a project can have.
    public static let all: [UInt32] = Array(0..<12)

    /// Each color's name, by its hue: 45° amber round to 15° orange.
    public static func name(_ color: UInt32) -> String {
        projectColorName(color: color)
    }

    public static func hue(_ color: UInt32) -> Double {
        Double((45 + 30 * Int(color % 12)) % 360)
    }

    /// The grounds it is drawn on: the board by day, a header at night.
    public static let lightGround = TermColor(r: 0xf2, g: 0xf2, b: 0xf7)
    public static let darkGround = TermColor(r: 0x1c, g: 0x1c, b: 0x1e)
    /// What a border needs to read on its ground.
    public static let minContrast = 3.0

    /// The color on the light or dark theme, for borders, headers, and lines:
    /// HSL(h, 65%, 42%) by day and HSL(h, 70%, 62%) at night, darkened or
    /// lightened where a hue would not read on its ground.
    public static func rgb(_ color: UInt32, dark: Bool) -> TermColor {
        let hue = hue(color)
        var lightness = dark ? 0.62 : 0.42
        var shown = hsl(hue, dark ? 0.70 : 0.65, lightness)
        let ground = dark ? darkGround : lightGround
        while shown.contrast(ground) < minContrast && lightness > 0.05 && lightness < 0.95 {
            lightness += dark ? 0.02 : -0.02
            shown = hsl(hue, dark ? 0.70 : 0.65, lightness)
        }
        return shown
    }

    /// HSL (hue in degrees, saturation and lightness 0 to 1) as RGB.
    public static func hsl(_ hue: Double, _ saturation: Double, _ lightness: Double) -> TermColor {
        let chroma = (1 - abs(2 * lightness - 1)) * saturation
        let h = hue.truncatingRemainder(dividingBy: 360) / 60
        let x = chroma * (1 - abs(h.truncatingRemainder(dividingBy: 2) - 1))
        let (r, g, b): (Double, Double, Double) =
            switch Int(h) {
            case 0: (chroma, x, 0)
            case 1: (x, chroma, 0)
            case 2: (0, chroma, x)
            case 3: (0, x, chroma)
            case 4: (x, 0, chroma)
            default: (chroma, 0, x)
            }
        let m = lightness - chroma / 2
        func byte(_ v: Double) -> UInt8 { UInt8(max(0, min(255, ((v + m) * 255).rounded()))) }
        return TermColor(r: byte(r), g: byte(g), b: byte(b))
    }
}
