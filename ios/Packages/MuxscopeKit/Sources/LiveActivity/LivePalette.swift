import Foundation

/// The apps' 12 project colours (MuxscopeKit's `ProjectColor.rgb`): hue
/// `45 + 30 × color`, HSL(h, 65%, 42%) by day and HSL(h, 70%, 62%) at night,
/// darkened or lightened until it reads on its ground. Copied here because the
/// widget links no Rust kit; `LivePaletteTests` checks the two agree.
public enum LivePalette {
    public static func rgb(_ color: Int, dark: Bool) -> (r: UInt8, g: UInt8, b: UInt8) {
        let hue = Double((45 + 30 * (((color % 12) + 12) % 12)) % 360)
        let ground: (UInt8, UInt8, UInt8) = dark ? (0x1c, 0x1c, 0x1e) : (0xf2, 0xf2, 0xf7)
        var lightness = dark ? 0.62 : 0.42
        var shown = hsl(hue, dark ? 0.70 : 0.65, lightness)
        while contrast(shown, ground) < 3 && lightness > 0.05 && lightness < 0.95 {
            lightness += dark ? 0.02 : -0.02
            shown = hsl(hue, dark ? 0.70 : 0.65, lightness)
        }
        return shown
    }

    public static func hsl(_ hue: Double, _ saturation: Double, _ lightness: Double) -> (r: UInt8, g: UInt8, b: UInt8) {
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
        return (byte(r), byte(g), byte(b))
    }

    public static func contrast(_ a: (r: UInt8, g: UInt8, b: UInt8), _ b: (UInt8, UInt8, UInt8)) -> Double {
        func channel(_ c: UInt8) -> Double {
            let v = Double(c) / 255
            return v <= 0.03928 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
        }
        func luminance(_ c: (UInt8, UInt8, UInt8)) -> Double {
            0.2126 * channel(c.0) + 0.7152 * channel(c.1) + 0.0722 * channel(c.2)
        }
        let (x, y) = (luminance((a.r, a.g, a.b)), luminance(b))
        return (max(x, y) + 0.05) / (min(x, y) + 0.05)
    }
}
