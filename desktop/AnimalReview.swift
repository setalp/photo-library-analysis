import AppKit
import Combine
import Foundation
import SwiftUI

struct AnimalReviewSnapshot: Decodable, Equatable, Sendable {
    let schemaVersion: String
    let revision: String
    let ready: Bool
    let reason: String?
    let canUndo: Bool
    let embedded: Int
    let total: Int
    let groups: [AnimalReviewGroup]
    var publicationRefresh: AnimalPublicationRefresh? = nil
}
struct AnimalPublicationRefresh: Decodable, Equatable, Sendable {
    let state: String?
}
struct AnimalThumbnailSource: Codable, Hashable, Sendable {
    let sourceId: String
    let observationId: String
}

struct AnimalReviewGroup: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let label: String?
    let species: String
    let sightings: Int
    let distinctDays: Int
    let thumbnails: [String]
    let members: [String]
    let predecessors: [String]
    var suggestedGroups: [AnimalReviewSuggestion]? = nil
    var groupingBasis: String? = nil
    var thumbnailSources: [AnimalThumbnailSource]? = nil
    var displayName: String { label?.isEmpty == false ? label! : "Unnamed \(species)" }
}
struct AnimalReviewSuggestion: Decodable, Equatable, Sendable {
    let id: String
    let cosine: Double
    let basis: String
}

enum AnimalReviewMatches {
    static func ranked(_ groups: [AnimalReviewGroup], for primary: AnimalReviewGroup, query: String)
        -> [AnimalReviewGroup]
    {
        let ranked = primary.suggestedGroups ?? []
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return groups.filter {
            $0.id != primary.id && $0.species == primary.species
                && (term.isEmpty || $0.displayName.localizedCaseInsensitiveContains(term))
        }.sorted { first, second in
            let left = ranked.firstIndex { $0.id == first.id }
            let right = ranked.firstIndex { $0.id == second.id }
            if left != right { return (left ?? Int.max) < (right ?? Int.max) }
            if first.sightings != second.sightings { return first.sightings > second.sightings }
            return first.id < second.id
        }
    }
}
struct AnimalNameDraft {
    private(set) var value = ""
    private var edited = false
    mutating func edit(_ value: String) {
        self.value = value
        edited = true
    }
    mutating func update(primary: AnimalReviewGroup, merging: [AnimalReviewGroup]) {
        guard !edited else { return }
        value =
            primary.label ?? merging.sorted { $0.id < $1.id }.first { $0.label != nil }?.label ?? ""
    }
}
@MainActor final class AnimalReviewState: ObservableObject {
    @Published var snapshot: AnimalReviewSnapshot?
    @Published var loading = false
    @Published var allowed = false
    @Published var busy = false
    @Published var error: String?
    @Published var recentGroup: String?
    var ready: Bool { snapshot?.ready == true && !loading }
    var canSave: Bool { ready && allowed && !busy }
    func clear() {
        snapshot = nil
        loading = false
        error = nil
        recentGroup = nil
    }
}

