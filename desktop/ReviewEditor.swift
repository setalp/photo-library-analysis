import SwiftUI

struct ReviewEditor: View {
    @ObservedObject var model: AtlasModel
    @ObservedObject var draft: ReviewDraft
    @State private var expanded = false
    @State private var query = ""
    @State private var confirming = false
    @State private var comparing: FeedbackIdentity?
    @State private var otherLimit = 24
    @State private var facesLimit = 36
    @State private var likelyLimit = 12
    @State private var possibleLimit = 12
    private var saveTitle: String { draft.selected.isEmpty ? "Save" : "Merge & save" }
    private var canSave: Bool { model.canChangeReview && !model.savingIgnores && draft.canSave }
    private var needsConfirmation: Bool {
        !draft.selected.isEmpty && ([draft.primary] + draft.selected).contains(where: \.isNamed)
    }
    private var confirmMessage: String {
        let names = ([draft.primary] + draft.selected).filter(\.isNamed).map(\.displayName).joined(
            separator: ", ")
        let label =
            draft.trimmed.isEmpty
            ? "The combined group will have no name."
            : "The combined name will be “\(draft.trimmed)”."
        return "This includes \(names). \(label)"
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header.padding(20)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if draft.original.faces.count > 1 { separations }
                    if draft.ranking {
                        HStack {
                            ProgressView().controlSize(.small)
                            Text("Finding matches…")
                        }.foregroundStyle(.secondary)
                    } else if let error = draft.rankingError {
                        HStack {
                            Text("Couldn’t refresh matches. \(error)").foregroundStyle(.secondary)
                            Button("Reload") { Task { await model.refresh() } }
                        }
                    }
                    let hidden = Set(draft.dismissed.map(\.id))
                    let likely = draft.matches.likely.filter { !hidden.contains($0.id) }
                    let possible = draft.matches.possible.filter { !hidden.contains($0.id) }
                    let remaining = draft.matches.others.filter {
                        !hidden.contains($0.id) && $0.matches(query)
                    }
                    if !likely.isEmpty {
                        section("Likely matches", items: likely, limit: $likelyLimit)
                    }
                    if !possible.isEmpty {
                        section("More possible matches", items: possible, limit: $possibleLimit)
                    }
                    Divider()
                    HStack {
                        Text(draft.primary.domain == .person ? "Other people" : "Other animals")
                            .font(.headline)
                        Spacer()
                        TextField("Search other groups by name", text: $query).textFieldStyle(
                            .roundedBorder
                        ).frame(width: 230)
                    }
                    section("", items: remaining, limit: $otherLimit)
                    if remaining.isEmpty && !draft.ranking {
                        Text("No other matching groups").foregroundStyle(.secondary)
                    }
                }.padding(20)
            }.frame(maxWidth: .infinity, maxHeight: .infinity).disabled(
                model.reviewBusy || draft.invalid)
        }
        .frame(minWidth: 740, idealWidth: 850, minHeight: 530, idealHeight: 675)
        .background(.background)
        .onChange(of: query) { otherLimit = 24 }
        .onChange(of: draft.revision) {
            confirming = false
            if let row = comparing, !row.sameSubject(as: model.catalog?.byID[row.id]) {
                comparing = nil
            }
        }
        .onChange(of: draft.invalid) { if draft.invalid { comparing = nil } }
        .confirmationDialog("Merge named groups?", isPresented: $confirming) {
            Button("Merge & save") { if canSave { model.saveReview(draft) } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(confirmMessage)
        }
        .sheet(item: $comparing) { row in
            CompareGroups(model: model, draft: draft, row: row)
        }
    }
    private var header: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 20) {
                VStack(spacing: 6) {
                    ReviewSamples(model: model, row: draft.primary)
                    Text(photoCountText(draft.primary.photoCount)).font(.caption).foregroundStyle(
                        .secondary)
                }
                VStack(alignment: .leading, spacing: 5) {
                    Text(draft.primary.domain == .person ? "Full name" : "Pet’s name").font(
                        .headline)
                    TextField("Add name", text: $draft.name).textFieldStyle(.roundedBorder)
                    if let name = draft.primary.suggestion, draft.primary.label == nil,
                        draft.name.isEmpty
                    {
                        Button("Use “\(name)” from Google Photos") { draft.name = name }
                            .buttonStyle(.link)
                    }
                    if draft.ambiguous {
                        Menu("Choose a name to keep") {
                            ForEach(draft.inherited.sorted(), id: \.self) { name in
                                Button(name) { draft.name = name }
                            }
                            Button("Clear name") { draft.name = "" }
                        }.controlSize(.small)
                    }
                    if draft.includesOwner || (draft.original.isOwner && !draft.selected.isEmpty) {
                        Label("This is me", systemImage: "checkmark.circle.fill")
                    } else if draft.showsOwner {
                        Toggle("This is me", isOn: $draft.owner).toggleStyle(.checkbox)
                    }
                    if draft.trimmed.count > 120 {
                        Text("Use at most 120 characters.").foregroundStyle(.red)
                    }
                }.disabled(model.reviewBusy || draft.invalid)
                VStack(spacing: 10) {
                    Button(model.reviewBusy ? "Saving…" : saveTitle) {
                        if needsConfirmation { confirming = true } else { model.saveReview(draft) }
                    }.keyboardShortcut(.defaultAction).disabled(!canSave).controlSize(.large)
                    Button("Cancel") { model.cancelReview() }.buttonStyle(.link).keyboardShortcut(
                        .cancelAction
                    ).disabled(model.reviewBusy)
                }.frame(minWidth: 115)
            }
            HStack(spacing: 12) {
                Text(
                    "\(draft.selected.count+1) \(draft.selected.isEmpty ? "group" : "groups") · \(photoCountText(draft.count))"
                ).fontWeight(.medium)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(spacing: 12) {
                        ForEach(draft.selected) { group in
                            Button {
                                draft.toggle(group)
                            } label: {
                                ReviewImage(
                                    model: model, group: group,
                                    photo: group.samples(limit: 1).first, size: 32, portrait: true
                                )
                                .overlay(alignment: .topTrailing) {
                                    Image(systemName: "xmark.circle.fill").font(.caption)
                                        .background(.background, in: Circle())
                                }
                            }.buttonStyle(.plain).help("Remove \(group.displayName) from merge")
                        }
                    }
                }.frame(height: 36)
                if !draft.dismissed.isEmpty {
                    Button("Undo dismissal") { draft.undoDismissal() }.buttonStyle(.link)
                }
            }.disabled(model.reviewBusy || draft.invalid)
            if draft.invalid {
                Text(
                    "This group changed or is no longer available. Cancel and open the current group to review it."
                ).foregroundStyle(.red)
            } else if draft.changed {
                HStack {
                    Text("Some choices no longer apply. Check the remaining groups before saving.")
                    Button("I’ve checked") { draft.changed = false }
                }
            }
            if model.reviewFailure != nil || model.savingIgnores { ReviewStatus(model: model) }
        }
    }
    private var separations: some View {
        DisclosureGroup(isExpanded: $expanded) {
            VStack(alignment: .leading) {
                Text(
                    "Separate any face that belongs to someone else. Keep at least one face in this group."
                ).foregroundStyle(.secondary)
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 84))]) {
                    ForEach(draft.original.faces.prefix(facesLimit)) { face in
                        let removed = draft.separate.contains(face.id)
                        Button {
                            draft.toggleFace(face)
                            model.updateDraft()
                        } label: {
                            VStack {
                                ReviewImage(
                                    model: model, group: draft.original,
                                    photo: .init(
                                        domain: .person, key: face.id, asset: face.asset,
                                        embedded: face.thumbnail), size: 76
                                ).opacity(removed ? 0.4 : 1)
                                Text(removed ? "Put back" : "Separate").font(.caption)
                            }
                        }.buttonStyle(.plain).disabled(!removed && draft.primary.faces.count < 2)
                    }
                }
                if draft.original.faces.count > facesLimit {
                    Button("Load more") { facesLimit += 36 }
                }
            }.padding(.top, 10)
        } label: {
            Text(
                draft.separate.isEmpty
                    ? "Photos in this group"
                    : "Photos in this group · \(draft.separate.count) separated")
        }
    }
    private func section(_ title: String, items: [FeedbackIdentity], limit: Binding<Int>)
        -> some View
    {
        VStack(alignment: .leading, spacing: 12) {
            if !title.isEmpty { Text(title).font(.headline) }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 222), spacing: 12)], spacing: 12) {
                ForEach(items.prefix(limit.wrappedValue)) { row in
                    let pair = draft.matches.pairs[row.key]
                    let selected = draft.contains(row)
                    let compatible = selected || draft.compatible(row)
                    MatchCard(
                        model: model, row: row, preferred: pair?.candidateFace, selected: selected,
                        compatible: compatible,
                        reason: pair?.sameGooglePhotosName == true
                            ? "Same Google Photos name"
                            : (title.isEmpty ? row.suggestion : "Similar appearance"),
                        toggle: { draft.toggle(row) }, dismiss: { draft.dismiss(row) },
                        compare: { comparing = row })
                }
            }
            if items.count > limit.wrappedValue { Button("Load more") { limit.wrappedValue += 24 } }
        }
    }
}

