import XCTest

/// Plays one capture script (shots.py's language) on the Mac's Simulator. Added to the scratch
/// app's UI tests by mac.py, never to the repository's. The runner gets, through xcodebuild's
/// TEST_RUNNER_ variables, CAPTURE_SCRIPT (one command a line) and CAPTURE_APP_ENV (a JSON object,
/// the app's environment). Commands: wait S, tap X Y, tapid ID, holdid ID S, drag X1 Y1 X2 Y2 S,
/// taptext LABEL, until WHAT, gone WHAT, tapat WHAT, type TEXT, openurl URL, shot PATH, tree (prints the screen's elements), quit. Coordinates are points, as isim takes them.
final class CaptureTests: XCTestCase {
    func testCapture() throws {
        let environment = ProcessInfo.processInfo.environment
        let script = try XCTUnwrap(environment["CAPTURE_SCRIPT"], "no CAPTURE_SCRIPT")
        let app = XCUIApplication()
        app.launchArguments = ["-UITestScenario", "paired"]
        if let json = environment["CAPTURE_APP_ENV"]?.data(using: .utf8),
            let extra = try JSONSerialization.jsonObject(with: json) as? [String: String]
        {
            app.launchEnvironment = extra
        }
        app.launch()
        for raw in script.split(whereSeparator: \.isNewline) {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.isEmpty { continue }
            let parts = line.split(separator: " ", maxSplits: 1).map(String.init)
            let rest = parts.count > 1 ? parts[1] : ""
            let numbers = rest.split(separator: " ").compactMap { Double($0) }
            print("capture: \(line)")
            switch parts[0] {
            case "wait":
                Thread.sleep(forTimeInterval: numbers.first ?? 1)
            case "tap":
                point(app, numbers[0], numbers[1]).tap()
            case "tapid" where rest.hasPrefix("alert-"):
                // A permission the simulator already holds asks nothing: then there is nothing to tap.
                if let button = alertButton(app, String(rest.dropFirst("alert-".count))) { button.tap() } else { print("capture: no \(rest)") }
            case "tapid":
                try element(app, rest).tap()
            case "taptext":
                // A button by its label, as a menu's items are, which carry no identifier.
                let button = app.buttons[rest].firstMatch
                XCTAssertTrue(button.waitForExistence(timeout: 10), "no button \(rest)")
                button.tap()
            case "until":
                XCTAssertTrue(shown(app, rest).waitForExistence(timeout: 90), "never showed: \(rest)")
            case "gone":
                XCTAssertTrue(shown(app, rest).waitForNonExistence(timeout: 90), "never went: \(rest)")
            case "tapat":
                let target = shown(app, rest)
                XCTAssertTrue(target.waitForExistence(timeout: 90), "never showed: \(rest)")
                target.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
            case "tree":
                print("== UI tree\n\(app.debugDescription)\n== end of UI tree")
            case "holdid":
                let words = rest.split(separator: " ").map(String.init)
                try element(app, words[0]).press(forDuration: Double(words[1]) ?? 1)
            case "drag":
                point(app, numbers[0], numbers[1]).press(forDuration: 0.2, thenDragTo: point(app, numbers[2], numbers[3]),
                                                        withVelocity: .slow, thenHoldForDuration: 0.1)
            case "type":
                app.typeText(rest)
            case "openurl":
                XCUIDevice.shared.system.open(try XCTUnwrap(URL(string: rest)))
            case "shot":
                let screen = XCUIScreen.main.screenshot()
                try screen.pngRepresentation.write(to: URL(fileURLWithPath: rest))
                let size = screen.image.size, scale = screen.image.scale
                print("screenshot \(rest) (\(Int(size.width * scale))x\(Int(size.height * scale)) px)")
            case "quit":
                app.terminate()
            default:
                XCTFail("bad script line: \(line)")
            }
        }
    }

    private func point(_ app: XCUIApplication, _ x: Double, _ y: Double) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    /// What play.py's `until` waits for: an element's identifier, or part of a text.
    private func shown(_ app: XCUIApplication, _ what: String) -> XCUIElement {
        app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier == %@ OR identifier BEGINSWITH %@ OR label CONTAINS %@ OR value CONTAINS %@", what, what + "~", what, what)).firstMatch
    }

    /// A system alert's button by its label, if one is up.
    private func alertButton(_ app: XCUIApplication, _ label: String) -> XCUIElement? {
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        return [springboard.alerts.buttons[label], app.alerts.buttons[label]].map(\.firstMatch).first { $0.waitForExistence(timeout: 3) }
    }

    /// An element by identifier in the app; a message's first part (`ID~0`) answers for the message.
    private func element(_ app: XCUIApplication, _ id: String) throws -> XCUIElement {
        let found = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier == %@ OR identifier BEGINSWITH %@", id, id + "~")).firstMatch
        if !found.waitForExistence(timeout: 10) {
            print("== UI tree without \(id)\n\(app.debugDescription)\n== end of UI tree")
            XCTFail("no element \(id)")
        }
        return found
    }
}
