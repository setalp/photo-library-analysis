use crate::model::{Asset, Metadata};
use chrono::{DateTime, Datelike, NaiveDateTime, SecondsFormat, Timelike};
use serde_json::{Value, json};
use std::{fs::File, io::BufReader, path::Path};

pub fn embedded(path: &Path, kind: &str) -> Metadata {
    let mut result = Metadata {
        extraction: "rust-exif-v1".into(),
        ..Default::default()
    };
    if kind != "still" {
        result
            .warnings
            .push("Embedded video metadata requires the native worker".into());
        return result;
    }
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) => {
            result.warnings.push(e.to_string());
            return result;
        }
    };
    let exif = match exif::Reader::new().read_from_container(&mut BufReader::new(file)) {
        Ok(e) => e,
        Err(exif::Error::NotFound(_)) => return result,
        Err(e) => {
            result.warnings.push(format!("Embedded metadata: {e}"));
            return result;
        }
    };
    use exif::{In, Tag};
    let ascii = |tag| -> Option<String> {
        if let exif::Value::Ascii(v) = &exif.get_field(tag, In::PRIMARY)?.value {
            Some(
                String::from_utf8_lossy(v.first()?)
                    .trim_matches('\0')
                    .trim()
                    .to_string(),
            )
        } else {
            None
        }
    };
    for (tag, field) in [
        (Tag::DateTimeOriginal, "capture_local_raw"),
        (Tag::OffsetTimeOriginal, "offset_raw"),
        (Tag::Make, "camera_make"),
        (Tag::Model, "camera_model"),
        (Tag::LensModel, "lens"),
        (Tag::Software, "software"),
    ] {
        if let Some(value) = ascii(tag) {
            result.add("exif", field, value);
        }
    }
    if let Some(raw) = ascii(Tag::DateTimeOriginal) {
        match NaiveDateTime::parse_from_str(&raw, "%Y:%m:%d %H:%M:%S") {
            Ok(t) => {
                let local = t.format("%Y-%m-%dT%H:%M:%S").to_string();
                result.add("exif", "capture_local", local.clone());
                if let Some(offset) = ascii(Tag::OffsetTimeOriginal) {
                    match DateTime::parse_from_rfc3339(&format!("{local}{offset}")) {
                        Ok(t) => result.add(
                            "exif",
                            "capture_utc",
                            t.to_utc().to_rfc3339_opts(SecondsFormat::Secs, true),
                        ),
                        Err(_) => result.warnings.push(
                            "Invalid EXIF timezone offset; local capture time retained".into(),
                        ),
                    }
                }
            }
            Err(_) => result
                .warnings
                .push("Invalid EXIF capture date retained as raw evidence".into()),
        }
    }
    for (tag, field) in [
        (Tag::PixelXDimension, "width"),
        (Tag::PixelYDimension, "height"),
        (Tag::Orientation, "orientation"),
    ] {
        if let Some(n) = exif
            .get_field(tag, In::PRIMARY)
            .and_then(|f| f.value.get_uint(0))
        {
            result.add("exif", field, n);
        }
    }
    let degrees = |tag| -> Option<f64> {
        if let exif::Value::Rational(v) = &exif.get_field(tag, In::PRIMARY)?.value {
            if v.len() < 3 || v.iter().take(3).any(|r| r.denom == 0) {
                return None;
            }
            Some(v[0].to_f64() + v[1].to_f64() / 60.0 + v[2].to_f64() / 3600.0)
        } else {
            None
        }
    };
    if let (Some(mut lat), Some(mut lon), Some(ns), Some(ew)) = (
        degrees(Tag::GPSLatitude),
        degrees(Tag::GPSLongitude),
        ascii(Tag::GPSLatitudeRef),
        ascii(Tag::GPSLongitudeRef),
    ) {
        if ns == "S" {
            lat = -lat;
        }
        if ew == "W" {
            lon = -lon;
        }
        if ["N", "S"].contains(&ns.as_str())
            && ["E", "W"].contains(&ew.as_str())
            && valid_gps(lat, lon)
        {
            result.add("exif", "gps", json!([lat, lon]));
        } else {
            result.warnings.push("Invalid EXIF coordinate".into());
        }
    }
    result
}

