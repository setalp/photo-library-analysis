use serde_json::Value;
use std::{fs::File, io::Read, path::Path};

const MAX_BYTES: u64 = 16 * 1024 * 1024;

type Point = [f64; 2]; // latitude, longitude

#[derive(Default)]
pub struct SiteNames(Vec<Feature>);

struct Feature {
    name: String,
    kind: String,
    shape: Shape,
}

enum Shape {
    Point(Point),
    Line(Vec<Point>),
    Area(Vec<Vec<Point>>),
}

impl SiteNames {
    pub(crate) fn read(path: &Path) -> (Self, &'static str) {
        let Ok(file) = File::open(path) else {
            return (Self::default(), "bundled localities");
        };
        let mut bytes = Vec::new();
        if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_err()
            || bytes.len() as u64 > MAX_BYTES
        {
            return (Self::default(), "local map unavailable");
        }
        let Some(map) = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(Self::parse)
        else {
            return (Self::default(), "local map unavailable");
        };
        (map, "local map and bundled localities")
    }

    fn parse(value: Value) -> Option<Self> {
        if value["type"] != "FeatureCollection" {
            return None;
        }
        let features = value["features"]
            .as_array()?
            .iter()
            .filter_map(|f| {
                let name = f["properties"]["name"].as_str()?.trim();
                let kind = f["properties"]["kind"].as_str()?;
                if name.is_empty()
                    || name.chars().count() > 120
                    || name.chars().any(char::is_control)
                    || !matches!(
                        kind,
                        "street" | "neighborhood" | "complex" | "campus" | "landmark"
                    )
                {
                    return None;
                }
                let coords = &f["geometry"]["coordinates"];
                let shape = match (f["geometry"]["type"].as_str()?, kind) {
                    ("Point", "complex" | "campus" | "landmark") => Shape::Point(point(coords)?),
                    ("LineString", "street") => Shape::Line(points(coords, 2)?),
                    ("Polygon", "neighborhood" | "complex" | "campus") => Shape::Area(
                        coords
                            .as_array()?
                            .iter()
                            .map(|r| points(r, 4))
                            .collect::<Option<Vec<_>>>()?,
                    ),
                    _ => return None,
                };
                Some(Feature {
                    name: name.to_owned(),
                    kind: kind.to_owned(),
                    shape,
                })
            })
            .collect();
        Some(Self(features))
    }

    /// A name describes the center of the capture cluster. It does not provide
    /// evidence for how the photographed site was used.
    pub(crate) fn resolve(&self, xy: Point) -> Option<(&str, &str)> {
        let scored = self
            .0
            .iter()
            .filter_map(|f| {
                let rank = match &f.shape {
                    Shape::Area(rings)
                        if rings.first().is_some_and(|r| contains(xy, r))
                            && rings.iter().skip(1).all(|r| !contains(xy, r)) =>
                    {
                        if f.kind == "neighborhood" { 1 } else { 3 }
                    }
                    Shape::Point(p) if crate::metadata::distance_km(xy, *p) <= 0.045 => 3,
                    Shape::Line(path)
                        if path
                            .windows(2)
                            .any(|s| segment_metres(xy, s[0], s[1]) <= 35.) =>
                    {
                        2
                    }
                    _ => return None,
                };
                Some((rank, f))
            })
            .collect::<Vec<_>>();
        let high = scored.iter().map(|(rank, _)| *rank).max()?;
        let mut hits = scored
            .iter()
            .filter(|(rank, _)| *rank == high)
            .map(|(_, f)| *f);
        let first = hits.next()?;
        hits.all(|f| f.name == first.name)
            .then_some((&first.name, &first.kind))
    }
}

fn point(value: &Value) -> Option<Point> {
    let lon = value.get(0)?.as_f64()?;
    let lat = value.get(1)?.as_f64()?;
    crate::metadata::valid_gps(lat, lon).then_some([lat, lon])
}

fn points(value: &Value, min: usize) -> Option<Vec<Point>> {
    let coordinates = value.as_array()?;
    (coordinates.len() >= min).then(|| coordinates.iter().map(point).collect())?
}

fn local(origin: Point, p: Point) -> [f64; 2] {
    let lon = (p[1] - origin[1] + 180.).rem_euclid(360.) - 180.;
    [
        lon * 111_195. * origin[0].to_radians().cos(),
        (p[0] - origin[0]) * 111_195.,
    ]
}

fn contains(origin: Point, ring: &[Point]) -> bool {
    let mut inside = false;
    let mut previous = local(origin, *ring.last().unwrap());
    for &point in ring {
        let next = local(origin, point);
        if (previous[1] > 0.) != (next[1] > 0.)
            && (next[0] - previous[0]) * -previous[1] / (next[1] - previous[1]) + previous[0] > 0.
        {
            inside = !inside;
        }
        previous = next;
    }
    inside
}

fn segment_metres(origin: Point, a: Point, b: Point) -> f64 {
    let [x, y] = local(origin, a);
    let [u, v] = local(origin, b);
    let (dx, dy) = (u - x, v - y);
    let norm = dx * dx + dy * dy;
    let t = if norm > 0. {
        (-(x * dx + y * dy) / norm).clamp(0., 1.)
    } else {
        0.
    };
    (x + t * dx).hypot(y + t * dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_names_favor_verified_geometry_and_leave_ties_open() {
        let street = |name| {
            serde_json::json!({
            "properties":{"name":name,"kind":"street"},"geometry":{"type":"LineString",
            "coordinates":[[8.,41.999],[8.,42.001]]}})
        };
        let map = |features| {
            SiteNames::parse(serde_json::json!({"type":"FeatureCollection","features":features}))
                .unwrap()
        };
        assert_eq!(
            map(vec![street("Elm Street")]).resolve([42., 8.]),
            Some(("Elm Street", "street"))
        );
        assert_eq!(map(vec![street("Elm Street")]).resolve([42., 8.003]), None);
        assert_eq!(
            map(vec![street("Elm Street"), street("Pine Street")]).resolve([42., 8.]),
            None
        );
    }
}
