import Foundation
import XCTest

@testable import MuxscopeDictationCore

final class ConfigurationTests: XCTestCase {
  func testExplicitMissingConfigurationFailsClosed() throws {
    let directory = try temporaryDirectory()
    XCTAssertThrowsError(
      try MacClientConfig.load(
        from: directory.appendingPathComponent("missing.json")
      )
    ) { error in
      XCTAssertEqual(error as? ConfigurationError, .notFound)
    }
  }

  func testDefaultValuesAndPartialSectionsDecode() throws {
    let config = try decodeConfig(
      """
      {
        "hotkey": { "mode": "hold" },
        "delivery": { "allow_multiline_paste": true }
      }
      """
    )

    XCTAssertEqual(config.hotkey.mode, .hold)
    XCTAssertEqual(config.hotkey.key, "d")
    XCTAssertNil(config.hotkey.keyCode)
    XCTAssertEqual(config.hotkey.resolvedKeyCode, 2)
    XCTAssertEqual(config.hotkey.modifiers, [.command, .option])
    XCTAssertTrue(config.delivery.allowMultilinePaste)
    XCTAssertTrue(config.delivery.requireSameWindow)
    XCTAssertEqual(config.appearance.scale, 1)
    XCTAssertNil(config.sessionConfigFile)
    XCTAssertEqual(
      config.sessionConfigFileURL,
      MacClientConfig.defaultSessionConfigFileURL()
    )
  }

  func testDefaultFilesShareTheMuxscopeDirectory() {
    let app = MacClientConfig.defaultFileURL()
    let session = MacClientConfig.defaultSessionConfigFileURL()

    XCTAssertEqual(app.lastPathComponent, "dictation-macos.json")
    XCTAssertEqual(session.lastPathComponent, "dictation.toml")
    XCTAssertEqual(app.deletingLastPathComponent().lastPathComponent, "Muxscope")
    XCTAssertEqual(
      app.deletingLastPathComponent(),
      session.deletingLastPathComponent()
    )
    XCTAssertEqual(
      app.deletingLastPathComponent(),
      MacClientConfig.defaultDirectoryURL()
    )
  }

  func testSessionConfigFileOverridesTheDefault() throws {
    let absolute = try decodeConfig(
      #"{"session_config_file":"/etc/muxscope/dictation.toml"}"#
    )
    XCTAssertEqual(absolute.sessionConfigFile, "/etc/muxscope/dictation.toml")
    XCTAssertEqual(absolute.sessionConfigFileURL.path, "/etc/muxscope/dictation.toml")

    let home = try decodeConfig(
      #"{"session_config_file":"~/dictation/work.toml"}"#
    )
    XCTAssertEqual(
      home.sessionConfigFileURL,
      FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("dictation/work.toml")
    )
  }

