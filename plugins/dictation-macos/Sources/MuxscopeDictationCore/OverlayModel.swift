import Foundation

public enum OverlayPhase: String, Equatable, Sendable {
  case starting
  case listening
  case transcribing
  case completed
  case error
  case canceled

  public var defaultTitle: String {
    switch self {
    case .starting:
      return "Starting"
    case .listening:
      return "Listening"
    case .transcribing:
      return "Transcribing"
    case .completed:
      return "Pasted"
    case .error:
      return "Couldn’t transcribe"
    case .canceled:
      return "Canceled"
    }
  }

  public var acceptsCancellation: Bool {
    self == .starting || self == .listening
  }

  public var isTerminal: Bool {
    !acceptsCancellation
  }
}

public enum OverlayEvent: Equatable, Sendable {
  case starting
  case listening(recordingMilliseconds: UInt64, inputLevel: UInt16, message: String?)
  case transcribing
  case completed(title: String, message: String)
  case error(message: String)
  case canceled
}

public enum OverlayKeyboardKey: Equatable, Hashable, Sendable {
  case escape
  case returnKey
  case keypadEnter
}

public enum OverlayKeyboardEvent: Equatable, Sendable {
  case pressed
  case released
}

public struct OverlayKeyboardControls: Equatable, Sendable {
  private var pressedKeys = Set<OverlayKeyboardKey>()
  private var submissionQueued = false

  public init() {}

  public mutating func resetForListening() {
    pressedKeys.removeAll()
    submissionQueued = false
  }

  public mutating func handle(
    _ event: OverlayKeyboardEvent,
    key: OverlayKeyboardKey,
    phase: OverlayPhase
  ) -> SessionControl? {
    switch event {
    case .pressed:
      guard phase.acceptsCancellation else { return nil }
      switch key {
      case .escape:
        guard pressedKeys.insert(key).inserted else { return nil }
        return .cancel
      case .returnKey, .keypadEnter:
        guard phase == .listening else { return nil }
        _ = pressedKeys.insert(key)
        return nil
      }
    case .released:
      guard pressedKeys.remove(key) != nil else { return nil }
      guard
        key != .escape,
        phase == .listening,
        !submissionQueued
      else {
        return nil
      }
      submissionQueued = true
      return .stop
    }
  }
}

public struct OverlayPresentation: Equatable, Sendable {
  public private(set) var phase: OverlayPhase = .starting
  public private(set) var recordingMilliseconds: UInt64 = 0
  public private(set) var inputLevel: UInt16 = 0
  public private(set) var title: String = OverlayPhase.starting.defaultTitle
  public private(set) var detail: String = "Opening microphone…"

  public init() {}

  @discardableResult
  public mutating func apply(_ event: OverlayEvent) -> UInt64? {
    switch event {
    case .starting:
      phase = .starting
      recordingMilliseconds = 0
      inputLevel = 0
      title = OverlayPhase.starting.defaultTitle
      detail = "Opening microphone…"
      return nil
    case .listening(
      let recordingMilliseconds,
      let inputLevel,
      let message
    ):
      phase = .listening
      self.recordingMilliseconds = recordingMilliseconds
      self.inputLevel = min(inputLevel, 1_000)
      title = OverlayPhase.listening.defaultTitle
      detail = message ?? "Shortcut or Enter to submit"
      return nil
    case .transcribing:
      phase = .transcribing
      inputLevel = 0
      title = OverlayPhase.transcribing.defaultTitle
      detail = "Finishing your transcript…"
      return nil
    case .completed(let title, let message):
      phase = .completed
      inputLevel = 0
      self.title = title
      detail = message
      return 480
    case .error(let message):
      phase = .error
      inputLevel = 0
      title = OverlayPhase.error.defaultTitle
      detail = message
      return 2_400
    case .canceled:
      phase = .canceled
      inputLevel = 0
      title = OverlayPhase.canceled.defaultTitle
      detail = "Recording canceled"
      return 160
    }
  }
}

public struct Waveform: Equatable, Sendable {
  public static let storedValueCount = 18

  public private(set) var values: [Double]
  public private(set) var envelope: Double
  public private(set) var motionPhase: Double

  public init() {
    values = Array(repeating: 0, count: Self.storedValueCount)
    envelope = 0
    motionPhase = 0
  }

  public var mirroredValues: [Double] {
    Array(values.reversed()) + values
  }

  public mutating func tick(
    phase: OverlayPhase,
    inputLevel: UInt16,
    animationMilliseconds: UInt32
  ) {
    let step = Self.motionStep(animationMilliseconds)
    motionPhase = (motionPhase + step).truncatingRemainder(dividingBy: 10_000)
    if motionPhase < 0 {
      motionPhase += 10_000
    }

    switch phase {
    case .starting, .listening:
      let target = Double(min(inputLevel, 1_000)) / 1_000
      let response = target > envelope ? 0.72 : 0.18
      envelope += (target - envelope) * response
      if target == 0 {
        envelope *= 0.86
      }
      for index in values.indices {
        let spatial =
          0.62
          + 0.38
          * sin(Double(index) * 0.83 + motionPhase * 0.21).magnitude
        values[index] = min(max(envelope * spatial, 0), 1)
      }
    case .transcribing:
      envelope += (0.62 - envelope) * 0.18
      for index in values.indices {
        let position = Double(index) / Double(Self.storedValueCount)
        let pulse = (sin(position * .pi * 2 - motionPhase * 0.18) + 1) * 0.5
        values[index] = 0.12 + pulse * 0.52
      }
    case .completed, .canceled:
      if animationMilliseconds == 0 {
        envelope = 0
        values = Array(repeating: 0, count: Self.storedValueCount)
      } else {
        let decay = pow(0.72, step)
        envelope *= decay
        for index in values.indices {
          values[index] *= decay
        }
      }
    case .error:
      envelope *= 0.82
      for index in values.indices {
        values[index] = index.isMultiple(of: 3) ? 0.28 : 0.08
      }
    }
  }

  private static func motionStep(_ animationMilliseconds: UInt32) -> Double {
    animationMilliseconds == 0 ? 0 : 300 / Double(animationMilliseconds)
  }
}

public func formatElapsed(_ milliseconds: UInt64) -> String {
  let totalSeconds = milliseconds / 1_000
  let minutes = totalSeconds / 60
  let seconds = totalSeconds % 60
  return String(format: "%02llu:%02llu", minutes, seconds)
}
