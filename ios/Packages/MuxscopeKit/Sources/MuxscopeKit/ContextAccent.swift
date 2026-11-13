/// The app's accent taken from the project or team on screen: a board colour
/// made to read on the app's pages, and what to draw on it.
/// Pure logic the web kit repeats (`web/src/kit/accent.ts`); a later move to
/// `crates/kit` can serve both.
public enum ContextAccent {
    /// What tinted text and icons need against the page they sit on (WCAG non-text).
    public static let minContrast = 3.0

    /// The app's grounds an accent sits on in each mode: the page and the
    /// inset surface (composer, dock, cards).
    public static let lightGrounds = [TermColor(r: 0xfb, g: 0xfb, b: 0xfc), TermColor(r: 0xf0, g: 0xf0, b: 0xf2)]
    public static let darkGrounds = [TermColor(r: 0x17, g: 0x17, b: 0x19), TermColor(r: 0x24, g: 0x24, b: 0x26)]

    /// Board colour `index` as the accent in light or dark mode.
    public static func rgb(_ index: UInt32, dark: Bool) -> TermColor {
        readable(ProjectColor.rgb(index, dark: dark), dark: dark)
    }

    /// `color` darkened (light mode) or lightened (dark mode) in small steps
    /// until it has `minContrast` against every ground of that mode.
    public static func readable(_ color: TermColor, dark: Bool) -> TermColor {
        let grounds = dark ? darkGrounds : lightGrounds
        let toward = dark ? TermColor(r: 255, g: 255, b: 255) : TermColor(r: 0, g: 0, b: 0)
        var shown = color
        var step = 0
        while grounds.contains(where: { shown.contrast($0) < minContrast }) && step < 25 {
            step += 1
            shown = color.mix(toward, Double(step) * 0.04)
        }
        return shown
    }

    /// White or black, whichever reads better on `color`: the glyph on a
    /// filled accent button.
    public static func foreground(on color: TermColor) -> TermColor {
        let white = TermColor(r: 255, g: 255, b: 255)
        let black = TermColor(r: 0, g: 0, b: 0)
        return color.contrast(white) >= color.contrast(black) ? white : black
    }
}
