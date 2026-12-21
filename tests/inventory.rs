use library_atlas::{
    inventory, metadata,
    model::{Asset, Metadata},
    report, sampling,
    store::Store,
};
use serde_json::json;
use std::{fs::File, io::Write, path::Path};

fn zip(path: &Path, entries: &[(&str, &[u8])]) {
    let mut w = zip::ZipWriter::new(File::create(path).unwrap());
    for (name, bytes) in entries {
        w.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap();
}

#[test]
fn cross_part_metadata_dedup_resume_and_deterministic_export() {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a.zip");
    let b = d.path().join("b.zip");
    zip(
        &a,
        &[
            ("Photos/a.jpg", b"original"),
            ("Album/a.jpg", b"original"),
            ("Photos/clip.mp4", b"movie"),
            ("Notes/readme.txt", b"note"),
        ],
    );
    let side=json!({"title":"a.jpg","photoTakenTime":{"timestamp":"1743854400"},"geoData":{"latitude":12.9,"longitude":77.6}}).to_string();
    zip(
        &b,
        &[
            ("Photos/a.jpg.supplemental-metadata.json", side.as_bytes()),
            ("Photos/b.png", b"second"),
        ],
    );
    let mut store = Store::open(&d.path().join("run")).unwrap();
    let partial =
        inventory::import(&mut store, &[a.clone(), b.clone()], None, Some(2), |_| {}).unwrap();
    assert!(!partial.complete);
    assert_eq!(partial.coverage.queued_entries, 4);
    assert!(sampling::candidates(&partial, 1.0, "test", 2, 2).is_err());
    let full = inventory::import(&mut store, &[], None, None, |_| {}).unwrap();
    assert!(full.complete);
    assert_eq!(full.coverage.entries, 6);
    assert_eq!(full.coverage.unique_stills, 2);
    assert_eq!(full.coverage.unique_videos, 1);
    assert_eq!(full.coverage.duplicate_copies, 1);
    assert_eq!(full.coverage.matched_sidecars, 1);
    let photo = full.assets.iter().find(|a| a.copies.len() == 2).unwrap();
    assert_eq!(photo.capture_day.as_deref(), Some("2025-04-05"));
    assert_eq!(photo.gps, Some([12.9, 77.6]));
    let again = inventory::import(&mut store, &[], None, None, |_| {}).unwrap();
    assert_eq!(full.snapshot, again.snapshot);
    assert_eq!(report::render(&full), report::render(&again));
    let original = inventory::extract(&store, photo).unwrap();
    assert_eq!(std::fs::read(original.path()).unwrap(), b"original");
    let mut shuffled = full.clone();
    shuffled.assets.reverse();
    let plan = sampling::candidates(&full, 50.0, "test", 2, 2).unwrap();
    assert_eq!(
        plan,
        sampling::candidates(&shuffled, 50.0, "test", 2, 2).unwrap()
    );
    assert_eq!(plan.target, 1);
    assert_eq!(plan.reserve.len(), 1);
    assert_eq!(plan.faces.len(), 2);
    assert!(sampling::candidates(&full, f64::NAN, "test", 2, 2).is_err());
}

#[test]
fn ambiguous_cross_archive_names_never_supply_dates() {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a.zip");
    let b = d.path().join("b.zip");
    let side = br#"{"title":"same.jpg","photoTakenTime":{"timestamp":"1000000000"}}"#;
    zip(
        &a,
        &[("Photos/same.jpg", b"one"), ("Photos/same.jpg.json", side)],
    );
    zip(&b, &[("Photos/same.jpg", b"two")]);
    let mut store = Store::open(&d.path().join("run")).unwrap();
    let inv = inventory::import(&mut store, &[a, b], None, None, |_| {}).unwrap();
    assert_eq!(inv.coverage.ambiguous_sidecars, 1);
    assert!(inv.assets.iter().all(|a| a.capture_day.is_none()));
}

#[test]
fn invalid_sidecars_and_unknown_assets_stay_accounted() {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a.zip");
    zip(
        &a,
        &[
            ("../escape.jpg", b"pixels"),
            ("broken.json", b"{"),
            ("unsupported.raw", b"bytes"),
        ],
    );
    let mut store = Store::open(&d.path().join("run")).unwrap();
    let inv = inventory::import(&mut store, &[a], None, None, |_| {}).unwrap();
    assert_eq!(inv.coverage.entries, 3);
    assert_eq!(inv.coverage.failed_entries, 1);
    assert_eq!(inv.coverage.other_entries, 1);
    assert!(!d.path().join("escape.jpg").exists());
}

#[test]
fn report_cli_accepts_a_bare_relative_output_filename() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("input.zip");
    zip(&archive, &[("photo.jpg", b"fictional pixels")]);
    let work = dir.path().join("run");
    let mut store = Store::open(&work).unwrap();
    let inv = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();
    drop(store);

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_library-atlas"))
        .current_dir(dir.path())
        .arg("--work")
        .arg(&work)
        .args(["report", "--output", "report.md"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("report.md")).unwrap(),
        report::render(&inv)
    );
}