  func testUnknownKeysAndUnsafeValuesAreRejected() throws {
    XCTAssertThrowsError(try decodeConfig(#"{"notifications":{"enabled":true}}"#)) { error in
      XCTAssertEqual(
        error as? ConfigurationError,
        .unknownKey(section: "root", key: "notifications")
      )
    }
    XCTAssertThrowsError(
      try decodeConfig(#"{"daemon":{"runtime_file":"/tmp/daemon.json"}}"#)
    ) { error in
      XCTAssertEqual(
        error as? ConfigurationError,
        .unknownKey(section: "root", key: "daemon")
      )
    }
    XCTAssertThrowsError(
      try decodeConfig(#"{"hotkey":{"key":"d","shortcut":"x"}}"#)
    ) { error in
      XCTAssertEqual(
        error as? ConfigurationError,
        .unknownKey(section: "hotkey", key: "shortcut")
      )
    }
    XCTAssertThrowsError(try decodeConfig(#"{"hotkey":{"key":"not-a-key"}}"#))
    XCTAssertThrowsError(try decodeConfig(#"{"hotkey":{"key_code":128}}"#))
    XCTAssertThrowsError(
      try decodeConfig(#"{"hotkey":{"key":"d","key_code":2}}"#)
    )
    XCTAssertThrowsError(try decodeConfig(#"{"hotkey":{"modifiers":[]}}"#))
    XCTAssertThrowsError(try decodeConfig(#"{"delivery":{"paste_delay_ms":1001}}"#))
    XCTAssertThrowsError(try decodeConfig(#"{"appearance":{"scale":0.5}}"#))
    XCTAssertThrowsError(try decodeConfig(#"{"session_config_file":""}"#))
    XCTAssertThrowsError(
      try decodeConfig(#"{"session_config_file":"/tmp/a\nb.toml"}"#)
    )
    XCTAssertThrowsError(try decodeConfig(#"{"session_config_file":7}"#)) { error in
      XCTAssertEqual(error as? ConfigurationError, .invalidJSON)
    }
  }

  func testReadableKeyIsNormalizedAndLegacyKeyCodeStillWorks() throws {
    let readable = try decodeConfig(
      #"{"hotkey":{"key":" Space ","modifiers":["control"]}}"#
    )
    XCTAssertEqual(readable.hotkey.key, "space")
    XCTAssertNil(readable.hotkey.keyCode)
    XCTAssertEqual(readable.hotkey.resolvedKeyCode, 49)

    let legacy = try decodeConfig(
      #"{"hotkey":{"key_code":49,"modifiers":["control"]}}"#
    )
    XCTAssertNil(legacy.hotkey.key)
    XCTAssertEqual(legacy.hotkey.keyCode, 49)
    XCTAssertEqual(legacy.hotkey.resolvedKeyCode, 49)
  }

  func testHighFunctionKeyMayBeRegisteredWithoutModifiers() throws {
    let config = try decodeConfig(
      #"{"hotkey":{"key":"F20","modifiers":[]}}"#
    )

    XCTAssertEqual(config.hotkey.key, "f20")
    XCTAssertEqual(config.hotkey.resolvedKeyCode, 90)
    XCTAssertEqual(config.hotkey.modifiers, [])
  }

  func testShippedExampleIsTheDefaultConfiguration() throws {
    let example = URL(fileURLWithPath: #filePath)
      .deletingLastPathComponent()
      .deletingLastPathComponent()
      .deletingLastPathComponent()
      .appendingPathComponent("examples/dictation-macos.json")

    XCTAssertEqual(try MacClientConfig.load(from: example), try MacClientConfig().validated())
  }

  func testDefaultConfigurationEncodesReadableKey() throws {
    let data = try JSONEncoder().encode(MacClientConfig())
    let object = try XCTUnwrap(
      JSONSerialization.jsonObject(with: data) as? [String: Any]
    )
    let hotkey = try XCTUnwrap(object["hotkey"] as? [String: Any])

    XCTAssertEqual(hotkey["key"] as? String, "d")
    XCTAssertNil(hotkey["key_code"])
  }

  func testSymlinkAndOversizedConfigurationAreRejected() throws {
    let directory = try temporaryDirectory()
    let target = directory.appendingPathComponent("target.json")
    let link = directory.appendingPathComponent("link.json")
    try Data("{}".utf8).write(to: target)
    try FileManager.default.createSymbolicLink(at: link, withDestinationURL: target)

    XCTAssertThrowsError(try MacClientConfig.load(from: link)) { error in
      XCTAssertEqual(error as? ConfigurationError, .notRegularFile)
    }

    let oversized = directory.appendingPathComponent("oversized.json")
    try Data(repeating: 0x20, count: MacClientConfig.maximumBytes + 1).write(to: oversized)
    XCTAssertThrowsError(try MacClientConfig.load(from: oversized)) { error in
      XCTAssertEqual(error as? ConfigurationError, .tooLarge)
    }
  }

  private func decodeConfig(_ json: String) throws -> MacClientConfig {
    let directory = try temporaryDirectory()
    let file = directory.appendingPathComponent("dictation-macos.json")
    try Data(json.utf8).write(to: file)
    return try MacClientConfig.load(from: file)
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
