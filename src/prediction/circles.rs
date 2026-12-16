//! Recurring groups ("circles") of named people in the owner's library.
//!
//! The owner usually holds the camera, so colleagues, classmates and team
//! mates are often photographed together without the owner. A circle is a set
//! of named people who appear with each other in a compact period: each
//! member has most of their photo days inside a few years, and members share
//! photos. The circle says nothing about the role by itself; the relationship
//! guess decides it from the owner's age in that period and family links.
use crate::model::Asset;
use chrono::{Datelike, NaiveDate};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "library-circle-v2";
/// A member needs this many photos, on at least `MIN_DAYS` days.
const MIN_PHOTOS: usize = 5;
const MIN_DAYS: usize = 3;
/// Consecutive calendar years in the window that holds most photo days.
const WINDOW_YEARS: i32 = 4;
/// Share of a member's photo days inside that window.
const COMPACT_SHARE: f64 = 0.8;
/// Photos two members share before they are linked.
const MIN_SHARED: usize = 2;
/// Smallest group that counts as a circle.
const MIN_MEMBERS: usize = 3;
/// Longest span, in calendar years, of a circle. Linked groups that chain
/// across more years (college friends bridged to work friends by one
/// person) are not one circle.
const MAX_SPAN_YEARS: i32 = WINDOW_YEARS + 1;
/// A library must span this many years before a few years count as compact.
const MIN_LIBRARY_YEARS: i32 = 2 * WINDOW_YEARS;

#[derive(Clone, Debug, PartialEq)]
pub struct Circle {
    pub members: BTreeSet<String>,
    pub first_year: i32,
    pub last_year: i32,
    /// Days with a photo of a member inside the circle's years.
    pub days: usize,
    /// Share of those days that were working days where the photos were
    /// taken (each country's own weekend, as it was then).
    pub weekday_share: f64,
    /// The share of working days by chance alone: working days per week over
    /// seven, averaged over the circle's days.
    pub working_chance: f64,
    /// Each member's photos inside the circle's years.
    pub photos: BTreeMap<String, BTreeSet<String>>,
}

fn day(sources: &BTreeMap<String, Asset>, id: &str) -> Option<NaiveDate> {
    let asset = sources.get(id).filter(|a| !a.date_conflict)?;
    NaiveDate::parse_from_str(asset.capture_day.as_deref()?, "%Y-%m-%d").ok()
}

/// The `WINDOW_YEARS` years holding most of these days, when they hold at
/// least `COMPACT_SHARE` of them.
fn window(days: &BTreeSet<NaiveDate>) -> Option<(i32, i32)> {
    let years: Vec<i32> = days.iter().map(|d| d.year()).collect();
    let (&first, &last) = (years.iter().min()?, years.iter().max()?);
    (first..=last)
        .map(|start| {
            let end = start + WINDOW_YEARS - 1;
            let inside = years.iter().filter(|y| (start..=end).contains(*y)).count();
            (inside, -start, end)
        })
        .max()
        .filter(|(inside, _, _)| *inside as f64 >= COMPACT_SHARE * years.len() as f64)
        .map(|(_, start, end)| (-start, end.min(last)))
}