private struct AnimalThumbnail: View {
    let groupId: String
    let index: Int
    let thumbnail: String
    var size: CGFloat = 54
    @State private var image: CGImage?
    private var face: Person.Face {
        Person.Face(
            id: "animal/\(groupId)/\(index)", asset: groupId, thumbnail: thumbnail)
    }
    var body: some View {
        Group {
            if let image {
                Image(decorative: image, scale: 1).resizable().scaledToFill()
            } else {
                Image(systemName: "pawprint").font(.title).foregroundStyle(.secondary)
            }
        }.frame(width: size, height: size).clipped()
            .background(.quaternary, in: RoundedRectangle(cornerRadius: 10))
            .clipShape(RoundedRectangle(cornerRadius: 10))
            .task(id: face.thumbnailKey) {
                let loaded = await FaceThumbnailCache.shared.image(for: face)
                guard !Task.isCancelled else { return }
                image = loaded
            }
    }
}
private struct AnimalGroupPreview: View {
    let group: AnimalReviewGroup
    let loadThumbnails: ([AnimalThumbnailSource]) async -> [String]
    @State private var fetched: [String] = []
    private var thumbnails: [String] { group.thumbnails.isEmpty ? fetched : group.thumbnails }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 5) {
                ForEach(0..<max(1, min(3, thumbnails.count)), id: \.self) { index in
                    AnimalThumbnail(
                        groupId: group.id, index: index,
                        thumbnail: thumbnails.indices.contains(index) ? thumbnails[index] : "")
                }
            }.frame(height: 54)
            Label(group.displayName, systemImage: "pawprint.fill").font(.headline).lineLimit(1)
            Text("\(group.sightings) photos · \(group.distinctDays) days")
                .font(.caption).foregroundStyle(.secondary)
        }.frame(maxWidth: .infinity, alignment: .leading)
            .task(id: group.thumbnailSources) {
                fetched = []
                guard group.thumbnails.isEmpty, let sources = group.thumbnailSources,
                    !sources.isEmpty
                else { return }
                let thumbnails = await loadThumbnails(sources)
                guard !Task.isCancelled else { return }
                fetched = thumbnails
            }
    }
}

struct AnimalReviewCard: View, Equatable {
    let group: AnimalReviewGroup
    let selected: Bool
    let enabled: Bool
    var showsCheckbox = true
    let loadThumbnails: ([AnimalThumbnailSource]) async -> [String]
    let action: () -> Void

    static func == (left: Self, right: Self) -> Bool {
        left.group == right.group && left.selected == right.selected
            && left.enabled == right.enabled && left.showsCheckbox == right.showsCheckbox
    }
    var body: some View {
        Button(action: action) {
            AnimalGroupPreview(group: group, loadThumbnails: loadThumbnails).padding(12).padding(
                .top, 15
            )
            .frame(maxWidth: .infinity)
            .background(
                selected ? Color.accentColor.opacity(0.12) : Color.secondary.opacity(0.07),
                in: RoundedRectangle(cornerRadius: 12)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12).strokeBorder(
                    selected ? Color.accentColor : Color.secondary.opacity(0.12),
                    lineWidth: selected ? 2 : 1)
            )
            .overlay(alignment: .topTrailing) {
                if showsCheckbox {
                    Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                        .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                        .padding(8).accessibilityHidden(true)
                }
            }
        }.buttonStyle(.plain).disabled(!enabled)
            .accessibilityAddTraits(selected ? .isSelected : [])
            .help(showsCheckbox ? "Select group" : "Review animal")
    }
}

