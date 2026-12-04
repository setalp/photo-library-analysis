//! Shared deterministic metadata units for selection and interpretation.
//! These are capture clusters, never assertions of attendance or building use.
use crate::{
    geography,
    model::{Inventory, digest},
};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "atlas-evidence-units-2";
pub const PLACE_RADIUS_KM: f64 = crate::metadata::FINE_GPS_RADIUS_KM;
pub const CONTINUITY_GAP_DAYS: i64 = 183;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Region {
    pub id: String,
    pub anchor: [f64; 2],
    pub source_ids: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlacePeriod {
    pub id: String,
    pub place_id: String,
    pub first: String,
    pub last: String,
    pub source_ids: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Place {
    pub id: String,
    pub region_id: String,
    pub anchor: [f64; 2],
    pub source_ids: Vec<String>,
    pub periods: Vec<PlacePeriod>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Episode {
    pub id: String,
    pub region_id: String,
    pub first: String,
    pub last: String,
    pub source_ids: Vec<String>,
    /// A coverage priority, not an inferred trip/attendance claim.
    pub away_candidate: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceUnit {
    pub region_id: String,
    pub place_id: Option<String>,
    pub episode_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvidenceUnits {
    pub version: String,
    pub regions: Vec<Region>,
    pub places: Vec<Place>,
    pub episodes: Vec<Episode>,
    pub source_units: BTreeMap<String, SourceUnit>,
}
fn id(kind: &str, parts: &[&str]) -> String {
    format!("{kind}-{}", &digest(parts.join("/").as_bytes())[..24])
}
fn date(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("validated geographic date")
}

pub fn build(inv: &Inventory) -> EvidenceUnits {
    let geo = geography::analyze(inv);
    let assets: BTreeMap<_, _> = inv.assets.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut result = EvidenceUnits {
        version: VERSION.into(),
        regions: vec![],
        places: vec![],
        episodes: vec![],
        source_units: BTreeMap::new(),
    };
    for row in geo["places"].as_array().into_iter().flatten() {
        result.regions.push(Region {
            id: row["id"].as_str().unwrap().into(),
            anchor: serde_json::from_value(row["anchor"].clone()).unwrap(),
            source_ids: serde_json::from_value(row["assets"].clone()).unwrap(),
        });
    }
    let mut recurring = BTreeSet::new();
    for r in &result.regions {
        let days: BTreeSet<_> = r
            .source_ids
            .iter()
            .filter_map(|s| assets[s.as_str()].capture_day.as_deref())
            .collect();
        if days.len() >= 12
            && (date(days.last().unwrap()) - date(days.first().unwrap())).num_days() >= 60
        {
            recurring.insert(r.id.clone());
        }
        let mut ordered = r.source_ids.clone();
        ordered.sort_by_key(|s| (assets[s.as_str()].capture_day.clone(), s.clone()));
        let mut places = Vec::<Place>::new();
        for source in ordered {
            if !crate::metadata::fine_gps_usable(assets[source.as_str()]) {
                continue;
            }
            let point = assets[source.as_str()].gps.unwrap();
            let nearest = places
                .iter()
                .enumerate()
                .map(|(i, p)| (i, geography::distance_km(point, p.anchor)))
                .filter(|(_, d)| *d <= PLACE_RADIUS_KM)
                .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
                .map(|(i, _)| i);
            if let Some(i) = nearest {
                places[i].source_ids.push(source);
            } else {
                places.push(Place {
                    id: id("fine-place", &[&r.id, &source]),
                    region_id: r.id.clone(),
                    anchor: point,
                    source_ids: vec![source],
                    periods: vec![],
                });
            }
        }
        for p in &mut places {
            let mut by_day = BTreeMap::<String, Vec<String>>::new();
            for source in &p.source_ids {
                by_day
                    .entry(assets[source.as_str()].capture_day.clone().unwrap())
                    .or_default()
                    .push(source.clone());
            }
            for (day, sources) in by_day {
                let new = p.periods.last().is_none_or(|prior| {
                    (date(&day) - date(&prior.last)).num_days() > CONTINUITY_GAP_DAYS
                });
                if new {
                    p.periods.push(PlacePeriod {
                        id: id("place-period", &[&p.id, &day]),
                        place_id: p.id.clone(),
                        first: day.clone(),
                        last: day.clone(),
                        source_ids: vec![],
                    });
                }
                let period = p.periods.last_mut().unwrap();
                period.last = day;
                period.source_ids.extend(sources);
            }
            p.source_ids.sort();
            for period in &mut p.periods {
                period.source_ids.sort();
            }
        }
        result.places.extend(places);
    }
    for row in geo["periods"].as_array().into_iter().flatten() {
        let region = row["place_id"].as_str().unwrap();
        let first = row["first_observed"].as_str().unwrap();
        let last = row["last_observed"].as_str().unwrap();
        let short = (date(last) - date(first)).num_days() <= 30;
        // Recurrent regions can still contain return visits. Their short periods
        // receive coverage priority when another recurrent region exists.
        let away =
            !recurring.contains(region) || (short && recurring.iter().any(|other| other != region));
        let mut source_ids: Vec<String> = serde_json::from_value(row["assets"].clone()).unwrap();
        source_ids.sort();
        result.episodes.push(Episode {
            id: id("episode", &[region, first, last]),
            region_id: region.into(),
            first: first.into(),
            last: last.into(),
            source_ids,
            away_candidate: away,
        });
    }
    let places: BTreeMap<_, _> = result
        .places
        .iter()
        .flat_map(|p| p.source_ids.iter().map(|s| (s.clone(), p.id.clone())))
        .collect();
    for e in &result.episodes {
        for s in &e.source_ids {
            result.source_units.insert(
                s.clone(),
                SourceUnit {
                    region_id: e.region_id.clone(),
                    place_id: places.get(s).cloned(),
                    episode_id: e.id.clone(),
                },
            );
        }
    }
    result
}
