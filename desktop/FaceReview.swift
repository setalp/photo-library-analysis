import AppKit
import ImageIO
import SwiftUI

struct MergeSuggestion: Decodable {
    let personId: String
    let referenceFace: String
    let candidateFace: String
    /// Google Photos tags this group with the reference group's name.
    let sameGooglePhotosName: Bool?
}
struct MergeSuggestionResponse: Decodable {
    let suggestions: [MergeSuggestion]
    let ranked: [MergeSuggestion]
}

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

struct FaceThumbnail: View, Equatable {
    let face: Person.Face
    var size: CGFloat = 64
    @State private var image: CGImage?
    static func == (left: Self, right: Self) -> Bool {
        left.face.thumbnailKey == right.face.thumbnailKey && left.size == right.size
    }
    var body: some View {
        Group {
            if let image {
                Image(decorative: image, scale: 1).resizable().scaledToFill()
            } else {
                Image(systemName: "person.crop.square").resizable().scaledToFit().padding(12)
                    .foregroundStyle(.secondary)
            }
        }.frame(width: size, height: size).clipShape(RoundedRectangle(cornerRadius: 10))
            .task(id: face.thumbnailKey) {
                let loaded = await FaceThumbnailCache.shared.image(for: face)
                guard !Task.isCancelled else { return }
                image = loaded
            }
    }
}

struct FaceGroupPreview: View, Equatable {
    let person: Person
    var preferredFace: String?
    private var examples: [Person.Face] {
        let faces = person.faces
        guard !faces.isEmpty else { return [] }
        var selected: [Person.Face] = []
        if let face = faces.first(where: { $0.id == preferredFace }) { selected.append(face) }
        for index in [0, faces.count / 2, faces.count - 1] {
            let face = faces[index]
            if !selected.contains(where: { $0.id == face.id }) { selected.append(face) }
        }
        return Array(selected.prefix(3))
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 5) {
                ForEach(examples) { FaceThumbnail(face: $0, size: 54).equatable() }
            }.frame(height: 54)
            HStack(spacing: 6) {
                Text(person.label ?? (person.owner ? "You" : "Unnamed person")).font(.headline)
                    .lineLimit(1)
                if person.owner && person.label != nil {
                    Text("You").font(.caption.weight(.medium)).foregroundStyle(.tint)
                }
            }
            Text("\(person.distinctAssets) sampled photos").font(.caption).foregroundStyle(
                .secondary)
            if person.label == nil, let suggested = person.suggestedName {
                let others = person.sameNameGroups ?? 0
                Text(
                    others > 0
                        ? "Google Photos: \(suggested) · \(others) more groups"
                        : "Google Photos: \(suggested)"
                )
                .font(.caption).foregroundStyle(.secondary)
                .lineLimit(1)
                .help(
                    others > 0
                        ? "Open this group to merge the others with the same Google Photos name."
                        : "")
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct HidePersonButton: View {
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).frame(
                width: 24, height: 24
            ).background(.regularMaterial, in: Circle())
        }
        .buttonStyle(.plain).help("Ignore this group. You can undo this.")
        .accessibilityLabel("Ignore group").accessibilityHint(
            "Removes this group from people, recommendations and the relationship graph")
    }
}

struct PeopleReviewSection: View {
    private enum Scope: String, CaseIterable {
        case all = "All groups"
        case named = "Named & You"
        case unnamed = "Unnamed"
    }

    let model: AtlasModel
    let includesAnimals: Bool
    @ObservedObject private var review: FaceReviewState
    @ObservedObject private var animals: AnimalReviewState
    @Environment(\.dismissWindow) private var dismissWindow
    @State private var ordered: [FeedbackIdentity] = []
    @State private var query = ""
    @State private var limit = 36
    @State private var namedLimit = 8
    @State private var scope = Scope.all
    @State private var selecting = false
    @State private var selected = Set<String>()
    @State private var confirmingOwnerless = false

    init(model: AtlasModel, includesAnimals: Bool = false) {
        self.model = model
        self.includesAnimals = includesAnimals
        review = model.faceReview
        animals = model.animalReview
    }

