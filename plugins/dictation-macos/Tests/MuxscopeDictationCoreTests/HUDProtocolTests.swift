import Foundation
import XCTest

@testable import MuxscopeDictationCore

final class HUDProtocolTests: XCTestCase {
  func testDecodesWhatMuxscopeHudSends() throws {
    let settings = try HUDMessage.decode(
      line: Data(
        #"{"type":"settings","width_px":380,"font_size":15.0,"opacity":0.75,"layer":"top","monitor":null}"#
          .utf8
      )
    )
    XCTAssertEqual(settings, .settings(.standard))

    let cards = try HUDMessage.decode(
      line: Data(
        #"""
        {"type":"cards","cards":[{"id":"agents","section":{"title":"Agents","icon":"*",
        "summary":[{"text":"1","color":"#a6e3a1"},{"text":" running","color":"muted"}],
        "rows":[{"icons":[{"text":"▶","color":"primary"}],"text":"Fix the bug","detail":"muxscope:0",
        "tooltip":"","command":[],"agent":"%12"},{"text":"note","command":[],"agent":null}],
        "empty":"","footer":"","error":""},"minimized":false,"position":{"right":4,"top":8}},
        {"id":"todo","section":{"title":"To-do","rows":[]},"minimized":true,"position":null}]}
        """#.replacingOccurrences(of: "\n", with: "").utf8
      )
    )
    guard case .cards(let decoded) = cards else {
      return XCTFail("Expected cards, got \(cards)")
    }
    XCTAssertEqual(decoded.map(\.id), ["agents", "todo"])
    let agents = decoded[0]
    XCTAssertEqual(
      agents.section.summary,
      .spans([HUDSpan(text: "1", color: .rgb(0xa6, 0xe3, 0xa1)), HUDSpan(text: " running", color: .muted)])
    )
    XCTAssertEqual(agents.section.rows[0].icons, [HUDSpan(text: "▶", color: .primary)])
    XCTAssertTrue(agents.section.rows[0].clickable)
    XCTAssertFalse(agents.section.rows[1].clickable)
    XCTAssertEqual(agents.position, HUDPosition(right: 4, top: 8))
    XCTAssertTrue(decoded[1].minimized)
    XCTAssertNil(decoded[1].position)

    XCTAssertEqual(
      try HUDMessage.decode(line: Data(#"{"type":"activate","pids":[42,7]}"#.utf8)),
      .activate([42, 7])
    )
    for bad in [
      #"{"type":"unknown"}"#,
      #"{"type":"cards","cards":[{"id":"x","section":{"summary":[{"text":"x","color":"red"}]},"minimized":false}]}"#,
    ] {
      XCTAssertThrowsError(try HUDMessage.decode(line: Data(bad.utf8)), bad)
    }
  }

  func testInputsAreSingleJsonLines() throws {
    XCTAssertEqual(
      String(decoding: try HUDInput.click(card: "agents", row: 2).line(), as: UTF8.self),
      "{\"card\":\"agents\",\"row\":2,\"type\":\"click\"}\n"
    )
    XCTAssertEqual(
      String(decoding: try HUDInput.minimize(card: "todo", minimized: true).line(), as: UTF8.self),
      "{\"card\":\"todo\",\"minimized\":true,\"type\":\"minimize\"}\n"
    )
    XCTAssertEqual(
      String(decoding: try HUDInput.place(card: "todo", position: nil).line(), as: UTF8.self),
      "{\"card\":\"todo\",\"position\":null,\"type\":\"place\"}\n"
    )
    XCTAssertEqual(
      String(
        decoding: try HUDInput.place(card: "todo", position: HUDPosition(right: 3, top: 9)).line(),
        as: UTF8.self
      ),
      "{\"card\":\"todo\",\"position\":{\"right\":3,\"top\":9},\"type\":\"place\"}\n"
    )
  }

  func testCardsStackBelowTheReservedSlotAndDraggedOnesStayOnScreen() {
    let places = HUDLayout.places(
      cards: [
        (id: "agents", size: (width: 400, height: 120), saved: nil),
        (id: "todo", size: (width: 400, height: 200), saved: HUDPosition(right: 5000, top: 30)),
        (id: "builds", size: (width: 400, height: 80), saved: nil),
      ],
      width: 1440,
      height: 900,
      reserved: 100
    )
    XCTAssertEqual(places["agents"], HUDPosition(right: 16, top: 116))
    // A dragged card leaves no gap in the stack, and stays on the screen.
    XCTAssertEqual(places["builds"], HUDPosition(right: 16, top: 246))
    XCTAssertEqual(places["todo"], HUDPosition(right: 1040, top: 30))
  }

  func testTheSocketIsWhereTheWorkerPutsIt() {
    XCTAssertEqual(
      HUDSocket.path(environment: ["XDG_RUNTIME_DIR": "/run/user/501"], home: "/Users/a"),
      "/run/user/501/muxscope/hud/renderer.sock"
    )
    XCTAssertEqual(
      HUDSocket.path(environment: ["XDG_STATE_HOME": "/Users/a/state"], home: "/Users/a"),
      "/Users/a/state/muxscope/hud/renderer.sock"
    )
    XCTAssertEqual(
      HUDSocket.path(environment: [:], home: "/Users/a"),
      "/Users/a/.local/state/muxscope/hud/renderer.sock"
    )
  }
}
