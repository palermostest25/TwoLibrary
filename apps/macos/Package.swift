// swift-tools-version:5.9
// TwoLibrary for macOS: SwiftUI menu-bar agent and main window over the Rust
// core (static library `libtwolibrary_bridge.a`, built by scripts/build-app.sh).
import PackageDescription

let package = Package(
    name: "TwoLibrary",
    platforms: [.macOS(.v13)],
    targets: [
        .systemLibrary(name: "CTwoLibrary", path: "Sources/CTwoLibrary"),
        .executableTarget(
            name: "TwoLibrary",
            dependencies: ["CTwoLibrary"],
            path: "Sources/TwoLibrary",
            linkerSettings: [
                .linkedFramework("CoreFoundation"),
                .linkedFramework("CoreServices"),
                .linkedFramework("IOKit"),
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
                .linkedFramework("DiskArbitration"),
            ]
        ),
    ]
)
