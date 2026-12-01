// swift-tools-version: 6.0
import Foundation
import PackageDescription

let appPackage = ProcessInfo.processInfo.environment["CANDID_CONTEXT_APP_PACKAGE"] ?? URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent()
    .appendingPathComponent("../..")
    .standardizedFileURL.path

let package = Package(
    name: "ContextWireContract",
    platforms: [.macOS(.v14)],
    dependencies: [.package(name: "Candid", path: appPackage)],
    targets: [
        .testTarget(name: "ContextWireContractTests", dependencies: [.product(name: "CandidClient", package: "Candid")])
    ]
)
