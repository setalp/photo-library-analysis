//! Spots: each home and work period, and every other located photo grouped
//! within 75 m. Every spot is sent exactly, with its street and the places the
//! local map names in and around it. No coordinate or distance goes into the
//! pack; a home's or workplace's busiest point goes only to Google Maps, to
//! name the building there (see `map_hints`).
use super::names::fold;
use super::text::{Line, Source, informative};
use super::words;
use crate::maps::FeatureKind;
use chrono::NaiveDate;
use std::collections::{BTreeMap, BTreeSet};

const GROUP_M: f64 = 75.0;
const VERY_NEAR_M: f64 = 35.0;
/// How close photos must be to count towards one point of a home or workplace.
const POINT_M: f64 = 15.0;
/// A home or workplace is chosen year by year, so a move in November starts
/// the new home on 1 January and its first weeks look like another place.
/// Photos within `EDGE_M` of it in the weeks either side of its period join
/// it, each within `EDGE_DAYS` of the period or of the last one that joined,
/// but never past the period of the same kind before or after it, nor more
/// than `EDGE_MOST_DAYS` from where the period was: a year in which it was
/// not chosen cannot have been spent there.
const EDGE_M: f64 = 100.0;
const EDGE_DAYS: i64 = 92;
const EDGE_MOST_DAYS: i64 = 366;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SpotKind {
    Home,
    Work,
    Other,
}

#[derive(Clone, Debug)]
pub(crate) struct Nearby {
    pub(crate) name: String,
    pub(crate) kind: FeatureKind,
    pub(crate) contained: bool,
    pub(crate) distance_m: Option<f64>,
}

pub(crate) struct Photo {
    pub(crate) id: String,
    pub(crate) position: [f64; 2],
    pub(crate) day: Option<String>,
    /// Local hour, when known.
    pub(crate) hour: Option<u32>,
}

pub(crate) struct Base {
    pub(crate) kind: SpotKind,
    pub(crate) anchor: [f64; 2],
    pub(crate) photos: Vec<String>,
    pub(crate) first: String,
    pub(crate) last: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Spot {
    pub(crate) id: String,
    pub(crate) kind: SpotKind,
    pub(crate) period: Option<(String, String)>,
    pub(crate) photos: BTreeSet<String>,
    pub(crate) days: BTreeSet<String>,
    pub(crate) time: Option<&'static str>,
    pub(crate) away: bool,
    /// The nearest district a map names, with its region and country: never
    /// a housing estate (see `maps::nearest_area`), else the nearest town in
    /// the bundled list.
    pub(crate) general_area: Option<String>,
    /// The neighbourhood the map says the spot is inside.
    pub(crate) area: Option<String>,
    pub(crate) street: Option<String>,
    pub(crate) inside: Vec<String>,
    pub(crate) very_near: Vec<String>,
    pub(crate) nearby: Vec<String>,
    pub(crate) clues: Vec<Line>,
    /// The clue that matched a nearby name.
    pub(crate) matched: Option<String>,
    /// The local map's best name for the spot, for the owner's place list on
    /// this Mac.
    pub(crate) local: Option<String>,
    /// How many of its photos someone else shared into the library.
    pub(crate) shared: usize,
    /// Whether the owner is pictured in any of its photos.
    pub(crate) owner_pictured: bool,
    /// A home's or workplace's busiest point (see `busiest_point`), sent only
    /// to Google Maps to name the building there. None for every other spot.
    pub(crate) point: Option<[f64; 2]>,
}
impl Spot {
    /// "Home", "Work", "Trip stop" or "Place".
    pub(crate) fn kind_name(&self) -> &'static str {
        match self.kind {
            SpotKind::Home => "Home",
            SpotKind::Work => "Work",
            SpotKind::Other if self.away => "Trip stop",
            SpotKind::Other => "Place",
        }
    }
}

pub(crate) struct Inputs<'a> {
    pub(crate) photos: Vec<Photo>,
    pub(crate) bases: Vec<Base>,
    /// Photos taken on trips.
    pub(crate) away: &'a BTreeSet<String>,
    pub(crate) lines: &'a BTreeMap<String, Vec<Line>>,
    /// Photos someone else shared into the library.
    pub(crate) others: &'a BTreeSet<String>,
    /// Photos the owner is pictured in.
    pub(crate) owner_pictured: &'a BTreeSet<String>,
}

fn parse_day(day: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(day.get(..10)?, "%Y-%m-%d").ok()
}

pub(crate) fn distance_m(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (la, lb) = (a[0].to_radians(), b[0].to_radians());
    let dlat = lb - la;
    let dlon = (b[1] - a[1]).to_radians();
    let h = (dlat / 2.).sin().powi(2) + la.cos() * lb.cos() * (dlon / 2.).sin().powi(2);
    12_742_000. * h.sqrt().clamp(0., 1.).asin()
}

