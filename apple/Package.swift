// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "Voxl",
    platforms: [.iOS(.v26), .macOS(.v15)],
    products: [
        .library(name: "Voxl", targets: ["Voxl"])
    ],
    targets: [
        .target(name: "Voxl"),
        .testTarget(name: "VoxlTests", dependencies: ["Voxl"]),
    ],
    swiftLanguageModes: [.v6]
)