    private var groups: [FeedbackIdentity] { ordered.filter { $0.matches(query) } }
    private var named: [FeedbackIdentity] {
        FeedbackIdentity.named(
            groups, recentPerson: review.recentPerson, recentAnimal: animals.recentGroup)
    }
    private var unnamed: [FeedbackIdentity] { groups.filter { !$0.isNamed } }
    private var selectedGroups: [FeedbackIdentity] { ordered.filter { selected.contains($0.id) } }
    private var conflicting: Bool {
        selectedGroups.contains { candidate in
            selectedGroups.contains { !candidate.canMerge(with: $0) }
        }
    }
    private var selectionAllowed: Bool {
        review.allowed && (!includesAnimals || animals.canSave)
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    if (scope == .named || scope == .all) && !named.isEmpty {
                        groupSection("Named & You", groups: named, limit: $namedLimit)
                    }
                    if (scope == .unnamed || scope == .all) && !unnamed.isEmpty {
                        groupSection("Unnamed groups", groups: unnamed, limit: $limit)
                    }
                    if groups.isEmpty || (scope == .named && named.isEmpty)
                        || (scope == .unnamed && unnamed.isEmpty)
                    {
                        ContentUnavailableView(
                            query.isEmpty ? "No groups here yet" : "No matching groups",
                            systemImage: query.isEmpty ? "person.crop.circle" : "magnifyingglass"
                        )
                    }
                }
                .padding(24)
                .frame(maxWidth: 1200)
                .frame(maxWidth: .infinity)
            }
            if selecting { selectionBar }
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .onChange(of: review.people, initial: true) { _, _ in updateGroups() }
        .onChange(of: animals.snapshot) { _, _ in updateGroups() }
        .onChange(of: query) { _, _ in resetLimits() }
        .onChange(of: scope) { _, _ in resetLimits() }
    }

    private func updateGroups() {
        ordered = FeedbackIdentity.prioritized(
            people: review.people, animals: includesAnimals ? animals.snapshot?.groups ?? [] : [])
        let previous = selected
        selected.formIntersection(ordered.map(\.id))
        if selected != previous && model.personToEdit == nil && model.animalToEdit == nil {
            clearSelection()
        }
    }

    private func groupSection(_ title: String, groups: [FeedbackIdentity], limit: Binding<Int>)
        -> some View
    {
        VStack(alignment: .leading, spacing: 12) {
            Text(title).font(.headline)
            LazyVGrid(
                columns: [GridItem(.adaptive(minimum: 220), spacing: 14, alignment: .top)],
                spacing: 14
            ) {
                ForEach(groups.prefix(limit.wrappedValue)) { identity in
                    let compatible =
                        !selecting || selectedGroups.allSatisfy { identity.canMerge(with: $0) }
                    switch identity {
                    case .person(let person):
                        MergeGroupCard(
                            person: person, preferredFace: nil,
                            selected: selected.contains(identity.id),
                            incompatible: false, enabled: review.allowed && compatible,
                            showsCheckbox: selecting,
                            toggle: { selectOrOpen(identity) },
                            hide: selecting ? nil : { model.hidePerson(person) }
                        ).equatable()
                    case .animal(let animal):
                        let likely = AnimalReviewMatches.likely(
                            for: animal, in: animals.snapshot?.groups ?? [])
                        AnimalReviewCard(
                            group: animal, selected: selected.contains(identity.id),
                            enabled: animals.canSave && compatible, showsCheckbox: selecting,
                            loadThumbnails: model.loadAnimalThumbnails,
                            action: { selectOrOpen(identity) },
                            likelyMatch: likely,
                            mergeLikely: likely.map { match in
                                { model.mergeLikelyAnimal(animal, with: match) }
                            }
                        ).equatable()
                    }
                }
            }
            if groups.count > limit.wrappedValue {
                Button(
                    title == "Named & You" ? "Show more named groups" : "Show more unnamed groups"
                ) {
                    limit.wrappedValue += 36
                }
            }
        }
    }

    private func resetLimits() {
        limit = 36
        namedLimit = scope == .named || !query.isEmpty ? 36 : 8
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                Text("People").font(.largeTitle.weight(.semibold))
                Spacer()
                if includesAnimals {
                    Button("Continue analysis") {
                        if model.continuesWithoutOwner {
                            confirmingOwnerless = true
                        } else if model.finishFaceReview() {
                            dismissWindow(id: "face-feedback")
                        }
                    }.buttonStyle(.borderedProminent).disabled(!model.canFinishFaceReview)
                        .help(
                            model.continuesWithoutOwner
                                ? "No faces were found, so the report will have no owner."
                                : model.ownerChosen
                                    ? "People and pets can’t be changed after you continue."
                                    : "Mark one person as ‘This is me’ to continue."
                        )
                        .modifier(
                            OwnerlessContinueConfirmation(
                                model: model, isPresented: $confirmingOwnerless
                            ) { dismissWindow(id: "face-feedback") })
                }
            }
            Text(
                selecting
                    ? "Select groups showing the same person or pet."
                    : includesAnimals
                        ? "Name important people and pets, merge duplicates, and mark yourself as ‘This is me’. Other groups can stay unnamed."
                        : "Open a group to edit its name, mark it as you, or find matches."
            ).foregroundStyle(.secondary)
            HStack {
                if includesAnimals {
                    Menu("Undo", systemImage: "arrow.uturn.backward") {
                        Button("Undo person change", action: model.undo).disabled(!review.canSave)
                        Button("Undo animal change", action: model.undoAnimalFeedback)
                            .disabled(!animals.canSave || animals.snapshot?.canUndo != true)
                    }.fixedSize()
                } else {
                    Button("Undo", systemImage: "arrow.uturn.backward", action: model.undo)
                        .disabled(!review.canSave)
                }
                Button(selecting ? "Cancel selection" : "Select groups") {
                    if selecting { clearSelection() } else { selecting = true }
                }.disabled(!selectionAllowed || (!selecting && ordered.count < 2))
                Spacer()
                Text(
                    "\(review.people.count) people"
                        + (includesAnimals
                            ? " · \(animals.snapshot?.groups.count ?? 0) animals" : "")
                )
                .font(.caption).foregroundStyle(.secondary)
            }
            if let error = review.error, model.personToEdit == nil {
                Text(error).font(.callout).foregroundStyle(.red).textSelection(.enabled)
            } else if !model.reviewNotice.isEmpty {
                Label(model.reviewNotice, systemImage: "checkmark.circle")
                    .font(.callout).foregroundStyle(.tint)
            }
            if includesAnimals {
                if let error = animals.error, model.animalToEdit == nil {
                    Text(error).font(.callout).foregroundStyle(.red).textSelection(.enabled)
                    Button("Reload animal groups") { Task { try? await model.refreshAnimals() } }
                        .disabled(animals.loading)
                } else if animals.loading && animals.snapshot == nil {
                    ProgressView("Opening animal groups…").controlSize(.small)
                }
            }
            if !ordered.isEmpty {
                HStack {
                    Picker("Group filter", selection: $scope) {
                        ForEach(Scope.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                    }.pickerStyle(.segmented).labelsHidden().frame(maxWidth: 340)
                    Spacer()
                    TextField(
                        "Search people and pets", text: $query,
                        prompt: Text("Search by name or animal type")
                    )
                    .textFieldStyle(.roundedBorder).frame(maxWidth: 260)
                }
            }
        }
        .padding(.horizontal, 24)
        .padding(.vertical, 18)
    }

    private var selectionBar: some View {
        VStack(spacing: 0) {
            Divider()
            HStack {
                Text(
                    conflicting
                        ? "These groups cannot be merged together."
                        : "\(selected.count) groups selected"
                )
                .font(.callout).foregroundStyle(.secondary)
                Spacer()
                Button("Review merge", action: reviewMerge)
                    .buttonStyle(.borderedProminent)
                    .disabled(selected.count < 2 || conflicting || !selectionAllowed)
            }.padding(18)
        }.background(Color(nsColor: .controlBackgroundColor))
    }

    private func reviewMerge() {
        model.openFeedbackMerge(selectedGroups)
    }
    private func clearSelection() {
        selecting = false
        selected.removeAll()
    }
    private func selectOrOpen(_ identity: FeedbackIdentity) {
        if selecting {
            if selected.remove(identity.id) == nil { selected.insert(identity.id) }
        } else {
            switch identity {
            case .person(let person): model.openPersonReview(person)
            case .animal(let animal): model.openAnimalReview(animal)
            }
        }
    }
}

