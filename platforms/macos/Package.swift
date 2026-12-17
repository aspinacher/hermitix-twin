// swift-tools-version:5.7
// Hermitix Twin — macOS Swift 壳（P8，盲写未验证，首编问题见 README「首编检查清单」）。
//
// 结构：
// - hermitixFFI（C target）：承载 bindings/swift/hermitixFFI.h + modulemap（由
//   scripts/run-macos-shell.sh 从仓库根 bindings/swift/ 复制进来，保证与
//   gen-bindings.sh 产物一致）；模块名 hermitixFFI 与生成的 hermitix.swift 里
//   `#if canImport(hermitixFFI) import hermitixFFI` 对齐。
// - HermitixShell（可执行）：生成的 hermitix.swift（同样由脚本复制）+ 壳代码。
//
// dylib 链接：cargo build -p hermitix-bindings 产物 libhermitix_bindings.dylib 由
// 脚本复制到本包 Libs/ 下；这里用 -L<绝对路径> 链接并写 rpath（绝对路径），
// `swift run` 无需再设 DYLD_LIBRARY_PATH。
import Foundation
import PackageDescription

let packageDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent().path
let libDir = packageDir + "/Libs"

let package = Package(
    name: "HermitixShell",
    platforms: [.macOS(.v13)],
    products: [
        .executable(name: "HermitixShell", targets: ["HermitixShell"]),
    ],
    targets: [
        .target(
            name: "hermitixFFI",
            path: "Sources/hermitixFFI",
            publicHeadersPath: "include",
            cSettings: [
                .headerSearchPath("include"),
            ]
        ),
        .executableTarget(
            name: "HermitixShell",
            dependencies: ["hermitixFFI"],
            path: "Sources/HermitixShell",
            linkerSettings: [
                .linkedFramework("AppKit"),
                .linkedFramework("AVFoundation"),
                // 二审 B3：swiftc 驱动不认裸 -rpath——必须 -Xlinker 包裹（swift 论坛 59501）。
                .unsafeFlags(["-L\(libDir)", "-lhermitix_bindings", "-Xlinker", "-rpath", "-Xlinker", libDir]),
            ]
        ),
    ]
)