pub fn sidecar(value: &Value, source: &str) -> Metadata {
    let mut result = Metadata {
        extraction: "takeout-json-v1".into(),
        ..Default::default()
    };
    for (key, field) in [
        ("photoTakenTime", "capture_utc"),
        ("creationTime", "upload_utc"),
    ] {
        if let Some(raw) = value.get(key) {
            result.add(source, &format!("{field}_raw"), raw.clone());
            let seconds = raw["timestamp"]
                .as_str()
                .and_then(|s| s.parse::<i64>().ok())
                .or_else(|| raw["timestamp"].as_i64());
            if let Some(t) = seconds.and_then(|s| DateTime::from_timestamp(s, 0)) {
                result.add(source, field, t.to_rfc3339_opts(SecondsFormat::Secs, true));
            } else {
                result
                    .warnings
                    .push(format!("Invalid {key} timestamp in {source}"));
            }
        }
    }
    for field in ["geoData", "geoDataExif"] {
        if let Some(raw) = value.get(field) {
            result.add(source, field, raw.clone());
            if let (Some(lat), Some(lon)) = (raw["latitude"].as_f64(), raw["longitude"].as_f64()) {
                if lat == 0.0 && lon == 0.0 && raw["altitude"].as_f64().unwrap_or(0.0) == 0.0 {
                    result.warnings.push(format!(
                        "{source}/{field}: zero-coordinate placeholder retained, not used as GPS"
                    ));
                } else if valid_gps(lat, lon) {
                    result.add(&format!("{source}/{field}"), "gps", json!([lat, lon]));
                } else {
                    result
                        .warnings
                        .push(format!("{source}/{field}: invalid coordinates"));
                }
            }
        }
    }
    for key in ["title", "description", "googlePhotosOrigin"] {
        if let Some(v) = value.get(key) {
            result.add(source, key, v.clone());
        }
    }
    // Google's own people tags: names the library owner already assigned.
    for name in value["people"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["name"].as_str())
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.chars().count() <= 80)
        .take(16)
    {
        result.add(source, "people_tag", json!(name));
    }
    result
}

/// Whose photo it is, as the library recorded how it arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Provenance {
    /// Taken or uploaded by the owner, or nothing says otherwise.
    Own,
    /// Shared into the library by a partner account: someone else's camera.
    Partner,
    /// Saved from an album someone else shared.
    SharedAlbum,
    /// Made by the photo service itself (a collage, animation or stylised
    /// copy): it repeats other photos, and its date is when it was made.
    Automatic,
}
impl Provenance {
    /// Someone else's photo: where it was taken says where they were.
    pub fn from_others(self) -> bool {
        matches!(self, Provenance::Partner | Provenance::SharedAlbum)
    }
}

/// How a photo arrived, from its export's origin record (Google Photos'
/// `googlePhotosOrigin`). A library without one is the owner's own.
pub fn provenance(asset: &Asset) -> Provenance {
    let mut found = Provenance::Own;
    for value in asset
        .metadata
        .values
        .iter()
        .filter(|v| v.field == "googlePhotosOrigin")
    {
        let origin = &value.value;
        let kind = if origin.get("fromPartnerSharing").is_some() {
            Provenance::Partner
        } else if origin.get("fromSharedAlbum").is_some() {
            Provenance::SharedAlbum
        } else if origin["composition"]["type"]
            .as_str()
            .is_some_and(|t| t.eq_ignore_ascii_case("auto"))
        {
            Provenance::Automatic
        } else {
            Provenance::Own
        };
        // Copies can disagree; the strongest reading wins.
        found = found.max(kind);
    }
    found
}