struct PersonReviewView: View, Equatable {
    let model: AtlasModel
    let person: Person
    @ObservedObject private var review: FaceReviewState
    @State private var name = ""
    @State private var owner = false
    @State private var editedName = false
    @State private var editedOwner = false
    @State private var selected: Set<String>
    @State private var ranking: MergeSuggestionResponse?
    @State private var bestFaces: [String: String] = [:]
    @State private var browse = MergeBrowseIndex()
    @State private var loading = true
    @State private var rankingUnavailable = false
    /// Latest ranking load; only it may clear `loading`, even when cancelled.
    @State private var rankingGeneration = 0
    @State private var query = ""
    @State private var limit = 36
    @State private var faceLimit = 36
    @State private var showingPhotos = false
    @State private var showingSingles = false

    init(model: AtlasModel, person: Person) {
        self.model = model
        self.person = person
        review = model.faceReview
        let initial = model.preselectedMergeGroups
        _selected = State(initialValue: initial)
        let merging = review.people.filter { initial.contains($0.id) }
        _name = State(
            initialValue: person.label ?? merging.first(where: { $0.label != nil })?.label ?? "")
        _owner = State(initialValue: person.owner || merging.contains(where: \.owner))
    }

    static func == (left: Self, right: Self) -> Bool {
        left.model === right.model && left.person == right.person
    }

