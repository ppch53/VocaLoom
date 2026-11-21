// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "VocaLoomCore",
    platforms: [.iOS("26.0"), .macOS("26.0")],
    products: [.library(name: "VocaLoomCore", targets: ["VocaLoomCore"])],
    targets: [
        .target(name: "VocaLoomCore", resources: [.process("Resources")]),
        .testTarget(name: "VocaLoomCoreTests", dependencies: ["VocaLoomCore"])
    ]
)
