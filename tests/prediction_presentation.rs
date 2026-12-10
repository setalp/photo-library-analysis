//! Authored fixtures verify desktop transport, never photo-analysis accuracy.
use library_atlas::{
    animals,
    model::{Asset, FORMAT, Inventory, Metadata},
    prediction::publication,
    store::Store,
};
use serde_json::{Value, json};
use std::{fs, process::Command};

fn fixture() -> (tempfile::TempDir, Store) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("run")).unwrap();
    let assets = (0..3).map(|n| {
        let mut metadata = Metadata::default();
        metadata.add("authored", "caption", format!("Fictional source {n}"));
        metadata.add("authored", "nested", json!({"cycle":5.904_683_541_031_949e-251,
            "rows":(0..32).map(|i|json!({"n":i,"text":"metadata retained in the full saved publication".repeat(16)})).collect::<Vec<_>>()}));
        Asset { id:format!("source-{n}"),kind:"still".into(),copies:vec![],metadata,
            capture_day:Some(format!("2024-0{}-01",n+1)),capture_utc:None,date_conflict:false,
            gps:Some([42.0,8.0]),gps_conflict:false,origin:"camera".into() }
    }).collect();
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "presentation-fixture".into(),
        complete: true,
        coverage: Default::default(),
        assets,
        issues: vec![],
    };
    store.write(|tx| {
        tx.execute("INSERT INTO snapshots(id,body) VALUES(?,?)",rusqlite::params![inventory.snapshot,serde_json::to_string(&inventory)?])?;
        tx.set("inventory",&inventory.snapshot)?;
        tx.set("scout_version","fixture")?;
        for asset in &inventory.assets {
            let faces=json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[1.0,0.0],"thumbnail":""},{"box":[0.5,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[0.0,1.0],"thumbnail":""}]});
            tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','fixture','done',?,1)",rusqlite::params![format!("faces-{}",asset.id),asset.id,faces.to_string()])?;
            let observed=json!({"observation":{"medium":"photograph","layout":"single_scene","visible":[{"subject":"people","detail":"Two people standing together","face_id":null}],"documentary":[],"uncertainties":[]},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fictional engineering fixture","native_fields":[]});
            tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','fixture','done',1,'{}',?)",rusqlite::params![format!("observe-{}",asset.id),asset.id,observed.to_string()])?;
            let animal=json!({"schema_version":animals::SCHEMA,"coordinate_space":"normalized-oriented-top-left","width":100,"height":100,"detector_version":"fictional-detector","animals":[{"box":[0.1,0.1,0.3,0.3],"species_candidates":[{"species":"dog","score":0.9}],"detection_confidence":0.9,"scene_status":"unknown","individual_identity":"unavailable","thumbnail":""}]});
            tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'animals','fixture','done',?,1)",rusqlite::params![format!("animals-{}",asset.id),asset.id,animal.to_string()])?;
        }
        Ok(())
    }).unwrap();
    library_atlas::scouting::freeze_identity_base(&store).unwrap();
    let people = library_atlas::scouting::people(&store).unwrap();
    library_atlas::scouting::feedback(&store, "owner", json!({"person":people[0].id})).unwrap();
    library_atlas::scouting::feedback(
        &store,
        "name",
        json!({"person":people[1].id,"label":"Ada Fixture"}),
    )
    .unwrap();
    animals::feedback::prepare(&store, std::path::Path::new("/absent-worker"), 0).unwrap();
    let animal_review = animals::feedback::review(&store).unwrap();
    animals::feedback::apply(
        &store,
        &animals::feedback::Feedback::Edit {
            keep: animal_review.groups[0].id.clone(),
            merging: vec![],
            label: Some("Fictional pet".into()),
            expected_revision: animal_review.revision,
        },
    )
    .unwrap();
    store
        .write(|tx| {
            tx.set(
                "fresh_pipeline",
                &json!({"version":library_atlas::workflow::pipeline::RUN_VERSION}).to_string(),
            )
        })
        .unwrap();
    publication::export_with_checkpoint(&store, || Ok(())).unwrap();
    (root, store)
}

fn selected(value: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .map(|field| ((*field).into(), value[*field].clone()))
            .collect(),
    )
}

