import Foundation

#if canImport(Darwin)
  import Darwin
#elseif canImport(Glibc)
  import Glibc
#endif

enum BoundedFile {
  static func read(_ url: URL, maximumBytes: Int) throws -> Data {
    let descriptor = url.withUnsafeFileSystemRepresentation { path -> Int32 in
      guard let path else { return -1 }
      return open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW)
    }
    guard descriptor >= 0 else {
      if errno == ENOENT {
        throw ConfigurationError.notFound
      }
      throw ConfigurationError.notRegularFile
    }
    defer { close(descriptor) }

    var metadata = stat()
    guard fstat(descriptor, &metadata) == 0 else {
      throw ConfigurationError.couldNotRead
    }
    guard metadata.st_mode & S_IFMT == S_IFREG else {
      throw ConfigurationError.notRegularFile
    }
    guard metadata.st_size >= 0, metadata.st_size <= maximumBytes else {
      throw ConfigurationError.tooLarge
    }

    let handle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: false)
    let data: Data
    do {
      data = try handle.read(upToCount: maximumBytes + 1) ?? Data()
    } catch {
      throw ConfigurationError.couldNotRead
    }
    guard data.count <= maximumBytes else {
      throw ConfigurationError.tooLarge
    }
    return data
  }
}

public enum ConfigurationError: Error, LocalizedError, Equatable {
  case notFound
  case notRegularFile
  case couldNotRead
  case tooLarge
  case invalidJSON
  case unknownKey(section: String, key: String)
  case invalidValue(String)

  public var errorDescription: String? {
    switch self {
    case .notFound:
      return "the configuration file does not exist"
    case .notRegularFile:
      return "the configuration path must be a regular file and not a symbolic link"
    case .couldNotRead:
      return "the configuration file could not be read"
    case .tooLarge:
      return "the configuration file exceeds 1 MiB"
    case .invalidJSON:
      return "the configuration file is not valid Muxscope Dictation JSON"
    case .unknownKey(let section, let key):
      return "unknown configuration key \(section).\(key)"
    case .invalidValue(let message):
      return message
    }
  }
}

public enum HotkeyMode: String, Codable, Sendable {
  case toggle
  case hold
}

public enum HotkeyModifier: String, Codable, CaseIterable, Sendable {
  case command
  case option
  case control
  case shift
}

public struct HotkeyConfig: Codable, Equatable, Sendable {
  public var mode: HotkeyMode
  public var key: String?
  public var keyCode: UInt32?
  public var modifiers: [HotkeyModifier]

  public init(
    mode: HotkeyMode = .toggle,
    key: String? = "d",
    keyCode: UInt32? = nil,
    modifiers: [HotkeyModifier] = [.command, .option]
  ) {
    self.mode = mode
    self.key = key
    self.keyCode = keyCode
    self.modifiers = modifiers
  }

  public var resolvedKeyCode: UInt32? {
    if let key {
      return ShortcutKey.resolve(key)?.keyCode
    }
    return keyCode
  }

  public init(from decoder: Decoder) throws {
    let defaults = Self()
    let container = try decoder.container(keyedBy: CodingKeys.self)
    mode = try container.decodeIfPresent(HotkeyMode.self, forKey: .mode) ?? defaults.mode
    let decodedKey = try container.decodeIfPresent(String.self, forKey: .key)
    let decodedKeyCode = try container.decodeIfPresent(UInt32.self, forKey: .keyCode)
    if decodedKey == nil, decodedKeyCode == nil {
      key = defaults.key
      keyCode = defaults.keyCode
    } else {
      key = decodedKey
      keyCode = decodedKeyCode
    }
    modifiers =
      try container.decodeIfPresent([HotkeyModifier].self, forKey: .modifiers)
      ?? defaults.modifiers
  }

  private enum CodingKeys: String, CodingKey {
    case mode
    case key
    case keyCode = "key_code"
    case modifiers
  }
}

public struct DeliveryConfig: Codable, Equatable, Sendable {
  public var requireSameWindow: Bool
  public var allowMultilinePaste: Bool
  public var blockedBundleIdentifiers: [String]
  public var pasteDelayMilliseconds: UInt64

  public init(
    requireSameWindow: Bool = true,
    allowMultilinePaste: Bool = false,
    blockedBundleIdentifiers: [String] = [],
    pasteDelayMilliseconds: UInt64 = 20
  ) {
    self.requireSameWindow = requireSameWindow
    self.allowMultilinePaste = allowMultilinePaste
    self.blockedBundleIdentifiers = blockedBundleIdentifiers
    self.pasteDelayMilliseconds = pasteDelayMilliseconds
  }

