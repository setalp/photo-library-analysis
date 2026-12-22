//! Important dates from how busy the library is, not from any text: dates
//! that come back year after year (birthdays, anniversaries) and one-off days
//! far busier than any other (a major family event).
//!
//! These are patterns, never facts about what happened. A recurring date is
//! named only with a person who is in its photos, or when it matches a date
//! of birth on the owner's documents; a big event is only ever "a major
//! event", never a named kind of occasion.
//!
//! Each photo is camera-dated, dated only by its upload sidecar (a received,
//! saved or uploaded picture carries the day it arrived), or not dated by
//! anything pictured (screenshots, scans). Screenshots and scans never count.
//! Sidecar photos sharing one exact instant carry a date typed in by hand and
//! never count either: `UPLOAD_BATCH` of them on any second, or only
//! `TYPED_BATCH` on a whole quarter hour (midnight in any timezone), the
//! instant date-entry tools fill in.
//!
//! Received pictures mark a day (an anniversary's shared photos), but pictures
//! that arrive on the same day every year (holiday greetings) would make it
//! look yearly, so a yearly date must also be busy on camera photos alone in
//! at least half of its years. A batch of sidecar photos outnumbering the
//! camera's that day never makes a major event, so a day of scanning or
//! uploading old pictures is not one. Years are counted by occasion: one
//! celebration across New Year's midnight is one year, for the date and for
//! the people in it.
use crate::model::Asset;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Timelike};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "photo-dates-v1";
/// A day is busy with at least this many photos and this many times the
/// usual number for a photo day in the month around it.
const BUSY_PHOTOS: usize = 4;
const BUSY_FACTOR: f64 = 3.0;
/// Days either side counted as the same yearly date (parties move).
const SLACK_DAYS: i64 = 1;
/// A yearly date needs busy days in this many years, and that many more than
/// chance by `MIN_Z` standard deviations. 366 dates are tested, so the bar
/// is high.
const MIN_YEARS: usize = 5;
const MIN_Z: f64 = 3.0;
/// A person is tied to a yearly date when in its busy photos in this many
/// different years.
const PERSON_YEARS: usize = 3;
/// A major event: consecutive days each with this many times the library's
/// usual photo-day count (and at least `EVENT_MIN` photos).
const EVENT_FACTOR: f64 = 50.0;
const EVENT_MIN: usize = 100;
/// At most this many major events are reported, largest first.
const MAX_EVENTS: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct Yearly {
    /// Middle of the window, as (month, day) in a leap year.
    pub month: u32,
    pub day: u32,
    /// Busy days inside the window, across years.
    pub busy_days: Vec<String>,
    pub years: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub first: String,
    pub last: String,
    /// The busiest day.
    pub peak: String,
    pub photos: usize,
}

fn parse(day: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(day.get(..10)?, "%Y-%m-%d").ok()
}

/// Sidecar-dated photos on one day are an upload or scanning batch when
/// there are at least this many and more than that day's camera-dated photos.
/// The same number of them sharing one exact second carry a date typed in by
/// hand (old prints given "1 January" of a year), not any day at all.
const UPLOAD_BATCH: usize = 20;
/// Sidecar photos sharing an instant on a whole quarter hour (seconds zero,
/// minutes a multiple of 15: midnight or a round hour in any timezone) are a
/// typed-in date from this many. Real arrivals land on scattered seconds, so
/// even a few on one round instant are a date someone entered.
const TYPED_BATCH: usize = 5;

/// Whether a UTC instant falls exactly on a whole quarter hour.
fn whole_quarter(instant: &str) -> bool {
    DateTime::parse_from_rfc3339(instant)
        .is_ok_and(|t| t.second() == 0 && t.nanosecond() == 0 && t.minute().is_multiple_of(15))
}

/// How a photo's day was recorded.
#[derive(PartialEq)]
enum Dated {
    /// By the camera, or with nothing to say otherwise.
    Taken,
    /// Only by its upload sidecar: a received, saved or scanned image
    /// carries the day it was received, saved or uploaded.
    Sidecar,
    /// A screenshot or a scan: never the day of anything pictured.
    Never,
}