/// Groups photos within 75 m of a group's first photo, in a fixed order.
fn group(photos: &[&Photo]) -> Vec<([f64; 2], Vec<usize>)> {
    let cell = |p: [f64; 2]| ((p[0] * 1000.).floor() as i64, (p[1] * 1000.).floor() as i64);
    let mut groups: Vec<([f64; 2], Vec<usize>)> = vec![];
    let mut by_cell = BTreeMap::<(i64, i64), Vec<usize>>::new();
    for (i, photo) in photos.iter().enumerate() {
        let (cy, cx) = cell(photo.position);
        // A degree of longitude can be short near the poles; widen the search there.
        let reach = (1. / photo.position[0].to_radians().cos().max(0.05)).ceil() as i64;
        let found = (-1..=1)
            .flat_map(|dy| (-reach..=reach).map(move |dx| (cy + dy, cx + dx)))
            .filter_map(|c| by_cell.get(&c))
            .flatten()
            .copied()
            .filter(|&g| distance_m(groups[g].0, photo.position) <= GROUP_M)
            .min();
        match found {
            Some(g) => groups[g].1.push(i),
            None => {
                by_cell.entry((cy, cx)).or_default().push(groups.len());
                groups.push((photo.position, vec![i]));
            }
        }
    }
    groups
}

/// The photo position with photos taken on the most days within 15 m of it,
/// then the most photos: where the owner lived or worked, to the building.
/// A base's centre is the middle of every photo within half a kilometre and
/// can fall on the street outside. Photos shared in by others count: they
/// were taken at the same building.
fn busiest_point(photos: &[&Photo]) -> Option<[f64; 2]> {
    // Photos at one position count once, with all their days.
    let mut at = BTreeMap::<(i64, i64), ([f64; 2], BTreeSet<&str>, usize)>::new();
    for photo in photos {
        let key = (
            (photo.position[0] * 1e5).round() as i64,
            (photo.position[1] * 1e5).round() as i64,
        );
        let entry = at
            .entry(key)
            .or_insert((photo.position, BTreeSet::new(), 0));
        entry.1.extend(photo.day.as_deref());
        entry.2 += 1;
    }
    let positions: Vec<_> = at.into_values().collect();
    // Cells at least 15 m across, so every neighbour is in the next cell. One
    // width east to west for all, from the latitude nearest a pole: a width
    // taken from each photo's own latitude puts neighbours far from Greenwich
    // two cells apart.
    let size = POINT_M / 111_000.;
    let polemost = positions
        .iter()
        .map(|(p, _, _)| p[0].abs())
        .fold(0., f64::max)
        .min(89.);
    let across = size / polemost.to_radians().cos();
    let cell = |p: [f64; 2]| ((p[0] / size).floor() as i64, (p[1] / across).floor() as i64);
    let mut cells = BTreeMap::<(i64, i64), Vec<usize>>::new();
    for (i, (p, _, _)) in positions.iter().enumerate() {
        cells.entry(cell(*p)).or_default().push(i);
    }
    positions
        .iter()
        .map(|(p, _, _)| {
            let (cy, cx) = cell(*p);
            let mut days = BTreeSet::new();
            let mut count = 0;
            for i in (-1..=1)
                .flat_map(|dy| (-1..=1).map(move |dx| (cy + dy, cx + dx)))
                .filter_map(|c| cells.get(&c))
                .flatten()
            {
                let (q, d, n) = &positions[*i];
                if distance_m(*p, *q) <= POINT_M {
                    days.extend(d.iter().copied());
                    count += n;
                }
            }
            (days.len(), count, *p)
        })
        .max_by(|a, b| {
            (a.0, a.1)
                .cmp(&(b.0, b.1))
                // Ties go to the smaller position, so the answer never depends on order.
                .then(b.2[0].total_cmp(&a.2[0]))
                .then(b.2[1].total_cmp(&a.2[1]))
        })
        .map(|(_, _, p)| p)
}

fn time_of_day(hours: impl Iterator<Item = u32>) -> Option<&'static str> {
    let mut counts = BTreeMap::<&'static str, usize>::new();
    for hour in hours {
        let part = match hour {
            5..=11 => "morning",
            12..=16 => "afternoon",
            17..=21 => "evening",
            _ => "night",
        };
        *counts.entry(part).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))
        .map(|(p, _)| p)
}

const GENERIC: &[&str] = &[
    "the",
    "and",
    "cafe",
    "coffee",
    "restaurant",
    "hotel",
    "school",
    "street",
    "road",
    "park",
    "house",
    "building",
    "centre",
    "center",
    "station",
    "market",
    "shop",
    "store",
    "church",
    "temple",
    "hospital",
    "clinic",
    "bank",
    "bakery",
    "food",
    "garden",
    "gardens",
    "plaza",
    "mall",
    "tower",
    "towers",
    "apartments",
    "residency",
    "block",
    "office",
    "college",
    "university",
    "museum",
    "hall",
    "square",
    "avenue",
    "lane",
    "kitchen",
    "grill",
    "pizza",
    "pharmacy",
    "supermarket",
    "hostel",
    "inn",
    "apartment",
    "railway",
    "metro",
    "airport",
    "terminal",
    "beach",
    "lake",
    "north",
    "south",
    "east",
    "west",
    "new",
    "old",
    "city",
    "town",
    "village",
    "main",
    "central",
    "national",
    "international",
];
/// A clue names a place when it holds the whole name, or every distinctive word of it.
fn clue_names(clue: &str, place: &str) -> bool {
    let clue_words = words(clue);
    let place_words = words(place);
    if place_words.is_empty() {
        return false;
    }
    let whole = clue_words
        .windows(place_words.len())
        .any(|w| w == place_words.as_slice());
    let distinctive: Vec<&String> = place_words
        .iter()
        .filter(|w| {
            w.chars().count() >= 4
                && !GENERIC.contains(&w.as_str())
                && !w.chars().all(char::is_numeric)
        })
        .collect();
    let all = !distinctive.is_empty() && distinctive.iter().all(|w| clue_words.contains(w));
    (whole && place_words.iter().any(|w| !GENERIC.contains(&w.as_str()))) || all
}

