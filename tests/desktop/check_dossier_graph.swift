import AppKit
import Foundation
import SwiftUI

@main
@MainActor
struct CheckDossierGraph {
    static func subject(_ id: String, kind: String = "person") -> [String: Any] {
        ["kind": kind, "id": id, "generation": "faces-v1", "membership_revision": "members-1"]
    }
    static func entity(_ id: String, kind: String = "person") -> [String: Any] {
        [
            "subject": subject(id, kind: kind), "entity_revision": "members-1",
            "display_label": "Identity \(id)",
            "aliases": [],
            "origin": id == "p3"
                ? "documentary" : kind == "organization" ? "source_organization" : "face_cluster",
            "owner": id == "p1", "source_subject_links": [], "thumbnail_source": NSNull(),
            "distinct_days": 1, "coverage": [:],
        ]
    }
    static func main() throws {
        let contract =
            try JSONSerialization.jsonObject(
                with: Data(
                    contentsOf: URL(fileURLWithPath: "contracts/predictive-dossier-v1.fixture.json")
                )) as! [String: Any]
        let base = (contract["predictions"] as! [[String: Any]])[0]
        let baseCandidate = (base["candidates"] as! [[String: Any]])[0]
        func prediction(
            _ id: String, roles: [String], source: String = "p1", target: String = "p2",
            targetKind: String = "person", year: Int = 2020, leading: Bool = true,
            assessment: String = "supported"
        ) -> [String: Any] {
            var row = base
            row["id"] = id
            row["subjects"] = [subject(source), subject(target, kind: targetKind)]
            row["candidates"] = roles.enumerated().map { index, role in
                var candidate = baseCandidate
                candidate["id"] = "\(id)-candidate-\(index)"
                candidate["predicate"] = role
                candidate["subject"] = subject(source)
                candidate["object"] = subject(target, kind: targetKind)
                candidate["leading"] = leading
                candidate["assessment"] = assessment
                candidate["compatible_with"] = roles.indices.filter { $0 != index }.map {
                    "\(id)-candidate-\($0)"
                }
                return candidate
            }
            var period = row["period"] as! [String: Any]
            period["id"] = "period-\(year)"
            period["effective"] = [
                "start": ["precision": "year", "year": year, "calendar": "gregorian"],
                "end": NSNull(),
            ]
            row["period"] = period
            return row
        }
        var predictions = [
            prediction("compatible", roles: ["friend_of", "colleague_of"]),
            prediction("later", roles: ["friend_of"], year: 2023),
            prediction("directed-parent", roles: ["parent_of"]),
            prediction("reverse-care", roles: ["caregiver_of"], source: "p2", target: "p1"),
            prediction("rejected", roles: ["sibling_of"], leading: false),
            prediction("contradicted", roles: ["partner_of"], assessment: "contradicted"),
            prediction(
                "organization", roles: ["employed_by"], target: "org", targetKind: "organization"),
            prediction("other-people", roles: ["friend_of"], source: "p2", target: "p3"),
            prediction("unnamed-person", roles: ["friend_of"], target: "p15"),
        ]
        for index in 3...14 {
            predictions.append(
                prediction(
                    "neighbor-\(index)", roles: ["friend_of"], target: "p\(index)",
                    assessment: "plausible"))
        }
        var unrelatedAlternative = prediction(
            "unrelated-alternative", roles: ["friend_of"], source: "p2", target: "p3")
        unrelatedAlternative["subjects"] = [subject("p1"), subject("p2"), subject("p3")]
        predictions.append(unrelatedAlternative)
        let snapshot: [String: Any] = [
            "schema_version": DossierContract.version, "basis_hash": "fixture",
            "entities": (1...15).map { entity("p\($0)") } + [entity("org", kind: "organization")],
            "predictions": predictions, "summary": [], "providers": [:], "identity_lineage": [],
            "maps": [], "animals": [],
            "scope": [
                "version": "owner-named-dossier-v1", "owner": subject("p1"),
                "named_subject_ids": (2...14).map { "p\($0)" }, "status": "ready",
            ],
        ]
        let manifest: [String: Any] = [
            "schema_version": DossierContract.version, "publication_id": "fixture",
            "basis_hash": "fixture", "reader_file": "fixture.md", "snapshot_file": "fixture.json",
        ]
        let bytes = try JSONSerialization.data(withJSONObject: [
            "manifest": manifest, "dossier": snapshot, "reader": "Fictional graph",
        ])
        let saved = try DossierContract.decoder().decode(DossierPublication.self, from: bytes)
        let graph = DossierConnectionProjection(publication: saved, focus: "p1", nodeLimit: 6)
        precondition(graph.visibleNodes.count == 6 && graph.nodes.count == 15 && graph.hasOverflow)
        precondition(graph.center == "p1" && graph.visibleEdges.count <= 24)
        precondition(graph.edges.count == 18, "A compatible role or time segment disappeared")
        precondition(graph.edges.filter { $0.prediction.id == "compatible" }.count == 2)
        precondition(
            Set(graph.edges.filter { $0.candidate.predicate == .friendOf }.map(\.period)).contains(
                "From 2023"))
        let parent = graph.edges.first { $0.prediction.id == "directed-parent" }!
        let caregiver = graph.edges.first { $0.prediction.id == "reverse-care" }!
        precondition(parent.source.id == "p1" && parent.target.id == "p2")
        precondition(caregiver.source.id == "p2" && caregiver.target.id == "p1")
        precondition(
            graph.edges.allSatisfy {
                $0.prediction.id != "rejected" && $0.prediction.id != "contradicted"
            })
        precondition(graph.edges.contains { $0.target.subject.kind == .organization })
        precondition(graph.nodes.contains { $0.origin == .documentary })
        precondition(graph.edges.contains { $0.tentative && $0.role.hasPrefix("Possible ") })
        let wide = DossierConnectionProjection(publication: saved, focus: "p14", nodeLimit: 100)
        precondition(wide.visibleNodes.count == 12 && wide.center == "p1")
        precondition(!wide.nodes.contains { $0.id == "p15" })
        precondition(
            !wide.edges.contains {
                ["other-people", "unnamed-person", "unrelated-alternative"].contains(
                    $0.prediction.id)
            })
        precondition(
            Set(graph.edges.map(\.id)) == Set(wide.edges.map(\.id)),
            "Focus or layout changed saved connections")
        precondition(saved.dossier.predictions.count == predictions.count)
        if let path = ProcessInfo.processInfo.environment["ATLAS_GRAPH_SNAPSHOT"] {
            let width =
                Double(ProcessInfo.processInfo.environment["ATLAS_GRAPH_WIDTH"] ?? "1000") ?? 1000
            let view = DossierConnectionGraph(
                publication: saved, focus: "p1", onFinding: { _ in }
            )
            .frame(width: width, height: 550).padding(16).background(Color.white)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 2
            guard let image = renderer.cgImage,
                let png = NSBitmapImageRep(cgImage: image).representation(
                    using: .png, properties: [:])
            else { throw CocoaError(.fileWriteUnknown) }
            try png.write(to: URL(fileURLWithPath: path))
        }
        print(
            "Dossier graph direction, compatible roles, periods, documentary/organization nodes and bounded overflow checks passed"
        )
    }
}
