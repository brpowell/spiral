// swift-tools-version:5.9
// Spiral's shared Rust (libs/ffi) for the iOS app. Run ../build-xcframework.sh first: it builds
// SpiralCoreFFI.xcframework and generates Sources/SpiralCore/spiral_core.swift.
import PackageDescription

let package = Package(
    name: "SpiralCore",
    platforms: [.iOS(.v17)],
    products: [
        .library(name: "SpiralCore", targets: ["SpiralCore"]),
    ],
    targets: [
        .binaryTarget(name: "SpiralCoreFFI", path: "SpiralCoreFFI.xcframework"),
        .target(name: "SpiralCore", dependencies: ["SpiralCoreFFI"]),
        .testTarget(
            name: "SpiralCoreTests",
            dependencies: ["SpiralCore"],
            resources: [.copy("Fixtures/snapshot.json")]
        ),
    ]
)
