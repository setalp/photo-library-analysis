import SwiftUI

func photoCountText(_ count: Int) -> String { "\(count) \(count == 1 ? "photo" : "photos")" }

struct ReviewIcon: View {
    let symbol: String
    let title: String
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Image(systemName: symbol).font(.system(size: 11, weight: .medium)).frame(
                width: 24, height: 24
            )
            .background(.background, in: Circle())
            .overlay(Circle().stroke(.secondary.opacity(0.25)))
        }.buttonStyle(.plain).accessibilityLabel(title).help(title)
    }
}

struct FaceFeedbackWindow: View {
    @ObservedObject var model: AtlasModel
    @Environment(\.dismissWindow) private var dismiss
    var body: some View {
        VStack(spacing: 0) {
            if let catalog = model.catalog {
                if model.showingReviewSummary {
                    ReviewSummary(model: model, catalog: catalog)
                } else {
                    ReviewGallery(model: model, catalog: catalog)
                }
            } else if let message = model.reviewFailure ?? model.error {
                ContentUnavailableView {
                    Label("Couldn’t load feedback", systemImage: "exclamationmark.triangle")
                } description: {
                    Text(message)
                } actions: {
                    Button("Reload") { Task { await model.refresh() } }
                }
            } else {
                ProgressView("Loading groups…")
            }
        }
        .frame(minWidth: 700, maxWidth: .infinity, minHeight: 600, maxHeight: .infinity)
        .background(.background)
        .sheet(item: $model.draft) { draft in
            ReviewEditor(model: model, draft: draft)
                .interactiveDismissDisabled()
        }
        .onChange(of: model.pilotState) { _, state in
            if state != .awaitingFaceReview { dismiss(id: "face-feedback") }
        }
        .task {
            if model.catalog == nil && !model.refreshing { await model.refresh() }
        }
    }
}

struct ReviewStatus: View {
    @ObservedObject var model: AtlasModel
    var body: some View {
        if let failure = model.reviewFailure {
            HStack {
                Text(failure).foregroundStyle(.red).lineLimit(3).help(failure)
                Spacer()
                Button("Reload") {
                    model.reviewFailure = nil
                    Task { await model.refresh() }
                }.disabled(model.reviewBusy || model.savingIgnores)
            }.font(.callout)
        }
        // One rapid hide may fail and a different one can still succeed.
        if model.savingIgnores {
            Text("Hiding groups…").foregroundStyle(.secondary)
        } else if !model.reviewNotice.isEmpty
            && (model.reviewFailure == nil || model.inlineUndo?.hide == true)
        {
            HStack {
                Text(model.reviewNotice)
                if let undo = model.inlineUndo {
                    Button(model.inlineUndoTitle) { model.undoReview(undo) }
                        .buttonStyle(.link).disabled(!model.canChangeReview || model.draft != nil)
                }
            }.font(.callout)
        }
    }
}

