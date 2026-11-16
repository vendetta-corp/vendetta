// swift-tools-version: 5.10

import PackageDescription

let package = Package(
  name: "VendettaDictation",
  platforms: [
    .macOS(.v13)
  ],
  products: [
    .library(
      name: "VendettaDictationCore",
      targets: ["VendettaDictationCore"]
    ),
    .executable(
      name: "vendetta-dictation-macos",
      targets: ["VendettaDictation"]
    ),
  ],
  targets: [
    .target(
      name: "VendettaDictationCore"
    ),
    .executableTarget(
      name: "VendettaDictation",
      dependencies: ["VendettaDictationCore"]
    ),
    .testTarget(
      name: "VendettaDictationCoreTests",
      dependencies: ["VendettaDictationCore"]
    ),
  ]
)
