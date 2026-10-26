#if os(macOS)
  import AppKit
  import ApplicationServices
  import CoreGraphics
  import Foundation
  import MuxscopeDictationCore

  enum MacDeliveryError: Error, LocalizedError {
    case accessibilityPermissionRequired
    case noFrontmostApplication
    case noFocusedWindow
    case pasteboardWriteFailed
    case pasteEventCreationFailed

    var errorDescription: String? {
      switch self {
      case .accessibilityPermissionRequired:
        return "Accessibility permission is required for safe window targeting and paste"
      case .noFrontmostApplication:
        return "there is no frontmost macOS application to receive dictation"
      case .noFocusedWindow:
        return "the frontmost application has no focused Accessibility window"
      case .pasteboardWriteFailed:
        return "macOS could not write the transcript to the pasteboard"
      case .pasteEventCreationFailed:
        return "macOS could not create the targeted paste shortcut"
      }
    }
  }

  enum AccessibilityPermission {
    static func isTrusted(prompt: Bool) -> Bool {
      if !prompt {
        return AXIsProcessTrusted()
      }
      let options =
        [
          kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true
        ] as CFDictionary
      return AXIsProcessTrustedWithOptions(options)
    }
  }

  @MainActor
  final class MacDeliveryTarget {
    let processIdentifier: pid_t
    let bundleIdentifier: String?
    let applicationName: String
    let window: AXUIElement
    let windowTitle: String
    let screen: NSScreen

    private init(
      processIdentifier: pid_t,
      bundleIdentifier: String?,
      applicationName: String,
      window: AXUIElement,
      windowTitle: String,
      screen: NSScreen
    ) {
      self.processIdentifier = processIdentifier
      self.bundleIdentifier = bundleIdentifier
      self.applicationName = applicationName
      self.window = window
      self.windowTitle = windowTitle
      self.screen = screen
    }

    static func capture(
      application explicitApplication: NSRunningApplication? = nil
    ) throws -> MacDeliveryTarget {
      guard AccessibilityPermission.isTrusted(prompt: false) else {
        throw MacDeliveryError.accessibilityPermissionRequired
      }
      let application =
        explicitApplication ?? NSWorkspace.shared.frontmostApplication
      guard
        let application,
        !application.isTerminated,
        application.processIdentifier != ProcessInfo.processInfo.processIdentifier
      else {
        throw MacDeliveryError.noFrontmostApplication
      }
      let applicationElement = AXUIElementCreateApplication(
        application.processIdentifier
      )
      AXUIElementSetMessagingTimeout(applicationElement, 0.2)
      let window: AXUIElement = try copyAttribute(
        applicationElement,
        kAXFocusedWindowAttribute as CFString
      )
      let title: String =
        (try? copyAttribute(window, kAXTitleAttribute as CFString)) ?? ""
      return MacDeliveryTarget(
        processIdentifier: application.processIdentifier,
        bundleIdentifier: application.bundleIdentifier,
        applicationName: application.localizedName ?? "Application",
        window: window,
        windowTitle: title,
        screen: screen(containing: window)
      )
    }

    func currentMatch() -> (applicationAvailable: Bool, sameWindow: Bool) {
      guard
        let running = NSRunningApplication(
          processIdentifier: processIdentifier
        ),
        !running.isTerminated
      else {
        return (false, false)
      }
      guard
        NSWorkspace.shared.frontmostApplication?.processIdentifier
          == processIdentifier
      else {
        return (true, false)
      }
      let applicationElement = AXUIElementCreateApplication(processIdentifier)
      AXUIElementSetMessagingTimeout(applicationElement, 0.2)
      guard
        let current: AXUIElement = try? Self.copyAttribute(
          applicationElement,
          kAXFocusedWindowAttribute as CFString
        )
      else {
        return (false, false)
      }
      return (true, CFEqual(window, current))
    }

    private static func copyAttribute<T>(
      _ element: AXUIElement,
      _ attribute: CFString
    ) throws -> T {
      var rawValue: CFTypeRef?
      let result = AXUIElementCopyAttributeValue(
        element,
        attribute,
        &rawValue
      )
      guard result == .success, let value = rawValue as? T else {
        throw MacDeliveryError.noFocusedWindow
      }
      return value
    }

    private static func screen(containing window: AXUIElement) -> NSScreen {
      var rawPosition: CFTypeRef?
      var rawSize: CFTypeRef?
      guard
        AXUIElementCopyAttributeValue(
          window,
          kAXPositionAttribute as CFString,
          &rawPosition
        ) == .success,
        AXUIElementCopyAttributeValue(
          window,
          kAXSizeAttribute as CFString,
          &rawSize
        ) == .success,
        let rawPosition,
        let rawSize,
        CFGetTypeID(rawPosition) == AXValueGetTypeID(),
        CFGetTypeID(rawSize) == AXValueGetTypeID()
      else {
        return NSScreen.main ?? NSScreen.screens[0]
      }

      let positionValue = unsafeDowncast(rawPosition, to: AXValue.self)
      let sizeValue = unsafeDowncast(rawSize, to: AXValue.self)
      var position = CGPoint.zero
      var size = CGSize.zero
      guard
        AXValueGetValue(positionValue, .cgPoint, &position),
        AXValueGetValue(sizeValue, .cgSize, &size)
      else {
        return NSScreen.main ?? NSScreen.screens[0]
      }
      let primaryTop = NSScreen.screens.first?.frame.maxY ?? 0
      let center = CGPoint(
        x: position.x + size.width / 2,
        y: primaryTop - position.y - size.height / 2
      )
      return NSScreen.screens.first(where: { $0.frame.contains(center) })
        ?? NSScreen.main
        ?? NSScreen.screens[0]
    }
  }

  @MainActor
  final class MacTranscriptDelivery {
    private let target: MacDeliveryTarget
    private let config: DeliveryConfig

    init(target: MacDeliveryTarget, config: DeliveryConfig) {
      self.target = target
      self.config = config
    }

    func deliver(
      _ transcript: String,
      intent: DeliveryIntent
    ) async throws -> BridgeDeliveryOutcome {
      let pasteboard = NSPasteboard.general
      pasteboard.clearContents()
      guard pasteboard.setString(transcript, forType: .string) else {
        throw MacDeliveryError.pasteboardWriteFailed
      }

      if let reason = DeliveryPolicy.preliminaryClipboardReason(
        transcript: transcript,
        intent: intent,
        bundleIdentifier: target.bundleIdentifier,
        config: config
      ) {
        return reason.outcome
      }
      if config.pasteDelayMilliseconds > 0 {
        try await Task.sleep(
          nanoseconds: config.pasteDelayMilliseconds * 1_000_000
        )
      }
      let match = target.currentMatch()
      if let reason = DeliveryPolicy.focusClipboardReason(
        requireSameWindow: config.requireSameWindow,
        targetApplicationAvailable: match.applicationAvailable,
        sameWindow: match.sameWindow
      ) {
        return reason.outcome
      }
      guard AccessibilityPermission.isTrusted(prompt: false) else {
        return .targetUnavailable
      }
      try postPaste(to: target.processIdentifier)
      return .pasted
    }

    private func postPaste(to processIdentifier: pid_t) throws {
      guard
        let source = CGEventSource(stateID: .combinedSessionState),
        let keyDown = CGEvent(
          keyboardEventSource: source,
          virtualKey: CGKeyCode(9),
          keyDown: true
        ),
        let keyUp = CGEvent(
          keyboardEventSource: source,
          virtualKey: CGKeyCode(9),
          keyDown: false
        )
      else {
        throw MacDeliveryError.pasteEventCreationFailed
      }
      keyDown.flags = .maskCommand
      keyUp.flags = .maskCommand
      keyDown.postToPid(processIdentifier)
      keyUp.postToPid(processIdentifier)
    }
  }
#endif