struct ReviewGallery: View {
    @ObservedObject var model: AtlasModel
    let catalog: ReviewCatalog
    @State private var search = ""
    @State private var hidden = false
    @State private var selecting = false
    @State private var selection: [FeedbackIdentity] = []
    @State private var limit = 60
    private var filtered: [FeedbackIdentity] {
        (hidden ? catalog.hidden : catalog.visible).filter {
            !model.pendingHides.contains($0.id) && $0.matches(search)
        }
    }
    private var menu: some View {
        Menu {
            Button(hidden ? "Show gallery" : "Hidden (\(catalog.hidden.count))") {
                hidden.toggle()
                search = ""
                limit = 60
            }
            if !hidden {
                Button("Select groups to merge") { selecting = true }
            }
            Divider()
            ForEach([ReviewDomain.person, .animal], id: \.self) { domain in
                let undo = ReviewUndo(domain, in: catalog.snapshot)
                Button(
                    "Undo last \(domain == .person ? "person" : "animal") \(undo?.hide == true ? "hide" : "edit")"
                ) {
                    if let undo { model.undoReview(undo) }
                }.disabled(undo == nil || model.savingIgnores || !model.canChangeReview)
            }
            Divider()
            Button("Reload") { Task { await model.refresh() } }
        } label: {
            Image(systemName: "ellipsis.circle").font(.title3)
        }
        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize().accessibilityLabel(
            "Gallery options")
    }
    var body: some View {
        let rows = filtered
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text(hidden ? "Hidden" : "People and animals").font(
                        .system(size: 25, weight: .bold))
                    Spacer()
                    TextField("Search by name", text: $search).textFieldStyle(.roundedBorder).frame(
                        width: 188)
                }
                Text(
                    hidden
                        ? "Restore a group to include it in the gallery and possible matches."
                        : "Give the full name for yourself and everyone important across different phases in your life, including pets."
                )
                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                HStack {
                    Text(
                        "\(rows.count) \(rows.count == 1 ? "group" : "groups") · Most photos first"
                    ).foregroundStyle(.secondary).font(.callout)
                    Spacer()
                    if model.reviewFailure == nil { ReviewStatus(model: model) }
                    if selecting {
                        Text("\(selection.count) selected")
                        Button("Cancel") {
                            selecting = false
                            selection = []
                        }
                    } else if hidden {
                        Button("Back to gallery") {
                            hidden = false
                            search = ""
                            limit = 60
                        }
                    } else {
                        menu
                    }
                }.frame(minHeight: 25)
                if model.reviewFailure != nil { ReviewStatus(model: model) }
            }.padding(.horizontal, 24).padding(.vertical, 17)
            Divider()
            ScrollView {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 148), spacing: 12)], spacing: 20) {
                    ForEach(rows.prefix(limit)) { row in
                        let selected = selection.contains { $0.id == row.id }
                        let allowed =
                            !selecting || selected
                            || selection.allSatisfy { $0.canMerge(with: row) }
                        GalleryTile(
                            model: model, row: row, hidden: hidden, selecting: selecting,
                            selected: selected
                        ) {
                            if !selecting {
                                model.openReview(row)
                            } else if selected {
                                selection.removeAll { $0.id == row.id }
                            } else {
                                selection.append(row)
                            }
                        }.disabled(
                            !allowed || !model.canChangeReview || (hidden && model.savingIgnores)
                        )
                        .opacity(allowed ? 1 : 0.42)
                    }
                }.padding(.horizontal, 20).padding(.vertical, 22)
                if rows.count > limit { Button("Load more") { limit += 60 }.padding(.bottom, 22) }
                if rows.isEmpty {
                    Text(
                        search.isEmpty
                            ? (hidden ? "No hidden groups" : "No visible groups")
                            : "No matching groups"
                    )
                    .foregroundStyle(.secondary).padding(36)
                }
            }.frame(maxWidth: .infinity, maxHeight: .infinity).id(hidden)
            Divider()
            HStack(spacing: 14) {
                if let owner = catalog.owner {
                    ReviewImage(
                        model: model, group: owner, photo: owner.samples(limit: 1).first, size: 38,
                        portrait: true)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text(catalog.counts).fontWeight(.semibold)
                    Text(footer).font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
                if selecting {
                    Button("Merge selected…") {
                        if let first = selection.first {
                            model.openReview(first, merging: Array(selection.dropFirst()))
                            selecting = false
                            selection = []
                        }
                    }.disabled(selection.count < 2 || !model.canChangeReview)
                } else if !hidden {
                    Button("Continue") { model.showingReviewSummary = true }.disabled(
                        !model.canFinishFaceReview)
                }
            }.controlSize(.large).padding(.horizontal, 20).padding(.vertical, 14)
        }
        .onChange(of: search) { limit = 60 }
        .onChange(of: catalog.snapshot.token) {
            let previous = selection
            selection = []
            for old in previous {
                if let row = catalog.byID[old.id], old.sameSubject(as: row),
                    selection.allSatisfy({ $0.canMerge(with: row) })
                {
                    selection.append(row)
                }
            }
            if previous.count != selection.count {
                model.reviewFailure = "Some selected groups changed. Check the selection again."
            }
        }
    }
    private var footer: String {
        if selecting { return "Choose groups of the same person or pet." }
        if model.continuesWithoutOwner {
            return "No faces found. The report will have no named connections."
        }
        if !model.ownerChosen { return "Mark one person as “This is me” to continue." }
        return "You can leave the rest unnamed."
    }
}

