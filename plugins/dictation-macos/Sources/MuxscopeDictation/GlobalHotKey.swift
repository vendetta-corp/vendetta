#if os(macOS)
  import Carbon.HIToolbox
  import Foundation
  import MuxscopeDictationCore

  enum GlobalHotKeyEvent {
    case pressed
    case released
  }

  private let dictationGlobalHotKeySignature: OSType = 0x4D58_4443  // "MXDC"
  private let dictationGlobalHotKeyID: UInt32 = 1

  func dictationEventHotKeyIdentifier(
    _ event: EventRef
  ) -> EventHotKeyID? {
    var identifier = EventHotKeyID(signature: 0, id: 0)
    let status = GetEventParameter(
      event,
      EventParamName(kEventParamDirectObject),
      EventParamType(typeEventHotKeyID),
      nil,
      MemoryLayout<EventHotKeyID>.size,
      nil,
      &identifier
    )
    return status == noErr ? identifier : nil
  }

  enum GlobalHotKeyError: Error, LocalizedError {
    case invalidKey
    case eventHandler(OSStatus)
    case registration(OSStatus)

    var errorDescription: String? {
      switch self {
      case .invalidKey:
        return "the configured macOS shortcut key is invalid"
      case .eventHandler(let status):
        return "macOS could not install the hotkey event handler (\(status))"
      case .registration(let status):
        return "macOS could not register the configured global hotkey (\(status))"
      }
    }
  }

  private func dictationHotKeyHandler(
    _ nextHandler: EventHandlerCallRef?,
    _ event: EventRef?,
    _ userData: UnsafeMutableRawPointer?
  ) -> OSStatus {
    guard let event, let userData else {
      return OSStatus(eventNotHandledErr)
    }
    guard
      let identifier = dictationEventHotKeyIdentifier(event),
      identifier.signature == dictationGlobalHotKeySignature,
      identifier.id == dictationGlobalHotKeyID
    else {
      return OSStatus(eventNotHandledErr)
    }
    let controller = Unmanaged<GlobalHotKeyController>
      .fromOpaque(userData)
      .takeUnretainedValue()
    switch GetEventKind(event) {
    case UInt32(kEventHotKeyPressed):
      controller.receive(.pressed)
      return noErr
    case UInt32(kEventHotKeyReleased):
      controller.receive(.released)
      return noErr
    default:
      return OSStatus(eventNotHandledErr)
    }
  }

  @MainActor
  final class GlobalHotKeyController {
    private var eventHandler: EventHandlerRef?
    private var hotKey: EventHotKeyRef?
    private let callback: (GlobalHotKeyEvent) -> Void

    init(
      config: HotkeyConfig,
      callback: @escaping (GlobalHotKeyEvent) -> Void
    ) throws {
      self.callback = callback
      guard let keyCode = config.resolvedKeyCode else {
        throw GlobalHotKeyError.invalidKey
      }

      let eventTypes = [
        EventTypeSpec(
          eventClass: OSType(kEventClassKeyboard),
          eventKind: UInt32(kEventHotKeyPressed)
        ),
        EventTypeSpec(
          eventClass: OSType(kEventClassKeyboard),
          eventKind: UInt32(kEventHotKeyReleased)
        ),
      ]
      let handlerStatus = eventTypes.withUnsafeBufferPointer { events in
        InstallEventHandler(
          GetApplicationEventTarget(),
          dictationHotKeyHandler,
          events.count,
          events.baseAddress,
          Unmanaged.passUnretained(self).toOpaque(),
          &eventHandler
        )
      }
      guard handlerStatus == noErr else {
        throw GlobalHotKeyError.eventHandler(handlerStatus)
      }

      let identifier = EventHotKeyID(
        signature: dictationGlobalHotKeySignature,
        id: dictationGlobalHotKeyID
      )
      let registrationStatus = RegisterEventHotKey(
        keyCode,
        Self.carbonModifiers(config.modifiers),
        identifier,
        GetApplicationEventTarget(),
        0,
        &hotKey
      )
      guard registrationStatus == noErr else {
        if let eventHandler {
          RemoveEventHandler(eventHandler)
          self.eventHandler = nil
        }
        throw GlobalHotKeyError.registration(registrationStatus)
      }
    }

    deinit {
      if let hotKey {
        UnregisterEventHotKey(hotKey)
      }
      if let eventHandler {
        RemoveEventHandler(eventHandler)
      }
    }

    nonisolated func receive(_ event: GlobalHotKeyEvent) {
      MainActor.assumeIsolated {
        callback(event)
      }
    }

    /// Carbon's flags for `modifiers`, which the shortcuts' hotkeys share.
    static func carbonModifiers(
      _ modifiers: [HotkeyModifier]
    ) -> UInt32 {
      modifiers.reduce(UInt32(0)) { result, modifier in
        let flag: UInt32
        switch modifier {
        case .command:
          flag = UInt32(cmdKey)
        case .option:
          flag = UInt32(optionKey)
        case .control:
          flag = UInt32(controlKey)
        case .shift:
          flag = UInt32(shiftKey)
        }
        return result | flag
      }
    }
  }
#endif