  public init(from decoder: Decoder) throws {
    let defaults = Self()
    let container = try decoder.container(keyedBy: CodingKeys.self)
    requireSameWindow =
      try container.decodeIfPresent(Bool.self, forKey: .requireSameWindow)
      ?? defaults.requireSameWindow
    allowMultilinePaste =
      try container.decodeIfPresent(Bool.self, forKey: .allowMultilinePaste)
      ?? defaults.allowMultilinePaste
    blockedBundleIdentifiers =
      try container.decodeIfPresent([String].self, forKey: .blockedBundleIdentifiers)
      ?? defaults.blockedBundleIdentifiers
    pasteDelayMilliseconds =
      try container.decodeIfPresent(UInt64.self, forKey: .pasteDelayMilliseconds)
      ?? defaults.pasteDelayMilliseconds
  }

  private enum CodingKeys: String, CodingKey {
    case requireSameWindow = "require_same_window"
    case allowMultilinePaste = "allow_multiline_paste"
    case blockedBundleIdentifiers = "blocked_bundle_identifiers"
    case pasteDelayMilliseconds = "paste_delay_ms"
  }
}

public struct AppearanceConfig: Codable, Equatable, Sendable {
  public var scale: Double

  public init(scale: Double = 1) {
    self.scale = scale
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: CodingKeys.self)
    scale = try container.decodeIfPresent(Double.self, forKey: .scale) ?? 1
  }

  private enum CodingKeys: String, CodingKey {
    case scale
  }
}

public struct MacClientConfig: Codable, Equatable, Sendable {
  public static let maximumBytes = 1024 * 1024

  public var hotkey: HotkeyConfig
  public var delivery: DeliveryConfig
  public var appearance: AppearanceConfig
  /// The session's TOML with `[transcription]` and optional `[recording]`;
  /// `defaultSessionConfigFileURL()` when unset.
  public var sessionConfigFile: String?

