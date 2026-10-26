#if os(macOS)
  import Carbon.HIToolbox
  import Foundation
  import MuxscopeDictationCore

  private enum SessionHotKey: UInt32, CaseIterable {
    case escape = 1
    case returnKey = 2
    case keypadEnter = 3

    var keyboardKey: OverlayKeyboardKey {
      switch self {
      case .escape:
        return .escape
      case .returnKey:
        return .returnKey
      case .keypadEnter:
        return .keypadEnter
      }
    }

    var virtualKeyCode: UInt32 {
      switch self {
      case .escape:
        return UInt32(kVK_Escape)
      case .returnKey:
        return UInt32(kVK_Return)
      case .keypadEnter:
        return UInt32(kVK_ANSI_KeypadEnter)
      }
    }
  }

  private enum SessionHotKeyError: Error {
    case eventHandler(OSStatus)
    case registration(SessionHotKey, OSStatus)
  }

  private let dictationSessionHotKeySignature: OSType = 0x4D58_534E  // "MXSN"

  private func dictationSessionHotKeyHandler(
    _ nextHandler: EventHandlerCallRef?,
    _ event: EventRef?,
    _ userData: UnsafeMutableRawPointer?
  ) -> OSStatus {
    guard let event, let userData else {
      return OSStatus(eventNotHandledErr)
    }
    guard
      let identifier = dictationEventHotKeyIdentifier(event),
      identifier.signature == dictationSessionHotKeySignature,
      let hotKey = SessionHotKey(rawValue: identifier.id)
    else {
      return OSStatus(eventNotHandledErr)
    }
    let keyEvent: OverlayKeyboardEvent
    switch GetEventKind(event) {
    case UInt32(kEventHotKeyPressed):
      keyEvent = .pressed
    case UInt32(kEventHotKeyReleased):
      keyEvent = .released
    default:
      return OSStatus(eventNotHandledErr)
    }
    let controller = Unmanaged<SessionHotKeyController>
      .fromOpaque(userData)
      .takeUnretainedValue()
    controller.receive(keyEvent, key: hotKey.keyboardKey)
    return noErr
  }

  @MainActor
  final class SessionHotKeyController {
    private var eventHandler: EventHandlerRef?
    private var hotKeys: [EventHotKeyRef] = []
    private let callback: (OverlayKeyboardEvent, OverlayKeyboardKey) -> Void

    init(
      callback: @escaping (OverlayKeyboardEvent, OverlayKeyboardKey) -> Void
    ) throws {
      self.callback = callback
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
          dictationSessionHotKeyHandler,
          events.count,
          events.baseAddress,
          Unmanaged.passUnretained(self).toOpaque(),
          &eventHandler
        )
      }
      guard handlerStatus == noErr else {
        throw SessionHotKeyError.eventHandler(handlerStatus)
      }

      for key in SessionHotKey.allCases {
        var reference: EventHotKeyRef?
        let identifier = EventHotKeyID(
          signature: dictationSessionHotKeySignature,
          id: key.rawValue
        )
        let status = RegisterEventHotKey(
          key.virtualKeyCode,
          0,
          identifier,
          GetApplicationEventTarget(),
          0,
          &reference
        )
        guard status == noErr, let reference else {
          unregister()
          throw SessionHotKeyError.registration(key, status)
        }
        hotKeys.append(reference)
      }
    }

    deinit {
      for hotKey in hotKeys {
        UnregisterEventHotKey(hotKey)
      }
      if let eventHandler {
        RemoveEventHandler(eventHandler)
      }
    }

    nonisolated func receive(
      _ event: OverlayKeyboardEvent,
      key: OverlayKeyboardKey
    ) {
      MainActor.assumeIsolated {
        callback(event, key)
      }
    }

    private func unregister() {
      for hotKey in hotKeys {
        UnregisterEventHotKey(hotKey)
      }
      hotKeys.removeAll()
      if let eventHandler {
        RemoveEventHandler(eventHandler)
        self.eventHandler = nil
      }
    }
  }
#endif
