use library_atlas::{
    connected::{self, Profile, presentation},
    model::digest,
    store::Store,
};
use serde_json::{Value, json};
use std::fs;

fn profile(revision: &str) -> Profile {
    serde_json::from_value(json!({
        "version": connected::VERSION, "revision": revision,
        "coverage": {"image_observations": 1, "context_image_observations": 0, "saved_ocr_sources": 0},
        "entities": [], "claims": [], "facts": [], "gaps": [revision]
    })).unwrap()
}

fn publish(store: &Store, profile: &Profile) -> Value {
    let session = store.edit().unwrap();
    let manifest = connected::publish_profile(&session, profile).unwrap();
    session.commit().unwrap();
    manifest
}

fn same_title_profile() -> Profile {
    let mut p = profile("same-title");
    p.entities = serde_json::from_value(json!([
        {"id":"person", "kind":"person", "label":"Avery", "owner":false, "signature":"fixture"}
    ]))
    .unwrap();
    p.claims = ["first", "second"].into_iter().map(|id| {
        let source = digest(id.as_bytes());
        serde_json::from_value(json!({
            "id":id, "domain":"important_dates", "predicate":connected::questions::KIND,
            "subjects":["person"], "title":"Annual gathering", "detail":format!("The {id} occasion."),
            "status":"source-stated", "period":"2025-01-01 – 2025-01-01", "source_ids":[source],
            "fact_ids":[], "support":{}, "alternatives":[], "contradictions":[],
            "attribution":"source", "transcription":"checked", "sensitive":false, "basis":id, "review":null,
            "context":{"kind":connected::questions::KIND, "section":"calendar", "priority":10, "comparison":{"kind":"occasion"},
                "evidence":[{"text":format!("Evidence for the {id} occasion."), "examples":[source], "sources":[source]}]}
        })).unwrap()
    }).collect();
    p
}

#[test]
fn visual_cards_use_claim_identity_when_titles_repeat() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path()).unwrap();
    let p = same_title_profile();
    publish(&store, &p);
    let visual = presentation::published(&store).unwrap();
    assert_eq!(visual["occasions"].as_array().unwrap().len(), 1);
    let findings = visual["people"][0]["findings"].as_array().unwrap();
    for id in ["first", "second"] {
        let finding = findings.iter().find(|c| c["id"] == id).unwrap();
        let body = finding["body"].to_string();
        let other = if id == "first" { "second" } else { "first" };
        assert!(body.contains(&format!("The {id} occasion.")));
        assert!(body.contains(&digest(id.as_bytes())[..24]));
        assert!(!body.contains(&digest(other.as_bytes())[..24]));
        assert_eq!(finding["featured"], id == "first");
    }

    let mut different_sections = p;
    different_sections.claims[1].context["section"] = json!("interests");
    publish(&store, &different_sections);
    let visual = presentation::published(&store).unwrap();
    assert!(
        visual["occasions"][0]["body"]
            .to_string()
            .contains("The first occasion.")
    );
    assert!(
        visual["interests"][0]["body"]
            .to_string()
            .contains("The second occasion.")
    );
}

#[test]
fn legacy_ambiguous_headings_do_not_supply_another_claims_body() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path()).unwrap();
    let p = same_title_profile();
    let reader =
        "# Profile\n\n## Important dates\n\n### Annual gathering\n\nAmbiguous saved text.\n";
    let body = json!({"profile":p, "reader":reader, "manifest":{
        "revision":p.revision, "sha256":digest(reader.as_bytes()), "source_index_file":"connected-sources-legacy.md"
    }});
    let tx = store.edit().unwrap();
    tx.execute(
        "INSERT INTO derived_plans VALUES(?, 'connected-profile', ?, ?)",
        rusqlite::params![p.revision, p.revision, body.to_string()],
    )
    .unwrap();
    tx.set("connected_latest", &p.revision).unwrap();
    tx.commit().unwrap();
    let visual = presentation::published(&store).unwrap();
    assert_eq!(visual["reader"], reader);
    for finding in visual["people"][0]["findings"].as_array().unwrap() {
        assert_eq!(finding["featured"], false);
        assert!(!finding["body"].to_string().contains("Ambiguous saved text"));
        assert!(finding["body"].to_string().contains(&format!(
            "The {} occasion.",
            finding["id"].as_str().unwrap()
        )));
    }
}

