//! Geographic sightings, not residence or continuous travel histories.
use crate::model::{Inventory, digest};
use chrono::NaiveDate;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const BASE_RADIUS_KM: f64 = 2.0;

#[derive(Serialize)]
pub(crate) struct LocalArea {
    pub id: String,
    pub region_id: String,
    pub anchor: [f64; 2],
    pub assets: Vec<String>,
}

/// Group local sightings within each existing regional anchor. Keep the first
/// point fixed so successive nearby photos cannot bridge two distant areas.
pub(crate) fn local_areas(
    inv: &Inventory,
    geography: &Value,
    omit: impl Fn(&str) -> bool,
) -> Vec<LocalArea> {
    let assets: BTreeMap<_, _> = inv.assets.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut result = Vec::new();
    for region in geography["places"].as_array().into_iter().flatten() {
        let Some(region_id) = region["id"].as_str() else {
            continue;
        };
        let mut clusters: Vec<LocalArea> = Vec::new();
        for source in region["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let asset = assets[source];
            if omit(source)
                || asset.origin == "possible_screenshot"
                || !crate::metadata::fine_gps_usable(asset)
            {
                continue;
            }
            let Some(point) = asset.gps else {
                continue;
            };
            let closest = clusters
                .iter()
                .enumerate()
                .map(|(i, area)| (i, distance_km(point, area.anchor)))
                .filter(|(_, distance)| *distance <= BASE_RADIUS_KM)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((i, _)) = closest {
                clusters[i].assets.push(source.into());
            } else {
                let key = digest(json!([region_id, source]).to_string().as_bytes());
                clusters.push(LocalArea {
                    id: format!("local-base-{}", &key[..24]),
                    region_id: region_id.into(),
                    anchor: point,
                    assets: vec![source.into()],
                });
            }
        }
        result.extend(clusters);
    }
    result
}

pub fn distance_km(a: [f64; 2], b: [f64; 2]) -> f64 {
    let dlat = (b[0] - a[0]).to_radians();
    let dlon = (b[1] - a[1]).to_radians();
    let h = (dlat / 2.0).sin().powi(2)
        + a[0].to_radians().cos() * b[0].to_radians().cos() * (dlon / 2.0).sin().powi(2);
    6371.0088 * 2.0 * h.clamp(0.0, 1.0).sqrt().asin()
}
struct Place {
    id: String,
    anchor: [f64; 2],
    assets: Vec<String>,
    days: BTreeSet<String>,
}
pub fn analyze(inv: &Inventory) -> Value {
    let mut eligible: Vec<_> = inv
        .assets
        .iter()
        .filter(|a| {
            !a.date_conflict
                && !a.gps_conflict
                && a.gps.is_some_and(|p| {
                    p[0].is_finite()
                        && p[1].is_finite()
                        && p[0].abs() <= 90.0
                        && p[1].abs() <= 180.0
                })
                && a.capture_day
                    .as_deref()
                    .is_some_and(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok())
        })
        .collect();
    eligible.sort_by(|a, b| a.capture_day.cmp(&b.capture_day).then(a.id.cmp(&b.id)));
    let mut places = Vec::<Place>::new();
    let mut by_day = BTreeMap::<String, BTreeMap<usize, Vec<String>>>::new();
    for asset in &eligible {
        let point = asset.gps.unwrap();
        let day = asset.capture_day.as_ref().unwrap();
        let nearest = places
            .iter()
            .enumerate()
            .map(|(i, p)| (i, distance_km(point, p.anchor)))
            .filter(|(_, d)| *d <= 25.0)
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|(i, _)| i);
        let index = nearest.unwrap_or_else(|| {
            places.push(Place {
                id: format!("place-{}", &digest(asset.id.as_bytes())[..16]),
                anchor: point,
                assets: vec![],
                days: BTreeSet::new(),
            });
            places.len() - 1
        });
        places[index].assets.push(asset.id.clone());
        places[index].days.insert(day.clone());
        by_day
            .entry(day.clone())
            .or_default()
            .entry(index)
            .or_default()
            .push(asset.id.clone());
    }
    let mut periods = Vec::new();
    for (index, place) in places.iter().enumerate() {
        let mut groups = Vec::<Vec<&String>>::new();
        for day in &place.days {
            let separated = groups.last().and_then(|g| g.last()).is_none_or(|previous| {
                let left = NaiveDate::parse_from_str(previous, "%Y-%m-%d").unwrap();
                let right = NaiveDate::parse_from_str(day, "%Y-%m-%d").unwrap();
                (right - left).num_days() > 14
            });
            if separated {
                groups.push(vec![]);
            }
            groups.last_mut().unwrap().push(day);
        }
        for days in groups {
            let ids: Vec<_> = days
                .iter()
                .flat_map(|day| by_day[*day][&index].iter().cloned())
                .collect();
            periods.push(json!({"place_id":place.id,"anchor":place.anchor,"first_observed":days.first(),"last_observed":days.last(),"observed_days":days.len(),"source_images":ids.len(),"assets":ids,"interpretation":"observed capture dates in a 25 km anchor region; gaps do not establish continuous presence"}));
        }
    }
    periods.sort_by_key(|v| {
        (
            v["first_observed"].as_str().unwrap_or("").to_owned(),
            v["place_id"].as_str().unwrap_or("").to_owned(),
        )
    });
    let days: Vec<_> = by_day.iter().collect();
    let mut transitions = Vec::new();
    for pair in days.windows(2) {
        let (left_day, left) = pair[0];
        let (right_day, right) = pair[1];
        // Multiple places on a date have no recoverable order at day precision.
        if left.len() != 1 || right.len() != 1 {
            continue;
        }
        let (&a, left_ids) = left.first_key_value().unwrap();
        let (&b, right_ids) = right.first_key_value().unwrap();
        let distance = distance_km(places[a].anchor, places[b].anchor);
        if distance < 100.0 {
            continue;
        }
        let gap = (NaiveDate::parse_from_str(right_day, "%Y-%m-%d").unwrap()
            - NaiveDate::parse_from_str(left_day, "%Y-%m-%d").unwrap())
        .num_days();
        if gap > 30 {
            continue;
        }
        transitions.push(json!({"from_place":places[a].id,"to_place":places[b].id,"from_day":left_day,"to_day":right_day,"gap_days":gap,"approximate_distance_km":distance.round(),"source_ids":[left_ids[0],right_ids[0]],"interpretation":"geographically separated capture dates; trip boundaries, route, owner attendance and continuous presence unresolved"}));
    }
    let rows:Vec<_>=places.iter().map(|p|json!({"id":p.id,"anchor":p.anchor,"source_images":p.assets.len(),"observed_days":p.days.len(),"assets":p.assets,"role":"unresolved"})).collect();
    json!({"version":"atlas-geography-development-1","population":"active supplied assets with valid nonconflicting GPS and capture day","eligible_assets":eligible.len(),"unresolved_or_missing_assets":inv.assets.len()-eligible.len(),"parameters":{"anchor_radius_km":25,"period_gap_days":14,"transition_minimum_km":100,"transition_maximum_gap_days":30},"places":rows,"periods":periods,"travel_candidates":transitions,"ambiguous_multiplace_days":by_day.iter().filter(|(_,p)|p.len()>1).map(|(d,_)|d).collect::<Vec<_>>(),"limits":["Development thresholds need calibration; geographic anchor regions are not venues.","Saved image coordinates need not describe the owner. Frequent locations do not establish home or work.","Long gaps and ambiguous same-day order are not converted into routes."]})
}
