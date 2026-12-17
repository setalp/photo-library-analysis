use library_atlas::{execution, inventory, scouting, store::Store};
use serde_json::json;
use std::{fs, io::Write, path::Path};
fn zip(path: &Path) {
    let mut z = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, body) in [
        ("photo.jpg", b"photo bytes".as_slice()),
        ("clip.mp4", b"VIDEO_BYTES_BAD"),
        ("clip.mp4.json", b"invalid json"),
        ("other.webm", b"VIDEO_BYTES_BAD"),
    ] {
        z.start_file(
            name,
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        z.write_all(body).unwrap();
    }
    z.finish().unwrap();
    // Corrupt both video payloads without changing the central-directory CRC.
    let mut b = fs::read(path).unwrap();
    let needle = b"VIDEO_BYTES_BAD";
    for i in 0..b.len() - needle.len() {
        if &b[i..i + needle.len()] == needle {
            b[i] = b'X';
        }
    }
    fs::write(path, b).unwrap();
}
#[test]
fn photo_only_skips_video_payloads_and_sidecars_even_with_invalid_crc() {
    let d = tempfile::tempdir().unwrap();
    let archive = d.path().join("input.zip");
    zip(&archive);
    let mut s = Store::open(&d.path().join("run")).unwrap();
    execution::initialize(&s, None).unwrap();
    let mut events = vec![];
    let inv = inventory::import(&mut s, &[archive], None, None, |p| events.push(p)).unwrap();
    let last = events.last().unwrap();
    assert_eq!((last.completed, last.total, last.reused), (1, 1, 0));
    assert!(
        events
            .iter()
            .any(|p| p.stage == "Reading archive directories" && p.completed == p.total)
    );
    inventory::import(&mut s, &[], None, None, |p| events.push(p)).unwrap();
    let last = events.last().unwrap();
    assert_eq!((last.completed, last.total, last.reused), (1, 1, 1));
    assert!(inv.complete);
    assert_eq!(inv.assets.len(), 1);
    assert_eq!(inv.coverage.skipped_videos, 2);
    assert_eq!(inv.coverage.skipped_video_sidecars, 1);
    assert_eq!(inv.coverage.failed_entries, 0);
    assert_eq!(
        s.snapshot()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM entries WHERE status='skipped' AND digest IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    let again = inventory::import(&mut s, &[], None, None, |_| {}).unwrap();
    assert_eq!(again.snapshot, inv.snapshot);
}

#[test]
fn unsupported_payloads_and_case_variant_video_sidecars_are_skipped_and_counted() {
    let d = tempfile::tempdir().unwrap();
    let archive = d.path().join("input.zip");
    let mut z = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for (name, bytes) in [
        ("photo.jpg", b"photo bytes".as_slice()),
        ("raw.CR2", b"UNSUPPORTED_BAD"),
        ("raw.DNG", b"UNSUPPORTED_BAD"),
        ("unknown.mp", b"UNSUPPORTED_BAD"),
        ("CLIP.MP4.JSON", b"bad json"),
        ("CLIP.WEBM.SUPPLEMENTAL-METADATA.JSON", b"bad json"),
        ("clip.mp4(1).json", b"bad json"),
    ] {
        z.start_file(
            name,
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        z.write_all(bytes).unwrap();
    }
    z.finish().unwrap();
    let mut bytes = fs::read(&archive).unwrap();
    let needle = b"UNSUPPORTED_BAD";
    for i in 0..bytes.len() - needle.len() {
        if &bytes[i..i + needle.len()] == needle {
            bytes[i] = b'X';
        }
    }
    fs::write(&archive, bytes).unwrap();
    let mut s = Store::open(&d.path().join("run")).unwrap();
    execution::initialize(&s, None).unwrap();
    let inv = inventory::import(&mut s, &[archive], None, None, |_| {}).unwrap();
    assert_eq!(inv.coverage.unique_stills, 1);
    assert_eq!(inv.coverage.failed_entries, 0);
    assert_eq!(inv.coverage.skipped_video_sidecars, 3);
    assert_eq!(inv.coverage.skipped_unsupported_entries, 3);
    assert_eq!(inv.coverage.skipped_unsupported_types["mp"], 1);
    assert_eq!(
        inv.coverage.skipped_videos, 0,
        "Unknown .mp is not asserted to be a video"
    );
    assert_eq!(
        s.snapshot()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM entries WHERE status='skipped' AND digest IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}
#[test]
fn verified_cache_reuses_repairs_corruption_and_rejects_changed_archive() {
    let d = tempfile::tempdir().unwrap();
    let archive = d.path().join("input.zip");
    zip(&archive);
    let mut s = Store::open(&d.path().join("run")).unwrap();
    execution::initialize(&s, None).unwrap();
    let inv =
        inventory::import(&mut s, std::slice::from_ref(&archive), None, None, |_| {}).unwrap();
    let a = &inv.assets[0];
    let first = inventory::extract(&s, a).unwrap();
    let path = first.path().to_path_buf();
    assert!(path.starts_with(s.root.join("source-cache")));
    let second = inventory::extract(&s, a).unwrap();
    assert_eq!(second.path(), path);
    drop(first);
    drop(second);
    fs::write(&path, b"damaged local cache").unwrap();
    let recovered = inventory::extract(&s, a).unwrap();
    assert_eq!(fs::read(recovered.path()).unwrap(), b"photo bytes");
    drop(recovered);
    let mut changed = fs::OpenOptions::new().append(true).open(&archive).unwrap();
    changed.write_all(b"changed archive").unwrap();
    assert!(
        inventory::extract(&s, a)
            .err()
            .unwrap()
            .to_string()
            .contains("Archive changed")
    );
}
#[test]
fn malformed_ocr_geometry_preserves_text_without_rewriting_valid_siblings() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    let valid = json!({"text":"Father: Alex","box":[0.1,0.1,0.4,0.1],"confidence":0.99});
    let edge = json!({"text":"पिता","box":[-0.00000001,0.1,0.4,0.1],"confidence":0.9});
    let invalid = json!({"text":"Name: Alex","box":[-0.1,0.1,0.4,0.1],"confidence":0.99});
    let body = json!({"ocr":[valid,edge,invalid,{"text":"   "},{"text":42}]});
    assert!(scouting::checked_native(&s, body.clone(), "ocr").is_err());
    execution::initialize(&s, None).unwrap();
    let checked = scouting::checked_native(&s, body, "ocr").unwrap();
    assert_eq!(checked["ocr"].as_array().unwrap().len(), 3);
    assert_eq!(checked["ocr"][0], valid);
    assert_eq!(checked["normalized_regions"][0]["raw"], edge);
    assert_eq!(checked["text_only_regions"][0]["raw"], invalid);
    assert_eq!(checked["rejected_regions"].as_array().unwrap().len(), 2);
    assert_eq!(checked["ocr"][2]["text"], invalid["text"]);
    assert_eq!(checked["ocr"][2]["confidence"], invalid["confidence"]);
    assert!(checked["ocr"][2].get("box").is_none());
    let ctx = library_atlas::grounding::context(&[], &checked);
    assert_eq!(ctx["ocr"][2]["id"], "T3");
    assert_eq!(ctx["ocr"][2]["geometry_warning"], "unusable_box");
    assert!(
        library_atlas::grounding::literal_fields(&ctx)
            .iter()
            .any(|f| f.ocr_id == "T3" && f.status == "text_only_ocr_unverified")
    );
}

#[test]
fn native_ocr_edge_overhangs_keep_text_and_record_original_geometry() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    execution::initialize(&s, None).unwrap();
    // Actual public-fixture Vision results that previously became six rejected
    // rows across three repetitions. Their visible intersections are usable.
    let rows = json!([
        {"box":[0.045222715676429694,0.8834738660365214,0.5861885150273641,0.1272859672705332],"confidence":1,"text":"»> markers = np.zeros like(coins)"},
        {"box":[0.7009265074776594,0.957377319559458,0.05981469027314257,0.04744018600786548],"confidence":1,"text":"S0Oの"},
        {"box":[-0.03,0.1,0.4,0.1],"text":"wide label"},
        {"box":[-0.03,0.1,0.2,0.1],"text":"too far outside"},
        {"box":[-0.01,0.1,0.02,0.1],"text":"mostly outside"}
    ]);
    let checked = scouting::checked_native(&s, json!({"ocr":rows}), "ocr").unwrap();
    assert_eq!(checked["ocr"].as_array().unwrap().len(), 5);
    assert_eq!(checked["text_only_regions"].as_array().unwrap().len(), 2);
    assert!(checked.get("rejected_regions").is_none());
    for i in 3..5 {
        assert_eq!(checked["ocr"][i]["text"], rows[i]["text"]);
        assert!(checked["ocr"][i].get("box").is_none());
    }
    assert_eq!(checked["ocr_geometry_policy"], execution::OCR_GEOMETRY);
    for i in 0..3 {
        assert_eq!(checked["ocr"][i]["text"], rows[i]["text"]);
        assert_eq!(checked["ocr"][i]["confidence"], rows[i]["confidence"]);
        assert_eq!(checked["normalized_regions"][i]["raw"], rows[i]);
        let b = checked["ocr"][i]["box"].as_array().unwrap();
        assert!(b[0].as_f64().unwrap() + b[2].as_f64().unwrap() <= 1.);
        assert!(b[1].as_f64().unwrap() + b[3].as_f64().unwrap() <= 1.);
    }
}

#[test]
fn image_preview_is_bounded_while_complete_ocr_and_region_ids_survive() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    let rows = (0..69).map(|i| json!({"text":format!("Course {i}: {}", "शिक्षा methods ".repeat(8)),"confidence":0.99})).collect::<Vec<_>>();
    let ocr = json!({"ocr":rows});
    let original = ocr.clone();
    let old = library_atlas::workflow::image_context(&s, &[], &ocr).unwrap();
    assert_eq!(old["ocr"].as_array().unwrap().len(), 40);
    execution::initialize(&s, None).unwrap();
    let preview = library_atlas::workflow::image_context(&s, &[], &ocr).unwrap();
    let kept = preview["ocr"].as_array().unwrap();
    assert!(!kept.is_empty() && kept.len() < 40);
    assert!(preview["ocr"].to_string().len() <= 1024);
    assert_eq!(
        kept.len() as u64 + preview["ocr_regions_omitted"].as_u64().unwrap(),
        69
    );
    for (i, row) in kept.iter().enumerate() {
        assert_eq!(row["id"], format!("T{}", i + 1));
        assert_eq!(row["text"], original["ocr"][i]["text"]);
    }
    assert_eq!(ocr, original);
    assert_eq!(preview["full_ocr_retained_separately"], true);
}
