// swift-tools-version:6.2
import Foundation
import PackageDescription

// Produit par scripts/build-freerdp.sh.
let rdp = Context.packageDirectory + "/vendor/freerdp"
// Les tests ne sont pas publiés : le projet doit se construire sans eux.
let tests = FileManager.default.fileExists(atPath: Context.packageDirectory + "/Tests")

let package = Package(
    name: "Passerelle",
    platforms: [.macOS(.v26)],
    // Version figée : les 1.99+ ne permettent plus d'intercepter la saisie (multi-exécution).
    dependencies: [.package(url: "https://github.com/migueldeicaza/SwiftTerm", exact: "1.21.0")],
    targets: [
        .target(name: "PasserelleCore", swiftSettings: [.swiftLanguageMode(.v5)]),
        .target(name: "CRDP", cSettings: [.unsafeFlags(["-I\(rdp)/include/freerdp3", "-I\(rdp)/include/winpr3"])],
                linkerSettings: [.unsafeFlags(["-L\(rdp)/lib"])]
                    + ["freerdp-client3", "freerdp3", "winpr3", "ssl", "crypto", "z"].map { .linkedLibrary($0) }
                    + ["AudioToolbox", "AVFoundation", "Carbon", "Cocoa", "CoreAudio", "CoreMedia", "CoreVideo", "IOKit", "VideoToolbox"].map { .linkedFramework($0) }),
        .executableTarget(name: "Passerelle", dependencies: ["PasserelleCore", "SwiftTerm", "CRDP"],
                          swiftSettings: [.swiftLanguageMode(.v5)]),
    ] + (tests ? [
        .testTarget(name: "PasserelleTests", dependencies: ["Passerelle", "CRDP", "PasserelleCore"],
                    swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "PasserelleCoreTests", dependencies: ["PasserelleCore"],
                    swiftSettings: [.swiftLanguageMode(.v5)]),
    ] : [])
)
