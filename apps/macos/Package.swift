// swift-tools-version:5.9
// TwoLibrary for macOS: SwiftUI menu-bar agent and main window over the Rust
// core (static library `libtwolibrary_bridge.a`, built by scripts/build-app.sh).
import PackageDescription

let package = Package(
    name: "TwoLibrary",
    platforms: [.macOS(.v13)],
    dependencies: [
        // Updates: checks the appcast published with each GitHub release.
        .package(url: "https://github.com/sparkle-project/Sparkle", from: "2.6.0"),
    ],
    targets: [
        .systemLibrary(name: "CTwoLibrary", path: "Sources/CTwoLibrary"),
        .executableTarget(
            name: "TwoLibrary",
            dependencies: ["CTwoLibrary", .product(name: "Sparkle", package: "Sparkle")],
            path: "Sources/TwoLibrary",
            linkerSettings: [
                .linkedFramework("CoreFoundation"),
                .linkedFramework("CoreServices"),
                .linkedFramework("IOKit"),
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
                .linkedFramework("DiskArbitration"),
                // Sparkle.framework is copied to Contents/Frameworks by build-app.sh.
                .unsafeFlags(["-Xlinker", "-rpath", "-Xlinker", "@executable_path/../Frameworks"]),
            ]
        ),
    ]
)