/// The user-named album a Takeout member was exported from. Google's automatic
/// year folders and the export roots are not albums.
pub fn album(member: &str) -> Option<String> {
    let mut parts = member.rsplit('/');
    parts.next()?;
    let folder = parts.next()?.trim();
    let lower = folder.to_lowercase();
    let generic = lower.starts_with("photos from ")
        || matches!(
            lower.as_str(),
            "" | "takeout"
                | "google photos"
                | "google fotos"
                | "archive"
                | "bin"
                | "trash"
                | "untitled"
                | "failed videos"
        )
        || lower.starts_with("untitled(");
    (!generic && folder.chars().count() <= 120).then(|| folder.to_string())
}

/// Owner-written context for one photo: albums, caption and people tags.
/// These are guesses' raw material, not verified facts about the image.
pub fn owner_context(asset: &crate::model::Asset) -> Value {
    let pick = |fields: &[&str], limit: usize| {
        let mut out: Vec<String> = vec![];
        for value in &asset.metadata.values {
            if fields.contains(&value.field.as_str())
                && let Some(text) = value.value.as_str().map(str::trim)
                && !text.is_empty()
                && !out.iter().any(|old| old == text)
            {
                out.push(text.chars().take(160).collect());
            }
        }
        out.truncate(limit);
        out
    };
    let mut context = serde_json::Map::new();
    for (key, fields, limit) in [
        ("albums", &["album"][..], 3),
        ("captions", &["description"][..], 2),
        ("people_tags", &["people_tag"][..], 8),
    ] {
        let values = pick(fields, limit);
        if !values.is_empty() {
            context.insert(key.into(), json!(values));
        }
    }
    Value::Object(context)
}

pub fn valid_gps(lat: f64, lon: f64) -> bool {
    lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0
}

pub fn distance_km(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (lat1, lat2) = (a[0].to_radians(), b[0].to_radians());
    let h = ((lat2 - lat1) / 2.0).sin().powi(2)
        + lat1.cos() * lat2.cos() * ((b[1] - a[1]).to_radians() / 2.0).sin().powi(2);
    6371.0088 * 2.0 * h.clamp(0.0, 1.0).sqrt().asin()
}

pub const FINE_GPS_RADIUS_KM: f64 = 0.25;
pub const REGION_GPS_AGREEMENT_KM: f64 = 10.0;
pub const GPS_POLICY: &str = "atlas-spatial-resolution-1";

fn gps_points(metadata: &Metadata) -> Vec<[f64; 2]> {
    let mut points: Vec<_> = metadata
        .values
        .iter()
        .filter(|v| v.field == "gps")
        .filter_map(|v| Some([v.value.get(0)?.as_f64()?, v.value.get(1)?.as_f64()?]))
        .filter(|p| valid_gps(p[0], p[1]))
        .collect();
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    points.dedup();
    points
}
fn diameter(points: &[[f64; 2]]) -> f64 {
    points
        .iter()
        .flat_map(|a| points.iter().map(move |b| distance_km(*a, *b)))
        .fold(0., f64::max)
}
/// Source agreement is a minimum resolution requirement, not proof of GPS accuracy.
pub fn fine_gps_usable(asset: &Asset) -> bool {
    asset.gps.is_some()
        && !asset.gps_conflict
        && diameter(&gps_points(&asset.metadata)) <= FINE_GPS_RADIUS_KM
}
pub const DATE_POLICY: &str = "atlas-date-resolution-3";
/// At least this many photos sharing one exact instant at midnight on
/// 1 January carry a camera's reset default, not the moment they were taken.
const PLACEHOLDER_SHARED: usize = 10;
/// Widest gap a timezone can explain between a camera's local clock and a UTC
/// instant: UTC-12 to UTC+14 plus a little slack.
const TIMEZONE_GAP_SECONDS: i64 = 14 * 3600 + 1800;
const SAME_INSTANT_SECONDS: i64 = 300;
const MIN_OFFSET_OBSERVATIONS: usize = 3;
/// How far a zone's clock may sit from solar time at a longitude: wide zones
/// (western China, Spain) plus an hour of daylight saving.
const ZONE_SOLAR_TOLERANCE_MINUTES: f64 = 150.0;

