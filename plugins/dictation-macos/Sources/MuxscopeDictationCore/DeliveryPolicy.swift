import Foundation

public enum DeliveryIntent: String, Codable, Equatable, Sendable {
  case capturedTarget = "captured_target"
  case clipboardOnly = "clipboard_only"
}

public enum ClipboardReason: String, Codable, Equatable, Sendable {
  case clipboardOnly = "clipboard_only"
  case focusChanged = "focus_changed"
  case multiline
  case blockedApplication = "blocked_application"
  case targetUnavailable = "target_unavailable"

  public var outcome: BridgeDeliveryOutcome {
    switch self {
    case .clipboardOnly:
      return .copied
    case .focusChanged:
      return .focusChanged
    case .multiline:
      return .multiline
    case .blockedApplication:
      return .blocked
    case .targetUnavailable:
      return .targetUnavailable
    }
  }
}

public enum DeliveryPolicy {
  public static func preliminaryClipboardReason(
    transcript: String,
    intent: DeliveryIntent,
    bundleIdentifier: String?,
    config: DeliveryConfig
  ) -> ClipboardReason? {
    if intent == .clipboardOnly {
      return .clipboardOnly
    }
    if !config.allowMultilinePaste,
      transcript.contains(where: { $0 == "\r" || $0 == "\n" })
    {
      return .multiline
    }
    if let bundleIdentifier,
      config.blockedBundleIdentifiers.contains(where: {
        $0.caseInsensitiveCompare(bundleIdentifier) == .orderedSame
      })
    {
      return .blockedApplication
    }
    return nil
  }

  public static func focusClipboardReason(
    requireSameWindow: Bool,
    targetApplicationAvailable: Bool,
    sameWindow: Bool
  ) -> ClipboardReason? {
    guard targetApplicationAvailable else {
      return .targetUnavailable
    }
    guard requireSameWindow else {
      return nil
    }
    return sameWindow ? nil : .focusChanged
  }
}
