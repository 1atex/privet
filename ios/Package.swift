// swift-tools-version: 5.9
import PackageDescription

// The Xcode app and these host-side tests compile the same Foundation source.
let package = Package(
    name: "PrivetMeasurements",
    platforms: [.macOS(.v13), .iOS(.v17)],
    targets: [
        .target(name: "Measurements", path: "Model"),
        .testTarget(name: "MeasurementTests", dependencies: ["Measurements"], path: "Tests")
    ]
)