struct AnimalReviewEditor: View {
    let model: AtlasModel
    let group: AnimalReviewGroup
    @ObservedObject private var review: AnimalReviewState
    @Environment(\.dismiss) private var dismiss
    @State private var draft = AnimalNameDraft()
    @State private var selected = Set<String>()
    @State private var query = ""
    @State private var limit = 36
    init(model: AtlasModel, group: AnimalReviewGroup) {
        self.model = model
        self.group = group
        review = model.animalReview
        let initial = model.preselectedAnimalMergeGroups
        _selected = State(initialValue: initial)
        let merging = model.animalReview.snapshot?.groups.filter { initial.contains($0.id) } ?? []
        var draft = AnimalNameDraft()
        draft.update(primary: group, merging: merging)
        _draft = State(initialValue: draft)
    }
    private var primary: AnimalReviewGroup {
        review.snapshot?.groups.first { $0.id == group.id } ?? group
    }
    private var matches: [AnimalReviewGroup] {
        AnimalReviewMatches.ranked(review.snapshot?.groups ?? [], for: primary, query: query)
    }
    private var merging: [AnimalReviewGroup] {
        (review.snapshot?.groups ?? []).filter { selected.contains($0.id) }
    }
    private var differentNames: Bool {
        Set(([primary] + merging).compactMap(\.label)).count > 1
    }
    private var trimmed: String { draft.value.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var canSave: Bool {
        review.canSave && trimmed.unicodeScalars.count <= 120
            && (!selected.isEmpty || trimmed != (primary.label ?? ""))
    }
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 24) {
                AnimalGroupPreview(group: primary, loadThumbnails: model.loadAnimalThumbnails)
                    .frame(width: 225)
                VStack(alignment: .leading, spacing: 10) {
                    Text("Name or merge animal").font(.title2.weight(.semibold))
                    TextField(
                        "Name or nickname",
                        text: Binding(get: { draft.value }, set: { draft.edit($0) })
                    )
                    .textFieldStyle(.roundedBorder)
                    Text("Select other groups showing this same animal.").foregroundStyle(
                        .secondary)
                    if primary.groupingBasis == "appearance_candidate" {
                        Text("These photos were grouped by similar appearance.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
            }.padding(24)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    HStack {
                        Text("Other groups").font(.headline)
                        Spacer()
                        TextField("Search animals", text: $query).textFieldStyle(.roundedBorder)
                            .frame(width: 220)
                    }
                    if primary.suggestedGroups?.isEmpty == false {
                        Text(
                            "Similar-looking groups appear first. Select only those showing the same animal."
                        )
                        .font(.callout).foregroundStyle(.secondary)
                    }
                    LazyVGrid(
                        columns: [GridItem(.adaptive(minimum: 240), spacing: 14)], spacing: 14
                    ) {
                        ForEach(matches.prefix(limit)) { candidate in
                            Button {
                                if !selected.insert(candidate.id).inserted {
                                    selected.remove(candidate.id)
                                }
                            } label: {
                                HStack(alignment: .top) {
                                    VStack(alignment: .leading, spacing: 8) {
                                        AnimalGroupPreview(
                                            group: candidate,
                                            loadThumbnails: model.loadAnimalThumbnails)
                                        if primary.suggestedGroups?.contains(where: {
                                            $0.id == candidate.id
                                        }) == true {
                                            Text("Suggested match").font(.caption).foregroundStyle(
                                                .tint)
                                        }
                                    }
                                    Image(
                                        systemName: selected.contains(candidate.id)
                                            ? "checkmark.circle.fill" : "circle"
                                    )
                                    .foregroundStyle(
                                        selected.contains(candidate.id)
                                            ? Color.accentColor : .secondary)
                                }.padding(14).background(
                                    .quaternary.opacity(0.35),
                                    in: RoundedRectangle(cornerRadius: 12))
                            }.buttonStyle(.plain).disabled(!review.canSave)
                        }
                    }
                    if matches.isEmpty {
                        Text("No other groups of this animal type.").foregroundStyle(.secondary)
                    }
                    if matches.count > limit { Button("Show more groups") { limit += 36 } }
                }.padding(24)
            }
            Divider()
            HStack {
                if let error = review.error {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(error).font(.caption).foregroundStyle(.red).textSelection(.enabled)
                        Button("Reload groups") { Task { try? await model.refreshAnimals() } }
                            .disabled(review.loading || review.busy)
                    }
                } else if differentNames {
                    Text("Selected groups have different names. Check the name to keep.")
                        .font(.caption).foregroundStyle(.secondary)
                } else if !selected.isEmpty {
                    Text("\(selected.count + 1) groups will be merged").foregroundStyle(.secondary)
                }
                Spacer()
                Button("Cancel") { dismiss() }.disabled(review.busy)
                Button("Save") {
                    model.saveAnimalReview(keep: primary.id, merging: selected, name: trimmed)
                }
                .buttonStyle(.borderedProminent).disabled(!canSave)
            }.padding(20)
        }.frame(width: 850, height: 690)
            .interactiveDismissDisabled(review.busy)
            .onChange(of: query) { _, _ in limit = 36 }
            .onChange(of: selected) { _, _ in draft.update(primary: primary, merging: merging) }
            .onChange(of: review.snapshot?.revision) { _, _ in
                selected.formIntersection(review.snapshot?.groups.map(\.id) ?? [])
                draft.update(primary: primary, merging: merging)
            }
    }
}