#[test]
fn earlier_atlas_workspaces_are_rejected_before_the_database_is_touched() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let marker = br#"{"format":"library-atlas/1","run_id":"old"}"#;
    std::fs::write(root.join("atlas.json"), marker).unwrap();
    std::fs::write(root.join("atlas.sqlite3"), b"old saved bytes").unwrap();
    for opened in [Store::open(root), Store::open_live(root)] {
        assert!(
            opened
                .err()
                .unwrap()
                .to_string()
                .contains("Unsupported workspace format")
        );
    }
    assert_eq!(std::fs::read(root.join("atlas.json")).unwrap(), marker);
    assert_eq!(
        std::fs::read(root.join("atlas.sqlite3")).unwrap(),
        b"old saved bytes"
    );
    assert!(!root.join("atlas.lock").exists());
}

#[test]
fn changed_archive_and_legacy_workspace_are_rejected() {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a.zip");
    zip(&a, &[("a.jpg", b"one")]);
    let mut store = Store::open(&d.path().join("run")).unwrap();
    inventory::import(&mut store, std::slice::from_ref(&a), None, None, |_| {}).unwrap();
    zip(&a, &[("a.jpg", b"other")]);
    assert!(inventory::import(&mut store, &[], None, None, |_| {}).is_err());
    let legacy = d.path().join("legacy");
    std::fs::create_dir(&legacy).unwrap();
    std::fs::write(legacy.join("study.sqlite3"), b"keep").unwrap();
    assert!(Store::open(&legacy).is_err());
    assert_eq!(
        std::fs::read(legacy.join("study.sqlite3")).unwrap(),
        b"keep"
    );
}

fn asset(meta: Metadata) -> Asset {
    Asset {
        id: "A1".into(),
        kind: "still".into(),
        copies: vec![],
        metadata: meta,
        capture_day: None,
        capture_utc: None,
        date_conflict: false,
        gps: None,
        gps_conflict: false,
        origin: "unknown".into(),
    }
}

#[test]
fn conflicts_do_not_invent_dates_or_places() {
    let mut meta = Metadata::default();
    meta.add("one", "capture_utc", "2025-01-01T10:00:00Z");
    meta.add("two", "capture_utc", "2025-02-01T10:00:00Z");
    meta.add("one", "gps", json!([12.0, 77.0]));
    meta.add("two", "gps", json!([42.0, -70.0]));
    let mut a = asset(meta);
    metadata::resolve_with(&mut a, None);
    assert!(a.date_conflict && a.gps_conflict);
    assert!(a.capture_day.is_none() && a.gps.is_none());
    assert_eq!(
        a.metadata
            .values
            .iter()
            .filter(|v| v.field != "gps_resolution" && v.field != "date_resolution")
            .count(),
        4
    );
    let resolution = a
        .metadata
        .values
        .iter()
        .find(|v| v.field == "gps_resolution")
        .unwrap();
    assert_eq!(resolution.value["region_usable"], false);
}

#[test]
fn local_midnight_does_not_invent_a_timezone_or_conflict() {
    let mut meta = Metadata::default();
    meta.add("exif", "capture_local", "2025-01-02T00:30:00");
    meta.add("takeout", "capture_utc", "2025-01-01T19:00:00Z");
    let mut a = asset(meta);
    metadata::resolve_with(&mut a, None);
    assert!(!a.date_conflict);
    assert_eq!(a.capture_day.as_deref(), Some("2025-01-02"));
    assert!(!a.metadata.values.iter().any(|v| v.field == "offset_raw"));
}

#[test]
fn zero_placeholders_remain_raw_and_printed_dates_are_not_capture_dates() {
    let m = metadata::sidecar(
        &json!({"geoData":{"latitude":0,"longitude":0,"altitude":0},"description":"Birthday 12/04/2000","creationTime":{"timestamp":"1000000000"}}),
        "fixture",
    );
    let mut a = asset(m);
    metadata::resolve_with(&mut a, None);
    assert!(a.capture_day.is_none() && a.gps.is_none());
    assert!(a.metadata.values.iter().any(|v| v.field == "geoData"));
    assert!(a.metadata.values.iter().any(|v| v.field == "upload_utc"));
}

