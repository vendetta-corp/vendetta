import Foundation

/// The desktop-wide keys `muxscope-shortcuts` serves on macOS: one JSON line
/// each time they change, and again when the app connects. The app registers
/// them as global hotkeys and answers with each key pressed and the app in
/// front; `muxscope-shortcuts` runs its action, so the app never runs one
/// itself. The keys go when the connection does. It also asks the app to
/// bring an app forward, for the worker's `focus_window`.
public enum ShortcutsSocket {
  /// `muxscope/shortcuts/hotkeys.sock` in the runtime directory the worker
  /// uses: `XDG_RUNTIME_DIR`, else the state root, `XDG_STATE_HOME` or
  /// `~/.local/state`.
  public static func path(environment: [String: String], home: String) -> String {
    let absolute = { (name: String) in environment[name].flatMap { $0.hasPrefix("/") ? $0 : nil } }
    let runtime =
      absolute("XDG_RUNTIME_DIR") ?? absolute("XDG_STATE_HOME")
      ?? URL(fileURLWithPath: home, isDirectory: true)
        .appendingPathComponent(".local/state", isDirectory: true).path
    return URL(fileURLWithPath: runtime, isDirectory: true)
      .appendingPathComponent("muxscope/shortcuts/hotkeys.sock", isDirectory: false)
      .path
  }
}

/// A key as Muxscope writes it, `alt+shift+a`, as macOS registers it: Option
/// for alt, Command for super.
public struct ShortcutsChord: Equatable, Sendable {
  public let keyCode: UInt32
  public let modifiers: [HotkeyModifier]

  public static func parse(_ value: String) -> Self? {
    var parts = value.split(separator: "+", omittingEmptySubsequences: false).map(String.init)
    guard value.utf8.count <= 64, let name = parts.popLast(), !name.isEmpty,
      name == name.lowercased(), let key = ShortcutKey.resolve(name)
    else {
      return nil
    }
    var modifiers: [HotkeyModifier] = []
    for part in parts {
      let modifier: HotkeyModifier
      switch part {
      case "ctrl": modifier = .control
      case "alt": modifier = .option
      case "shift": modifier = .shift
      case "super": modifier = .command
      default: return nil
      }
      guard !modifiers.contains(modifier) else { return nil }
      modifiers.append(modifier)
    }
    return Self(keyCode: key.keyCode, modifiers: modifiers)
  }
}

public struct ShortcutsKey: Equatable, Sendable, Decodable {
  public let id: Int
  public let key: String
  public let description: String

  public var chord: ShortcutsChord? { ShortcutsChord.parse(key) }
}

public enum ShortcutsMessage: Equatable, Sendable {
  /// Every key the app should hold now; none drops them all.
  case keys([ShortcutsKey])
  /// Bring forward the first of these processes that is an app: the worker's
  /// `focus_window`, a process and its ancestors.
  case activate([Int32])

  private struct Line: Decodable {
    let type: String
    let keys: [ShortcutsKey]?
    let pids: [Int32]?
  }

  public static func decode(line: Data) throws -> Self {
    let decoded = try JSONDecoder().decode(Line.self, from: line)
    switch (decoded.type, decoded.keys, decoded.pids) {
    case ("keys", let keys?, _):
      return .keys(keys)
    case ("activate", _, let pids?):
      return .activate(pids)
    default:
      throw DecodingError.dataCorrupted(
        .init(codingPath: [], debugDescription: "Unknown shortcuts message \(decoded.type)")
      )
    }
  }
}

/// Key `id` was pressed with process `pid`'s app in front.
public struct ShortcutsPress: Equatable, Sendable, Encodable {
  public let type = "pressed"
  public let id: Int
  public let pid: Int32

  public init(id: Int, pid: Int32) {
    self.id = id
    self.pid = pid
  }

  public func line() throws -> Data {
    var line = try JSONEncoder().encode(self)
    line.append(0x0a)
    return line
  }

  private enum CodingKeys: String, CodingKey {
    case type, id, pid
  }
}
