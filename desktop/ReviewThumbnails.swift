import AppKit
import ImageIO
import SwiftUI

actor FaceThumbnailCache {
    static let shared = FaceThumbnailCache()
    private let cache = NSCache<NSString, CGImage>()
    init() {
        cache.totalCostLimit = 32 * 1024 * 1024
        cache.countLimit = 512
    }
    func image(for face: Person.Face) -> CGImage? {
        if let image = cache.object(forKey: face.thumbnailKey as NSString) { return image }
        guard let data = Data(base64Encoded: face.thumbnail),
            let source = CGImageSourceCreateWithData(data as CFData, nil),
            let image = CGImageSourceCreateThumbnailAtIndex(
                source, 0,
                [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceThumbnailMaxPixelSize: 224,
                    kCGImageSourceShouldCacheImmediately: true,
                ] as CFDictionary)
        else { return nil }
        cache.setObject(
            image, forKey: face.thumbnailKey as NSString, cost: image.bytesPerRow * image.height)
        return image
    }
}

struct ReviewPhoto: Hashable, Identifiable, Sendable {
    let domain: ReviewDomain
    let key: String
    let asset: String
    let embedded: String
    var id: String { "\(domain.rawValue)/\(key)/\(asset)" }
}

extension FeedbackIdentity {
    func samples(preferred: String? = nil, limit: Int = 3) -> [ReviewPhoto] {
        switch self {
        case .person(let p):
            var result = Array(p.faces.prefix(limit))
            if let preferred, let face = p.faces.first(where: { $0.id == preferred }) {
                result.removeAll { $0.id == preferred }
                result.insert(face, at: 0)
            }
            return result.prefix(limit).map {
                ReviewPhoto(domain: .person, key: $0.id, asset: $0.asset, embedded: $0.thumbnail)
            }
        case .animal(let a):
            return (a.thumbnailSources ?? []).prefix(limit).map {
                ReviewPhoto(
                    domain: .animal, key: $0.observationId, asset: $0.sourceId, embedded: "")
            }
        }
    }
}

/// A workspace owns one queue. A scrolling gallery shares requests with the
/// editor, and never starts more than one thumbnail process at a time.
actor ReviewThumbnails {
    private typealias Waiter = CheckedContinuation<CGImage?, Never>
    private var waiting: [ReviewPhoto: [UUID: Waiter]] = [:]
    private var running = false
    private let cache = NSCache<NSString, CGImage>()
    init() {
        cache.countLimit = 384
        cache.totalCostLimit = 32 * 1024 * 1024
    }
    func image(_ photo: ReviewPhoto, workspace: URL, client: any EngineCalling) async -> CGImage? {
        guard !Task.isCancelled else { return nil }
        if let found = cache.object(forKey: photo.id as NSString) { return found }
        let id = UUID()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                waiting[photo, default: [:]][id] = continuation
                if !running {
                    running = true
                    Task { await drain(workspace: workspace, client: client) }
                }
            }
        } onCancel: {
            Task { await self.cancel(photo, id) }
        }
    }
    private func cancel(_ photo: ReviewPhoto, _ id: UUID) {
        waiting[photo]?.removeValue(forKey: id)?.resume(returning: nil)
        if waiting[photo]?.isEmpty == true { waiting.removeValue(forKey: photo) }
    }
    private func drain(workspace: URL, client: any EngineCalling) async {
        try? await Task.sleep(for: .milliseconds(12))
        while let first = waiting.keys.first {
            let batch = Array(
                waiting.keys.lazy.filter { $0.domain == first.domain }.prefix(
                    first.domain == .person ? 24 : 3))
            let data = (try? await load(batch, workspace: workspace, client: client)) ?? [:]
            for photo in batch {
                let bytes = photo.embedded.isEmpty ? data[photo.key] : photo.embedded
                let face = Person.Face(id: photo.id, asset: photo.asset, thumbnail: bytes ?? "")
                let decoded = await FaceThumbnailCache.shared.image(for: face)
                if let decoded {
                    cache.setObject(
                        decoded, forKey: photo.id as NSString,
                        cost: decoded.bytesPerRow * decoded.height)
                }
                if let items = waiting.removeValue(forKey: photo) {
                    for waiter in items.values { waiter.resume(returning: decoded) }
                }
            }
        }
        running = false
    }
    private func load(_ batch: [ReviewPhoto], workspace: URL, client: any EngineCalling)
        async throws -> [String: String]
    {
        let needed = batch.filter(\.embedded.isEmpty)
        guard let first = needed.first else { return [:] }
        func request(_ action: String, _ body: Any) async throws -> Data {
            let json = try JSONSerialization.data(withJSONObject: body)
            return try await client.call(
                workspace: workspace,
                arguments: [action, "--json", String(decoding: json, as: UTF8.self)])
        }
        switch first.domain {
        case .person:
            let ids = Dictionary(uniqueKeysWithValues: needed.map { ($0.key, $0.asset) })
            let data = try await request("face-thumbnails", ids)
            return try JSONDecoder().decode([String: String].self, from: data)
        case .animal:
            let data = try await request(
                "animal-review-thumbnails",
                needed.map { ["source_id": $0.asset, "observation_id": $0.key] })
            let result = try JSONDecoder().decode([String: [String]].self, from: data)
            return Dictionary(
                uniqueKeysWithValues: zip(needed.map(\.key), result["thumbnails"] ?? []))
        }
    }
}

struct ReviewImage: View {
    let model: AtlasModel
    let group: FeedbackIdentity
    let photo: ReviewPhoto?
    let size: CGFloat
    var portrait = false
    @State private var image: CGImage?
    var body: some View {
        ZStack {
            Color.secondary.opacity(0.13)
            if let image {
                Image(decorative: image, scale: 1).resizable().scaledToFill()
            } else {
                Image(systemName: group.domain == .person ? "person.fill" : "pawprint")
                    .font(.system(size: size * (group.domain == .person ? 0.45 : 0.31)))
                    .foregroundStyle(.secondary)
            }
        }
        .frame(width: size, height: size)
        .clipShape(
            RoundedRectangle(
                cornerRadius: size * (portrait ? (group.domain == .person ? 0.5 : 0.26) : 0.15),
                style: .circular)
        )
        .task(id: photo) {
            image = nil
            guard let photo, let workspace = model.workspace else { return }
            let result = await model.thumbnails.image(
                photo, workspace: workspace, client: model.client)
            if !Task.isCancelled { image = result }
        }
    }
}

struct ReviewSamples: View {
    let model: AtlasModel
    let row: FeedbackIdentity
    var preferred: String?
    var size: CGFloat = 54
    var body: some View {
        let samples = row.samples(preferred: preferred)
        HStack(spacing: 6) {
            if samples.isEmpty { ReviewImage(model: model, group: row, photo: nil, size: size) }
            ForEach(samples) { photo in
                ReviewImage(model: model, group: row, photo: photo, size: size)
            }
        }
    }
}