fn dated(asset: &Asset) -> Dated {
    let values = &asset.metadata.values;
    let camera_time = values
        .iter()
        .any(|v| v.source == "exif" && matches!(v.field.as_str(), "capture_local" | "capture_utc"));
    let sidecar_only = !camera_time
        && values
            .iter()
            .any(|v| v.source != "exif" && v.field == "capture_utc");
    let scanned = values
        .iter()
        .filter(|v| {
            matches!(
                v.field.as_str(),
                "camera_make" | "camera_model" | "software"
            )
        })
        .filter_map(|v| v.value.as_str())
        .any(|text| text.to_lowercase().contains("scan"));
    if scanned || asset.origin == "possible_screenshot" {
        Dated::Never
    } else if sidecar_only {
        Dated::Sidecar
    } else {
        Dated::Taken
    }
}

/// Photos whose date was typed in by hand: sidecar-dated photos sharing one
/// exact instant, `UPLOAD_BATCH` of them on any second or `TYPED_BATCH` on a
/// whole quarter hour (old prints given "1 January" of a year). Their day is
/// not the day of anything pictured, nor their year.
pub fn typed_in(sources: &BTreeMap<String, Asset>) -> BTreeSet<String> {
    let mut instants = BTreeMap::<&str, Vec<&str>>::new();
    for asset in sources.values().filter(|a| dated(a) == Dated::Sidecar) {
        if let Some(at) = asset.capture_utc.as_deref() {
            instants.entry(at).or_default().push(&asset.id);
        }
    }
    instants
        .into_iter()
        .filter(|(at, ids)| {
            ids.len()
                >= if whole_quarter(at) {
                    TYPED_BATCH
                } else {
                    UPLOAD_BATCH
                }
        })
        .flat_map(|(_, ids)| ids)
        .map(str::to_owned)
        .collect()
}

/// A camera's photos are dated by a reset clock when they start on a
/// 1 January, the default most cameras fall back to, with nothing from that
/// camera in the `RESET_GAP_DAYS` before; end within `RESET_RUN_DAYS` of it;
/// and are followed by a gap of at least `RESET_GAP_DAYS` and then more of
/// its photos. The run is then dated long before the camera's real use. A
/// camera also used in the weeks before New Year is never reset, nor one with
/// such runs in two years or more: a reset clock falls back to the same
/// default, so that is a camera taken out on New Year's Day. Phones set their
/// own clocks, so this is mostly old cameras.
const RESET_GAP_DAYS: i64 = 180;
const RESET_RUN_DAYS: i64 = 31;

/// Photos dated by a camera whose clock had been reset (see `RESET_GAP_DAYS`):
/// their day is not when they were taken.
pub fn clock_resets(sources: &BTreeMap<String, Asset>) -> BTreeSet<String> {
    let mut cameras = BTreeMap::<(&str, &str), Vec<(NaiveDate, &str)>>::new();
    for asset in sources.values().filter(|a| !a.date_conflict) {
        if dated(asset) != Dated::Taken {
            continue;
        }
        let Some(day) = asset.capture_day.as_deref().and_then(parse) else {
            continue;
        };
        let exif = |field: &str| {
            asset
                .metadata
                .values
                .iter()
                .find(|v| v.source == "exif" && v.field == field)
                .and_then(|v| v.value.as_str())
        };
        let Some(model) = exif("camera_model") else {
            continue;
        };
        let make = exif("camera_make").unwrap_or_default();
        cameras
            .entry((make, model))
            .or_default()
            .push((day, &asset.id));
    }
    let mut reset = BTreeSet::new();
    for photos in cameras.values_mut() {
        photos.sort();
        let mut runs = vec![];
        let mut i = 0;
        while i < photos.len() {
            let start = photos[i].0;
            let new_year = start.month() == 1 && start.day() == 1;
            let alone = i == 0 || (start - photos[i - 1].0).num_days() >= RESET_GAP_DAYS;
            if !(new_year && alone) {
                i += 1;
                continue;
            }
            let mut end = i;
            while photos
                .get(end + 1)
                .is_some_and(|(day, _)| (*day - photos[end].0).num_days() < RESET_GAP_DAYS)
            {
                end += 1;
            }
            if end + 1 < photos.len() && (photos[end].0 - start).num_days() <= RESET_RUN_DAYS {
                runs.push(i..=end);
            }
            i = end + 1;
        }
        let years: BTreeSet<i32> = runs
            .iter()
            .map(|run| photos[*run.start()].0.year())
            .collect();
        if years.len() == 1 {
            for run in runs {
                reset.extend(photos[run].iter().map(|(_, id)| (*id).to_owned()));
            }
        }
    }
    reset
}

