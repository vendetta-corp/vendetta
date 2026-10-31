import XCTest

@testable import MuxscopeKit

func termRun(_ t: String, fg: String? = nil, bg: String? = nil, b: Bool? = nil, d: Bool? = nil, i: Bool? = nil, u: Bool? = nil, v: Bool? = nil)
    -> WireScreenRun
{
    WireScreenRun(t: t, fg: fg, bg: bg, b: b, d: d, i: i, u: u, v: v)
}

final class ScreenStyleTests: XCTestCase {
    let dark = TermPalette.dark
    let light = TermPalette.light

    func testPaletteNumbersComeFromTheThemeHexAsSentAndAnythingElseIsIgnored() {
        XCTAssertEqual(dark.color("1"), dark.ansi[1])
        XCTAssertEqual(light.color("15"), light.ansi[15])
        XCTAssertNil(dark.color("16"))
        XCTAssertNil(dark.color("01"))
        XCTAssertNil(dark.color("-1"))
        XCTAssertEqual(dark.color("#A0B1C2"), TermColor(r: 0xa0, g: 0xb1, b: 0xc2))
        XCTAssertEqual(dark.color("#A0B1C2")?.description, "#a0b1c2")
        XCTAssertNil(dark.color("red"))
        XCTAssertNil(dark.color("#fff; background:url(x)"))
        XCTAssertNil(TermColor(hex: "#12345"))
        XCTAssertNil(TermColor(hex: "#12345g"))
        XCTAssertNil(dark.color(nil))
    }

    func testStylesBoldItalicUnderlineAndLeavesDefaultsUnset() {
        XCTAssertTrue(dark.style(termRun("plain")).isPlain)
        XCTAssertEqual(
            dark.style(termRun("x", fg: "2", b: true, i: true, u: true)),
            RunStyle(fg: dark.ansi[2], bold: true, italic: true, underline: true))
        XCTAssertEqual(
            dark.style(termRun("x", fg: "#ff0000", bg: "#00ff00")),
            RunStyle(fg: TermColor(hex: "#ff0000"), bg: TermColor(hex: "#00ff00")))
        // The terminal's own colors are left to it.
        XCTAssertTrue(dark.style(termRun("x", fg: dark.fg.description)).isPlain)
    }

    func testInverseSwapsTheColorsWithTheDefaultsForMissingOnes() {
        XCTAssertEqual(dark.style(termRun("x", v: true)), RunStyle(fg: dark.bg, bg: dark.fg))
        XCTAssertEqual(light.style(termRun("x", fg: "4", v: true)), RunStyle(fg: light.bg, bg: light.ansi[4]))
    }

    func testDimFadesTheTextTowardItsGround() {
        XCTAssertEqual(dark.style(termRun("x", d: true)), RunStyle(fg: dark.fg.mix(dark.bg, 0.45)))
    }

    func testKeepsTextReadableOnTheThemesGround() throws {
        // White text meant for a dark terminal darkens on the light one, and the reverse.
        let onLight = try XCTUnwrap(light.style(termRun("x", fg: "#ffffff")).fg)
        XCTAssertGreaterThanOrEqual(onLight.contrast(light.bg), 3)
        let onDark = try XCTUnwrap(dark.style(termRun("x", fg: "#000000")).fg)
        XCTAssertGreaterThanOrEqual(onDark.contrast(dark.bg), 3)
        // A dark highlight keeps its default text readable.
        XCTAssertEqual(light.style(termRun("x", bg: "#1f3d2a")), RunStyle(fg: light.bg, bg: TermColor(hex: "#1f3d2a")))
        // Every palette color reads on its own ground.
        for palette in [dark, light] {
            for color in palette.ansi[1...6] {
                XCTAssertGreaterThanOrEqual(color.contrast(palette.bg), 3, "\(color) on \(palette.bg)")
            }
            XCTAssertGreaterThanOrEqual(palette.fg.contrast(palette.bg), 12)
        }
    }

    func testMixesAndMeasuresContrastLikeWCAG() {
        let black = TermColor(r: 0, g: 0, b: 0)
        let white = TermColor(r: 255, g: 255, b: 255)
        XCTAssertEqual(black.contrast(white), 21, accuracy: 1e-9)
        XCTAssertEqual(black.mix(white, 0.5), TermColor(r: 128, g: 128, b: 128))
    }

    func testAScreensFontFitsItsColumnsToTheWindow() {
        XCTAssertEqual(RunStyle.fontSize(cols: 80, width: 640, advance: 0.6), 13.333, accuracy: 0.001)
        XCTAssertEqual(RunStyle.fontSize(cols: 200, width: 640, advance: 0.6), 5.333, accuracy: 0.001)
        XCTAssertEqual(RunStyle.fontSize(cols: 0, width: 6, advance: 0.6), 10, accuracy: 0.001)
    }
}

