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

  final class HUDCardModel: ObservableObject {
    @Published var card: HUDCard
    @Published var settings: HUDSettings

    init(card: HUDCard, settings: HUDSettings) {
      self.card = card
      self.settings = settings
    }
  }

  /// The HUD's cards, as `muxscope-hud` serves them: stacked down from the
  /// top-right corner, below the dictation while it shows, or where their
  /// headers were dragged to.
  final class HUDController {
    private let connection: HUDConnection
    private(set) var settings: HUDSettings?
    private var cards: [HUDCard] = []
    private var panels: [String: (panel: HUDPanel, model: HUDCardModel, hosting: NSHostingView<HUDCardView>)] = [:]
    private var dragging: (id: String, mouse: NSPoint, origin: NSPoint)?
    /// The dictation's height while it shows at the top.
    private var reserved: CGFloat = 0
    private var screens: NSObjectProtocol?

    init() {
      connection = HUDConnection(
        path: HUDSocket.path(
          environment: ProcessInfo.processInfo.environment,
          temporary: NSTemporaryDirectory()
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

    /// Make room at the top for a card `height` points tall, such as the
    /// dictation's; the top-right corner it goes to, while the HUD runs.
    func reserve(height: CGFloat) -> NSPoint? {
      guard settings != nil, let area = screen()?.visibleFrame else { return nil }
      reserved = height + CGFloat(HUDLayout.gap)
      layout()
      return NSPoint(x: area.maxX - CGFloat(HUDLayout.edge), y: area.maxY - CGFloat(HUDLayout.edge))
    }

    func release() {
      reserved = 0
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
      case .cards(let cards):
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
      -> (panel: HUDPanel, model: HUDCardModel, hosting: NSHostingView<HUDCardView>)
    {
      let model = HUDCardModel(card: card, settings: settings)
      let id = card.id
      let view = HUDCardView(
        model: model,
        send: { [weak self] input in self?.send(input, card: id) },
        drag: { [weak self] ended in self?.drag(id, ended: ended) }
      )
      let hosting = NSHostingView(rootView: view)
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

    /// Clicks, minimizing, and returning to the stack go to muxscope-hud,
    /// which keeps each card's state; minimizing shows at once.
    private func send(_ input: HUDInput, card id: String) {
      if case .minimize(_, let minimized) = input, let entry = panels[id] {
        entry.model.card.minimized = minimized
        layout()
      }
      if case .place(_, nil) = input, let index = cards.firstIndex(where: { $0.id == id }) {
        cards[index].position = nil
        panels[id]?.model.card.position = nil
        layout()
      }
      connection.send(input)
    }

    /// The header follows the pointer; dropping it keeps the place.
    private func drag(_ id: String, ended: Bool) {
      guard let entry = panels[id], let area = screen()?.visibleFrame else { return }
      let mouse = NSEvent.mouseLocation
      if dragging?.id != id {
        dragging = (id, mouse, entry.panel.frame.origin)
      }
      guard let start = dragging else { return }
      var frame = entry.panel.frame
      frame.origin = NSPoint(x: start.origin.x + mouse.x - start.mouse.x, y: start.origin.y + mouse.y - start.mouse.y)
      let position = HUDPosition(
        right: Int((area.maxX - frame.maxX).rounded()),
        top: Int((area.maxY - frame.maxY).rounded())
      ).within(width: Int(area.width), height: Int(area.height), size: (Int(frame.width), Int(frame.height)))
      frame.origin = NSPoint(
        x: area.maxX - CGFloat(position.right) - frame.width,
        y: area.maxY - CGFloat(position.top) - frame.height
      )
      entry.panel.setFrame(frame, display: true)
      guard ended else { return }
      dragging = nil
      if let index = cards.firstIndex(where: { $0.id == id }) {
        cards[index].position = position
      }
      entry.model.card.position = position
      connection.send(.place(card: id, position: position))
      layout()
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

    private func layout() {
      guard let area = screen()?.visibleFrame else { return }
      var order: [(id: String, size: (width: Int, height: Int), saved: HUDPosition?)] = []
      for card in cards {
        guard let entry = panels[card.id] else { continue }
        let size = entry.hosting.fittingSize
        entry.panel.setContentSize(size)
        order.append((card.id, (Int(size.width.rounded()), Int(size.height.rounded())), entry.model.card.position))
      }
      let places = HUDLayout.places(
        cards: order,
        width: Int(area.width),
        height: Int(area.height),
        reserved: Int(reserved.rounded())
      )
      for (id, place) in places where dragging?.id != id {
        guard let panel = panels[id]?.panel else { continue }
        let size = panel.frame.size
        panel.setFrameOrigin(
          NSPoint(
            x: area.maxX - CGFloat(place.right) - size.width,
            y: area.maxY - CGFloat(place.top) - size.height
          )
        )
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

    private var font: Double { model.settings.fontSize }

    var body: some View {
      let section = model.card.section
      VStack(alignment: .leading, spacing: 0) {
        header(section)
        if !model.card.minimized {
          rows(section)
            .padding(.top, 8)
        }
      }
      .padding(.vertical, 10)
      .padding(.horizontal, 12)
      .frame(width: model.card.minimized ? nil : CGFloat(model.settings.widthPx), alignment: .leading)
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
        .help(model.card.minimized ? "Restore" : "Minimize")
      }
      .contentShape(Rectangle())
      .gesture(
        DragGesture(minimumDistance: 4, coordinateSpace: .global)
          .onChanged { _ in drag(false) }
          .onEnded { _ in drag(true) }
      )
      .onTapGesture(count: 2) {
        send(.place(card: model.card.id, position: nil))
      }
    }

    @ViewBuilder
    private func rows(_ section: HUDSection) -> some View {
      VStack(alignment: .leading, spacing: 2) {
        if !section.error.isEmpty {
          Text(verbatim: section.error)
            .font(.system(size: font - 1))
            .foregroundColor(Color(nsColor: palette.error))
        } else if section.rows.isEmpty && !section.empty.isEmpty {
          Text(verbatim: section.empty)
            .font(.system(size: font - 1))
            .foregroundColor(Color(nsColor: palette.onSurfaceVariant))
        }
        ForEach(Array(section.rows.enumerated()), id: \.offset) { index, row in
          HStack(spacing: 6) {
            ForEach(Array(row.icons.enumerated()), id: \.offset) { _, icon in
              spans(.spans([icon]))
                .frame(minWidth: font * 1.3)
            }
            spans(row.text)
              .lineLimit(1)
              .truncationMode(.tail)
              .frame(maxWidth: .infinity, alignment: .leading)
            if !row.detail.isEmpty {
              spans(row.detail)
                .font(.system(size: font - 1))
                .lineLimit(1)
                .truncationMode(.head)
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
        if !section.footer.isEmpty {
          spans(section.footer)
            .font(.system(size: font - 1))
        }
      }
    }

    private func spans(_ text: HUDText) -> Text {
      text.spans.reduce(Text(verbatim: "")) { joined, span in
        joined + Text(verbatim: span.text).foregroundColor(color(span.color))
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
#endif
