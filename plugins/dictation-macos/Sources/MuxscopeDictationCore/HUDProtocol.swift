import Foundation

/// The HUD that `muxscope-hud` serves on macOS: one JSON line per change, the
/// settings first, then every card. The app draws the cards and answers with
/// clicks, minimizing, and the places cards are dragged to; `muxscope-hud`
/// carries them out, so the app never runs a click itself.
public enum HUDSocket {
  /// `muxscope/hud/renderer.sock` in the runtime directory the worker uses:
  /// `XDG_RUNTIME_DIR`, else the state root, `XDG_STATE_HOME` or
  /// `~/.local/state`.
  public static func path(environment: [String: String], home: String) -> String {
    let absolute = { (name: String) in environment[name].flatMap { $0.hasPrefix("/") ? $0 : nil } }
    let runtime =
      absolute("XDG_RUNTIME_DIR") ?? absolute("XDG_STATE_HOME")
      ?? URL(fileURLWithPath: home, isDirectory: true)
        .appendingPathComponent(".local/state", isDirectory: true).path
    return URL(fileURLWithPath: runtime, isDirectory: true)
      .appendingPathComponent("muxscope/hud/renderer.sock", isDirectory: false)
      .path
  }
}

/// `top` stays under fullscreen windows; `overlay` covers everything.
public enum HUDLayer: String, Codable, Equatable, Sendable {
  case top
  case overlay
}

public struct HUDSettings: Equatable, Sendable {
  /// The cards' width before the display's scale, and the rows' text size.
  public var widthPx: Int
  public var fontSize: Double
  /// How opaque the cards' background is; text stays solid.
  public var opacity: Double
  public var layer: HUDLayer
  /// A display's name; the one with the pointer otherwise.
  public var monitor: String?

  public static let standard = HUDSettings(
    widthPx: 380,
    fontSize: 15,
    opacity: 0.75,
    layer: .top,
    monitor: nil
  )

  public init(widthPx: Int, fontSize: Double, opacity: Double, layer: HUDLayer, monitor: String?) {
    self.widthPx = widthPx
    self.fontSize = fontSize
    self.opacity = opacity
    self.layer = layer
    self.monitor = monitor
  }
}

/// `#rrggbb`, or a role that follows the system's colors.
public enum HUDColor: Equatable, Sendable {
  case rgb(UInt8, UInt8, UInt8)
  case primary
  case text
  case muted
  case error

  init?(_ value: String) {
    switch value {
    case "primary": self = .primary
    case "text": self = .text
    case "muted": self = .muted
    case "error": self = .error
    default:
      guard value.count == 7, value.hasPrefix("#"),
        let number = UInt32(value.dropFirst(), radix: 16)
      else { return nil }
      self = .rgb(UInt8(number >> 16 & 0xff), UInt8(number >> 8 & 0xff), UInt8(number & 0xff))
    }
  }
}

extension HUDColor: Decodable {
  public init(from decoder: Decoder) throws {
    let value = try decoder.singleValueContainer().decode(String.self)
    guard let color = HUDColor(value) else {
      throw DecodingError.dataCorrupted(
        .init(codingPath: decoder.codingPath, debugDescription: "Unknown color \(value)")
      )
    }
    self = color
  }
}

public struct HUDSpan: Decodable, Equatable, Sendable {
  public var text: String
  public var color: HUDColor?

  public init(text: String, color: HUDColor? = nil) {
    self.text = text
    self.color = color
  }
}

/// Text in one color, or spans of several.
public enum HUDText: Equatable, Sendable {
  case plain(String)
  case spans([HUDSpan])

  public var spans: [HUDSpan] {
    switch self {
    case .plain(let text): return [HUDSpan(text: text)]
    case .spans(let spans): return spans
    }
  }

  public var isEmpty: Bool {
    spans.allSatisfy { $0.text.isEmpty }
  }
}

extension HUDText: Decodable {
  public init(from decoder: Decoder) throws {
    let container = try decoder.singleValueContainer()
    if let text = try? container.decode(String.self) {
      self = .plain(text)
    } else {
      self = .spans(try container.decode([HUDSpan].self))
    }
  }
}

public struct HUDRow: Equatable, Sendable {
  public var icons: [HUDSpan]
  public var text: HUDText
  public var detail: HUDText
  public var tooltip: String
  /// What a click asks `muxscope-hud` to do: open this agent or run this
  /// command. The app only says which row was clicked.
  public var clickable: Bool
}

extension HUDRow: Decodable {
  private enum CodingKeys: String, CodingKey {
    case icons, text, detail, tooltip, command, agent
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: CodingKeys.self)
    icons = try container.decodeIfPresent([HUDSpan].self, forKey: .icons) ?? []
    text = try container.decodeIfPresent(HUDText.self, forKey: .text) ?? .plain("")
    detail = try container.decodeIfPresent(HUDText.self, forKey: .detail) ?? .plain("")
    tooltip = try container.decodeIfPresent(String.self, forKey: .tooltip) ?? ""
    let command = try container.decodeIfPresent([String].self, forKey: .command) ?? []
    let agent = try container.decodeIfPresent(String.self, forKey: .agent)
    clickable = agent != nil || !command.isEmpty
  }
}