struct MatchCard: View {
    let model: AtlasModel
    let row: FeedbackIdentity
    let preferred: String?
    let selected: Bool
    let compatible: Bool
    let reason: String?
    let toggle: () -> Void
    let dismiss: () -> Void
    let compare: () -> Void
    var body: some View {
        Button(action: toggle) {
            VStack(alignment: .leading, spacing: 7) {
                ReviewSamples(model: model, row: row, preferred: preferred, size: 50).frame(
                    maxWidth: .infinity)
                HStack(spacing: 7) {
                    Image(systemName: selected ? "checkmark.square.fill" : "square")
                        .foregroundStyle(selected ? Color.accentColor : .secondary)
                    Text(
                        (row.isNamed ? row.displayName + " · " : "")
                            + photoCountText(row.photoCount)
                    ).lineLimit(1).fontWeight(.semibold)
                }
                Text(compatible ? (reason ?? " ") : "Conflicts with a selected group")
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1).padding(.trailing, 18)
            }.padding(12).frame(maxWidth: .infinity).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!compatible)
        .background(
            selected ? Color.accentColor.opacity(0.09) : .clear,
            in: RoundedRectangle(cornerRadius: 12)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 12).stroke(
                selected ? Color.accentColor : Color.secondary.opacity(0.2),
                lineWidth: selected ? 2 : 1)
        }
        .overlay(alignment: .topTrailing) {
            ReviewIcon(symbol: "xmark", title: "Dismiss incorrect match", action: dismiss).padding(
                4)
        }
        .overlay(alignment: .bottomTrailing) {
            ReviewIcon(
                symbol: "arrow.up.left.and.arrow.down.right", title: "Compare side by side",
                action: compare
            ).padding(4)
        }
    }
}

private struct CompareGroups: View {
    let model: AtlasModel
    @ObservedObject var draft: ReviewDraft
    let row: FeedbackIdentity
    @Environment(\.dismiss) private var close
    var body: some View {
        let pair = draft.matches.pairs[row.key]
        VStack(spacing: 20) {
            HStack(alignment: .top, spacing: 20) {
                column(draft.primary, pair?.referenceFace)
                column(row, pair?.candidateFace)
            }
            HStack {
                Button("Close") { close() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button(draft.contains(row) ? "Remove from merge" : "Select for merge") {
                    draft.toggle(row)
                    close()
                }
                .disabled(!draft.contains(row) && !draft.compatible(row))
            }
        }.padding(24)
    }
    private func column(_ item: FeedbackIdentity, _ preferred: String?) -> some View {
        VStack {
            Text(item.displayName).font(.headline)
            Text(photoCountText(item.photoCount)).foregroundStyle(.secondary)
            ReviewImage(
                model: model, group: item,
                photo: item.samples(preferred: preferred, limit: 1).first, size: 248)
            ReviewSamples(model: model, row: item, preferred: preferred, size: 76)
        }.frame(width: 256)
    }
}
