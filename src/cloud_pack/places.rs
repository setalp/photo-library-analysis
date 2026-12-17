//! Spots: each home and work period, and every other located photo grouped
//! within 75 m. Every spot is sent exactly, with its street and the places the
//! local map names in and around it, except a school where a possible child
//! is pictured, which is sent as its general area only. No coordinate or
//! distance goes into the pack; a home's or workplace's busiest point goes
//! only to Google Maps, to name the building there (see `map_hints`).
use super::names::fold;
use super::text::{Line, Source, informative};
use super::words;
use crate::maps::FeatureKind;
use std::collections::{BTreeMap, BTreeSet};

const GROUP_M: f64 = 75.0;
const VERY_NEAR_M: f64 = 35.0;
/// How close photos must be to count towards one point of a home or workplace.
const POINT_M: f64 = 15.0;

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
    /// The nearest district a map names, with its region and country (see
    /// `where_general`): all the pack says of a spot that is not exact.
    pub(crate) general_area: Option<String>,
    /// The neighbourhood the map says the spot is inside.
    pub(crate) area: Option<String>,
    pub(crate) exact: bool,
    pub(crate) street: Option<String>,
    pub(crate) inside: Vec<String>,
    pub(crate) very_near: Vec<String>,
    pub(crate) nearby: Vec<String>,
    /// A school or nursery where a possible child is pictured: named only as "a school".
    pub(crate) child_school: bool,
    /// That school's names as their distinctive words: text holding every
    /// word of one is hidden wherever it appears ("St Mary's sports day").
    pub(crate) school_names: Vec<Vec<String>>,
    pub(crate) clues: Vec<Line>,
    /// The clue that matched a nearby name.
    pub(crate) matched: Option<String>,
    /// The local map's best name for the spot, for the owner's place list on
    /// this Mac only. Never part of the pack unless the spot is exact.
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
    /// "near Ribeira, Porto, Portugal": the nearest district the maps name
    /// (never a housing estate; see `maps::nearest_area`), else the nearest
    /// town in the bundled list, so "near". `area`, the neighbourhood the
    /// spot is inside, stays out: it can be one housing estate.
    pub(crate) fn where_general(&self) -> String {
        match self.general_area.as_deref() {
            Some(general) => format!("near {general}"),
            None => "in an unnamed area".into(),
        }
    }
    /// Every place name this spot sends, so the name filter leaves them as they are.
    pub(crate) fn place_names(&self) -> Vec<&str> {
        // The area's parts one by one: a check matches a name word by word,
        // and "Boavista, Porto, Portugal" has commas between them.
        let mut names: Vec<&str> = self
            .general_area
            .as_deref()
            .into_iter()
            .flat_map(|t| t.split(", "))
            .chain(
                [self.area.as_deref(), self.street.as_deref()]
                    .into_iter()
                    .flatten(),
            )
            .collect();
        names.extend(
            self.inside
                .iter()
                .chain(&self.very_near)
                .chain(&self.nearby)
                .map(String::as_str),
        );
        names
    }
}

pub(crate) struct Inputs<'a> {
    pub(crate) photos: Vec<Photo>,
    pub(crate) bases: Vec<Base>,
    /// Photos taken on trips.
    pub(crate) away: &'a BTreeSet<String>,
    pub(crate) lines: &'a BTreeMap<String, Vec<Line>>,
    /// Photos showing someone who could be under 18.
    pub(crate) child_photos: &'a BTreeSet<String>,
    /// Photos someone else shared into the library.
    pub(crate) others: &'a BTreeSet<String>,
    /// Photos the owner is pictured in.
    pub(crate) owner_pictured: &'a BTreeSet<String>,
}

