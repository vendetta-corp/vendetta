import XCTest

@testable import MuxscopeDictationCore

final class ShortcutKeyTests: XCTestCase {
  func testResolvesReadableKeysToMacVirtualKeyCodes() {
    let cases: [(String, String, UInt32)] = [
      ("a", "a", 0),
      ("D", "d", 2),
      ("0", "0", 29),
      ("-", "-", 27),
      ("space", "space", 49),
      ("return", "return", 36),
      ("tab", "tab", 48),
      ("escape", "escape", 53),
      ("delete", "delete", 51),
      ("home", "home", 115),
      ("page_down", "page_down", 121),
      ("left", "left", 123),
      ("f1", "f1", 122),
      ("f12", "f12", 111),
      ("f20", "f20", 90),
    ]

    for (input, expectedName, expectedCode) in cases {
      let resolved = ShortcutKey.resolve(input)
      XCTAssertEqual(resolved?.name, expectedName, input)
      XCTAssertEqual(resolved?.keyCode, expectedCode, input)
    }
  }

  func testNormalizesWhitespaceAndCommonAliases() {
    let cases: [(String, String, UInt32)] = [
      ("  D  ", "d", 2),
      ("enter", "return", 36),
      ("esc", "escape", 53),
      ("backspace", "delete", 51),
      ("arrow_left", "left", 123),
      ("arrow_right", "right", 124),
      ("arrow_down", "down", 125),
      ("arrow_up", "up", 126),
    ]

    for (input, expectedName, expectedCode) in cases {
      let resolved = ShortcutKey.resolve(input)
      XCTAssertEqual(resolved?.name, expectedName, input)
      XCTAssertEqual(resolved?.keyCode, expectedCode, input)
    }
  }

  func testRejectsUnsupportedOrModifierOnlyKeys() {
    for input in [
      "",
      " ",
      "not-a-key",
      "f21",
      "command",
      "shift",
      String(repeating: "d", count: 65),
    ] {
      XCTAssertNil(ShortcutKey.resolve(input), input)
    }
  }

  func testEveryDocumentedKeyNameResolves() {
    let characters = "abcdefghijklmnopqrstuvwxyz0123456789`-=[]\\;',./"
    for character in characters {
      XCTAssertNotNil(ShortcutKey.resolve(String(character)), String(character))
    }
    for name in [
      "space",
      "return",
      "tab",
      "escape",
      "delete",
      "forward_delete",
      "home",
      "end",
      "page_up",
      "page_down",
      "help",
      "left",
      "right",
      "up",
      "down",
    ] {
      XCTAssertNotNil(ShortcutKey.resolve(name), name)
    }
    for number in 1...20 {
      let name = "f\(number)"
      XCTAssertNotNil(ShortcutKey.resolve(name), name)
    }
  }
}
