//! Owner-specific place hypotheses using one dated, tightly bounded venue.
use super::*;
use crate::{geography::distance_km, metadata::FINE_GPS_RADIUS_KM, model::Asset};
use chrono::{Datelike, NaiveDateTime, Timelike};

pub(super) struct Site {
    pub claim: Claim,
    pub sources: Sources,
    pub cues: Sources,
}

fn local_time(asset: &Asset) -> Option<NaiveDateTime> {
    let times: BTreeSet<_> = asset
        .metadata
        .values
        .iter()
        .filter(|v| v.field == "capture_local")
        .filter_map(|v| NaiveDateTime::parse_from_str(v.value.as_str()?, "%Y-%m-%dT%H:%M:%S").ok())
        .collect();
    (times.len() == 1).then(|| *times.first().unwrap())
}

/// Choose the same bounded medoid as an all-pairs search, without evaluating
/// identical candidate coordinates repeatedly. Keep every source in each sum:
/// repeated captures retain their weight and floating-point accumulation order.
fn site_center(points: &[[f64; 2]], anchor: [f64; 2]) -> [f64; 2] {
    let mut seen = BTreeSet::new();
    let mut best: Option<([f64; 2], f64)> = None;
    for &candidate in points {
        if !seen.insert((candidate[0].to_bits(), candidate[1].to_bits())) {
            continue;
        }
        let score = points.iter().try_fold(0.0, |sum, &point| {
            let distance = distance_km(candidate, point);
            (distance <= FINE_GPS_RADIUS_KM).then_some(sum + distance)
        });
        if let Some(score) = score
            && best.is_none_or(|(_, previous)| score.total_cmp(&previous).is_lt())
        {
            best = Some((candidate, score));
        }
    }
    best.map_or(anchor, |(center, _)| center)
}

