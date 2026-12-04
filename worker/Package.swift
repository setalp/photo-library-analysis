// swift-tools-version: 6.3
import PackageDescription

let package = Package(
    name: "LibraryAtlasWorkers",
    platforms: [.macOS(.v15)],
    products: [
        .executable(name: "AtlasInference", targets: ["AtlasInference"])
    ],
    dependencies: [
        .package(url: "https://github.com/yeatse/opencv-spm", exact: "4.13.0"),
        .package(url: "https://github.com/ml-explore/mlx-swift", exact: "0.32.3"),
        .package(url: "https://github.com/ml-explore/mlx-swift-lm", exact: "3.32.3"),
        .package(url: "https://github.com/huggingface/swift-transformers", from: "1.3.0"),
    ],
    targets: [
        .executableTarget(
            name: "AtlasInference",
            dependencies: [
                // Also stages the pinned framework consumed by native/AtlasFace.mm.
                .product(name: "OpenCV", package: "opencv-spm"),
                .product(name: "MLX", package: "mlx-swift"),
                .product(name: "MLXVLM", package: "mlx-swift-lm"),
                .product(name: "MLXLMCommon", package: "mlx-swift-lm"),
                .product(name: "MLXHuggingFace", package: "mlx-swift-lm"),
                .product(name: "MLXGuidedGeneration", package: "mlx-swift-lm"),
                .product(name: "Tokenizers", package: "swift-transformers"),
            ],
            swiftSettings: [
                // Preserve the language mode used by the former direct swiftc build.
                .swiftLanguageMode(.v5)
            ],
            linkerSettings: [
                .unsafeFlags([
                    "-Xlinker", "-rpath", "-Xlinker", "@loader_path/AtlasInferenceRuntime",
                ])
            ])
    ],
    cxxLanguageStandard: .cxx17
)