/// Circles among `people` (named, not the owner), largest first. None when
/// the library's dated photos span too few years for any period to stand out.
pub fn find(
    appearances: &BTreeMap<String, BTreeSet<String>>,
    sources: &BTreeMap<String, Asset>,
    people: &BTreeSet<String>,
) -> Vec<Circle> {
    let years = sources
        .keys()
        .filter_map(|id| day(sources, id))
        .map(|d| d.year());
    let (first, last) = years.fold((i32::MAX, i32::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
    if first > last || last - first + 1 < MIN_LIBRARY_YEARS {
        return vec![];
    }
    // The library's usual country, worked out only if a day has no GPS.
    let home = std::cell::OnceCell::<(String, String)>::new();
    let mut compact = BTreeMap::<&String, (i32, i32)>::new();
    for person in people {
        let Some(photos) = appearances.get(person) else {
            continue;
        };
        let days: BTreeSet<_> = photos.iter().filter_map(|p| day(sources, p)).collect();
        if photos.len() < MIN_PHOTOS || days.len() < MIN_DAYS {
            continue;
        }
        if let Some(years) = window(&days) {
            compact.insert(person, years);
        }
    }
    let members: Vec<_> = compact.keys().copied().collect();
    let mut links = BTreeMap::<&String, BTreeSet<&String>>::new();
    for (i, a) in members.iter().enumerate() {
        for b in &members[i + 1..] {
            let ((a1, a2), (b1, b2)) = (compact[a], compact[b]);
            let shared = appearances[*a].intersection(&appearances[*b]).count();
            if a1 <= b2 && b1 <= a2 && shared >= MIN_SHARED {
                links.entry(a).or_default().insert(b);
                links.entry(b).or_default().insert(a);
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut circles = vec![];
    for start in links.keys().copied() {
        if !seen.insert(start) {
            continue;
        }
        let mut group = BTreeSet::from([start]);
        let mut queue = vec![start];
        while let Some(next) = queue.pop() {
            for other in links.get(next).into_iter().flatten() {
                if seen.insert(*other) {
                    group.insert(*other);
                    queue.push(*other);
                }
            }
        }
        if group.len() < MIN_MEMBERS {
            continue;
        }
        let first_year = group
            .iter()
            .map(|m| compact[*m].0)
            .min()
            .unwrap_or_default();
        let last_year = group
            .iter()
            .map(|m| compact[*m].1)
            .max()
            .unwrap_or_default();
        if last_year - first_year + 1 > MAX_SPAN_YEARS {
            continue;
        }
        let photos: BTreeMap<String, BTreeSet<String>> = group
            .iter()
            .map(|m| {
                let inside = appearances[*m]
                    .iter()
                    .filter(|p| {
                        day(sources, p)
                            .is_some_and(|d| (first_year..=last_year).contains(&d.year()))
                    })
                    .cloned()
                    .collect();
                ((*m).clone(), inside)
            })
            .collect();
        // Each day's place: a located photo of that day, else the library's
        // usual country.
        let mut days = BTreeMap::<NaiveDate, Option<[f64; 2]>>::new();
        for p in photos.values().flatten() {
            if let Some(d) = day(sources, p) {
                let gps = sources
                    .get(p)
                    .filter(|a| !a.gps_conflict)
                    .and_then(|a| a.gps);
                let entry = days.entry(d).or_default();
                if entry.is_none() {
                    *entry = gps;
                }
            }
        }
        let (mut weekdays, mut chance) = (0usize, 0.0f64);
        for (d, gps) in &days {
            let (country, region) = gps
                .and_then(|[lat, lon]| crate::localities::resolve(lat, lon))
                .map(|place| (place.country, place.region))
                .unwrap_or_else(|| {
                    home.get_or_init(|| super::routine::library_locale(sources))
                        .clone()
                });
            weekdays += usize::from(super::routine::working_day(&country, &region, *d));
            chance +=
                f64::from(7 - super::routine::weekend(&country, &region, Some(*d)).len() as u32)
                    / 7.0;
        }
        circles.push(Circle {
            members: group.into_iter().cloned().collect(),
            first_year,
            last_year,
            days: days.len(),
            weekday_share: weekdays as f64 / days.len().max(1) as f64,
            working_chance: if days.is_empty() {
                5.0 / 7.0
            } else {
                chance / days.len() as f64
            },
            photos,
        });
    }
    circles.sort_by(|a, b| {
        b.members
            .len()
            .cmp(&a.members.len())
            .then(a.first_year.cmp(&b.first_year))
    });
    circles
}

/// The circles the owner appears with at least once. A group the owner is
/// never pictured with is someone else's (a child's class, a partner's team).
pub fn with_owner(
    circles: Vec<Circle>,
    appearances: &BTreeMap<String, BTreeSet<String>>,
    owner: &str,
) -> Vec<Circle> {
    let Some(own) = appearances.get(owner) else {
        return vec![];
    };
    circles
        .into_iter()
        .filter(|c| {
            c.members
                .iter()
                .any(|m| appearances.get(m).is_some_and(|p| !p.is_disjoint(own)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Asset, Metadata};

    fn asset(id: &str, day: &str) -> (String, Asset) {
        (
            id.into(),
            Asset {
                id: id.into(),
                kind: "still".into(),
                copies: vec![],
                metadata: Metadata::default(),
                capture_day: Some(day.into()),
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "camera".into(),
            },
        )
    }

    #[test]
    fn people_photographed_together_in_a_short_period_form_a_circle() {
        // Three team mates in 2024-2025 (weekdays), plus a lifelong friend
        // seen with them once a year for a decade.
        let mut sources = BTreeMap::new();
        let mut appearances = BTreeMap::<String, BTreeSet<String>>::new();
        let days = [
            "2024-03-04",
            "2024-05-06",
            "2024-09-10",
            "2025-01-14",
            "2025-06-24",
            "2025-11-20",
        ];
        for (i, d) in days.iter().enumerate() {
            let id = format!("t{i}");
            sources.extend([asset(&id, d)]);
            for m in ["ana", "ben", "cai"] {
                appearances.entry(m.into()).or_default().insert(id.clone());
            }
        }
        for year in 2015..2026 {
            let id = format!("f{year}");
            sources.extend([asset(&id, &format!("{year}-07-04"))]);
            appearances.entry("dee".into()).or_default().insert(id);
        }
        appearances.get_mut("dee").unwrap().insert("t0".into());
        appearances.get_mut("dee").unwrap().insert("t1".into());
        let people = BTreeSet::from(["ana", "ben", "cai", "dee"].map(String::from));
        let circles = find(&appearances, &sources, &people);
        assert_eq!(circles.len(), 1);
        let circle = &circles[0];
        assert_eq!(
            circle.members,
            BTreeSet::from(["ana", "ben", "cai"].map(String::from))
        );
        assert_eq!((circle.first_year, circle.last_year), (2024, 2025));
        assert_eq!(circle.weekday_share, 1.0);
        assert_eq!(circle.days, 6);
        // Two people are a pair, not a circle.
        let pair = BTreeSet::from(["ana", "ben"].map(String::from));
        assert!(find(&appearances, &sources, &pair).is_empty());
    }

    #[test]
    fn groups_chained_across_many_years_or_a_short_library_form_no_circle() {
        let sources = BTreeMap::new();
        let appearances = BTreeMap::<String, BTreeSet<String>>::new();
        type Maps = (BTreeMap<String, Asset>, BTreeMap<String, BTreeSet<String>>);
        fn add(maps: &mut Maps, id: &str, day: &str, people: &[&str]) {
            maps.0.extend([asset(id, day)]);
            for p in people {
                maps.1.entry(p.to_string()).or_default().insert(id.into());
            }
        }
        let mut maps: Maps = (sources, appearances);
        // A college group in 2008-2011 and a work group in 2012-2015, bridged
        // by one person who belongs to both.
        for (i, year) in (2008..2012).enumerate() {
            add(
                &mut maps,
                &format!("c{i}"),
                &format!("{year}-03-0{}", i + 2),
                &["ana", "ben", "eve"],
            );
            add(
                &mut maps,
                &format!("d{i}"),
                &format!("{year}-09-0{}", i + 2),
                &["ana", "ben"],
            );
        }
        for (i, year) in (2012..2016).enumerate() {
            add(
                &mut maps,
                &format!("w{i}"),
                &format!("{year}-03-0{}", i + 2),
                &["cai", "dee", "eve"],
            );
            add(
                &mut maps,
                &format!("x{i}"),
                &format!("{year}-09-0{}", i + 2),
                &["cai", "dee"],
            );
        }
        let people = BTreeSet::from(["ana", "ben", "cai", "dee", "eve"].map(String::from));
        // Eve's photos span 2008-2015: not compact, so the groups stay apart.
        assert!(find(&maps.1, &maps.0, &people).is_empty());
        // A bridge with a compact window (2011-2012) would chain the groups
        // into one 2008-2015 span, which is too long to be one circle.
        maps.1
            .get_mut("eve")
            .unwrap()
            .retain(|p| p == "c3" || p == "w0");
        for (i, day) in ["2011-05-02", "2011-06-06", "2012-05-07"]
            .iter()
            .enumerate()
        {
            add(
                &mut maps,
                &format!("e{i}"),
                day,
                &["eve", if i < 2 { "ana" } else { "cai" }],
            );
        }
        assert!(find(&maps.1, &maps.0, &people).is_empty());
        // A library spanning only a few years has no compact period.
        let short: BTreeMap<_, _> = maps
            .0
            .iter()
            .filter(|(_, a)| a.capture_day.as_deref().is_some_and(|d| d < "2012"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        assert!(find(&maps.1, &short, &people).is_empty());
    }
}
