import AppKit
import ImageIO
import SwiftUI

struct DossierAnimalView: View {
    let cards: [DossierAnimalCard]
    let onOpenSource: (String) -> Void
    var onName: ((String) -> Void)? = nil

    var body: some View {
        if cards.isEmpty {
            ContentUnavailableView(
                "No animal appearances yet", systemImage: "pawprint",
                description: Text("Animal observations will appear as sources are examined."))
        } else {
            LazyVStack(alignment: .leading, spacing: 18) {
                ForEach(cards) { card in
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Image(systemName: "pawprint")
                            Text(card.displayLabel).font(.headline)
                            Spacer()
                            Text(card.identityLabel).font(.caption).foregroundStyle(.secondary)
                            if let onName { Button("Name…") { onName(card.id) } }
                        }
                        if let first = card.firstDay {
                            Text(
                                first == card.lastDay
                                    ? first : "\(first) – \(card.lastDay ?? first)"
                            )
                            .font(.caption).foregroundStyle(.secondary)
                        }
                        ScrollView(.horizontal) {
                            HStack(alignment: .top, spacing: 10) {
                                ForEach(card.occurrences) { occurrence in
                                    Button {
                                        onOpenSource(occurrence.sourceId)
                                    } label: {
                                        VStack(spacing: 4) {
                                            if let image = thumbnail(occurrence.thumbnail) {
                                                Image(nsImage: image).resizable().scaledToFit()
                                                    .frame(width: 112, height: 90)
                                            } else {
                                                Image(systemName: "pawprint").font(.largeTitle)
                                                    .frame(width: 112, height: 90)
                                            }
                                            Text(sceneLabel(occurrence.sceneStatus)).font(.caption)
                                            if let note = occurrence.identityNote {
                                                Text(note).font(.caption2).foregroundStyle(
                                                    .secondary
                                                )
                                                .frame(width: 112)
                                                .fixedSize(horizontal: false, vertical: true)
                                            }
                                            Text("Open source").font(.caption2)
                                        }
                                    }.buttonStyle(.plain)
                                }
                            }
                        }
                        if !card.uncertainAssociations.isEmpty {
                            Text(
                                "Other appearances may show this animal; their identities remain separate."
                            )
                            .font(.caption).foregroundStyle(.secondary)
                        }
                        if card.identityState == .experimental {
                            Text(card.empiricalValidation.reason)
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    }.padding().background(
                        .quaternary.opacity(0.3), in: RoundedRectangle(cornerRadius: 12))
                }
            }
        }
    }
    private func sceneLabel(_ value: DossierAnimalCard.SceneStatus) -> String {
        switch value {
        case .physical: "Physical animal"
        case .depicted: "Animal in a picture"
        case .toy: "Toy animal"
        case .unknown: "Scene not established"
        }
    }
    private func thumbnail(_ value: String) -> NSImage? {
        guard value.utf8.count <= 256 * 1024, let data = Data(base64Encoded: value),
            let source = CGImageSourceCreateWithData(data as CFData, nil),
            let image = CGImageSourceCreateThumbnailAtIndex(
                source, 0,
                [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceThumbnailMaxPixelSize: 224,
                ] as CFDictionary)
        else { return nil }
        return NSImage(cgImage: image, size: NSSize(width: image.width, height: image.height))
    }
}