fn distance_m(a: [f64; 2], b: [f64; 2]) -> f64 {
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
/// Words for schools and school life, matched as whole words.
const SCHOOL: &[&str] = &[
    "school",
    "schools",
    "nursery",
    "kindergarten",
    "preschool",
    "montessori",
    "creche",
    "playschool",
    "playgroup",
    "daycare",
    "academy",
    "primary",
    "vidyalaya",
    "vidyalayam",
    "gymnasium",
    "lycee",
    "kita",
    "escola",
    "escuela",
    "colegio",
    "ecole",
    "scuola",
    "schule",
    "infant",
    "infants",
    "convent",
    "ptm",
    "skola",
    "skole",
    "szkola",
    "okul",
    "sekolah",
];
/// The same, written as several words.
const SCHOOL_PHRASES: &[&str] = &[
    "day care",
    "pre school",
    "sports day",
    "annual day",
    "report card",
    "parent teacher",
    "class teacher",
    "first day of school",
    "school run",
    "class photo",
];
/// Endings of compound words: "Grundschule", "Grundskola", "Playschool".
const SCHOOL_ENDINGS: &[&str] = &["schule", "school", "skola", "skole"];
/// Scripts written without spaces: matched anywhere.
const SCHOOL_SCRIPTS: &[&str] = &[
    "学校",
    "小学",
    "中学",
    "高校",
    "幼稚園",
    "保育園",
    "幼儿园",
    "学园",
    "학교",
    "유치원",
    "어린이집",
    "초등",
    "विद्यालय",
    "स्कूल",
    "पाठशाला",
    "مدرسة",
    "школа",
    "детский сад",
    "σχολείο",
];
pub(crate) fn school_like(text: &str) -> bool {
    let words = words(text);
    let joined = format!(" {} ", words.join(" "));
    let folded = fold(text);
    words.iter().any(|w| {
        SCHOOL.contains(&w.as_str())
            || SCHOOL_ENDINGS
                .iter()
                .any(|e| w.len() >= e.len() + 3 && w.ends_with(e))
    }) || SCHOOL_PHRASES
        .iter()
        .any(|p| joined.contains(&format!(" {p} ")))
        || SCHOOL_SCRIPTS.iter().any(|s| folded.contains(s))
}
/// Whether `text` holds every word of any of these names, whole and folded.
pub(crate) fn names_any(text: &str, names: &[Vec<String>]) -> bool {
    if names.is_empty() {
        return false;
    }
    let have = words(text);
    names
        .iter()
        .any(|name| !name.is_empty() && name.iter().all(|w| have.contains(w)))
}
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
            // An album name alone does not make a place worth naming. Found
            // before a child's school clues go, so spot numbers never depend
            // on who could be under 18 today.
            let clue = place_lines().any(|l| l.source != Source::Album);
            // Where someone who could be under 18 is pictured, no clue names a school.
            let child = photos.iter().any(|p| inputs.child_photos.contains(p));
            let mut seen = BTreeSet::new();
            let mut clues: Vec<Line> = place_lines()
                .filter(|l| !(child && school_like(&l.text)) && seen.insert(fold(&l.text)))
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
                exact: false,
                street: None,
                inside: vec![],
                very_near: vec![],
                nearby: vec![],
                child_school: false,
                school_names: vec![],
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
    // with a clue, and the rest; ties by first day.
    spots.sort_by_key(|(spot, _, clue)| order(spot, *clue));
    for (i, (spot, anchor, _)) in spots.iter_mut().enumerate() {
        spot.id = format!("S{:03}", i + 1);
        decide(spot, lookup(*anchor), inputs.child_photos);
    }
    spots.into_iter().map(|(s, _, _)| s).collect()
}

/// `clue`: a caption or sign was read at the spot.
fn order(spot: &Spot, clue: bool) -> (u8, std::cmp::Reverse<usize>, Option<String>, String) {
    let tier = match spot.kind {
        SpotKind::Home => 0,
        SpotKind::Work => 1,
        SpotKind::Other if spot.days.len() >= 2 && clue => 2,
        SpotKind::Other if spot.away && clue => 3,
        SpotKind::Other if spot.days.len() >= 2 => 4,
        SpotKind::Other if clue => 5,
        SpotKind::Other => 6,
    };
    let first_photo = spot.photos.iter().next().cloned().unwrap_or_default();
    (
        tier,
        std::cmp::Reverse(spot.days.len()),
        spot.days.iter().next().cloned(),
        first_photo,
    )
}

