//! Where the library's photos keep being taken, period by period: the likely
//! home (evenings, nights and weekends) and workplace (working hours on
//! working days) of each stretch of years. Counted over every located photo,
//! not only analysed ones, because the owner usually holds the camera.
//!
//! A base is a capture pattern, never proof of residence or employment. The
//! dossier words it as a possibility and names it from the offline map.
use crate::{evidence_units::EvidenceUnits, geography::distance_km, model::Asset};
use chrono::{Datelike, Timelike};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "gps-routine-periods-v2";
/// Places this close are one building split by GPS jitter.
const MERGE_KM: f64 = 0.5;
/// A home needs photos on this many days in a year.
const HOME_DAYS: usize = 5;
/// A home's photo days, over the whole library, must span at least this many
/// days, or half the span of the library's dated photos, so one stay (a
/// holiday of a few days or weeks) never becomes a home when the library's
/// home photos carry no location. Untuned.
const HOME_SPAN_DAYS: i64 = 45;
/// A home's photo days fall in at least this many calendar months of the
/// year, so a holiday at one resort, even one repeated every year, never
/// becomes a home when the library's home photos carry no location. Counting
/// months rather than a share of the year's photo days keeps homes in
/// libraries full of received pictures, screenshots and unlocated photos.
/// Untuned.
const HOME_MONTHS: usize = 3;
/// A home shown by `HOME_MONTHS` also has at least this many photo days in
/// a year the library covers in full, fewer in proportion to the months it
/// covers (a first or last year): a few visits to family spread over the
/// year are not a home. Untuned.
const HOME_RECURRING_DAYS: usize = 15;
/// Or, for people who take few photos, the place holds at least this share
/// of the year's camera-dated photo days (received pictures, screenshots and
/// scans do not count against it). Untuned.
const HOME_CAMERA_SHARE: f64 = 0.10;
/// A year with photos in fewer than this many months (the library starts or
/// ends in it, or it is sparse) cannot show `HOME_MONTHS`; there a home
/// instead holds `HOME_YEAR_SHARE`.
const SPARSE_YEAR_MONTHS: usize = 4;
/// In a sparse year, a home holds at least this share of the year's dated
/// photo days, located or not. Untuned.
const HOME_YEAR_SHARE: f64 = 0.25;
/// A workplace needs this many working-hours days in a year, and three
/// quarters of its days in working hours.
const WORK_DAYS: usize = 4;
/// Workplaces are looked for within this distance of the year's home.
const COMMUTE_KM: f64 = 50.0;
/// Away from the period's home by more than this is a trip; closer is local.
pub const LOCAL_KM: f64 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Home,
    Work,
}

#[derive(Clone, Debug)]
pub struct Base {
    pub kind: Kind,
    /// First and last photo day at the base within the period.
    pub first: String,
    pub last: String,
    pub anchor: [f64; 2],
    /// Located photos at the base within the period, in date order.
    pub source_ids: Vec<String>,
    /// The photos of its densest spot, which place the base on the map.
    pub core_ids: Vec<String>,
    pub days: usize,
    /// Country and region at the base, for its working week.
    pub country: String,
    pub region: String,
    /// The library's usual UTC offset, for photos without a camera clock.
    pub library_offset: Option<i32>,
}

/// Wall-clock capture time: the camera's own EXIF local time when present,
/// otherwise the UTC instant at the same offset the photo's day was placed
/// with (the library's usual camera offset when it fits the longitude, else
/// the longitude's half-hour zone), so time of day and day agree.
pub(crate) fn local_time(
    asset: &Asset,
    library_offset: Option<i32>,
) -> Option<chrono::NaiveDateTime> {
    let exif = asset
        .metadata
        .values
        .iter()
        .filter(|v| v.field == "capture_local")
        .find_map(|v| v.value.as_str())
        .and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok());
    exif.or_else(|| {
        let utc = chrono::DateTime::parse_from_rfc3339(asset.capture_utc.as_deref()?).ok()?;
        let (minutes, _) = crate::metadata::assumed_offset(asset.gps, library_offset)?;
        Some(utc.naive_utc() + chrono::Duration::minutes(i64::from(minutes)))
    })
}