    private var primary: Person { review.people.first(where: { $0.id == person.id }) ?? person }
    private var trimmedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var canSave: Bool {
        review.canSave && !conflictingSelection && trimmedName.unicodeScalars.count <= 120
            && (!selected.isEmpty || trimmedName != (primary.label ?? "") || owner != primary.owner)
    }
    private var conflictingSelection: Bool {
        selected.contains { id in
            browse.byID[id].map { !selected.isDisjoint(with: $0.differentFrom) } ?? false
        }
    }
    private var hasDifferentNames: Bool {
        let names = ([primary] + selected.compactMap { browse.byID[$0] }).compactMap(\.label)
            .map { $0.lowercased() }
        return Set(names).count > 1
    }

    var body: some View {
        VStack(spacing: 0) {
            identityFields
            Divider()
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 16) {
                    groupPhotos
                    if !browse.eligible.isEmpty { matchingGroups }
                }
                .padding(22)
            }
            saveBar
        }
        .frame(width: 850, height: 690)
        .background(Color(nsColor: .windowBackgroundColor))
        .onChange(of: review.people, initial: true) { _, _ in updateBrowse() }
        .task(id: primary.faces.map(\.id)) { await loadRanking() }
        .onChange(of: query) { _, _ in limit = 36 }
    }

    private var identityFields: some View {
        HStack(alignment: .center, spacing: 24) {
            FaceGroupPreview(person: primary).equatable().frame(width: 195)
            VStack(alignment: .leading, spacing: 9) {
                Text("Review person").font(.title2.weight(.semibold))
                TextField(
                    "Name or nickname",
                    text: Binding(
                        get: { name },
                        set: {
                            name = $0
                            editedName = true
                        }
                    )
                ).textFieldStyle(.roundedBorder)
                if let suggested = primary.suggestedName, trimmedName != suggested {
                    Button("Use Google Photos name “\(suggested)”") {
                        name = suggested
                        editedName = true
                    }.buttonStyle(.link).font(.caption)
                }
                Toggle(
                    "This is me",
                    isOn: Binding(
                        get: { owner },
                        set: {
                            owner = $0
                            editedOwner = true
                        }
                    )
                ).toggleStyle(.checkbox)
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(22)
    }

    private var groupPhotos: some View {
        DisclosureGroup("Photos in this group", isExpanded: $showingPhotos) {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 88), spacing: 12)], spacing: 12) {
                ForEach(primary.faces.prefix(faceLimit)) { face in
                    VStack(spacing: 6) {
                        FaceThumbnail(face: face, size: 78).equatable()
                        if primary.faces.count > 1 {
                            Button("Separate") {
                                model.editIdentity("split", ["face": face.id], dismissReview: false)
                            }.font(.caption).disabled(!review.canSave)
                        }
                    }
                }
            }.padding(.vertical, 10)
            if primary.faces.count > faceLimit { Button("Show more photos") { faceLimit += 36 } }
        }
        .font(.callout)
    }

    private var matchingGroups: some View {
        VStack(alignment: .leading, spacing: 13) {
            HStack(alignment: .firstTextBaseline) {
                Text("Select matching groups").font(.headline)
                Spacer()
                TextField("Search groups", text: $query, prompt: Text("Search by name"))
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 215)
            }
            if loading {
                Text("Finding closest matches…").font(.callout).foregroundStyle(.secondary)
            } else if rankingUnavailable {
                Text("Match ranking is unavailable. You can still select groups.").font(.callout)
                    .foregroundStyle(.secondary)
            }
            if query.isEmpty && !browse.recommended.isEmpty {
                Text("Suggested matches").font(.subheadline.weight(.semibold))
                cards(browse.recommended)
            }
            let other = browse.search(query)
            // Single-photo groups are folded away unless searched for or opened.
            let shown =
                query.isEmpty && !showingSingles ? other.filter { $0.distinctAssets > 1 } : other
            let folded = other.count - shown.count
            if !shown.isEmpty {
                Text(query.isEmpty ? "Other groups" : "Search results")
                    .font(.subheadline.weight(.semibold))
                cards(Array(shown.prefix(limit)))
                if shown.count > limit { Button("Show more groups") { limit += 36 } }
            }
            if folded > 0 {
                Button(
                    folded == 1
                        ? "Show 1 group with a single photo"
                        : "Show \(folded) groups with a single photo"
                ) {
                    showingSingles = true
                }
            }
            if other.isEmpty && !query.isEmpty {
                Text("No matching names").foregroundStyle(.secondary)
            }
        }
    }

    private func cards(_ people: [Person]) -> some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 220), spacing: 12)], spacing: 12) {
            ForEach(people) { group in
                MergeGroupCard(
                    person: group, preferredFace: bestFaces[group.id],
                    selected: selected.contains(group.id),
                    incompatible: !selected.contains(group.id)
                        && !selected.isDisjoint(with: group.differentFrom),
                    enabled: review.allowed,
                    toggle: { toggle(group.id) },
                    reject: review.canSave
                        ? {
                            model.editIdentity(
                                "reject", ["left": primary.id, "right": group.id],
                                dismissReview: false)
                        } : nil,
                    hide: { model.hidePerson(group) }
                ).equatable()
            }
        }
    }

    private var saveBar: some View {
        VStack(alignment: .leading, spacing: 0) {
            Divider()
            VStack(alignment: .leading, spacing: 10) {
                if !selected.isEmpty {
                    ScrollView(.horizontal) {
                        HStack(spacing: 8) {
                            ForEach(browse.eligible.filter { selected.contains($0.id) }) { group in
                                Button {
                                    toggle(group.id)
                                } label: {
                                    HStack(spacing: 6) {
                                        if let face = group.faces.first {
                                            FaceThumbnail(face: face, size: 25).equatable()
                                        }
                                        Text(group.label ?? "Unnamed person").lineLimit(1)
                                        Image(systemName: "xmark.circle.fill").foregroundStyle(
                                            .secondary)
                                    }
                                    .font(.caption)
                                    .padding(5)
                                    .background(.quaternary, in: Capsule())
                                }
                                .buttonStyle(.plain)
                                .disabled(!review.allowed)
                                .help("Remove from the merge")
                            }
                        }
                    }.scrollIndicators(.never)
                }
                if let error = review.error {
                    Text(error).font(.callout).foregroundStyle(.red).textSelection(.enabled)
                } else if conflictingSelection {
                    Text("Some selected groups were marked as different people.")
                        .font(.callout).foregroundStyle(.secondary)
                } else if hasDifferentNames {
                    Text("Selected groups have different names. Check the name to keep.")
                        .font(.callout).foregroundStyle(.secondary)
                }
                HStack(spacing: 10) {
                    if !selected.isEmpty {
                        Text("\(selected.count + 1) groups will be merged")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Discard changes") { model.personToEdit = nil }
                        .keyboardShortcut(.cancelAction)
                        .disabled(review.busy)
                    Button(selected.isEmpty ? "Save changes" : "Merge and save") {
                        model.savePersonReview(
                            keep: primary.id, merging: selected, name: trimmedName, owner: owner)
                    }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canSave)
                }
            }.padding(16)
        }.background(Color(nsColor: .controlBackgroundColor))
    }

    private func toggle(_ id: String) {
        if selected.remove(id) == nil { selected.insert(id) }
        updateDraftDefaults()
    }

    private func updateDraftDefaults() {
        let merging = review.people.filter { selected.contains($0.id) }
        if !editedName {
            name = primary.label ?? merging.first(where: { $0.label != nil })?.label ?? ""
        }
        if !editedOwner { owner = primary.owner || merging.contains(where: \.owner) }
    }

    private func updateBrowse() {
        browse = MergeBrowseIndex(
            people: review.people, primary: primary,
            recommendedIDs: ranking?.suggestions.map(\.personId) ?? [],
            rankedIDs: ranking?.ranked.map(\.personId) ?? [])
        selected.formIntersection(browse.byID.keys)
        updateDraftDefaults()
    }

    private func loadRanking() async {
        rankingGeneration += 1
        let generation = rankingGeneration
        loading = true
        rankingUnavailable = false
        defer { if rankingGeneration == generation { loading = false } }
        do {
            let response = try await model.mergeCandidates(for: primary.id)
            guard !Task.isCancelled else { return }
            ranking = response
            bestFaces = Dictionary(
                response.ranked.map { ($0.personId, $0.candidateFace) },
                uniquingKeysWith: { first, _ in first })
            // Suggestions start unticked: a wrong tick merges two people,
            // while a missed one only costs a click. Same-name groups are
            // listed first among the suggestions.
            updateBrowse()
        } catch {
            guard !Task.isCancelled else { return }
            rankingUnavailable = true
        }
    }
}

