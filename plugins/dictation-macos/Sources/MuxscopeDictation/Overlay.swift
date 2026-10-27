#if os(macOS)
  import AppKit
  import MuxscopeDictationCore

  private enum OverlayMetrics {
    static let frameInterval: TimeInterval = 0.033
  }

  /// The dictation's colors, which the HUD's cards share.
  struct OverlayPalette {
    let primary = NSColor(hex: 0xFFF59B)
    let error = NSColor(hex: 0xFD4663)
    let surface = NSColor(hex: 0x070722)
    let surfaceVariant = NSColor(hex: 0x11112D)
    let onSurface = NSColor(hex: 0xF3EDF7)
    let onSurfaceVariant = NSColor(hex: 0x7C80B4)
    let outline: NSColor
    let shadow = NSColor(hex: 0x070722)

    init(increaseContrast: Bool) {
      outline =
        increaseContrast
        ? NSColor(hex: 0x5A5A91)
        : NSColor(hex: 0x21215F)
    }
  }

  extension NSColor {
    fileprivate convenience init(hex: UInt32) {
      self.init(
        calibratedRed: CGFloat((hex >> 16) & 0xFF) / 255,
        green: CGFloat((hex >> 8) & 0xFF) / 255,
        blue: CGFloat(hex & 0xFF) / 255,
        alpha: 1
      )
    }
  }

  private final class OverlayPanel: NSPanel {
    var keyboardEnabled = true

    override var canBecomeKey: Bool {
      keyboardEnabled
    }

    override var canBecomeMain: Bool {
      false
    }
  }

  private final class WaveformView: NSView {
    var presentation = OverlayPresentation()
    var waveform = Waveform()
    var scale: CGFloat = 1 {
      didSet { needsDisplay = true }
    }
    var palette = OverlayPalette(increaseContrast: false)

    override var isFlipped: Bool {
      true
    }

    override func draw(_ dirtyRect: NSRect) {
      super.draw(dirtyRect)
      let values = waveform.mirroredValues
      guard !values.isEmpty else { return }

      let slot = bounds.width / CGFloat(values.count)
      let barWidth = max(slot * 0.56, 2 * scale)
      let center = bounds.midY
      let maximumHeight = max(bounds.height - 8 * scale, 8 * scale)
      let activeColor =
        presentation.phase == .error ? palette.error : palette.primary

      for (index, value) in values.enumerated() {
        let x = CGFloat(index) * slot + (slot - barWidth) / 2
        let bedHeight = 5 * scale
        palette.surfaceVariant.withAlphaComponent(0.92).setFill()
        NSBezierPath(
          roundedRect: NSRect(
            x: x,
            y: center - bedHeight / 2,
            width: barWidth,
            height: bedHeight
          ),
          xRadius: barWidth / 2,
          yRadius: barWidth / 2
        ).fill()

        let activeHeight = min(
          5 * scale + CGFloat(value) * maximumHeight,
          maximumHeight
        )
        activeColor.setFill()
        NSBezierPath(
          roundedRect: NSRect(
            x: x,
            y: center - activeHeight / 2,
            width: barWidth,
            height: activeHeight
          ),
          xRadius: barWidth / 2,
          yRadius: barWidth / 2
        ).fill()
      }
    }
  }

  private final class StatusDotView: NSView {
    var presentation = OverlayPresentation()
    var waveform = Waveform()
    var animationEnabled = true
    var palette = OverlayPalette(increaseContrast: false)

    override var isFlipped: Bool {
      true
    }

    override func draw(_ dirtyRect: NSRect) {
      super.draw(dirtyRect)
      let color =
        presentation.phase == .error || presentation.phase == .canceled
        ? palette.error
        : palette.primary
      let pulse: Double
      if presentation.phase == .starting || presentation.phase == .listening,
        animationEnabled
      {
        pulse =
          0.86
          + 0.14
          * abs(sin(waveform.motionPhase * 0.16))
      } else {
        pulse = 1
      }
      let radius = min(bounds.width, bounds.height) * 0.34 * CGFloat(pulse)
      color.setFill()
      NSBezierPath(
        ovalIn: NSRect(
          x: bounds.midX - radius,
          y: bounds.midY - radius,
          width: radius * 2,
          height: radius * 2
        )
      ).fill()
    }
  }

  private final class OverlayRootView: NSView {
    let title = NSTextField(labelWithString: "Starting")
    let elapsed = NSTextField(labelWithString: "00:00")
    let detail = NSTextField(labelWithString: "Opening microphone…")
    let separator = NSTextField(labelWithString: "·")
    let escape = NSTextField(labelWithString: "Esc to cancel")
    let waveform = WaveformView()
    let dot = StatusDotView()

    var presentation = OverlayPresentation()
    var scale: CGFloat = 1 {
      didSet {
        applyTypography()
        needsLayout = true
        needsDisplay = true
      }
    }
    var palette = OverlayPalette(increaseContrast: false)
    /// How opaque the card's background is; its text stays solid.
    var opacity: CGFloat = 1 {
      didSet { needsDisplay = true }
    }
    var onKeyboardEvent: ((OverlayKeyboardEvent, OverlayKeyboardKey) -> Void)?

    override var isFlipped: Bool {
      true
    }

    override var acceptsFirstResponder: Bool {
      true
    }

    override var needsPanelToBecomeKey: Bool {
      presentation.phase.acceptsCancellation
    }

    override init(frame frameRect: NSRect) {
      super.init(frame: frameRect)
      wantsLayer = true

      for view in [title, elapsed, detail, separator, escape, waveform, dot] {
        addSubview(view)
      }
      title.lineBreakMode = .byTruncatingTail
      elapsed.alignment = .right
      detail.lineBreakMode = .byTruncatingTail
      detail.maximumNumberOfLines = 1
      separator.alignment = .center

      applyTypography()
      updatePresentation()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
      fatalError("init(coder:) is not supported")
    }

    override func layout() {
      super.layout()
      let card = bounds.insetBy(dx: 26 * scale, dy: 26 * scale)
      let content = card.insetBy(dx: 26 * scale, dy: 0)
      let topY = card.minY + 22 * scale
      let dotSize = 12 * scale
      dot.frame = NSRect(
        x: content.minX,
        y: topY + 5 * scale,
        width: dotSize,
        height: dotSize
      )
      title.frame = NSRect(
        x: dot.frame.maxX + 9 * scale,
        y: topY,
        width: content.width - 122 * scale,
        height: 24 * scale
      )
      elapsed.frame = NSRect(
        x: content.maxX - 74 * scale,
        y: topY,
        width: 74 * scale,
        height: 24 * scale
      )
      waveform.frame = NSRect(
        x: content.minX,
        y: topY + 40 * scale,
        width: content.width,
        height: 88 * scale
      )

      let footerY = card.maxY - 38 * scale
      let escapeWidth = escape.intrinsicContentSize.width
      let separatorWidth = 15 * scale
      let maximumDetailWidth =
        content.width
        - (escape.isHidden ? 0 : escapeWidth + separatorWidth)
      let detailWidth = min(
        detail.intrinsicContentSize.width,
        max(maximumDetailWidth, 20 * scale)
      )
      let totalWidth =
        detailWidth
        + (escape.isHidden ? 0 : separatorWidth + escapeWidth)
      var x = content.midX - totalWidth / 2
      detail.frame = NSRect(
        x: x,
        y: footerY,
        width: detailWidth,
        height: 20 * scale
      )
      x = detail.frame.maxX
      separator.frame = NSRect(
        x: x,
        y: footerY,
        width: separatorWidth,
        height: 20 * scale
      )
      escape.frame = NSRect(
        x: separator.frame.maxX,
        y: footerY,
        width: escapeWidth,
        height: 20 * scale
      )
    }

    override func draw(_ dirtyRect: NSRect) {
      super.draw(dirtyRect)
      let card = bounds.insetBy(dx: 26 * scale, dy: 26 * scale)
      let path = NSBezierPath(
        roundedRect: card,
        xRadius: 20 * scale,
        yRadius: 20 * scale
      )

      NSGraphicsContext.saveGraphicsState()
      let shadow = NSShadow()
      shadow.shadowColor = palette.shadow.withAlphaComponent(0.85 * opacity)
      shadow.shadowBlurRadius = 22 * scale
      shadow.shadowOffset = NSSize(width: 2 * scale, height: -3 * scale)
      shadow.set()
      palette.surface.withAlphaComponent(opacity).setFill()
      path.fill()
      NSGraphicsContext.restoreGraphicsState()

      palette.outline.setStroke()
      path.lineWidth = 2 * scale
      path.stroke()
    }

    override func mouseDown(with event: NSEvent) {
      if presentation.phase.acceptsCancellation {
        window?.makeFirstResponder(self)
      }
      super.mouseDown(with: event)
    }

    override func keyDown(with event: NSEvent) {
      guard presentation.phase.acceptsCancellation else {
        super.keyDown(with: event)
        return
      }
      guard let key = keyboardKey(for: event.keyCode) else {
        super.keyDown(with: event)
        return
      }
      if !event.isARepeat {
        onKeyboardEvent?(.pressed, key)
      }
    }

    override func keyUp(with event: NSEvent) {
      if let key = keyboardKey(for: event.keyCode) {
        onKeyboardEvent?(.released, key)
        return
      }
      super.keyUp(with: event)
    }

    func update(
      presentation: OverlayPresentation,
      waveform waveformModel: Waveform,
      palette newPalette: OverlayPalette,
      animationEnabled: Bool
    ) {
      self.presentation = presentation
      palette = newPalette
      waveform.presentation = presentation
      waveform.waveform = waveformModel
      waveform.palette = newPalette
      dot.presentation = presentation
      dot.waveform = waveformModel
      dot.palette = newPalette
      dot.animationEnabled = animationEnabled
      updatePresentation()
      needsDisplay = true
      waveform.needsDisplay = true
      dot.needsDisplay = true
    }

    private func updatePresentation() {
      title.stringValue = presentation.title
      elapsed.stringValue = formatElapsed(
        presentation.recordingMilliseconds
      )
      detail.stringValue = presentation.detail
      let showsEscape = presentation.phase.acceptsCancellation
      separator.isHidden = !showsEscape
      escape.isHidden = !showsEscape
      title.textColor = palette.onSurface
      elapsed.textColor = palette.onSurface
      detail.textColor = palette.onSurfaceVariant
      separator.textColor = palette.onSurfaceVariant
      escape.textColor = palette.primary
      needsLayout = true
    }

    private func applyTypography() {
      title.font = NSFont.systemFont(
        ofSize: 17 * scale,
        weight: .semibold
      )
      elapsed.font =
        NSFont.monospacedDigitSystemFont(
          ofSize: 15 * scale,
          weight: .semibold
        )
      detail.font = NSFont.systemFont(ofSize: 13 * scale)
      separator.font = NSFont.systemFont(ofSize: 13 * scale)
      escape.font = NSFont.systemFont(
        ofSize: 13 * scale,
        weight: .semibold
      )
      waveform.scale = scale
    }

    private func keyboardKey(for keyCode: UInt16) -> OverlayKeyboardKey? {
      switch keyCode {
      case 53:
        return .escape
      case 36:
        return .returnKey
      case 76:
        return .keypadEnter
      default:
        return nil
      }
    }
  }

  @MainActor
  final class MacOverlayController {
    private struct PendingKeyboardRelease {
      let completion: (Bool) -> Void
    }

    private let panel: OverlayPanel
    private let root: OverlayRootView
    private var presentation = OverlayPresentation()
    private var waveform = Waveform()
    private var timer: Timer?
    private var frame: UInt64 = 0
    private var handoff = KeyboardHandoff()
    private var keyboardControls = OverlayKeyboardControls()
    private var sessionHotKeys: SessionHotKeyController?
    private var pendingKeyboardRelease: PendingKeyboardRelease?
    private var closeDeadline: Date?
    private var closed = false
    private var palette: OverlayPalette

    var onControl: ((SessionControl) -> Void)?

    var onClose: (() -> Void)?

    init(screen: NSScreen, scale configuredScale: Double) {
      let scale = CGFloat(configuredScale)
      let size = NSSize(width: 520 * scale, height: 276 * scale)
      panel = OverlayPanel(
        contentRect: NSRect(origin: .zero, size: size),
        styleMask: [.borderless, .nonactivatingPanel],
        backing: .buffered,
        defer: false
      )
      root = OverlayRootView(frame: NSRect(origin: .zero, size: size))
      palette = OverlayPalette(
        increaseContrast:
          NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
      )

      root.scale = scale
      root.frame = NSRect(origin: .zero, size: size)
      panel.contentView = root
      panel.setFrame(
        NSRect(
          x: screen.frame.midX - size.width / 2,
          y: screen.frame.midY - size.height / 2,
          width: size.width,
          height: size.height
        ),
        display: false
      )
      // The screen-saver level makes WindowServer hide and recenter the
      // pointer briefly whenever the overlay is ordered onscreen.
      panel.level = .statusBar
      panel.backgroundColor = .clear
      panel.isOpaque = false
      panel.hasShadow = false
      panel.ignoresMouseEvents = true
      panel.hidesOnDeactivate = false
      panel.isFloatingPanel = true
      panel.isMovable = false
      panel.isReleasedWhenClosed = false
      panel.animationBehavior = .none
      panel.collectionBehavior = [
        .canJoinAllSpaces,
        .fullScreenAuxiliary,
        .stationary,
        .transient,
        .ignoresCycle,
      ]
      panel.becomesKeyOnlyIfNeeded = true

      root.update(
        presentation: presentation,
        waveform: waveform,
        palette: palette,
        animationEnabled: animationEnabled
      )
      root.onKeyboardEvent = { [weak self] event, key in
        self?.receiveKeyboard(event, key: key)
      }
    }

    func show() {
      guard !closed else { return }
      panel.orderFrontRegardless()
      updateSessionHotKeys()
      startTimer()
    }

    func apply(_ event: RustSessionEvent) {
      guard !closed else { return }
      let previousPhase = presentation.phase
      let delay: UInt64?
      switch event {
      case .listening(
        let recordingMilliseconds,
        let inputLevel,
        let message
      ):
        delay = presentation.apply(
          .listening(
            recordingMilliseconds: recordingMilliseconds,
            inputLevel: inputLevel,
            message: message
          )
        )
      case .transcribing:
        delay = presentation.apply(.transcribing)
      case .completed(let title, let message):
        delay = presentation.apply(
          .completed(title: title, message: message)
        )
      case .error(let message):
        delay = presentation.apply(.error(message: message))
      case .canceled:
        delay = presentation.apply(.canceled)
      }
      if let delay {
        closeDeadline = Date().addingTimeInterval(
          TimeInterval(delay) / 1_000
        )
      }
      if !presentation.phase.isTerminal {
        handoff.resetForInteractivePhase()
        panel.keyboardEnabled = true
      }
      if previousPhase != .listening, presentation.phase == .listening {
        keyboardControls.resetForListening()
      }
      updateSessionHotKeys()
      render()
    }

    func showError(_ message: String) {
      apply(.error(message: message))
    }

    func beginKeyboardRelease(completion: @escaping (Bool) -> Void) {
      guard !closed else {
        completion(false)
        return
      }
      guard
        pendingKeyboardRelease == nil,
        handoff.beginRequest(nowMilliseconds: monotonicMilliseconds)
      else {
        completion(false)
        return
      }
      _ = presentation.apply(.transcribing)
      closeDeadline = nil
      updateSessionHotKeys()
      pendingKeyboardRelease = PendingKeyboardRelease(
        completion: completion
      )
      render()
      probeKeyboardHandoff()
    }

    func closeImmediately() {
      close()
    }

    /// The card's height on screen; the window has room around it.
    var cardHeight: CGFloat {
      panel.frame.height - 2 * 26 * root.scale
    }

    /// Put the card's top-right corner at `corner`, as the HUD's first card,
    /// with the HUD's opacity.
    func place(cardTopRight corner: NSPoint, opacity: Double) {
      let margin = 26 * root.scale
      var frame = panel.frame
      frame.origin = NSPoint(x: corner.x + margin - frame.width, y: corner.y + margin - frame.height)
      panel.setFrame(frame, display: true)
      root.opacity = CGFloat(opacity)
    }

    private var animationEnabled: Bool {
      !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    }

    private func startTimer() {
      guard timer == nil else { return }
      let timer = Timer(
        timeInterval: OverlayMetrics.frameInterval,
        repeats: true
      ) { [weak self] _ in
        Task { @MainActor [weak self] in
          self?.tick()
        }
      }
      RunLoop.main.add(timer, forMode: .common)
      self.timer = timer
    }

    private func tick() {
      guard !closed else { return }
      frame = frame &+ 1
      let animationMilliseconds: UInt32 = animationEnabled ? 300 : 0
      waveform.tick(
        phase: presentation.phase,
        inputLevel: presentation.inputLevel,
        animationMilliseconds: animationMilliseconds
      )
      let now = Date()
      probeKeyboardHandoff()
      render()

      if let closeDeadline,
        now >= closeDeadline,
        keyboardHandoffReady
      {
        close()
      }
    }

    private func probeKeyboardHandoff() {
      let terminal = presentation.phase.isTerminal
      let previouslyDisabled = handoff.keyboardDisabledAtFrame != nil
      let decision = handoff.observe(
        terminal: terminal,
        allKeysReleased: terminal
          ? PhysicalKeyboardState.allKeysReleased()
          : false,
        frame: frame,
        nowMilliseconds: monotonicMilliseconds
      )
      if !previouslyDisabled, handoff.keyboardDisabledAtFrame != nil {
        panel.keyboardEnabled = false
        if panel.isKeyWindow {
          panel.orderOut(nil)
          panel.orderFrontRegardless()
        }
      }
      if let decision, let pending = pendingKeyboardRelease {
        pendingKeyboardRelease = nil
        pending.completion(decision == .released)
      }
    }

    private var keyboardHandoffReady: Bool {
      handoff.isReady(at: frame)
    }

    private var monotonicMilliseconds: UInt64 {
      UInt64(ProcessInfo.processInfo.systemUptime * 1_000)
    }

    private func render() {
      palette = OverlayPalette(
        increaseContrast:
          NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
      )
      root.update(
        presentation: presentation,
        waveform: waveform,
        palette: palette,
        animationEnabled: animationEnabled
      )
    }

    private func updateSessionHotKeys() {
      guard presentation.phase.acceptsCancellation else {
        sessionHotKeys = nil
        return
      }
      guard sessionHotKeys == nil else { return }
      do {
        sessionHotKeys = try SessionHotKeyController {
          [weak self] event, key in
          self?.receiveKeyboard(event, key: key)
        }
      } catch {
        panel.makeKeyAndOrderFront(nil)
        panel.makeFirstResponder(root)
      }
    }

    private func receiveKeyboard(
      _ event: OverlayKeyboardEvent,
      key: OverlayKeyboardKey
    ) {
      guard !closed else { return }
      if let control = keyboardControls.handle(
        event,
        key: key,
        phase: presentation.phase
      ) {
        onControl?(control)
      }
    }

    private func close() {
      guard !closed else { return }
      closed = true
      sessionHotKeys = nil
      timer?.invalidate()
      timer = nil
      if let pending = pendingKeyboardRelease {
        pending.completion(false)
      }
      pendingKeyboardRelease = nil
      panel.orderOut(nil)
      panel.close()
      onClose?()
    }
  }

#endif