public struct HUDSection: Equatable, Sendable {
  public var title: String
  public var icon: String
  public var summary: HUDText
  public var rows: [HUDRow]
  /// Shown when there are no rows.
  public var empty: String
  public var footer: HUDText
  /// Shown instead of the rows.
  public var error: String
}

extension HUDSection: Decodable {
  private enum CodingKeys: String, CodingKey {
    case title, icon, summary, rows, empty, footer, error
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: CodingKeys.self)
    title = try container.decodeIfPresent(String.self, forKey: .title) ?? ""
    icon = try container.decodeIfPresent(String.self, forKey: .icon) ?? ""
    summary = try container.decodeIfPresent(HUDText.self, forKey: .summary) ?? .plain("")
    rows = try container.decodeIfPresent([HUDRow].self, forKey: .rows) ?? []
    empty = try container.decodeIfPresent(String.self, forKey: .empty) ?? ""
    footer = try container.decodeIfPresent(HUDText.self, forKey: .footer) ?? .plain("")
    error = try container.decodeIfPresent(String.self, forKey: .error) ?? ""
  }
}

/// A card's distance from the top-right corner of the display's free area,
/// in points.
public struct HUDPosition: Codable, Equatable, Sendable {
  public var right: Int
  public var top: Int

  public init(right: Int, top: Int) {
    self.right = right
    self.top = top
  }

  /// Kept on a free area of `width` by `height` for a card of `size`.
  public func within(width: Int, height: Int, size: (width: Int, height: Int)) -> HUDPosition {
    HUDPosition(
      right: min(max(right, 0), max(width - size.width, 0)),
      top: min(max(top, 0), max(height - size.height, 0))
    )
  }
}

public struct HUDCard: Decodable, Equatable, Sendable {
  public var id: String
  public var section: HUDSection
  public var minimized: Bool
  /// Where its header was dragged to; it stacks in the corner otherwise.
  public var position: HUDPosition?
}

public enum HUDMessage: Equatable, Sendable {
  case settings(HUDSettings)
  case cards([HUDCard])
  /// Bring forward the first of these processes that is an app.
  case activate([Int32])
}

extension HUDMessage: Decodable {
  private enum CodingKeys: String, CodingKey {
    case type
    case widthPx = "width_px"
    case fontSize = "font_size"
    case opacity, layer, monitor, cards, pids
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: CodingKeys.self)
    switch try container.decode(String.self, forKey: .type) {
    case "settings":
      self = .settings(
        HUDSettings(
          widthPx: try container.decode(Int.self, forKey: .widthPx),
          fontSize: try container.decode(Double.self, forKey: .fontSize),
          opacity: try container.decode(Double.self, forKey: .opacity),
          layer: try container.decode(HUDLayer.self, forKey: .layer),
          monitor: try container.decodeIfPresent(String.self, forKey: .monitor)
        )
      )
    case "cards":
      self = .cards(try container.decode([HUDCard].self, forKey: .cards))
    case "activate":
      self = .activate(try container.decode([Int32].self, forKey: .pids))
    case let other:
      throw DecodingError.dataCorruptedError(
        forKey: .type,
        in: container,
        debugDescription: "Unknown HUD message \(other)"
      )
    }
  }

  public static func decode(line: Data) throws -> HUDMessage {
    try JSONDecoder().decode(HUDMessage.self, from: line)
  }
}

/// What the app tells `muxscope-hud`.
public enum HUDInput: Equatable, Sendable {
  case click(card: String, row: Int)
  case minimize(card: String, minimized: Bool)
  /// `nil` returns a card to the stack.
  case place(card: String, position: HUDPosition?)

  /// One JSON line.
  public func line() throws -> Data {
    var object: [String: Any]
    switch self {
    case .click(let card, let row):
      object = ["type": "click", "card": card, "row": row]
    case .minimize(let card, let minimized):
      object = ["type": "minimize", "card": card, "minimized": minimized]
    case .place(let card, let position):
      object = [
        "type": "place", "card": card,
        "position": position.map { ["right": $0.right, "top": $0.top] } ?? NSNull(),
      ]
    }
    var data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
    data.append(0x0a)
    return data
  }
}

/// Where cards go: a dragged card keeps its place, kept on the free area;
/// the others stack down from the top-right corner in order, below `reserved`
/// points, such as the dictation's card.
public enum HUDLayout {
  public static let edge = 16
  public static let gap = 10

  public static func places(
    cards: [(id: String, size: (width: Int, height: Int), saved: HUDPosition?)],
    width: Int,
    height: Int,
    reserved: Int = 0
  ) -> [String: HUDPosition] {
    var stacked = edge + reserved
    var places: [String: HUDPosition] = [:]
    for card in cards {
      let position: HUDPosition
      if let saved = card.saved {
        position = saved
      } else {
        position = HUDPosition(right: edge, top: stacked)
        stacked += card.size.height + gap
      }
      places[card.id] = position.within(width: width, height: height, size: card.size)
    }
    return places
  }
}