/// A spot before lookup: kind, centre, photos, and its base's period and time.
type RawSpot = (
    SpotKind,
    [f64; 2],
    BTreeSet<String>,
    Option<(String, String)>,
);

/// Builds the spots. `lookup` returns the local map's named features near a
/// position, and `general_area` its general area; both stay on the Mac.
pub(crate) fn spots(
    inputs: &Inputs,
    lookup: &mut dyn FnMut([f64; 2]) -> Vec<Nearby>,
    general_area: &mut dyn FnMut([f64; 2]) -> Option<String>,
) -> Vec<Spot> {
    let by_id: BTreeMap<&str, &Photo> = inputs.photos.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut raw: Vec<RawSpot> = vec![];
    let mut taken = BTreeSet::new();
    for base in &inputs.bases {
        let photos: BTreeSet<String> = base
            .photos
            .iter()
            .filter(|p| by_id.contains_key(p.as_str()))
            .cloned()
            .collect();
        taken.extend(photos.iter().cloned());
        let located: Vec<&Photo> = photos.iter().map(|p| by_id[p.as_str()]).collect();
        raw.push((
            base.kind,
            busiest_point(&located).unwrap_or(base.anchor),
            photos,
            Some((base.first.clone(), base.last.clone())),
        ));
    }
    // Each period as chosen, before any photo joins it at its edges.
    let chosen: Vec<Option<(SpotKind, NaiveDate, NaiveDate)>> = raw
        .iter()
        .map(|(kind, _, _, period)| {
            let (first, last) = period.as_ref()?;
            Some((*kind, parse_day(first)?, parse_day(last)?))
        })
        .collect();
    // Before each period first, back to the end of the same kind's previous
    // one; then after it, up to the start of the next as it now stands. So a
    // move in the middle of a year starts the new home then, and later visits
    // to the old one never stretch it.
    for after in [false, true] {
        let starts: Vec<Option<NaiveDate>> = raw
            .iter()
            .map(|(_, _, _, period)| period.as_ref().and_then(|(first, _)| parse_day(first)))
            .collect();
        for i in 0..raw.len() {
            let Some((kind, start, end)) = chosen[i] else {
                continue;
            };
            let others = || {
                (0..raw.len())
                    .filter(move |&j| j != i)
                    .filter_map(|j| chosen[j].map(|c| (j, c)))
            };
            let bound = if after {
                others()
                    .filter(|(_, (k, s, _))| *k == kind && *s > end)
                    .filter_map(|(j, _)| starts[j])
                    .min()
            } else {
                others()
                    .filter(|(_, (k, _, e))| *k == kind && *e < start)
                    .map(|(_, (_, _, e))| e)
                    .max()
            };
            let (_, point, photos, period) = &mut raw[i];
            let Some((first, last)) = period.as_mut() else {
                continue;
            };
            let mut near: Vec<(NaiveDate, &str)> = inputs
                .photos
                .iter()
                .filter(|p| !taken.contains(&p.id) && distance_m(p.position, *point) <= EDGE_M)
                .filter_map(|p| Some((parse_day(p.day.as_deref()?)?, p.id.as_str())))
                .filter(|(d, _)| {
                    if after {
                        *d > end && bound.is_none_or(|b| *d < b)
                    } else {
                        *d < start && bound.is_none_or(|b| *d > b)
                    }
                })
                .collect();
            near.sort();
            if !after {
                near.reverse();
            }
            let (edge, from) = if after { (last, end) } else { (first, start) };
            let mut reached = from;
            for (day, id) in near {
                if (day - reached).num_days().abs() > EDGE_DAYS
                    || (day - from).num_days().abs() > EDGE_MOST_DAYS
                {
                    break;
                }
                reached = day;
                photos.insert(id.to_owned());
                taken.insert(id.to_owned());
            }
            *edge = reached.to_string();
        }
    }
    let mut rest: Vec<&Photo> = inputs
        .photos
        .iter()
        .filter(|p| !taken.contains(&p.id))
        .collect();
    rest.sort_by(|a, b| (&a.day, &a.id).cmp(&(&b.day, &b.id)));
    for (anchor, members) in group(&rest) {
        let photos = members.iter().map(|&i| rest[i].id.clone()).collect();
        raw.push((SpotKind::Other, anchor, photos, None));
    }

    let mut spots: Vec<(Spot, [f64; 2], bool)> = raw
        .into_iter()
        .map(|(kind, anchor, photos, period)| {
            let days: BTreeSet<String> = photos
                .iter()
                .filter_map(|p| by_id.get(p.as_str())?.day.clone())
                .collect();
            let time = time_of_day(photos.iter().filter_map(|p| by_id.get(p.as_str())?.hour));
            let away = kind == SpotKind::Other
                && photos.iter().filter(|p| inputs.away.contains(*p)).count() * 2 > photos.len();
            // What was on a screen or a page says nothing about where it was.
            let place_lines = || {
                photos
                    .iter()
                    .flat_map(|p| inputs.lines.get(p).into_iter().flatten())
                    .filter(|l| !l.screen && !l.document)
            };
            // An album name alone does not make a place worth naming.
            let clue = place_lines().any(|l| l.source != Source::Album);
            let mut seen = BTreeSet::new();
            let mut clues: Vec<Line> = place_lines()
                .filter(|l| seen.insert(fold(&l.text)))
                .cloned()
                .collect();
            // Captions first, then signs that say most (up to four words),
            // shorter first; albums last, as an album name says what the
            // photos are about, not where they were taken.
            let rank = |l: &Line| {
                let source = match l.source {
                    Source::Caption => 0,
                    Source::Sign => 1,
                    Source::Album => 2,
                };
                (
                    source,
                    std::cmp::Reverse(informative(&l.text).min(4)),
                    l.text.chars().count(),
                )
            };
            clues.sort_by(|a, b| (rank(a), &a.text).cmp(&(rank(b), &b.text)));
            let shared = photos.iter().filter(|p| inputs.others.contains(*p)).count();
            let owner_pictured = photos.iter().any(|p| inputs.owner_pictured.contains(p));
            let spot = Spot {
                id: String::new(),
                kind,
                period,
                photos,
                days,
                time,
                away,
                general_area: general_area(anchor),
                area: None,
                street: None,
                inside: vec![],
                very_near: vec![],
                nearby: vec![],
                clues,
                matched: None,
                local: None,
                shared,
                owner_pictured,
                point: (kind != SpotKind::Other).then_some(anchor),
            };
            (spot, anchor, clue)
        })
        .collect();
    // Homes and work first, then places visited on several days, trip stops
    // with a clue, and the rest; one-day places with nothing read last, as one
    // line each. Ties by most days, then first day.
    spots.sort_by_key(|(spot, _, clue)| order(spot, *clue));
    for (i, (spot, anchor, _)) in spots.iter_mut().enumerate() {
        spot.id = format!("S{:03}", i + 1);
        decide(spot, lookup(*anchor));
    }
    spots.into_iter().map(|(s, _, _)| s).collect()
}

