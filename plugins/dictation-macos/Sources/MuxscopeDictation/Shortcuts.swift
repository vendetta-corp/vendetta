#if os(macOS)
  import AppKit
  import Carbon.HIToolbox
  import Darwin
  import Foundation
  import MuxscopeDictationCore

  private let shortcutsHotKeySignature: OSType = 0x4D58_5343  // "MXSC"

  /// `muxscope-shortcuts`'s keys in, the keys pressed out, reconnecting while
  /// the worker is away. Messages arrive on the main queue.
  final class ShortcutsConnection {
    var onMessage: ((ShortcutsMessage) -> Void)?
    var onDisconnect: (() -> Void)?

    private let path: String
    private let reader = DispatchQueue(label: "dev.gngeorgiev.muxscope.shortcuts.reader")
    private let writer = DispatchQueue(label: "dev.gngeorgiev.muxscope.shortcuts.writer")
    private let lock = NSLock()
    private var descriptor: Int32 = -1

    init(path: String) {
      self.path = path
    }

    func start() {
      reader.async { [weak self] in self?.run() }
    }

    func send(_ press: ShortcutsPress) {
      guard let line = try? press.line() else { return }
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
          guard let message = try? ShortcutsMessage.decode(line: Data(line)) else { continue }
          DispatchQueue.main.async { [weak self] in self?.onMessage?(message) }
        }
        // A line this long is not muxscope-shortcuts's.
        if buffer.count > 1024 * 1024 { return }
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

  private func shortcutsHotKeyHandler(
    _ nextHandler: EventHandlerCallRef?,
    _ event: EventRef?,
    _ userData: UnsafeMutableRawPointer?
  ) -> OSStatus {
    guard let event, let userData,
      let identifier = dictationEventHotKeyIdentifier(event),
      identifier.signature == shortcutsHotKeySignature,
      GetEventKind(event) == UInt32(kEventHotKeyPressed)
    else {
      return OSStatus(eventNotHandledErr)
    }
    Unmanaged<ShortcutsController>
      .fromOpaque(userData)
      .takeUnretainedValue()
      .pressed(Int(identifier.id))
    return noErr
  }

  /// The keys `muxscope-shortcuts` gives the actions of Muxscope and its
  /// plugins, held as global hotkeys while it serves them. A press tells it
  /// the key and the app in front; it runs the action.
  @MainActor
  final class ShortcutsController {
    private let connection: ShortcutsConnection
    private let frontmost: () -> pid_t?
    private var eventHandler: EventHandlerRef?
    private var hotKeys: [EventHotKeyRef] = []

    init(frontmost: @escaping () -> pid_t?) {
      self.frontmost = frontmost
      connection = ShortcutsConnection(
        path: ShortcutsSocket.path(
          environment: ProcessInfo.processInfo.environment,
          home: NSHomeDirectory()
        )
      )
      let eventTypes = [
        EventTypeSpec(
          eventClass: OSType(kEventClassKeyboard),
          eventKind: UInt32(kEventHotKeyPressed)
        )
      ]
      let status = eventTypes.withUnsafeBufferPointer { events in
        InstallEventHandler(
          GetApplicationEventTarget(),
          shortcutsHotKeyHandler,
          events.count,
          events.baseAddress,
          Unmanaged.passUnretained(self).toOpaque(),
          &eventHandler
        )
      }
      if status != noErr {
        NSLog("Muxscope could not listen for its shortcuts (\(status))")
      }
      connection.onMessage = { [weak self] message in self?.receive(message) }
      // The keys go with the plugin that serves them.
      connection.onDisconnect = { [weak self] in self?.hold([]) }
      connection.start()
    }

    deinit {
      for hotKey in hotKeys {
        UnregisterEventHotKey(hotKey)
      }
      if let eventHandler {
        RemoveEventHandler(eventHandler)
      }
    }

    private func receive(_ message: ShortcutsMessage) {
      switch message {
      case .keys(let keys):
        hold(keys)
      case .activate(let pids):
        for pid in pids {
          if let application = NSRunningApplication(processIdentifier: pid) {
            _ = application.activate(options: [.activateAllWindows])
            break
          }
        }
      }
    }

    /// Exactly `keys`, each by its number; one macOS will not give, as another
    /// app's, is left out.
    private func hold(_ keys: [ShortcutsKey]) {
      for hotKey in hotKeys {
        UnregisterEventHotKey(hotKey)
      }
      hotKeys.removeAll()
      for key in keys {
        guard let chord = key.chord, let id = UInt32(exactly: key.id) else {
          NSLog("Muxscope has no macOS key \(key.key) for \(key.description)")
          continue
        }
        var hotKey: EventHotKeyRef?
        let status = RegisterEventHotKey(
          chord.keyCode,
          GlobalHotKeyController.carbonModifiers(chord.modifiers),
          EventHotKeyID(signature: shortcutsHotKeySignature, id: id),
          GetApplicationEventTarget(),
          0,
          &hotKey
        )
        if status == noErr, let hotKey {
          hotKeys.append(hotKey)
        } else {
          NSLog("Muxscope could not take \(key.key) for \(key.description) (\(status))")
        }
      }
    }

    nonisolated func pressed(_ id: Int) {
      MainActor.assumeIsolated {
        guard let pid = frontmost() else { return }
        connection.send(ShortcutsPress(id: id, pid: pid))
      }
    }
  }
#endif
