//! Bounded preparation of fixed public Protomaps regions.
use crate::maps::GeoBounds;
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
#[path = "regional/archive.rs"]
mod archive;
#[path = "regional/cache.rs"]
mod cache;
#[path = "regional/prepare.rs"]
mod prepare;
#[path = "regional/remote.rs"]
mod remote;
#[path = "regional/vector.rs"]
mod vector;
pub const PRODUCER: &str = "atlas-protomaps-producer-v1";
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePin {
    pub url: String,
    pub version_id: String,
    pub etag: String,
    pub bytes: u64,
    pub dataset_version: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionSpec {
    pub id: String,
    pub revision: String,
    pub coverage: GeoBounds,
    pub zoom: u8,
    pub source: SourcePin,
    pub tile_manifest_sha256: String,
}
#[derive(Clone, Debug)]
pub struct Resources {
    pub directory: PathBuf,
    pub font_sha256: String,
    pub font_license_sha256: String,
    pub style_sha256: String,
}
#[derive(Clone, Debug)]
pub struct Limits {
    pub network_bytes: u64,
    pub range_bytes: usize,
    pub tiles: usize,
    pub tile_bytes: usize,
    pub directory_bytes: usize,
    pub directory_entries: usize,
    pub leaf_directories: usize,
    pub metadata_bytes: usize,
    pub features: usize,
    pub coordinates: usize,
    pub output_bytes: u64,
    pub wall_seconds: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            network_bytes: 256 * 1024 * 1024,
            range_bytes: 16 * 1024 * 1024,
            tiles: 4096,
            tile_bytes: 8 * 1024 * 1024,
            directory_bytes: 4 * 1024 * 1024,
            directory_entries: 500_000,
            leaf_directories: 32,
            metadata_bytes: 1024 * 1024,
            features: 2_000_000,
            coordinates: 100_000,
            output_bytes: 1024 * 1024 * 1024,
            wall_seconds: 300,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreparationReceipt {
    pub schema_version: String,
    pub region_id: String,
    pub pack_directory: PathBuf,
    pub pack_manifest_sha256: String,
    pub source_receipt_sha256: String,
    pub tile_count: usize,
    pub feature_counts: BTreeMap<String, usize>,
    pub transferred_bytes: u64,
    pub reused_bytes: u64,
    pub elapsed_ms: u64,
    pub warnings: Vec<String>,
}
pub fn source_pin() -> SourcePin {
    SourcePin {
 url:"https://s3.us-west-2.amazonaws.com/us-west-2.opendata.source.coop/protomaps/openstreetmap/v4.pmtiles?versionId=440HxKhBAVMB.cR3WUFToSUubTpDm6b7".into(),
 version_id:"440HxKhBAVMB.cR3WUFToSUubTpDm6b7".into(),etag:"\"9e09dd251e816c0ea9208e1e34c28eba-2572\"".into(),bytes:134812420554,
 dataset_version:"protomaps-4.14.3-osm-2026-03-31T04:00:00Z".into(),
}
}
pub const GRID_ZOOM: u8 = 11;
pub const GRID_SIZE: u16 = 2048;
pub fn grid_region(x: u16, y: u16) -> Result<RegionSpec> {
    ensure!(
        x < GRID_SIZE && y < GRID_SIZE,
        "Invalid fixed public map grid cell"
    );
    let latitude = |ty: f64| {
        (std::f64::consts::PI * (1. - 2. * ty / 32768.))
            .sinh()
            .atan()
            .to_degrees()
    };
    let polar = latitude(f64::from(y) * 16.)
        .abs()
        .max(latitude(f64::from(y + 1) * 16.).abs());
    let width = 40075016.68557849 * polar.to_radians().cos() / 32768.;
    let padding = (750. / width).ceil().clamp(2., 8.) as u32;
    let (left, right) = (u32::from(x) * 16, (u32::from(x) + 1) * 16);
    let (top, bottom) = (u32::from(y) * 16, (u32::from(y) + 1) * 16);
    let coverage = GeoBounds {
        west: f64::from(left.saturating_sub(padding)) / 32768. * 360. - 180.,
        east: f64::from((right + padding).min(32768)) / 32768. * 360. - 180.,
        north: latitude(f64::from(top.saturating_sub(padding))),
        south: latitude(f64::from((bottom + padding).min(32768))),
    };
    Ok(RegionSpec {
        id: format!("protomaps-grid-v1-11-{x}-{y}"),
        revision: "v1".into(),
        coverage,
        zoom: 15,
        source: source_pin(),
        tile_manifest_sha256: String::new(),
    })
}
pub fn resources(directory: &Path) -> Result<Resources> {
    let result = Resources {
        directory: directory.to_owned(),
        font_sha256: "b85c38ecea8a7cfb39c24e395a4007474fa5a4fc864f6ee33309eb4948d232d5".into(),
        font_license_sha256: "0dab92d0544f7b233403f14b84a663bdbfa746982eda629e7f4f9ffe1b036feb"
            .into(),
        style_sha256: "a5cb7ef83448156825e3fd350c2703b8ee2ff2c5c3ff86297c18b469e7928f61".into(),
    };
    for (name, expected) in [
        ("NotoSans-Regular.ttf", &result.font_sha256),
        ("LICENSE.txt", &result.font_license_sha256),
        ("style.json", &result.style_sha256),
    ] {
        ensure!(
            crate::maps::sha256_file(&directory.join(name))? == *expected,
            "Regional map resource pin mismatch"
        );
    }
    Ok(result)
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
struct Control<'a> {
    deadline: Instant,
    cancelled: &'a AtomicBool,
}
impl Control<'_> {
    fn check(&self) -> Result<()> {
        ensure!(
            !self.cancelled.load(Ordering::Relaxed),
            "Regional map preparation cancelled"
        );
        ensure!(
            Instant::now() < self.deadline,
            "Regional map preparation deadline exceeded"
        );
        Ok(())
    }
}
fn validate(spec: &RegionSpec, limits: &Limits) -> Result<()> {
    let maximum = Limits::default();
    ensure!(
        limits.network_bytes <= maximum.network_bytes
            && limits.range_bytes > 0
            && limits.range_bytes <= maximum.range_bytes
            && limits.tiles > 0
            && limits.tiles <= maximum.tiles
            && limits.tile_bytes > 0
            && limits.tile_bytes <= maximum.tile_bytes
            && limits.directory_bytes > 0
            && limits.directory_bytes <= maximum.directory_bytes
            && limits.directory_entries > 0
            && limits.directory_entries <= maximum.directory_entries
            && limits.leaf_directories > 0
            && limits.leaf_directories <= maximum.leaf_directories
            && limits.metadata_bytes > 0
            && limits.metadata_bytes <= maximum.metadata_bytes
            && limits.features > 0
            && limits.features <= maximum.features
            && limits.coordinates > 0
            && limits.coordinates <= maximum.coordinates
            && limits.output_bytes <= maximum.output_bytes
            && limits.wall_seconds > 0
            && limits.wall_seconds <= maximum.wall_seconds,
        "Regional preparation limits may only be tightened"
    );
    ensure!(
        serde_json::to_vec(&spec.source)? == serde_json::to_vec(&source_pin())?,
        "Regional source is outside the frozen public catalog"
    );
    ensure!(
        spec.zoom == 15 && spec.revision == "v1",
        "Unsupported regional producer inputs"
    );
    if spec.id == "bengaluru-central-protomaps-4-14-3" {
        ensure!(
            spec.coverage
                == GeoBounds {
                    west: 77.50,
                    south: 12.85,
                    east: 77.70,
                    north: 13.10
                }
                && spec.tile_manifest_sha256
                    == "3bc75f13ecda02436ec6c21cedb812b7b1d69e0b139b187bd91fac6ae35bc898",
            "Public Bengaluru experiment pin changed"
        );
    } else {
        let value = spec
            .id
            .strip_prefix("protomaps-grid-v1-11-")
            .context("Unknown public regional catalog entry")?;
        let (x, y) = value.split_once('-').context("Invalid public grid ID")?;
        let expected = grid_region(x.parse()?, y.parse()?)?;
        ensure!(
            expected.id == spec.id
                && crate::maps::stable_json(expected.coverage)?
                    == crate::maps::stable_json(spec.coverage)?,
            "Public grid geometry changed"
        );
        ensure!(
            spec.tile_manifest_sha256.is_empty()
                || (spec.tile_manifest_sha256.len() == 64
                    && spec
                        .tile_manifest_sha256
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
            "Invalid regional tile manifest pin"
        );
    }
    Ok(())
}
pub fn prepare_region(
    spec: &RegionSpec,
    resources: &Resources,
    cache: &Path,
    output: &Path,
    limits: &Limits,
    cancelled: &AtomicBool,
) -> Result<PreparationReceipt> {
    prepare::remote(spec, resources, cache, output, limits, cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_grid_is_bounded_and_input_changes_fail_before_network() {
        for (x, y) in [(0, 0), (2047, 2047), (1024, 1024), (1465, 949)] {
            let spec = grid_region(x, y).unwrap();
            assert!(validate(&spec, &Limits::default()).is_ok());
            assert!(spec.coverage.west >= -180. && spec.coverage.east <= 180.);
            assert!(
                spec.coverage.north <= 85.0511287798066 && spec.coverage.south >= -85.0511287798066
            );
            assert!((spec.coverage.east - spec.coverage.west) / 360. * 32768. <= 32.000001);
        }
        assert!(grid_region(2048, 0).is_err());
        let mut spec = grid_region(1024, 1024).unwrap();
        spec.source.url = "https://example.invalid/private-lookup".into();
        assert!(validate(&spec, &Limits::default()).is_err());
        let mut spec = grid_region(1024, 1024).unwrap();
        spec.coverage.east += 0.01;
        assert!(validate(&spec, &Limits::default()).is_err());
        let spec = grid_region(1024, 1024).unwrap();
        assert!(
            validate(
                &spec,
                &Limits {
                    wall_seconds: 301,
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert!(
            validate(
                &spec,
                &Limits {
                    features: 2_000_001,
                    ..Default::default()
                }
            )
            .is_err()
        );
        let temp = tempfile::tempdir().unwrap();
        let output = temp.path().join("output");
        let cache = temp.path().join("cache");
        let resources = Resources {
            directory: temp.path().join("missing"),
            font_sha256: String::new(),
            font_license_sha256: String::new(),
            style_sha256: String::new(),
        };
        assert!(
            prepare_region(
                &spec,
                &resources,
                &cache,
                &output,
                &Limits::default(),
                &AtomicBool::new(true)
            )
            .unwrap_err()
            .to_string()
            .contains("cancelled")
        );
        assert!(!cache.exists() && !output.exists());
    }
}
