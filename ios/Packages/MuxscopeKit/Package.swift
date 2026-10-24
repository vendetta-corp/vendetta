// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "MuxscopeKit",
    platforms: [.iOS(.v17), .macOS(.v14)],
    products: [.library(name: "MuxscopeKit", targets: ["MuxscopeKit"])],
    targets: [
        .target(name: "MuxscopeKit"),
        .testTarget(name: "MuxscopeKitTests", dependencies: ["MuxscopeKit"]),
    ]
)
