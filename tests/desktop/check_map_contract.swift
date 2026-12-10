import AppKit
import CryptoKit
import Foundation
import ImageIO
import UniformTypeIdentifiers

@main struct CheckMapContract {
    @MainActor static func main() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let context = CGContext(
            data: nil, width: 360, height: 224, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.setFillColor(CGColor(gray: 0.7, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 360, height: 224))
        let path = root.appendingPathComponent("saved.png")
        let destination = CGImageDestinationCreateWithURL(
            path as CFURL, UTType.png.identifier as CFString, 1, nil)!
        CGImageDestinationAddImage(destination, context.makeImage()!, nil)
        precondition(CGImageDestinationFinalize(destination))
        let bytes = try Data(contentsOf: path)
        let hash = SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
        func artifact(_ name: String) -> DossierMapArtifact {
            DossierMapArtifact(
                path: name, sha256: hash, bytes: UInt64(bytes.count), width: 360,
                height: 224, scale: 1, renderInputHash: String(repeating: "a", count: 64),
                rendererSha256: String(repeating: "b", count: 64))
        }
        let saved = artifact("saved.png")
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        let card = DossierMapCard(
            targetId: "fictional-location-period", siteId: "fictional-site", state: .ready,
            reason: nil, viewport: nil, renderInputHash: saved.renderInputHash,
            packManifestHash: String(repeating: "c", count: 64), attribution: ["Fictional fixture"],
            artifacts: [saved])
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let decoded = try decoder.decode(DossierMapCard.self, from: encoder.encode(card))
        precondition(decoded.artifact(displayScale: 2)?.scale == 1)
        let image = try await DossierMapImageCache.shared.image(root: root, artifact: saved)
        precondition(image.size == NSSize(width: 360, height: 224))
        try Data(repeating: 0, count: bytes.count).write(
            to: root.appendingPathComponent("changed.png"))
        for invalid in [artifact("changed.png"), artifact("../saved.png")] {
            do {
                _ = try await DossierMapImageCache.shared.image(root: root, artifact: invalid)
                preconditionFailure("Invalid saved map must fail closed")
            } catch {}
        }
        precondition(DossierMapImageCache.byteLimit == 256 * 1024 * 1024)
        print("Map Rust/Swift decoding, image integrity and safe path checks passed")
    }
}