/// The photos the day counts use, each with whether its camera dated it:
/// screenshots, scans, dates typed in by hand and dates from a reset camera
/// clock are left out.
pub fn counted(sources: &BTreeMap<String, Asset>) -> BTreeMap<String, bool> {
    let typed = typed_in(sources);
    let reset = clock_resets(sources);
    sources
        .values()
        .filter(|a| !a.date_conflict && a.capture_day.as_deref().and_then(parse).is_some())
        .filter(|a| !reset.contains(&a.id))
        .filter_map(|asset| match dated(asset) {
            Dated::Taken => Some((asset.id.clone(), true)),
            Dated::Sidecar if !typed.contains(&asset.id) => Some((asset.id.clone(), false)),
            _ => None,
        })
        .collect()
}

/// Photos per day by how they were dated: camera-dated, and dated only by
/// their sidecar.
fn split_counts(
    sources: &BTreeMap<String, Asset>,
) -> (BTreeMap<NaiveDate, usize>, BTreeMap<NaiveDate, usize>) {
    let mut taken = BTreeMap::<NaiveDate, usize>::new();
    let mut sidecar = BTreeMap::<NaiveDate, usize>::new();
    for (id, camera) in counted(sources) {
        let Some(day) = sources[&id].capture_day.as_deref().and_then(parse) else {
            continue;
        };
        *if camera { &mut taken } else { &mut sidecar }
            .entry(day)
            .or_default() += 1;
    }
    (taken, sidecar)
}

/// Photos per day for yearly dates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DayCounts {
    /// Camera-dated and sidecar-dated photos: photos received or saved on a
    /// day mark it too (an anniversary's shared pictures).
    pub all: BTreeMap<NaiveDate, usize>,
    /// Camera-dated photos only.
    pub taken: BTreeMap<NaiveDate, usize>,
}

/// Photos per day for yearly dates, all of them and the camera's alone.
pub fn day_counts(sources: &BTreeMap<String, Asset>) -> DayCounts {
    let (taken, sidecar) = split_counts(sources);
    let mut all = taken.clone();
    for (day, n) in sidecar {
        *all.entry(day).or_default() += n;
    }
    DayCounts { all, taken }
}

/// Photos per day for major events: an upload or scanning batch (sidecar
/// photos outnumbering the camera's that day) does not make a day busy, so a
/// day spent scanning or uploading old pictures is never a major event.
pub fn event_counts(sources: &BTreeMap<String, Asset>) -> BTreeMap<NaiveDate, usize> {
    let (mut counts, sidecar) = split_counts(sources);
    for (day, n) in sidecar {
        let camera = counts.get(&day).copied().unwrap_or(0);
        if n < UPLOAD_BATCH || n <= camera {
            *counts.entry(day).or_default() += n;
        }
    }
    counts
}

fn median(mut values: Vec<usize>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    Some(if values.len().is_multiple_of(2) {
        (values[mid - 1] + values[mid]) as f64 / 2.0
    } else {
        values[mid] as f64
    })
}

/// Days far busier than the photo days in the month around them.
fn busy_days(counts: &BTreeMap<NaiveDate, usize>) -> BTreeSet<NaiveDate> {
    counts
        .iter()
        .filter(|(day, n)| {
            let around: Vec<usize> = counts
                .range(**day - Duration::days(30)..=**day + Duration::days(30))
                .filter(|(d, _)| (**d - **day).num_days().abs() > 3)
                .map(|(_, n)| *n)
                .collect();
            around.len() >= 3
                && **n >= BUSY_PHOTOS
                && median(around).is_some_and(|m| **n as f64 >= BUSY_FACTOR * m)
        })
        .map(|(day, _)| *day)
        .collect()
}

