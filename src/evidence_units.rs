//! Shared deterministic metadata units for selection and interpretation.
//! These are capture clusters, never assertions of attendance or building use.
use crate::{
    geography,
    model::{Inventory, digest},
};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "atlas-evidence-units-3";
/// Days either side of a short stay used to find where the owner was based.
pub const BASE_WINDOW_DAYS: i64 = 90;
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

/// The region with the most distinct photographed days within
/// `BASE_WINDOW_DAYS` of a period, excluding the period itself. Ties and empty
/// windows have no base.
fn base_region(
    region_days: &BTreeMap<String, BTreeSet<NaiveDate>>,
    first: NaiveDate,
    last: NaiveDate,
) -> Option<&str> {
    let window = chrono::Duration::days(BASE_WINDOW_DAYS);
    let (start, end) = (first - window, last + window);
    let mut counts: Vec<(usize, &str)> = region_days
        .iter()
        .map(|(id, days)| {
            let count = days
                .range(start..=end)
                .filter(|day| **day < first || **day > last)
                .count();
            (count, id.as_str())
        })
        .filter(|(count, _)| *count > 0)
        .collect();
    counts.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    match counts.as_slice() {
        [(_, id)] => Some(id),
        [(best, id), (next, _), ..] if best > next => Some(id),
        _ => None,
    }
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
    let mut region_days = BTreeMap::<String, BTreeSet<NaiveDate>>::new();
    for r in &result.regions {
        let days: BTreeSet<_> = r
            .source_ids
            .iter()
            .filter_map(|s| assets[s.as_str()].capture_day.as_deref())
            .collect();
        region_days.insert(r.id.clone(), days.iter().map(|d| date(d)).collect());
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
        // Recurrent regions can still contain return visits: a short period is
        // away when another region was the base around it, i.e. had the most
        // photographed days in the surrounding window outside this period.
        // Gaps in ordinary home photography therefore stay home.
        // No clear base (no photos around it, or a tie) keeps the stay home.
        let away = !recurring.contains(region)
            || (short
                && base_region(&region_days, date(first), date(last))
                    .is_some_and(|base| base != region));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Asset, Coverage, Inventory, Metadata};

    fn asset(id: String, day: NaiveDate, gps: [f64; 2]) -> Asset {
        Asset {
            id,
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: Some(day.format("%Y-%m-%d").to_string()),
            capture_utc: None,
            date_conflict: false,
            gps: Some(gps),
            gps_conflict: false,
            origin: "camera".into(),
        }
    }

    #[test]
    fn sporadic_home_periods_stay_home_while_visits_to_a_second_recurring_city_are_away() {
        let (home, parents) = ([18.52, 73.85], [28.61, 77.21]);
        let start = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
        let mut assets = vec![];
        // Home photographed every 20 days: each sighting is its own short period.
        for n in 0..36 {
            assets.push(asset(
                format!("home-{n}"),
                start + chrono::Duration::days(20 * n),
                home,
            ));
        }
        // Three-day visits to the parents' city every 100 days: also recurring.
        for visit in 0..5 {
            for day in 0..3 {
                let date = start + chrono::Duration::days(50 + 100 * visit + day);
                assets.push(asset(format!("visit-{visit}-{day}"), date, parents));
            }
        }
        let inventory = Inventory {
            format: crate::model::FORMAT.into(),
            run_id: "test".into(),
            snapshot: "test".into(),
            complete: true,
            coverage: Coverage::default(),
            assets,
            issues: vec![],
        };
        let units = build(&inventory);
        let away = |prefix: &str| {
            units
                .episodes
                .iter()
                .filter(|e| e.source_ids.iter().any(|s| s.starts_with(prefix)))
                .map(|e| e.away_candidate)
                .collect::<Vec<_>>()
        };
        let home_flags = away("home-");
        assert!(home_flags.len() > 10);
        assert!(
            home_flags.iter().all(|flag| !flag),
            "home marked away: {home_flags:?}"
        );
        let visit_flags = away("visit-");
        assert_eq!(visit_flags.len(), 5);
        assert!(visit_flags.iter().all(|flag| *flag));
    }

    #[test]
    fn home_photographed_every_four_months_stays_home() {
        let home = [18.52, 73.85];
        let start = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
        // No other region, and nothing within 90 days of any one sighting.
        let assets = (0..12)
            .map(|n| {
                asset(
                    format!("home-{n}"),
                    start + chrono::Duration::days(120 * n),
                    home,
                )
            })
            .collect();
        let inventory = Inventory {
            format: crate::model::FORMAT.into(),
            run_id: "test".into(),
            snapshot: "test".into(),
            complete: true,
            coverage: Coverage::default(),
            assets,
            issues: vec![],
        };
        let units = build(&inventory);
        assert!(units.episodes.len() >= 10);
        assert!(units.episodes.iter().all(|e| !e.away_candidate));
    }
}
