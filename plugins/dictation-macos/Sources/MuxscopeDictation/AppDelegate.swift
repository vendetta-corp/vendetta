#if os(macOS)
  import AppKit
  import Foundation
  import MuxscopeDictationCore

  private enum MacHostError: Error, LocalizedError {
    case helperDirectoryMissing(String)
    case helperMissing(String)
    case invalidArguments
    case sessionConfig(String)

    var errorDescription: String? {
      switch self {
      case .helperDirectoryMissing(let path):
        return "Muxscope Dictation’s helper directory is missing: \(path)"
      case .helperMissing(let name):
        return "Muxscope Dictation’s bundled \(name) executable is missing or is not executable"
      case .invalidArguments:
        return "usage: muxscope-dictation-macos [--config PATH]"
      case .sessionConfig(let problem):
        return problem
      }
    }
  }

  private struct HelperLocations {
    let session: URL

    static func locate() throws -> Self {
      let environment = ProcessInfo.processInfo.environment
      let directory: URL
      if let override = environment["MUXSCOPE_DICTATION_HELPERS_DIR"],
        !override.isEmpty
      {
        directory = URL(fileURLWithPath: override, isDirectory: true)
      } else {
        directory = Bundle.main.bundleURL
          .appendingPathComponent("Contents", isDirectory: true)
          .appendingPathComponent("Helpers", isDirectory: true)
      }
      var isDirectory: ObjCBool = false
      guard
        FileManager.default.fileExists(
          atPath: directory.path,
          isDirectory: &isDirectory
        ),
        isDirectory.boolValue
      else {
        throw MacHostError.helperDirectoryMissing(directory.path)
      }
      return try Self(
        session: executable(named: SessionLaunch.helperName, in: directory)
      )
    }

    private static func executable(named name: String, in directory: URL) throws
      -> URL
    {
      let url = directory.appendingPathComponent(name, isDirectory: false)
      guard FileManager.default.isExecutableFile(atPath: url.path) else {
        throw MacHostError.helperMissing(name)
      }
      return url
    }
  }

  @MainActor
  private final class ActiveSession {
    enum FinalVisual: Equatable {
      case none
      case completed
      case error
      case canceled
    }

    let id = UUID()
    let target: MacDeliveryTarget
    let overlay: MacOverlayController
    let delivery: MacTranscriptDelivery

    var process: RustSessionProcess?
    var bootstrapTask: Task<Void, Never>?
    var pendingControls: [SessionControl] = []
    var helperReportedOK: Bool?
    var helperExited = false
    var overlayClosed = false
    var finalVisual = FinalVisual.none

    init(
      target: MacDeliveryTarget,
      overlay: MacOverlayController,
      delivery: MacTranscriptDelivery
    ) {
      self.target = target
      self.overlay = overlay
      self.delivery = delivery
    }
  }

  @MainActor
  final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private var config = MacClientConfig()
    private var explicitConfigURL: URL?
    private var helpers: HelperLocations?
    private var hotKey: GlobalHotKeyController?
    private var statusItem: NSStatusItem?
    private var cancelMenuItem: NSMenuItem?
    private var activeSession: ActiveSession?
    private var transientOverlays: [UUID: MacOverlayController] = [:]
    /// The worker's HUD, while it runs; dictations show as its first card.
    private var hud: HUDController?
    /// The keys `muxscope-shortcuts` serves, while the worker runs.
    private var shortcuts: ShortcutsController?
    private var lastExternalApplication: NSRunningApplication?
    private var lastError: String?
    private var quitting = false
    private var forceQuitTask: Task<Void, Never>?

    func applicationDidFinishLaunching(_ notification: Notification) {
      do {
        explicitConfigURL = try configurationArgument()
        config = try MacClientConfig.load(from: explicitConfigURL)
        helpers = try HelperLocations.locate()
        installApplicationTracking()
        installStatusItem()
        hud = HUDController()
        shortcuts = ShortcutsController { [weak self] in self?.frontmostExternalProcess() }
        hotKey = try GlobalHotKeyController(config: config.hotkey) {
          [weak self] event in
          self?.handleHotKey(event)
        }
        _ = AccessibilityPermission.isTrusted(prompt: true)
        MicrophonePermission.prepare()
      } catch {
        showFatalError(error)
      }
    }

    func applicationWillTerminate(_ notification: Notification) {
      forceQuitTask?.cancel()
      activeSession?.bootstrapTask?.cancel()
      activeSession?.process?.terminate()
      activeSession?.overlay.closeImmediately()
      NSWorkspace.shared.notificationCenter.removeObserver(self)
    }

    func menuWillOpen(_ menu: NSMenu) {
      cancelMenuItem?.isEnabled = activeSession != nil
    }

    @objc private func toggleDictation() {
      dispatch(.toggle)
    }

    @objc private func cancelDictation() {
      dispatch(.cancel)
    }

    @objc private func openConfigurationFolder() {
      let file =
        explicitConfigURL
        ?? MacClientConfig.defaultFileURL()
      let directory = file.deletingLastPathComponent()
      do {
        try FileManager.default.createDirectory(
          at: directory,
          withIntermediateDirectories: true,
          attributes: [.posixPermissions: 0o700]
        )
        NSWorkspace.shared.open(directory)
      } catch {
        showAlert(
          title: "Couldn’t open configuration",
          message: error.localizedDescription
        )
      }
    }

    @objc private func openAccessibilitySettings() {
      guard
        let url = URL(
          string:
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        )
      else {
        return
      }
      NSWorkspace.shared.open(url)
    }

    @objc private func openMicrophoneSettings() {
      guard
        let url = URL(
          string:
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        )
      else {
        return
      }
      NSWorkspace.shared.open(url)
    }

    @objc private func runDiagnostics() {
      let sessionConfig = config.sessionConfigFileURL
      let report = DiagnosticsReport(
        sessionConfigURL: sessionConfig,
        sessionConfig: SessionConfigState.check(sessionConfig),
        microphone: MicrophonePermission.currentState(),
        accessibilityTrusted: AccessibilityPermission.isTrusted(prompt: false),
        lastError: lastError
      )
      showAlert(title: report.title, message: report.message)
    }

    @objc private func quitApplication() {
      guard !quitting else { return }
      quitting = true
      hotKey = nil

      if let session = activeSession {
        if session.process != nil {
          enqueue(.cancel, for: session)
        } else {
          session.bootstrapTask?.cancel()
          session.helperExited = true
          session.overlay.closeImmediately()
        }
      } else {
        completeQuit()
        return
      }

      forceQuitTask = Task { @MainActor [weak self] in
        try? await Task.sleep(nanoseconds: 2_000_000_000)
        guard !Task.isCancelled, let self else { return }
        self.activeSession?.process?.terminate()
        self.activeSession?.overlay.closeImmediately()
        self.completeQuit()
      }
    }

    @objc private func workspaceApplicationDidActivate(
      _ notification: Notification
    ) {
      guard
        let application = notification.userInfo?[
          NSWorkspace.applicationUserInfoKey
        ] as? NSRunningApplication
      else {
        return
      }
      rememberExternalApplication(application)
    }

    private func installApplicationTracking() {
      if let application = NSWorkspace.shared.frontmostApplication {
        rememberExternalApplication(application)
      }
      NSWorkspace.shared.notificationCenter.addObserver(
        self,
        selector: #selector(workspaceApplicationDidActivate),
        name: NSWorkspace.didActivateApplicationNotification,
        object: nil
      )
    }

    /// The app in front, or the one before this app when it is.
    private func frontmostExternalProcess() -> pid_t? {
      let frontmost = NSWorkspace.shared.frontmostApplication
      let application =
        frontmost?.processIdentifier == ProcessInfo.processInfo.processIdentifier
        ? lastExternalApplication
        : frontmost
      return application?.processIdentifier
    }

    private func rememberExternalApplication(
      _ application: NSRunningApplication
    ) {
      if application.processIdentifier
        != ProcessInfo.processInfo.processIdentifier
      {
        lastExternalApplication = application
      }
    }

    private func installStatusItem() {
      let statusItem = NSStatusBar.system.statusItem(
        withLength: NSStatusItem.squareLength
      )
      if let button = statusItem.button {
        button.image = NSImage(
          systemSymbolName: "waveform",
          accessibilityDescription: "Muxscope Dictation"
        )
        button.toolTip = "Muxscope Dictation"
      }

      let menu = NSMenu()
      menu.delegate = self
      menu.addItem(
        withTitle: "Toggle Dictation",
        action: #selector(toggleDictation),
        keyEquivalent: ""
      ).target = self
      let cancel = menu.addItem(
        withTitle: "Cancel Recording",
        action: #selector(cancelDictation),
        keyEquivalent: ""
      )
      cancel.target = self
      cancel.isEnabled = false
      cancelMenuItem = cancel
      menu.addItem(.separator())
      menu.addItem(
        withTitle: "Open Configuration Folder",
        action: #selector(openConfigurationFolder),
        keyEquivalent: ""
      ).target = self
      menu.addItem(
        withTitle: "Accessibility Settings…",
        action: #selector(openAccessibilitySettings),
        keyEquivalent: ""
      ).target = self
      menu.addItem(
        withTitle: "Microphone Settings…",
        action: #selector(openMicrophoneSettings),
        keyEquivalent: ""
      ).target = self
      menu.addItem(
        withTitle: "Diagnostics…",
        action: #selector(runDiagnostics),
        keyEquivalent: ""
      ).target = self
      menu.addItem(.separator())
      menu.addItem(
        withTitle: "Quit Muxscope Dictation",
        action: #selector(quitApplication),
        keyEquivalent: "q"
      ).target = self
      statusItem.menu = menu
      self.statusItem = statusItem
    }

    private func handleHotKey(_ event: GlobalHotKeyEvent) {
      switch (config.hotkey.mode, event) {
      case (.toggle, .pressed):
        dispatch(.toggle)
      case (.hold, .pressed):
        dispatch(.start)
      case (.hold, .released):
        dispatch(.stop)
      case (.toggle, .released):
        break
      }
    }

    private func dispatch(_ control: SessionControl) {
      guard !quitting else { return }
      if let session = activeSession {
        enqueue(control, for: session)
        return
      }
      guard control == .start || control == .toggle else { return }
      beginSession()
    }

    private func beginSession() {
      let target: MacDeliveryTarget
      do {
        let frontmost = NSWorkspace.shared.frontmostApplication
        let candidate =
          frontmost?.processIdentifier
            == ProcessInfo.processInfo.processIdentifier
          ? lastExternalApplication
          : frontmost
        target = try MacDeliveryTarget.capture(application: candidate)
      } catch {
        showTransientError(error.localizedDescription)
        return
      }

      let overlay = makeOverlay(screen: target.screen)
      let session = ActiveSession(
        target: target,
        overlay: overlay,
        delivery: MacTranscriptDelivery(
          target: target,
          config: config.delivery
        )
      )
      activeSession = session
      updateMenuState()

      overlay.onControl = { [weak self, weak session] control in
        guard let self, let session else { return }
        self.enqueue(control, for: session)
      }
      overlay.onClose = { [weak self, weak session] in
        guard let self, let session else { return }
        self.hud?.release()
        session.overlayClosed = true
        self.releaseSessionIfFinished(session)
      }
      overlay.show()

      session.bootstrapTask = Task { @MainActor [weak self, weak session] in
        guard let self, let session else { return }
        await self.bootstrap(session)
      }
    }

    private func showTransientError(_ message: String) {
      lastError = message
      guard let screen = NSScreen.main ?? NSScreen.screens.first else {
        showAlert(title: "Couldn’t start dictation", message: message)
        return
      }
      let overlay = makeOverlay(screen: screen)
      let identifier = UUID()
      transientOverlays[identifier] = overlay
      overlay.onClose = { [weak self] in
        self?.hud?.release()
        self?.transientOverlays.removeValue(forKey: identifier)
      }
      overlay.show()
      overlay.showError(message)
    }

    /// While the HUD runs, the dictation is one of its cards, in its slot of
    /// the column: as wide as its cards, as opaque, and moving with them.
    private func makeOverlay(screen: NSScreen) -> MacOverlayController {
      guard let settings = hud?.settings else {
        return MacOverlayController(screen: screen, scale: config.appearance.scale)
      }
      let overlay = MacOverlayController(
        screen: screen,
        scale: min(max(Double(settings.widthPx) / 468, 0.25), 3)
      )
      if let corner = hud?.reserve(height: overlay.cardHeight) {
        overlay.place(cardTopRight: corner, opacity: settings.opacity)
      }
      // In its slot, it moves with the column.
      hud?.onDictationMove = { [weak overlay] corner in
        overlay?.place(cardTopRight: corner, opacity: settings.opacity)
      }
      return overlay
    }

    private func bootstrap(_ session: ActiveSession) async {
      guard
        isCurrent(session),
        let sessionHelper = helpers?.session
      else {
        return
      }
      do {
        let sessionConfig = config.sessionConfigFileURL
        if let problem = SessionConfigState.check(sessionConfig).problem(
          at: sessionConfig
        ) {
          throw MacHostError.sessionConfig(problem)
        }

        try await MicrophonePermission.ensureAuthorized()
        try Task.checkCancellation()
        guard isCurrent(session) else { return }

        let process = RustSessionProcess(
          executableURL: sessionHelper,
          sessionConfigURL: sessionConfig
        )
        attach(process, to: session)
        session.process = process
        try process.start()

        let pending = session.pendingControls
        session.pendingControls.removeAll(keepingCapacity: false)
        for control in pending {
          try process.send(control: control)
        }
      } catch is CancellationError {
        session.helperExited = true
        releaseSessionIfFinished(session)
      } catch {
        fail(session, message: error.localizedDescription)
        session.helperExited = true
        releaseSessionIfFinished(session)
      }
    }

    private func attach(
      _ process: RustSessionProcess,
      to session: ActiveSession
    ) {
      process.onOutput = { [weak self, weak session] output in
        guard let self, let session else { return }
        self.handle(output, from: process, session: session)
      }
      process.onFailure = { [weak self, weak session] error in
        guard let self, let session else { return }
        self.fail(session, message: error.localizedDescription)
      }
      process.onExit = { [weak self, weak session, weak process] status in
        guard let self, let session else { return }
        session.helperExited = true
        let validFinish =
          session.helperReportedOK != nil
          && session.finalVisual != .none
        if !validFinish {
          self.fail(
            session,
            message: process?.errorSummary
              ?? "The dictation session stopped unexpectedly (status \(status))"
          )
        }
        self.releaseSessionIfFinished(session)
      }
    }

    private func handle(
      _ output: SessionOutput,
      from process: RustSessionProcess,
      session: ActiveSession
    ) {
      guard isCurrent(session) else { return }
      switch output {
      case .event(let event):
        switch event {
        case .listening, .transcribing:
          break
        case .completed:
          session.finalVisual = .completed
          lastError = nil
        case .error(let message):
          session.finalVisual = .error
          lastError = message
        case .canceled:
          session.finalVisual = .canceled
        }
        session.overlay.apply(event)
      case .request(let id, let request):
        handle(request, id: id, process: process, session: session)
      case .finished(let ok):
        session.helperReportedOK = ok
      }
    }

    private func handle(
      _ request: PlatformRequest,
      id: UInt64,
      process: RustSessionProcess,
      session: ActiveSession
    ) {
      switch request {
      case .releaseKeyboard:
        session.overlay.beginKeyboardRelease {
          [weak self, weak session, weak process] released in
          guard
            let self,
            let session,
            let process,
            self.isCurrent(session)
          else {
            return
          }
          do {
            try process.respond(
              id: id,
              ok: released,
              error: released
                ? nil
                : "the macOS overlay did not release keyboard focus within 500 ms"
            )
          } catch {
            self.fail(session, message: error.localizedDescription)
          }
        }
      case .deliver(let transcript, let intent):
        Task { @MainActor [weak self, weak session, weak process] in
          guard
            let self,
            let session,
            let process,
            self.isCurrent(session)
          else {
            return
          }
          do {
            let outcome = try await session.delivery.deliver(
              transcript,
              intent: intent
            )
            try process.respond(
              id: id,
              ok: true,
              outcome: outcome
            )
          } catch {
            do {
              try process.respond(
                id: id,
                ok: false,
                error: error.localizedDescription
              )
            } catch {
              self.fail(
                session,
                message: error.localizedDescription
              )
            }
          }
        }
      }
    }

    private func enqueue(
      _ control: SessionControl,
      for session: ActiveSession
    ) {
      guard isCurrent(session) else { return }
      if let process = session.process {
        do {
          try process.send(control: control)
        } catch {
          fail(session, message: error.localizedDescription)
        }
        return
      }

      if control == .cancel {
        session.pendingControls = [.cancel]
      } else if control != .start {
        if session.pendingControls.count >= 16 {
          fail(
            session,
            message:
              "Too many dictation controls arrived while the session was starting"
          )
          return
        }
        session.pendingControls.append(control)
      }
    }

    private func fail(_ session: ActiveSession, message: String) {
      guard isCurrent(session) else { return }
      lastError = message
      session.finalVisual = .error
      session.overlay.showError(message)
    }

    private func releaseSessionIfFinished(_ session: ActiveSession) {
      guard
        isCurrent(session),
        session.helperExited,
        session.overlayClosed
      else {
        return
      }
      session.bootstrapTask?.cancel()
      activeSession = nil
      updateMenuState()
      if quitting {
        completeQuit()
      }
    }

    private func isCurrent(_ session: ActiveSession) -> Bool {
      activeSession?.id == session.id
    }

    private func updateMenuState() {
      cancelMenuItem?.isEnabled = activeSession != nil
    }

    private func completeQuit() {
      forceQuitTask?.cancel()
      forceQuitTask = nil
      NSApplication.shared.terminate(nil)
    }

    private func configurationArgument() throws -> URL? {
      var arguments = Array(CommandLine.arguments.dropFirst())
      if arguments.isEmpty {
        return nil
      }
      guard arguments.count == 2, arguments.removeFirst() == "--config" else {
        throw MacHostError.invalidArguments
      }
      let path = arguments.removeFirst()
      guard !path.isEmpty else {
        throw MacHostError.invalidArguments
      }
      return URL(fileURLWithPath: path)
    }

    private func showFatalError(_ error: Error) {
      NSApplication.shared.setActivationPolicy(.regular)
      showAlert(
        title: "Muxscope Dictation couldn’t start",
        message: error.localizedDescription
      )
      NSApplication.shared.terminate(nil)
    }

    private func showAlert(title: String, message: String) {
      NSApplication.shared.activate(ignoringOtherApps: true)
      let alert = NSAlert()
      alert.alertStyle = .warning
      alert.messageText = title
      alert.informativeText = message
      alert.addButton(withTitle: "OK")
      alert.runModal()
    }
  }
#endif