/// Equatable cards leave unchanged face previews alone during selection.
struct MergeGroupCard: View, Equatable {
    let person: Person
    let preferredFace: String?
    let selected: Bool
    let incompatible: Bool
    let enabled: Bool
    var showsCheckbox = true
    let toggle: () -> Void
    var reject: (() -> Void)?
    var hide: (() -> Void)?

    static func == (left: Self, right: Self) -> Bool {
        left.person == right.person && left.preferredFace == right.preferredFace
            && left.selected == right.selected && left.incompatible == right.incompatible
            && left.enabled == right.enabled && left.showsCheckbox == right.showsCheckbox
            && (left.reject != nil) == (right.reject != nil)
            && (left.hide != nil) == (right.hide != nil)
    }

    var body: some View {
        Button(action: toggle) {
            FaceGroupPreview(person: person, preferredFace: preferredFace)
                .equatable()
                .padding(12)
                .padding(.top, 15)
                .frame(maxWidth: .infinity)
                .background(
                    selected ? Color.accentColor.opacity(0.12) : Color.secondary.opacity(0.07),
                    in: RoundedRectangle(cornerRadius: 12)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 12).strokeBorder(
                        selected ? Color.accentColor : Color.secondary.opacity(0.12),
                        lineWidth: selected ? 2 : 1
                    )
                )
                .overlay(alignment: .topTrailing) {
                    if showsCheckbox {
                        Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                            .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                            .padding(8)
                            .accessibilityHidden(true)
                    }
                }
        }
        .buttonStyle(.plain)
        .disabled(!enabled || incompatible)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .help(
            incompatible
                ? "Marked as a different person from a selected group"
                : showsCheckbox ? "Select group" : "Review person"
        )
        .overlay(alignment: .topTrailing) {
            if !showsCheckbox, let hide {
                HidePersonButton(action: hide).padding(7).disabled(!enabled)
            }
        }
        .contextMenu {
            if let reject {
                Button("Different person", action: reject).disabled(
                    !enabled || selected || incompatible)
            }
            if showsCheckbox, let hide { Button("Ignore group", action: hide).disabled(!enabled) }
        }
    }
}
