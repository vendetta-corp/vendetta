// swift-tools-version:5.9
import PackageDescription

// The shared Rust kit (crates/kit), built by ios/scripts/kit.sh: an XCFramework
// on Apple platforms, a static library on Linux.
#if os(Linux)
let ffi: Target = .systemLibrary(name: "VendettaKitFFI", path: "FFI/Linux")
#else
let ffi: Target = .binaryTarget(name: "VendettaKitFFI", path: "FFI/VendettaKitFFI.xcframework")
#endif

let package = Package(
    name: "VendettaKit",
    platforms: [.iOS(.v17), .macOS(.v14)],
    products: [
        .library(name: "VendettaKit", targets: ["VendettaKit"]),
        // The share extension's handoff to the app, without the Rust kit.
        .library(name: "ShareQueue", targets: ["ShareQueue"]),
        // Live Activities' content and views, for the widget extension and the app.
        .library(name: "LiveActivity", targets: ["LiveActivity"]),
        // The Home Screen pins the app hands its widget, without the Rust kit.
        .library(name: "HomePins", targets: ["HomePins"]),
    ],
    targets: [
        ffi,
        .target(name: "VendettaKit", dependencies: ["VendettaKitFFI"]),
        .target(name: "ShareQueue"),
        .target(name: "LiveActivity"),
        .target(name: "HomePins"),
        .testTarget(name: "VendettaKitTests", dependencies: ["VendettaKit", "LiveActivity"]),
        .testTarget(name: "ShareQueueTests", dependencies: ["ShareQueue"]),
        .testTarget(name: "LiveActivityTests", dependencies: ["LiveActivity"]),
        .testTarget(name: "HomePinsTests", dependencies: ["HomePins"]),
    ]
)
