// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "Skiff",
    platforms: [.iOS(.v26), .macOS(.v15)],
    products: [
        .library(name: "Skiff", targets: ["Skiff"]),
        .library(name: "SkiffWire", targets: ["SkiffWire"]),
        .library(name: "SkiffVideoToolbox", targets: ["SkiffVideoToolbox"]),
        .library(name: "SkiffView", targets: ["SkiffView"]),
        .library(name: "SkiffSockets", targets: ["SkiffSockets"]),
    ],
    dependencies: [
        .package(url: "https://github.com/apple/swift-protobuf.git", revision: "d872f9c7082449ce9319f7c427afc411422be4de"),
    ],
    targets: [
        .systemLibrary(name: "SkiffNative"),
        .target(name: "Skiff", dependencies: ["SkiffWire", "SkiffNative"]),
        .target(
            name: "SkiffWire",
            dependencies: ["SkiffNative", .product(name: "SwiftProtobuf", package: "swift-protobuf")]
        ),
        .target(name: "SkiffVideoToolbox", dependencies: ["Skiff", "SkiffWire"]),
        .target(name: "SkiffView", dependencies: ["Skiff", "SkiffWire", "SkiffVideoToolbox"]),
        .target(name: "SkiffSockets", dependencies: ["Skiff", "SkiffWire"]),
        .testTarget(
            name: "SkiffTests",
            dependencies: ["Skiff", "SkiffWire", "SkiffSockets", "SkiffVideoToolbox", "SkiffView"]
        ),
        .testTarget(name: "SkiffWireTests", dependencies: ["SkiffWire"]),
    ],
    swiftLanguageModes: [.v6]
)
