#if os(macOS)
  import Foundation
  import MuxscopeDictationCore

  @MainActor
  final class RustSessionProcess {
    enum ProcessError: Error, LocalizedError {
      case alreadyStarted
      case invalidOutput
      case outputTooLarge
      case inputClosed
      case outputReadFailed

      var errorDescription: String? {
        switch self {
        case .alreadyStarted:
          return "the dictation session was already started"
        case .invalidOutput:
          return "the dictation session returned invalid output"
        case .outputTooLarge:
          return "the dictation session returned an unexpectedly large frame"
        case .inputClosed:
          return "the dictation session closed its input pipe"
        case .outputReadFailed:
          return "the dictation session’s output pipe could not be read"
        }
      }
    }

    private static let maximumOutputFrameBytes = 4 * 1024 * 1024
    private static let maximumErrorBytes = 4 * 1024

    private let executableURL: URL
    private let sessionConfigURL: URL
    private let process = Process()
    private let input = Pipe()
    private let output = Pipe()
    private let errors = Pipe()
    private let readerQueue = DispatchQueue(
      label: "dev.gngeorgiev.muxscope.dictation.session-output"
    )
    private let errorQueue = DispatchQueue(
      label: "dev.gngeorgiev.muxscope.dictation.session-errors"
    )
    private var outputBuffer = Data()
    private var errorTail = Data()
    private var started = false
    private var ended = false
    private var failureReported = false
    private var inputClosed = false
    private var outputClosed = false
    private var errorsClosed = false
    private var terminationStatus: Int32?

    var onOutput: ((SessionOutput) -> Void)?
    var onExit: ((Int32) -> Void)?
    var onFailure: ((Error) -> Void)?

    /// Why the session stopped, as it last reported on stderr.
    var errorSummary: String? {
      sessionErrorSummary(errorTail)
    }

    init(executableURL: URL, sessionConfigURL: URL) {
      self.executableURL = executableURL
      self.sessionConfigURL = sessionConfigURL
    }

    func start() throws {
      guard !started else {
        throw ProcessError.alreadyStarted
      }
      started = true
      process.executableURL = executableURL
      process.arguments = SessionLaunch.arguments(sessionConfig: sessionConfigURL)
      process.standardInput = input
      process.standardOutput = output
      process.standardError = errors

      process.terminationHandler = { [weak self] process in
        Task { @MainActor [weak self] in
          self?.recordTermination(status: process.terminationStatus)
        }
      }
      try process.run()
      startOutputReader()
      startErrorReader()
    }

    func send(control: SessionControl) throws {
      try write(SessionControlInput(control: control))
    }

    func respond(
      id: UInt64,
      ok: Bool,
      outcome: BridgeDeliveryOutcome? = nil,
      error: String? = nil
    ) throws {
      try write(
        PlatformResponseInput(
          id: id,
          ok: ok,
          outcome: outcome,
          error: error
        )
      )
    }

    func terminate() {
      guard started, !ended else { return }
      closeInput()
      if process.isRunning {
        process.terminate()
      }
    }

    private func write(_ value: some Encodable) throws {
      guard started, process.isRunning, !inputClosed else {
        throw ProcessError.inputClosed
      }
      var data = try JSONEncoder().encode(value)
      data.append(0x0A)
      do {
        try input.fileHandleForWriting.write(contentsOf: data)
      } catch {
        throw ProcessError.inputClosed
      }
    }

    private func consume(_ data: Data) {
      guard !ended else { return }
      if data.isEmpty {
        return
      }
      outputBuffer.append(data)
      if outputBuffer.count > Self.maximumOutputFrameBytes,
        !outputBuffer.contains(0x0A)
      {
        fail(ProcessError.outputTooLarge)
        return
      }
      while let newline = outputBuffer.firstIndex(of: 0x0A) {
        let frame = outputBuffer[..<newline]
        outputBuffer.removeSubrange(...newline)
        guard frame.count <= Self.maximumOutputFrameBytes else {
          fail(ProcessError.outputTooLarge)
          return
        }
        do {
          let output = try JSONDecoder().decode(
            SessionOutput.self,
            from: Data(frame)
          )
          if case .finished = output {
            closeInput()
          }
          onOutput?(output)
        } catch {
          fail(ProcessError.invalidOutput)
          return
        }
      }
    }

    private func consumeErrors(_ data: Data) {
      errorTail.append(data)
      if errorTail.count > Self.maximumErrorBytes {
        errorTail = Data(errorTail.suffix(Self.maximumErrorBytes))
      }
    }

    private func fail(_ error: Error) {
      if !failureReported {
        failureReported = true
        onFailure?(error)
      }
      terminate()
    }

    private func startOutputReader() {
      let handle = output.fileHandleForReading
      readerQueue.async { [weak self] in
        do {
          while true {
            let data = try readPipeChunk(
              from: handle,
              maximumBytes: 64 * 1024
            )
            if data.isEmpty {
              break
            }
            DispatchQueue.main.async { [weak self] in
              self?.consume(data)
            }
          }
          DispatchQueue.main.async { [weak self] in
            self?.recordOutputClosed(error: nil)
          }
        } catch {
          DispatchQueue.main.async { [weak self] in
            self?.recordOutputClosed(error: error)
          }
        }
      }
    }

    private func startErrorReader() {
      let handle = errors.fileHandleForReading
      errorQueue.async { [weak self] in
        while let data = try? readPipeChunk(
          from: handle,
          maximumBytes: 4 * 1024
        ),
          !data.isEmpty
        {
          DispatchQueue.main.async { [weak self] in
            self?.consumeErrors(data)
          }
        }
        DispatchQueue.main.async { [weak self] in
          self?.recordErrorsClosed()
        }
      }
    }

    private func recordOutputClosed(error: Error?) {
      guard !ended, !outputClosed else { return }
      outputClosed = true
      if error != nil {
        fail(ProcessError.outputReadFailed)
      }
      finishIfReady()
    }

    private func recordErrorsClosed() {
      guard !ended, !errorsClosed else { return }
      errorsClosed = true
      finishIfReady()
    }

    private func recordTermination(status: Int32) {
      guard !ended else { return }
      terminationStatus = status
      finishIfReady()
    }

    private func closeInput() {
      guard !inputClosed else { return }
      inputClosed = true
      try? input.fileHandleForWriting.close()
    }

    private func finishIfReady() {
      guard !ended, outputClosed, errorsClosed, let terminationStatus else { return }
      if !outputBuffer.isEmpty {
        fail(ProcessError.invalidOutput)
        outputBuffer.removeAll(keepingCapacity: false)
      }
      ended = true
      closeInput()
      onExit?(terminationStatus)
    }
  }
#endif
