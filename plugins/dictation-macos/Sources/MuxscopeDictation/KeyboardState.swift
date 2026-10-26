#if os(macOS)
  import CoreGraphics

  enum PhysicalKeyboardState {
    static func allKeysReleased() -> Bool {
      for rawCode in UInt16(0)...UInt16(127) {
        if CGEventSource.keyState(
          .combinedSessionState,
          key: CGKeyCode(rawCode)
        ) {
          return false
        }
      }
      let flags = CGEventSource.flagsState(.combinedSessionState)
      let heldModifiers: CGEventFlags = [
        .maskShift,
        .maskControl,
        .maskAlternate,
        .maskCommand,
        .maskSecondaryFn,
      ]
      return flags.intersection(heldModifiers).isEmpty
    }
  }
#endif
