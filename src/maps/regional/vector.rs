use super::archive::{TileRef, varint};
use super::{Control, Limits};
use crate::maps::{FeatureKind, Geometry, MapFeature};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

struct Field<'a> {
    tag: u32,
    wire: u8,
    number: u64,
    bytes: &'a [u8],
}
fn fields(bytes: &[u8]) -> Result<Vec<Field<'_>>> {
    let mut cursor = 0;
    let mut result = Vec::new();
    while cursor < bytes.len() {
        ensure!(result.len() < 200_000, "MVT field limit exceeded");
        let key = varint(bytes, &mut cursor)?;
        let tag = u32::try_from(key >> 3)?;
        let wire = (key & 7) as u8;
        ensure!(tag > 0, "Invalid MVT field number");
        let mut number = 0;
        let mut data = &bytes[0..0];
        match wire {
            0 => number = varint(bytes, &mut cursor)?,
            1 | 5 => {
                let size = if wire == 1 { 8 } else { 4 };
                let end = cursor.checked_add(size).context("MVT field overflow")?;
                data = bytes
                    .get(cursor..end)
                    .context("Truncated MVT fixed field")?;
                cursor = end;
            }
            2 => {
                let size = usize::try_from(varint(bytes, &mut cursor)?)?;
                let end = cursor.checked_add(size).context("MVT field overflow")?;
                data = bytes.get(cursor..end).context("Truncated MVT field")?;
                cursor = end;
            }
            _ => bail!("Unsupported MVT wire type"),
        }
        result.push(Field {
            tag,
            wire,
            number,
            bytes: data,
        });
    }
    Ok(result)
}
fn text(bytes: &[u8], cap: usize) -> Result<String> {
    ensure!(bytes.len() <= cap, "MVT text limit exceeded");
    Ok(std::str::from_utf8(bytes)?.to_owned())
}
fn value(bytes: &[u8]) -> Result<serde_json::Value> {
    let rows = fields(bytes)?;
    let mut result = None;
    for f in rows {
        let v = match (f.tag, f.wire) {
            (1, 2) => serde_json::Value::String(text(f.bytes, 16_384)?),
            (2, 5) => {
                serde_json::json!(f32::from_le_bytes(f.bytes.try_into().expect("fixed field")))
            }
            (3, 1) => {
                serde_json::json!(f64::from_le_bytes(f.bytes.try_into().expect("fixed field")))
            }
            (4, 0) => serde_json::json!(f.number as i64),
            (5, 0) => serde_json::json!(f.number),
            (6, 0) => serde_json::json!((f.number >> 1) as i64 ^ -((f.number & 1) as i64)),
            (7, 0) => {
                ensure!(f.number <= 1, "Invalid MVT boolean");
                serde_json::json!(f.number == 1)
            }
            (8.., _) => continue,
            _ => bail!("Invalid MVT scalar encoding"),
        };
        ensure!(
            !v.is_null() && result.is_none(),
            "Invalid/duplicate MVT scalar"
        );
        result = Some(v);
    }
    result.context("Missing MVT scalar")
}
fn packed(f: &Field<'_>, out: &mut Vec<u32>, cap: usize) -> Result<()> {
    if f.wire == 0 {
        out.push(u32::try_from(f.number)?);
    } else {
        ensure!(f.wire == 2, "Invalid packed MVT field");
        let mut cursor = 0;
        while cursor < f.bytes.len() {
            ensure!(out.len() < cap, "MVT packed field limit exceeded");
            out.push(u32::try_from(varint(f.bytes, &mut cursor)?)?);
        }
    }
    ensure!(out.len() <= cap, "MVT packed field limit exceeded");
    Ok(())
}
fn geometry(
    commands: &[u32],
    kind: u64,
    extent: u32,
    tile: &TileRef,
    limits: &Limits,
) -> Result<Vec<Geometry>> {
    let (mut cursor, mut x, mut y) = (0, 0i64, 0i64);
    let mut paths: Vec<Vec<[i64; 2]>> = Vec::new();
    let mut path = Vec::new();
    let mut points = 0usize;
    while cursor < commands.len() {
        let command = commands[cursor];
        cursor += 1;
        let id = command & 7;
        let count = command >> 3;
        ensure!(
            count > 0 && count as usize <= limits.coordinates,
            "Invalid MVT geometry command count"
        );
        match id {
            1 | 2 => {
                ensure!(
                    id != 2 || (kind != 1 && !path.is_empty()),
                    "MVT LineTo without a path"
                );
                ensure!(
                    kind == 1 || id != 1 || count == 1,
                    "MVT path MoveTo must have one point"
                );
                if id == 1 && !path.is_empty() {
                    ensure!(kind == 2 && path.len() >= 2, "Unclosed MVT polygon");
                    paths.push(std::mem::take(&mut path));
                }
                for _ in 0..count {
                    ensure!(cursor + 2 <= commands.len(), "Truncated MVT coordinates");
                    let zig = |v: u32| i64::from(v >> 1) ^ -i64::from(v & 1);
                    x = x
                        .checked_add(zig(commands[cursor]))
                        .context("MVT x overflow")?;
                    y = y
                        .checked_add(zig(commands[cursor + 1]))
                        .context("MVT y overflow")?;
                    cursor += 2;
                    ensure!(
                        x.abs() <= i64::from(extent) * 16 && y.abs() <= i64::from(extent) * 16,
                        "MVT coordinates outside bounded tile buffer"
                    );
                    points += 1;
                    ensure!(
                        points <= limits.coordinates,
                        "MVT feature coordinate limit exceeded"
                    );
                    if kind == 1 {
                        paths.push(vec![[x, y]]);
                    } else {
                        path.push([x, y]);
                    }
                }
            }
            7 => {
                ensure!(
                    kind == 3 && count == 1 && path.len() >= 3,
                    "Invalid MVT ClosePath"
                );
                if path.first() != path.last() {
                    path.push(path[0]);
                }
                paths.push(std::mem::take(&mut path));
            }
            _ => bail!("Unknown MVT geometry command"),
        }
    }
    if !path.is_empty() {
        ensure!(kind == 2 && path.len() >= 2, "Unclosed MVT polygon");
        paths.push(path);
    }
    ensure!(!paths.is_empty(), "Empty MVT geometry");
    // A buffered fragment crossing the finite Mercator world cannot safely be
    // wrapped as one polygon. Omit the whole fragment and report the gap rather
    // than introduce a line across the globe or invent a clipped boundary.
    let world = (1i64 << tile.z) * i64::from(extent);
    if paths.iter().flatten().any(|p| {
        let gx = i64::from(tile.x) * i64::from(extent) + p[0];
        let gy = i64::from(tile.y) * i64::from(extent) + p[1];
        !(0..=world).contains(&gx) || !(0..=world).contains(&gy)
    }) {
        return Ok(vec![]);
    }
    let project = |p: [i64; 2]| {
        let n = 2f64.powi(i32::from(tile.z));
        let lon = (f64::from(tile.x) + p[0] as f64 / f64::from(extent)) / n * 360. - 180.;
        let ordinate = (f64::from(tile.y) + p[1] as f64 / f64::from(extent)) / n;
        let lat = (std::f64::consts::PI * (1. - 2. * ordinate))
            .sinh()
            .atan()
            .to_degrees();
        [lon, lat]
    };
    Ok(match kind {
        1 => paths
            .into_iter()
            .map(|p| Geometry::Point(project(p[0])))
            .collect(),
        2 => vec![Geometry::MultiLineString(
            paths
                .into_iter()
                .map(|path| path.into_iter().map(project).collect())
                .collect(),
        )],
        3 => {
            let mut polygons: Vec<Vec<Vec<[f64; 2]>>> = Vec::new();
            for path in paths {
                let area: i128 = path
                    .windows(2)
                    .map(|p| {
                        i128::from(p[0][0]) * i128::from(p[1][1])
                            - i128::from(p[1][0]) * i128::from(p[0][1])
                    })
                    .sum();
                ensure!(area != 0, "Degenerate MVT polygon ring");
                let ring = path.into_iter().map(project).collect();
                if area > 0 {
                    polygons.push(vec![ring]);
                } else {
                    polygons
                        .last_mut()
                        .context("MVT polygon hole precedes its exterior")?
                        .push(ring);
                }
            }
            vec![Geometry::MultiPolygon(polygons)]
        }
        _ => bail!("Unsupported MVT geometry type"),
    })
}
fn feature_kind(
    layer: &str,
    properties: &BTreeMap<String, serde_json::Value>,
) -> Option<FeatureKind> {
    let kind = properties
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    Some(match layer {
        "buildings" if kind == "address" => FeatureKind::Address,
        "buildings" => FeatureKind::Building,
        "roads" => FeatureKind::Street,
        "water" => FeatureKind::Water,
        "places" if matches!(kind, "neighbourhood" | "macrohood") => FeatureKind::Neighborhood,
        "places" => FeatureKind::Place,
        "landuse" | "pois"
            if matches!(kind, "school" | "university" | "college" | "kindergarten") =>
        {
            FeatureKind::Campus
        }
        "landuse"
            if matches!(
                kind,
                "park"
                    | "garden"
                    | "wood"
                    | "forest"
                    | "grass"
                    | "nature_reserve"
                    | "recreation_ground"
                    | "national_park"
                    | "dog_park"
            ) =>
        {
            FeatureKind::Park
        }
        "pois" => FeatureKind::Place,
        _ => return None,
    })
}
#[derive(Default)]
pub struct Decoded {
    pub emitted: usize,
    pub omitted_world_edge: usize,
}
pub fn decode(
    bytes: &[u8],
    tile: &TileRef,
    limits: &Limits,
    control: &Control,
    mut emit: impl FnMut(MapFeature) -> Result<()>,
) -> Result<Decoded> {
    ensure!(
        bytes.len() <= limits.tile_bytes,
        "Expanded MVT limit exceeded"
    );
    let mut stats = Decoded::default();
    for row in fields(bytes)? {
        ensure!(
            row.tag == 3 && row.wire == 2,
            "Unsupported MVT top-level field"
        );
        control.check()?;
        let layer = fields(row.bytes)?;
        let mut name = None;
        let mut version = None;
        let mut extent = None;
        let mut keys = Vec::new();
        let mut values = Vec::new();
        let mut features = Vec::new();
        for f in layer {
            match (f.tag, f.wire) {
                (1, 2) => {
                    ensure!(name.is_none(), "Duplicate MVT layer name");
                    name = Some(text(f.bytes, 128)?);
                }
                (15, 0) => {
                    ensure!(version.is_none(), "Duplicate MVT layer version");
                    version = Some(f.number);
                }
                (5, 0) => {
                    ensure!(extent.is_none(), "Duplicate MVT extent");
                    extent = Some(u32::try_from(f.number)?);
                }
                (2, 2) => {
                    ensure!(features.len() < 100_000, "MVT layer feature ceiling");
                    features.push(f.bytes);
                }
                (3, 2) => {
                    ensure!(keys.len() < 65_536, "MVT key ceiling");
                    keys.push(text(f.bytes, 512)?);
                }
                (4, 2) => {
                    ensure!(values.len() < 65_536, "MVT value ceiling");
                    values.push(value(f.bytes)?);
                }
                (16.., _) => {}
                _ => bail!("Invalid MVT layer field"),
            }
        }
        ensure!(version == Some(2), "Only MVT v2 layers are supported");
        let extent = extent.context("MVT extent is required")?;
        ensure!(
            (256..=65536).contains(&extent),
            "Unsupported MVT tile extent"
        );
        let name = name.context("Missing MVT layer name")?;
        for (ordinal, bytes) in features.into_iter().enumerate() {
            if ordinal % 128 == 0 {
                control.check()?;
            }
            let mut id = None;
            let mut kind = None;
            let mut tags = Vec::new();
            let mut commands = Vec::new();
            for f in fields(bytes)? {
                match f.tag {
                    1 => {
                        ensure!(
                            f.wire == 0 && id.is_none(),
                            "Invalid duplicate MVT feature ID"
                        );
                        id = Some(f.number);
                    }
                    2 => packed(&f, &mut tags, 256)?,
                    3 => {
                        ensure!(
                            f.wire == 0 && kind.is_none(),
                            "Invalid duplicate MVT geometry kind"
                        );
                        kind = Some(f.number);
                    }
                    4 => packed(&f, &mut commands, limits.coordinates * 3 + 100)?,
                    _ => bail!("Unsupported MVT feature field"),
                }
            }
            ensure!(tags.len() % 2 == 0, "Odd MVT tag array");
            let mut properties = BTreeMap::new();
            for pair in tags.as_chunks::<2>().0 {
                let key = keys
                    .get(pair[0] as usize)
                    .context("MVT key index outside dictionary")?;
                let value = values
                    .get(pair[1] as usize)
                    .context("MVT value index outside dictionary")?;
                ensure!(
                    properties.insert(key.clone(), value.clone()).is_none(),
                    "Duplicate MVT feature property"
                );
            }
            let Some(feature_kind) = feature_kind(&name, &properties) else {
                continue;
            };
            let mut names = BTreeMap::new();
            for key in ["name:en", "name"] {
                if let Some(value) = properties.get(key).and_then(|v| v.as_str()).filter(|s| {
                    !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
                }) {
                    names.insert(key.into(), value.into());
                }
            }
            if feature_kind == FeatureKind::Address
                && names.is_empty()
                && let Some(number) = properties
                    .get("addr_housenumber")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
            {
                names.insert("name".into(), number.into());
            }
            // Unnamed building outlines are most of a city's map data and serve
            // no lookup (only a named building can name a place). Leaving them
            // out lets several times more regions fit the install limit.
            if feature_kind == FeatureKind::Building && names.is_empty() {
                continue;
            }
            // Provider tile IDs identify tile fragments, never Atlas physical sites.
            let geometries = geometry(
                &commands,
                kind.context("Missing MVT geometry kind")?,
                extent,
                tile,
                limits,
            )?;
            if geometries.is_empty() {
                stats.omitted_world_edge += 1;
            }
            for (part, geometry) in geometries.into_iter().enumerate() {
                geometry.validate()?;
                emit(MapFeature {
                    id: format!(
                        "protomaps-v4-{}-{}-{}-{}-{}-{}-{}",
                        tile.z,
                        tile.x,
                        tile.y,
                        name,
                        ordinal,
                        id.unwrap_or(0),
                        part
                    ),
                    kind: feature_kind.clone(),
                    names: names.clone(),
                    geometry,
                })?;
                stats.emitted += 1;
                ensure!(
                    stats.emitted <= limits.features,
                    "MVT feature ceiling exceeded"
                );
            }
        }
    }
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn world_edge_buffers_are_omitted_without_wrapping() {
        let limits = Limits::default();
        let mut t = TileRef {
            id: 0,
            z: 15,
            x: 0,
            y: 16384,
            offset: 0,
            length: 0,
        };
        assert!(
            geometry(&[9, 1, 0], 1, 4096, &t, &limits)
                .unwrap()
                .is_empty()
        );
        assert_eq!(geometry(&[9, 0, 0], 1, 4096, &t, &limits).unwrap().len(), 1);
        t.x = 32767;
        assert!(
            geometry(&[9, 8194, 0], 1, 4096, &t, &limits)
                .unwrap()
                .is_empty()
        );
        t.x = 16384;
        t.y = 0;
        assert!(
            geometry(&[9, 0, 1], 1, 4096, &t, &limits)
                .unwrap()
                .is_empty()
        );
        t.y = 32767;
        assert!(
            geometry(&[9, 0, 8194], 1, 4096, &t, &limits)
                .unwrap()
                .is_empty()
        );
    }
    fn tile() -> TileRef {
        TileRef {
            id: 0,
            z: 0,
            x: 0,
            y: 0,
            offset: 0,
            length: 0,
        }
    }
    #[test]
    fn mvt_polygon_winding_holes_and_geometry_commands_are_checked() {
        // Clockwise exterior and counter-clockwise interior in screen coordinates.
        let polygon = [
            9, 0, 0, 26, 20, 0, 0, 20, 19, 0, 15, 9, 4, 15, 26, 0, 12, 12, 0, 0, 11, 15,
        ];
        let shapes = geometry(&polygon, 3, 4096, &tile(), &Limits::default()).unwrap();
        let Geometry::MultiPolygon(polygons) = &shapes[0] else {
            panic!("polygon")
        };
        assert_eq!(polygons.len(), 1);
        assert_eq!(polygons[0].len(), 2);
        assert!(
            geometry(
                &[9, 0, 0, 18, 20, 0, 0, 20],
                3,
                4096,
                &tile(),
                &Limits::default()
            )
            .is_err()
        );
        assert!(geometry(&[10, 0, 0], 2, 4096, &tile(), &Limits::default()).is_err());
        assert!(geometry(&[9, 0], 1, 4096, &tile(), &Limits::default()).is_err());
        assert!(geometry(&[15], 3, 4096, &tile(), &Limits::default()).is_err());
        let tiny = Limits {
            coordinates: 2,
            ..Default::default()
        };
        assert!(geometry(&[9, 0, 0, 18, 20, 0, 0, 20], 2, 4096, &tile(), &tiny).is_err());
    }
    #[test]
    fn malformed_protobuf_fields_do_not_become_invented_features() {
        assert!(fields(&[0]).is_err());
        assert!(fields(&[0x0a, 0x80]).is_err());
        assert!(fields(&[0x0a, 4, 1]).is_err());
        assert!(fields(&[0x0b]).is_err());
        assert!(value(&[0x38, 2]).is_err());
        assert!(value(&[0x0a, 1, b'a', 0x0a, 1, b'b']).is_err());
        let points = geometry(&[17, 0, 0, 2, 2], 1, 4096, &tile(), &Limits::default()).unwrap();
        assert_eq!(points.len(), 2);
    }
}
