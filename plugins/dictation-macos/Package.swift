// swift-tools-version: 5.10

import PackageDescription

let package = Package(
  name: "MuxscopeDictation",
  platforms: [
    .macOS(.v13)
  ],
  products: [
    .library(
      name: "MuxscopeDictationCore",
      targets: ["MuxscopeDictationCore"]
    ),
    .executable(
      name: "muxscope-dictation-macos",
      targets: ["MuxscopeDictation"]
    ),
  ],
  targets: [
    .target(
      name: "MuxscopeDictationCore"
    ),
    .executableTarget(
      name: "MuxscopeDictation",
      dependencies: ["MuxscopeDictationCore"]
    ),
    .testTarget(
      name: "MuxscopeDictationCoreTests",
      dependencies: ["MuxscopeDictationCore"]
    ),
  ]
)
