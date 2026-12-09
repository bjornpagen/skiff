// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "Voxl",
    platforms: [.iOS(.v26), .macOS(.v15)],
    products: [
        .library(name: "Voxl", targets: ["Voxl"]),
        .library(name: "VoxlWire", targets: ["VoxlWire"]),
        .library(name: "VoxlVideoToolbox", targets: ["VoxlVideoToolbox"]),
        .library(name: "VoxlView", targets: ["VoxlView"]),
        .library(name: "VoxlSockets", targets: ["VoxlSockets"]),
    ],
    dependencies: [
        .package(url: "https://github.com/apple/swift-protobuf.git", from: "1.39.0"),
    ],
    targets: [
        .target(name: "Voxl", dependencies: ["VoxlWire"]),
        .target(
            name: "VoxlWire",
            dependencies: [.product(name: "SwiftProtobuf", package: "swift-protobuf")]
        ),
        .target(name: "VoxlVideoToolbox", dependencies: ["Voxl", "VoxlWire"]),
        .target(name: "VoxlView", dependencies: ["Voxl", "VoxlWire", "VoxlVideoToolbox"]),
        .target(name: "VoxlSockets", dependencies: ["Voxl", "VoxlWire"]),
        .testTarget(
            name: "VoxlTests",
            dependencies: ["Voxl", "VoxlWire", "VoxlSockets", "VoxlVideoToolbox"]
        ),
        .testTarget(name: "VoxlWireTests", dependencies: ["VoxlWire"]),
    ],
    swiftLanguageModes: [.v6]
)