#[test]
fn geography_uses_physical_distance_across_date_line() {
    let distance = metadata::distance_km([0.0, 179.99], [0.0, -179.99]);
    assert!((2.0..2.5).contains(&distance));
    assert!(metadata::distance_km([89.0, 0.0], [89.0, 1.0]) < 2.0);
}

#[test]
fn the_camera_record_outranks_a_sidecar_a_timezone_can_explain() {
    let mut meta = Metadata::default();
    meta.add("exif", "capture_local", "2025-03-01T23:30:00");
    meta.add("exif", "capture_utc", "2025-03-01T18:00:00Z");
    // Google stored the camera's wall clock as UTC: 5.5 hours off.
    meta.add("takeout", "capture_utc", "2025-03-01T23:30:00Z");
    let mut a = asset(meta);
    metadata::resolve_with(&mut a, None);
    assert!(!a.date_conflict);
    assert_eq!(a.capture_day.as_deref(), Some("2025-03-01"));
    assert_eq!(a.capture_utc.as_deref(), Some("2025-03-01T18:00:00Z"));

    let mut meta = Metadata::default();
    meta.add("exif", "capture_local", "2025-03-01T10:00:00");
    meta.add("takeout", "capture_utc", "2025-03-04T10:00:00Z");
    let mut a = asset(meta);
    metadata::resolve_with(&mut a, None);
    assert!(a.date_conflict, "three days apart is not a timezone");
    assert!(a.capture_day.is_none());
}

#[test]
fn sidecar_only_photos_take_the_library_offset_for_their_local_day() {
    let camera = |local: &str, utc: &str| {
        let mut meta = Metadata::default();
        meta.add("exif", "capture_local", local);
        meta.add("takeout", "capture_utc", utc);
        asset(meta)
    };
    let library = [
        camera("2025-01-01T10:00:00", "2025-01-01T04:30:00Z"),
        camera("2025-01-02T20:15:00", "2025-01-02T14:45:00Z"),
        camera("2025-01-03T08:00:00", "2025-01-03T02:30:00Z"),
        camera("2025-01-04T08:00:00", "2025-01-04T08:00:00Z"),
    ];
    assert_eq!(metadata::library_offset_minutes(&library), Some(330));
    assert_eq!(metadata::library_offset_minutes(&library[..2]), None);

    let evening = || {
        let mut meta = Metadata::default();
        meta.add("takeout", "capture_utc", "2025-03-01T20:00:00Z");
        meta
    };
    let mut a = asset(evening());
    metadata::resolve_with(&mut a, Some(330));
    assert_eq!(a.capture_day.as_deref(), Some("2025-03-02"));
    let mut a = asset(evening());
    metadata::resolve_with(&mut a, None);
    assert_eq!(a.capture_day.as_deref(), Some("2025-03-01"));
    // Summer time in a zone west of its solar time still fits (Paris, CEST).
    let mut meta = Metadata::default();
    meta.add("takeout", "capture_utc", "2025-07-01T23:30:00Z");
    meta.add("takeout", "gps", json!([48.86, 2.35]));
    let mut a = asset(meta);
    metadata::resolve_with(&mut a, Some(120));
    assert_eq!(a.capture_day.as_deref(), Some("2025-07-02"));
    // Across the dateline: UTC+13 fits Tonga at 175°W.
    let mut meta = Metadata::default();
    meta.add("takeout", "capture_utc", "2025-07-01T12:00:00Z");
    meta.add("takeout", "gps", json!([-21.14, -175.2]));
    let mut a = asset(meta);
    metadata::resolve_with(&mut a, Some(780));
    assert_eq!(a.capture_day.as_deref(), Some("2025-07-02"));
    // GPS far from the library's usual zone uses the photo's own longitude.
    let mut meta = evening();
    meta.add("takeout", "gps", json!([40.7, -74.0]));
    let mut a = asset(meta);
    metadata::resolve_with(&mut a, Some(330));
    assert_eq!(a.capture_day.as_deref(), Some("2025-03-01"));
}