/// The same month and day in a leap year, so 29 February has a place.
fn in_leap_year(day: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(2000, day.month(), day.day()).unwrap_or(day)
}

/// The year of the occasion a busy day belongs to, for a yearly date centred
/// in `center_month`. A window around New Year holds late December and early
/// January: one celebration across midnight is one year, not two.
fn occasion_year(day: NaiveDate, center_month: u32) -> i32 {
    match (day.month(), center_month) {
        (12, 1) => day.year() + 1,
        (1, 12) => day.year() - 1,
        _ => day.year(),
    }
}

/// Dates that are busy in clearly more years than chance, one per window,
/// and busy on camera photos alone in at least half of those years: pictures
/// received on the same day every year (holiday greetings) do not make a
/// yearly date, though they may fill in a year of one.
pub fn yearly(counts: &DayCounts) -> Vec<Yearly> {
    let busy = busy_days(&counts.all);
    let camera_busy = busy_days(&counts.taken);
    let mut per_year = BTreeMap::<i32, usize>::new();
    for day in &busy {
        *per_year.entry(day.year()).or_default() += 1;
    }
    // Chance that a window of this width holds a busy day, year by year.
    let width = (2 * SLACK_DAYS + 1) as f64;
    let chances: Vec<f64> = per_year
        .values()
        .map(|n| (*n as f64 * width / 365.0).min(1.0))
        .collect();
    let expected: f64 = chances.iter().sum();
    let spread = chances.iter().map(|p| p * (1.0 - p)).sum::<f64>().sqrt();
    let mut scored = vec![];
    let mut day = NaiveDate::from_ymd_opt(2000, 1, 1).unwrap();
    while day.year() == 2000 {
        let in_window = |b: &&NaiveDate| {
            let gap = (in_leap_year(**b) - day).num_days().rem_euclid(366);
            gap.min(366 - gap) <= SLACK_DAYS
        };
        let inside: Vec<&NaiveDate> = busy.iter().filter(in_window).collect();
        let years: BTreeSet<i32> = inside
            .iter()
            .map(|d| occasion_year(**d, day.month()))
            .collect();
        let camera_years: BTreeSet<i32> = camera_busy
            .iter()
            .filter(in_window)
            .map(|d| occasion_year(*d, day.month()))
            .collect();
        let z = if spread > 0.0 {
            (years.len() as f64 - expected) / spread
        } else {
            0.0
        };
        if years.len() >= MIN_YEARS && z >= MIN_Z && camera_years.len() * 2 >= years.len() {
            scored.push((z, day, inside, years.len()));
        }
        day += Duration::days(1);
    }
    // Neighbouring dates share busy days: keep the best of each run.
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut kept: Vec<Yearly> = vec![];
    for (_, day, inside, years) in scored {
        let near = kept.iter().any(|k| {
            let other = NaiveDate::from_ymd_opt(2000, k.month, k.day).unwrap();
            let gap = (day - other).num_days().rem_euclid(366);
            gap.min(366 - gap) <= 2 * SLACK_DAYS
        });
        if !near {
            kept.push(Yearly {
                month: day.month(),
                day: day.day(),
                busy_days: inside.iter().map(|d| d.to_string()).collect(),
                years,
            });
        }
    }
    kept.sort_by_key(|k| (k.month, k.day));
    kept
}

