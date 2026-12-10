import Foundation

private actor SavedClient: EngineCalling {
    let data: Data
    var calls: [[String]] = []
    init(_ data: Data) { self.data = data }
    nonisolated func resetCancellation() {}
    nonisolated func cancel() {}
    func shutdown() async {}
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
    {
        precondition(
            arguments.first == "published-dossier", "Opening/projecting a report invoked analysis")
        calls.append(arguments)
        return data
    }
}

private actor RefreshClient: EngineCalling {
    var calls: [[String]] = []
    var publication = "saved-old"
    var revision: String? = "edit-1"
    var dirty = true
    var failures = 0
    var held = false
    var continuation: CheckedContinuation<Void, Never>?
    nonisolated func resetCancellation() { preconditionFailure("Refresh must not resume analysis") }
    nonisolated func cancel() {}
    func shutdown() async {}
    func configure(
        revision: String?, dirty: Bool, failures: Int = 0, held: Bool = false,
        publication: String = "saved-old"
    ) {
        self.revision = revision
        self.dirty = dirty
        self.failures = failures
        self.held = held
        self.publication = publication
    }
    var exports: Int { calls.filter { $0 == ["export-dossier"] }.count }
    func release() {
        continuation?.resume()
        continuation = nil
    }
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
    {
        calls.append(arguments)
        switch arguments {
        case ["publication-status"]:
            return try JSONSerialization.data(withJSONObject: [
                "publication_id": publication, "refresh_needed": dirty,
                "refresh_revision": revision as Any? ?? NSNull(),
            ])
        case ["export-dossier"]:
            if held { await withCheckedContinuation { continuation = $0 } }
            if failures > 0 {
                failures -= 1
                throw NSError(
                    domain: "fixture", code: 1,
                    userInfo: [NSLocalizedDescriptionKey: "Active pipeline owns the writer lock"])
            }
            dirty = false
            publication = "saved-new-\(exports)"
            return Data("{}".utf8)
        default:
            preconditionFailure(
                "Refresh dispatched inference, preparation, or a report replacement")
        }
    }
}