pub(super) fn build(
    ix: &Index,
    inv: &Inventory,
    claims: &[&Claim],
    map_names: &crate::localities::SiteNames,
    circles: &[cohorts::Cohort],
) -> Vec<Site> {
    let assets: BTreeMap<_, _> = inv.assets.iter().map(|a| (a.id.as_str(), a)).collect();
    let owner = ix.owner.as_ref();
    let mut sites = Vec::new();
    for venue in claims
        .iter()
        .copied()
        .filter(|c| c.predicate == "venue_period" && c.review.is_none())
    {
        let (Some(place), Ok(anchor)) = (
            venue.context["place_id"].as_str(),
            serde_json::from_value::<[f64; 2]>(venue.context["anchor"].clone()),
        ) else {
            continue;
        };
        let sources = ix.independent(
            venue
                .source_ids
                .iter()
                .filter(|s| {
                    assets.get(s.as_str()).is_some_and(|a| {
                        crate::metadata::fine_gps_usable(a)
                            && a.gps
                                .is_some_and(|p| distance_km(anchor, p) <= FINE_GPS_RADIUS_KM)
                            && (!ix.scenes.contains_key(*s) || ix.ordinary(s))
                    })
                })
                .cloned(),
        );
        let days = ix.days(&sources);
        let Some((&first, &last)) = days.first().zip(days.last()) else {
            continue;
        };
        if days.len() < 4 || (last - first).num_days() < 28 {
            continue;
        }
        let checked: Sources = sources.iter().filter(|s| ix.ordinary(s)).cloned().collect();
        let owner_sources: Sources = sources
            .iter()
            .filter(|s| owner.is_some_and(|o| ix.faces.get(*s).is_some_and(|p| p.contains(o))))
            .cloned()
            .collect();
        let owner_days = ix.days(&owner_sources).len();
        let res: Sources = checked
            .iter()
            .filter(|s| ix.clear(s, "home"))
            .cloned()
            .collect();
        let office: Sources = checked
            .iter()
            .filter(|s| ix.clear(s, "work"))
            .cloned()
            .collect();
        let (r, w) = (ix.days(&res).len(), ix.days(&office).len());
        let timed: BTreeMap<_, _> = sources
            .iter()
            .filter_map(|s| local_time(assets[s.as_str()]).map(|t| (s.clone(), t)))
            .collect();
        let timed_sources = timed.keys().cloned().collect();
        let off_hours: Sources = timed
            .iter()
            .filter(|(_, t)| {
                t.weekday().num_days_from_monday() >= 5 || t.hour() >= 18 || t.hour() < 8
            })
            .map(|(s, _)| s.clone())
            .collect();
        let work_hours: Sources = timed
            .iter()
            .filter(|(_, t)| t.weekday().num_days_from_monday() < 5 && (9..18).contains(&t.hour()))
            .map(|(s, _)| s.clone())
            .collect();
        let (off, business) = (ix.days(&off_hours).len(), ix.days(&work_hours).len());
        let (role, tag, cues, cadence, confidence) = match (r, w) {
            (r, w) if r >= 2 && r > w => {
                let likely = owner_days >= 2 && (off >= 3 && off > business || r >= 4) && w == 0;
                let label = if likely {
                    "Likely home"
                } else if owner_days >= 1 {
                    "Possible home"
                } else {
                    "Residential site"
                };
                (
                    label,
                    "home",
                    res,
                    off_hours,
                    if likely { "moderate" } else { "low" },
                )
            }
            (r, w)
                if w > r
                    && (w >= 2
                        || w == 1 && days.len() >= 6 && business >= 4 && business >= off + 2) =>
            {
                let likely =
                    (owner_days >= 2 || business >= 4 && business >= off + 2) && w >= 3 && r == 0;
                (
                    if likely {
                        "Likely workplace"
                    } else {
                        "Possible workplace"
                    },
                    "work",
                    office,
                    work_hours,
                    if likely { "moderate" } else { "low" },
                )
            }
            (r, w) if r >= 2 && w >= 2 => (
                "Possible mixed-use site",
                "mixed",
                res.union(&office).cloned().collect(),
                Sources::new(),
                "low",
            ),
            _ => continue,
        };
        let points: Vec<_> = sources
            .iter()
            .filter_map(|s| assets[s.as_str()].gps)
            .collect();
        let center = site_center(&points, anchor);
        let max_distance = points
            .iter()
            .map(|p| distance_km(center, *p))
            .fold(0.0, f64::max);
        let resolved = crate::localities::resolve(center[0], center[1]);
        let locality = resolved.as_ref().map_or_else(
            || venue.title.split(" · ").next().unwrap_or(&venue.title),
            |p| p.label.as_str(),
        );
        let site_number = venue.title.rsplit(" · ").next().unwrap_or("Site");
        let mapped = map_names.resolve(center);
        let site_label = mapped.map_or_else(
            || format!("{locality} · {site_number}"),
            |(name, _)| format!("Near {name} · {locality} · {site_number}"),
        );
        let mut evidence = vec![
            ix.sentence(format!("{} from {first} to {last} fall within {} m of the map center. The reported circle has a 250 m radius.", counted(days.len(), "capture date"), (max_distance * 1000.0).ceil() as u32), &sources),
            ix.comparison(format!("Of {} checked scene dates, {} show clear residential cues and {} show clear workplace cues.", ix.days(&checked).len(), r, w), &checked, &cues),
        ];
        if !owner_sources.is_empty() {
            evidence.push(ix.comparison(
                format!(
                    "The owner is pictured here on {}.",
                    counted(owner_days, "checked date")
                ),
                &checked,
                &owner_sources,
            ));
        }
        if !cadence.is_empty() {
            let window = if tag == "work" {
                "during weekday working hours"
            } else {
                "in the evening, early morning or on a weekend"
            };
            evidence.push(ix.comparison(
                format!(
                    "{} of {} dates with known local capture times include a photo {window}.",
                    ix.days(&cadence).len(),
                    ix.days(&timed_sources).len()
                ),
                &timed_sources,
                &cadence,
            ));
        }
        for (p, n) in super::social::named_at(ix, &checked)
            .into_iter()
            .filter(|(p, n)| Some(p) != owner && *n >= 2)
            .take(2)
        {
            let images: Sources = checked
                .iter()
                .filter(|s| ix.faces.get(*s).is_some_and(|ps| ps.contains(&p)))
                .cloned()
                .collect();
            evidence.push(ix.sentence(
                format!(
                    "{} is pictured here on {}.",
                    ix.names[&p],
                    counted(n, "checked date")
                ),
                &images,
            ));
        }
        if let Some((circle, frames)) = circles
            .iter()
            .filter_map(|group| {
                let frame_sources: Sources = group.frames.intersection(&checked).cloned().collect();
                (ix.days(&frame_sources).len() >= 2).then_some((group, frame_sources))
            })
            .max_by_key(|(_, f)| ix.days(f).len())
        {
            let group_days = ix.days(&frames);
            let other_cues: Sources = cues
                .iter()
                .filter(|s| !group_days.contains(&ix.dates[*s]))
                .cloned()
                .collect();
            let elsewhere: Sources = frames.union(&other_cues).cloned().collect();
            evidence.push(ix.sentence(format!("The circle of {} is pictured on {}. Separate dates provide {} with the site's leading setting cues.",
                circle.title, counted(group_days.len(), "checked date"), counted(ix.days(&other_cues).len(), "other date")), &elsewhere));
        }
        let alternative = match tag {
            "home" if owner_days != 0 => {
                "A relative’s home or another frequently visited residence could produce this pattern."
            }
            "home" => {
                "A residential setting identifies the use of the site. Its connection to the owner is open."
            }
            "work" => {
                "A client site, shared space or recurring appointment could also explain the workplace scenes."
            }
            _ => {
                "A shared or mixed-use property could explain both settings. Each use should be assessed within its observed period."
            }
        };
        let mut claim = question(
            ComparisonSection::Bases,
            "places",
            vec![place.to_owned()],
            format!("{site_label} · {role}"),
            format!("{role} for this 250 m site during the observed period."),
            alternative,
            95 + usize::from(confidence == "moderate") * 12 + r.max(w).min(10) + owner_days.min(6),
            evidence,
        );
        claim.context["place_id"] = json!(place);
        claim.context["anchor"] = json!(center);
        claim.context["comparison"] = json!({"kind":"site_role","leading_role":tag,"leading_role_days":r.max(w),
            "region":locality,"radius_m":250,"map_name":mapped.map(|(name, kind)| json!({"name":name,"kind":kind,"source":"local map"})),"spread_m":(max_distance * 1000.0).ceil() as u32,
            "confidence":confidence,"owner_days":owner_days,"checked_days":ix.days(&checked).len(),
            "capture_days":days.len(),"first":first.to_string(),"last":last.to_string()});
        sites.push(Site {
            claim,
            sources,
            cues,
        });
    }
    sites
}

