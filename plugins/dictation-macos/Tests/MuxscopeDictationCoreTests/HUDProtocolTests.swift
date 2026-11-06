import Foundation
import XCTest

@testable import MuxscopeDictationCore

final class HUDProtocolTests: XCTestCase {
  func testDecodesWhatMuxscopeHudSends() throws {
    let settings = try HUDMessage.decode(
      line: Data(
        #"{"type":"settings","width_px":380,"font_size":15.0,"opacity":0.75,"layer":"top","monitor":null,"order":["dictation","agents"],"collapse":"manual"}"#
          .utf8
      )
    )
    XCTAssertEqual(settings, .settings(.standard))
    let hovering = try HUDMessage.decode(
      line: Data(
        #"{"type":"settings","width_px":380,"font_size":15.0,"opacity":0.75,"layer":"top","monitor":null,"order":["agents"],"collapse":"hover"}"#
          .utf8
      )
    )
    guard case .settings(let decoded) = hovering else { return XCTFail("Expected settings") }
    XCTAssertEqual(decoded.collapse, .hover)

    let cards = try HUDMessage.decode(
      line: Data(
        #"""
        {"type":"cards","cards":[{"id":"agents","section":{"title":"Agents","icon":"*",
        "summary":[{"text":"1","color":"#a6e3a1"},{"text":" running","color":"muted"}],
        "rows":[{"icons":[{"text":"▶","color":"primary","bold":true}],"text":"Fix the bug","tag":[{"text":"↳ Lead","color":"#b08ca8"}],"detail":"muxscope:0",
        "tooltip":"","command":[],"agent":"%12"},{"text":"note","command":[],"agent":null},
        {"text":"Done","note":[{"text":"All of it\nkept","color":"muted"},{"text":" here"},
        {"text":"said","italic":true},{"text":"x = 1","code":true}],
        "timer":{"start_ms":1793197000000,"end_ms":1793197010000}}],
        "empty":"","footer":"","error":""},"minimized":false,"hover":false},
        {"id":"notifications","section":{"title":"Notifications","rows":[],"peek":2,"visible":8,"lines":6,
        "font_size":17},"minimized":true,
        "hover":true}],"position":{"right":4,"top":8}}
        """#.replacingOccurrences(of: "\n", with: "").utf8
      )
    )
    guard case .cards(let decoded, let position) = cards else {
      return XCTFail("Expected cards, got \(cards)")
    }
    XCTAssertEqual(decoded.map(\.id), ["agents", "notifications"])
    let agents = decoded[0]
    XCTAssertEqual(
      agents.section.summary,
      .spans([HUDSpan(text: "1", color: .rgb(0xa6, 0xe3, 0xa1)), HUDSpan(text: " running", color: .muted)])
    )
    XCTAssertEqual(agents.section.rows[0].icons, [HUDSpan(text: "▶", color: .primary, bold: true)])
    // A span is bold only when it says so.
    XCTAssertFalse(agents.section.summary.spans[0].bold)
    XCTAssertTrue(agents.section.rows[0].clickable)
    XCTAssertFalse(agents.section.rows[1].clickable)
    XCTAssertEqual(agents.section.rows[0].tag, .spans([HUDSpan(text: "↳ Lead", color: .rgb(0xb0, 0x8c, 0xa8))]))
    XCTAssertEqual(agents.section.rows[1].tag, .plain(""))
    XCTAssertEqual(agents.section.rows[0].note, .plain(""))
    XCTAssertNil(agents.section.rows[0].timer)
    XCTAssertEqual(
      agents.section.rows[2].note,
      .spans([
        HUDSpan(text: "All of it\nkept", color: .muted), HUDSpan(text: " here"),
        HUDSpan(text: "said", italic: true), HUDSpan(text: "x = 1", code: true),
      ])
    )
    XCTAssertEqual(
      agents.section.rows[2].timer,
      HUDTimer(startMs: 1_793_197_000_000, endMs: 1_793_197_010_000)
    )
    XCTAssertEqual(position, HUDPosition(right: 4, top: 8))
    XCTAssertTrue(decoded[1].minimized)
    XCTAssertTrue(decoded[1].hover)
    XCTAssertEqual(decoded[1].section.peek, 2)
    XCTAssertEqual(decoded[1].section.visible, 8)
    XCTAssertEqual(decoded[1].section.lines, 6)
    // A card's own text size, or the HUD's when it has none.
    XCTAssertEqual(decoded[1].section.fontSize, 17)
    XCTAssertNil(agents.section.fontSize)
    XCTAssertEqual(agents.section.peek, 0)
    XCTAssertEqual(agents.section.lines, 0)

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

  func testATimerRunsDownFromFullToNothing() {
    let timer = HUDTimer(startMs: 1_000, endMs: 11_000)
    XCTAssertEqual(timer.remaining(at: 0), 1)
    XCTAssertEqual(timer.remaining(at: 1_000), 1)
    XCTAssertEqual(timer.remaining(at: 3_500), 0.75)
    XCTAssertEqual(timer.remaining(at: 11_000), 0)
    XCTAssertEqual(timer.remaining(at: 20_000), 0)
    // One without length never shows.
    XCTAssertEqual(HUDTimer(startMs: 5_000, endMs: 5_000).remaining(at: 0), 0)
    XCTAssertEqual(HUDTimer(startMs: 5_000, endMs: 4_000).remaining(at: 0), 0)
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
      String(decoding: try HUDInput.place(position: nil).line(), as: UTF8.self),
      "{\"position\":null,\"type\":\"place\"}\n"
    )
    XCTAssertEqual(
      String(decoding: try HUDInput.place(position: HUDPosition(right: 3, top: 9)).line(), as: UTF8.self),
      "{\"position\":{\"right\":3,\"top\":9},\"type\":\"place\"}\n"
    )
  }

  func testCardsStackAsOneColumnInOrderAndMoveTogether() {
    let order = ["agents", HUDLayout.dictation, "todo", "builds"]
    var sizes: [String: (width: Int, height: Int)] = [
      "agents": (width: 400, height: 120),
      "todo": (width: 400, height: 200),
      "builds": (width: 120, height: 40),
    ]
    let corner = HUDLayout.places(order: order, sizes: sizes, saved: nil, width: 1440, height: 900)
    XCTAssertEqual(corner.column, HUDPosition(right: 16, top: 16))
    XCTAssertEqual(corner.places["agents"], HUDPosition(right: 16, top: 16))
    XCTAssertEqual(corner.places["todo"], HUDPosition(right: 16, top: 146))
    XCTAssertEqual(corner.places["builds"], HUDPosition(right: 16, top: 356))
    XCTAssertNil(corner.places[HUDLayout.dictation])
    // A dictation that shows takes its slot and pushes the cards below it down.
    sizes[HUDLayout.dictation] = (width: 400, height: 90)
    let speaking = HUDLayout.places(order: order, sizes: sizes, saved: nil, width: 1440, height: 900)
    XCTAssertEqual(speaking.places[HUDLayout.dictation], HUDPosition(right: 16, top: 146))
    XCTAssertEqual(speaking.places["todo"], HUDPosition(right: 16, top: 246))
    // Dragged, every card moves with the column, which stays on the screen.
    let dragged = HUDLayout.places(
      order: order, sizes: sizes, saved: HUDPosition(right: 5000, top: 30), width: 1440, height: 900
    )
    XCTAssertEqual(dragged.column, HUDPosition(right: 1040, top: 30))
    XCTAssertEqual(dragged.places["builds"], HUDPosition(right: 1040, top: 470))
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
