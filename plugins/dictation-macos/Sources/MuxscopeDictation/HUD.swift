#if os(macOS)
  import AppKit
  import Darwin
  import Foundation
  import MuxscopeDictationCore
  import SwiftUI

  /// `muxscope-hud`'s lines in, the app's answers out, reconnecting while the
  /// worker is away. Messages arrive on the main queue.
  final class HUDConnection {
    var onMessage: ((HUDMessage) -> Void)?
    var onDisconnect: (() -> Void)?

    private let path: String
    private let reader = DispatchQueue(label: "dev.gngeorgiev.muxscope.hud.reader")
    private let writer = DispatchQueue(label: "dev.gngeorgiev.muxscope.hud.writer")
    private let lock = NSLock()
    private var descriptor: Int32 = -1

    init(path: String) {
      self.path = path
    }

    func start() {
      reader.async { [weak self] in self?.run() }
    }

    func send(_ input: HUDInput) {
      guard let line = try? input.line() else { return }
      writer.async { [weak self] in
        guard let self else { return }
        self.lock.lock()
        let fd = self.descriptor
        self.lock.unlock()
        guard fd >= 0 else { return }
        line.withUnsafeBytes { bytes in
          var offset = 0
          while offset < bytes.count {
            let written = Darwin.write(fd, bytes.baseAddress! + offset, bytes.count - offset)
            if written <= 0 { return }
            offset += written
          }
        }
      }
    }

    private func run() {
      while true {
        guard let fd = open() else {
          Thread.sleep(forTimeInterval: 2)
          continue
        }
        lock.lock()
        descriptor = fd
        lock.unlock()
        read(fd)
        lock.lock()
        descriptor = -1
        lock.unlock()
        close(fd)
        DispatchQueue.main.async { [weak self] in self?.onDisconnect?() }
        Thread.sleep(forTimeInterval: 1)
      }
    }

    private func read(_ fd: Int32) {
      var buffer = Data()
      var chunk = [UInt8](repeating: 0, count: 16_384)
      while true {
        let count = Darwin.read(fd, &chunk, chunk.count)
        guard count > 0 else { return }
        buffer.append(contentsOf: chunk[0..<count])
        while let end = buffer.firstIndex(of: 0x0a) {
          let line = buffer[buffer.startIndex..<end]
          buffer = Data(buffer[buffer.index(after: end)...])
          guard let message = try? HUDMessage.decode(line: Data(line)) else { continue }
          DispatchQueue.main.async { [weak self] in self?.onMessage?(message) }
        }
        // A line this long is not muxscope-hud's.
        if buffer.count > 4 * 1024 * 1024 { return }
      }
    }

    private func open() -> Int32? {
      let fd = socket(AF_UNIX, SOCK_STREAM, 0)
      guard fd >= 0 else { return nil }
      var quiet: Int32 = 1
      setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &quiet, socklen_t(MemoryLayout<Int32>.size))
      var address = sockaddr_un()
      address.sun_family = sa_family_t(AF_UNIX)
      let bytes = Array(path.utf8)
      guard bytes.count < MemoryLayout.size(ofValue: address.sun_path) else {
        close(fd)
        return nil
      }
      withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: bytes) }
      let connected = withUnsafePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
          connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
        }
      }
      guard connected == 0 else {
        close(fd)
        return nil
      }
      return fd
    }
  }

  /// One card, on a panel of its own over every window, that never takes
  /// the keyboard.
  private final class HUDPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
  }

  /// A card's view, telling when the pointer enters or leaves it, even while
  /// another app is active.
  final class HUDHostingView: NSHostingView<HUDCardView> {
    var onHover: ((Bool) -> Void)?
    private var area: NSTrackingArea?

    override func updateTrackingAreas() {
      super.updateTrackingAreas()
      if let area {
        removeTrackingArea(area)
      }
      let area = NSTrackingArea(
        rect: bounds,
        options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
        owner: self,
        userInfo: nil
      )
      addTrackingArea(area)
      self.area = area
    }

    override func mouseEntered(with event: NSEvent) {
      super.mouseEntered(with: event)
      onHover?(true)
    }

    override func mouseExited(with event: NSEvent) {
      super.mouseExited(with: event)
      onHover?(false)
    }
  }

  final class HUDCardModel: ObservableObject {
    @Published var card: HUDCard
    @Published var settings: HUDSettings
    /// Over a card that opens on hover, or just left it.
    @Published var hovering = false

    init(card: HUDCard, settings: HUDSettings) {
      self.card = card
      self.settings = settings
    }
  }

  /// The HUD's cards, as `muxscope-hud` serves them: one column in the
  /// settings' order with the dictation's card in its slot, in the top-right
  /// corner or where any header dragged it.
  final class HUDController {
    private let connection: HUDConnection
    private(set) var settings: HUDSettings?
    private var cards: [HUDCard] = []
    private var panels: [String: (panel: HUDPanel, model: HUDCardModel, hosting: HUDHostingView)] = [:]
    /// A card the pointer left, until it closes.
    private var leaving: [String: UUID] = [:]
    /// Where the column was dragged to; the corner when `nil`.
    private var column: HUDPosition?
    /// Where the column is now, and where a drag under way started.
    private var shown = HUDPosition(right: HUDLayout.edge, top: HUDLayout.edge)
    private var dragging: (mouse: NSPoint, column: HUDPosition)?
    /// The dictation's size while it shows, and its card's top-right corner.
    private var dictation: CGSize?
    private var dictationCorner: NSPoint?
    /// Moves the dictation's card when the column moves.
    var onDictationMove: ((NSPoint) -> Void)?
    private var screens: NSObjectProtocol?

    init() {
      connection = HUDConnection(
        path: HUDSocket.path(
          environment: ProcessInfo.processInfo.environment,
          home: NSHomeDirectory()
        )
      )
      connection.onMessage = { [weak self] message in self?.receive(message) }
      connection.onDisconnect = { [weak self] in self?.disconnected() }
      screens = NotificationCenter.default.addObserver(
        forName: NSApplication.didChangeScreenParametersNotification,
        object: nil,
        queue: .main
      ) { [weak self] _ in self?.layout() }
      connection.start()
    }

    /// Make room in the dictation's slot for its card, `height` points tall;
    /// the top-right corner it goes to, while the HUD runs.
    func reserve(height: CGFloat) -> NSPoint? {
      guard let settings else { return nil }
      dictation = CGSize(width: CGFloat(settings.widthPx), height: height)
      layout()
      return dictationCorner
    }

    func release() {
      dictation = nil
      dictationCorner = nil
      onDictationMove = nil
      layout()
    }

    private func receive(_ message: HUDMessage) {
      switch message {
      case .settings(let settings):
        self.settings = settings
        for entry in panels.values {
          entry.model.settings = settings
          entry.panel.level = level(settings)
        }
        layout()
      case .cards(let cards, let position):
        if dragging == nil {
          column = position
        }
        update(cards)
      case .activate(let pids):
        for pid in pids {
          if let application = NSRunningApplication(processIdentifier: pid) {
            _ = application.activate(options: [.activateAllWindows])
            break
          }
        }
      }
    }

    private func disconnected() {
      settings = nil
      cards = []
      for entry in panels.values {
        entry.panel.orderOut(nil)
      }
      panels = [:]
    }

    private func level(_ settings: HUDSettings) -> NSWindow.Level {
      settings.layer == .overlay ? .statusBar : .floating
    }

    private func update(_ cards: [HUDCard]) {
      guard let settings else { return }
      self.cards = cards
      let ids = Set(cards.map(\.id))
      for (id, entry) in panels where !ids.contains(id) {
        entry.panel.orderOut(nil)
        panels[id] = nil
      }
      for card in cards {
        if let entry = panels[card.id] {
          entry.model.card = card
        } else {
          panels[card.id] = makePanel(card, settings: settings)
        }
      }
      layout()
    }

    private func makePanel(_ card: HUDCard, settings: HUDSettings)
      -> (panel: HUDPanel, model: HUDCardModel, hosting: HUDHostingView)
    {
      let model = HUDCardModel(card: card, settings: settings)
      let id = card.id
      let view = HUDCardView(
        model: model,
        send: { [weak self] input in self?.send(input, card: id) },
        drag: { [weak self] ended in self?.drag(ended: ended) }
      )
      let hosting = HUDHostingView(rootView: view)
      hosting.onHover = { [weak self] inside in self?.hover(id, inside: inside) }
      let panel = HUDPanel(
        contentRect: NSRect(origin: .zero, size: hosting.fittingSize),
        styleMask: [.borderless, .nonactivatingPanel],
        backing: .buffered,
        defer: false
      )
      panel.contentView = hosting
      panel.level = level(settings)
      panel.backgroundColor = .clear
      panel.isOpaque = false
      panel.hasShadow = true
      panel.hidesOnDeactivate = false
      panel.isFloatingPanel = true
      panel.isMovable = false
      panel.isReleasedWhenClosed = false
      panel.animationBehavior = .none
      panel.becomesKeyOnlyIfNeeded = true
      panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
      panel.orderFrontRegardless()
      return (panel, model, hosting)
    }

    /// Clicks, minimizing, and returning to the corner go to muxscope-hud,
    /// which keeps the cards' state; minimizing shows at once.
    private func send(_ input: HUDInput, card id: String) {
      if case .minimize(_, let minimized) = input, let entry = panels[id] {
        entry.model.card.minimized = minimized
        layout()
      }
      if case .place(nil) = input {
        column = nil
        layout()
      }
      connection.send(input)
    }

    /// A card that opens on hover shows its rows while the pointer is over
    /// it, and a moment after it leaves.
    private func hover(_ id: String, inside: Bool) {
      guard let entry = panels[id], entry.model.card.hover else { return }
      guard !inside else {
        leaving[id] = nil
        if !entry.model.hovering {
          entry.model.hovering = true
          layout()
        }
        return
      }
      let token = UUID()
      leaving[id] = token
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) { [weak self] in
        guard let self, self.leaving[id] == token, let entry = self.panels[id] else { return }
        self.leaving[id] = nil
        entry.model.hovering = false
        self.layout()
      }
    }

    /// Any header moves the whole column with the pointer; dropping it
    /// keeps the place.
    private func drag(ended: Bool) {
      let mouse = NSEvent.mouseLocation
      if dragging == nil {
        dragging = (mouse, shown)
      }
      guard let start = dragging else { return }
      // Points grow upward on macOS; the column's top grows downward.
      layout(
        column: HUDPosition(
          right: start.column.right - Int((mouse.x - start.mouse.x).rounded()),
          top: start.column.top + Int((start.mouse.y - mouse.y).rounded())
        )
      )
      guard ended else { return }
      dragging = nil
      column = shown
      connection.send(.place(position: shown))
    }

    /// The configured display, else the one with the pointer.
    private func screen() -> NSScreen? {
      if let name = settings?.monitor,
        let named = NSScreen.screens.first(where: { $0.localizedName == name })
      {
        return named
      }
      let mouse = NSEvent.mouseLocation
      return NSScreen.screens.first(where: { $0.frame.contains(mouse) }) ?? NSScreen.main
    }

    /// Place every shown card, and the dictation's, in the column at its
    /// place, or at `dragged` while a drag moves it.
    private func layout(column dragged: HUDPosition? = nil) {
      guard let settings, let area = screen()?.visibleFrame else { return }
      var sizes: [String: (width: Int, height: Int)] = [:]
      for card in cards {
        guard let entry = panels[card.id] else { continue }
        let size = entry.hosting.fittingSize
        entry.panel.setContentSize(size)
        sizes[card.id] = (Int(size.width.rounded()), Int(size.height.rounded()))
      }
      if let dictation {
        sizes[HUDLayout.dictation] = (Int(dictation.width.rounded()), Int(dictation.height.rounded()))
      }
      let laid = HUDLayout.places(
        order: settings.order,
        sizes: sizes,
        saved: dragged ?? column,
        width: Int(area.width),
        height: Int(area.height)
      )
      shown = laid.column
      for (id, place) in laid.places {
        let corner = NSPoint(x: area.maxX - CGFloat(place.right), y: area.maxY - CGFloat(place.top))
        if id == HUDLayout.dictation {
          if dictationCorner != corner {
            dictationCorner = corner
            onDictationMove?(corner)
          }
          continue
        }
        guard let panel = panels[id]?.panel else { continue }
        let size = panel.frame.size
        panel.setFrameOrigin(NSPoint(x: corner.x - size.width, y: corner.y - size.height))
      }
    }
  }

  /// A card: a header that stays, and rows that minimizing hides. The rows'
  /// text is literal, never markup.
  struct HUDCardView: View {
    @ObservedObject var model: HUDCardModel
    let send: (HUDInput) -> Void
    let drag: (Bool) -> Void
    private let palette = OverlayPalette(
      increaseContrast: NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
    )

    private var font: Double { model.card.section.fontSize ?? model.settings.fontSize }
    /// Whether the cards open on hover, and whether this one shows only its
    /// header now.
    private var hovers: Bool { model.card.hover }
    private var folded: Bool { model.card.minimized && !(hovers && model.hovering) }

    var body: some View {
      let section = model.card.section
      VStack(alignment: .leading, spacing: 0) {
        header(section)
        if !folded {
          rows(section, count: section.rows.count, scrolls: true)
            .padding(.top, 8)
        } else if section.peek > 0 {
          // Its leading rows, such as fresh notifications, show while folded.
          rows(section, count: section.peek, scrolls: false)
            .padding(.top, 8)
        }
      }
      .padding(.vertical, 10)
      .padding(.horizontal, 12)
      .frame(
        width: folded && model.card.section.peek == 0 ? nil : CGFloat(model.settings.widthPx),
        alignment: .leading
      )
      .background(
        RoundedRectangle(cornerRadius: 14)
          .fill(Color(nsColor: palette.surface).opacity(model.settings.opacity))
      )
      .overlay(
        RoundedRectangle(cornerRadius: 14)
          .stroke(Color(nsColor: palette.outline), lineWidth: 1.5)
      )
      .padding(4)
      .fixedSize()
    }

    private func header(_ section: HUDSection) -> some View {
      HStack(spacing: 8) {
        if !section.icon.isEmpty {
          Text(verbatim: section.icon)
            .foregroundColor(Color(nsColor: palette.primary))
            .font(.system(size: font + 0.5))
        }
        Text(verbatim: section.title)
          .font(.system(size: font + 0.5, weight: .semibold))
          .foregroundColor(Color(nsColor: palette.onSurface))
          .lineLimit(1)
        Spacer(minLength: 8)
        spans(section.summary)
          .font(.system(size: font - 1))
          .lineLimit(1)
        Button(model.card.minimized ? "+" : "−") {
          send(.minimize(card: model.card.id, minimized: !model.card.minimized))
        }
        .buttonStyle(.plain)
        .font(.system(size: font + 0.5, weight: .semibold))
        .foregroundColor(Color(nsColor: palette.onSurfaceVariant))
        .help(
          hovers
            ? (model.card.minimized ? "Keep open" : "Close")
            : (model.card.minimized ? "Restore" : "Minimize")
        )
      }
      .contentShape(Rectangle())
      .gesture(
        DragGesture(minimumDistance: 4, coordinateSpace: .global)
          .onChanged { _ in drag(false) }
          .onEnded { _ in drag(true) }
      )
      .onTapGesture(count: 2) {
        send(.place(position: nil))
      }
    }

    /// The first `count` rows; with `scrolls`, the error, empty note, and
    /// footer too, and past about `visible` rows' height the rest scroll.
    @ViewBuilder
    private func rows(_ section: HUDSection, count: Int, scrolls: Bool) -> some View {
      let list = VStack(alignment: .leading, spacing: 2) {
        if !scrolls {
          EmptyView()
        } else if !section.error.isEmpty {
          Text(verbatim: section.error)
            .font(.system(size: font - 1))
            .foregroundColor(Color(nsColor: palette.error))
        } else if section.rows.isEmpty && !section.empty.isEmpty {
          Text(verbatim: section.empty)
            .font(.system(size: font - 1))
            .foregroundColor(Color(nsColor: palette.onSurfaceVariant))
        }
        ForEach(Array(section.rows.prefix(count).enumerated()), id: \.offset) { index, row in
          item(row, at: index, lines: section.lines)
        }
        if scrolls && !section.footer.isEmpty {
          spans(section.footer)
            .font(.system(size: font - 1))
        }
      }
      if scrolls && section.visible > 0 {
        // As tall as the rows, up to `visible` one-line rows with their
        // padding; taller, they scroll.
        HUDCapped(height: CGFloat(section.visible) * (font * 1.3 + 10)) {
          ViewThatFits(in: .vertical) {
            list
            ScrollView(.vertical) { list }
          }
        }
      } else {
        list
      }
    }

    /// A row's line, its note wrapped under it in up to `lines` lines (all
    /// when 0), and its timer's bar until the timer ends.
    private func item(_ row: HUDRow, at index: Int, lines: Int) -> some View {
      VStack(alignment: .leading, spacing: 4) {
        HStack(spacing: 6) {
          ForEach(Array(row.icons.enumerated()), id: \.offset) { _, icon in
            spans(.spans([icon]))
              .frame(minWidth: font * 1.3)
          }
          HStack(spacing: 4) {
            spans(row.text)
              .lineLimit(1)
              .truncationMode(.tail)
            // The tag stays whole; the text before it gives way.
            if !row.tag.isEmpty {
              spans(row.tag)
                .lineLimit(1)
                .fixedSize()
                .layoutPriority(1)
                .accessibilityLabel(tagLabel(row.tag))
            }
          }
          .frame(maxWidth: .infinity, alignment: .leading)
          if !row.detail.isEmpty {
            spans(row.detail)
              .font(.system(size: font - 1))
              .lineLimit(1)
              .truncationMode(.head)
          }
        }
        if !row.note.isEmpty {
          spans(row.note)
            .lineLimit(lines > 0 ? lines : nil)
            .truncationMode(.tail)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        if let timer = row.timer, timer.remaining(at: Date()) > 0 {
          HUDTimerBar(
            timer: timer,
            color: Color(nsColor: palette.primary),
            track: Color(nsColor: palette.primary).opacity(0.2)
          )
        }
      }
      .font(.system(size: font))
      .padding(.vertical, 4)
      .padding(.horizontal, 6)
      .contentShape(Rectangle())
      .help(row.tooltip)
      .onTapGesture {
        if row.clickable {
          send(.click(card: model.card.id, row: index))
        }
      }
    }

    /// A member tag reads as who manages the agent.
    private func tagLabel(_ tag: HUDText) -> String {
      let text = tag.spans.map(\.text).joined()
      if text.hasPrefix("↳ ") {
        return "Managed by " + text.dropFirst(2)
      }
      return text
    }

    private func spans(_ text: HUDText) -> Text {
      text.spans.reduce(Text(verbatim: "")) { joined, span in
        var part = Text(verbatim: span.text).foregroundColor(color(span.color))
        if span.bold { part = part.bold() }
        if span.italic { part = part.italic() }
        if span.code, #available(macOS 13.3, *) { part = part.monospaced() }
        return joined + part
      }
    }

    private func color(_ color: HUDColor?) -> Color {
      switch color {
      case .rgb(let red, let green, let blue)?:
        return Color(
          red: Double(red) / 255,
          green: Double(green) / 255,
          blue: Double(blue) / 255
        )
      case .primary?:
        return Color(nsColor: palette.primary)
      case .muted?:
        return Color(nsColor: palette.onSurfaceVariant)
      case .error?:
        return Color(nsColor: palette.error)
      case .text?, nil:
        return Color(nsColor: palette.onSurface)
      }
    }
  }

  /// Its view as tall as it asks, up to `height`, which it offers the view
  /// even inside `.fixedSize()`.
  private struct HUDCapped: Layout {
    let height: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
      guard let view = subviews.first else { return .zero }
      let size = view.sizeThatFits(ProposedViewSize(width: proposal.width, height: height))
      return CGSize(width: size.width, height: min(size.height, height))
    }

    func placeSubviews(
      in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
    ) {
      subviews.first?.place(
        at: bounds.origin,
        proposal: ProposedViewSize(width: bounds.width, height: height)
      )
    }
  }

  /// A thin bar that runs down from full to empty as a row's timer does,
  /// and draws nothing once it ends; its height never changes.
  private struct HUDTimerBar: View {
    let timer: HUDTimer
    let color: Color
    let track: Color

    var body: some View {
      TimelineView(HUDCountdown(end: timer.end)) { context in
        let left = timer.remaining(at: context.date)
        GeometryReader { geometry in
          if left > 0 {
            ZStack(alignment: .leading) {
              Capsule().fill(track)
              Capsule().fill(color).frame(width: geometry.size.width * CGFloat(left))
            }
          }
        }
      }
      .frame(height: 3)
    }
  }

  /// A timer's frames until it ends, the last at its end.
  private struct HUDCountdown: TimelineSchedule {
    let end: Date

    func entries(from start: Date, mode: TimelineScheduleMode) -> UnfoldFirstSequence<Date> {
      let end = self.end
      return sequence(first: start) { date in date < end ? min(date + 1.0 / 30, end) : nil }
    }
  }

  extension HUDTimer {
    fileprivate var end: Date {
      Date(timeIntervalSince1970: TimeInterval(endMs) / 1000)
    }

    fileprivate func remaining(at date: Date) -> Double {
      remaining(at: Int64((date.timeIntervalSince1970 * 1000).rounded(.down)))
    }
  }
#endif