#[test]
fn numbered_duplicate_sidecars_attach_to_the_numbered_copy() {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a.zip");
    let side =
        |ts: &str| json!({"title":"IMG_1.jpg","photoTakenTime":{"timestamp":ts}}).to_string();
    let (first, second, third) = (side("1735732800"), side("1738411200"), side("1740830400"));
    zip(
        &a,
        &[
            ("Photos/IMG_1.jpg", b"first"),
            ("Photos/IMG_1(1).jpg", b"second"),
            ("Photos/IMG_1(2).jpg", b"third"),
            ("Photos/IMG_1.jpg.json", first.as_bytes()),
            ("Photos/IMG_1.jpg(1).json", second.as_bytes()),
            (
                "Photos/IMG_1.jpg.supplemental-metad(2).json",
                third.as_bytes(),
            ),
        ],
    );
    let mut store = Store::open(&d.path().join("run")).unwrap();
    let inv = inventory::import(&mut store, &[a], None, None, |_| {}).unwrap();
    assert_eq!(inv.coverage.matched_sidecars, 3);
    assert_eq!(inv.coverage.conflicting_dates, 0);
    let day = |member: &str| {
        inv.assets
            .iter()
            .find(|a| a.copies[0].member == member)
            .and_then(|a| a.capture_day.clone())
    };
    assert_eq!(day("Photos/IMG_1.jpg").as_deref(), Some("2025-01-01"));
    assert_eq!(day("Photos/IMG_1(1).jpg").as_deref(), Some("2025-02-01"));
    assert_eq!(day("Photos/IMG_1(2).jpg").as_deref(), Some("2025-03-01"));
}

#[test]
fn a_camera_default_date_shared_by_many_photos_is_left_undated() {
    let dated = |instant: &str, day: &str| {
        let mut a = asset(Metadata::default());
        a.capture_utc = Some(instant.into());
        a.capture_day = Some(day.into());
        a
    };
    // Midnight on 1 January in a UTC-03:00 zone, shared by many photos.
    let mut assets: Vec<Asset> = (0..12)
        .map(|_| dated("2010-01-01T03:00:00Z", "2010-01-01"))
        .collect();
    // A real New Year photo, a busy real second and a shared default on another
    // date all keep their dates.
    assets.push(dated("2018-01-01T03:00:07Z", "2018-01-01"));
    assets.extend((0..12).map(|_| dated("2014-08-09T10:15:42Z", "2014-08-09")));
    assets.extend((0..12).map(|_| dated("2012-05-19T00:00:00Z", "2012-05-19")));
    assert_eq!(metadata::clear_placeholder_dates(assets.iter_mut()), 12);
    assert!(
        assets[..12]
            .iter()
            .all(|a| a.capture_day.is_none() && a.capture_utc.is_none())
    );
    assert!(assets[..12].iter().all(|a| {
        a.metadata
            .warnings
            .iter()
            .any(|w| w.contains("camera default"))
    }));
    assert!(assets[12..].iter().all(|a| a.capture_day.is_some()));
    // The date they carried can be read back, for the cloud pack's note.
    assert_eq!(
        metadata::cleared_placeholder(&assets[0]).as_deref(),
        Some("2010-01-01")
    );
    assert_eq!(metadata::cleared_placeholder(&assets[12]), None);
    // East of Greenwich the local New Year is still 31 December in UTC.
    let mut east: Vec<Asset> = (0..12)
        .map(|_| dated("2002-12-31T22:00:00Z", "2003-01-01"))
        .collect();
    assert_eq!(metadata::clear_placeholder_dates(east.iter_mut()), 12);
    assert_eq!(
        metadata::cleared_placeholder(&east[0]).as_deref(),
        Some("2003-01-01")
    );
    // Too few photos share the instant to call it a default.
    let mut few: Vec<Asset> = (0..3)
        .map(|_| dated("2010-01-01T03:00:00Z", "2010-01-01"))
        .collect();
    assert_eq!(metadata::clear_placeholder_dates(few.iter_mut()), 0);
}

#[test]
fn import_writes_only_a_summary_and_report_keeps_the_full_listing() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("springfield.zip");
    zip(&archive, &[("alex-morgan.jpg", b"fictional pixels")]);
    let work = dir.path().join("run");
    let mut store = Store::open(&work).unwrap();
    let inv = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();
    report::export(&store, &work.join("inventory.md")).unwrap();
    let summary = std::fs::read_to_string(work.join("inventory.md")).unwrap();
    assert!(summary.starts_with(&report::render_summary(&inv)));
    assert!(!summary.contains("```jsonl"));
    assert!(!summary.contains(&inv.assets[0].id));
    let full = report::render(&inv);
    assert!(full.starts_with(&report::render_summary(&inv)));
    assert!(full.contains("```jsonl") && full.contains(&inv.assets[0].id));
}