@main struct CheckDossierProjection {
    @MainActor static func checkSavedRefresh() async throws {
        let workspace = URL(fileURLWithPath: "/fictional/refresh")
        let client = RefreshClient()
        let refresh = DossierRefresh()
        await client.configure(revision: "edit-1", dirty: true, held: true)
        let first = Task { try await refresh.check(workspace: workspace, client: client) }
        let deadline = Date().addingTimeInterval(5)
        while await client.exports == 0 {
            precondition(Date() < deadline)
            await Task.yield()
        }
        // Both another poll and another window must leave one export in flight.
        let overlapping = try await refresh.check(workspace: workspace, client: client, retry: true)
        let otherWindow = try await DossierRefresh().check(workspace: workspace, client: client)
        precondition(overlapping == nil && otherWindow == nil)
        let pendingCalls = await client.calls
        precondition(pendingCalls == [["publication-status"], ["export-dossier"]])
        await client.release()
        let result = try await first.value
        precondition(result?.publicationID == "saved-new-1" && result?.message == nil)
        _ = try await refresh.check(workspace: workspace, client: client)
        var count = await client.exports
        precondition(count == 1, "Clean status must not start more work")

        await client.configure(revision: "edit-2", dirty: true, failures: 1)
        let failed = try await refresh.check(workspace: workspace, client: client)
        precondition(failed?.publicationID == "saved-old")
        precondition(failed?.message?.contains("writer lock") == true)
        for _ in 0..<3 { _ = try await refresh.check(workspace: workspace, client: client) }
        await client.configure(revision: "edit-2", dirty: true, publication: "other-saved")
        _ = try await refresh.check(workspace: workspace, client: client)
        count = await client.exports
        precondition(count == 2, "Polling/pointer changes must not retry the same failed edit")
        let retried = try await refresh.check(workspace: workspace, client: client, retry: true)
        precondition(retried?.publicationID == "saved-new-3" && retried?.message == nil)

        await client.configure(revision: "edit-3", dirty: true, failures: 1)
        _ = try await refresh.check(workspace: workspace, client: client)
        await client.configure(revision: "edit-4", dirty: true)
        let newerEdit = try await refresh.check(workspace: workspace, client: client)
        precondition(newerEdit?.publicationID == "saved-new-5")

        await client.configure(revision: nil, dirty: true, failures: 1)
        _ = try await refresh.check(workspace: workspace, client: client)
        _ = try await refresh.check(workspace: workspace, client: client)
        count = await client.exports
        precondition(count == 6, "Legacy status without an edit token must also stop retry loops")
        _ = try await refresh.check(workspace: workspace, client: client, retry: true)
        count = await client.exports
        precondition(count == 7)
        let calls = await client.calls
        precondition(calls.allSatisfy { $0 == ["publication-status"] || $0 == ["export-dossier"] })
    }
    static func checkAnimalOccurrenceCompatibility() throws {
        let legacy: [String: Any] = [
            "observation_id": "fictional-animal", "source_id": "fictional-source",
            "scene_status": "unknown", "bbox": [0.1, 0.2, 0.3, 0.4], "thumbnail": "",
            "detector_generation": "fixture", "scene_evidence_ids": [],
        ]
        func decode(_ value: [String: Any]) throws -> DossierAnimalCard.Occurrence {
            try DossierContract.decoder().decode(
                DossierAnimalCard.Occurrence.self,
                from: JSONSerialization.data(withJSONObject: value))
        }
        let old = try decode(legacy)
        precondition(
            old.participantLink == nil && old.embeddingAvailable == nil && old.identityNote == nil)
        var linked = legacy
        linked["participant_link"] = true
        linked["embedding_available"] = false
        let unavailable = try decode(linked)
        precondition(unavailable.sceneStatus == .unknown)
        precondition(unavailable.identityNote == "Grouped by you · appearance match unavailable")
        linked["embedding_available"] = true
        let available = try decode(linked)
        precondition(available.identityNote == "Grouped by you")
        linked["participant_link"] = false
        linked["embedding_available"] = false
        let independent = try decode(linked)
        precondition(independent.identityNote == "Appearance match unavailable")
    }
    static func entity(
        _ id: String, days: Int, origin: String = "face_cluster", owner: Bool = false
    ) -> [String: Any] {
        [
            "subject": [
                "kind": "person", "id": id, "generation": "faces-v1",
                "membership_revision": "members-1",
            ],
            "entity_revision": "members-1",
            "display_label": id == "p3" ? "Document-only Person" : "Person \(id)",
            "aliases": [], "origin": origin, "owner": owner, "source_subject_links": [],
            "thumbnail_source": NSNull(),
            "distinct_days": days, "coverage": [:],
        ]
    }
    static func checkPresentationTransport(snapshot: [String: Any], manifest: [String: Any])
        async
        throws
    {
        var fullSnapshot = snapshot
        fullSnapshot["sources"] = [
            "source-a": ["metadata": ["authored": "retained source metadata"]]
        ]
        fullSnapshot["evidence"] = ["fixture-evidence": ["literal": "retained source text"]]
        fullSnapshot["input_revision"] = "fixture-input"
        fullSnapshot["policy_versions"] = ["fixture": "one"]
        fullSnapshot["edits"] = []
        let site: [String: Any] = [
            "subject": ["kind": "place", "id": "fixture-site", "generation": "fixture-geography"],
            "display_label": "Fixture district", "source_ids": ["source-a"],
            "observations": ["omitted metadata"],
        ]
        fullSnapshot["geography"] = ["sites": [site], "revision": "fixture-geography"]
        let full: [String: Any] = [
            "manifest": manifest, "dossier": fullSnapshot, "reader": "# Unchanged saved reader",
        ]
        let legacy = try DossierContract.decoder().decode(
            DossierPublication.self, from: JSONSerialization.data(withJSONObject: full))
        precondition(legacy.presentationVersion == nil, "Full legacy responses remain decodable")
        var leanSnapshot = snapshot
        leanSnapshot["geography"] = [
            "sites": [
                [
                    "subject": site["subject"]!, "display_label": site["display_label"]!,
                    "source_ids": site["source_ids"]!,
                ]
            ]
        ]
        var lean: [String: Any] = [
            "presentation_version": "dossier-presentation-v1", "manifest": manifest,
            "dossier": leanSnapshot, "reader": full["reader"]!,
        ]
        let current = try await DossierPublication.load(
            workspace: URL(fileURLWithPath: "/fictional/run"),
            client: SavedClient(try JSONSerialization.data(withJSONObject: lean)))
        func same<T: Encodable>(_ a: T, _ b: T) throws {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys]
            let before = try encoder.encode(a)
            let after = try encoder.encode(b)
            precondition(before == after, "Presentation changed a decoded value")
        }
        try same(legacy.dossier.entities, current.dossier.entities)
        try same(legacy.dossier.predictions, current.dossier.predictions)
        try same(legacy.dossier.maps, current.dossier.maps)
        try same(legacy.dossier.animals, current.dossier.animals)
        try same(legacy.dossier.providers, current.dossier.providers)
        precondition(legacy.reader == current.reader)
        precondition(legacy.manifest.publicationId == current.manifest.publicationId)
        precondition(legacy.dossier.basisHash == current.dossier.basisHash)
        precondition(legacy.focus(restoring: nil).id == current.focus(restoring: nil).id)
        precondition(
            legacy.findings(for: nil).map(\.id) == current.findings(for: nil).map(\.id))
        precondition(current.dossier.geography?.sites.first?.sourceIds == ["source-a"])
        precondition(current.mapTitle(siteID: "fixture-site") == "Fixture district")
        precondition(legacy.mapTitle(siteID: "fixture-site") == "Fixture district")
        var oldSnapshot = leanSnapshot
        oldSnapshot["geography"] = [
            "sites": [["subject": site["subject"]!, "source_ids": site["source_ids"]!]]
        ]
        var oldPresentation = lean
        oldPresentation["dossier"] = oldSnapshot
        let old = try DossierContract.decoder().decode(
            DossierPublication.self, from: JSONSerialization.data(withJSONObject: oldPresentation))
        precondition(old.mapTitle(siteID: "fixture-site") == "Location")
        for invalid in ["missing", "unknown", "basis", "scope"] {
            lean["presentation_version"] =
                invalid == "unknown" ? "future-presentation" : "dossier-presentation-v1"
            if invalid == "missing" { lean.removeValue(forKey: "presentation_version") }
            var badSnapshot = leanSnapshot
            if invalid == "basis" { badSnapshot["basis_hash"] = "another-publication" }
            if invalid == "scope" {
                badSnapshot["scope"] = [
                    "version": "future-scope", "owner": NSNull(),
                    "status": "owner_required", "named_subject_ids": [],
                ]
            }
            lean["dossier"] = badSnapshot
            do {
                _ = try await DossierPublication.load(
                    workspace: URL(fileURLWithPath: "/fictional/run"),
                    client: SavedClient(try JSONSerialization.data(withJSONObject: lean)))
                preconditionFailure("Invalid presentation was accepted: \(invalid)")
            } catch {}
        }
    }
    static func checkRanking(base: [String: Any], snapshot: [String: Any], manifest: [String: Any])
        throws
    {
        let baseCandidate = (base["candidates"] as! [[String: Any]])[0]
        func finding(
            _ id: String, predicate: String, tier: Int, units: Int,
            assessment: String = "supported", confirmed: Bool = false,
            leading: Bool = true, person: String = "p1"
        ) -> [String: Any] {
            var row = base
            let subject = entity(person, days: 1)["subject"] as! [String: Any]
            var candidate = baseCandidate
            candidate["id"] = "candidate-\(id)"
            candidate["predicate"] = predicate
            candidate["subject"] = subject
            candidate["object"] = NSNull()
            candidate["assessment"] = assessment
            candidate["assessment_method"] = confirmed ? "participant_confirmed" : "rules_fallback"
            candidate["evidence_tier"] = tier
            candidate["net_independent_support"] = units
            candidate["leading"] = leading
            row["id"] = id
            row["domain"] =
                predicate == "visits"
                ? "places"
                : predicate == "travel_attendance" ? "travel" : "relationships"
            row["subjects"] = [subject]
            row["candidates"] = [candidate]
            row["wording"] = "Saved conclusion \(id)"
            row["detail"] = "Saved uncertainty detail \(id)"
            row["source_examples"] = ["source-\(id)-one", "source-\(id)-two"]
            return row
        }
        let rows = [
            finding(
                "a-generic", predicate: "unresolved_connection", tier: 1, units: 1,
                assessment: "plausible"),
            finding("b-visit", predicate: "visits", tier: 3, units: 50),
            finding("a-observed-travel", predicate: "travel_attendance", tier: 3, units: 99),
            finding("x-weak", predicate: "friend_of", tier: 1, units: 20),
            finding("m-tie-b", predicate: "friend_of", tier: 2, units: 4),
            finding("m-more-support", predicate: "friend_of", tier: 2, units: 5),
            finding(
                "n-plausible", predicate: "friend_of", tier: 2, units: 4, assessment: "plausible"),
            finding("z-parent", predicate: "parent_of", tier: 3, units: 3),
            finding("m-tie-a", predicate: "friend_of", tier: 2, units: 4),
            finding("c-confirmed", predicate: "visits", tier: 1, units: 1, confirmed: true),
            finding(
                "ignored-alternative", predicate: "parent_of", tier: 9, units: 99, leading: false),
            finding(
                "other-person", predicate: "parent_of", tier: 3, units: 9, confirmed: true,
                person: "p3"),
        ]
        var rankedSnapshot = snapshot
        rankedSnapshot["predictions"] = rows
        var summaries = rows.map { row in
            ["text": row["wording"]!, "prediction_ids": [row["id"]!], "subjects": row["subjects"]!]
                as [String: Any]
        }
        summaries.append([
            "text": "Two cited saved conclusions", "prediction_ids": ["m-tie-b", "z-parent"],
            "subjects": rows[0]["subjects"]!,
        ])
        rankedSnapshot["summary"] = summaries
        func decode(_ snapshot: [String: Any]) throws -> DossierPublication {
            let bytes = try JSONSerialization.data(withJSONObject: [
                "manifest": manifest, "dossier": snapshot, "reader": "Unchanged saved reader",
            ])
            return try DossierContract.decoder().decode(DossierPublication.self, from: bytes)
        }
        let publication = try decode(rankedSnapshot)
        let expected = [
            "c-confirmed", "z-parent", "m-more-support", "m-tie-a", "m-tie-b", "n-plausible",
            "x-weak", "a-observed-travel", "b-visit", "a-generic", "ignored-alternative",
        ]
        let focused = publication.findings(for: "p1")
        precondition(
            focused.map(\.id) == expected,
            "Evidence-backed conclusions must precede hash-ordered generic findings")
        precondition(
            focused.firstIndex { $0.id == "x-weak" }!
                < focused.firstIndex { $0.id == "a-observed-travel" }!,
            "Observed travel context must not bury a concrete relationship, even with stronger support"
        )
        precondition(publication.findings(for: nil).map(\.id) == expected)
        precondition(
            publication.findings(for: "p3").map(\.id) == expected,
            "A restored other-person focus must still show only the owner")
        precondition(
            publication.findings(for: "p1", domain: "places").map(\.id) == [
                "c-confirmed", "b-visit",
            ])
        let original = Dictionary(
            uniqueKeysWithValues: publication.dossier.predictions.map { ($0.id, $0) })
        for finding in publication.findings(for: nil) {
            precondition(finding.sourceExamples == original[finding.id]!.sourceExamples)
            precondition(finding.wording == original[finding.id]!.wording)
            precondition(
                finding.candidates.map(\.leading) == original[finding.id]!.candidates.map(\.leading)
            )
        }
        precondition(
            publication.dossier.predictions.map(\.id) == rows.map { $0["id"] as! String },
            "Saved prediction order must remain immutable")
        precondition(publication.reader == "Unchanged saved reader")
        precondition(!publication.ownerReport.contains("other-person"))
        for finding in focused {
            precondition(publication.ownerReport.contains(finding.detail))
            precondition(publication.ownerReport.contains("Prediction `\(finding.id)`"))
            precondition(
                finding.sourceExamples.allSatisfy { publication.ownerReport.contains("`\($0)`") })
        }
        for focus in [nil, "p1", "p3"] as [String?] {
            let findings = publication.findings(for: focus)
            let positions = Dictionary(
                uniqueKeysWithValues: findings.enumerated().map { ($0.element.id, $0.offset) })
            let sentences = publication.overviewSummary(for: focus)
            let ranks = sentences.map { $0.predictionIds.compactMap { positions[$0] }.min()! }
            precondition(ranks == ranks.sorted(), "Summary and finding ranks diverged")
            precondition(
                sentences.allSatisfy { line in line.predictionIds.allSatisfy { original[$0] != nil }
                })
            precondition(
                Set(sentences.flatMap(\.predictionIds)) == Set(findings.map(\.id)),
                "A fallback or cited conclusion disappeared")
            precondition(sentences.first?.predictionIds == [findings.first!.id])
        }
        precondition(
            publication.overviewSummary(for: "p1").contains {
                $0.predictionIds == ["m-tie-b", "z-parent"]
            }, "Multi-finding citations must stay intact")
        rankedSnapshot["predictions"] = Array(rows.reversed())
        let reversed = try decode(rankedSnapshot)
        precondition(
            reversed.findings(for: "p1").map(\.id) == expected,
            "Ties must be deterministic across input order")
    }

    static func checkOwnerScope(
        base: [String: Any], snapshot: [String: Any], manifest: [String: Any]
    ) throws {
        func subject(_ id: String) -> [String: Any] {
            entity(id, days: 1)["subject"] as! [String: Any]
        }
        func finding(_ id: String, _ ids: [String]) -> [String: Any] {
            var row = base
            row["id"] = id
            row["subjects"] = ids.map(subject)
            return row
        }
        func animal(_ id: String) -> [String: Any] {
            [
                "subject": ["id": id, "kind": "animal", "generation": "fixture"],
                "display_label": id, "species_candidates": [], "identity_state": "detection_only",
                "empirical_validation": [
                    "state": "not_assessed", "reason": "fixture", "examined_sources": 0,
                ],
                "occurrences": [], "uncertain_associations": [], "predecessor_revisions": [],
                "associated_people": [], "associated_places": ["fictional-place"],
            ]
        }
        func decode(_ body: [String: Any]) throws -> DossierPublication {
            try DossierContract.decoder().decode(
                DossierPublication.self,
                from: JSONSerialization.data(withJSONObject: [
                    "manifest": manifest, "dossier": body, "reader": "Saved owner-only reader",
                ]))
        }
        var body = snapshot
        var blankOwner = entity("p1", days: 1, owner: true)
        blankOwner["display_label"] = ""
        body["entities"] = [
            blankOwner, entity("p2", days: 99), entity("p3", days: 0, origin: "documentary"),
            entity("p4", days: 999),
        ]
        body["predictions"] = [
            finding("owner-named", ["p1", "p2"]), finding("document-connection", ["p1", "p3"]),
            finding("owner-unnamed", ["p1", "p4"]), finding("others", ["p2", "p3"]),
        ]
        body["summary"] = [
            ["text": "Allowed", "prediction_ids": ["owner-named"], "subjects": [subject("p1")]],
            ["text": "Excluded", "prediction_ids": ["owner-unnamed"], "subjects": [subject("p1")]],
        ]
        body["animals"] = [animal("named-pet"), animal("unnamed-pet")]
        var scope: [String: Any] = [
            "version": "owner-named-dossier-v1", "status": "ready", "owner": subject("p1"),
            "named_subject_ids": ["p2", "p3", "named-pet"],
            "owner_source_ids": ["ignored-extra-field"], "relevant_source_ids": [],
        ]
        body["scope"] = scope
        let scoped = try decode(body)
        precondition(scoped.owner?.id == "p1" && scoped.label(scoped.owner!.subject) == "You")
        precondition(scoped.focus(restoring: "p4").id == "p1")
        precondition(
            Set(scoped.findings(for: nil).map(\.id)) == ["owner-named", "document-connection"])
        precondition(scoped.overviewSummary(for: nil).map(\.text) == ["Allowed"])
        precondition(scoped.animalCards.map(\.id) == ["named-pet"])
        precondition(
            scoped.animalCards[0].associatedPeople.isEmpty, "Naming must not invent pet ownership")
        precondition(scoped.ownerReport == scoped.reader)
        var presented = body
        var connection = finding("owner-named", ["p1", "p2"])
        connection["wording"] = "Observed connection"
        var place = finding("owner-place", ["p1"])
        place["wording"] = "Observed visits · Near Fictional Park"
        var alreadyNamed = finding("already-named", ["p1", "p2"])
        alreadyNamed["wording"] = "Possible connection with Person p2"
        var pet = entity("named-pet", days: 2)
        pet["subject"] = animal("named-pet")["subject"]!
        pet["origin"] = "animal_observation"
        pet["display_label"] = "Fictional Pet"
        var petFinding = finding("owner-pet", ["p1"])
        petFinding["subjects"] = [subject("p1"), pet["subject"]!]
        petFinding["wording"] = "Possible recurring animal"
        petFinding["domain"] = "animals"
        presented["entities"] = (body["entities"] as! [[String: Any]]) + [pet]
        presented["predictions"] = [connection, place, alreadyNamed, petFinding]
        let simple = try decode(presented)
        func sentence(_ ids: [String], _ text: String = "Saved multi-finding prose")
            -> DossierPublication.Summary
        {
            .init(text: text, predictionIds: ids, subjects: [])
        }
        let duplicate = sentence(
            ["owner-place"], "Owner and Near Fictional Park: Observed visits · Near Fictional Park."
        )
        precondition(simple.summaryText(duplicate) == "Observed visits · Near Fictional Park")
        precondition(
            simple.summaryText(sentence(["owner-named"])) == "Person p2: Observed connection")
        precondition(
            simple.summaryText(sentence(["already-named"])) == "Possible connection with Person p2")
        precondition(
            simple.summaryText(sentence(["owner-pet"]))
                == "Fictional Pet: Possible recurring animal")
        let multi = sentence(["owner-place", "owner-named"])
        precondition(simple.summaryText(multi) == multi.text)
        let unknown = sentence(["unavailable-finding"])
        precondition(simple.summaryText(unknown) == unknown.text)
        precondition(
            duplicate.predictionIds == ["owner-place"] && duplicate.text.contains("Owner and"),
            "Presentation must retain the saved sentence and citation identity")
        precondition(simple.dossier.predictions[0].wording == "Observed connection")
        precondition(simple.dossier.summary[0].text == "Allowed")
        for status in ["owner_required", "ambiguous_owner"] {
            scope["status"] = status
            scope["owner"] = NSNull()
            body["scope"] = scope
            let unavailable = try decode(body)
            precondition(unavailable.owner == nil && unavailable.findings(for: "p1").isEmpty)
            precondition(
                unavailable.animalCards.isEmpty && unavailable.overviewSummary(for: nil).isEmpty)
            precondition(unavailable.ownerNotice.contains("This is me"))
        }
        scope["status"] = "ready"
        var mismatch = subject("p1")
        mismatch["generation"] = "different-generation"
        scope["owner"] = mismatch
        body["scope"] = scope
        let mismatched = try decode(body)
        precondition(
            mismatched.owner == nil, "Scope must bind the actual saved owner identity")
        body.removeValue(forKey: "scope")
        body["entities"] = [
            entity("p1", days: 1, owner: true), entity("p2", days: 99, owner: true),
        ]
        let ambiguous = try decode(body)
        precondition(
            ambiguous.owner == nil,
            "Ambiguous historical owners must not pick the most frequent")
    }
    /// Explicit local replay emits only aggregate metadata, never private labels,
    /// source paths, quotes or images. Ordinary tests use fictional fixtures only.
    static func auditSavedPublication(input: String, output: String) throws {
        let bytes = try Data(contentsOf: URL(fileURLWithPath: input))
        let saved = try DossierContract.decoder().decode(DossierPublication.self, from: bytes)
        let focus = saved.focus(restoring: nil).id
        func metrics(_ rows: [DossierPrediction]) -> [[String: Any]] {
            rows.prefix(6).map { row in
                let leaders = row.candidates.filter(\.leading)
                return [
                    "domain": row.domain,
                    "leading_predicates": leaders.map { $0.predicate.rawValue },
                    "evidence_tiers": leaders.map(\.evidenceTier),
                    "independent_support": leaders.map(\.netIndependentSupport),
                    "source_examples": row.sourceExamples.count,
                ]
            }
        }
        var scopes: [String: Any] = [:]
        for (name, selected) in [
            ("whole_library", Optional<String>.none), ("default_focus", focus),
        ] {
            let original = saved.dossier.predictions.filter { row in
                selected == nil || row.subjects.contains { $0.id == selected }
            }
            let ranked = saved.findings(for: selected)
            let summary = saved.overviewSummary(for: selected)
            let positions = Dictionary(
                uniqueKeysWithValues: ranked.enumerated().map { ($0.element.id, $0.offset) })
            let summaryRanks = summary.map {
                $0.predictionIds.compactMap { positions[$0] }.min() ?? Int.max
            }
            scopes[name] = [
                "finding_count": ranked.count, "before_top6": metrics(original),
                "after_top6": metrics(ranked),
                "all_finding_ids_retained": Set(original.map(\.id)) == Set(ranked.map(\.id)),
                "summary_matches_finding_order": summaryRanks == summaryRanks.sorted(),
            ]
        }
        let omitted = saved.dossier.predictions.filter {
            !saved.reader.contains("Prediction `\($0.id)`")
        }
        let report: [String: Any] = [
            "scope": "Saved publication presentation replay; no inference or accuracy evaluation",
            "publication_id": saved.manifest.publicationId,
            "prediction_count": saved.dossier.predictions.count, "scopes": scopes,
            "saved_reader_omissions": omitted.map { row in
                [
                    "domain": row.domain,
                    "leading_predicates": row.candidates.filter(\.leading).map {
                        $0.predicate.rawValue
                    },
                    "subject_kinds": row.subjects.map { $0.kind.rawValue },
                ]
            },
            "reader_recommendation":
                "Append otherwise-unrepresented non-person findings in a versioned reader presentation; retain saved publications unchanged",
            "transport": [
                "response_bytes": bytes.count, "overview_ignores_fields": ["sources", "evidence"],
                "concern":
                    "Opening Overview buffers and decodes the full publication response although the view ignores source and evidence payloads; evidence access also loads the full saved publication",
            ],
        ]
        try JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys])
            .write(to: URL(fileURLWithPath: output))
    }
    static func main() async throws {
        try await checkSavedRefresh()
        try checkAnimalOccurrenceCompatibility()
        let contract =
            try JSONSerialization.jsonObject(
                with: Data(
                    contentsOf: URL(fileURLWithPath: "contracts/predictive-dossier-v1.fixture.json")
                )) as! [String: Any]
        var snapshot: [String: Any] = [
            "schema_version": "predictive-dossier-v1", "basis_hash": "basis-one",
            "entities": [
                entity("p1", days: 2), entity("p2", days: 8),
                entity("p3", days: 0, origin: "documentary"),
            ],
            "predictions": contract["predictions"]!, "summary": [], "providers": [:],
            "identity_lineage": [], "maps": [], "animals": [],
        ]
        let manifest: [String: Any] = [
            "schema_version": "predictive-dossier-v1", "publication_id": "publication-one",
            "basis_hash": "basis-one", "reader_file": "dossier-one.md",
            "snapshot_file": "dossier-one.json",
        ]
        func data(_ snapshot: [String: Any]) throws -> Data {
            try JSONSerialization.data(withJSONObject: [
                "presentation_version": "dossier-presentation-v1",
                "manifest": manifest, "dossier": snapshot, "reader": "# Saved report",
            ])
        }
        try await checkPresentationTransport(snapshot: snapshot, manifest: manifest)
        let client = SavedClient(try data(snapshot))
        let publication = try await DossierPublication.load(
            workspace: URL(fileURLWithPath: "/fictional/run"), client: client)
        precondition(
            publication.focus(restoring: nil).id == nil,
            "An unnamed owner cannot be invented from frequency")
        precondition(publication.focus(restoring: "p1").id == nil)
        precondition(
            publication.focus(restoring: DossierPublication.wholeLibraryFocus).id == nil,
            "A saved whole-library preference must not bypass owner selection")
        precondition(
            publication.people.allSatisfy { !$0.owner }, "Display default must not set ownership")
        precondition(publication.findings(for: "p1").isEmpty)
        precondition(
            publication.findings(for: "p3").isEmpty, "Finding leaked to a source-only person")
        precondition(
            publication.ownerNotice.contains("This is me"))
        snapshot["entities"] = [
            entity("p1", days: 2, owner: true), entity("p2", days: 8),
            entity("p3", days: 0, origin: "documentary"),
        ]
        let owned = try DossierContract.decoder().decode(
            DossierPublication.self, from: data(snapshot))
        precondition(owned.dossier.scope == nil, "Historical responses remain decodable")
        for restored in [nil, "p2", DossierPublication.wholeLibraryFocus] as [String?] {
            precondition(owned.focus(restoring: restored).id == "p1")
        }
        precondition(owned.findings(for: nil).count == 1)
        precondition(
            !owned.ownerReport.contains("# Saved report"),
            "Historical full-library Markdown must not leak into the owner view")
        try checkOwnerScope(
            base: (contract["predictions"] as! [[String: Any]])[0], snapshot: snapshot,
            manifest: manifest)
        try checkRanking(
            base: (contract["predictions"] as! [[String: Any]])[0], snapshot: snapshot,
            manifest: manifest)
        snapshot["entities"] = [
            entity("p2", days: 8), entity("p3", days: 0, origin: "documentary", owner: true),
        ]
        let predecessor = (entity("p1", days: 2)["subject"] as! [String: Any])
        let successor = (entity("p3", days: 0)["subject"] as! [String: Any])
        snapshot["identity_lineage"] = [
            [
                "predecessors": [predecessor], "successors": [successor],
                "reason": "fixture successor",
            ]
        ]
        let updated = try DossierContract.decoder().decode(
            DossierPublication.self, from: data(snapshot))
        precondition(updated.focus(restoring: "p1").id == "p3")
        snapshot["entities"] = [
            entity("p2", days: 8, owner: true), entity("p3", days: 0, origin: "documentary"),
        ]
        snapshot["identity_lineage"] = [
            [
                "predecessors": [predecessor],
                "successors": [successor, entity("p2", days: 8)["subject"]!],
                "reason": "fixture split",
            ]
        ]
        let split = try DossierContract.decoder().decode(
            DossierPublication.self, from: data(snapshot))
        precondition(
            split.focus(restoring: "p1").id == "p2" && split.focus(restoring: "p1").notice != nil)
        _ = try await DossierPublication.load(
            workspace: URL(fileURLWithPath: "/fictional/run"), client: client, id: "publication-one"
        )
        let calls = await client.calls
        precondition(
            calls == [
                ["published-dossier", "--presentation"],
                ["published-dossier", "--presentation", "--publication-id", "publication-one"],
            ])
        if let input = ProcessInfo.processInfo.environment["ATLAS_DOSSIER_AUDIT_INPUT"],
            let output = ProcessInfo.processInfo.environment["ATLAS_DOSSIER_AUDIT_OUTPUT"]
        {
            try auditSavedPublication(input: input, output: output)
        }
        print(
            "Dossier focus, lineage, attribution, ranked findings/summaries and saved-only projection checks passed"
        )
    }
}