private struct GalleryTile: View {
    let model: AtlasModel
    let row: FeedbackIdentity
    let hidden: Bool
    let selecting: Bool
    let selected: Bool
    let open: () -> Void
    var body: some View {
        VStack(spacing: 5) {
            Button(action: open) {
                VStack(spacing: 5) {
                    ReviewImage(
                        model: model, group: row, photo: row.samples(limit: 1).first, size: 112,
                        portrait: true
                    )
                    .overlay(alignment: .topTrailing) {
                        if selecting {
                            Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                                .font(.title2).foregroundStyle(Color.accentColor).background(
                                    .background, in: Circle())
                        }
                    }.padding(.bottom, 4)
                    Text(row.isNamed ? row.displayName : row.suggestion ?? "Add name")
                        .fontWeight(.semibold).foregroundStyle(
                            row.isNamed ? Color.accentColor : .primary
                        )
                        .lineLimit(1)
                    let hint =
                        row.isOwner
                        ? "You · " : (row.suggestion != nil && !row.isNamed ? "Suggested · " : "")
                    Text(hint + photoCountText(row.photoCount)).font(.caption).foregroundStyle(
                        .secondary)
                }.frame(width: 144).contentShape(Rectangle())
            }.buttonStyle(.plain).disabled(hidden)
            if hidden { Button("Restore") { model.restore(row) } }
        }
        .overlay(alignment: .topTrailing) {
            if !hidden && !selecting && !row.isNamed {
                ReviewIcon(symbol: "xmark", title: "Hide group") { model.hide(row) }.padding(
                    .trailing, 9)
            }
        }
    }
}

struct ReviewSummary: View {
    @ObservedObject var model: AtlasModel
    let catalog: ReviewCatalog
    @State private var confirming = false
    var body: some View {
        VStack(alignment: .leading, spacing: 15) {
            Text("Review your choices").font(.system(size: 25, weight: .bold))
            Text(catalog.counts).foregroundStyle(.secondary)
            ReviewStatus(model: model)
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(catalog.included) { row in
                        HStack(spacing: 14) {
                            ReviewImage(
                                model: model, group: row, photo: row.samples(limit: 1).first,
                                size: 46, portrait: true)
                            VStack(alignment: .leading, spacing: 5) {
                                Text(row.displayName).fontWeight(.semibold)
                                Text((row.isOwner ? "You · " : "") + photoCountText(row.photoCount))
                                    .font(.callout).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("Edit") { model.openReview(row) }.disabled(
                                !model.canChangeReview)
                        }.padding(13)
                        Divider()
                    }
                }
            }.frame(maxHeight: .infinity)
            if model.continuesWithoutOwner {
                Label(
                    "No faces were found in the sampled photos that could be read. Without an owner the report will have no named connections, including pets.",
                    systemImage: "exclamationmark.triangle"
                ).foregroundStyle(.orange)
            } else if !model.ownerChosen {
                Text("Go back and mark one person as “This is me” before continuing.")
            }
            Text(
                model.continuesWithoutOwner
                    ? "Once analysis resumes, you can’t change the names or groups for this run."
                    : "These are the groups included in your report. Once analysis resumes, you can’t change the names or groups for this run."
            )
            HStack {
                Button {
                    model.showingReviewSummary = false
                } label: {
                    Label("Back to gallery", systemImage: "chevron.left")
                }
                .disabled(model.analysisActive)
                Spacer()
                if model.analysisActive { ProgressView().controlSize(.small) }
                Button("Continue analysis") {
                    if model.continuesWithoutOwner {
                        confirming = true
                    } else {
                        model.finishFaceReview(expected: catalog.snapshot.token)
                    }
                }.disabled(!model.canFinishFaceReview)
            }.controlSize(.large)
        }.padding(26)
            .confirmationDialog("Continue without an owner?", isPresented: $confirming) {
                Button("Continue without an owner") {
                    model.finishFaceReview(expected: catalog.snapshot.token)
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text(
                    "The report will have no named connections. You can start a new run with a larger sample to look for more faces."
                )
            }
            .onChange(of: catalog.snapshot.token) { confirming = false }
    }
}
