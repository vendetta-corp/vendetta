import Foundation

public enum MicrophoneAuthorizationState: Equatable, Sendable {
  case notDetermined
  case restricted
  case denied
  case authorized
}

public enum MicrophoneAuthorizationFailure: Error, Equatable, LocalizedError,
  Sendable
{
  case denied
  case restricted

  public var errorDescription: String? {
    switch self {
    case .denied:
      return
        "Microphone access is off for Muxscope Dictation. Enable it in System Settings → Privacy & Security → Microphone, then try again."
    case .restricted:
      return
        "Microphone access is restricted on this Mac. Allow audio input for Muxscope Dictation, then try again."
    }
  }
}

public enum MicrophoneAuthorizationAction: Equatable, Sendable {
  case proceed
  case request
  case reject(MicrophoneAuthorizationFailure)
}

public func microphoneAuthorizationAction(
  for state: MicrophoneAuthorizationState
) -> MicrophoneAuthorizationAction {
  switch state {
  case .authorized:
    return .proceed
  case .notDetermined:
    return .request
  case .denied:
    return .reject(.denied)
  case .restricted:
    return .reject(.restricted)
  }
}