#[test]
fn changed_saved_card_content_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path()).unwrap();
    let manifest = publish(&store, &same_title_profile());
    let tx = store.edit().unwrap();
    tx.execute("UPDATE derived_plans SET body=json_set(body,'$.reader_cards[0].body[0]','changed text') WHERE id=?",
        [manifest["publication_id"].as_str().unwrap()]).unwrap();
    tx.commit().unwrap();
    assert!(
        presentation::published(&store)
            .unwrap_err()
            .to_string()
            .contains("saved visual cards")
    );
}

#[test]
fn concurrent_read_and_rollback_preserve_the_previous_publication() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("run")).unwrap();
    let first = publish(&store, &profile("first"));
    let reader = Store::open_live(&store.root).unwrap();
    let first_file = store.root.join(first["reader_file"].as_str().unwrap());
    let first_bytes = fs::read(&first_file).unwrap();
    let expected = presentation::published(&reader).unwrap();
    assert_eq!(expected["revision"], "first");

    let session = store.edit().unwrap();
    let second = connected::publish_profile(&session, &profile("second")).unwrap();
    assert_ne!(first["reader_file"], second["reader_file"]);
    assert_eq!(presentation::published(&reader).unwrap(), expected);
    session.rollback().unwrap();
    assert_eq!(presentation::published(&reader).unwrap(), expected);
    assert_eq!(fs::read(first_file).unwrap(), first_bytes);

    publish(&store, &profile("second"));
    assert_eq!(
        presentation::published(&reader).unwrap()["revision"],
        "second"
    );
}

#[test]
fn artifact_failure_cannot_advance_the_committed_publication() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("run")).unwrap();
    publish(&store, &profile("first"));
    let session = store.edit().unwrap();
    let pending = connected::publish_profile(&session, &profile("second")).unwrap();
    session.rollback().unwrap();

    let artifact = store.root.join(pending["reader_file"].as_str().unwrap());
    fs::write(&artifact, "damaged immutable artifact").unwrap();
    let session = store.edit().unwrap();
    assert!(connected::publish_profile(&session, &profile("second")).is_err());
    session.rollback().unwrap();
    assert_eq!(
        presentation::published(&store).unwrap()["revision"],
        "first"
    );
    assert_eq!(
        fs::read_to_string(artifact).unwrap(),
        "damaged immutable artifact"
    );
}

#[test]
fn publication_identity_includes_rendered_content_not_only_profile_revision() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("run")).unwrap();
    let first = publish(&store, &profile("same-evidence"));
    let mut revised = profile("same-evidence");
    revised.gaps.push("Updated renderer output".into());
    let second = publish(&store, &revised);
    assert_eq!(first["revision"], second["revision"]);
    assert_ne!(first["publication_id"], second["publication_id"]);
    assert_ne!(first["reader_file"], second["reader_file"]);
    for manifest in [&first, &second] {
        let bytes = fs::read(store.root.join(manifest["reader_file"].as_str().unwrap())).unwrap();
        assert_eq!(manifest["sha256"], digest(&bytes));
    }
    assert_eq!(
        store.get("connected_latest").unwrap().unwrap(),
        second["publication_id"]
    );
}

#[test]
fn requested_publication_binds_reader_and_visuals_after_a_new_export() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path()).unwrap();
    let first = publish(&store, &profile("first"));
    let expected = presentation::published(&store).unwrap();
    publish(&store, &profile("second"));
    fs::write(store.root.join("connected-profile.md"), "stale alias").unwrap();
    let pinned =
        presentation::published_revision(&store, first["publication_id"].as_str()).unwrap();
    assert_eq!(pinned, expected);
    assert_eq!(pinned["publication_id"], first["publication_id"]);
    assert_eq!(pinned["reader_file"], first["reader_file"]);
    assert_eq!(
        pinned["reader"],
        fs::read_to_string(store.root.join(first["reader_file"].as_str().unwrap())).unwrap()
    );
    assert_eq!(
        presentation::published(&store).unwrap()["revision"],
        "second"
    );
    assert!(presentation::published_revision(&store, Some("unknown")).is_err());
}