/// The weekly rest days where a photo was taken, as they were on `date`
/// (several countries moved their weekend). Country and region names are
/// the bundled place names. Unknown places use Saturday and Sunday.
pub(crate) fn weekend(
    country: &str,
    region: &str,
    date: Option<chrono::NaiveDate>,
) -> &'static [chrono::Weekday] {
    use chrono::Weekday::{Fri, Sat, Sun, Thu};
    // Before `since`, the weekend was Thursday and Friday.
    let thu_fri_until = |since: (i32, u32, u32)| {
        date.is_some_and(|d| {
            chrono::NaiveDate::from_ymd_opt(since.0, since.1, since.2).is_some_and(|s| d < s)
        })
    };
    match country {
        "Saudi Arabia" if thu_fri_until((2013, 6, 29)) => &[Thu, Fri],
        "Oman" if thu_fri_until((2013, 5, 1)) => &[Thu, Fri],
        "Bahrain" if thu_fri_until((2006, 9, 1)) => &[Thu, Fri],
        "Qatar" if thu_fri_until((2003, 9, 1)) => &[Thu, Fri],
        "Kuwait" if thu_fri_until((2007, 9, 1)) => &[Thu, Fri],
        "United Arab Emirates" => {
            let before_2022 =
                date.is_some_and(|d| d < chrono::NaiveDate::from_ymd_opt(2022, 1, 1).unwrap_or(d));
            if thu_fri_until((2006, 9, 1)) {
                &[Thu, Fri]
            } else if before_2022 {
                &[Fri, Sat]
            } else {
                &[Sat, Sun]
            }
        }
        "Saudi Arabia"
        | "Qatar"
        | "Kuwait"
        | "Bahrain"
        | "Oman"
        | "Egypt"
        | "Jordan"
        | "Iraq"
        | "Algeria"
        | "Sudan"
        | "Libya"
        | "Yemen"
        | "Syria"
        | "Israel"
        | "Bangladesh"
        | "Maldives"
        | "Palestinian Territory" => &[Fri, Sat],
        "Brunei" => &[Fri, Sun],
        "Malaysia" if matches!(region, "Kelantan" | "Terengganu" | "Kedah") => &[Fri, Sat],
        "Malaysia" if region == "Johor" => {
            let fri_sat = date.is_some_and(|d| {
                (chrono::NaiveDate::from_ymd_opt(2014, 1, 1).unwrap_or(d)
                    ..chrono::NaiveDate::from_ymd_opt(2025, 1, 1).unwrap_or(d))
                    .contains(&d)
            });
            if fri_sat { &[Fri, Sat] } else { &[Sat, Sun] }
        }
        "Iran" | "Afghanistan" => &[Thu, Fri],
        "Nepal" => &[Sat],
        _ => &[Sat, Sun],
    }
}

/// Working days by the country's own weekend, as it is today.
#[cfg(test)]
pub(crate) fn workday(country: &str, day: chrono::Weekday) -> bool {
    !weekend(country, "", None).contains(&day)
}

/// Whether `date` was a working day where the photo was taken.
pub(crate) fn working_day(country: &str, region: &str, date: chrono::NaiveDate) -> bool {
    !weekend(country, region, Some(date)).contains(&date.weekday())
}

