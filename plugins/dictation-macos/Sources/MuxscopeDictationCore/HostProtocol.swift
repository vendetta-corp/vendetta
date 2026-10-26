import Foundation

/// The bundled `muxscope-dictation` helper runs one session per dictation.
/// It starts listening as soon as it runs; controls arrive on its stdin.
public enum SessionLaunch {
  public static let helperName = "muxscope-dictation"

  public static func arguments(sessionConfig: URL) -> [String] {
    ["session", "--config", sessionConfig.path]
  }
}

public enum SessionControl: String, Codable, Equatable, Sendable {
  case start
  case stop
  case toggle
  case cancel
}

/// Every outcome but `pasted` leaves the transcript on the clipboard.
public enum BridgeDeliveryOutcome: String, Codable, Equatable, Sendable {
  case pasted
  case copied
  case focusChanged = "focus_changed"
  case multiline
  case blocked
  case targetUnavailable = "target_unavailable"
}

public enum RustSessionEvent: Equatable, Sendable {
  case listening(recordingMilliseconds: UInt64, inputLevel: UInt16, message: String?)
  case transcribing
  case completed(title: String, message: String)
  case error(message: String)
  case canceled
}

extension RustSessionEvent: Codable {
  private enum CodingKeys: String, CodingKey {
    case phase
    case recordingMilliseconds = "recording_ms"
    case inputLevel = "input_level"
    case message
    case title
  }

  private enum Phase: String, Codable {
    case listening
    case transcribing
    case completed
    case error
    case canceled
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: CodingKeys.self)
    switch try container.decode(Phase.self, forKey: .phase) {
    case .listening:
      self = try .listening(
        recordingMilliseconds: container.decode(
          UInt64.self,
          forKey: .recordingMilliseconds
        ),
        inputLevel: container.decode(UInt16.self, forKey: .inputLevel),
        message: container.decodeIfPresent(String.self, forKey: .message)
      )
    case .transcribing:
      self = .transcribing
    case .completed:
      self = try .completed(
        title: container.decode(String.self, forKey: .title),
        message: container.decode(String.self, forKey: .message)
      )
    case .error:
      self = try .error(
        message: container.decode(String.self, forKey: .message)
      )
    case .canceled:
      self = .canceled
    }
  }

  public func encode(to encoder: Encoder) throws {
    var container = encoder.container(keyedBy: CodingKeys.self)
    switch self {
    case .listening(
      let recordingMilliseconds,
      let inputLevel,
      let message
    ):
      try container.encode(Phase.listening, forKey: .phase)
      try container.encode(
        recordingMilliseconds,
        forKey: .recordingMilliseconds
      )
      try container.encode(inputLevel, forKey: .inputLevel)
      try container.encodeIfPresent(message, forKey: .message)
    case .transcribing:
      try container.encode(Phase.transcribing, forKey: .phase)
    case .completed(let title, let message):
      try container.encode(Phase.completed, forKey: .phase)
      try container.encode(title, forKey: .title)
      try container.encode(message, forKey: .message)
    case .error(let message):
      try container.encode(Phase.error, forKey: .phase)
      try container.encode(message, forKey: .message)
    case .canceled:
      try container.encode(Phase.canceled, forKey: .phase)
    }
  }
}

public enum PlatformRequest: Equatable, Sendable {
  case releaseKeyboard
  case deliver(transcript: String, intent: DeliveryIntent)
}

extension PlatformRequest: Codable {
  private enum CodingKeys: String, CodingKey {
    case kind
    case transcript
    case intent
  }

  private enum Kind: String, Codable {
    case releaseKeyboard = "release_keyboard"
    case deliver
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: CodingKeys.self)
    switch try container.decode(Kind.self, forKey: .kind) {
    case .releaseKeyboard:
      self = .releaseKeyboard
    case .deliver:
      self = try .deliver(
        transcript: container.decode(String.self, forKey: .transcript),
        intent: container.decode(DeliveryIntent.self, forKey: .intent)
      )
    }
  }

  public func encode(to encoder: Encoder) throws {
    var container = encoder.container(keyedBy: CodingKeys.self)
    switch self {
    case .releaseKeyboard:
      try container.encode(Kind.releaseKeyboard, forKey: .kind)
    case .deliver(let transcript, let intent):
      try container.encode(Kind.deliver, forKey: .kind)
      try container.encode(transcript, forKey: .transcript)
      try container.encode(intent, forKey: .intent)
    }
  }
}

public enum SessionOutput: Equatable, Sendable {
  case event(RustSessionEvent)
  case request(id: UInt64, request: PlatformRequest)
  case finished(ok: Bool)
}

extension SessionOutput: Decodable {
  private enum CodingKeys: String, CodingKey {
    case type
    case event
    case id
    case request
    case ok
  }

  private enum Kind: String, Codable {
    case event
    case request
    case finished
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: CodingKeys.self)
    switch try container.decode(Kind.self, forKey: .type) {
    case .event:
      self = try .event(
        container.decode(RustSessionEvent.self, forKey: .event)
      )
    case .request:
      self = try .request(
        id: container.decode(UInt64.self, forKey: .id),
        request: container.decode(PlatformRequest.self, forKey: .request)
      )
    case .finished:
      self = try .finished(
        ok: container.decode(Bool.self, forKey: .ok)
      )
    }
  }
}

public struct SessionControlInput: Encodable, Sendable {
  private let type = "control"
  public let control: SessionControl

  public init(control: SessionControl) {
    self.control = control
  }
}

public struct PlatformResponseInput: Encodable, Sendable {
  private let type = "response"
  public let id: UInt64
  public let ok: Bool
  public let outcome: BridgeDeliveryOutcome?
  public let error: String?

  public init(
    id: UInt64,
    ok: Bool,
    outcome: BridgeDeliveryOutcome? = nil,
    error: String? = nil
  ) {
    self.id = id
    self.ok = ok
    self.outcome = outcome
    self.error = error
  }
}
