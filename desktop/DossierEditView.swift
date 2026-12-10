import Foundation
import SwiftUI

struct DossierEditSelection: Identifiable {
    let id = UUID()
    var action: String
    var finding: DossierPrediction? = nil
    var entity: String? = nil
    var source: String? = nil
    var restore = false
}

private struct DossierEditContext: Decodable {
    let schemaVersion: String
    let basisHash: String
    let editRevision: String
    let prediction: DossierPrediction?
    let entities: [DossierEntity]
    let historical: Bool
    let exclusionNotice: String
}

struct DossierEditView: View {
    let workspace: URL
    let client: any EngineCalling
    let resources: EngineResources
    let modelDirectory: URL?
    let publication: DossierPublication
    let selection: DossierEditSelection
    let published: (String?) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var context: DossierEditContext?
    @State private var action = "confirm"
    @State private var text = ""
    @State private var subject = ""
    @State private var object = ""
    @State private var document = ""
    @State private var role = "partner_of"
    @State private var first = ""
    @State private var last = ""
    @State private var busy = false
    @State private var error: String?
    @State private var status: String?
    @State private var committed = false
    @State private var savedPublication: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text("Optional correction").font(.title2)
                Spacer()
                Button(committed ? "Done" : "Cancel") {
                    if committed { published(savedPublication) } else { dismiss() }
                }.disabled(busy)
            }
            if let context {
                if let current = context.prediction {
                    Text(current.wording).font(.headline).textSelection(.enabled)
                    ForEach(current.candidates.filter(\.leading)) { candidate in
                        let from =
                            context.entities.first { $0.id == candidate.subject.id }?.displayLabel
                            ?? "Saved identity"
                        let to = candidate.object.flatMap { object in
                            context.entities.first { $0.id == object.id }?.displayLabel
                        }
                        Text("\(from) — \(candidate.predicate.label)\(to.map { " → \($0)" } ?? "")")
                            .font(.subheadline)
                        if let value = candidate.value.label { Text(value).font(.subheadline) }
                    }
                    if !current.period.effective.label.isEmpty {
                        Text(current.period.effective.label).font(.caption).foregroundStyle(
                            .secondary)
                    }
                }
                if context.historical {
                    Text(
                        "This edits the current finding and creates a new report. The opened historical report stays unchanged."
                    )
                    .foregroundStyle(.secondary)
                }
                Form {
                    if selection.finding != nil && selection.source == nil {
                        Picker("Action", selection: $action) {
                            Text("Confirm").tag("confirm")
                            Text("Correct wording").tag("correct")
                            Text("Reject").tag("reject")
                            if context.prediction?.domain == "relationships" {
                                Text("Set directed relationship").tag("relationship")
                            }
                            if context.prediction?.domain == "places" {
                                Text("Set place role").tag("place_role")
                            }
                            Text("Assign document subject").tag("link_subject")
                        }
                    }
                    if ["correct", "reject", "rename"].contains(action) {
                        TextField(
                            action == "rename" ? "Name" : "Your correction or reason", text: $text,
                            axis: .vertical
                        )
                        .lineLimit(3...8)
                    }
                    if action == "relationship" {
                        Picker("From person", selection: $subject) {
                            ForEach(endpoints(context)) { Text($0.displayLabel).tag($0.id) }
                        }
                        Picker("Relationship", selection: $role) {
                            ForEach(relationshipRoles, id: \.rawValue) {
                                Text($0.label).tag($0.rawValue)
                            }
                        }
                        Picker("To person", selection: $object) {
                            ForEach(endpoints(context).filter { $0.id != subject }) {
                                Text($0.displayLabel).tag($0.id)
                            }
                        }
                    }
                    if action == "place_role" {
                        Picker("Person", selection: $subject) {
                            ForEach(endpoints(context)) { Text($0.displayLabel).tag($0.id) }
                        }
                        Picker("Place role", selection: $role) {
                            Text("Home").tag("lives_at")
                            Text("Workplace").tag("works_at_site")
                            Text("School / college").tag("studies_at_site")
                            Text("Visited").tag("visits")
                        }
                    }
                    if ["relationship", "place_role"].contains(action) {
                        TextField("From (YYYY, YYYY-MM or YYYY-MM-DD; optional)", text: $first)
                        TextField("Through (optional)", text: $last)
                    }
                    if action == "link_subject" {
                        Picker("Person named in documents", selection: $document) {
                            ForEach(context.entities.filter { $0.origin == .documentary }) {
                                Text($0.displayLabel).tag($0.id)
                            }
                        }
                        Picker("Face identity", selection: $subject) {
                            ForEach(context.entities.filter { $0.origin == .faceCluster }) {
                                Text($0.displayLabel).tag($0.id)
                            }
                        }
                        Text(
                            "Only fields belonging to the selected documentary person will be assigned."
                        ).font(.caption)
                    }
                    if action == "exclude" {
                        Text(
                            selection.restore
                                ? "Restore this source to active analysis?"
                                : "Exclude this source from active analysis?")
                        Text(context.exclusionNotice).foregroundStyle(.secondary)
                    }
                    if action == "undo" {
                        Text(
                            "Undo the most recent active dossier edit. Face grouping has a separate undo history."
                        )
                    }
                }.formStyle(.grouped).disabled(committed)
                if let error {
                    Text(error).foregroundStyle(.red)
                    Button("Reload current evidence") { Task { await loadContext() } }.disabled(
                        busy)
                }
                if let status { Text(status).foregroundStyle(.secondary) }
                HStack {
                    if busy { ProgressView().controlSize(.small) }
                    Spacer()
                    Button("Save and update report") { Task { await save(context) } }
                        .buttonStyle(.borderedProminent).disabled(busy || committed)
                }
            } else if let error {
                Text(error)
                Button("Retry") { Task { await loadContext() } }
            } else {
                ProgressView("Resolving current evidence…")
            }
        }.padding(24).frame(width: 650, height: 590)
            .task {
                action = selection.action
                await loadContext()
            }
            .onChange(of: action) { _, value in
                if value == "place_role" {
                    role = "visits"
                } else if value == "relationship" {
                    role = "partner_of"
                }
                if value == "link_subject", let context {
                    document = context.entities.first { $0.origin == .documentary }?.id ?? ""
                    subject = context.entities.first { $0.origin == .faceCluster }?.id ?? ""
                }
            }
    }
    private var relationshipRoles: [DossierPredicate] {
        [
            .partnerOf, .spouseOf, .parentOf, .siblingOf, .relativeOf, .friendOf, .colleagueOf,
            .schoolConnection, .caregiverOf, .householdConnection,
        ]
    }
    private func endpoints(_ context: DossierEditContext) -> [DossierEntity] {
        context.entities.filter { entity in
            entity.subject.kind == .person
                && context.prediction?.subjects.contains(entity.subject) == true
        }
    }
    @MainActor private func loadContext() async {
        error = nil
        do {
            var arguments = ["dossier-edit-context", publication.manifest.publicationId]
            if let finding = selection.finding { arguments.append(finding.id) }
            let data = try await client.call(workspace: workspace, arguments: arguments)
            let current = try DossierContract.decoder().decode(DossierEditContext.self, from: data)
            guard current.schemaVersion == "dossier-review-v1" else {
                throw CocoaError(.fileReadCorruptFile)
            }
            guard !Task.isCancelled else { return }
            context = current
            let candidate = current.prediction?.candidates.first { $0.leading }
            subject = candidate?.subject.id ?? endpoints(current).first?.id ?? ""
            object = candidate?.object?.id ?? endpoints(current).dropFirst().first?.id ?? ""
            document = current.entities.first { $0.origin == .documentary }?.id ?? ""
            if action == "rename" {
                text = current.entities.first { $0.id == selection.entity }?.displayLabel ?? ""
            }
            if action == "link_subject" {
                subject = current.entities.first { $0.origin == .faceCluster }?.id ?? ""
            }
        } catch { if !Task.isCancelled { self.error = error.localizedDescription } }
    }
    private func date(_ text: String) throws -> Any {
        let value = text.trimmingCharacters(in: .whitespaces)
        if value.isEmpty { return NSNull() }
        let parts = value.split(separator: "-", omittingEmptySubsequences: false)
        guard (1...3).contains(parts.count), parts[0].count == 4,
            parts.allSatisfy({ !$0.isEmpty && $0.utf8.allSatisfy { (48...57).contains($0) } }),
            let year = Int(parts[0])
        else { throw CocoaError(.formatting) }
        var result: [String: Any] = [
            "precision": parts.count == 1 ? "year" : parts.count == 2 ? "month" : "day",
            "year": year, "calendar": "gregorian",
        ]
        if parts.count > 1 { result["month"] = Int(parts[1]) }
        if parts.count > 2 {
            result["day"] = Int(parts[2])
            result["source_offset"] = NSNull()
        }
        return result
    }
    @MainActor private func save(_ context: DossierEditContext) async {
        busy = true
        error = nil
        defer { busy = false }
        do {
            var edit: [String: Any] = ["action": action]
            switch action {
            case "correct": edit["text"] = text
            case "reject": edit["reason"] = text
            case "rename":
                edit["entity"] = selection.entity
                edit["label"] = text
            case "relationship":
                edit["role"] = role
                edit["subject"] = subject
                edit["object"] = object
                edit["period"] = try ["start": date(first), "end": date(last)]
            case "place_role":
                edit["role"] = role
                edit["person"] = subject
                edit["period"] = try ["start": date(first), "end": date(last)]
            case "link_subject":
                edit["document"] = document
                edit["person"] = subject
            case "exclude":
                edit["source"] = selection.source
                edit["restore"] = selection.restore
            default: break
            }
            let request: [String: Any] = [
                "schema_version": "dossier-review-v1",
                "publication_id": publication.manifest.publicationId,
                "prediction_id": selection.finding?.id as Any? ?? NSNull(),
                "basis_hash": context.basisHash,
                "edit_revision": context.editRevision, "edit": edit,
            ]
            let json = String(
                decoding: try JSONSerialization.data(withJSONObject: request), as: UTF8.self)
            let saved = try await client.call(
                workspace: workspace, arguments: ["review-dossier", "--json", json])
            let result = try JSONSerialization.jsonObject(with: saved) as? [String: Any]
            committed = true
            let receipt = result?["publication"] as? [String: Any]
            var newID = receipt?["publication_id"] as? String
            var pending = receipt?["state"] as? String == "refresh_needed"
            if let modelDirectory {
                client.resetCancellation()
                status =
                    "Saved. Updating dependent findings within the remaining analysis allowance…"
                // A running analysis owns its work lock. The saved deterministic
                // revision remains usable if it is busy or the model is unavailable.
                _ = try? await client.call(
                    workspace: workspace,
                    arguments: [
                        "reconcile-dossier", "--native-worker", resources.nativeWorker.path,
                        "--inference-worker", resources.inferenceWorker.path, "--model",
                        modelDirectory.path,
                    ])
                if let data = try? await client.call(
                    workspace: workspace, arguments: ["publication-status"]),
                    let latest = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
                {
                    newID = latest["publication_id"] as? String ?? newID
                    pending = latest["refresh_needed"] as? Bool ?? pending
                }
            }
            if pending {
                savedPublication = newID
                status =
                    "Correction saved. The report will finish updating when the workspace is available."
            } else {
                published(newID)
            }
        } catch { self.error = error.localizedDescription }
    }
}