/// The country and region most of the library's located photos are taken
/// in, from up to 500 photos spread evenly over the library.
pub fn library_locale(sources: &BTreeMap<String, Asset>) -> (String, String) {
    let located: Vec<_> = sources
        .values()
        .filter(|a| !a.gps_conflict)
        .filter_map(|a| a.gps)
        .collect();
    let step = located.len().div_ceil(500).max(1);
    let mut counts = BTreeMap::<(String, String), usize>::new();
    for [lat, lon] in located.into_iter().step_by(step) {
        if let Some(place) = crate::localities::resolve(lat, lon) {
            *counts.entry((place.country, place.region)).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(locale, _)| locale)
        .unwrap_or_default()
}

#[derive(Default)]
struct Year {
    days: BTreeSet<String>,
    home_days: BTreeSet<String>,
    work_days: BTreeSet<String>,
}

/// Home and work bases, period by period, in date order.
pub fn bases(sources: &BTreeMap<String, Asset>, units: &EvidenceUnits) -> Vec<Base> {
    // Photos from away episodes (trips) never count towards home or work,
    // once the library has a settled base at all.
    let settled = units.episodes.iter().any(|e| !e.away_candidate);
    let away: BTreeSet<&String> = units
        .episodes
        .iter()
        .filter(|e| settled && e.away_candidate)
        .flat_map(|e| &e.source_ids)
        .collect();
    // Clusters of fine places, largest first, merged within `MERGE_KM`.
    let mut places: Vec<_> = units.places.iter().collect();
    places.sort_by(|a, b| {
        b.source_ids
            .len()
            .cmp(&a.source_ids.len())
            .then(a.id.cmp(&b.id))
    });
    let mut clusters: Vec<([f64; 2], Vec<&String>)> = vec![];
    let mut cores = BTreeMap::<usize, BTreeSet<&String>>::new();
    for place in places {
        match clusters
            .iter()
            .position(|(anchor, _)| distance_km(*anchor, place.anchor) <= MERGE_KM)
        {
            Some(i) => clusters[i].1.extend(&place.source_ids),
            None => {
                cores.insert(clusters.len(), place.source_ids.iter().collect());
                clusters.push((place.anchor, place.source_ids.iter().collect()));
            }
        }
    }
    let library_offset = crate::metadata::library_offset_minutes(sources.values());
    let locales: Vec<(String, String)> = clusters
        .iter()
        .map(|(anchor, _)| {
            crate::localities::resolve(anchor[0], anchor[1])
                .map(|place| (place.country, place.region))
                .unwrap_or_default()
        })
        .collect();
    // Per cluster and calendar year: days, home-time days, work-time days.
    let mut years = BTreeMap::<(usize, i32), Year>::new();
    let mut photos = BTreeMap::<(usize, i32), Vec<(&String, &String)>>::new();
    for (i, (_, ids)) in clusters.iter().enumerate() {
        let (country, region) = &locales[i];
        for id in ids.iter().filter(|id| !away.contains(*id)) {
            let Some(asset) = sources.get(*id) else {
                continue;
            };
            let Some(day) = asset
                .capture_day
                .as_ref()
                .filter(|_| !asset.date_conflict && !asset.gps_conflict)
            else {
                continue;
            };
            let Some(year) = day.get(..4).and_then(|y| y.parse::<i32>().ok()) else {
                continue;
            };
            let entry = years.entry((i, year)).or_default();
            entry.days.insert(day.clone());
            photos.entry((i, year)).or_default().push((day, id));
            if let Some(local) = local_time(asset, library_offset) {
                let working = working_day(country, region, local.date());
                if working && (9..18).contains(&local.hour()) {
                    entry.work_days.insert(day.clone());
                } else if !working || local.hour() >= 19 || local.hour() < 7 {
                    entry.home_days.insert(day.clone());
                }
            }
        }
    }
    let calendar: BTreeSet<i32> = years.keys().map(|(_, y)| *y).collect();
    // Clusters whose dated photo days span long enough to be lived in.
    let mut spans = BTreeMap::<usize, (&String, &String)>::new();
    for ((i, _), year) in &years {
        let (Some(first), Some(last)) = (year.days.first(), year.days.last()) else {
            continue;
        };
        let span = spans.entry(*i).or_insert((first, last));
        span.0 = span.0.min(first);
        span.1 = span.1.max(last);
    }
    let parse = |d: &str| chrono::NaiveDate::parse_from_str(d.get(..10)?, "%Y-%m-%d").ok();
    let dated: BTreeSet<chrono::NaiveDate> = sources
        .values()
        .filter(|a| !a.date_conflict)
        .filter_map(|a| parse(a.capture_day.as_deref()?))
        .collect();
    let library_span = dated
        .first()
        .zip(dated.last())
        .map_or(0, |(a, b)| (*b - *a).num_days());
    let lived_in = |i: usize| {
        spans.get(&i).is_some_and(|(first, last)| {
            parse(first).zip(parse(last)).is_some_and(|(a, b)| {
                let span = (b - a).num_days();
                span >= HOME_SPAN_DAYS || span * 2 >= library_span
            })
        })
    };
    let camera_days: BTreeSet<chrono::NaiveDate> = super::photo_dates::counted(sources)
        .into_iter()
        .filter(|(_, camera)| *camera)
        .filter_map(|(id, _)| parse(sources[&id].capture_day.as_deref()?))
        .collect();
    let mut year_camera_days = BTreeMap::<i32, usize>::new();
    for day in &camera_days {
        *year_camera_days.entry(day.year()).or_default() += 1;
    }
    let mut year_days = BTreeMap::<i32, usize>::new();
    let mut year_months = BTreeMap::<i32, BTreeSet<u32>>::new();
    for day in &dated {
        *year_days.entry(day.year()).or_default() += 1;
        year_months
            .entry(day.year())
            .or_default()
            .insert(day.month());
    }
    let months = |days: &BTreeSet<String>| {
        days.iter()
            .filter_map(|d| d.get(5..7))
            .collect::<BTreeSet<_>>()
            .len()
    };
    // The year's top place is its home or there is none: when it fails the
    // checks, a runner-up never takes its place. Evening, night and weekend
    // days count twice in its score: that is when people are home.
    let mut chosen = BTreeMap::<(Kind, i32), usize>::new();
    for year in &calendar {
        let of_year = || years.iter().filter(move |((_, y), _)| y == year);
        let home = of_year()
            .filter(|(_, s)| {
                s.days.len() >= HOME_DAYS && s.home_days.len() * 2 >= s.work_days.len()
            })
            .max_by(|a, b| {
                let score = |s: &Year| (s.days.len() + s.home_days.len(), s.days.len());
                score(a.1).cmp(&score(b.1)).then(b.0.0.cmp(&a.0.0))
            })
            .filter(|((i, _), s)| {
                let covered = year_months.get(year).map_or(0, BTreeSet::len);
                let camera = year_camera_days.get(year).copied().unwrap_or(0);
                let recurring = months(&s.days) >= HOME_MONTHS
                    && (s.days.len() * 12 >= HOME_RECURRING_DAYS * covered
                        || (camera > 0
                            && s.days.len() as f64 >= HOME_CAMERA_SHARE * camera as f64));
                let sparse = covered < SPARSE_YEAR_MONTHS
                    && s.days.len() as f64
                        >= HOME_YEAR_SHARE * year_days.get(year).copied().unwrap_or(0) as f64;
                lived_in(*i) && (recurring || sparse)
            })
            .map(|((i, _), _)| *i);
        let Some(home) = home else { continue };
        chosen.insert((Kind::Home, *year), home);
        let work = of_year()
            .filter(|((i, _), s)| {
                *i != home
                    && distance_km(clusters[*i].0, clusters[home].0) <= COMMUTE_KM
                    && s.work_days.len() >= WORK_DAYS
                    && s.work_days.len() * 4 >= s.days.len() * 3
            })
            .max_by(|a, b| {
                a.1.work_days
                    .len()
                    .cmp(&b.1.work_days.len())
                    .then(b.0.0.cmp(&a.0.0))
            })
            .map(|((i, _), _)| *i);
        if let Some(work) = work {
            chosen.insert((Kind::Work, *year), work);
        }
    }
    // Consecutive chosen years at the same cluster form one period; a year
    // without enough photos to choose does not break it.
    let mut out = vec![];
    for kind in [Kind::Home, Kind::Work] {
        let mut run: Option<(usize, Vec<i32>)> = None;
        let mut flush = |run: Option<(usize, Vec<i32>)>| {
            let Some((i, run_years)) = run else { return };
            let mut cited: Vec<(&String, &String)> = run_years
                .iter()
                .flat_map(|y| photos.get(&(i, *y)).into_iter().flatten().copied())
                .collect();
            cited.sort();
            let days: BTreeSet<_> = cited.iter().map(|(d, _)| *d).collect();
            let core: Vec<String> = cited
                .iter()
                .filter(|(_, id)| cores.get(&i).is_some_and(|c| c.contains(*id)))
                .map(|(_, id)| (*id).clone())
                .collect();
            let (Some(first), Some(last)) = (cited.first(), cited.last()) else {
                return;
            };
            out.push(Base {
                kind,
                first: first.0.clone(),
                last: last.0.clone(),
                anchor: clusters[i].0,
                source_ids: cited.iter().map(|(_, id)| (*id).clone()).collect(),
                core_ids: if core.is_empty() {
                    cited.iter().map(|(_, id)| (*id).clone()).collect()
                } else {
                    core
                },
                days: days.len(),
                country: locales[i].0.clone(),
                region: locales[i].1.clone(),
                library_offset,
            });
        };
        for year in &calendar {
            match (chosen.get(&(kind, *year)), run.as_mut()) {
                (Some(i), Some((current, run_years))) if i == current => run_years.push(*year),
                (Some(i), _) => {
                    flush(run.take());
                    run = Some((*i, vec![*year]));
                }
                (None, _) => {}
            }
        }
        flush(run);
    }
    out.sort_by(|a, b| (&a.first, a.kind).cmp(&(&b.first, b.kind)));
    out
}

/// Home and work bases for a set of sources, building their evidence units.
pub fn of_sources(sources: &BTreeMap<String, Asset>) -> Vec<Base> {
    let inventory = crate::model::Inventory {
        format: crate::model::FORMAT.into(),
        run_id: String::new(),
        snapshot: String::new(),
        complete: true,
        coverage: Default::default(),
        assets: sources.values().cloned().collect(),
        issues: vec![],
    };
    bases(sources, &crate::evidence_units::build(&inventory))
}

/// Days on which any of `photos` was taken at the base in its own time of
/// day: working hours on working days for a workplace, evenings, nights and
/// weekends for a home.
pub fn presence_days(
    base: &Base,
    sources: &BTreeMap<String, Asset>,
    photos: &BTreeSet<String>,
) -> BTreeSet<String> {
    base.source_ids
        .iter()
        .filter(|id| photos.contains(*id))
        .filter_map(|id| {
            let asset = sources.get(id)?;
            let day = asset.capture_day.clone()?;
            let local = local_time(asset, base.library_offset)?;
            let working = working_day(&base.country, &base.region, local.date());
            let fits = match base.kind {
                Kind::Work => working && (9..18).contains(&local.hour()),
                Kind::Home => !working || local.hour() >= 19 || local.hour() < 7,
            };
            fits.then_some(day)
        })
        .collect()
}

/// The map site of a base: stable while its first photo stays the same.
pub fn site_id(base: &Base) -> String {
    let first = base
        .source_ids
        .first()
        .map(String::as_str)
        .unwrap_or_default();
    format!(
        "routine-site-{}",
        &crate::model::digest(format!("{VERSION}/{:?}/{first}", base.kind).as_bytes())[..24]
    )
}

/// The homes that bear on `day`: the one whose period holds it, or, between
/// two periods (around a move), the one before and the one after.
pub fn homes_on<'a>(bases: &'a [Base], day: &str) -> Vec<&'a Base> {
    let day = day.get(..10).unwrap_or(day);
    let homes: Vec<_> = bases.iter().filter(|b| b.kind == Kind::Home).collect();
    if let Some(home) = homes
        .iter()
        .find(|b| b.first.as_str() <= day && day <= b.last.as_str())
    {
        return vec![home];
    }
    let before = homes
        .iter()
        .filter(|b| b.last.as_str() < day)
        .max_by(|a, b| a.last.cmp(&b.last));
    let after = homes
        .iter()
        .filter(|b| b.first.as_str() > day)
        .min_by(|a, b| a.first.cmp(&b.first));
    before.into_iter().chain(after).copied().collect()
}

