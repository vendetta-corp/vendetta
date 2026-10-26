import Foundation
import XCTest

@testable import MuxscopeDictationCore

final class DiagnosticsTests: XCTestCase {
  func testSessionConfigStateDistinguishesMissingDirectoryAndReadable() throws {
    let directory = try temporaryDirectory()
    let file = directory.appendingPathComponent("dictation.toml")

    XCTAssertEqual(SessionConfigState.check(file), .missing)
    XCTAssertEqual(SessionConfigState.check(directory), .notRegularFile)

    try Data("[transcription]\n".utf8).write(to: file)
    XCTAssertEqual(SessionConfigState.check(file), .readable)
    XCTAssertNil(SessionConfigState.readable.problem(at: file))
  }

  func testUnreadableSessionConfigIsReported() throws {
    let directory = try temporaryDirectory()
    let file = directory.appendingPathComponent("dictation.toml")
    try Data("[transcription]\n".utf8).write(to: file)
    try FileManager.default.setAttributes(
      [.posixPermissions: 0o000],
      ofItemAtPath: file.path
    )
    try XCTSkipIf(
      FileManager.default.isReadableFile(atPath: file.path),
      "the current user can read files without permission"
    )

    XCTAssertEqual(SessionConfigState.check(file), .unreadable)
  }

  func testOverlayProblemNamesOnlyTheFile() {
    let file = URL(
      fileURLWithPath: "/Users/someone/Library/Application Support/Muxscope/dictation.toml"
    )

    XCTAssertEqual(
      SessionConfigState.missing.problem(at: file),
      "dictation.toml is missing; see Diagnostics…"
    )
    XCTAssertEqual(
      SessionConfigState.unreadable.problem(at: file),
      "dictation.toml is not readable; see Diagnostics…"
    )
  }

  func testReportIsReadyOnlyWithConfigAndBothPermissions() {
    let file = URL(fileURLWithPath: "/tmp/Muxscope/dictation.toml")
    let ready = DiagnosticsReport(
      sessionConfigURL: file,
      sessionConfig: .readable,
      microphone: .authorized,
      accessibilityTrusted: true
    )
    XCTAssertTrue(ready.ready)
    XCTAssertEqual(ready.title, "Muxscope Dictation is ready")
    XCTAssertEqual(
      ready.message,
      """
      Session config: readable
      /tmp/Muxscope/dictation.toml
      Microphone: allowed
      Accessibility: allowed
      """
    )

    let blocked = DiagnosticsReport(
      sessionConfigURL: file,
      sessionConfig: .missing,
      microphone: .denied,
      accessibilityTrusted: false,
      lastError: "Invalid [transcription]"
    )
    XCTAssertFalse(blocked.ready)
    XCTAssertEqual(blocked.title, "Muxscope Dictation needs attention")
    XCTAssertEqual(
      blocked.message,
      """
      Session config: missing; add a [transcription] table
      /tmp/Muxscope/dictation.toml
      Microphone: denied
      Accessibility: not allowed

      Last error: Invalid [transcription]
      """
    )

    for (config, microphone, accessibility) in [
      (SessionConfigState.unreadable, MicrophoneAuthorizationState.authorized, true),
      (.readable, .notDetermined, true),
      (.readable, .restricted, true),
      (.readable, .authorized, false),
    ] {
      XCTAssertFalse(
        DiagnosticsReport(
          sessionConfigURL: file,
          sessionConfig: config,
          microphone: microphone,
          accessibilityTrusted: accessibility
        ).ready
      )
    }
  }

  func testErrorSummaryKeepsTheHelpersFinalReportOnOneLine() {
    XCTAssertEqual(
      sessionErrorSummary(
        Data(
          """
          warning: ignored
          muxscope-dictation: Parse /tmp/dictation.toml: TOML parse error at line 2, column 1
            |
          2 | provider = "nope"
            | ^
          unknown variant `nope`

          """.utf8
        )
      ),
      #"Parse /tmp/dictation.toml: TOML parse error at line 2, column 1 | 2 | provider = "nope" | ^ unknown variant `nope`"#
    )
    XCTAssertEqual(
      sessionErrorSummary(Data("thread panicked\u{1B}[0m\n".utf8)),
      "thread panicked [0m"
    )
    XCTAssertNil(sessionErrorSummary(Data(" \n\t".utf8)))
    XCTAssertNil(sessionErrorSummary(Data()))

    let long = sessionErrorSummary(
      Data("muxscope-dictation: \(String(repeating: "x", count: 400))".utf8),
      maximumCharacters: 20
    )
    XCTAssertEqual(long?.count, 20)
    XCTAssertEqual(long?.last, "…")
  }

  private func temporaryDirectory() throws -> URL {
    let directory = FileManager.default.temporaryDirectory
      .appendingPathComponent(UUID().uuidString, isDirectory: true)
    try FileManager.default.createDirectory(
      at: directory,
      withIntermediateDirectories: true
    )
    addTeardownBlock {
      try? FileManager.default.removeItem(at: directory)
    }
    return directory
  }
}
