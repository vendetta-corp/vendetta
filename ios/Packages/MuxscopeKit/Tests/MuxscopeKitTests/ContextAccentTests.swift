import XCTest

@testable import MuxscopeKit

final class ContextAccentTests: XCTestCase {
    func testEveryBoardColourReadsOnEveryGroundInBothModes() {
        for index in ProjectColor.all {
            for dark in [false, true] {
                let accent = ContextAccent.rgb(index, dark: dark)
                for ground in dark ? ContextAccent.darkGrounds : ContextAccent.lightGrounds {
                    XCTAssertGreaterThanOrEqual(accent.contrast(ground), ContextAccent.minContrast, "\(index) dark=\(dark) on \(ground)")
                }
            }
        }
    }

    func testTooLightAndTooDarkColoursAreNudged() {
        let pale = TermColor(r: 0xff, g: 0xee, b: 0x88)
        let light = ContextAccent.readable(pale, dark: false)
        XCTAssertNotEqual(light, pale)
        XCTAssertLessThan(light.luminance, pale.luminance)
        XCTAssertGreaterThanOrEqual(light.contrast(ContextAccent.lightGrounds[1]), ContextAccent.minContrast)

        let deep = TermColor(r: 0x20, g: 0x10, b: 0x60)
        let dark = ContextAccent.readable(deep, dark: true)
        XCTAssertGreaterThan(dark.luminance, deep.luminance)
        XCTAssertGreaterThanOrEqual(dark.contrast(ContextAccent.darkGrounds[1]), ContextAccent.minContrast)
    }

    func testReadableColoursStayAsTheyAre() {
        let blue = TermColor(r: 0x1f, g: 0x5f, b: 0xbf)
        XCTAssertEqual(ContextAccent.readable(blue, dark: false), blue)
    }

    func testForegroundPicksTheBetterOfWhiteAndBlack() {
        XCTAssertEqual(ContextAccent.foreground(on: TermColor(r: 0x10, g: 0x30, b: 0x80)), TermColor(r: 255, g: 255, b: 255))
        XCTAssertEqual(ContextAccent.foreground(on: TermColor(r: 0xa0, g: 0xe0, b: 0x90)), TermColor(r: 0, g: 0, b: 0))
        for index in ProjectColor.all {
            for dark in [false, true] {
                let accent = ContextAccent.rgb(index, dark: dark)
                XCTAssertGreaterThanOrEqual(accent.contrast(ContextAccent.foreground(on: accent)), 4.5, "\(index) dark=\(dark)")
            }
        }
    }
}
