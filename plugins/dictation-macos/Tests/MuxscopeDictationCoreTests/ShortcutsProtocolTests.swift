import XCTest

@testable import MuxscopeDictationCore

final class ShortcutsProtocolTests: XCTestCase {
  func testTheSocketIsBesideTheWorkersOthers() {
    XCTAssertEqual(
      ShortcutsSocket.path(environment: [:], home: "/Users/me"),
      "/Users/me/.local/state/muxscope/shortcuts/hotkeys.sock"
    )
    XCTAssertEqual(
      ShortcutsSocket.path(environment: ["XDG_RUNTIME_DIR": "/run/me", "XDG_STATE_HOME": "/s"], home: "/Users/me"),
      "/run/me/muxscope/shortcuts/hotkeys.sock"
    )
    XCTAssertEqual(
      ShortcutsSocket.path(environment: ["XDG_RUNTIME_DIR": "relative"], home: "/Users/me"),
      "/Users/me/.local/state/muxscope/shortcuts/hotkeys.sock"
    )
  }

  func testKeysAsMuxscopeWritesThemBecomeMacChords() {
    XCTAssertEqual(ShortcutsChord.parse("alt+s"), ShortcutsChord(keyCode: 1, modifiers: [.option]))
    XCTAssertEqual(
      ShortcutsChord.parse("super+shift+ctrl+alt+g"),
      ShortcutsChord(keyCode: 5, modifiers: [.command, .shift, .control, .option])
    )
    XCTAssertEqual(ShortcutsChord.parse("escape"), ShortcutsChord(keyCode: 53, modifiers: []))
    XCTAssertEqual(ShortcutsChord.parse("ctrl+f12"), ShortcutsChord(keyCode: 111, modifiers: [.control]))
    for bad in ["alt+alt+s", "meta+s", "alt+", "Alt+S", "alt+nosuchkey", ""] {
      XCTAssertNil(ShortcutsChord.parse(bad), bad)
    }
  }

  func testTheKeysArriveAndAPressAnswers() throws {
    let line = Data(
      #"{"type":"keys","keys":[{"id":0,"key":"alt+s","description":"Muxscope chooser"}]}"#.utf8)
    XCTAssertEqual(
      try ShortcutsMessage.decode(line: line),
      .keys([ShortcutsKey(id: 0, key: "alt+s", description: "Muxscope chooser")])
    )
    XCTAssertEqual(
      try ShortcutsMessage.decode(line: Data(#"{"type":"keys","keys":[]}"#.utf8)), .keys([]))
    XCTAssertEqual(
      try ShortcutsMessage.decode(line: Data(#"{"type":"activate","pids":[42,7]}"#.utf8)),
      .activate([42, 7])
    )
    XCTAssertThrowsError(try ShortcutsMessage.decode(line: Data(#"{"type":"run"}"#.utf8)))
    let press = try ShortcutsPress(id: 0, pid: 4242).line()
    XCTAssertEqual(press.last, 0x0a)
    let decoded = try JSONSerialization.jsonObject(with: press.dropLast()) as? [String: Any]
    XCTAssertEqual(decoded?["type"] as? String, "pressed")
    XCTAssertEqual(decoded?["id"] as? Int, 0)
    XCTAssertEqual(decoded?["pid"] as? Int, 4242)
  }
}
