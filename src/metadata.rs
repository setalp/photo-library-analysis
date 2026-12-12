use crate::model::{Asset, Metadata};
use chrono::{DateTime, NaiveDateTime, SecondsFormat};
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
pub fn resolve(asset: &mut Asset) {
    asset.capture_day = None;
    asset.capture_utc = None;
    let utc: Vec<_> = asset
        .metadata
        .values
        .iter()
        .filter(|v| v.field == "capture_utc")
        .filter_map(|v| v.value.as_str())
        .filter_map(|s| DateTime::parse_from_rfc3339(s).ok())
        .collect();
    let locals: Vec<_> = asset
        .metadata
        .values
        .iter()
        .filter(|v| v.field == "capture_local")
        .filter_map(|v| v.value.as_str())
        .filter_map(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok())
        .collect();
    asset.date_conflict = utc.iter().any(|a| {
        utc.iter()
            .any(|b| (a.timestamp() - b.timestamp()).abs() > 300)
    }) || locals
        .iter()
        .any(|a| locals.iter().any(|b| a.date() != b.date()));
    // Unknown offset cannot be recovered from agreement; allow adjacent UTC/local days.
    if let (Some(local), Some(time)) = (locals.first(), utc.first())
        && (local.date() - time.date_naive()).num_days().abs() > 1
    {
        asset.date_conflict = true;
    }
    if !asset.date_conflict {
        asset.capture_utc = utc
            .first()
            .map(|t| t.to_utc().to_rfc3339_opts(SecondsFormat::Secs, true));
        asset.capture_day = locals
            .first()
            .map(|t| t.date().to_string())
            .or_else(|| utc.first().map(|t| t.date_naive().to_string()));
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
            album("Takeout/Google Photos/Goa trip 2019/IMG_1.jpg").as_deref(),
            Some("Goa trip 2019")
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
            &json!({"description":"Mum's 60th","people":[{"name":"Asha"},{"name":" "},{"name":"Ravi"}]}),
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
            json!({"albums":["Family 2020"],"captions":["Mum's 60th"],"people_tags":["Asha","Ravi"]})
        );
    }
}
