// A bundled locality gazetteer. Unit-sphere nearest-neighbor search handles the
// antimeridian and polar locations without sending coordinates to a service.
use serde::Serialize;
use std::{
    io::{Cursor, Read},
    sync::OnceLock,
};

struct City {
    point: [f64; 3],
    id: u64,
    locality: String,
    region: String,
    country: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct Place {
    pub label: String,
    pub locality: String,
    pub region: String,
    pub country: String,
    pub distance_km: f64,
    pub geonames_id: u64,
    pub source: &'static str,
}
fn sphere(lat: f64, lon: f64) -> [f64; 3] {
    let (lat, lon) = (lat.to_radians(), lon.to_radians());
    [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
}
fn arrange(cities: &mut [City], depth: usize) {
    if cities.is_empty() {
        return;
    }
    let mid = cities.len() / 2;
    cities.select_nth_unstable_by(mid, |a, b| {
        a.point[depth % 3].total_cmp(&b.point[depth % 3])
    });
    let (left, rest) = cities.split_at_mut(mid);
    arrange(left, depth + 1);
    arrange(&mut rest[1..], depth + 1);
}
fn nearest<'a>(
    cities: &'a [City],
    target: [f64; 3],
    depth: usize,
    best: &mut Option<(&'a City, f64)>,
) {
    if cities.is_empty() {
        return;
    }
    let mid = cities.len() / 2;
    let city = &cities[mid];
    let distance = city
        .point
        .iter()
        .zip(target)
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f64>();
    if best.is_none_or(|(_, d)| distance < d) {
        *best = Some((city, distance));
    }
    let delta = target[depth % 3] - city.point[depth % 3];
    let (near, far) = if delta < 0. {
        (&cities[..mid], &cities[mid + 1..])
    } else {
        (&cities[mid + 1..], &cities[..mid])
    };
    nearest(near, target, depth + 1, best);
    if best.is_none_or(|(_, d)| delta * delta <= d) {
        nearest(far, target, depth + 1, best);
    }
}
fn cities() -> &'static [City] {
    static CITIES: OnceLock<Vec<City>> = OnceLock::new();
    CITIES.get_or_init(|| {
        let mut zip = zip::ZipArchive::new(Cursor::new(include_bytes!("../data/places.zip")))
            .expect("Bundled locality archive");
        let mut raw = String::new();
        zip.by_name("places.tsv")
            .expect("Bundled localities")
            .read_to_string(&mut raw)
            .expect("UTF-8 localities");
        let mut cities: Vec<_> = raw
            .lines()
            .map(|line| {
                let r: Vec<_> = line.split('\t').collect();
                City {
                    id: r[0].parse().expect("Place ID"),
                    point: sphere(
                        r[1].parse().expect("Latitude"),
                        r[2].parse().expect("Longitude"),
                    ),
                    locality: r[3].into(),
                    region: r[4].into(),
                    country: r[5].into(),
                }
            })
            .collect();
        arrange(&mut cities, 0);
        cities
    })
}
/// Every region and country name in the bundled places, with repeats.
pub fn region_and_country_names() -> impl Iterator<Item = &'static str> {
    cities()
        .iter()
        .flat_map(|city| [city.region.as_str(), city.country.as_str()])
}
pub fn resolve(lat: f64, lon: f64) -> Option<Place> {
    if !lat.is_finite() || !lon.is_finite() || lat.abs() > 90. || lon.abs() > 180. {
        return None;
    }
    let mut best = None;
    nearest(cities(), sphere(lat, lon), 0, &mut best);
    let (city, chord) = best?;
    let distance_km = 12742. * (chord.sqrt() / 2.).clamp(0., 1.).asin();
    if distance_km > 75. {
        return None;
    }
    let mut names = vec![city.locality.as_str()];
    if !city.region.is_empty() && city.region != city.locality {
        names.push(&city.region);
    }
    if !city.country.is_empty() {
        names.push(&city.country);
    }
    Some(Place {
        label: format!("Near {}", names.join(", ")),
        locality: city.locality.clone(),
        region: city.region.clone(),
        country: city.country.clone(),
        distance_km: (distance_km * 10.).round() / 10.,
        geonames_id: city.id,
        source: "GeoNames CC BY 4.0 · offline nearest locality",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn localities_are_offline_nearby_and_unknown_points_remain_unresolved() {
        let p = resolve(48.8566, 2.3522).unwrap();
        assert_eq!(p.country, "France");
        assert!(p.distance_km < 3.);
        let p = resolve(12.9716, 77.5946).unwrap();
        assert_eq!(p.country, "India");
        assert!(p.distance_km < 5.);
        assert!(resolve(0., -140.).is_none());
        assert!(resolve(f64::NAN, 0.).is_none());
        assert!(resolve(91., 0.).is_none());
        let mut cities = vec![
            City {
                point: sphere(0., 179.9),
                id: 1,
                locality: "".into(),
                region: "".into(),
                country: "".into(),
            },
            City {
                point: sphere(0., -170.),
                id: 2,
                locality: "".into(),
                region: "".into(),
                country: "".into(),
            },
        ];
        arrange(&mut cities, 0);
        let mut best = None;
        nearest(&cities, sphere(0., -179.9), 0, &mut best);
        assert_eq!(best.unwrap().0.id, 1);
    }
}
