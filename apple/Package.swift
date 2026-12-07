// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "Voxl",
    platforms: [.iOS(.v26), .macOS(.v15)],
    products: [
        .library(name: "Voxl", targets: ["Voxl"]),
        .library(name: "VoxlVideoToolbox", targets: ["VoxlVideoToolbox"]),
        .library(name: "VoxlView", targets: ["VoxlView"]),
    ],
    targets: [
        .target(name: "Voxl"),
        .target(name: "VoxlVideoToolbox", dependencies: ["Voxl"]),
        .target(name: "VoxlView", dependencies: ["Voxl", "VoxlVideoToolbox"]),
        .testTarget(name: "VoxlTests", dependencies: ["Voxl"]),
    ],
    swiftLanguageModes: [.v6]
)
