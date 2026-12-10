import Foundation

@main struct CheckDossierContract {
    struct Fixture: Decodable {
        let schemaVersion: String
        let predictions: [DossierPrediction]
        let evidence: [DossierEvidence]
        let dates: [DossierDate]
        let providers: [String: DossierProvider]
    }
    static func main() throws {
        let data = try Data(
            contentsOf: URL(fileURLWithPath: "contracts/predictive-dossier-v1.fixture.json"))
        let fixture = try DossierContract.decoder().decode(Fixture.self, from: data)
        try DossierContract.requireVersion(fixture.schemaVersion)
        let prediction = fixture.predictions[0]
        precondition(prediction.candidates[0].predicate == .parentOf)
        precondition(prediction.candidates[0].subject.id == "p1")
        precondition(prediction.candidates[0].object?.id == "p2")
        precondition(prediction.subjects[0].membershipRevision == "members-1")
        precondition(fixture.evidence[0].rootSources == ["source-a"])
        precondition(fixture.dates[0].label == "02/29")
        precondition(fixture.dates[1].label == "12/28–01/03")
        precondition(fixture.providers["animals"]?.status == .unavailable)
        var appearance = try JSONSerialization.jsonObject(with: data) as! [String: Any]
        var evidence = (appearance["evidence"] as! [[String: Any]])[0]
        let original = evidence["feature"] as! [String: Any]
        evidence["feature"] = [
            "kind": "person_appearance", "subject": original["subject"]!,
            "description": "Approximate visible life stage: older adult (appearance estimate).",
            "clothing": "Blue jacket", "action": "Handing over a plate",
            "expression": "Smiling", "interaction": "Handing a plate to the other person",
            "with_subject": original["object"]!, "scene": "Outdoor meal",
        ]
        appearance["evidence"] = [evidence]
        let updated = try DossierContract.decoder().decode(
            Fixture.self, from: JSONSerialization.data(withJSONObject: appearance))
        precondition(updated.evidence[0].feature.kind == .personAppearance)
        precondition(updated.evidence[0].feature.withSubject?.id == "p2")
        precondition(
            updated.evidence[0].feature.appearanceDescription?.contains("appearance estimate")
                == true)
        precondition(
            updated.evidence[0].feature.appearanceDescription?.contains("Handing over a plate")
                == true)
        do {
            try DossierContract.requireVersion("predictive-dossier-future")
            preconditionFailure("Unknown versions must not silently become current data")
        } catch DecodingError.dataCorrupted {}
        print("Dossier Rust/Swift contract checks passed")
    }
}