/// Runs of days far busier than the library's usual photo day, largest first.
pub fn events(counts: &BTreeMap<NaiveDate, usize>) -> Vec<Event> {
    let Some(usual) = median(counts.values().copied().collect()) else {
        return vec![];
    };
    let bar = (EVENT_FACTOR * usual).max(EVENT_MIN as f64);
    let mut runs: Vec<Vec<(NaiveDate, usize)>> = vec![];
    for (day, n) in counts.iter().filter(|(_, n)| **n as f64 >= bar) {
        match runs.last_mut() {
            Some(run)
                if run
                    .last()
                    .is_some_and(|(d, _)| *day - *d == Duration::days(1)) =>
            {
                run.push((*day, *n))
            }
            _ => runs.push(vec![(*day, *n)]),
        }
    }
    let mut out: Vec<Event> = runs
        .into_iter()
        .map(|run| {
            let peak = run
                .iter()
                .max_by_key(|(d, n)| (*n, std::cmp::Reverse(*d)))
                .unwrap()
                .0;
            Event {
                first: run[0].0.to_string(),
                last: run[run.len() - 1].0.to_string(),
                peak: peak.to_string(),
                photos: run.iter().map(|(_, n)| n).sum(),
            }
        })
        .collect();
    out.sort_by(|a, b| b.photos.cmp(&a.photos).then(a.first.cmp(&b.first)));
    out
}

/// Close people present in at least half of a date's years before it reads
/// as a shared occasion (a holiday, a festival, a yearly family trip) rather
/// than one person's date.
const SHARED_PEOPLE: usize = 3;

/// Of `close` people (id to their photo days), the one in a yearly date's
/// busy photos in the most years, when that is at least `PERSON_YEARS`.
/// None when `SHARED_PEOPLE` or more of them are there in most of its years:
/// a date everyone gathers on is not one person's birthday or anniversary.
/// No holiday calendar is used, so this works for any country or faith.
pub fn person_of<'a>(
    date: &Yearly,
    close: &'a BTreeMap<String, BTreeSet<String>>,
) -> Option<(&'a String, usize)> {
    let present: Vec<(&String, usize)> = close
        .iter()
        .map(|(id, days)| {
            let years: BTreeSet<i32> = date
                .busy_days
                .iter()
                .filter(|d| days.contains(*d))
                .filter_map(|d| parse(d))
                .map(|d| occasion_year(d, date.month))
                .collect();
            (id, years.len())
        })
        .collect();
    let gathered = present
        .iter()
        .filter(|(_, n)| *n * 2 >= date.years && *n >= PERSON_YEARS)
        .count();
    if gathered >= SHARED_PEOPLE {
        return None;
    }
    present
        .into_iter()
        .filter(|(_, n)| *n >= PERSON_YEARS)
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))
}

/// Of `close` people, those with photos on an event's days.
pub fn people_at<'a>(
    event: &Event,
    close: &'a BTreeMap<String, BTreeSet<String>>,
) -> Vec<&'a String> {
    close
        .iter()
        .filter(|(_, days)| {
            days.iter()
                .any(|d| event.first.as_str() <= d.as_str() && d.as_str() <= event.last.as_str())
        })
        .map(|(id, _)| id)
        .collect()
}

