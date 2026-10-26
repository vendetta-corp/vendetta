public enum KeyboardReleaseDecision: Equatable, Sendable {
  case released
  case timedOut
}

public struct KeyboardHandoff: Equatable, Sendable {
  public static let timeoutMilliseconds: UInt64 = 500
  public static let disableGraceFrames: UInt64 = 2

  public private(set) var keyboardDisabledAtFrame: UInt64?
  private var requestStartedAtMilliseconds: UInt64?
  private var requestAnswered = false

  public init() {}

  @discardableResult
  public mutating func beginRequest(nowMilliseconds: UInt64) -> Bool {
    guard requestStartedAtMilliseconds == nil else {
      return false
    }
    requestStartedAtMilliseconds = nowMilliseconds
    requestAnswered = false
    return true
  }

  public mutating func resetForInteractivePhase() {
    keyboardDisabledAtFrame = nil
  }

  public mutating func observe(
    terminal: Bool,
    allKeysReleased: Bool,
    frame: UInt64,
    nowMilliseconds: UInt64
  ) -> KeyboardReleaseDecision? {
    guard terminal else {
      resetForInteractivePhase()
      return nil
    }
    if keyboardDisabledAtFrame == nil, allKeysReleased {
      keyboardDisabledAtFrame = frame
    }
    guard
      let requestStartedAtMilliseconds,
      !requestAnswered
    else {
      return nil
    }
    if isReady(at: frame) {
      requestAnswered = true
      return .released
    }
    if nowMilliseconds >= requestStartedAtMilliseconds,
      nowMilliseconds - requestStartedAtMilliseconds
        >= Self.timeoutMilliseconds
    {
      requestAnswered = true
      return .timedOut
    }
    return nil
  }

  public func isReady(at frame: UInt64) -> Bool {
    guard let keyboardDisabledAtFrame, frame >= keyboardDisabledAtFrame else {
      return false
    }
    return frame - keyboardDisabledAtFrame >= Self.disableGraceFrames
  }
}
