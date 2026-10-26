#if os(macOS)
  import AVFoundation
  import MuxscopeDictationCore

  @MainActor
  enum MicrophonePermission {
    private static var pendingRequest: Task<Bool, Never>?

    static func prepare() {
      guard currentAction() == .request else { return }
      Task {
        _ = try? await ensureAuthorized()
      }
    }

    static func ensureAuthorized() async throws {
      switch currentAction() {
      case .proceed:
        return
      case .reject(let failure):
        throw failure
      case .request:
        let request = pendingRequest ?? Task { await requestAccess() }
        pendingRequest = request
        let granted = await request.value
        pendingRequest = nil
        guard granted else {
          throw MicrophoneAuthorizationFailure.denied
        }
      }
    }

    static func currentState() -> MicrophoneAuthorizationState {
      switch AVCaptureDevice.authorizationStatus(for: .audio) {
      case .notDetermined:
        return .notDetermined
      case .restricted:
        return .restricted
      case .denied:
        return .denied
      case .authorized:
        return .authorized
      @unknown default:
        return .restricted
      }
    }

    private static func currentAction() -> MicrophoneAuthorizationAction {
      microphoneAuthorizationAction(for: currentState())
    }

    private static func requestAccess() async -> Bool {
      await withCheckedContinuation { continuation in
        AVCaptureDevice.requestAccess(for: .audio) { granted in
          continuation.resume(returning: granted)
        }
      }
    }
  }
#endif