  public init(
    hotkey: HotkeyConfig = .init(),
    delivery: DeliveryConfig = .init(),
    appearance: AppearanceConfig = .init(),
    sessionConfigFile: String? = nil
  ) {
    self.hotkey = hotkey
    self.delivery = delivery
    self.appearance = appearance
    self.sessionConfigFile = sessionConfigFile
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: CodingKeys.self)
    hotkey = try container.decodeIfPresent(HotkeyConfig.self, forKey: .hotkey) ?? .init()
    delivery = try container.decodeIfPresent(DeliveryConfig.self, forKey: .delivery) ?? .init()
    appearance =
      try container.decodeIfPresent(AppearanceConfig.self, forKey: .appearance) ?? .init()
    sessionConfigFile =
      try container.decodeIfPresent(String.self, forKey: .sessionConfigFile)
  }

  public static func defaultDirectoryURL() -> URL {
    let base =
      FileManager.default.urls(
        for: .applicationSupportDirectory,
        in: .userDomainMask
      ).first ?? FileManager.default.homeDirectoryForCurrentUser
    return base.appendingPathComponent("Muxscope", isDirectory: true)
  }

  public static func defaultFileURL() -> URL {
    defaultDirectoryURL()
      .appendingPathComponent("dictation-macos.json", isDirectory: false)
  }

  public static func defaultSessionConfigFileURL() -> URL {
    defaultDirectoryURL()
      .appendingPathComponent("dictation.toml", isDirectory: false)
  }

  public var sessionConfigFileURL: URL {
    guard let sessionConfigFile else {
      return Self.defaultSessionConfigFileURL()
    }
    if sessionConfigFile.hasPrefix("~/") {
      return FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent(String(sessionConfigFile.dropFirst(2)))
    }
    return URL(fileURLWithPath: sessionConfigFile)
  }

  public static func load(from explicitURL: URL? = nil) throws -> Self {
    let url = explicitURL ?? defaultFileURL()
    if explicitURL == nil, !FileManager.default.fileExists(atPath: url.path) {
      return try Self().validated()
    }
    let data = try BoundedFile.read(url, maximumBytes: maximumBytes)
    try validateKeys(in: data)
    let decoded: Self
    do {
      decoded = try JSONDecoder().decode(Self.self, from: data)
    } catch {
      throw ConfigurationError.invalidJSON
    }
    return try decoded.validated()
  }

  public func validated() throws -> Self {
    var validated = self
    guard (hotkey.key == nil) != (hotkey.keyCode == nil) else {
      throw ConfigurationError.invalidValue(
        "hotkey must set exactly one of key or key_code"
      )
    }
    if let key = hotkey.key {
      guard let resolved = ShortcutKey.resolve(key) else {
        throw ConfigurationError.invalidValue(
          "hotkey.key must be a supported key such as d, space, return, left, or f12"
        )
      }
      validated.hotkey.key = resolved.name
    } else if let keyCode = hotkey.keyCode, keyCode > 127 {
      throw ConfigurationError.invalidValue(
        "hotkey.key_code must be between 0 and 127"
      )
    }
    if hotkey.modifiers.isEmpty {
      let highFunctionKey = validated.hotkey.key.flatMap { key -> Int? in
        guard key.first == "f" else { return nil }
        return Int(key.dropFirst())
      }
      guard let highFunctionKey, (13...20).contains(highFunctionKey) else {
        throw ConfigurationError.invalidValue(
          "hotkey.modifiers may be empty only for f13 through f20"
        )
      }
    }
    guard Set(hotkey.modifiers.map(\.rawValue)).count == hotkey.modifiers.count else {
      throw ConfigurationError.invalidValue("hotkey.modifiers must not contain duplicates")
    }
    guard delivery.pasteDelayMilliseconds <= 1_000 else {
      throw ConfigurationError.invalidValue(
        "delivery.paste_delay_ms must not exceed 1000"
      )
    }
    guard delivery.blockedBundleIdentifiers.count <= 128 else {
      throw ConfigurationError.invalidValue(
        "delivery.blocked_bundle_identifiers must contain at most 128 values"
      )
    }
    for identifier in delivery.blockedBundleIdentifiers {
      guard
        !identifier.isEmpty,
        identifier.utf8.count <= 256,
        !identifier.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains)
      else {
        throw ConfigurationError.invalidValue(
          "blocked bundle identifiers must be non-empty, contain no control characters, and be at most 256 bytes"
        )
      }
    }
    guard appearance.scale.isFinite, (0.75...3).contains(appearance.scale) else {
      throw ConfigurationError.invalidValue(
        "appearance.scale must be finite and between 0.75 and 3"
      )
    }
    if let path = sessionConfigFile,
      path.isEmpty
        || path.utf8.count > 4_096
        || path.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains)
    {
      throw ConfigurationError.invalidValue(
        "session_config_file must be a non-empty path of at most 4096 bytes"
      )
    }
    return validated
  }

  private static func validateKeys(in data: Data) throws {
    let object: Any
    do {
      object = try JSONSerialization.jsonObject(with: data)
    } catch {
      throw ConfigurationError.invalidJSON
    }
    guard let root = object as? [String: Any] else {
      throw ConfigurationError.invalidJSON
    }
    try rejectUnknown(
      root,
      section: "root",
      allowed: ["hotkey", "delivery", "appearance", "session_config_file"]
    )
    if let hotkey = root["hotkey"] {
      guard let section = hotkey as? [String: Any] else {
        throw ConfigurationError.invalidJSON
      }
      try rejectUnknown(
        section,
        section: "hotkey",
        allowed: ["mode", "key", "key_code", "modifiers"]
      )
    }
    if let delivery = root["delivery"] {
      guard let section = delivery as? [String: Any] else {
        throw ConfigurationError.invalidJSON
      }
      try rejectUnknown(
        section,
        section: "delivery",
        allowed: [
          "require_same_window",
          "allow_multiline_paste",
          "blocked_bundle_identifiers",
          "paste_delay_ms",
        ]
      )
    }
    if let appearance = root["appearance"] {
      guard let section = appearance as? [String: Any] else {
        throw ConfigurationError.invalidJSON
      }
      try rejectUnknown(section, section: "appearance", allowed: ["scale"])
    }
  }

  private static func rejectUnknown(
    _ object: [String: Any],
    section: String,
    allowed: Set<String>
  ) throws {
    if let unknown = object.keys.first(where: { !allowed.contains($0) }) {
      throw ConfigurationError.unknownKey(section: section, key: unknown)
    }
  }

  private enum CodingKeys: String, CodingKey {
    case hotkey
    case delivery
    case appearance
    case sessionConfigFile = "session_config_file"
  }
}
