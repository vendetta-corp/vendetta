import LiveActivity
import MuxscopeKit
import XCTest

/// The widget's copy of the project colours draws each of the 12 as the app does.
final class LivePaletteTests: XCTestCase {
    func testTheWidgetsColoursAreTheApps() {
        for color in 0..<12 {
            for dark in [false, true] {
                let app = ProjectColor.rgb(UInt32(color), dark: dark)
                let widget = LivePalette.rgb(color, dark: dark)
                XCTAssertEqual([widget.r, widget.g, widget.b], [app.r, app.g, app.b], "colour \(color), dark \(dark)")
            }
        }
    }
}
