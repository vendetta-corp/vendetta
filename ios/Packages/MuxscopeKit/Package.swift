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
    ],
    targets: [
        ffi,
        .target(name: "MuxscopeKit", dependencies: ["MuxscopeKitFFI"]),
        .target(name: "ShareQueue"),
        .testTarget(name: "MuxscopeKitTests", dependencies: ["MuxscopeKit"]),
        .testTarget(name: "ShareQueueTests", dependencies: ["ShareQueue"]),
    ]
)
