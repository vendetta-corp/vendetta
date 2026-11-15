// swift-tools-version:5.9
import PackageDescription

// The shared Rust kit (crates/kit), built by ios/scripts/kit.sh: an XCFramework
// on Apple platforms, a static library on Linux.
#if os(Linux)
let ffi: Target = .systemLibrary(name: "MuxscopeKitFFI", path: "FFI/Linux")
#else
let ffi: Target = .binaryTarget(name: "MuxscopeKitFFI", path: "FFI/MuxscopeKitFFI.xcframework")
#endif

let package = Package(
    name: "MuxscopeKit",
    platforms: [.iOS(.v17), .macOS(.v14)],
    products: [
        .library(name: "MuxscopeKit", targets: ["MuxscopeKit"]),
        // The share extension's handoff to the app, without the Rust kit.
        .library(name: "ShareQueue", targets: ["ShareQueue"]),
        // Live Activities' content and views, for the widget extension and the app.
        .library(name: "LiveActivity", targets: ["LiveActivity"]),
    ],
    targets: [
        ffi,
        .target(name: "MuxscopeKit", dependencies: ["MuxscopeKitFFI"]),
        .target(name: "ShareQueue"),
        .target(name: "LiveActivity"),
        .testTarget(name: "MuxscopeKitTests", dependencies: ["MuxscopeKit", "LiveActivity"]),
        .testTarget(name: "ShareQueueTests", dependencies: ["ShareQueue"]),
        .testTarget(name: "LiveActivityTests", dependencies: ["LiveActivity"]),
    ]
)
