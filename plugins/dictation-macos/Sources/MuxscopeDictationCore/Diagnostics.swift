import Foundation

public enum SessionConfigState: Equatable, Sendable {
  case readable
  case missing
  case notRegularFile
  case unreadable

  public static func check(_ url: URL) -> Self {
    var isDirectory: ObjCBool = false
    guard
      FileManager.default.fileExists(
        atPath: url.path,
        isDirectory: &isDirectory
      )
    else {
      return .missing
    }
    guard !isDirectory.boolValue else {
      return .notRegularFile
    }
    return FileManager.default.isReadableFile(atPath: url.path)
      ? .readable
      : .unreadable
  }

  /// Short enough for the overlay; Diagnostics shows the full path.
  public func problem(at url: URL) -> String? {
    let name = url.lastPathComponent
    switch self {
    case .readable:
      return nil
    case .missing:
      return "\(name) is missing; see Diagnostics…"
    case .notRegularFile:
      return "\(name) is not a file; see Diagnostics…"
    case .unreadable:
      return "\(name) is not readable; see Diagnostics…"
    }
  }
}

public struct DiagnosticsReport: Equatable, Sendable {
  public let ready: Bool
  public let title: String
  public let message: String

  public init(
    sessionConfigURL: URL,
    sessionConfig: SessionConfigState,
    microphone: MicrophoneAuthorizationState,
    accessibilityTrusted: Bool,
    lastError: String? = nil
  ) {
    ready =
      sessionConfig == .readable
      && microphone == .authorized
      && accessibilityTrusted
    title =
      ready
      ? "Muxscope Dictation is ready"
      : "Muxscope Dictation needs attention"

    let configLine: String
    switch sessionConfig {
    case .readable:
      configLine = "readable"
    case .missing:
      configLine = "missing; add a [transcription] table"
    case .notRegularFile:
      configLine = "not a file"
    case .unreadable:
      configLine = "not readable"
    }
    let microphoneLine: String
    switch microphone {
    case .authorized:
      microphoneLine = "allowed"
    case .notDetermined:
      microphoneLine = "not yet requested"
    case .denied:
      microphoneLine = "denied"
    case .restricted:
      microphoneLine = "restricted"
    }
    var lines = [
      "Session config: \(configLine)",
      sessionConfigURL.path,
      "Microphone: \(microphoneLine)",
      "Accessibility: \(accessibilityTrusted ? "allowed" : "not allowed")",
    ]
    if let lastError {
      lines += ["", "Last error: \(lastError)"]
    }
    message = lines.joined(separator: "\n")
  }
}

/// The helper reports why it stopped as a final `muxscope-dictation: …`
/// line on stderr; this is that report on one bounded line.
public func sessionErrorSummary(
  _ output: Data,
  maximumCharacters: Int = 300
) -> String? {
  precondition(maximumCharacters > 1)
  let text = String(decoding: output, as: UTF8.self)
  let prefix = "\(SessionLaunch.helperName): "
  let report =
    text.range(of: prefix, options: .backwards).map { text[$0.upperBound...] }
    ?? Substring(text)
  let summary =
    report
    .split(whereSeparator: { character in
      character.isWhitespace
        || character.unicodeScalars.contains(
          where: CharacterSet.controlCharacters.contains
        )
    })
    .joined(separator: " ")
  guard !summary.isEmpty else {
    return nil
  }
  guard summary.count > maximumCharacters else {
    return summary
  }
  return String(summary.prefix(maximumCharacters - 1)) + "…"
}