/// What the pack says of a spot: every spot is exact, except a school where
/// a possible child is pictured. A home or workplace near one stays exact,
/// without the school's name.
fn decide(spot: &mut Spot, nearby: Vec<Nearby>, child_photos: &BTreeSet<String>) {
    let child = spot.photos.iter().any(|p| child_photos.contains(p));
    let mut seen = BTreeSet::new();
    let mut named: Vec<(u8, String, bool)> = vec![];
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
                let school = matches!(place.kind, FeatureKind::Campus) || school_like(&place.name);
                let ring = if place.contained {
                    0
                } else if place.distance_m.is_some_and(|d| d <= VERY_NEAR_M) {
                    1
                } else {
                    2
                };
                named.push((ring, place.name.clone(), school));
            }
        }
    }
    spot.local = named
        .iter()
        .min_by_key(|(ring, _, _)| *ring)
        .map(|(_, name, _)| name.clone())
        .or_else(|| spot.street.clone());
    if child && named.iter().any(|(_, _, school)| *school) {
        spot.child_school = true;
        // The school's own words ("St Mary's"), so a caption naming it
        // without the word "school" is hidden too.
        let own: Vec<Vec<String>> = named
            .iter()
            .filter(|(_, _, school)| *school)
            .map(|(_, name, _)| {
                words(name)
                    .into_iter()
                    .filter(|w| {
                        w.chars().count() >= 3 && !GENERIC.contains(&w.as_str()) && !school_like(w)
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|w| !w.is_empty())
            .collect();
        spot.school_names = own;
        named.retain(|(_, _, school)| !school);
        let hidden = spot.school_names.clone();
        spot.clues
            .retain(|c| !school_like(&c.text) && !names_any(&c.text, &hidden));
    }
    spot.matched = spot
        .clues
        .iter()
        .find(|c| named.iter().any(|(_, name, _)| clue_names(&c.text, name)))
        .map(|c| c.text.clone());
    spot.exact = spot.kind != SpotKind::Other || !spot.child_school;
    if !spot.exact {
        spot.street = None;
        return;
    }
    for (ring, name, _) in named {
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

/// The general wording for a place the report names: its area when the spot
/// holding most of its photos is not exact.
pub(crate) fn spot_for<'a>(spots: &'a [Spot], photos: &BTreeSet<String>) -> Option<&'a Spot> {
    spots
        .iter()
        .map(|s| (s.photos.intersection(photos).count(), s))
        .filter(|(n, _)| *n > 0)
        .max_by(|a, b| a.0.cmp(&b.0).then(b.1.id.cmp(&a.1.id)))
        .map(|(_, s)| s)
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

/// One spot's lines. `filter` hides names and numbers in a clue and drops
/// the clue when it returns None. Place names are not filtered.
/// The spot's text, and the clue lines it shows (as read, before filtering).
pub(crate) fn render(
    spot: &Spot,
    findings: &[String],
    filter: &mut dyn FnMut(&str) -> Option<String>,
) -> (String, Vec<String>) {
    let mut out = format!("### {} · {}\n", spot.id, spot.kind_name());
    if let Some((first, last)) = &spot.period {
        out.push_str(&format!("- Period: {first} to {last}\n"));
    }
    if spot.exact {
        let (at, lists) = map_names(spot);
        if let Some(at) = at {
            out.push_str(&format!("- Where: {at}\n"));
        }
        for (label, names) in lists {
            out.push_str(&format!("- {label}: {names}\n"));
        }
    } else {
        out.push_str(&format!(
            "- Where: exact place kept on the Mac; {}\n",
            spot.where_general()
        ));
    }
    if spot.child_school {
        out.push_str(&format!(
            "- A school {} (name kept on the Mac)\n",
            spot.where_general()
        ));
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

    fn build(lines: BTreeMap<String, Vec<Line>>, children: BTreeSet<String>) -> Vec<Spot> {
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
            child_photos: &children,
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
        let spots = build(lines, BTreeSet::new());
        assert!(spots.iter().all(|s| s.exact));
        // A friend's home near a café visited once, with no clue of its own.
        let friend = spots.iter().find(|s| s.photos.contains("f1")).unwrap();
        assert!(!friend.photos.contains("c1") && friend.matched.is_none());
        let text = render(friend, &[], &mut |s| Some(s.to_owned())).0;
        assert!(
            text.contains("- Where: Rua das Flores, Cedofeita, near Porto\n")
                && text.contains("- Very near: Café Lumière\n"),
            "{text}"
        );

        let cafe = spots.iter().find(|s| s.photos.contains("c1")).unwrap();
        assert!(cafe.exact && cafe.photos.contains("c2"));
        let text = render(cafe, &["F-03".into()], &mut |s| Some(s.to_owned())).0;
        assert!(
            text.contains("Very near: Café Lumière") && text.contains("Matching clue"),
            "{text}"
        );
        assert!(!text.contains("12 Rua"), "{text}");
    }

    #[test]
    fn a_childs_school_is_only_a_school_in_its_area() {
        let lines = BTreeMap::from([
            (
                "s1".to_owned(),
                vec![line(Source::Sign, "Escola Básica do Lumiar — sports day")],
            ),
            ("s2".to_owned(), vec![line(Source::Caption, "first day!")]),
        ]);
        let spots = build(lines.clone(), BTreeSet::from(["s1".to_owned()]));
        let school = spots.iter().find(|s| s.photos.contains("s1")).unwrap();
        let text = render(school, &[], &mut |s| Some(s.to_owned())).0;
        assert!(
            school.child_school
                && !school.exact
                && !text.contains("Escola")
                && !text.contains("Lumiar")
                && text.contains("A school near Porto"),
            "{text}"
        );
        // Without a possible child it is named like any other place.
        let spots = build(lines, BTreeSet::new());
        let school = spots.iter().find(|s| s.photos.contains("s1")).unwrap();
        assert!(school.exact && school.inside == ["Escola Básica do Lumiar"]);
    }

    #[test]
    fn spot_numbers_do_not_depend_on_who_could_be_a_child() {
        // Whether someone is under 18 depends on today's date; spot numbers
        // stay the same from one day to the next.
        let lines = BTreeMap::from([(
            "s1".to_owned(),
            vec![line(Source::Sign, "Escola Básica do Lumiar — sports day")],
        )]);
        let ids = |children: BTreeSet<String>| -> Vec<(String, BTreeSet<String>)> {
            build(lines.clone(), children)
                .into_iter()
                .map(|s| (s.id, s.photos))
                .collect()
        };
        assert_eq!(ids(BTreeSet::new()), ids(BTreeSet::from(["s1".to_owned()])));
    }

    #[test]
    fn an_exact_spot_the_map_names_nothing_at_has_no_empty_where_line() {
        let mut spot = build(BTreeMap::new(), BTreeSet::new())[0].clone();
        assert!(spot.exact);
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
        let spots = build(BTreeMap::new(), BTreeSet::new());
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
        for spot in build(lines, BTreeSet::new()) {
            let text = render(&spot, &[], &mut |s| Some(s.to_owned())).0;
            for bad in ["41.1", "-8.6", " m ", "metres", "km"] {
                assert!(!text.contains(bad), "{bad} in {text}");
            }
        }
    }

    #[test]
    fn only_a_home_or_workplace_has_a_point_and_map_hints() {
        let spots = build(BTreeMap::new(), BTreeSet::new());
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
