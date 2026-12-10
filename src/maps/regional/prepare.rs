use super::archive::{Archive, RangeRead, TileRef};
use super::*;
use crate::maps::{MapFeature, PackFile, PackManifest, PackSource};
use std::io::Write;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TileReceipt {
    pub id: u64,
    pub z: u8,
    pub x: u32,
    pub y: u32,
    pub bytes: usize,
    pub sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TileManifest {
    pub schema_version: String,
    pub region_id: String,
    pub source: SourcePin,
    pub coverage: GeoBounds,
    pub zoom: u8,
    pub metadata_sha256: String,
    pub tiles: Vec<TileReceipt>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inspection {
    pub tile_manifest: TileManifest,
    pub tile_manifest_sha256: String,
    pub tile_count: usize,
    pub feature_counts: BTreeMap<String, usize>,
    pub named_features: usize,
    pub english_named_features: usize,
    pub expanded_feature_bytes: u64,
    pub omitted_world_edge_features: usize,
    pub metadata: serde_json::Value,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    schema_version: String,
    input: String,
    receipt: PreparationReceipt,
}
fn checked_sha(path: &Path, control: &Control) -> Result<String> {
    ensure!(
        !fs::symlink_metadata(path)?.file_type().is_symlink(),
        "Regional artifact symlink rejected"
    );
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 128 * 1024];
    loop {
        control.check()?;
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    Ok(format!("{:x}", digest.finalize()))
}
fn input_key(spec: &RegionSpec, resources: &Resources) -> Result<String> {
    Ok(sha(&serde_json::to_vec(&(
        PRODUCER,
        crate::maps::stable_json(spec.clone())?,
        &resources.font_sha256,
        &resources.font_license_sha256,
        &resources.style_sha256,
    ))?))
}
fn cache_hit(
    spec: &RegionSpec,
    resources: &Resources,
    output: &Path,
    limits: &Limits,
    control: &Control,
) -> Result<Option<PreparationReceipt>> {
    if !output.exists() {
        return Ok(None);
    }
    ensure!(
        !fs::symlink_metadata(output)?.file_type().is_symlink(),
        "Regional output symlink rejected"
    );
    let bytes = read_file(&output.join("preparation-receipt.json"), 64 * 1024, control)?;
    let saved: Saved = serde_json::from_slice(&bytes)?;
    ensure!(
        saved.schema_version == "atlas-regional-preparation-cache-v1"
            && saved.input == input_key(spec, resources)?,
        "Regional output belongs to different inputs"
    );
    let manifest = crate::maps::packs::read_manifest(output)?;
    let provenance_bytes = read_file(&output.join("source-provenance.json"), 1024 * 1024, control)?;
    let provenance: TileManifest = serde_json::from_slice(&provenance_bytes)?;
    ensure!(
        sha(&provenance_bytes) == saved.receipt.source_receipt_sha256
            && manifest
                .sources
                .iter()
                .any(|s| s.sha256 == saved.receipt.source_receipt_sha256)
            && provenance.schema_version == "atlas-pmtiles-tile-manifest-v1"
            && provenance.region_id == spec.id
            && provenance.zoom == spec.zoom
            && crate::maps::stable_json(provenance.coverage)?
                == crate::maps::stable_json(spec.coverage)?
            && serde_json::to_vec(&provenance.source)? == serde_json::to_vec(&spec.source)?
            && provenance.tiles.len() == saved.receipt.tile_count,
        "Regional saved source provenance changed"
    );
    ensure!(
        crate::model::digest(&serde_json::to_vec(&manifest)?) == saved.receipt.pack_manifest_sha256
            && saved.receipt.region_id == spec.id,
        "Regional saved pack receipt changed"
    );
    ensure!(
        manifest.files.iter().map(|f| f.bytes).sum::<u64>() <= limits.output_bytes,
        "Saved regional output exceeds preparation allowance"
    );
    for file in &manifest.files {
        let mut path = output.to_owned();
        for part in Path::new(&file.path).components() {
            path.push(part);
            ensure!(
                !fs::symlink_metadata(&path)?.file_type().is_symlink(),
                "Regional output contains a symlink"
            );
        }
        ensure!(
            fs::metadata(&path)?.len() == file.bytes && checked_sha(&path, control)? == file.sha256,
            "Saved regional output changed"
        );
    }
    let mut receipt = saved.receipt;
    receipt.pack_directory = fs::canonicalize(output)?;
    receipt.transferred_bytes = 0;
    receipt.reused_bytes = 0;
    receipt.elapsed_ms = 0;
    Ok(Some(receipt))
}
pub(super) fn read_file(path: &Path, cap: usize, control: &Control) -> Result<Vec<u8>> {
    control.check()?;
    ensure!(
        !fs::symlink_metadata(path)?.file_type().is_symlink(),
        "Regional input symlink rejected"
    );
    let mut bytes = vec![];
    File::open(path)?
        .take(cap as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= cap, "Regional input exceeds size limit");
    control.check()?;
    Ok(bytes)
}
fn resource_files(
    resources: &Resources,
    control: &Control,
) -> Result<Vec<(String, &'static str, Vec<u8>)>> {
    let mut files = vec![];
    for (name, role, expected, cap) in [
        (
            "NotoSans-Regular.ttf",
            "font",
            &resources.font_sha256,
            2 * 1024 * 1024,
        ),
        (
            "LICENSE.txt",
            "license",
            &resources.font_license_sha256,
            1024 * 1024,
        ),
        ("style.json", "style", &resources.style_sha256, 65536),
    ] {
        let bytes = read_file(&resources.directory.join(name), cap, control)?;
        ensure!(sha(&bytes) == *expected, "Regional resource pin mismatch");
        files.push((name.into(), role, bytes));
    }
    Ok(files)
}
pub(super) fn decode<S: RangeRead>(
    spec: &RegionSpec,
    archive: &mut Archive<S>,
    tiles: &[TileRef],
    features: &Path,
    limit: u64,
    limits: &Limits,
    control: &Control,
) -> Result<Inspection> {
    let mut output = File::options()
        .write(true)
        .create_new(true)
        .open(features)?;
    let mut manifest = TileManifest {
        schema_version: "atlas-pmtiles-tile-manifest-v1".into(),
        region_id: spec.id.clone(),
        source: spec.source.clone(),
        coverage: spec.coverage,
        zoom: spec.zoom,
        metadata_sha256: sha(&serde_json::to_vec(&archive.metadata)?),
        tiles: vec![],
    };
    let (mut counts, mut total, mut named, mut english, mut written) =
        (BTreeMap::new(), 0usize, 0usize, 0usize, 0u64);
    let mut omitted_world_edge = 0;
    for tile in tiles {
        control.check()?;
        let bytes = archive.source.read(tile.offset, tile.length, control)?;
        manifest.tiles.push(TileReceipt {
            id: tile.id,
            z: tile.z,
            x: tile.x,
            y: tile.y,
            bytes: bytes.len(),
            sha256: sha(&bytes),
        });
        let expanded = archive::inflate(&bytes, archive.compression, limits.tile_bytes)?;
        let decoded = vector::decode(&expanded, tile, limits, control, |feature: MapFeature| {
            total += 1;
            ensure!(
                total <= limits.features,
                "Regional feature ceiling exceeded"
            );
            let bytes = serde_json::to_vec(&feature)?;
            ensure!(
                bytes.len() <= 2 * 1024 * 1024,
                "Regional feature byte ceiling exceeded"
            );
            let next = written
                .checked_add(bytes.len() as u64 + 1)
                .context("Regional output byte overflow")?;
            ensure!(next <= limit, "Regional output ceiling exceeded");
            output.write_all(&bytes)?;
            output.write_all(b"\n")?;
            written = next;
            let kind = serde_json::to_value(&feature.kind)?
                .as_str()
                .context("Feature kind encoding")?
                .to_owned();
            *counts.entry(kind).or_insert(0) += 1;
            named += usize::from(!feature.names.is_empty());
            english += usize::from(feature.names.contains_key("name:en"));
            Ok(())
        })?;
        omitted_world_edge += decoded.omitted_world_edge;
    }
    ensure!(
        total > 0,
        "Regional source contained no supported detailed features"
    );
    output.sync_all()?;
    let manifest_hash = sha(&serde_json::to_vec(&manifest)?);
    ensure!(
        spec.tile_manifest_sha256.is_empty() || spec.tile_manifest_sha256 == manifest_hash,
        "Regional selected-tile manifest pin mismatch"
    );
    Ok(Inspection {
        tile_manifest_sha256: manifest_hash,
        tile_count: manifest.tiles.len(),
        tile_manifest: manifest,
        feature_counts: counts,
        named_features: named,
        english_named_features: english,
        expanded_feature_bytes: written,
        omitted_world_edge_features: omitted_world_edge,
        metadata: archive.metadata.clone(),
    })
}
fn produce<S: RangeRead>(
    spec: &RegionSpec,
    resources: &Resources,
    archive: &mut Archive<S>,
    tiles: &[TileRef],
    output: &Path,
    limits: &Limits,
    control: &Control,
) -> Result<PreparationReceipt> {
    let parent = output.parent().context("Regional output has no parent")?;
    fs::create_dir_all(parent)?;
    let files = resource_files(resources, control)?;
    // Reserve provenance/manifest/receipt capacity before writing any geometry.
    let reserve = files.iter().map(|(_, _, b)| b.len() as u64).sum::<u64>() + 2 * 1024 * 1024;
    let geometry_limit = limits
        .output_bytes
        .checked_sub(reserve)
        .context("Regional output allowance is too small")?;
    let stage = tempfile::Builder::new()
        .prefix("regional-stage-")
        .tempdir_in(parent)?;
    let inspection = decode(
        spec,
        archive,
        tiles,
        &stage.path().join("features.geojsonl"),
        geometry_limit,
        limits,
        control,
    )?;
    let provenance = serde_json::to_vec(&inspection.tile_manifest)?;
    ensure!(
        provenance.len() <= 1024 * 1024,
        "Regional source provenance exceeds limit"
    );
    let source_sha = sha(&provenance);
    let attribution = "© OpenStreetMap contributors · Protomaps · Natural Earth";
    let attribution_text=b"OpenStreetMap data: ODbL-1.0 https://www.openstreetmap.org/copyright\nNatural Earth: public domain https://www.naturalearthdata.com/about/terms-of-use/\nUpstream immutable source and exact compressed tile hashes are in source-provenance.json.\nFeatures are clipped, quantized Protomaps z15 tile fragments; they do not represent full OSM records, complete addresses or surveyed boundaries.\n";
    let mut roles = vec![("features.geojsonl".to_owned(), "features")];
    for (name, role, bytes) in files {
        control.check()?;
        fs::write(stage.path().join(&name), bytes)?;
        roles.push((name, role));
    }
    fs::write(stage.path().join("source-provenance.json"), provenance)?;
    roles.push(("source-provenance.json".into(), "license"));
    fs::write(stage.path().join("data-attribution.txt"), attribution_text)?;
    roles.push(("data-attribution.txt".into(), "license"));
    let mut entries = vec![];
    for (name, role) in roles {
        control.check()?;
        let path = stage.path().join(&name);
        entries.push(PackFile {
            path: name,
            role: role.into(),
            bytes: fs::metadata(&path)?.len(),
            sha256: checked_sha(&path, control)?,
        });
    }
    let manifest = crate::maps::stable_json(PackManifest {
        schema_version: crate::maps::PACK_SCHEMA.into(),
        pack_id: spec.id.clone(),
        revision: spec.revision.clone(),
        producer: PRODUCER.into(),
        coverage: spec.coverage,
        feature_coverage: inspection
            .feature_counts
            .keys()
            .map(|k| {
                (
                    k.clone(),
                    if inspection.omitted_world_edge_features > 0 {
                        "present_tile_fragments_world_edge_gaps_not_accuracy_audited".into()
                    } else {
                        "present_tile_fragments_quantized_not_accuracy_audited".into()
                    },
                )
            })
            .collect(),
        sources: vec![PackSource {
            url: format!("urn:atlas:pmtiles-tile-manifest:sha256:{source_sha}"),
            release: spec.source.dataset_version.clone(),
            sha256: source_sha.clone(),
            license: "ODbL-1.0; Natural-Earth-public-domain".into(),
            attribution: attribution.into(),
        }],
        files: entries,
        font_postscript_name: "NotoSans-Regular".into(),
    })?;
    let pack_hash = crate::model::digest(&serde_json::to_vec(&manifest)?);
    let absolute =
        fs::canonicalize(parent)?.join(output.file_name().context("Missing regional output name")?);
    let mut receipt=PreparationReceipt{schema_version:"atlas-regional-preparation-v1".into(),region_id:spec.id.clone(),pack_directory:absolute,pack_manifest_sha256:pack_hash,source_receipt_sha256:source_sha,tile_count:inspection.tile_count,feature_counts:inspection.feature_counts,transferred_bytes:0,reused_bytes:0,elapsed_ms:0,warnings:vec!["Protomaps z15 tile fragments are clipped and quantized; provider IDs are not physical-site identities.".into(),"English labels are preferred when supplied; source-name fallback is not certified English.".into(),"The upstream version is immutable, but no full-planet checksum was verified; source-provenance.json binds the exact selected tile bytes.".into(),"Grid padding is clipped at the world/dateline edge; cross-boundary viewports may require other coverage.".into()]};
    if inspection.omitted_world_edge_features > 0 {
        receipt.warnings.push(format!("{} buffered source fragments crossed the finite world edge and were omitted; coverage there is incomplete.",inspection.omitted_world_edge_features));
    }
    fs::write(
        stage.path().join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    fs::write(
        stage.path().join("preparation-receipt.json"),
        serde_json::to_vec(&Saved {
            schema_version: "atlas-regional-preparation-cache-v1".into(),
            input: input_key(spec, resources)?,
            receipt: receipt.clone(),
        })?,
    )?;
    let size = fs::read_dir(stage.path())?
        .map(|entry| entry?.metadata().map(|m| m.len()))
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .sum::<u64>();
    ensure!(
        size <= limits.output_bytes,
        "Regional prepared output exceeded its bound"
    );
    for entry in fs::read_dir(stage.path())? {
        control.check()?;
        File::open(entry?.path())?.sync_all()?;
    }
    File::open(stage.path())?.sync_all()?;
    control.check()?;
    ensure!(
        !output.exists(),
        "Regional output appeared during preparation"
    );
    fs::rename(stage.path(), output)?;
    File::open(parent)?.sync_all()?;
    Ok(receipt)
}
pub(super) fn remote(
    spec: &RegionSpec,
    resources: &Resources,
    cache: &Path,
    output: &Path,
    limits: &Limits,
    cancelled: &AtomicBool,
) -> Result<PreparationReceipt> {
    validate(spec, limits)?;
    let canonical_spec = crate::maps::stable_json(spec.clone())?;
    let spec = &canonical_spec;
    let started = Instant::now();
    let control = Control {
        deadline: started + Duration::from_secs(limits.wall_seconds),
        cancelled,
    };
    control.check()?;
    if let Some(mut receipt) = cache_hit(spec, resources, output, limits, &control)? {
        receipt.elapsed_ms = started.elapsed().as_millis() as u64;
        return Ok(receipt);
    }
    let source = super::remote::RemoteRange::open(&spec.source, cache, limits, &control)?;
    let mut archive = Archive::open(source, limits, &control)?;
    let tiles = archive.plan(spec.coverage, spec.zoom, limits, &control)?;
    archive.source.prefetch(&tiles, &control)?;
    let mut receipt = produce(
        spec,
        resources,
        &mut archive,
        &tiles,
        output,
        limits,
        &control,
    )?;
    receipt.transferred_bytes = archive.source.transferred;
    receipt.reused_bytes = archive.source.reused;
    receipt.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(receipt)
}