pub fn max_events() -> usize {
    MAX_EVENTS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(id: &str, day: &str, exif_time: bool, software: Option<&str>) -> Asset {
        let mut metadata = crate::model::Metadata::default();
        if exif_time {
            metadata.add("exif", "capture_local", format!("{day}T12:00:00"));
        }
        if let Some(software) = software {
            metadata.add("exif", "software", software);
        }
        metadata.add("takeout", "capture_utc", format!("{day}T12:00:00Z"));
        Asset {
            id: id.into(),
            kind: "still".into(),
            copies: vec![],
            metadata,
            capture_day: Some(day.into()),
            capture_utc: Some(format!("{day}T12:00:00Z")),
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "unknown".into(),
        }
    }

    fn camera(id: &str, day: &str, model: &str) -> Asset {
        let mut asset = photo(id, day, true, None);
        asset.metadata.add("exif", "camera_model", model);
        asset
    }

    #[test]
    fn a_reset_camera_clock_is_told_from_a_real_new_year() {
        let mut sources = BTreeMap::new();
        let mut add = |asset: Asset| {
            sources.insert(asset.id.clone(), asset);
        };
        // Reset: New Year's Day of 2004, then nothing until 2006.
        for n in 0..10 {
            add(camera(&format!("reset-{n}"), "2004-01-01", "Snapper 1"));
        }
        add(camera("reset-next-day", "2004-01-03", "Snapper 1"));
        add(camera("real-use", "2006-04-22", "Snapper 1"));
        // A real New Year: the same camera took photos in December too.
        add(camera("december", "2012-12-19", "Snapper 2"));
        add(camera("new-year", "2013-01-01", "Snapper 2"));
        add(camera("later", "2013-08-27", "Snapper 2"));
        // A camera's only photo says nothing about its clock.
        add(camera("only", "1999-01-01", "Snapper 3"));
        // A long first run from 1 January is a camera bought then.
        add(camera("bought", "2016-01-01", "Snapper 4"));
        add(camera("used", "2016-03-02", "Snapper 4"));
        add(camera("stored", "2017-06-11", "Snapper 4"));
        // Taken out on New Year's Day only, year after year.
        for year in 2001..2005 {
            add(camera(
                &format!("party-{year}"),
                &format!("{year}-01-01"),
                "Snapper 5",
            ));
        }
        let reset = clock_resets(&sources);
        let mut expected: BTreeSet<String> = (0..10).map(|n| format!("reset-{n}")).collect();
        expected.insert("reset-next-day".into());
        assert_eq!(reset, expected);
        let counted = counted(&sources);
        assert!(!counted.contains_key("reset-0") && counted.contains_key("new-year"));
    }

    #[test]
    fn a_day_spent_scanning_old_prints_is_not_a_major_event() {
        let mut sources = BTreeMap::new();
        let add = |sources: &mut BTreeMap<String, Asset>, asset: Asset| {
            sources.insert(asset.id.clone(), asset);
        };
        // Two camera photos every third day for three years.
        let start = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
        for n in 0..365 {
            let day = (start + Duration::days(3 * n)).to_string();
            for k in 0..2 {
                add(&mut sources, photo(&format!("c{n}-{k}"), &day, true, None));
            }
        }
        // Old prints scanned and uploaded on one day: dated only by the
        // upload sidecar, or by scanning software.
        for k in 0..300 {
            add(
                &mut sources,
                at(
                    photo(&format!("s{k}"), "2021-05-08", false, None),
                    &format!("2021-05-08T14:{:02}:{:02}Z", k / 60, k % 60),
                ),
            );
            add(
                &mut sources,
                photo(
                    &format!("v{k}"),
                    "2021-05-09",
                    true,
                    Some("Fiction Scan 2.1"),
                ),
            );
        }
        let counts = event_counts(&sources);
        assert!(events(&counts).is_empty(), "{:?}", events(&counts));
        // A real camera day of the same size is still an event.
        for k in 0..300 {
            add(
                &mut sources,
                photo(&format!("e{k}"), "2022-08-20", true, None),
            );
        }
        let found = events(&event_counts(&sources));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].peak, "2022-08-20");
        // A few received photos (no camera time) on a camera day still count.
        let before = event_counts(&sources)[&parse("2022-08-20").unwrap()];
        for k in 0..5 {
            add(
                &mut sources,
                at(
                    photo(&format!("r{k}"), "2022-08-20", false, None),
                    &format!("2022-08-20T12:00:{:02}Z", 3 * k + 1),
                ),
            );
        }
        assert_eq!(
            event_counts(&sources)[&parse("2022-08-20").unwrap()],
            before + 5
        );
    }

    fn at(mut asset: Asset, utc: &str) -> Asset {
        asset.capture_utc = Some(utc.into());
        asset
    }

    #[test]
    fn photos_received_on_a_day_mark_it_but_a_typed_in_date_does_not() {
        let mut sources = BTreeMap::new();
        // A batch of photos received on one day (seconds apart): they mark
        // the day for yearly dates, though not a major event on their own.
        for k in 0..100 {
            let a = at(
                photo(&format!("r{k}"), "2018-09-23", false, None),
                &format!("2018-09-23T09:{:02}:{:02}Z", k / 60, k % 60),
            );
            sources.insert(a.id.clone(), a);
        }
        let day = parse("2018-09-23").unwrap();
        assert_eq!(day_counts(&sources).all[&day], 100);
        assert!(!event_counts(&sources).contains_key(&day));
        // Old prints all given one hand-typed instant: no day at all.
        for k in 0..50 {
            let a = at(
                photo(&format!("p{k}"), "2001-01-01", false, None),
                "2001-01-01T00:00:00Z",
            );
            sources.insert(a.id.clone(), a);
        }
        let typed = parse("2001-01-01").unwrap();
        assert!(!day_counts(&sources).all.contains_key(&typed));
        assert!(!event_counts(&sources).contains_key(&typed));
    }

    /// Counts of camera-dated photos only.
    fn counts(days: &[(String, usize)]) -> DayCounts {
        let all: BTreeMap<NaiveDate, usize> =
            days.iter().map(|(d, n)| (parse(d).unwrap(), *n)).collect();
        DayCounts {
            taken: all.clone(),
            all,
        }
    }

    fn add(sources: &mut BTreeMap<String, Asset>, asset: Asset) {
        sources.insert(asset.id.clone(), asset);
    }

    /// Two camera photos every third day for about ten years from 2010.
    fn camera_background(sources: &mut BTreeMap<String, Asset>) {
        let start = NaiveDate::from_ymd_opt(2010, 1, 1).unwrap();
        for n in 0..1200 {
            let day = (start + Duration::days(3 * n)).to_string();
            for k in 0..2 {
                add(sources, photo(&format!("c{n}-{k}"), &day, true, None));
            }
        }
    }

    #[test]
    fn pictures_received_every_holiday_are_not_a_yearly_date_but_fill_in_an_anniversary() {
        let mut sources = BTreeMap::new();
        camera_background(&mut sources);
        // Greeting pictures received on a public holiday every year, each
        // arriving on its own second: busy every year, but not on the camera.
        for year in 2010..2020 {
            for k in 0..20 {
                add(
                    &mut sources,
                    at(
                        photo(
                            &format!("g{year}-{k}"),
                            &format!("{year}-01-01"),
                            false,
                            None,
                        ),
                        &format!("{year}-01-01T08:{k:02}:17Z"),
                    ),
                );
            }
        }
        // An anniversary photographed on the camera most years, a day either
        // way; one year its photos are a batch received from others instead.
        for year in 2010..2019 {
            let shift = [0, 1, -1][year as usize % 3];
            let day = NaiveDate::from_ymd_opt(year, 10, 5).unwrap() + Duration::days(shift);
            for k in 0..30 {
                add(
                    &mut sources,
                    photo(&format!("a{year}-{k}"), &day.to_string(), true, None),
                );
            }
        }
        for k in 0..250 {
            add(
                &mut sources,
                at(
                    photo(&format!("b{k}"), "2019-10-05", false, None),
                    &format!("2019-10-05T10:{:02}:{:02}Z", 10 + k / 120, k % 120 / 2),
                ),
            );
        }
        let found = yearly(&day_counts(&sources));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].month, found[0].day, found[0].years), (10, 5, 10));
    }

    #[test]
    fn a_few_photos_typed_in_on_a_round_instant_do_not_mark_a_day() {
        let mut sources = BTreeMap::new();
        let mut batch = |id: &str, n: usize, instant: &str| {
            for k in 0..n {
                add(
                    &mut sources,
                    at(
                        photo(&format!("{id}{k}"), &instant[..10], false, None),
                        instant,
                    ),
                );
            }
        };
        // Prints given a typed-in date: midnight in a UTC-04:00 zone.
        batch("t", 6, "2015-06-01T04:00:00Z");
        // A few received together on a real, scattered second, and fewer than
        // the limit on a round instant, still mark their days.
        batch("r", 6, "2015-07-03T04:07:31Z");
        batch("q", 4, "2015-08-04T10:45:00Z");
        let counts = day_counts(&sources);
        assert!(!counts.all.contains_key(&parse("2015-06-01").unwrap()));
        assert_eq!(counts.all[&parse("2015-07-03").unwrap()], 6);
        assert_eq!(counts.all[&parse("2015-08-04").unwrap()], 4);
        assert!(counts.taken.is_empty());
        assert!(!event_counts(&sources).contains_key(&parse("2015-06-01").unwrap()));
    }

    #[test]
    fn a_person_at_one_new_years_party_across_midnight_is_there_one_year() {
        let days = [
            "2010-12-31",
            "2011-01-01",
            "2012-12-31",
            "2014-12-31",
            "2016-12-31",
        ];
        let close = BTreeMap::from([(
            "sam".to_string(),
            days[..3].iter().map(|d| d.to_string()).collect(),
        )]);
        for (month, day) in [(12, 31), (1, 1)] {
            let date = Yearly {
                month,
                day,
                busy_days: days.map(String::from).to_vec(),
                years: 5,
            };
            // The 2010 party ran past midnight: two years, not three.
            assert_eq!(person_of(&date, &close), None);
        }
        // A third occasion makes it three.
        let close = BTreeMap::from([(
            "sam".to_string(),
            days[..4].iter().map(|d| d.to_string()).collect(),
        )]);
        let date = Yearly {
            month: 12,
            day: 31,
            busy_days: days.map(String::from).to_vec(),
            years: 5,
        };
        assert_eq!(person_of(&date, &close), Some((&"sam".to_string(), 3)));
    }

    #[test]
    fn one_new_years_eve_party_across_midnight_counts_as_one_year() {
        let mut days = vec![];
        let start = NaiveDate::from_ymd_opt(2010, 1, 1).unwrap();
        for n in 0..1200 {
            days.push(((start + Duration::days(3 * n)).to_string(), 2));
        }
        // Parties on 31 December running past midnight, every year.
        for year in 2010..2019 {
            days.push((format!("{year}-12-31"), 30));
            days.push((format!("{}-01-01", year + 1), 30));
        }
        let found = yearly(&counts(&days));
        let new_year = found
            .iter()
            .find(|y| (y.month, y.day) == (12, 31) || (y.month, y.day) == (1, 1))
            .expect("the party is yearly");
        assert_eq!(new_year.years, 9, "{found:?}");
    }

    #[test]
    fn a_date_busy_every_year_stands_out_and_a_one_off_big_day_is_an_event() {
        let mut days = vec![];
        // Two photos every third day for ten years.
        let start = NaiveDate::from_ymd_opt(2010, 1, 1).unwrap();
        for n in 0..1200 {
            days.push(((start + Duration::days(3 * n)).to_string(), 2));
        }
        // A birthday party on 14 March every year, a day either way.
        for year in 2010..2020 {
            let shift = [0, 1, -1][year as usize % 3];
            let day = NaiveDate::from_ymd_opt(year, 3, 14).unwrap() + Duration::days(shift);
            days.push((day.to_string(), 30));
        }
        // One very big weekend.
        days.push(("2016-09-10".into(), 900));
        days.push(("2016-09-11".into(), 400));
        let counts = counts(&days);
        let found = yearly(&counts);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].month, found[0].day, found[0].years), (3, 14, 10));
        let big = events(&counts.all);
        assert_eq!(big.len(), 1);
        assert_eq!(
            (
                big[0].first.as_str(),
                big[0].last.as_str(),
                big[0].peak.as_str(),
                big[0].photos
            ),
            ("2016-09-10", "2016-09-11", "2016-09-10", 1300)
        );
        // Only someone in the party photos in three years is tied to it.
        let close = BTreeMap::from([
            (
                "sam".to_string(),
                found[0].busy_days.iter().take(4).cloned().collect(),
            ),
            (
                "pat".to_string(),
                BTreeSet::from(["2016-09-10".to_string()]),
            ),
        ]);
        assert_eq!(person_of(&found[0], &close), Some((&"sam".to_string(), 4)));
        assert_eq!(people_at(&big[0], &close), vec!["pat"]);
        // Three close people there in most years: a shared occasion such as
        // a holiday, not anyone's birthday.
        let all: BTreeSet<String> = found[0].busy_days.iter().cloned().collect();
        let gathering = BTreeMap::from([
            ("sam".to_string(), all.clone()),
            ("pat".to_string(), all.clone()),
            ("lee".to_string(), all),
        ]);
        assert_eq!(person_of(&found[0], &gathering), None);
    }
}
