import AppKit
import CryptoKit
import Foundation
import ImageIO
import SwiftUI

private enum DossierMapImageError: LocalizedError {
    case invalidArtifact
    var errorDescription: String? {
        "The saved map image is missing or does not match this report."
    }
}

/// Serial file reads bound temporary memory. No URLSession or geographic lookup.
private actor DossierMapBytes {
    static let shared = DossierMapBytes()
    func read(root: URL, artifact: DossierMapArtifact) throws -> Data {
        let components = artifact.path.split(separator: "/", omittingEmptySubsequences: false)
        guard root.isFileURL, !components.isEmpty,
            components.allSatisfy({ !$0.isEmpty && $0 != "." && $0 != ".." }),
            artifact.bytes > 0, artifact.bytes <= 8 * 1024 * 1024,
            artifact.sha256.count == 64,
            artifact.sha256.allSatisfy({ $0.isHexDigit && !$0.isUppercase })
        else { throw DossierMapImageError.invalidArtifact }
        let base = root.standardizedFileURL.resolvingSymlinksInPath()
        let file = base.appendingPathComponent(artifact.path).standardizedFileURL
            .resolvingSymlinksInPath()
        guard file.path.hasPrefix(base.path + "/"),
            let size = try file.resourceValues(forKeys: [.fileSizeKey]).fileSize,
            size == artifact.bytes
        else { throw DossierMapImageError.invalidArtifact }
        let data = try Data(contentsOf: file)
        let hash = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        guard data.count == artifact.bytes, hash == artifact.sha256 else {
            throw DossierMapImageError.invalidArtifact
        }
        return data
    }
}

/// The cache owns at most256 MiB of decoded previews. Visible views retain their
/// image strongly, so eviction releases only the cache's lease, never a live card.
@MainActor
final class DossierMapImageCache {
    static let shared = DossierMapImageCache()
    static let byteLimit = 256 * 1024 * 1024
    private struct Entry {
        let image: NSImage
        let cost: Int
        var access: UInt64
    }
    private var entries: [String: Entry] = [:]
    private var bytes = 0
    private var tick: UInt64 = 0

    func image(root: URL, artifact: DossierMapArtifact) async throws -> NSImage {
        guard (1...2).contains(artifact.scale), artifact.width == 360 * artifact.scale,
            artifact.height == 224 * artifact.scale
        else { throw DossierMapImageError.invalidArtifact }
        let key = root.standardizedFileURL.path + "/" + artifact.path + "/" + artifact.sha256
        tick &+= 1
        if var saved = entries[key] {
            saved.access = tick
            entries[key] = saved
            return saved.image
        }
        let data = try await DossierMapBytes.shared.read(root: root, artifact: artifact)
        try Task.checkCancellation()
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
            CGImageSourceGetCount(source) == 1,
            let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
            properties[kCGImagePropertyPixelWidth] as? Int == artifact.width,
            properties[kCGImagePropertyPixelHeight] as? Int == artifact.height,
            let decoded = CGImageSourceCreateImageAtIndex(source, 0, nil)
        else { throw DossierMapImageError.invalidArtifact }
        let image = NSImage(cgImage: decoded, size: NSSize(width: 360, height: 224))
        let cost = decoded.bytesPerRow * decoded.height
        if entries[key] == nil {
            while bytes + cost > Self.byteLimit,
                let oldest = entries.min(by: { $0.value.access < $1.value.access })
            {
                bytes -= oldest.value.cost
                entries.removeValue(forKey: oldest.key)
            }
            tick &+= 1
            entries[key] = Entry(image: image, cost: cost, access: tick)
            bytes += cost
        }
        return entries[key]?.image ?? image
    }
}

/// Displays committed pixels for this location. Resizing never starts rendering.
struct DossierMapView: View {
    let card: DossierMapCard
    let workspace: URL
    var title: String = "Location map"
    var recovery: (() -> Void)? = nil
    @Environment(\.displayScale) private var displayScale
    @State private var image: NSImage?
    @State private var loadError: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title).font(.subheadline.weight(.semibold))
            if let image {
                Image(nsImage: image).resizable().aspectRatio(360.0 / 224.0, contentMode: .fit)
                    .accessibilityLabel("\(title), automatically framed saved local map")
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    Label(
                        loadError == nil ? card.statusLabel : "Saved map unavailable",
                        systemImage: "map"
                    )
                    .font(.headline)
                    if let loadError {
                        Text(loadError).foregroundStyle(.secondary)
                    } else if !card.detail.isEmpty {
                        Text(card.detail).foregroundStyle(.secondary)
                    } else {
                        ProgressView("Loading saved map")
                    }
                    if card.state != .missingGeometry,
                        card.state != .ready || loadError != nil, let recovery
                    {
                        Button("Retry map", action: recovery)
                    }
                }
                .frame(maxWidth: .infinity, minHeight: 180, alignment: .leading).padding()
                .background(.quaternary, in: RoundedRectangle(cornerRadius: 10))
            }
            if !card.attribution.isEmpty {
                Text(card.attribution.joined(separator: " · ")).font(.caption2).foregroundStyle(
                    .secondary)
            }
        }
        .frame(minWidth: 360)
        .task(id: loadIdentity) {
            image = nil
            loadError = nil
            guard card.state == .ready else { return }
            guard let artifact = card.artifact(displayScale: displayScale) else {
                loadError = DossierMapImageError.invalidArtifact.localizedDescription
                return
            }
            do {
                image = try await DossierMapImageCache.shared.image(
                    root: workspace, artifact: artifact)
            } catch is CancellationError {} catch { loadError = error.localizedDescription }
        }
    }

    private var loadIdentity: String {
        let artifact = card.artifact(displayScale: displayScale)
        return [workspace.path, card.state.rawValue, artifact?.path ?? "", artifact?.sha256 ?? ""]
            .joined(separator: "\n")
    }
}