/// Whether a located photo taken on `day` is near that period's home or
/// workplace; `None` when no home is known.
pub fn near_base(bases: &[Base], day: &str, point: [f64; 2]) -> Option<bool> {
    let homes = homes_on(bases, day);
    if homes.is_empty() {
        return None;
    }
    let near = |b: &Base| distance_km(b.anchor, point) <= LOCAL_KM;
    Some(
        homes.into_iter().any(near)
            || bases
                .iter()
                .filter(|b| {
                    b.kind == Kind::Work && b.first.as_str() <= day && day <= b.last.as_str()
                })
                .any(near),
    )
}

/// Whether a photo is local for trips: near that period's home or workplace,
/// or no home is known, so nothing is called a trip without a base to be
/// away from.
pub fn local(bases: &[Base], day: &str, point: [f64; 2]) -> bool {
    near_base(bases, day, point).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Coverage, Inventory, Metadata};
    use chrono::NaiveDate;

    fn asset(id: String, day: NaiveDate, hour: u32, gps: [f64; 2]) -> Asset {
        Asset {
            id,
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: Some(day.format("%Y-%m-%d").to_string()),
            capture_utc: Some(format!(
                "{}T{:02}:00:00Z",
                day.format("%Y-%m-%d"),
                // Shift back by the longitude offset so local time is `hour`.
                (hour + 24 - (gps[1] / 15.0).round() as u32) % 24
            )),
            date_conflict: false,
            gps: Some(gps),
            gps_conflict: false,
            origin: "camera".into(),
        }
    }

    #[test]
    fn homes_and_workplaces_are_found_period_by_period() {
        // Fictional Springfield: home A in 2020-2021, home B in 2022, an
        // office near both, and a trip far away.
        let (a, b, office, far) = ([10.0, 20.0], [10.03, 20.0], [10.0, 20.05], [12.0, 22.0]);
        let mut assets = vec![];
        let start = NaiveDate::from_ymd_opt(2020, 1, 4).unwrap(); // a Saturday
        for week in 0..156 {
            let saturday = start + chrono::Duration::weeks(week);
            let home = if week < 104 { a } else { b };
            assets.push(asset(format!("h{week}"), saturday, 20, home));
            if week % 2 == 0 {
                let tuesday = saturday + chrono::Duration::days(3);
                assets.push(asset(format!("w{week}"), tuesday, 11, office));
            }
        }
        for day in 0..3 {
            let date = NaiveDate::from_ymd_opt(2021, 6, 10 + day).unwrap();
            assets.push(asset(format!("t{day}"), date, 12, far));
        }
        let inventory = Inventory {
            format: crate::model::FORMAT.into(),
            run_id: "test".into(),
            snapshot: "test".into(),
            complete: true,
            coverage: Coverage::default(),
            assets: assets.clone(),
            issues: vec![],
        };
        let units = crate::evidence_units::build(&inventory);
        let sources: BTreeMap<_, _> = assets.into_iter().map(|a| (a.id.clone(), a)).collect();
        let found = bases(&sources, &units);
        let homes: Vec<_> = found.iter().filter(|b| b.kind == Kind::Home).collect();
        assert_eq!(homes.len(), 2, "{found:?}");
        assert_eq!((homes[0].anchor, &homes[0].first[..4]), (a, "2020"));
        assert_eq!((homes[1].anchor, &homes[1].last[..4]), (b, "2022"));
        let work: Vec<_> = found.iter().filter(|b| b.kind == Kind::Work).collect();
        assert_eq!(work.len(), 1);
        assert_eq!(work[0].anchor, office);
        // Near home is local; the far city is not.
        assert!(local(&found, "2021-06-11", [10.1, 20.1]));
        assert!(!local(&found, "2021-06-11", far));
    }

    #[test]
    fn one_holiday_never_becomes_a_home_when_home_photos_have_no_location() {
        // Fictional Examplia: the only located photos are a ten-day holiday,
        // every day photographed in the evening and over two weekends.
        let beach = [15.0, 30.0];
        let start = NaiveDate::from_ymd_opt(2023, 7, 1).unwrap();
        let mut assets: Vec<_> = (0..10)
            .map(|day| {
                asset(
                    format!("v{day}"),
                    start + chrono::Duration::days(day),
                    20,
                    beach,
                )
            })
            .collect();
        // Home photos elsewhere in the year carry no location.
        for week in 0..40 {
            let mut unlocated = asset(
                format!("u{week}"),
                NaiveDate::from_ymd_opt(2023, 1, 7).unwrap() + chrono::Duration::weeks(week),
                20,
                beach,
            );
            unlocated.gps = None;
            assets.push(unlocated);
        }
        let sources: BTreeMap<_, _> = assets.iter().map(|a| (a.id.clone(), a.clone())).collect();
        assert!(of_sources(&sources).is_empty());
        // The same place photographed across the year is a home.
        for week in 0..10 {
            let day = NaiveDate::from_ymd_opt(2023, 9, 2).unwrap() + chrono::Duration::weeks(week);
            let later = asset(format!("l{week}"), day, 20, beach);
            assets.push(later);
        }
        let sources: BTreeMap<_, _> = assets.into_iter().map(|a| (a.id.clone(), a)).collect();
        let found = of_sources(&sources);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, Kind::Home);
    }

    fn unlocated(id: String, day: NaiveDate) -> Asset {
        let mut asset = asset(id, day, 20, [0.0, 0.0]);
        asset.gps = None;
        asset
    }

    #[test]
    fn holidays_at_one_resort_in_different_years_never_become_a_home() {
        // Fictional Examplia: a ten-day holiday at the same resort in two
        // years; the home photos of both years carry no location.
        let resort = [15.0, 30.0];
        let mut assets = vec![];
        for year in [2022, 2023] {
            let start = NaiveDate::from_ymd_opt(year, 7, 1).unwrap();
            for day in 0..10 {
                let date = start + chrono::Duration::days(day);
                assets.push(asset(format!("v{year}-{day}"), date, 20, resort));
            }
            let first = NaiveDate::from_ymd_opt(year, 1, 3).unwrap();
            for week in 0..40 {
                let date = first + chrono::Duration::weeks(week);
                assets.push(unlocated(format!("u{year}-{week}"), date));
            }
        }
        let sources: BTreeMap<_, _> = assets.into_iter().map(|a| (a.id.clone(), a)).collect();
        let found = of_sources(&sources);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn a_runner_up_never_becomes_home_when_the_top_place_is_a_stay() {
        // Fictional Springfield 2023: a month-long stay is the year's top
        // place but too short to be lived in; a place photographed on a few
        // evenings across the year must not take its place.
        let (stay, other) = ([15.0, 30.0], [10.0, 20.0]);
        let mut assets = vec![];
        let start = NaiveDate::from_ymd_opt(2023, 5, 1).unwrap();
        for day in 0..30 {
            let date = start + chrono::Duration::days(day);
            assets.push(asset(format!("s{day}"), date, 20, stay));
        }
        let first = NaiveDate::from_ymd_opt(2023, 1, 7).unwrap();
        for month in 0..12 {
            let date = first + chrono::Duration::weeks(month * 4);
            assets.push(asset(format!("o{month}"), date, 20, other));
        }
        let sources: BTreeMap<_, _> = assets.into_iter().map(|a| (a.id.clone(), a)).collect();
        let found = of_sources(&sources);
        assert!(found.iter().all(|b| b.kind != Kind::Home), "{found:?}");
    }

    #[test]
    fn a_home_stays_home_when_received_pictures_fill_most_days() {
        // Fictional Springfield 2023: home photographed on Saturday evenings,
        // while received pictures and screenshots without a location arrive
        // on nearly every day of the year.
        let home = [10.0, 20.0];
        let mut assets = vec![];
        let first = NaiveDate::from_ymd_opt(2023, 1, 7).unwrap();
        for week in 0..50 {
            let date = first + chrono::Duration::weeks(week);
            assets.push(asset(format!("h{week}"), date, 20, home));
        }
        let start = NaiveDate::from_ymd_opt(2023, 1, 2).unwrap();
        for day in 0..360 {
            let date = start + chrono::Duration::days(day);
            assets.push(unlocated(format!("r{day}"), date));
        }
        let sources: BTreeMap<_, _> = assets.into_iter().map(|a| (a.id.clone(), a)).collect();
        let found = of_sources(&sources);
        let homes: Vec<_> = found.iter().filter(|b| b.kind == Kind::Home).collect();
        assert_eq!(homes.len(), 1, "{found:?}");
        assert_eq!(homes[0].anchor, home);
    }

    #[test]
    fn a_resort_stay_never_becomes_home_among_received_pictures() {
        // Fictional Examplia: a two-week stay across a month boundary, every
        // evening photographed, in two years; the rest of each year is
        // received pictures without a location on most days.
        let resort = [15.0, 30.0];
        let mut assets = vec![];
        for year in [2022, 2023] {
            let start = NaiveDate::from_ymd_opt(year, 7, 24).unwrap();
            for day in 0..14 {
                let date = start + chrono::Duration::days(day);
                assets.push(asset(format!("v{year}-{day}"), date, 20, resort));
            }
            let first = NaiveDate::from_ymd_opt(year, 1, 2).unwrap();
            for day in 0..360 {
                let date = first + chrono::Duration::days(day);
                assets.push(unlocated(format!("r{year}-{day}"), date));
            }
        }
        let sources: BTreeMap<_, _> = assets.into_iter().map(|a| (a.id.clone(), a)).collect();
        let found = of_sources(&sources);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn a_few_family_visits_over_the_year_are_not_a_home() {
        // Fictional Springfield relatives visited for three days in March,
        // August and December; home photos carry no location.
        let family = [12.0, 24.0];
        let mut assets = vec![];
        for (month, day) in [(3, 8), (8, 9), (12, 20)] {
            let start = NaiveDate::from_ymd_opt(2022, month, day).unwrap();
            for offset in 0..3 {
                let date = start + chrono::Duration::days(offset);
                assets.push(asset(format!("f{month}-{offset}"), date, 20, family));
            }
        }
        let first = NaiveDate::from_ymd_opt(2022, 1, 2).unwrap();
        for day in 0..360 {
            let date = first + chrono::Duration::days(day);
            assets.push(unlocated(format!("r{day}"), date));
        }
        let sources: BTreeMap<_, _> = assets.into_iter().map(|a| (a.id.clone(), a)).collect();
        let found = of_sources(&sources);
        assert!(found.iter().all(|b| b.kind != Kind::Home), "{found:?}");
    }

    /// A picture received from someone else: dated only by its sidecar.
    fn received(id: String, day: NaiveDate) -> Asset {
        let mut asset = unlocated(id, day);
        asset.metadata.values.push(crate::model::EvidenceValue {
            source: "sidecar".into(),
            field: "capture_utc".into(),
            value: serde_json::json!(asset.capture_utc.clone()),
        });
        asset
    }

    #[test]
    fn someone_who_takes_few_photos_keeps_their_home() {
        // Fictional Springfield, two years: 25 camera days a year, 8 of them
        // at home over several months, the rest unlocated; received pictures
        // on most days.
        let home = [10.0, 20.0];
        let mut assets = vec![];
        for year in [2022, 2023] {
            for (i, month) in [1, 2, 4, 5, 7, 8, 10, 11].iter().enumerate() {
                let date = NaiveDate::from_ymd_opt(year, *month, 6).unwrap();
                assets.push(asset(format!("h{year}-{i}"), date, 20, home));
            }
            for i in 0..17 {
                let date =
                    NaiveDate::from_ymd_opt(year, 1, 9).unwrap() + chrono::Duration::days(i * 20);
                assets.push(unlocated(format!("c{year}-{i}"), date));
            }
            for day in 0..300 {
                let date =
                    NaiveDate::from_ymd_opt(year, 1, 2).unwrap() + chrono::Duration::days(day);
                assets.push(received(format!("r{year}-{day}"), date));
            }
        }
        let sources: BTreeMap<_, _> = assets.into_iter().map(|a| (a.id.clone(), a)).collect();
        let found = of_sources(&sources);
        let homes: Vec<_> = found.iter().filter(|b| b.kind == Kind::Home).collect();
        assert!(homes.iter().any(|h| h.anchor == home), "{found:?}");
    }

    #[test]
    fn family_visits_among_many_camera_days_are_not_a_home() {
        // Fictional Examplia relatives visited for four days in March, July
        // and November; 130 other camera days at home carry no location.
        let family = [12.0, 24.0];
        let mut assets = vec![];
        for (month, day) in [(3, 8), (7, 9), (11, 3)] {
            let start = NaiveDate::from_ymd_opt(2022, month, day).unwrap();
            for offset in 0..4 {
                let date = start + chrono::Duration::days(offset);
                assets.push(asset(format!("f{month}-{offset}"), date, 20, family));
            }
        }
        for i in 0..130 {
            let date =
                NaiveDate::from_ymd_opt(2022, 1, 2).unwrap() + chrono::Duration::days(i * 2 + 1);
            assets.push(unlocated(format!("c{i}"), date));
        }
        let sources: BTreeMap<_, _> = assets.into_iter().map(|a| (a.id.clone(), a)).collect();
        let found = of_sources(&sources);
        assert!(found.iter().all(|b| b.kind != Kind::Home), "{found:?}");
    }

    #[test]
    fn a_move_keeps_the_new_home_until_the_library_ends() {
        // Fictional Springfield: home A until mid-2023, then home B until the
        // library ends in March 2024; received pictures on most days.
        let (a, b) = ([10.0, 20.0], [10.2, 20.2]);
        let mut assets = vec![];
        let first = NaiveDate::from_ymd_opt(2022, 1, 1).unwrap(); // a Saturday
        let moved = NaiveDate::from_ymd_opt(2023, 7, 1).unwrap();
        let end = NaiveDate::from_ymd_opt(2024, 3, 30).unwrap();
        let mut date = first;
        let mut week = 0;
        while date <= end {
            let home = if date < moved { a } else { b };
            assets.push(asset(format!("h{week}"), date, 20, home));
            date += chrono::Duration::weeks(1);
            week += 1;
        }
        let mut date = first;
        while date <= end {
            assets.push(unlocated(format!("r{date}"), date));
            date += chrono::Duration::days(1);
        }
        let sources: BTreeMap<_, _> = assets.into_iter().map(|a| (a.id.clone(), a)).collect();
        let found = of_sources(&sources);
        let homes: Vec<_> = found.iter().filter(|b| b.kind == Kind::Home).collect();
        let last = homes.last().expect("a home");
        assert_eq!((last.anchor, &last.last[..7]), (b, "2024-03"), "{found:?}");
        assert!(homes.iter().any(|h| h.anchor == a), "{found:?}");
        assert_eq!(homes_on(&found, "2024-02-10")[0].anchor, b);
    }

    #[test]
    fn the_weekend_follows_the_place_and_the_date() {
        use chrono::{NaiveDate, Weekday::*};
        let on = |y, m, d| Some(NaiveDate::from_ymd_opt(y, m, d).unwrap());
        assert_eq!(
            weekend("United Arab Emirates", "", on(2019, 5, 1)),
            &[Fri, Sat]
        );
        assert_eq!(
            weekend("United Arab Emirates", "", on(2023, 5, 1)),
            &[Sat, Sun]
        );
        assert_eq!(weekend("Saudi Arabia", "", on(2010, 5, 1)), &[Thu, Fri]);
        assert_eq!(weekend("Saudi Arabia", "", on(2020, 5, 1)), &[Fri, Sat]);
        assert_eq!(weekend("Brunei", "", on(2020, 5, 1)), &[Fri, Sun]);
        assert_eq!(weekend("Malaysia", "Kedah", on(2020, 5, 1)), &[Fri, Sat]);
        assert_eq!(weekend("Malaysia", "Selangor", on(2020, 5, 1)), &[Sat, Sun]);
        assert_eq!(weekend("Malaysia", "Johor", on(2020, 5, 1)), &[Fri, Sat]);
        assert_eq!(weekend("Malaysia", "Johor", on(2026, 5, 1)), &[Sat, Sun]);
        assert_eq!(weekend("Nepal", "", None), &[Sat]);
        assert_eq!(weekend("", "", None), &[Sat, Sun]);
    }
}