final class TermWidthTests: XCTestCase {
    func testWideCharactersTakeTwoColumns() {
        XCTAssertEqual(TermWidth.columns("ab"), 2)
        XCTAssertEqual(TermWidth.columns("日本"), 4)
        XCTAssertEqual(TermWidth.columns("한글"), 4)
        XCTAssertEqual(TermWidth.columns("🙂x"), 3)
        XCTAssertEqual(TermWidth.columns("ＡＢ"), 4)
        // Combined characters take one column; terminal symbols stay narrow.
        XCTAssertEqual(TermWidth.columns("e\u{301}"), 1)
        XCTAssertEqual(TermWidth.columns("⏺ ⎿ ─│╭"), 7)
        // A screen without cols is as wide as its widest row, counted in columns.
        let screen = Screen(topic: "t", hash: nil, cols: nil, rows: nil, lines: [[termRun("日本"), termRun("x")]], unavailable: nil)
        XCTAssertEqual(screen.columns, 5)
    }
}

final class ScreenStoreTests: XCTestCase {
    func testReadsAScreensReplyWithAndWithoutLines() throws {
        let screens = try XCTUnwrap(
            Screen.list([
                "screens": [
                    ["topic": "t1", "hash": "h1", "cols": 120, "rows": 40, "lines": [[["t": "$ ", "fg": "2", "b": true], ["t": "ls"]], []]],
                    ["topic": "t2", "hash": "h2"],
                    ["topic": "t3", "unavailable": "no_terminal"],
                ]
            ]))
        XCTAssertEqual(screens.map(\.topic), ["t1", "t2", "t3"])
        XCTAssertEqual(screens[0].lines?[0], [termRun("$ ", fg: "2", b: true), termRun("ls")])
        XCTAssertEqual(screens[0].columns, 120)
        XCTAssertNil(screens[1].lines)
        XCTAssertEqual(screens[2].unavailable, "no_terminal")
        XCTAssertNil(Screen.list([:]))
        // Without cols, its widest row.
        let narrow = Screen(topic: "t", hash: nil, cols: nil, rows: nil, lines: [[termRun("abc"), termRun("de")], [termRun("x")]], unavailable: nil)
        XCTAssertEqual(narrow.columns, 5)
    }

    func testSendsBackHashesAndKeepsScreensWhoseHashIsUnchanged() {
        var store = ScreenStore()
        XCTAssertEqual(store.request(["t1", "t2"]), ["topics": [["topic": "t1"], ["topic": "t2"]]])
        let first = Screen(topic: "t1", hash: "h1", cols: 80, rows: 2, lines: [[termRun("one")], [termRun("two")]], unavailable: nil)
        XCTAssertEqual(store.apply([first, Screen(topic: "t2", hash: nil, cols: nil, rows: nil, lines: nil, unavailable: "no_terminal")]), ["t1", "t2"])
        XCTAssertEqual(store.request(["t1", "t2"]), ["topics": [["topic": "t1", "hash": "h1"], ["topic": "t2"]]])
        // The same hash comes back without lines: nothing changes.
        XCTAssertEqual(store.apply([Screen(topic: "t1", hash: "h1", cols: nil, rows: nil, lines: nil, unavailable: nil)]), [])
        XCTAssertEqual(store["t1"], first)
        // Still unavailable for the same reason: nothing changes either.
        XCTAssertEqual(store.apply([Screen(topic: "t2", hash: nil, cols: nil, rows: nil, lines: nil, unavailable: "no_terminal")]), [])
        // A new screen replaces it; a screen that went away says why.
        let second = Screen(topic: "t1", hash: "h2", cols: 80, rows: 1, lines: [[termRun("three")]], unavailable: nil)
        XCTAssertEqual(store.apply([second]), ["t1"])
        XCTAssertEqual(store["t1"]?.lines?.count, 1)
        XCTAssertEqual(store.apply([Screen(topic: "t1", hash: nil, cols: nil, rows: nil, lines: nil, unavailable: "not_live")]), ["t1"])
        XCTAssertEqual(store["t1"]?.unavailable, "not_live")
        XCTAssertNil(store["t1"]?.hash)
        // Never more than a request holds; chats that left are forgotten.
        XCTAssertEqual(store.request((0..<30).map { "t\($0)" })["topics"].array?.count, 24)
        store.keep(["t2"])
        XCTAssertNil(store["t1"])
        XCTAssertNotNil(store["t2"])
    }
}
