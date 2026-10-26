#if os(macOS)
  import AppKit

  MainActor.assumeIsolated {
    let application = NSApplication.shared
    let applicationDelegate = AppDelegate()

    application.setActivationPolicy(.accessory)
    application.delegate = applicationDelegate
    application.run()
  }
#else
  import Foundation

  fputs("muxscope-dictation-macos can only run on macOS\n", stderr)
  exit(1)
#endif
