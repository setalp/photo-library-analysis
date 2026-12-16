//! The saved narrative appears in a report only while it matches the findings.
use library_atlas::{
    model::{Asset, FORMAT, Inventory, Metadata},
    prediction::publication,
    store::Store,
};
use serde_json::json;

fn seed(store: &Store, count: usize) {
    let inv = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: format!("fixture-{count}"),
        complete: true,
        coverage: Default::default(),
        issues: vec![],
        assets: (0..count)
            .map(|n| Asset {
                id: format!("source-{n}"),
                kind: "still".into(),
                copies: vec![],
                metadata: Metadata::default(),
                capture_day: Some(format!("2024-0{}-01", n + 1)),
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "camera".into(),
            })
            .collect(),
    };
    store.write(|tx|{
        tx.execute("INSERT OR IGNORE INTO snapshots(id,body) VALUES(?,?)",rusqlite::params![inv.snapshot,serde_json::to_string(&inv)?])?;
        tx.set("inventory",&inv.snapshot)?;
        tx.set("scout_version","fixture")?;
        for asset in &inv.assets {
            let face=|x:f64,axis:usize|{let mut embedding=[0.0;4];embedding[axis]=1.0;json!({"box":[x,0.1,0.15,0.3],"detection_confidence":1.0,"embedding":embedding,"thumbnail":""})};
            let faces=json!({"faces":[face(0.05,0),face(0.3,1),face(0.55,2),face(0.8,3)]});
            tx.execute("INSERT OR IGNORE INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','fixture','done',?,1)",rusqlite::params![format!("faces-{}",asset.id),asset.id,faces.to_string()])?;
                let observed=json!({"observation":{"medium":"photograph","layout":"single_scene","visible":[{"subject":"people","detail":"Two people standing together","face_id":null}],"documentary":[],"uncertainties":[]},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fictional engineering fixture","native_fields":[]});
                tx.execute("INSERT OR IGNORE INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','fixture','done',1,'{}',?)",rusqlite::params![format!("observe-{}",asset.id),asset.id,observed.to_string()])?;
        }
        Ok(())
    }).unwrap();
    library_atlas::scouting::freeze_identity_base(store).unwrap();
    // An owner dossier with one explicitly named connection.
    let people = library_atlas::scouting::people(store).unwrap();
    let owner = people
        .iter()
        .find(|p| {
            p.faces
                .iter()
                .any(|f| f.asset == "source-0" && f.index == 0)
        })
        .unwrap();
    if !owner.owner {
        library_atlas::scouting::feedback(store, "owner", json!({"person":owner.id})).unwrap();
    }
    // Three named connections, so there are enough findings for a profile.
    for (index, label) in [
        (1, "Fictional connection"),
        (2, "Jordan Lee"),
        (3, "Sam Morgan"),
    ] {
        let connection = people
            .iter()
            .find(|p| {
                p.faces
                    .iter()
                    .any(|f| f.asset == "source-0" && f.index == index)
            })
            .unwrap();
        if connection.label.is_none() {
            library_atlas::scouting::feedback(
                store,
                "name",
                json!({"person":connection.id,"label":label}),
            )
            .unwrap();
        }
    }
}

#[test]
fn saved_narrative_is_published_only_while_it_matches_the_findings() {
    use library_atlas::prediction::narrative;
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    seed(&store, 2);
    let (_, dossier) = publication::derive(&store).unwrap();
    assert!(dossier.narrative.is_none());
    let lines = narrative::findings(&dossier);
    // Enough findings that a stale profile is written again, not skipped.
    assert!(lines.len() >= 3, "{lines:?}");
    narrative::save(
        &store,
        &lines,
        vec!["You probably know this person well.".into()],
    )
    .unwrap();
    let (_, with) = publication::derive(&store).unwrap();
    assert_eq!(
        with.narrative.as_ref().unwrap().paragraphs,
        vec!["You probably know this person well."]
    );
    assert_ne!(with.basis_hash, dossier.basis_hash);
    assert_eq!(with.summary.len(), dossier.summary.len());
    // A current profile is not written again after map work.
    let (worker, model) = (
        std::path::Path::new("/fictional/missing-worker"),
        std::path::Path::new("/fictional/missing-model"),
    );
    use library_atlas::prediction::runtime::narrative_after_maps;
    assert!(
        narrative_after_maps(&store, worker, model)
            .unwrap()
            .is_none()
    );
    publication::export(&store).unwrap();
    assert!(
        publication::load(&store, None)
            .unwrap()
            .dossier
            .narrative
            .is_some()
    );
    // Text written from other findings is stale and is not shown.
    narrative::save(
        &store,
        &["[places] something else".to_string()],
        vec!["Old.".into()],
    )
    .unwrap();
    assert!(publication::derive(&store).unwrap().1.narrative.is_none());
    // Renamed findings (a place named by map work, during a run or "Retry
    // map") write the profile again rather than drop it.
    assert!(narrative::written(&store).unwrap());
    let rewritten = narrative_after_maps(&store, worker, model)
        .unwrap()
        .expect("a stale profile is written again");
    // The missing fictional worker is the only thing that stops the rewrite:
    // the findings are enough and the stale text is not reused.
    assert_eq!(rewritten["state"], "unavailable", "{rewritten}");
    assert!(rewritten["reason"].is_string(), "{rewritten}");
    assert!(publication::derive(&store).unwrap().1.narrative.is_none());
}
