use super::{LOGICAL_HEIGHT, LOGICAL_WIDTH, VIEWPORT_POLICY};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

const RADIUS: f64 = 6_378_137.;
pub const MERCATOR_LIMIT: f64 = 85.0511287798066;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Coordinate {
    pub latitude_deg: f64,
    pub longitude_deg: f64,
}

impl Coordinate {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.latitude_deg.is_finite()
                && self.longitude_deg.is_finite()
                && self.latitude_deg.abs() <= 90.
                && self.longitude_deg.abs() <= 180.,
            "Invalid WGS84 coordinate"
        );
        Ok(())
    }
    pub fn from_geojson(value: [f64; 2]) -> Result<Self> {
        let point = Self {
            longitude_deg: value[0],
            latitude_deg: value[1],
        };
        point.validate()?;
        Ok(point)
    }
    pub fn geojson(self) -> [f64; 2] {
        [self.longitude_deg, self.latitude_deg]
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GeoBounds {
    pub west: f64,
    pub south: f64,
    pub east: f64,
    pub north: f64,
}
impl GeoBounds {
    pub fn validate(self) -> Result<()> {
        Coordinate {
            latitude_deg: self.south,
            longitude_deg: self.west,
        }
        .validate()?;
        Coordinate {
            latitude_deg: self.north,
            longitude_deg: self.east,
        }
        .validate()?;
        ensure!(self.north >= self.south, "Inverted latitude bounds");
        Ok(())
    }
    pub fn contains(self, point: Coordinate) -> bool {
        point.latitude_deg >= self.south
            && point.latitude_deg <= self.north
            && if self.west <= self.east {
                point.longitude_deg >= self.west && point.longitude_deg <= self.east
            } else {
                point.longitude_deg >= self.west || point.longitude_deg <= self.east
            }
    }
    pub fn corners(self) -> Vec<Coordinate> {
        [
            (self.west, self.south),
            (self.west, self.north),
            (self.east, self.north),
            (self.east, self.south),
        ]
        .into_iter()
        .map(|(longitude_deg, latitude_deg)| Coordinate {
            latitude_deg,
            longitude_deg,
        })
        .collect()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SpatialExtent {
    pub coordinate: Option<Coordinate>,
    #[serde(default)]
    pub geometry: Vec<Coordinate>,
    /// Points fit the view without claiming a drawable polygon.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub framing_only: bool,
    pub measured_accuracy_m: Option<f64>,
    pub capture_spread_m: Option<f64>,
    pub inferred_extent_m: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Viewport {
    pub policy: String,
    pub center: Coordinate,
    /// Projected display dimensions; these are never source accuracy.
    pub mercator_width_m: f64,
    pub mercator_height_m: f64,
    pub bounds: GeoBounds,
}
pub(crate) fn wrap(lon: f64) -> f64 {
    (lon + 180.).rem_euclid(360.) - 180.
}
pub(crate) fn mercator_y(latitude: f64) -> f64 {
    RADIUS * ((std::f64::consts::FRAC_PI_4 + latitude.to_radians() / 2.).tan()).ln()
}
fn latitude(y: f64) -> f64 {
    (2. * (y / RADIUS).exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees()
}

impl Viewport {
    pub fn fit(extent: &SpatialExtent) -> Result<Option<Self>> {
        ensure!(
            extent.geometry.len() <= 100_000,
            "Map geometry exceeds limit"
        );
        for value in [
            extent.measured_accuracy_m,
            extent.capture_spread_m,
            extent.inferred_extent_m,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(
                value.is_finite() && (0. ..=20_100_000.).contains(&value),
                "Invalid spatial extent"
            );
        }
        let mut points = extent.geometry.clone();
        if let Some(point) = extent.coordinate {
            points.push(point);
        }
        if points.is_empty() {
            return Ok(None);
        }
        for point in &points {
            point.validate()?;
            ensure!(
                point.latitude_deg.abs() <= MERCATOR_LIMIT,
                "Polar geometry is outside supported Mercator extent"
            );
        }
        let mut longitudes: Vec<_> = points
            .iter()
            .map(|p| p.longitude_deg.rem_euclid(360.))
            .collect();
        longitudes.sort_by(f64::total_cmp);
        let mut largest = -1.;
        let mut start = longitudes[0];
        for i in 0..longitudes.len() {
            let next = if i + 1 < longitudes.len() {
                longitudes[i + 1]
            } else {
                longitudes[0] + 360.
            };
            if next - longitudes[i] > largest {
                largest = next - longitudes[i];
                start = next.rem_euclid(360.);
            }
        }
        let arc = 360. - largest;
        let longitude_deg = wrap(start + arc / 2.);
        let min_y = points
            .iter()
            .map(|p| mercator_y(p.latitude_deg))
            .fold(f64::INFINITY, f64::min);
        let max_y = points
            .iter()
            .map(|p| mercator_y(p.latitude_deg))
            .fold(f64::NEG_INFINITY, f64::max);
        let mut center_y = (min_y + max_y) / 2.;
        let scale = latitude(center_y).to_radians().cos().max(0.01);
        let radius = [
            extent.measured_accuracy_m,
            extent.capture_spread_m,
            extent.inferred_extent_m,
        ]
        .into_iter()
        .flatten()
        .fold(0., f64::max);
        let minimum = if extent.geometry.is_empty() {
            1_000.
        } else {
            300.
        } / scale;
        let mut w = ((arc.to_radians() * RADIUS + 2. * radius / scale) * 1.4).max(minimum);
        let h = ((max_y - min_y + 2. * radius / scale) * 1.4)
            .max(w * LOGICAL_HEIGHT as f64 / LOGICAL_WIDTH as f64);
        w = w.max(h * LOGICAL_WIDTH as f64 / LOGICAL_HEIGHT as f64);
        let limit = mercator_y(MERCATOR_LIMIT);
        ensure!(
            h <= 2. * limit && w <= 2. * std::f64::consts::PI * RADIUS,
            "Extent exceeds supported map projection"
        );
        center_y = center_y.clamp(-limit + h / 2., limit - h / 2.);
        let half_lon = (w / (2. * RADIUS)).to_degrees();
        Ok(Some(super::stable_json(Self {
            policy: VIEWPORT_POLICY.into(),
            center: Coordinate {
                latitude_deg: latitude(center_y),
                longitude_deg,
            },
            mercator_width_m: w,
            mercator_height_m: h,
            bounds: GeoBounds {
                west: wrap(longitude_deg - half_lon),
                east: wrap(longitude_deg + half_lon),
                south: latitude(center_y - h / 2.),
                north: latitude(center_y + h / 2.),
            },
        })?))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", content = "coordinates")]
pub enum Geometry {
    Point([f64; 2]),
    LineString(Vec<[f64; 2]>),
    MultiLineString(Vec<Vec<[f64; 2]>>),
    Polygon(Vec<Vec<[f64; 2]>>),
    MultiPolygon(Vec<Vec<Vec<[f64; 2]>>>),
}
impl Geometry {
    pub fn points(&self) -> Vec<Coordinate> {
        let raw: Vec<[f64; 2]> = match self {
            Self::Point(p) => vec![*p],
            Self::LineString(p) => p.clone(),
            Self::MultiLineString(p) | Self::Polygon(p) => p.iter().flatten().copied().collect(),
            Self::MultiPolygon(p) => p.iter().flatten().flatten().copied().collect(),
        };
        raw.into_iter()
            .map(|p| Coordinate {
                longitude_deg: p[0],
                latitude_deg: p[1],
            })
            .collect()
    }
    pub fn validate(&self) -> Result<()> {
        let points = self.points();
        ensure!(
            !points.is_empty() && points.len() <= 100_000,
            "Invalid feature coordinate count"
        );
        for p in points {
            p.validate()?;
        }
        let line = |p: &Vec<[f64; 2]>| p.len() >= 2;
        let ring = |p: &Vec<[f64; 2]>| p.len() >= 4 && p.first() == p.last();
        ensure!(
            match self {
                Self::Point(_) => true,
                Self::LineString(p) => line(p),
                Self::MultiLineString(p) => !p.is_empty() && p.iter().all(line),
                Self::Polygon(p) => !p.is_empty() && p.iter().all(ring),
                Self::MultiPolygon(p) =>
                    !p.is_empty() && p.iter().all(|r| !r.is_empty() && r.iter().all(ring)),
            },
            "Malformed geometry rings or lines"
        );
        Ok(())
    }
    pub fn contains(&self, p: Coordinate) -> bool {
        let ring = |points: &Vec<[f64; 2]>| {
            let mut inside = false;
            for pair in points.windows(2) {
                let (ax, ay) = (
                    wrap(pair[0][0] - p.longitude_deg),
                    pair[0][1] - p.latitude_deg,
                );
                let (bx, by) = (
                    wrap(pair[1][0] - p.longitude_deg),
                    pair[1][1] - p.latitude_deg,
                );
                if (ay > 0.) != (by > 0.) && (bx - ax) * (-ay) / (by - ay) + ax > 0. {
                    inside = !inside;
                }
            }
            inside
        };
        let polygon = |rings: &Vec<Vec<[f64; 2]>>| {
            rings.first().is_some_and(ring) && !rings.iter().skip(1).any(ring)
        };
        match self {
            Self::Polygon(p) => polygon(p),
            Self::MultiPolygon(p) => p.iter().any(polygon),
            _ => false,
        }
    }
    pub fn distance_m(&self, p: Coordinate) -> f64 {
        if self.contains(p) {
            return 0.;
        }
        let local = |v: [f64; 2]| {
            (
                wrap(v[0] - p.longitude_deg).to_radians()
                    * RADIUS
                    * p.latitude_deg.to_radians().cos(),
                (v[1] - p.latitude_deg).to_radians() * RADIUS,
            )
        };
        let segment = |a: [f64; 2], b: [f64; 2]| {
            let (x, y) = local(a);
            let (u, v) = local(b);
            let (dx, dy) = (u - x, v - y);
            let norm = dx * dx + dy * dy;
            let t = if norm > 0. {
                (-(x * dx + y * dy) / norm).clamp(0., 1.)
            } else {
                0.
            };
            (x + t * dx).hypot(y + t * dy)
        };
        let lines: Vec<&Vec<[f64; 2]>> = match self {
            Self::Point(v) => {
                let (x, y) = local(*v);
                return x.hypot(y);
            }
            Self::LineString(v) => vec![v],
            Self::MultiLineString(v) | Self::Polygon(v) => v.iter().collect(),
            Self::MultiPolygon(v) => v.iter().flatten().collect(),
        };
        lines
            .into_iter()
            .flat_map(|l| l.windows(2))
            .map(|s| segment(s[0], s[1]))
            .fold(f64::INFINITY, f64::min)
    }
}