fn full_cli(store: &Store, presentation: bool) -> Vec<u8> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_library-atlas"));
    command.args(["--work", store.root.to_str().unwrap(), "published-dossier"]);
    if presentation {
        command.arg("--presentation");
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn presentation_is_exact_projection_and_full_cli_artifacts_stay_unchanged() {
    let (_root, store) = fixture();
    let before = full_cli(&store, false);
    let full: Value = serde_json::from_slice(&before).unwrap();
    let id = full["manifest"]["publication_id"].as_str().unwrap();
    let snapshot_path = store
        .root
        .join(full["manifest"]["snapshot_file"].as_str().unwrap());
    let reader_path = store
        .root
        .join(full["manifest"]["reader_file"].as_str().unwrap());
    let snapshot_bytes = fs::read(&snapshot_path).unwrap();
    let reader_bytes = fs::read(&reader_path).unwrap();
    let record = || {
        store
            .snapshot()
            .unwrap()
            .query_row("SELECT body FROM derived_plans WHERE id=?", [id], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
    };
    let original_record = record();
    let lean_bytes = full_cli(&store, true);
    let lean: Value = serde_json::from_slice(&lean_bytes).unwrap();
    assert_eq!(lean["presentation_version"], "dossier-presentation-v1");
    assert_eq!(
        lean["manifest"],
        selected(
            &full["manifest"],
            &[
                "schema_version",
                "publication_id",
                "basis_hash",
                "reader_file",
                "snapshot_file"
            ]
        )
    );
    let mut expected = selected(
        &full["dossier"],
        &[
            "schema_version",
            "basis_hash",
            "entities",
            "predictions",
            "summary",
            "providers",
            "identity_lineage",
            "maps",
            "animals",
            "scope",
        ],
    );
    expected["geography"] = json!({"sites":full["dossier"]["geography"]["sites"].as_array().unwrap().iter().map(|site|selected(site,&["subject","display_label","source_ids"])).collect::<Vec<_>>()});
    assert_eq!(lean["dossier"], expected);
    assert_eq!(lean["reader"], full["reader"]);
    for field in ["entities", "predictions", "maps", "animals"] {
        assert!(
            !lean["dossier"][field].as_array().unwrap().is_empty(),
            "fixture must exercise {field}"
        );
    }
    assert!(lean["dossier"].get("sources").is_none());
    assert!(lean["dossier"].get("evidence").is_none());
    assert!(lean_bytes.len() < before.len());
    let mut historical = Vec::new();
    publication::write_presentation(&store, Some(id), &mut historical).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&historical).unwrap(), lean);
    assert_eq!(full_cli(&store, false), before);
    assert_eq!(record(), original_record);
    assert_eq!(fs::read(snapshot_path).unwrap(), snapshot_bytes);
    assert_eq!(fs::read(reader_path).unwrap(), reader_bytes);
    let finding = full["dossier"]["predictions"][0]["id"].as_str().unwrap();
    // Compare the same JSON transport boundary on both sides. The fixture
    // deliberately contains a legacy floating-point parse/serialize cycle.
    let evidence: Value = serde_json::from_slice(
        &serde_json::to_vec(&publication::evidence(&store, id, finding).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(!evidence["evidence"].as_array().unwrap().is_empty());
    assert!(!evidence["sources"].as_array().unwrap().is_empty());
    assert!(
        evidence["sources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|source| full["dossier"]["sources"][source["id"].as_str().unwrap()] == *source)
    );
}

#[test]
fn presentation_verifies_full_artifacts_before_output_and_ignores_resume_policy() {
    for corruption in ["none", "snapshot", "reader", "schema"] {
        let (_root, store) = fixture();
        let saved = publication::load(&store, None).unwrap();
        store
            .write(|tx| {
                tx.set(
                    "fresh_pipeline",
                    r#"{"version":"unavailable-future-policy"}"#,
                )
            })
            .unwrap();
        match corruption {
            "snapshot" => fs::write(store.root.join(&saved.manifest.snapshot_file), b"{}").unwrap(),
            "reader" => {
                fs::write(store.root.join(&saved.manifest.reader_file), b"changed").unwrap()
            }
            "schema" => {
                let mut value = serde_json::to_value(&saved).unwrap();
                value["manifest"]["schema_version"] = json!("unsupported-future-dossier");
                store
                    .write(|tx| {
                        Ok(tx.execute(
                            "UPDATE derived_plans SET body=? WHERE id=?",
                            rusqlite::params![value.to_string(), saved.manifest.publication_id],
                        )?)
                    })
                    .unwrap();
            }
            _ => {}
        }
        let old = publication::load(&store, None)
            .map(|_| ())
            .map_err(|e| e.to_string());
        let mut output = Vec::new();
        let presented =
            publication::write_presentation(&store, None, &mut output).map_err(|e| e.to_string());
        assert_eq!(presented, old);
        assert_eq!(presented.is_ok(), corruption == "none");
        if presented.is_err() {
            assert!(output.is_empty());
        }
    }
}