#[test]
fn legacy_publications_remain_readable_without_the_mutable_alias() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("run")).unwrap();
    let reader = "# Previously published report\n";
    let body = json!({
        "profile": profile("legacy"), "reader": reader,
        "manifest": {"revision": "legacy", "sha256": digest(reader.as_bytes()),
                     "source_index_file": "connected-sources-legacy.md"}
    });
    let session = store.edit().unwrap();
    session
        .execute(
            "INSERT INTO derived_plans(id,kind,revision,body) VALUES(?, 'connected-profile', ?, ?)",
            rusqlite::params!["legacy", "legacy", body.to_string()],
        )
        .unwrap();
    session.set("connected_latest", "legacy").unwrap();
    session.commit().unwrap();
    assert_eq!(
        presentation::published(&store).unwrap()["revision"],
        "legacy"
    );
    fs::write(store.root.join("connected-profile.md"), "unrelated alias").unwrap();
    assert_eq!(
        presentation::published(&store).unwrap()["revision"],
        "legacy"
    );
}

#[test]
fn new_publications_sanitize_legacy_prose_without_changing_immutable_reports() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path()).unwrap();
    let mut stale = same_title_profile();
    stale.revision = "legacy-authored".into();
    let unsupported = "Avery is definitely employed by Unrelated Corp.";
    stale.claims[0].context["synthesis"] = json!({
        "description":unsupported, "source_ids":stale.claims[0].source_ids,
        "narrative":{"authored":true,"basis":["E1"]}
    });
    let old_reader = format!("# Old immutable report\n\n{unsupported}\n");
    let old_body = json!({"profile":stale, "reader":old_reader,"manifest":{
        "revision":stale.revision,"sha256":digest(old_reader.as_bytes()),
        "source_index_file":"connected-sources-legacy.md"
    }})
    .to_string();
    let session = store.edit().unwrap();
    session
        .execute(
            "INSERT INTO derived_plans VALUES(?, 'connected-profile', ?, ?)",
            rusqlite::params![stale.revision, stale.revision, old_body],
        )
        .unwrap();
    session.set("connected_latest", &stale.revision).unwrap();
    session.commit().unwrap();
    let fresh = publish(&store, &stale);
    let saved: String = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT body FROM derived_plans WHERE id=?",
            [fresh["publication_id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!saved.contains(unsupported));
    let saved: Value = serde_json::from_str(&saved).unwrap();
    assert!(
        saved["profile"]["claims"][0]["context"]
            .get("synthesis")
            .is_none()
    );
    let old_again: String = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT body FROM derived_plans WHERE id=?",
            [&stale.revision],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(old_again, old_body);
    assert_eq!(
        presentation::published_revision(&store, Some(&stale.revision)).unwrap()["reader"],
        old_reader
    );
    // A valid selection survives, with text copied from current evidence and
    // extraneous saved model text removed from the serialized publication.
    let packet = connected::questions::packets(&stale.claims, &Default::default())
        .unwrap()
        .remove(0);
    let result =
        library_atlas::reconcile::validate_and_resolve(&json!({"basis":["E1"]}), &packet).unwrap();
    stale.claims[0].context["synthesis"] = result["findings"][0].clone();
    stale.claims[0].context["synthesis"]["extra_prose"] = json!(unsupported);
    let selected = publish(&store, &stale);
    let selected_body: String = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT body FROM derived_plans WHERE id=?",
            [selected["publication_id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!selected_body.contains(unsupported));
    let selected_body: Value = serde_json::from_str(&selected_body).unwrap();
    assert_eq!(
        selected_body["profile"]["claims"][0]["context"]["synthesis"]["description"],
        stale.claims[0].context["evidence"][0]["text"]
    );
}