/// A place photographed on one day at most, where nothing worth reading was
/// read: written as one line (see `brief_line`), after every other place.
pub(crate) fn brief(spot: &Spot) -> bool {
    spot.kind == SpotKind::Other && spot.days.len() < 2 && !spot.clues.iter().any(|c| c.worth)
}

/// `clue`: a caption or sign was read at the spot.
fn order(spot: &Spot, clue: bool) -> (u8, std::cmp::Reverse<usize>, Option<String>, String) {
    let tier = match spot.kind {
        SpotKind::Home => 0,
        SpotKind::Work => 1,
        SpotKind::Other if brief(spot) => 6,
        SpotKind::Other if spot.days.len() >= 2 && clue => 2,
        SpotKind::Other if spot.away && clue => 3,
        SpotKind::Other if spot.days.len() >= 2 => 4,
        SpotKind::Other => 5,
    };
    let first_photo = spot.photos.iter().next().cloned().unwrap_or_default();
    (
        tier,
        std::cmp::Reverse(spot.days.len()),
        spot.days.iter().next().cloned(),
        first_photo,
    )
}

/// What the offline map names at a spot: its neighbourhood, street, and the
/// places it is inside, very near and near.
fn decide(spot: &mut Spot, nearby: Vec<Nearby>) {
    let mut seen = BTreeSet::new();
    let mut named: Vec<(u8, String)> = vec![];
    for place in nearby {
        // Addresses carry house numbers.
        if matches!(place.kind, FeatureKind::Address) || place.name.trim().is_empty() {
            continue;
        }
        if !seen.insert(fold(&place.name)) {
            continue;
        }
        match place.kind {
            FeatureKind::Neighborhood if spot.area.is_none() => {
                spot.area = Some(place.name.clone())
            }
            FeatureKind::Neighborhood => {}
            FeatureKind::Street
                if spot.street.is_none()
                    && place.distance_m.is_some_and(|d| d <= VERY_NEAR_M * 2.) =>
            {
                spot.street = Some(place.name.clone())
            }
            FeatureKind::Street => {}
            _ => {
                let ring = if place.contained {
                    0
                } else if place.distance_m.is_some_and(|d| d <= VERY_NEAR_M) {
                    1
                } else {
                    2
                };
                named.push((ring, place.name.clone()));
            }
        }
    }
    spot.local = named
        .iter()
        .min_by_key(|(ring, _)| *ring)
        .map(|(_, name)| name.clone())
        .or_else(|| spot.street.clone());
    spot.matched = spot
        .clues
        .iter()
        .find(|c| named.iter().any(|(_, name)| clue_names(&c.text, name)))
        .map(|c| c.text.clone());
    for (ring, name) in named {
        match ring {
            0 => spot.inside.push(name),
            1 => spot.very_near.push(name),
            _ => spot.nearby.push(name),
        }
    }
    spot.nearby.truncate(25);
}