fn utc_values<'a>(
    asset: &'a Asset,
    exif: bool,
) -> impl Iterator<Item = DateTime<chrono::FixedOffset>> + 'a {
    asset
        .metadata
        .values
        .iter()
        .filter(move |v| v.field == "capture_utc" && (v.source == "exif") == exif)
        .filter_map(|v| v.value.as_str())
        .filter_map(|s| DateTime::parse_from_rfc3339(s).ok())
}

fn local_values(asset: &Asset) -> Vec<NaiveDateTime> {
    asset
        .metadata
        .values
        .iter()
        .filter(|v| v.field == "capture_local")
        .filter_map(|v| v.value.as_str())
        .filter_map(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok())
        .collect()
}

/// The camera's UTC offset for one photo, in minutes, when its own metadata
/// shows it: an EXIF offset tag, or an EXIF local time beside a sidecar instant.
fn observed_offset_minutes(asset: &Asset) -> Option<i32> {
    let local = *local_values(asset).first()?;
    let instant = utc_values(asset, true)
        .next()
        .or_else(|| utc_values(asset, false).next())?;
    let seconds = (local - instant.naive_utc()).num_seconds();
    (seconds.abs() <= TIMEZONE_GAP_SECONDS)
        .then(|| ((seconds as f64 / 900.0).round() * 15.0) as i32)
}

/// The UTC offset most of the library's cameras report, used to place photos
/// whose only date is a sidecar instant. None when too few photos show one or
/// two offsets tie.
pub fn library_offset_minutes<'a>(assets: impl IntoIterator<Item = &'a Asset>) -> Option<i32> {
    let mut counts = std::collections::BTreeMap::<i32, usize>::new();
    for offset in assets.into_iter().filter_map(observed_offset_minutes) {
        *counts.entry(offset).or_default() += 1;
    }
    let best = counts.values().copied().max()?;
    let leaders: Vec<_> = counts.iter().filter(|(_, n)| **n == best).collect();
    (best >= MIN_OFFSET_OBSERVATIONS && leaders.len() == 1).then(|| *leaders[0].0)
}

/// Offset for a photo with no local clock: the library's usual offset when it
/// fits the photo's longitude (or there is no GPS), otherwise the longitude's
/// own half-hour zone. Fitting wraps around the dateline (UTC+13 fits 175°W).
pub(crate) fn assumed_offset(
    gps: Option<[f64; 2]>,
    library: Option<i32>,
) -> Option<(i32, &'static str)> {
    match (gps, library) {
        (Some(point), library) => {
            let solar = point[1] * 4.0;
            match library {
                Some(offset)
                    if ((f64::from(offset) - solar + 720.0).rem_euclid(1440.0) - 720.0).abs()
                        <= ZONE_SOLAR_TOLERANCE_MINUTES =>
                {
                    Some((
                        offset,
                        "library camera offset, consistent with GPS longitude",
                    ))
                }
                _ => Some((
                    ((solar / 30.0).round() * 30.0) as i32,
                    "half-hour zone from GPS longitude",
                )),
            }
        }
        (None, Some(offset)) => Some((offset, "library camera offset")),
        (None, None) => None,
    }
}

/// Unix time zero, the unset value of many clocks and tools.
fn epoch_zero(t: &DateTime<chrono::FixedOffset>) -> bool {
    t.timestamp() == 0 && t.timestamp_subsec_nanos() == 0
}

