import Foundation

/// The HUD that `muxscope-hud` serves on macOS: one JSON line per change, the
/// settings first, then every card. The app stacks the cards as one column in
/// the settings' order and answers with clicks, minimizing, and the place the
/// column is dragged to; `muxscope-hud` carries them out, so the app never
/// runs a click itself.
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

/// `manual`: a card shows its rows until its button minimizes it. `hover`:
/// cards show only their headers, a card's rows while the pointer is over
/// it, and its button keeps them open.
public enum HUDCollapse: String, Codable, Equatable, Sendable {
  case manual
  case hover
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
  /// The cards' IDs top to bottom, `dictation` among them.
  public var order: [String]
  public var collapse: HUDCollapse

  public static let standard = HUDSettings(
    widthPx: 380,
    fontSize: 15,
    opacity: 0.75,
    layer: .top,
    monitor: nil,
    order: [HUDLayout.dictation, "agents"],
    collapse: .manual
  )

  public init(
    widthPx: Int, fontSize: Double, opacity: Double, layer: HUDLayer, monitor: String?, order: [String],
    collapse: HUDCollapse
  ) {
    self.widthPx = widthPx
    self.fontSize = fontSize
    self.opacity = opacity
    self.layer = layer
    self.monitor = monitor
    self.order = order
    self.collapse = collapse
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

public struct HUDSpan: Equatable, Sendable {
  public var text: String
  public var color: HUDColor?
  public var bold: Bool
  public var italic: Bool
  /// In a monospaced font.
  public var code: Bool

  public init(
    text: String,
    color: HUDColor? = nil,
    bold: Bool = false,
    italic: Bool = false,
    code: Bool = false
  ) {
    self.text = text
    self.color = color
    self.bold = bold
    self.italic = italic
    self.code = code
  }
}

extension HUDSpan: Decodable {
  private enum CodingKeys: String, CodingKey {
    case text, color, bold, italic, code
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: CodingKeys.self)
    text = try container.decode(String.self, forKey: .text)
    color = try container.decodeIfPresent(HUDColor.self, forKey: .color)
    bold = try container.decodeIfPresent(Bool.self, forKey: .bold) ?? false
    italic = try container.decodeIfPresent(Bool.self, forKey: .italic) ?? false
    code = try container.decodeIfPresent(Bool.self, forKey: .code) ?? false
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

/// A countdown under a row, in Unix milliseconds.
public struct HUDTimer: Decodable, Equatable, Sendable {
  public var startMs: Int64
  public var endMs: Int64

  private enum CodingKeys: String, CodingKey {
    case startMs = "start_ms"
    case endMs = "end_ms"
  }

  public init(startMs: Int64, endMs: Int64) {
    self.startMs = startMs
    self.endMs = endMs
  }

  /// The part still to run at `nowMs`, from 1 before it starts to 0 once it
  /// ends; 0 when it has no length.
  public func remaining(at nowMs: Int64) -> Double {
    guard endMs > startMs else { return 0 }
    let fraction = (Double(endMs) - Double(nowMs)) / (Double(endMs) - Double(startMs))
    return min(max(fraction, 0), 1)
  }
}

public struct HUDRow: Equatable, Sendable {
  public var icons: [HUDSpan]
  public var text: HUDText
  /// Drawn whole right after the text, which truncates first, such as an
  /// agent's manager.
  public var tag: HUDText
  public var detail: HUDText
  /// Wrapped under the row, up to the section's `lines`.
  public var note: HUDText
  /// A bar under the row that runs down until it ends.
  public var timer: HUDTimer?
  public var tooltip: String
  /// What a click asks `muxscope-hud` to do: open this agent or run this
  /// command. The app only says which row was clicked.
  public var clickable: Bool
}

extension HUDRow: Decodable {
  private enum CodingKeys: String, CodingKey {
    case icons, text, tag, detail, note, timer, tooltip, command, agent
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: CodingKeys.self)
    icons = try container.decodeIfPresent([HUDSpan].self, forKey: .icons) ?? []
    text = try container.decodeIfPresent(HUDText.self, forKey: .text) ?? .plain("")
    tag = try container.decodeIfPresent(HUDText.self, forKey: .tag) ?? .plain("")
    detail = try container.decodeIfPresent(HUDText.self, forKey: .detail) ?? .plain("")
    note = try container.decodeIfPresent(HUDText.self, forKey: .note) ?? .plain("")
    timer = try container.decodeIfPresent(HUDTimer.self, forKey: .timer)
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
  /// How many leading rows still show while the card is folded.
  public var peek: Int
  /// How many rows show before the rest scroll; all when 0.
  public var visible: Int
  /// How many lines of a row's note show, ending with an ellipsis; all
  /// when 0.
  public var lines: Int
  /// The card's text size instead of the HUD's.
  public var fontSize: Double? = nil
}

extension HUDSection: Decodable {
  private enum CodingKeys: String, CodingKey {
    case title, icon, summary, rows, empty, footer, error, peek, visible, lines
    case fontSize = "font_size"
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
    peek = try container.decodeIfPresent(Int.self, forKey: .peek) ?? 0
    visible = try container.decodeIfPresent(Int.self, forKey: .visible) ?? 0
    lines = try container.decodeIfPresent(Int.self, forKey: .lines) ?? 0
    fontSize = try container.decodeIfPresent(Double.self, forKey: .fontSize)
  }
}

/// The column's distance from the top-right corner of the display's free
/// area, in points.
public struct HUDPosition: Codable, Equatable, Sendable {
  public var right: Int
  public var top: Int

  public init(right: Int, top: Int) {
    self.right = right
    self.top = top
  }

  /// Kept on a free area of `width` by `height` for a column of `size`.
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
  /// Whether it opens while hovered.
  public var hover: Bool
}

public enum HUDMessage: Equatable, Sendable {
  case settings(HUDSettings)
  /// The cards, and where the column was dragged to; the corner when `nil`.
  case cards([HUDCard], HUDPosition?)
  /// Bring forward the first of these processes that is an app.
  case activate([Int32])
}

extension HUDMessage: Decodable {
  private enum CodingKeys: String, CodingKey {
    case type
    case widthPx = "width_px"
    case fontSize = "font_size"
    case opacity, layer, monitor, order, collapse, cards, position, pids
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
          monitor: try container.decodeIfPresent(String.self, forKey: .monitor),
          order: try container.decode([String].self, forKey: .order),
          collapse: try container.decode(HUDCollapse.self, forKey: .collapse)
        )
      )
    case "cards":
      self = .cards(
        try container.decode([HUDCard].self, forKey: .cards),
        try container.decodeIfPresent(HUDPosition.self, forKey: .position)
      )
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
  /// Where the column was dropped; `nil` returns it to the corner.
  case place(position: HUDPosition?)

  /// One JSON line.
  public func line() throws -> Data {
    var object: [String: Any]
    switch self {
    case .click(let card, let row):
      object = ["type": "click", "card": card, "row": row]
    case .minimize(let card, let minimized):
      object = ["type": "minimize", "card": card, "minimized": minimized]
    case .place(let position):
      object = [
        "type": "place",
        "position": position.map { ["right": $0.right, "top": $0.top] } ?? NSNull(),
      ]
    }
    var data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
    data.append(0x0a)
    return data
  }
}

/// Where cards go: one column in the settings' order, each shown card below
/// the one before, so one appearing pushes those below it down. The column's
/// top-right corner is where it was dragged to, else the corner, kept on the
/// free area by its widest card and its top card.
public enum HUDLayout {
  public static let edge = 16
  public static let gap = 10
  /// The dictation's slot in the order, which the app draws itself.
  public static let dictation = "dictation"

  /// `sizes` holds the cards shown now, the dictation's while it shows.
  public static func places(
    order: [String],
    sizes: [String: (width: Int, height: Int)],
    saved: HUDPosition?,
    width: Int,
    height: Int
  ) -> (column: HUDPosition, places: [String: HUDPosition]) {
    let shown = order.compactMap { id in sizes[id].map { (id: id, size: $0) } }
    let size = (
      width: shown.map(\.size.width).max() ?? 0,
      height: shown.first?.size.height ?? 0
    )
    let column = (saved ?? HUDPosition(right: edge, top: edge))
      .within(width: width, height: height, size: size)
    var places: [String: HUDPosition] = [:]
    var top = column.top
    for card in shown {
      places[card.id] = HUDPosition(right: column.right, top: top)
      top += card.size.height + gap
    }
    return (column, places)
  }
}