#[cfg(test)]
mod tests {
    use super::*;

    fn original_center(points: &[[f64; 2]], anchor: [f64; 2]) -> [f64; 2] {
        points
            .iter()
            .copied()
            .filter(|candidate| {
                points
                    .iter()
                    .all(|point| distance_km(*candidate, *point) <= FINE_GPS_RADIUS_KM)
            })
            .min_by(|left, right| {
                let sum = |candidate| {
                    points
                        .iter()
                        .map(|p| distance_km(candidate, *p))
                        .sum::<f64>()
                };
                sum(*left).total_cmp(&sum(*right))
            })
            .unwrap_or(anchor)
    }

    #[test]
    fn deduplicated_candidates_preserve_weight_order_ties_and_dateline_geometry() {
        for base in [[0.0, 0.0], [19.0, 73.0], [85.0, 179.9998]] {
            let candidates = [
                base,
                [base[0] + 0.0004, base[1]],
                [base[0] - 0.0006, base[1] - 0.0003],
                [
                    base[0],
                    if base[1] > 179.0 {
                        -179.9998
                    } else {
                        base[1] + 0.0005
                    },
                ],
            ];
            for repeated in 0..candidates.len() {
                let mut points = candidates.to_vec();
                points.extend(std::iter::repeat_n(candidates[repeated], 17));
                for offset in 0..points.len() {
                    points.rotate_left(offset);
                    assert_eq!(site_center(&points, base), original_center(&points, base));
                }
            }
        }
        let first = [0.0, 0.0];
        let second = [0.0, 0.001];
        assert_eq!(site_center(&[first, second], first), first);
        assert_eq!(site_center(&[second, first], first), second);
        let anchor = [0.0, 0.0];
        let distant = [[-0.002, 0.0], [0.002, 0.0]];
        assert_eq!(site_center(&distant, anchor), anchor);
        assert_eq!(site_center(&[], anchor), anchor);
    }
}