/// Leaves undated the photos whose date is a camera's reset default: many
/// photos sharing one exact instant that falls on a whole quarter hour in
/// UTC (midnight in any timezone) on 1 January of their local day. A real
/// New Year moment never puts this many photos on the very same second.
/// Unix time zero (1970-01-01T00:00:00Z) is the unset value of many clocks
/// and tools, so it is a placeholder on its own, whatever the local day (west
/// of Greenwich it falls on 31 December 1969) and however few photos share it.
/// Returns how many photos were left undated.
pub fn clear_placeholder_dates<'a>(assets: impl IntoIterator<Item = &'a mut Asset>) -> usize {
    let mut assets: Vec<&mut Asset> = assets.into_iter().collect();
    let mut shared = std::collections::BTreeMap::<String, usize>::new();
    for asset in &assets {
        if let Some(instant) = &asset.capture_utc {
            *shared.entry(instant.clone()).or_default() += 1;
        }
    }
    let placeholder = |asset: &Asset| {
        let (Some(instant), Some(day)) = (&asset.capture_utc, &asset.capture_day) else {
            return false;
        };
        let parsed = DateTime::parse_from_rfc3339(instant).ok();
        let whole_quarter = parsed.is_some_and(|t| t.second() == 0 && t.minute() % 15 == 0);
        parsed.is_some_and(|t| epoch_zero(&t))
            || (whole_quarter && day.ends_with("-01-01") && shared[instant] >= PLACEHOLDER_SHARED)
    };
    let mut cleared = 0;
    for asset in assets.iter_mut().filter(|a| placeholder(a)) {
        let instant = asset.capture_utc.as_deref().unwrap_or_default();
        let warning = if DateTime::parse_from_rfc3339(instant).is_ok_and(|t| epoch_zero(&t)) {
            format!("capture time {instant} is Unix time zero: a clock's unset value, left undated")
        } else {
            format!(
                "capture time {instant} is shared by {} photos on 1 January: a camera default, left undated",
                shared[instant]
            )
        };
        asset.metadata.warnings.push(warning);
        asset.capture_day = None;
        asset.capture_utc = None;
        cleared += 1;
    }
    cleared
}

/// The 1 January a photo `clear_placeholder_dates` left undated was given,
/// as "YYYY-01-01": 1970 for Unix time zero, else the year of the local New
/// Year its instant fell on. Read back from the warning it left.
pub fn cleared_placeholder(asset: &Asset) -> Option<String> {
    asset.metadata.warnings.iter().find_map(|warning| {
        let rest = warning.strip_prefix("capture time ")?;
        if !warning.ends_with("left undated") {
            return None;
        }
        let instant = DateTime::parse_from_rfc3339(rest.split(' ').next()?).ok()?;
        let year = if epoch_zero(&instant) {
            1970
        } else if instant.month() == 12 {
            instant.year() + 1
        } else {
            instant.year()
        };
        Some(format!("{year}-01-01"))
    })
}