/// What the offline map names at a spot: where it is (street, area and
/// general area), when it names anything, then the places it is inside,
/// very near and near, each list joined.
fn map_names(spot: &Spot) -> (Option<String>, Vec<(&'static str, String)>) {
    let general = spot.general_area.as_ref().map(|g| format!("near {g}"));
    let at: Vec<&str> = [
        spot.street.as_deref(),
        spot.area.as_deref(),
        general.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();
    let lists = [
        ("Inside", &spot.inside),
        ("Very near", &spot.very_near),
        ("Nearby", &spot.nearby),
    ]
    .into_iter()
    .filter(|(_, names)| !names.is_empty())
    .map(|(label, names)| (label, names.join("; ")))
    .collect();
    ((!at.is_empty()).then(|| at.join(", ")), lists)
}

/// What the offline map has at a home's or workplace's point, for the request
/// that asks Google Maps to name its building. Place names are public and
/// stay as the map writes them.
pub(crate) fn map_hints(spot: &Spot) -> String {
    let (at, lists) = map_names(spot);
    let mut out = match at {
        Some(at) => format!("The offline map says it is {at}."),
        None => "The offline map names nothing here.".to_owned(),
    };
    for (label, names) in lists {
        out.push_str(&format!(" {label}: {names}."));
    }
    out
}

fn describe_days(days: &BTreeSet<String>) -> String {
    let days: Vec<&String> = days.iter().collect();
    match days.len() {
        0 => "no date".into(),
        1..=6 => days
            .iter()
            .map(|d| d.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        n => format!(
            "{}, {}, {} … {}, {}; {n} days in all",
            days[0],
            days[1],
            days[2],
            days[n - 2],
            days[n - 1]
        ),
    }
}

/// One spot's lines. `filter` hides bank and card numbers in a clue and
/// drops the clue when it returns None. Place names are not filtered.
/// The spot's text, and the clue lines it shows (as read, before filtering).
pub(crate) fn render(
    spot: &Spot,
    findings: &[String],
    filter: &mut dyn FnMut(&str) -> Option<String>,
) -> (String, Vec<String>) {
    if brief(spot) {
        return (brief_line(spot, findings, filter), vec![]);
    }
    let mut out = format!("### {} · {}\n", spot.id, spot.kind_name());
    if let Some((first, last)) = &spot.period {
        out.push_str(&format!("- Period: {first} to {last}\n"));
    }
    let (at, lists) = map_names(spot);
    if let Some(at) = at {
        out.push_str(&format!("- Where: {at}\n"));
    }
    for (label, names) in lists {
        out.push_str(&format!("- {label}: {names}\n"));
    }
    out.push_str(&format!("- Dates: {}\n", describe_days(&spot.days)));
    out.push_str(&format!("- Photos: {}", spot.photos.len()));
    if let Some(time) = spot.time {
        out.push_str(&format!(", mostly in the {time}"));
    }
    out.push('\n');
    if let Some(note) = shared_note(spot.shared, spot.photos.len(), spot.owner_pictured) {
        out.push_str(&format!("- {note}\n"));
    }
    if !findings.is_empty() {
        out.push_str(&format!("- Findings: {}\n", findings.join(", ")));
    }
    let mut kept = vec![];
    let mut shown = vec![];
    for clue in spot.clues.iter().filter(|c| c.worth) {
        if let Some(text) = filter(&clue.text) {
            kept.push(format!("  - {}: {}", clue.source.name(), text));
            shown.push(clue.text.clone());
        }
        if kept.len() == 40 {
            break;
        }
    }
    if let Some(matched) = spot.matched.as_deref().and_then(&mut *filter) {
        out.push_str(&format!("- Matching clue: {matched}\n"));
    }
    if !kept.is_empty() {
        out.push_str("- Clues from photos taken here:\n");
        out.push_str(&kept.join("\n"));
        out.push('\n');
    }
    (out, shown)
}

/// A brief place in one line: "- S700 · Place · 2016-07-09 · 3 photos, mostly
/// in the evening · Rua Nova, Baixa, near Lisbon · inside: …; very near: …".
/// Everything a full entry says but the wider list of places nearby.
fn brief_line(
    spot: &Spot,
    findings: &[String],
    filter: &mut dyn FnMut(&str) -> Option<String>,
) -> String {
    let n = spot.photos.len();
    let mut photos = format!("{n} {}", if n == 1 { "photo" } else { "photos" });
    if let Some(time) = spot.time {
        photos.push_str(&format!(", mostly in the {time}"));
    }
    let mut parts = vec![
        format!("{} · {}", spot.id, spot.kind_name()),
        describe_days(&spot.days),
        photos,
    ];
    let (at, lists) = map_names(spot);
    parts.extend(at);
    for (label, names) in lists.into_iter().filter(|(label, _)| *label != "Nearby") {
        parts.push(format!("{}: {names}", label.to_lowercase()));
    }
    if let Some(matched) = spot.matched.as_deref().and_then(&mut *filter) {
        parts.push(format!("matching clue: {matched}"));
    }
    if !findings.is_empty() {
        parts.push(format!("findings: {}", findings.join(", ")));
    }
    parts.extend(shared_note(spot.shared, n, spot.owner_pictured));
    format!("- {}\n", parts.join(" · "))
}

/// What to say about photos someone else shared in: where they were taken
/// says where that person was, not the owner.
fn shared_note(shared: usize, photos: usize, owner_pictured: bool) -> Option<String> {
    if shared == 0 {
        None
    } else if shared == photos && !owner_pictured {
        Some(
            "Taken by: someone else (all shared into the library by a partner or a shared album), and the owner is not pictured, so the owner may not have been here".into(),
        )
    } else if shared == photos {
        Some("Taken by: someone else (all shared into the library); the owner is pictured".into())
    } else {
        Some(format!(
            "Shared into the library by someone else: {shared} of these photos"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(id: &str, at: [f64; 2], day: &str) -> Photo {
        Photo {
            id: id.into(),
            position: at,
            day: Some(day.into()),
            hour: Some(20),
        }
    }
    fn near(name: &str, kind: FeatureKind, d: f64) -> Nearby {
        Nearby {
            name: name.into(),
            kind,
            contained: d == 0.,
            distance_m: Some(d),
        }
    }
    fn line(source: Source, text: &str) -> Line {
        Line {
            source,
            text: text.into(),
            used: false,
            screen: false,
            document: false,
            worth: super::super::text::worth_alone(source, text),
        }
    }

    const CAFE: [f64; 2] = [41.1500, -8.6100];
    // About 90 m from the café: its own spot, though the map lists the café nearby.
    const FRIEND: [f64; 2] = [41.1508, -8.6100];
    const SCHOOL_AT: [f64; 2] = [41.1600, -8.6200];
    const HOME: [f64; 2] = [41.1700, -8.6300];

    fn map(at: [f64; 2]) -> Vec<Nearby> {
        let close = |p: [f64; 2]| distance_m(at, p) < 100.;
        let mut out = vec![];
        if close(CAFE) || close(FRIEND) {
            out.push(near("Café Lumière", FeatureKind::Building, 20.));
            out.push(near("Jardim do Carregal", FeatureKind::Park, 80.));
            out.push(near("Rua das Flores", FeatureKind::Street, 10.));
            out.push(near("Cedofeita", FeatureKind::Neighborhood, 0.));
            out.push(near("12 Rua das Flores", FeatureKind::Address, 5.));
        }
        if close(SCHOOL_AT) {
            out.push(near("Escola Básica do Lumiar", FeatureKind::Campus, 0.));
            out.push(near("Lumiar", FeatureKind::Neighborhood, 0.));
        }
        if close(HOME) {
            out.push(near("Edifício Aurora", FeatureKind::Building, 0.));
            out.push(near("Rua Nova", FeatureKind::Street, 15.));
            out.push(near("Boavista", FeatureKind::Neighborhood, 0.));
        }
        out
    }

    fn build(lines: BTreeMap<String, Vec<Line>>) -> Vec<Spot> {
        let photos = vec![
            photo("f1", FRIEND, "2021-03-02"),
            photo("s1", SCHOOL_AT, "2023-09-14"),
            photo("s2", SCHOOL_AT, "2023-10-01"),
            photo("c1", CAFE, "2022-01-05"),
            photo("c2", [CAFE[0] + 0.0001, CAFE[1]], "2022-02-06"),
            photo("h1", HOME, "2020-01-01"),
        ];
        let inputs = Inputs {
            photos,
            bases: vec![Base {
                kind: SpotKind::Home,
                anchor: HOME,
                photos: vec!["h1".into()],
                first: "2019-01".into(),
                last: "2024-05".into(),
            }],
            away: &BTreeSet::new(),
            lines: &lines,
            others: &BTreeSet::new(),
            owner_pictured: &BTreeSet::new(),
        };
        let mut lookups = 0;
        let found = spots(
            &inputs,
            &mut |at| {
                lookups += 1;
                map(at)
            },
            &mut |_| Some("Porto".into()),
        );
        // Each spot is looked up once: the home, the friend's, the school and the café.
        assert_eq!(lookups, 4);
        found
    }

    #[test]
    fn every_spot_is_sent_with_its_street_and_the_places_around_it() {
        let lines = BTreeMap::from([(
            "c1".to_owned(),
            vec![line(Source::Sign, "CAFÉ LUMIÈRE · galão 1,20")],
        )]);
        let spots = build(lines);
        // A friend's home near a café, on one day with nothing read: one line,
        // last, with everything but the wider list of places nearby.
        let friend = spots.iter().find(|s| s.photos.contains("f1")).unwrap();
        assert!(!friend.photos.contains("c1") && friend.matched.is_none());
        assert!(brief(friend) && friend.id == spots.last().unwrap().id);
        assert_eq!(friend.nearby, ["Jardim do Carregal"]);
        let text = render(friend, &["F-02".into()], &mut |s| Some(s.to_owned())).0;
        assert_eq!(
            text,
            format!(
                "- {} · Place · 2021-03-02 · 1 photo, mostly in the evening · Rua das Flores, Cedofeita, near Porto · very near: Café Lumière · findings: F-02\n",
                friend.id
            )
        );

        // A place with a clue keeps its full entry, the wider list included.
        let cafe = spots.iter().find(|s| s.photos.contains("c1")).unwrap();
        assert!(cafe.photos.contains("c2") && !brief(cafe));
        let text = render(cafe, &["F-03".into()], &mut |s| Some(s.to_owned())).0;
        assert!(
            text.contains("- Very near: Café Lumière\n")
                && text.contains("- Nearby: Jardim do Carregal\n")
                && text.contains("Matching clue"),
            "{text}"
        );
        assert!(!text.contains("12 Rua"), "{text}");
    }

    #[test]
    fn a_home_takes_in_its_first_weeks_before_new_year() {
        // About 40 m from home, and about 300 m.
        let next_door = [HOME[0] + 0.00036, HOME[1]];
        let down_the_road = [HOME[0] + 0.0027, HOME[1]];
        let photos = vec![
            photo("h1", HOME, "2020-01-06"),
            photo("h2", HOME, "2020-05-04"),
            photo("moved-in", next_door, "2019-11-21"),
            photo("settling", HOME, "2019-12-23"),
            photo("visit", HOME, "2019-03-04"),
            photo("elsewhere", down_the_road, "2019-12-04"),
            photo("stayed", HOME, "2020-06-18"),
        ];
        let inputs = Inputs {
            photos,
            bases: vec![Base {
                kind: SpotKind::Home,
                anchor: HOME,
                photos: vec!["h1".into(), "h2".into()],
                first: "2020-01-06".into(),
                last: "2020-05-04".into(),
            }],
            away: &BTreeSet::new(),
            lines: &BTreeMap::new(),
            others: &BTreeSet::new(),
            owner_pictured: &BTreeSet::new(),
        };
        let found = spots(&inputs, &mut map, &mut |_| Some("Porto".into()));
        let home = &found[0];
        assert_eq!(
            home.period,
            Some(("2019-11-21".into(), "2020-06-18".into()))
        );
        let ids: Vec<&str> = home.photos.iter().map(String::as_str).collect();
        assert_eq!(ids, ["h1", "h2", "moved-in", "settling", "stayed"]);
        // A visit months before, and a spot down the road, stay places of their own.
        assert!(found.iter().any(|s| s.photos.contains("visit")));
        assert!(found.iter().any(|s| s.photos.contains("elsewhere")));
    }

    #[test]
    fn visits_to_a_home_with_none_after_it_stretch_it_a_year_at_most() {
        // Every two months for three years after the last year it was chosen.
        let mut photos = vec![
            photo("o1", HOME, "2018-01-08"),
            photo("o2", HOME, "2018-12-20"),
        ];
        for (i, day) in (0..18).map(|i| {
            let month = i * 2 % 12 + 1;
            (i, format!("{}-{month:02}-15", 2019 + i * 2 / 12))
        }) {
            photos.push(photo(&format!("v{i}"), HOME, &day));
        }
        let inputs = Inputs {
            photos,
            bases: vec![Base {
                kind: SpotKind::Home,
                anchor: HOME,
                photos: vec!["o1".into(), "o2".into()],
                first: "2018-01-08".into(),
                last: "2018-12-20".into(),
            }],
            away: &BTreeSet::new(),
            lines: &BTreeMap::new(),
            others: &BTreeSet::new(),
            owner_pictured: &BTreeSet::new(),
        };
        let found = spots(&inputs, &mut map, &mut |_| Some("Porto".into()));
        assert_eq!(
            found[0].period,
            Some(("2018-01-08".into(), "2019-11-15".into()))
        );
        assert!(
            !found[0].photos.contains("v6"),
            "2020-01-15 is past the year"
        );
    }

    #[test]
    fn a_move_starts_the_new_home_and_later_visits_leave_the_old_one_as_it_was() {
        // The new home about 1 km from the old one.
        let new_home = [HOME[0] + 0.01, HOME[1]];
        let photos = vec![
            photo("o1", HOME, "2018-01-08"),
            photo("o2", HOME, "2019-06-30"),
            photo("n1", new_home, "2020-01-10"),
            photo("n2", new_home, "2020-12-20"),
            // At the new home before its year: since the move, and a visit
            // there before it, while the old home's period ran.
            photo("before-move", new_home, "2019-05-01"),
            photo("moved", new_home, "2019-07-10"),
            photo("settled", new_home, "2019-09-15"),
            photo("winter", new_home, "2019-11-20"),
            // At the old home after the move: visits every two months.
            photo("v1", HOME, "2019-08-20"),
            photo("v2", HOME, "2019-10-15"),
            photo("v3", HOME, "2019-12-10"),
        ];
        let base = |anchor, ids: [&str; 2], first: &str, last: &str| Base {
            kind: SpotKind::Home,
            anchor,
            photos: ids.map(str::to_owned).to_vec(),
            first: first.into(),
            last: last.into(),
        };
        let inputs = Inputs {
            photos,
            bases: vec![
                base(HOME, ["o1", "o2"], "2018-01-08", "2019-06-30"),
                base(new_home, ["n1", "n2"], "2020-01-10", "2020-12-20"),
            ],
            away: &BTreeSet::new(),
            lines: &BTreeMap::new(),
            others: &BTreeSet::new(),
            owner_pictured: &BTreeSet::new(),
        };
        let found = spots(&inputs, &mut map, &mut |_| Some("Porto".into()));
        let period = |id: &str| {
            found
                .iter()
                .find(|s| s.photos.contains(id))
                .and_then(|s| s.period.clone())
        };
        // The new home starts when its photos do, after the old one ended.
        assert_eq!(
            period("n1"),
            Some(("2019-07-10".into(), "2020-12-20".into()))
        );
        // The old home ends where it did: the visits after the move are not it.
        assert_eq!(
            period("o1"),
            Some(("2018-01-08".into(), "2019-06-30".into()))
        );
        assert!(!found[0].photos.contains("v1") && !found[1].photos.contains("before-move"));
    }

    #[test]
    fn a_school_is_named_like_any_other_place() {
        let lines = BTreeMap::from([(
            "s1".to_owned(),
            vec![line(Source::Sign, "Escola Básica do Lumiar — sports day")],
        )]);
        let spots = build(lines);
        let school = spots.iter().find(|s| s.photos.contains("s1")).unwrap();
        let text = render(school, &[], &mut |s| Some(s.to_owned())).0;
        assert!(
            school.inside == ["Escola Básica do Lumiar"] && text.contains("sports day"),
            "{text}"
        );
    }

    #[test]
    fn a_spot_the_map_names_nothing_at_has_no_empty_where_line() {
        let mut spot = build(BTreeMap::new())[0].clone();
        (spot.street, spot.area, spot.general_area) = (None, None, None);
        let text = render(&spot, &[], &mut |s| Some(s.to_owned())).0;
        assert!(
            !text.contains("- Where:") && text.contains("- Inside: Edifício Aurora\n"),
            "{text}"
        );
        spot.inside.clear();
        assert_eq!(map_hints(&spot), "The offline map names nothing here.");
    }

    #[test]
    fn home_is_named_without_its_house_number_and_comes_first() {
        let spots = build(BTreeMap::new());
        assert_eq!(spots[0].kind, SpotKind::Home);
        let text = render(&spots[0], &[], &mut |s| Some(s.to_owned())).0;
        assert!(
            text.contains("Where: Rua Nova, Boavista, near Porto")
                && text.contains("Inside: Edifício Aurora"),
            "{text}"
        );
    }

    #[test]
    fn no_coordinates_or_distances_are_written() {
        let lines = BTreeMap::from([("c1".to_owned(), vec![line(Source::Sign, "Café Lumière")])]);
        for spot in build(lines) {
            let text = render(&spot, &[], &mut |s| Some(s.to_owned())).0;
            for bad in ["41.1", "-8.6", " m ", "metres", "km"] {
                assert!(!text.contains(bad), "{bad} in {text}");
            }
        }
    }

    #[test]
    fn only_a_home_or_workplace_has_a_point_and_map_hints() {
        let spots = build(BTreeMap::new());
        assert_eq!(spots[0].point, Some(HOME));
        assert!(spots[1..].iter().all(|s| s.point.is_none()));
        assert_eq!(
            map_hints(&spots[0]),
            "The offline map says it is Rua Nova, Boavista, near Porto. Inside: Edifício Aurora."
        );
    }

    #[test]
    fn a_home_is_the_point_with_photos_on_the_most_days() {
        // The block's centre is the street; the flat has photos on three
        // days; a party next door has more photos but on one day.
        let flat = [41.17010, -8.63000];
        let party = [41.17010, -8.63040];
        let mut photos = vec![
            photo("a", flat, "2020-01-01"),
            photo("b", [flat[0] + 0.00005, flat[1]], "2020-02-01"),
            photo("c", [flat[0], flat[1] + 0.00005], "2020-03-01"),
        ];
        for i in 0..6 {
            photos.push(photo(&format!("p{i}"), party, "2020-04-01"));
        }
        let refs: Vec<&Photo> = photos.iter().collect();
        let point = busiest_point(&refs).unwrap();
        assert!(distance_m(point, flat) < 10., "{point:?}");
        assert!(busiest_point(&[]).is_none());
    }

    #[test]
    fn neighbours_count_far_from_greenwich_too() {
        // Two places 12 m apart, with three days between them, beat a place
        // 100 m south with two days, wherever the pair is.
        for (lat, lon) in [
            (35.68, 139.76),
            (-33.87, 151.21),
            (37.77, -122.42),
            (41.17, -8.63),
        ] {
            for k in 0..60 {
                let lon = lon + k as f64 * 0.000_013;
                let south = [lat, lon];
                let north = [lat + 12. / 111_000., lon];
                let away = [lat - 100. / 111_000., lon];
                let photos = [
                    photo("s", south, "2020-01-01"),
                    photo("n1", north, "2020-02-01"),
                    photo("n2", north, "2020-03-01"),
                    photo("a1", away, "2020-04-01"),
                    photo("a2", away, "2020-05-01"),
                ];
                let refs: Vec<&Photo> = photos.iter().collect();
                let point = busiest_point(&refs).unwrap();
                assert!(distance_m(point, away) > 50., "{lat}, {lon}: {point:?}");
            }
        }
    }

    #[test]
    fn clues_match_whole_names_or_distinctive_words() {
        assert!(clue_names("Receipt — CAFE LUMIERE Porto", "Café Lumière"));
        assert!(clue_names("Lumière, galão", "Café Lumière"));
        assert!(!clue_names("Café open daily", "Café Lumière"));
        assert!(!clue_names("Main Street", "Main Street"));
        // Strict on purpose: a partial name keeps the spot general, and Gemini can still search the clue.
        assert!(!clue_names(
            "tickets: Museu Serralves",
            "Fundação de Serralves"
        ));
        assert!(clue_names(
            "FUNDACAO SERRALVES bilhete",
            "Fundação de Serralves"
        ));
    }
}
