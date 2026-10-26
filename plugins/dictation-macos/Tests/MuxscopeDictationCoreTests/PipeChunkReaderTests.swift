import Foundation
import XCTest

@testable import MuxscopeDictationCore

final class PipeChunkReaderTests: XCTestCase {
  func testShortChunkReturnsBeforeTheWriterCloses() throws {
    let pipe = Pipe()
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sh")
    process.arguments = ["-c", "printf frame; sleep 1"]
    process.standardOutput = pipe
    process.standardError = FileHandle.nullDevice
    try process.run()
    defer {
      if process.isRunning {
        process.terminate()
      }
    }

    let started = Date()
    let data = try readPipeChunk(
      from: pipe.fileHandleForReading,
      maximumBytes: 64 * 1024
    )

    XCTAssertEqual(String(decoding: data, as: UTF8.self), "frame")
    XCTAssertLessThan(Date().timeIntervalSince(started), 0.5)
    XCTAssertTrue(process.isRunning)
  }
}