/// Camera EXIF outranks Google's sidecar instant. Disagreement a timezone can
/// explain keeps the camera's date and is recorded; only disagreement no
/// timezone explains, or sidecars contradicting each other with no camera
/// record, leaves the photo undated.
pub fn resolve_with(asset: &mut Asset, library_offset: Option<i32>) {
    asset.capture_day = None;
    asset.capture_utc = None;
    let locals = local_values(asset);
    let camera: Vec<_> = utc_values(asset, true).collect();
    let sidecar: Vec<_> = utc_values(asset, false).collect();
    let disagree = |values: &[DateTime<chrono::FixedOffset>], limit: i64| {
        values.iter().any(|a| {
            values
                .iter()
                .any(|b| (a.timestamp() - b.timestamp()).abs() > limit)
        })
    };
    let mut notes = Vec::<String>::new();
    asset.date_conflict = locals
        .iter()
        .any(|a| locals.iter().any(|b| a.date() != b.date()))
        || disagree(&camera, SAME_INSTANT_SECONDS);
    if let Some(local) = locals.first() {
        for instant in &sidecar {
            let gap = match camera.first() {
                Some(own) => (own.timestamp() - instant.timestamp()).abs(),
                None => (local.and_utc().timestamp() - instant.timestamp()).abs(),
            };
            let limit = if camera.is_empty() {
                TIMEZONE_GAP_SECONDS
            } else {
                SAME_INSTANT_SECONDS
            };
            if gap > TIMEZONE_GAP_SECONDS {
                asset.date_conflict = true;
            } else if gap > limit {
                notes.push(format!(
                    "sidecar instant differs from the camera record by {} min; camera kept",
                    gap / 60
                ));
            }
        }
    } else if disagree(&sidecar, SAME_INSTANT_SECONDS) {
        asset.date_conflict = true;
    }
    let points = gps_points(&asset.metadata);
    let rough = (diameter(&points) <= REGION_GPS_AGREEMENT_KM)
        .then(|| points.first().copied())
        .flatten();
    let mut basis = "none";
    if !asset.date_conflict {
        let instant = camera.first().or(sidecar.first());
        asset.capture_utc = instant.map(|t| t.to_utc().to_rfc3339_opts(SecondsFormat::Secs, true));
        if let Some(local) = locals.first() {
            asset.capture_day = Some(local.date().to_string());
            basis = "camera local time";
        } else if let Some(t) = instant {
            match assumed_offset(rough, library_offset) {
                Some((minutes, why)) => {
                    let shifted = t.naive_utc() + chrono::Duration::minutes(i64::from(minutes));
                    asset.capture_day = Some(shifted.date().to_string());
                    basis = why;
                    notes.push(format!("local day assumes UTC{:+} min", minutes));
                }
                None => {
                    asset.capture_day = Some(t.date_naive().to_string());
                    basis = "UTC day (no offset known)";
                }
            }
        }
    }
    asset
        .metadata
        .values
        .retain(|v| v.field != "date_resolution");
    if !locals.is_empty() || !camera.is_empty() || !sidecar.is_empty() {
        asset.metadata.add(
            DATE_POLICY,
            "date_resolution",
            json!({"day_basis": basis, "conflict": asset.date_conflict, "notes": notes}),
        );
    }
    let points = gps_points(&asset.metadata);
    let spread = diameter(&points);
    asset.gps_conflict = spread > REGION_GPS_AGREEMENT_KM;
    asset.gps = if asset.gps_conflict || points.is_empty() {
        None
    } else if points.len() == 1 {
        Some(points[0])
    } else {
        // Spherical mean of unique readings: stable under source reordering,
        // duplicate copies and the longitude discontinuity at the dateline.
        let (mut x, mut y, mut z) = (0., 0., 0.);
        for p in &points {
            let (lat, lon) = (p[0].to_radians(), p[1].to_radians());
            x += lat.cos() * lon.cos();
            y += lat.cos() * lon.sin();
            z += lat.sin();
        }
        Some([z.atan2(x.hypot(y)).to_degrees(), y.atan2(x).to_degrees()])
    };
    asset
        .metadata
        .values
        .retain(|v| v.field != "gps_resolution");
    if !points.is_empty() {
        asset.metadata.add(GPS_POLICY,"gps_resolution",json!({"unique_readings":points.len(),"diameter_km":spread,"region_usable":!asset.gps_conflict,"fine_place_usable":spread<=FINE_GPS_RADIUS_KM,"coordinate_method":"spherical mean of unique source readings","meaning":"source agreement, not measured positional accuracy; original readings and provenance retained"}));
    }
    let software = asset
        .metadata
        .values
        .iter()
        .filter(|v| v.field == "software")
        .filter_map(|v| v.value.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    asset.origin = if asset
        .copies
        .iter()
        .any(|c| c.member.to_lowercase().contains("screenshot"))
        || software.contains("screenshot")
    {
        "possible_screenshot"
    } else if asset
        .metadata
        .values
        .iter()
        .any(|v| v.field == "camera_model")
    {
        "possible_camera"
    } else {
        "unknown"
    }
    .into();
}

#[cfg(test)]
mod owner_context_tests {
    use super::*;

    #[test]
    fn user_albums_are_kept_and_automatic_folders_are_not() {
        assert_eq!(
            album("Takeout/Google Photos/Lisbon trip 2019/IMG_1.jpg").as_deref(),
            Some("Lisbon trip 2019")
        );
        for member in [
            "Takeout/Google Photos/Photos from 2019/IMG_1.jpg",
            "Takeout/Google Photos/IMG_1.jpg",
            "Takeout/Google Photos/Untitled(3)/IMG_1.jpg",
            "IMG_1.jpg",
        ] {
            assert_eq!(album(member), None, "{member}");
        }
    }

    #[test]
    fn sidecar_people_tags_and_albums_form_the_owner_context() {
        let mut metadata = sidecar(
            &json!({"description":"Mum's 60th","people":[{"name":"Alex"},{"name":" "},{"name":"Sam"}]}),
            "takeout:fixture",
        );
        metadata.add("takeout-path:fixture", "album", "Family 2020");
        let asset = crate::model::Asset {
            id: "A".into(),
            kind: "still".into(),
            copies: vec![],
            metadata,
            capture_day: None,
            capture_utc: None,
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "unknown".into(),
        };
        assert_eq!(
            owner_context(&asset),
            json!({"albums":["Family 2020"],"captions":["Mum's 60th"],"people_tags":["Alex","Sam"]})
        );
    }
}

#[cfg(test)]
mod placeholder_tests {
    use super::*;

    fn dated(instant: &str, day: &str) -> Asset {
        Asset {
            id: format!("{instant}/{day}"),
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: Some(day.into()),
            capture_utc: Some(instant.into()),
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "unknown".into(),
        }
    }

    #[test]
    fn a_photo_shared_in_by_someone_else_is_not_the_owners() {
        let with = |origin: Value| {
            let mut a = dated("2019-01-05T10:00:00Z", "2019-01-05");
            a.metadata.add("sidecar", "googlePhotosOrigin", origin);
            a
        };
        let cases = [
            (
                json!({"mobileUpload": {"deviceType": "ANDROID_PHONE"}}),
                Provenance::Own,
            ),
            (json!({"fromPartnerSharing": {}}), Provenance::Partner),
            (json!({"fromSharedAlbum": {}}), Provenance::SharedAlbum),
            (
                json!({"composition": {"type": "AUTO"}}),
                Provenance::Automatic,
            ),
            (json!({"composition": {"type": "MANUAL"}}), Provenance::Own),
            (json!({"webUpload": {}}), Provenance::Own),
        ];
        for (origin, expected) in cases {
            assert_eq!(provenance(&with(origin.clone())), expected, "{origin}");
        }
        // A library with no origin records at all is the owner's.
        assert_eq!(
            provenance(&dated("2019-01-05T10:00:00Z", "2019-01-05")),
            Provenance::Own
        );
        assert!(Provenance::Partner.from_others() && !Provenance::Automatic.from_others());
    }

    #[test]
    fn unix_time_zero_is_a_placeholder_whatever_the_local_day() {
        // Unix time zero read in a UTC-05:00 zone falls on 31 December 1969;
        // one photo alone is enough. A second later is a real instant.
        let mut assets = [
            dated("1970-01-01T00:00:00Z", "1969-12-31"),
            dated("1970-01-01T00:00:00Z", "1970-01-01"),
            dated("1970-01-01T00:00:01Z", "1969-12-31"),
        ];
        assert_eq!(clear_placeholder_dates(assets.iter_mut()), 2);
        assert!(
            assets[..2]
                .iter()
                .all(|a| a.capture_day.is_none() && a.capture_utc.is_none())
        );
        assert!(
            assets[0]
                .metadata
                .warnings
                .iter()
                .any(|w| w.contains("Unix time zero"))
        );
        assert_eq!(assets[2].capture_day.as_deref(), Some("1969-12-31"));
        assert_eq!(
            cleared_placeholder(&assets[0]).as_deref(),
            Some("1970-01-01")
        );
    }
}
