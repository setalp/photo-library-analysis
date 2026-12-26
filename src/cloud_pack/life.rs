//! The owner's life at a glance, for the front of the pack: one line a year,
//! homes and workplaces in order with the moves between them, the cameras and
//! phones the owner used, every amount of money read in a photo, and where
//! and with whom each named person is pictured. Little here is new evidence:
//! it gathers what the later parts hold, so the dots are easier to join.
use super::people::Person;
use super::places::{Spot, SpotKind};
use super::{Dates, Located, Whose, by_count, count, fit, text};
use crate::model::Asset;
use crate::prediction::animal_domain::AnimalCard;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Ceilings only: a library that needs more keeps it all but the tail. They
/// count towards the pack's whole (see `cloud_pack::TOTAL_LIMIT`).
pub(super) const YEARS_LIMIT: usize = 50_000;
pub(super) const CAMERAS_LIMIT: usize = 30_000;
pub(super) const AMOUNTS_LIMIT: usize = 50_000;
pub(super) const CIRCLES_LIMIT: usize = 20_000;
pub(super) const QUESTIONS_LIMIT: usize = 15_000;
const PETS_LIMIT: usize = 10_000;
/// People researched one by one before the dossier, most days first.
const RESEARCH_LIMIT: usize = 40;
/// In a person's line: their places and companions, most first.
const PLACES_PER_PERSON: usize = 3;
const PEOPLE_PER_PERSON: usize = 4;
/// Days in one region in one year that make a stay worth naming in the
/// owner's own research: work or study away, more than a holiday.
const LONG_STAY_DAYS: usize = 10;
/// In a year's line.
const CAMERAS_PER_YEAR: usize = 3;
const PEOPLE_PER_YEAR: usize = 6;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Currency names and codes that, next to a number, make it an amount of
/// money. Codes that are also common words or tools ("try", "php", "rub")
/// and units of weight ("pounds") are left out; their signs still count.
const CURRENCY_WORDS: &[&str] = &[
    "rs", "inr", "usd", "eur", "gbp", "aud", "cad", "sgd", "aed", "sar", "qar", "chf", "jpy",
    "cny", "rmb", "hkd", "nzd", "sek", "nok", "dkk", "zar", "brl", "mxn", "idr", "myr", "thb",
    "krw", "pkr", "lkr", "npr", "bdt", "twd", "vnd", "ils", "egp", "ngn", "kes", "ghs", "uah",
    "pln", "czk", "huf", "ron", "clp", "cop", "ars", "kr", "zł", "kč", "lei", "rupees", "rupee",
    "dollars", "euros", "yen", "yuan", "pesos", "francs", "reais", "dirhams", "riyals", "ringgit",
    "baht", "rupiah", "naira",
];

/// "Cedofeita, Porto, Portugal" as "Cedofeita in Porto, Portugal".
fn in_words(area: &str) -> String {
    match area.split_once(", ") {
        Some((place, wider)) => format!("{place} in {wider}"),
        None => area.to_owned(),
    }
}

/// The region and country of an area: "Porto, Portugal".
fn wider(area: &str) -> &str {
    area.split_once(", ").map_or(area, |(_, wider)| wider)
}

/// "2011–2014", or "2013" for one year.
fn span<'a>(days: impl Iterator<Item = &'a str>) -> String {
    let years: BTreeSet<&str> = days.filter_map(|d| d.get(..4)).collect();
    match (years.first(), years.last()) {
        (Some(a), Some(b)) if a != b => format!("{a}–{b}"),
        (Some(a), _) => (*a).to_owned(),
        _ => String::new(),
    }
}

/// The months of `year` inside a period: "Feb–Dec", or "Feb" for one.
fn months_in(first: &str, last: &str, year: &str) -> Option<String> {
    let month = |day: &str| {
        day.get(5..7)?
            .parse::<usize>()
            .ok()
            .filter(|m| (1..=12).contains(m))
    };
    if first.get(..4)? > year || last.get(..4)? < year {
        return None;
    }
    let from = if first.starts_with(year) {
        month(first)?
    } else {
        1
    };
    let to = if last.starts_with(year) {
        month(last)?
    } else {
        12
    };
    Some(if from == to {
        MONTHS[from - 1].to_owned()
    } else {
        format!("{}–{}", MONTHS[from - 1], MONTHS[to - 1])
    })
}

fn kind_words(kind: SpotKind) -> Option<(&'static str, &'static str)> {
    match kind {
        SpotKind::Home => Some(("home", "Homes")),
        SpotKind::Work => Some(("workplace", "Workplaces")),
        SpotKind::Other => None,
    }
}

/// A year counts as regular with at least this many days, and at least one in
/// `REGULAR_SHARE` of the days in the busiest year.
const REGULAR_DAYS: usize = 3;
const REGULAR_SHARE: usize = 10;

/// From when someone, or a pet, is regularly pictured: the first regular year,
/// and the days before it. A stray early photo, a look-alike or one chance
/// meeting, is not when they came into the owner's life, so the pack says both.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Regular {
    from: Option<String>,
    days_before: usize,
}
impl Regular {
    fn new<'a>(days: impl Iterator<Item = &'a str>) -> Regular {
        let days: BTreeSet<&str> = days.collect();
        let mut by_year = BTreeMap::<&str, usize>::new();
        for year in days.iter().filter_map(|d| d.get(..4)) {
            *by_year.entry(year).or_default() += 1;
        }
        let busiest = by_year.values().copied().max().unwrap_or_default();
        let from = by_year
            .iter()
            .find(|(_, n)| **n >= REGULAR_DAYS && **n * REGULAR_SHARE >= busiest)
            .map(|(year, _)| *year);
        Regular {
            days_before: from.map_or(0, |from| days.iter().filter(|d| **d < from).count()),
            from: from.map(str::to_owned),
        }
    }

    /// "regularly pictured from 2009 (on 4 days before that)".
    fn words(&self) -> String {
        match &self.from {
            Some(from) if self.days_before > 0 => format!(
                "regularly pictured from {from} (on {} before that)",
                count(self.days_before, "day")
            ),
            Some(from) => format!("regularly pictured from {from}"),
            None => "pictured only now and then".into(),
        }
    }
}

/// "2003 (2), 2004 (7)": photos by year.
fn year_counts(by_year: &BTreeMap<&str, usize>) -> String {
    by_year
        .iter()
        .map(|(y, n)| format!("{y} ({n})"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The animals the owner named, by year like the people: a photo of another
/// animal put with a pet by its looks stands out as a stray year.
pub(super) fn pets_part(
    animals: &[AnimalCard],
    dates: Dates,
    whose: &Whose,
    clean: &mut dyn FnMut(&str) -> String,
) -> String {
    let lines: Vec<String> = animals
        .iter()
        .map(|animal| {
            let photos: BTreeSet<&str> = animal
                .occurrences
                .iter()
                .map(|o| o.source_id.as_str())
                .filter(|p| !whose.automatic.contains(*p))
                .collect();
            let mut by_year = BTreeMap::<&str, usize>::new();
            for year in photos.iter().filter_map(|p| dates.day(p)?.get(..4)) {
                *by_year.entry(year).or_default() += 1;
            }
            let days = photos
                .iter()
                .filter(|p| whose.owners_life(p))
                .filter_map(|p| dates.day(p));
            let mut line = format!(
                "- {}: in {}",
                clean(&animal.display_label),
                count(photos.len(), "photo")
            );
            if !by_year.is_empty() {
                let _ = write!(
                    line,
                    "; photos by year {}; {}",
                    year_counts(&by_year),
                    Regular::new(days).words()
                );
            }
            line.push('\n');
            line
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let heading = "## Pets\n\nAnimals the owner named. Their photos were put together by looks, so a few from years before the regular ones may show another animal.\n\n";
    fit(heading, lines.into_iter(), PETS_LIMIT).text
}

/// Where and with whom one named person other than the owner is pictured
/// (see `whereabouts`).
pub(super) struct Around<'a> {
    /// Photos by year.
    by_year: BTreeMap<&'a str, usize>,
    /// From when they are regularly in photos of the owner's own life.
    regular: Regular,
    /// Their places, most days first: as the pack names them, in plain words
    /// for a web search, and the days and years there.
    places: Vec<(String, String, usize, String)>,
    /// The people most often in the same photos, with how many, most first.
    with: Vec<(&'a Person, usize)>,
}
impl Around<'_> {
    /// The end of their line in the people part.
    pub(super) fn line(&self) -> String {
        let mut text = String::new();
        // Which years they were around: the people of one school, college or
        // workplace share them, wherever the photos were taken.
        if self.by_year.len() > 1 {
            let _ = write!(text, "; photos by year {}", year_counts(&self.by_year));
        }
        if !self.by_year.is_empty() {
            let _ = write!(text, "; {}", self.regular.words());
        }
        let at: Vec<String> = self
            .places
            .iter()
            .take(PLACES_PER_PERSON)
            .map(|(place, _, n, years)| format!("{place} ({}, {years})", count(*n, "day")))
            .collect();
        if !at.is_empty() {
            let _ = write!(text, "; pictured most {}", at.join(", "));
        }
        let with: Vec<String> = self
            .with
            .iter()
            .take(PEOPLE_PER_PERSON)
            .map(|(p, n)| format!("{} ({n})", p.label))
            .collect();
        if !with.is_empty() {
            let _ = write!(text, "; most often in photos with {}", with.join(", "));
        }
        text
    }
}

/// Where each named person other than the owner is pictured, and with whom:
/// the homes, workplaces and areas of their photos, by days, and the people
/// most often in the same photos. Who was around the owner, where and when,
/// is what ties a classmate's or a colleague's public profile to the owner.
/// Keyed by the person's ID.
pub(super) fn whereabouts<'a>(
    people: &'a [Person],
    appearances: &'a BTreeMap<String, BTreeSet<String>>,
    spots: &[Spot],
    in_photo: &BTreeMap<&str, Vec<&'a Person>>,
    dates: Dates<'a>,
    whose: &Whose,
) -> BTreeMap<String, Around<'a>> {
    let spot_of: BTreeMap<&str, &Spot> = spots
        .iter()
        .flat_map(|s| s.photos.iter().map(move |p| (p.as_str(), s)))
        .collect();
    let mut out = BTreeMap::new();
    for person in people.iter().filter(|p| !p.owner) {
        let photos: Vec<&str> = appearances
            .get(&person.id)
            .into_iter()
            .flatten()
            .map(String::as_str)
            .filter(|p| !whose.automatic.contains(*p))
            .collect();
        let mut by_year = BTreeMap::<&str, usize>::new();
        for year in photos.iter().filter_map(|p| dates.day(p)?.get(..4)) {
            *by_year.entry(year).or_default() += 1;
        }
        let mut places = BTreeMap::<(String, String), BTreeSet<&str>>::new();
        for photo in &photos {
            let (Some(spot), Some(day)) = (spot_of.get(photo), dates.day(photo)) else {
                continue;
            };
            let around = spot.general_area.as_deref().map(in_words);
            let place = match (kind_words(spot.kind), around) {
                (Some((kind, _)), around) => (
                    format!("at {}, a {kind}", spot.id),
                    match around {
                        Some(area) => format!("at the owner's {kind} around {area}"),
                        None => format!("at the owner's {kind}"),
                    },
                ),
                (None, Some(area)) => (format!("around {area}"), format!("around {area}")),
                (None, None) => continue,
            };
            places.entry(place).or_default().insert(day);
        }
        let places = by_count(places.iter().map(|(place, days)| (place, days.len())))
            .into_iter()
            .map(|((pack, words), n)| {
                let years = span(places[&(pack.clone(), words.clone())].iter().copied());
                (pack.clone(), words.clone(), n, years)
            })
            .collect();
        let mut with = BTreeMap::<&str, (&Person, usize)>::new();
        for photo in &photos {
            for other in in_photo.get(photo).into_iter().flatten() {
                if other.id != person.id {
                    with.entry(other.id.as_str()).or_insert((other, 0)).1 += 1;
                }
            }
        }
        let mut with: Vec<(&Person, usize)> = with.into_values().collect();
        with.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.label.cmp(&b.0.label)));
        out.insert(
            person.id.clone(),
            Around {
                by_year,
                regular: Regular::new(
                    photos
                        .iter()
                        .filter(|p| whose.owners_life(p))
                        .filter_map(|p| dates.day(p)),
                ),
                places,
                with,
            },
        );
    }
    out
}

/// Named people other than the owner who are often pictured together, as
/// groups: a class, a team at work, a family. Two are linked when they share
/// photos on at least `CIRCLE_DAYS` days and those days are at least
/// `CIRCLE_SHARE` of the geometric mean of their own days, so someone in most
/// photos, such as a partner, does not tie everyone together. A circle is a
/// linked group of at least `CIRCLE_SMALLEST`; members by days, most first.
pub(super) struct Circle<'a> {
    pub(super) members: Vec<&'a Person>,
    /// Days on which at least two members are pictured together.
    days: BTreeSet<&'a str>,
    /// Where those photos were taken, as the pack names it, by days.
    places: Vec<(String, usize)>,
    /// Of those days, how many the owner is pictured on too.
    with_owner: usize,
}
const CIRCLE_DAYS: usize = 2;
const CIRCLE_SHARE: f64 = 0.2;
const CIRCLE_SMALLEST: usize = 3;

impl Circle<'_> {
    /// "2007 (5), 2008 (9)": the days together, by year.
    fn years(&self) -> String {
        let mut by_year = BTreeMap::<&str, usize>::new();
        for year in self.days.iter().filter_map(|d| d.get(..4)) {
            *by_year.entry(year).or_default() += 1;
        }
        by_year
            .iter()
            .map(|(y, n)| format!("{y} ({n})"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub(super) fn circles<'a>(
    people: &'a [Person],
    spots: &[Spot],
    in_photo: &BTreeMap<&'a str, Vec<&'a Person>>,
    dates: Dates<'a>,
    whose: &Whose,
) -> Vec<Circle<'a>> {
    let index: BTreeMap<&str, usize> = people
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.owner)
        .map(|(i, p)| (p.id.as_str(), i))
        .collect();
    let mut own_days = vec![BTreeSet::<&str>::new(); people.len()];
    let mut together = BTreeMap::<(usize, usize), BTreeSet<&str>>::new();
    for (photo, pictured) in in_photo {
        if whose.automatic.contains(*photo) {
            continue;
        }
        let Some(day) = dates.day(photo) else {
            continue;
        };
        let members: Vec<usize> = pictured
            .iter()
            .filter_map(|p| index.get(p.id.as_str()).copied())
            .collect();
        for &a in &members {
            own_days[a].insert(day);
            for &b in members.iter().filter(|&&b| b > a) {
                together.entry((a, b)).or_default().insert(day);
            }
        }
    }
    // Groups by their strong links, strongest first. Someone joins a group
    // only when linked to most of its members, so two pairs pictured years
    // apart never chain into one circle through the person they share.
    let mut links: Vec<((usize, usize), usize)> = together
        .iter()
        .filter(|((a, b), days)| {
            let mean = ((own_days[*a].len() * own_days[*b].len()) as f64).sqrt();
            days.len() >= CIRCLE_DAYS && days.len() as f64 >= CIRCLE_SHARE * mean
        })
        .map(|(pair, days)| (*pair, days.len()))
        .collect();
    links.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
    let linked: BTreeSet<(usize, usize)> = links.iter().map(|(pair, _)| *pair).collect();
    let is_linked = |a: usize, b: usize| linked.contains(&(a.min(b), a.max(b)));
    let mut group_of: Vec<Option<usize>> = vec![None; people.len()];
    let mut groups: Vec<Vec<usize>> = vec![];
    for ((a, b), _) in &links {
        let (a, b) = (*a, *b);
        match (group_of[a], group_of[b]) {
            (None, None) => {
                group_of[a] = Some(groups.len());
                group_of[b] = Some(groups.len());
                groups.push(vec![a, b]);
            }
            (Some(g), None) | (None, Some(g)) => {
                let new = if group_of[a].is_none() { a } else { b };
                let links = groups[g].iter().filter(|&&m| is_linked(m, new)).count();
                if 2 * links > groups[g].len() {
                    groups[g].push(new);
                    group_of[new] = Some(g);
                }
            }
            (Some(g), Some(h)) if g != h => {
                let cross = groups[g]
                    .iter()
                    .flat_map(|&m| groups[h].iter().map(move |&n| (m, n)))
                    .filter(|&(m, n)| is_linked(m, n))
                    .count();
                if 2 * cross > groups[g].len() * groups[h].len() {
                    let moved = std::mem::take(&mut groups[h]);
                    for &m in &moved {
                        group_of[m] = Some(g);
                    }
                    groups[g].extend(moved);
                }
            }
            _ => {}
        }
    }
    let spot_of: BTreeMap<&str, &Spot> = spots
        .iter()
        .flat_map(|s| s.photos.iter().map(move |p| (p.as_str(), s)))
        .collect();
    let mut circles: Vec<Circle> = groups
        .into_iter()
        .filter(|g| g.len() >= CIRCLE_SMALLEST)
        .map(|mut group| {
            group.sort_by(|a, b| {
                own_days[*b]
                    .len()
                    .cmp(&own_days[*a].len())
                    .then(people[*a].label.cmp(&people[*b].label))
            });
            let ids: BTreeSet<&str> = group.iter().map(|&i| people[i].id.as_str()).collect();
            let mut days = BTreeSet::new();
            let mut owner_days = BTreeSet::new();
            let mut places = BTreeMap::<String, BTreeSet<&str>>::new();
            for (photo, pictured) in in_photo {
                let n = pictured
                    .iter()
                    .filter(|p| ids.contains(p.id.as_str()))
                    .count();
                let Some(day) = dates.day(photo).filter(|_| n >= 2) else {
                    continue;
                };
                if whose.automatic.contains(*photo) {
                    continue;
                }
                days.insert(day);
                if pictured.iter().any(|p| p.owner) {
                    owner_days.insert(day);
                }
                let place = spot_of.get(photo).and_then(|spot| {
                    match (kind_words(spot.kind), &spot.general_area) {
                        (Some((kind, _)), _) => Some(format!("at {}, a {kind}", spot.id)),
                        (None, Some(area)) => Some(format!("around {}", in_words(area))),
                        (None, None) => None,
                    }
                });
                if let Some(place) = place {
                    places.entry(place).or_default().insert(day);
                }
            }
            Circle {
                members: group.iter().map(|&i| &people[i]).collect(),
                with_owner: owner_days.len(),
                places: by_count(places.into_iter().map(|(p, d)| (p, d.len()))),
                days,
            }
        })
        .collect();
    circles.sort_by(|a, b| {
        (a.days.first(), &a.members[0].label).cmp(&(b.days.first(), &b.members[0].label))
    });
    circles
}

/// The circles part.
pub(super) fn circles_part(circles: &[Circle]) -> String {
    if circles.is_empty() {
        return String::new();
    }
    let items = circles.iter().map(|circle| {
        let names: Vec<&str> = circle.members.iter().map(|p| p.label.as_str()).collect();
        let mut line = format!(
            "- {}: pictured together on {}: {}",
            names.join(", "),
            count(circle.days.len(), "day"),
            circle.years()
        );
        let at: Vec<String> = circle
            .places
            .iter()
            .take(PLACES_PER_PERSON)
            .map(|(place, n)| format!("{place} ({})", count(*n, "day")))
            .collect();
        if !at.is_empty() {
            let _ = write!(line, "; mostly {}", at.join(", "));
        }
        let _ = writeln!(
            line,
            "; the owner is pictured with them on {} of those days",
            circle.with_owner
        );
        line
    });
    let heading = "## Circles\n\nNamed people often pictured together, as groups: a class, a team at work, a family. Each with the days at least two of them are pictured together, by year, and where.\n\n";
    fit(heading, items, CIRCLES_LIMIT).text
}

/// A stretch of the owner's life the photos do not place: years with no home
/// or no workplace found, at most `STRETCH_YEARS` together, and the named
/// people pictured most then.
pub(super) struct Stretch<'a> {
    pub(super) from: &'a str,
    pub(super) to: &'a str,
    pub(super) missing: &'static str,
    around: Vec<(&'a Person, usize)>,
}
const STRETCH_YEARS: i32 = 3;
const AROUND_PER_STRETCH: usize = 8;

impl Stretch<'_> {
    pub(super) fn years(&self) -> String {
        if self.from == self.to {
            self.from.to_owned()
        } else {
            format!("{}–{}", self.from, self.to)
        }
    }
    pub(super) fn has(&self, person: &Person) -> Option<usize> {
        self.around
            .iter()
            .find(|(p, _)| p.id == person.id)
            .map(|(_, n)| *n)
    }
}

pub(super) fn open_questions<'a>(
    dates: Dates<'a>,
    spots: &[Spot],
    in_photo: &BTreeMap<&str, Vec<&'a Person>>,
    whose: &Whose,
) -> Vec<Stretch<'a>> {
    let covered = |kind: SpotKind, year: &str| {
        spots.iter().any(|s| {
            s.kind == kind
                && s.period
                    .as_ref()
                    .is_some_and(|(first, last)| months_in(first, last, year).is_some())
        })
    };
    /// Each person pictured, by id, with their photos.
    type Counts<'a> = BTreeMap<&'a str, (&'a Person, usize)>;
    let mut years = BTreeMap::<&str, Counts>::new();
    for (id, day) in dates.dated() {
        if !whose.owners_life(id) {
            continue;
        }
        let Some(year) = day.get(..4) else { continue };
        let entry = years.entry(year).or_default();
        for person in in_photo.get(id).into_iter().flatten().filter(|p| !p.owner) {
            entry.entry(person.id.as_str()).or_insert((person, 0)).1 += 1;
        }
    }
    let mut stretches: Vec<(&str, &str, (bool, bool), Counts)> = vec![];
    // A year with both a home and a workplace ends the stretch before it.
    let mut placed = false;
    for (year, people) in years {
        let status = (covered(SpotKind::Home, year), covered(SpotKind::Work, year));
        if status == (true, true) {
            placed = true;
            continue;
        }
        let number = |y: &str| y.parse::<i32>().unwrap_or(0);
        match stretches.last_mut() {
            Some((from, to, last, around))
                if !placed
                    && *last == status
                    && number(year) - number(from) < STRETCH_YEARS
                    && number(year) - number(to) <= STRETCH_YEARS =>
            {
                *to = year;
                for (id, (person, n)) in people {
                    around.entry(id).or_insert((person, 0)).1 += n;
                }
            }
            _ => stretches.push((year, year, status, people)),
        }
        placed = false;
    }
    stretches
        .into_iter()
        .map(|(from, to, status, around)| {
            let mut around: Vec<(&Person, usize)> = around.into_values().collect();
            around.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.label.cmp(&b.0.label)));
            Stretch {
                from,
                to,
                missing: match status {
                    (false, false) => "where the owner lived, and studied or worked",
                    (true, _) => "where the owner studied or worked",
                    (false, true) => "where the owner lived",
                },
                around,
            }
        })
        .collect()
}

/// The open questions part.
pub(super) fn questions_part(stretches: &[Stretch]) -> String {
    if stretches.is_empty() {
        return String::new();
    }
    let items = stretches.iter().map(|stretch| {
        let mut line = format!(
            "- {}: the photos do not show {}",
            stretch.years(),
            stretch.missing
        );
        let around: Vec<String> = stretch
            .around
            .iter()
            .take(AROUND_PER_STRETCH)
            .map(|(p, n)| format!("{} ({n})", p.label))
            .collect();
        if !around.is_empty() {
            let _ = write!(line, "; pictured most then: {}", around.join(", "));
        }
        line.push('\n');
        line
    });
    let heading = "## Open questions\n\nStretches of the owner's life the photos do not place, with the named people pictured most then, counted in photos. Their own histories may settle them.\n\n";
    fit(heading, items, QUESTIONS_LIMIT).text
}

/// The web research request about the owner, sent first: their other names and
/// usernames, homes and workplaces with their years, long stays away, the
/// years the photos do not place and the circles around them, in words a
/// search can use, with no spot labels. None without a full name to search
/// for. Like the others' requests, it names only people who may be researched.
#[allow(clippy::too_many_arguments)]
pub(super) fn owner_request(
    prompt: &str,
    owner: &Person,
    other_names: &[String],
    usernames: &[String],
    dates: Dates,
    spots: &[Spot],
    located: &Located,
    whose: &Whose,
    circles: &[Circle],
    stretches: &[Stretch],
) -> Option<(String, String, String)> {
    let name = owner.name.as_deref()?;
    if !super::people::searchable(name) {
        return None;
    }
    let mut lines: Vec<String> = vec![];
    if !other_names.is_empty() {
        lines.push(format!("Also goes by: {}", other_names.join(", ")));
    }
    if !usernames.is_empty() {
        lines.push(format!(
            "Usernames made from their name, to try: {}",
            usernames.join(", ")
        ));
    }
    let mut bases: Vec<(&String, &String, &'static str, &str)> = spots
        .iter()
        .filter_map(|s| {
            let (kind, _) = kind_words(s.kind)?;
            let (first, last) = s.period.as_ref()?;
            Some((first, last, kind, s.general_area.as_deref()?))
        })
        .collect();
    bases.sort();
    for (first, last, kind, area) in bases {
        lines.push(format!(
            "A {kind} around {}, {}",
            in_words(area),
            span([first.as_str(), last.as_str()].into_iter())
        ));
    }
    let mut away = BTreeMap::<(&str, &str), BTreeSet<&str>>::new();
    for (id, day) in dates.dated() {
        if whose.owners_life(id)
            && located.trips.contains(id)
            && let (Some(year), Some(area)) = (day.get(..4), located.areas.get(id).copied())
        {
            away.entry((year, wider(area))).or_default().insert(day);
        }
    }
    for ((year, region), days) in away {
        if days.len() >= LONG_STAY_DAYS {
            lines.push(format!(
                "A long stay in {region} in {year}: photos on {}",
                count(days.len(), "day")
            ));
        }
    }
    for circle in circles {
        let members: Vec<&str> = circle
            .members
            .iter()
            .filter(|m| m.researched && !m.possible_child)
            .map(|m| m.label.as_str())
            .collect();
        if !members.is_empty() {
            lines.push(format!(
                "Around a group of {}; days together by year: {}",
                members.join(", "),
                circle.years()
            ));
        }
    }
    for stretch in stretches {
        lines.push(format!(
            "In {} their photos do not show {}",
            stretch.years(),
            stretch.missing
        ));
    }
    let context = if lines.is_empty() {
        "- Nothing beyond their name".to_owned()
    } else {
        lines
            .iter()
            .map(|l| format!("- {l}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let input = prompt
        .trim_end()
        .replace("{{OWNER}}", &owner.label)
        .replace("{{CONTEXT}}", &context);
    Some(("R00".into(), owner.label.clone(), input))
}

/// One web research request per named adult who may be researched, most
/// days first, up to `RESEARCH_LIMIT`: what the photos say about them in
/// words a search can use, with no spot labels. A name given to two people,
/// titles and case aside, is researched once, for the one with most days, as
/// both searches would find the same pages. Only the owner and people who
/// may be researched are named in it; children and people who are not to be
/// researched never are.
pub(super) fn research(
    prompt: &str,
    owner: &str,
    people: &[Person],
    around: &BTreeMap<String, Around>,
    circles: &[Circle],
    stretches: &[Stretch],
) -> Vec<(String, String, String)> {
    let named = |p: &Person| p.owner || (p.researched && !p.possible_child);
    let mut chosen: Vec<&Person> = people.iter().filter(|p| !p.owner && named(p)).collect();
    chosen.sort_by(|a, b| b.days.cmp(&a.days).then(a.label.cmp(&b.label)));
    let mut names = BTreeSet::new();
    chosen.retain(|p| names.insert(super::people::bare_words(&p.label)));
    chosen
        .into_iter()
        .take(RESEARCH_LIMIT)
        .enumerate()
        .map(|(i, person)| {
            let mut context = format!(
                "- In the owner's photos: {} on {}",
                count(person.photos, "photo"),
                count(person.days, "day")
            );
            if let Some((a, b)) = person.years {
                let _ = write!(
                    context,
                    ", {}",
                    if a == b {
                        a.to_string()
                    } else {
                        format!("{a}–{b}")
                    }
                );
            }
            context.push('\n');
            if let Some(around) = around.get(&person.id) {
                if around.by_year.len() > 1 {
                    let _ = writeln!(
                        context,
                        "- Photos by year: {}",
                        year_counts(&around.by_year)
                    );
                }
                let at: Vec<String> = around
                    .places
                    .iter()
                    .take(PLACES_PER_PERSON)
                    .map(|(_, words, n, years)| format!("{words} ({}, {years})", count(*n, "day")))
                    .collect();
                if !at.is_empty() {
                    let _ = writeln!(context, "- Pictured most: {}", at.join("; "));
                }
                let with: Vec<String> = around
                    .with
                    .iter()
                    .filter(|(p, _)| named(p))
                    .take(PEOPLE_PER_PERSON)
                    .map(|(p, n)| format!("{} ({n})", p.label))
                    .collect();
                if !with.is_empty() {
                    let _ = writeln!(context, "- Most often in photos with: {}", with.join(", "));
                }
            }
            for circle in circles
                .iter()
                .filter(|c| c.members.iter().any(|m| m.id == person.id))
            {
                let others: Vec<&str> = circle
                    .members
                    .iter()
                    .filter(|m| m.id != person.id && named(m))
                    .map(|m| m.label.as_str())
                    .collect();
                if !others.is_empty() {
                    let _ = writeln!(
                        context,
                        "- Often pictured as a group with {}; days together by year: {}",
                        others.join(", "),
                        circle.years()
                    );
                }
            }
            // A stretch they are in only once says little about them.
            for stretch in stretches {
                if let Some(n) = stretch.has(person).filter(|n| *n >= 2) {
                    let _ = writeln!(
                        context,
                        "- In {} the owner's photos do not show {}; {} is in {} from those years.",
                        stretch.years(),
                        stretch.missing,
                        person.label,
                        count(n, "photo")
                    );
                }
            }
            let input = prompt
                .trim_end()
                .replace("{{OWNER}}", owner)
                .replace("{{NAME}}", &person.label)
                .replace("{{CONTEXT}}", context.trim_end());
            (format!("R{:02}", i + 1), person.label.clone(), input)
        })
        .collect()
}

/// The camera or phone each photo's own data names, by photo ID.
pub(super) fn devices(sources: &BTreeMap<String, Asset>) -> BTreeMap<&str, String> {
    sources
        .values()
        .filter_map(|asset| {
            let exif = |field: &str| {
                asset
                    .metadata
                    .values
                    .iter()
                    .find(|v| v.source == "exif" && v.field == field)
                    .and_then(|v| v.value.as_str())
                    .map(|v| v.trim_matches(|c: char| c.is_whitespace() || c == '\0'))
                    .filter(|v| !v.is_empty())
            };
            let model = exif("camera_model")?;
            Some((asset.id.as_str(), device_name(exif("camera_make"), model)))
        })
        .collect()
}

/// The model, after its make unless the model already names it: "Canon
/// PowerShot G7 X", "Apple iPhone 12".
fn device_name(make: Option<&str>, model: &str) -> String {
    let lower = model.to_lowercase();
    match make {
        Some(make)
            if !make
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w.chars().count() >= 4 && lower.contains(&w.to_lowercase())) =>
        {
            format!("{make} {model}")
        }
        _ => model.to_owned(),
    }
}

/// One line a year, oldest first: photos and days, homes and workplaces with
/// their months, trips by region in days, the cameras used most and the
/// people pictured most. Then homes and workplaces in order, with the moves
/// between them.
pub(super) fn years(
    dates: Dates,
    spots: &[Spot],
    located: &Located,
    in_photo: &BTreeMap<&str, Vec<&Person>>,
    whose: &Whose,
    devices: &BTreeMap<&str, String>,
) -> String {
    #[derive(Default)]
    struct Year<'a> {
        photos: usize,
        days: BTreeSet<&'a str>,
        trips: BTreeMap<&'a str, BTreeSet<&'a str>>,
        cameras: BTreeMap<&'a str, usize>,
        people: BTreeMap<&'a str, usize>,
    }
    let mut years = BTreeMap::<&str, Year>::new();
    for (id, day) in dates.dated() {
        if !whose.owners_life(id) {
            continue;
        }
        let Some(year) = day.get(..4) else { continue };
        let entry = years.entry(year).or_default();
        entry.photos += 1;
        entry.days.insert(day);
        if located.trips.contains(id)
            && let Some(area) = located.areas.get(id).copied()
        {
            entry.trips.entry(wider(area)).or_default().insert(day);
        }
        if !whose.others.contains(id)
            && let Some(device) = devices.get(id)
        {
            *entry.cameras.entry(device.as_str()).or_default() += 1;
        }
        for person in in_photo.get(id).into_iter().flatten().filter(|p| !p.owner) {
            *entry.people.entry(person.label.as_str()).or_default() += 1;
        }
    }
    let bases: Vec<&Spot> = spots
        .iter()
        .filter(|s| kind_words(s.kind).is_some() && s.period.is_some())
        .collect();
    let lines = years.iter().map(|(year, data)| {
        let mut line = format!(
            "- {year}: {} on {}",
            count(data.photos, "photo"),
            count(data.days.len(), "day")
        );
        for spot in &bases {
            let (Some((kind, _)), Some((first, last))) = (kind_words(spot.kind), &spot.period)
            else {
                continue;
            };
            if let Some(months) = months_in(first, last, year) {
                let _ = write!(line, "; {kind} {} ({months})", spot.id);
            }
        }
        let trips: Vec<String> = by_count(
            data.trips
                .iter()
                .map(|(region, days)| (*region, days.len())),
        )
        .into_iter()
        .map(|(region, n)| format!("{region} ({})", count(n, "day")))
        .collect();
        if !trips.is_empty() {
            let _ = write!(line, "; trips to {}", trips.join(", "));
        }
        let cameras: Vec<String> = by_count(data.cameras.iter().map(|(c, n)| (*c, *n)))
            .into_iter()
            .take(CAMERAS_PER_YEAR)
            .map(|(camera, n)| format!("{camera} ({n})"))
            .collect();
        if !cameras.is_empty() {
            let _ = write!(line, "; cameras {}", cameras.join(", "));
        }
        let people: Vec<String> = by_count(data.people.iter().map(|(p, n)| (*p, *n)))
            .into_iter()
            .take(PEOPLE_PER_YEAR)
            .map(|(person, n)| format!("{person} ({n})"))
            .collect();
        if !people.is_empty() {
            let _ = write!(line, "; pictured most {}", people.join(", "));
        }
        line.push('\n');
        line
    });
    let heading = "## Year by year\n\nOldest first. Homes and workplaces with the months they span that year; trips by region, in days; cameras and people in photos.\n\n";
    let mut text = fit(heading, lines, YEARS_LIMIT).text;
    for kind in [SpotKind::Home, SpotKind::Work] {
        let Some((_, title)) = kind_words(kind) else {
            continue;
        };
        let mut list: Vec<(&Spot, &String, &String)> = bases
            .iter()
            .filter(|s| s.kind == kind)
            .filter_map(|s| s.period.as_ref().map(|(a, b)| (*s, a, b)))
            .collect();
        if list.is_empty() {
            continue;
        }
        list.sort_by_key(|(s, first, _)| (*first, &s.id));
        let _ = writeln!(
            text,
            "{title} in order, each from its first photo there to its last:"
        );
        let mut previous: Option<&String> = None;
        let mut earlier: Vec<&Spot> = vec![];
        for (spot, first, last) in list {
            let _ = write!(text, "- {}: {first} to {last}", spot.id);
            if let Some(area) = &spot.general_area {
                let _ = write!(text, ", around {}", in_words(area));
            }
            if let Some(before) = previous.filter(|before| *before < first) {
                let _ = write!(text, "; the move came between {before} and {first}");
            }
            if let Some(near) = nearest_earlier(spot, &earlier) {
                text.push_str(&near);
            }
            earlier.push(spot);
            text.push('\n');
            previous = Some(previous.map_or(last, |p| p.max(last)));
        }
        text.push('\n');
    }
    text
}

/// Within this distance, an earlier home or workplace nearby is named with
/// how far it is, so the same street or area is not read as the same place.
const NEARBY_BASE_M: f64 = 2_000.;
/// Closer than this, two homes may be in the same building: each position is
/// good to about 15 metres, and a building can be long.
const SAME_BUILDING_M: f64 = 100.;

/// "; 260 m from S004, not the same building", for the nearest earlier home
/// or workplace within `NEARBY_BASE_M`.
pub(super) fn nearest_earlier(spot: &Spot, earlier: &[&Spot]) -> Option<String> {
    let at = spot.point?;
    let (other, m) = earlier
        .iter()
        .filter_map(|e| Some((*e, super::places::distance_m(at, e.point?))))
        .filter(|(_, m)| *m < NEARBY_BASE_M)
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    Some(if m < SAME_BUILDING_M {
        format!(
            "; within {SAME_BUILDING_M:.0} m of {}, perhaps the same building",
            other.id
        )
    } else {
        // To the nearest 10 m: the positions are not finer than that.
        let m = (m / 10.).round() * 10.;
        format!("; {m:.0} m from {}, not the same building", other.id)
    })
}

/// A camera used on one day only, with this many photos or more, is likely
/// someone else's, such as a photographer's at an event.
const ONE_DAY_PHOTOS: usize = 20;

/// Someone in a one-day camera's photos who is also in another camera's
/// photos this many days either side checks its date.
const PEOPLE_CHECK_DAYS: i64 = 3;
/// Someone checks a camera's date only when their days, each widened to the
/// check's window, cover less than one in `CHANCE_SHARE` of the library's days.
const CHANCE_SHARE: usize = 2;

/// What checks a one-day camera's clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Check {
    /// Another of the owner's cameras took photos that day.
    Cameras,
    /// Someone in its photos is in another camera's photos within
    /// `PEOPLE_CHECK_DAYS`.
    People,
    /// Nothing.
    Unchecked,
}

/// A camera used on one day only: its photos, and what checks its clock.
pub(super) struct OneDay<'a> {
    pub(super) device: &'a str,
    pub(super) photos: usize,
    pub(super) check: Check,
}
impl OneDay<'_> {
    /// "Pentax K-3 (30 photos), the only day it was used; no other camera
    /// took a photo that day, ..."
    pub(super) fn describe(&self) -> String {
        let check = match self.check {
            Check::Cameras => "other cameras took photos that day too".to_owned(),
            Check::People => format!(
                "people in its photos are in other cameras' photos within {PEOPLE_CHECK_DAYS} days, so the date is likely right"
            ),
            Check::Unchecked => unchecked(),
        };
        format!(
            "{} ({}), the only day it was used; {check}",
            self.device,
            super::count(self.photos, "photo")
        )
    }
}

/// Why a one-day camera's date may be wrong.
fn unchecked() -> String {
    format!(
        "no other camera took a photo that day, and no one in its photos is in other photos within {PEOPLE_CHECK_DAYS} days, so the date is unchecked and may be wrong"
    )
}

/// The owner's own photos (none shared in by others) by camera: how many,
/// and on which days.
fn by_device<'a>(
    devices: &'a BTreeMap<&str, String>,
    dates: Dates<'a>,
    whose: &Whose,
) -> BTreeMap<&'a str, (usize, BTreeSet<&'a str>)> {
    let mut by_device = BTreeMap::<&str, (usize, BTreeSet<&str>)>::new();
    for (id, device) in devices {
        if whose.others.contains(*id) || whose.automatic.contains(*id) {
            continue;
        }
        let entry = by_device.entry(device.as_str()).or_default();
        entry.0 += 1;
        entry.1.extend(dates.day(id));
    }
    by_device
}

/// Cameras used on one day only, with many photos, by that day, each with
/// what checks its clock: another camera that day, or someone in its photos
/// who is in another camera's photos within a few days.
pub(super) fn one_day_cameras<'a>(
    devices: &'a BTreeMap<&str, String>,
    dates: Dates<'a>,
    whose: &Whose,
    in_photo: &BTreeMap<&str, Vec<&Person>>,
) -> BTreeMap<&'a str, Vec<OneDay<'a>>> {
    let by_device = by_device(devices, dates, whose);
    let mut cameras_on = BTreeMap::<&str, usize>::new();
    for (_, days) in by_device.values() {
        for day in days {
            *cameras_on.entry(day).or_default() += 1;
        }
    }
    let parse = |day: &str| chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").ok();
    // Someone pictured on so many of the library's days that one of them
    // likely falls within a few days of any date checks nothing: the owner,
    // and often a partner. The chance is about the window's share of days.
    let all_days = dates
        .dated()
        .filter(|(id, _)| !whose.automatic.contains(*id))
        .map(|(_, day)| day)
        .collect::<BTreeSet<_>>()
        .len();
    let window = 2 * PEOPLE_CHECK_DAYS as usize + 1;
    let pictured_by_chance = |days: usize| days * window * CHANCE_SHARE > all_days;
    // Each person's photos: the day, and the camera ("" when none is named).
    let mut seen = BTreeMap::<&str, Vec<(chrono::NaiveDate, &str)>>::new();
    for (id, people) in in_photo {
        if whose.automatic.contains(*id) {
            continue;
        }
        let Some(day) = dates.day(id).and_then(parse) else {
            continue;
        };
        let device = devices.get(id).map_or("", String::as_str);
        for person in people {
            seen.entry(&person.id).or_default().push((day, device));
        }
    }
    let mut out = BTreeMap::<&str, Vec<OneDay>>::new();
    for (device, (photos, days)) in &by_device {
        let (Some(day), 1) = (days.first().copied(), days.len()) else {
            continue;
        };
        if *photos < ONE_DAY_PHOTOS {
            continue;
        }
        let check = if cameras_on.get(day).is_some_and(|n| *n > 1) {
            Check::Cameras
        } else {
            let when = parse(day);
            let in_it: BTreeSet<&str> = devices
                .iter()
                .filter(|(id, d)| d.as_str() == *device && dates.day(id) == Some(day))
                .flat_map(|(id, _)| in_photo.get(*id).into_iter().flatten())
                .filter(|p| !p.owner && !pictured_by_chance(p.days))
                .map(|p| p.id.as_str())
                .collect();
            let elsewhere = in_it.iter().any(|person| {
                seen.get(person).into_iter().flatten().any(|(d, other)| {
                    *other != *device
                        && when.is_some_and(|w| (*d - w).num_days().abs() <= PEOPLE_CHECK_DAYS)
                })
            });
            if elsewhere {
                Check::People
            } else {
                Check::Unchecked
            }
        };
        out.entry(day).or_default().push(OneDay {
            device,
            photos: *photos,
            check,
        });
    }
    out
}

/// The owner's own photos by the camera or phone that took them, in the
/// order first used, with how many and over which days; `one_day` from
/// `one_day_cameras`.
pub(super) fn cameras(
    devices: &BTreeMap<&str, String>,
    dates: Dates,
    whose: &Whose,
    one_day: &BTreeMap<&str, Vec<OneDay>>,
) -> String {
    let by_device = by_device(devices, dates, whose);
    if by_device.is_empty() {
        return String::new();
    }
    let mut list: Vec<(&str, usize, &BTreeSet<&str>)> = by_device
        .iter()
        .map(|(d, (n, days))| (*d, *n, days))
        .collect();
    // Undated ones last.
    list.sort_by_key(|(device, _, days)| (days.first().is_none(), days.first().copied(), *device));
    let items = list.into_iter().map(|(device, n, days)| {
        let when = match (days.first(), days.last()) {
            (Some(a), Some(b)) if a != b => format!("{a} to {b}"),
            (Some(a), _) => (*a).to_owned(),
            _ => "undated".to_owned(),
        };
        let alone = days
            .first()
            .and_then(|d| one_day.get(d))
            .and_then(|list| list.iter().find(|c| c.device == device))
            .filter(|c| c.check == Check::Unchecked);
        let note = if alone.is_some() {
            format!("; the only day it was used, and {}", unchecked())
        } else {
            String::new()
        };
        format!(
            "- {device}: {} on {}, {when}{note}\n",
            count(n, "photo"),
            count(days.len(), "day")
        )
    });
    let heading = "## Cameras and phones\n\nThe owner's own photos (none shared in by others) by the camera or phone their data names, in the order first used. A model used on only a few days, however many photos it took, is likely someone else's: a friend's camera or a photographer's at an event, its photos sent on.\n\n";
    fit(heading, items, CAMERAS_LIMIT).text
}

/// Whether a line of text holds an amount of money: a currency sign or code
/// next to a number ("₹450", "Rs. 8,500", "45 EUR", "45,90 €", "1,200円"), or
/// "500/-". Full-width digits count.
pub(super) fn has_amount(text: &str) -> bool {
    const SIGNS: &[char] = super::numbers::CURRENCY;
    /// Written after an amount only: yen, yuan and won.
    const AFTER: &[char] = &['円', '元', '원'];
    let digit = |c: &char| c.is_ascii_digit() || ('０'..='９').contains(c);
    let chars: Vec<char> = text.chars().collect();
    let digit_at = |i: Option<usize>| i.and_then(|i| chars.get(i)).is_some_and(digit);
    // Right after a digit, or after a digit and a space.
    let follows_digit = |i: usize| {
        digit_at(i.checked_sub(1)) || (i >= 2 && chars[i - 1] == ' ' && digit_at(Some(i - 2)))
    };
    let signed = chars.iter().enumerate().any(|(i, c)| {
        (SIGNS.contains(c)
            && (digit_at(Some(i + 1))
                || (chars.get(i + 1) == Some(&' ') && digit_at(Some(i + 2)))
                || follows_digit(i)))
            || (AFTER.contains(c) && follows_digit(i))
    });
    if signed {
        return true;
    }
    let bare = |t: &str| {
        t.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let number = |t: &str| {
        let t = bare(t);
        t.starts_with(|c: char| digit(&c))
            && t.chars()
                .all(|c| digit(&c) || matches!(c, ',' | '.' | '，' | '．'))
    };
    let tokens: Vec<&str> = text.split_whitespace().collect();
    tokens.iter().enumerate().any(|(i, token)| {
        let word = bare(token);
        let currency = CURRENCY_WORDS.contains(&word.as_str());
        // A code run into an amount: "Rs.3,120", "INR2,430.50". Bare digits
        // after a code ("RS40213") are a reference number.
        let joined = CURRENCY_WORDS.iter().any(|code| {
            word.strip_prefix(code).is_some_and(|rest| {
                let amount = rest.trim_start_matches('.');
                amount.starts_with(|c: char| c.is_ascii_digit())
                    && (rest.starts_with('.') || amount.contains([',', '.']))
            })
        }) && token.chars().next().is_some_and(char::is_alphabetic);
        let dashed = token
            .strip_suffix("/-")
            .is_some_and(|n| !n.is_empty() && number(n));
        joined
            || dashed
            || (currency
                && (tokens.get(i + 1).is_some_and(|t| number(t))
                    || i.checked_sub(1).is_some_and(|j| number(tokens[j]))))
    })
}

/// Every passage of photo text that holds an amount of money, with the line
/// either side of each amount, by day: rent, deposits, premiums, bills,
/// prices and orders. `clean` filters each passage's lines together.
pub(super) fn amounts(
    dates: Dates,
    lines: &BTreeMap<String, Vec<text::Line>>,
    clean: &mut dyn FnMut(&[&str]) -> Vec<String>,
) -> String {
    let mut seen = BTreeSet::new();
    let mut items: Vec<(Option<&str>, String)> = vec![];
    for (id, photo) in lines {
        let hits: Vec<usize> = photo
            .iter()
            .enumerate()
            .filter(|(_, l)| has_amount(&l.text))
            .map(|(i, _)| i)
            .collect();
        // Passages: each amount and the lines either side, joined where they meet.
        let mut passages: Vec<(usize, usize)> = vec![];
        for i in hits {
            let (from, to) = (i.saturating_sub(1), (i + 1).min(photo.len() - 1));
            match passages.last_mut() {
                Some((_, end)) if from <= *end + 1 => *end = to,
                _ => passages.push((from, to)),
            }
        }
        for (from, to) in passages {
            let window: Vec<&str> = photo[from..=to].iter().map(|l| l.text.as_str()).collect();
            let text = clean(&window).join(" | ");
            if !seen.insert(super::names::fold(&text)) {
                continue;
            }
            let kind = if photo[from..=to].iter().any(|l| l.screen) {
                "a screenshot"
            } else if photo[from..=to].iter().any(|l| l.document) {
                "a document"
            } else {
                "a photo"
            };
            let day = dates.day(id);
            items.push((day, format!("{}, {kind}: {text}", day.unwrap_or("undated"))));
        }
    }
    if items.is_empty() {
        return String::new();
    }
    // By day; undated last.
    items.sort_by(|a, b| (a.0.is_none(), a.0, &a.1).cmp(&(b.0.is_none(), b.0, &b.1)));
    let heading = "## Amounts read in photos\n\nEvery passage of photo text with an amount of money in it, by day. The same text also appears in its place in the parts below.\n\n";
    fit(
        heading,
        items.into_iter().map(|(_, item)| format!("- {item}\n")),
        AMOUNTS_LIMIT,
    )
    .text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(id: &str, owner: bool, days: usize, child: bool) -> Person {
        Person {
            id: id.into(),
            label: id.into(),
            name: Some(id.into()),
            owner,
            researched: !owner,
            photos: days,
            days,
            years: None,
            possible_child: child,
        }
    }

    fn dated(day: &str) -> Asset {
        Asset {
            id: String::new(),
            kind: "still".into(),
            copies: vec![],
            metadata: Default::default(),
            capture_day: Some(day.into()),
            capture_utc: None,
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "camera".into(),
        }
    }

    /// A made-up library: a class pictured together in 2008, a partner in
    /// almost every photo from 2015, and a child.
    struct Library {
        people: Vec<Person>,
        photos: Vec<(String, String, Vec<usize>)>,
    }
    impl Library {
        fn new() -> Library {
            let names = [
                ("Ada Owner", true, false),
                ("Jo Partner", false, false),
                ("Kim Class", false, false),
                ("Lee Class", false, false),
                ("Max Class", false, false),
                ("Ned Once", false, false),
                ("Pip Child", false, true),
            ];
            let mut photos = vec![];
            let mut add = |day: String, who: Vec<usize>| {
                photos.push((format!("p{}", photos.len()), day, who));
            };
            for d in 1..=6 {
                add(format!("2008-03-{d:02}"), vec![0, 2, 3, 4]);
            }
            add("2008-04-01".into(), vec![2, 3]);
            for d in 1..=28 {
                add(format!("2015-02-{d:02}"), vec![0, 1]);
                add(format!("2016-02-{d:02}"), vec![0, 1, 6]);
            }
            // The partner once with the class, and someone pictured once with two of them.
            add("2009-05-05".into(), vec![1, 2, 3]);
            add("2009-05-06".into(), vec![2, 5]);
            let people = names
                .iter()
                .map(|(name, owner, child)| person(name, *owner, 0, *child))
                .collect();
            Library { people, photos }
        }
    }

    #[test]
    fn a_stray_early_photo_is_not_when_someone_came_into_the_owners_life() {
        let days = |year: i32, n: usize| -> Vec<String> {
            (1..=n).map(|d| format!("{year}-05-{d:02}")).collect()
        };
        let words =
            |days: &[Vec<String>]| Regular::new(days.iter().flatten().map(String::as_str)).words();
        // Two early days, then years of photos.
        assert_eq!(
            words(&[days(2005, 1), days(2008, 1), days(2012, 6), days(2013, 20)]),
            "regularly pictured from 2012 (on 2 days before that)"
        );
        // Three days are too few beside a year of sixty.
        let mut busy = days(2016, 30);
        busy.extend((1..=30).map(|d| format!("2016-07-{d:02}")));
        assert_eq!(
            words(&[days(2010, 3), busy]),
            "regularly pictured from 2016 (on 3 days before that)"
        );
        // From the start, with a thin year after.
        assert_eq!(
            words(&[days(2010, 4), days(2011, 1)]),
            "regularly pictured from 2010"
        );
        // Many photos on one day are one day.
        let party = vec!["2010-05-01".to_owned(); 9];
        assert_eq!(words(&[party]), "pictured only now and then");
        assert_eq!(words(&[]), "pictured only now and then");
    }

    #[test]
    fn pets_are_told_by_year_and_from_when_they_are_regular() {
        use crate::animals::{SceneStatus, Species, SpeciesCandidate};
        use crate::prediction::animal_domain::{IdentityState, Occurrence};
        use crate::prediction::*;
        let sighted = ["2011-02-03", "2019-06-01", "2019-06-02", "2019-06-03"];
        let sources: BTreeMap<String, Asset> = sighted
            .iter()
            .enumerate()
            .map(|(i, day)| (format!("p{i}"), dated(day)))
            .collect();
        let typed = BTreeSet::new();
        let dates = Dates {
            sources: &sources,
            typed: &typed,
        };
        let whose = Whose {
            automatic: BTreeSet::new(),
            others: BTreeSet::new(),
            partner: BTreeSet::new(),
            owner: BTreeSet::new(),
        };
        let card = AnimalCard {
            subject: SubjectRef {
                kind: SubjectKind::Animal,
                id: "a1".into(),
                generation: "fixture".into(),
                membership_revision: None,
            },
            display_label: "Biscuit".into(),
            species_candidates: vec![SpeciesCandidate {
                species: Species::Dog,
                score: 0.9,
            }],
            identity_state: IdentityState::Experimental,
            empirical_validation: DomainCoverage {
                state: CoverageState::Unavailable,
                reason: "fixture".into(),
                examined_sources: 4,
            },
            occurrences: (0..sighted.len())
                .map(|i| Occurrence {
                    observation_id: format!("o{i}"),
                    source_id: format!("p{i}"),
                    scene_status: SceneStatus::Unknown,
                    bbox: [0.1, 0.1, 0.5, 0.5],
                    thumbnail: String::new(),
                    detector_generation: "fixture".into(),
                    scene_evidence_ids: BTreeSet::new(),
                    participant_link: false,
                    embedding_available: None,
                })
                .collect(),
            first_day: None,
            last_day: None,
            uncertain_associations: vec![],
            predecessor_revisions: BTreeSet::new(),
            associated_people: BTreeSet::new(),
            associated_places: BTreeSet::new(),
        };
        let text = pets_part(&[card], dates, &whose, &mut |l| l.to_owned());
        assert!(
            text.starts_with("## Pets\n") && text.contains(
                "- Biscuit: in 4 photos; photos by year 2011 (1), 2019 (3); regularly pictured from 2019 (on 1 day before that)\n"
            ),
            "{text}"
        );
        assert_eq!(pets_part(&[], dates, &whose, &mut |l| l.to_owned()), "");
    }

    #[test]
    fn circles_open_questions_and_research_come_from_who_is_pictured_when() {
        let library = Library::new();
        let mut people = library.people.clone();
        for (i, p) in people.iter_mut().enumerate() {
            let days: BTreeSet<&str> = library
                .photos
                .iter()
                .filter(|(_, _, who)| who.contains(&i))
                .map(|(_, d, _)| d.as_str())
                .collect();
            (p.photos, p.days) = (days.len(), days.len());
        }
        let sources: BTreeMap<String, Asset> = library
            .photos
            .iter()
            .map(|(id, day, _)| {
                (
                    id.clone(),
                    Asset {
                        id: id.clone(),
                        ..dated(day)
                    },
                )
            })
            .collect();
        let typed = BTreeSet::new();
        let dates = Dates {
            sources: &sources,
            typed: &typed,
        };
        let in_photo: BTreeMap<&str, Vec<&Person>> = library
            .photos
            .iter()
            .map(|(id, _, who)| (id.as_str(), who.iter().map(|&i| &people[i]).collect()))
            .collect();
        let appearances: BTreeMap<String, BTreeSet<String>> = people
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let photos = library
                    .photos
                    .iter()
                    .filter(|(_, _, who)| who.contains(&i))
                    .map(|(id, _, _)| id.clone())
                    .collect();
                (p.id.clone(), photos)
            })
            .collect();
        let whose = Whose {
            automatic: BTreeSet::new(),
            others: BTreeSet::new(),
            partner: BTreeSet::new(),
            owner: BTreeSet::new(),
        };

        // The class is a circle; the partner, in most photos, does not join it,
        // and two people are not a circle.
        let circles = circles(&people, &[], &in_photo, dates, &whose);
        assert_eq!(circles.len(), 1);
        let names: Vec<&str> = circles[0]
            .members
            .iter()
            .map(|p| p.label.as_str())
            .collect();
        assert_eq!(names, ["Kim Class", "Lee Class", "Max Class"]);
        let text = circles_part(&circles);
        assert!(
            text.contains("pictured together on 8 days: 2008 (7), 2009 (1); the owner is pictured with them on 6 of those days"),
            "{text}"
        );

        // With no home or workplace at all, every year is a question.
        let stretches = open_questions(dates, &[], &in_photo, &whose);
        let years: Vec<String> = stretches.iter().map(Stretch::years).collect();
        assert_eq!(years, ["2008–2009", "2015–2016"]);
        let text = questions_part(&stretches);
        assert!(
            text.contains("- 2008–2009: the photos do not show where the owner lived, and studied or worked; pictured most then: Kim Class (9), Lee Class (8), Max Class (6), Jo Partner (1), Ned Once (1)\n"),
            "{text}"
        );

        // One request per adult who may be researched, most days first. A child
        // is never researched nor named in anyone else's request.
        let around = whereabouts(&people, &appearances, &[], &in_photo, dates, &whose);
        let requests = research(
            "About {{NAME}} for {{OWNER}}:\n{{CONTEXT}}\n",
            "Ada Owner",
            &people,
            &around,
            &circles,
            &stretches,
        );
        let who: Vec<&str> = requests.iter().map(|(_, name, _)| name.as_str()).collect();
        assert_eq!(
            who,
            [
                "Jo Partner",
                "Kim Class",
                "Lee Class",
                "Max Class",
                "Ned Once"
            ]
        );
        assert_eq!(requests[0].0, "R01");
        // A name given twice, titles and case aside, is researched once.
        let mut twice = people.clone();
        let mut again = twice
            .iter()
            .find(|p| p.label == "Kim Class")
            .unwrap()
            .clone();
        (again.id, again.label, again.days) = ("kim-2".into(), "Ms KIM CLASS".into(), 1);
        twice.push(again);
        let once = research(
            "{{NAME}}",
            "Ada Owner",
            &twice,
            &around,
            &circles,
            &stretches,
        );
        assert_eq!(once.len(), requests.len());
        assert!(once.iter().all(|(_, name, _)| name != "Ms KIM CLASS"));
        assert!(
            requests
                .iter()
                .all(|(_, _, input)| !input.contains("Pip Child"))
        );
        let kim = &requests[1].2;
        assert!(
            kim.starts_with("About Kim Class for Ada Owner:\n- In the owner's photos: 9 photos on 9 days")
                && kim.contains("- Photos by year: 2008 (7), 2009 (2)\n")
                && kim.contains("- Most often in photos with: Lee Class (8), Ada Owner (6), Max Class (6), Jo Partner (1)\n")
                && kim.contains("- Often pictured as a group with Lee Class, Max Class; days together by year: 2008 (7), 2009 (1)\n")
                && kim.contains("- In 2008–2009 the owner's photos do not show where the owner lived, and studied or worked; Kim Class is in 9 photos from those years."),
            "{kim}"
        );
    }

    #[test]
    fn amounts_of_money_are_told_from_other_numbers() {
        for text in [
            "Price: Rs.3,120.00 with tax",
            "Paid INR Rs. 8,500 for the hall",
            "an advance of Rs. 3,40,000/- only",
            "Entry fee - 250/-",
            "please return the €5 note",
            "$95k/year, $2.2k rent",
            "Total 45 EUR",
            "₹ 450 paid",
            "45€ the night",
            "wallet balance Rs. 615 left",
            "TOTAL DUE INR2,430.50",
            "Menu del dia 12,50 €",
            "Summe 1.234,56 €",
            "合計 ￥１，２８０",
            "ランチ 1,200円",
            "午餐 35元",
            "점심 7,700원",
            "Totalt 450 kr",
            "Do zapłaty 89,99 zł",
            "Celkem 1 200 Kč",
            "PLN 249,00",
        ] {
            assert!(has_amount(text), "{text}");
        }
        for text in [
            "Platform 9, coach S4",
            "Lost 10 pounds by June",
            "PHP 8.1 and Python 3.12",
            "try 3 more times",
            "Flat 17, 3rd floor",
            "Order #4521",
            "RS40213 Reg. No.",
            "元旦の朝",
            "won 3 games in a row",
            "a 6 ft wall",
        ] {
            assert!(!has_amount(text), "{text}");
        }
    }

    #[test]
    fn a_device_is_named_by_its_model_after_its_make() {
        assert_eq!(
            device_name(Some("Canon"), "Canon PowerShot G7 X"),
            "Canon PowerShot G7 X"
        );
        assert_eq!(device_name(Some("Apple"), "iPhone 12"), "Apple iPhone 12");
        assert_eq!(
            device_name(Some("EASTMAN KODAK COMPANY"), "KODAK M550 ZOOM"),
            "KODAK M550 ZOOM"
        );
        assert_eq!(device_name(None, "X100V"), "X100V");
    }

    #[test]
    fn a_period_names_the_months_of_each_year_it_spans() {
        assert_eq!(
            months_in("2019-10-07", "2020-05-20", "2019").as_deref(),
            Some("Oct–Dec")
        );
        assert_eq!(
            months_in("2019-10-07", "2020-05-20", "2020").as_deref(),
            Some("Jan–May")
        );
        assert_eq!(months_in("2019-10-07", "2020-05-20", "2021"), None);
        assert_eq!(
            months_in("2020-03-02", "2020-03-30", "2020").as_deref(),
            Some("Mar")
        );
    }

    #[test]
    fn pairs_pictured_years_apart_do_not_chain_into_a_circle() {
        let people = [
            person("Kai", false, 3, false),
            person("Lin", false, 6, false),
            person("Mo", false, 3, false),
        ];
        // Kai and Lin in 2008, Lin and Mo in 2015: Kai and Mo never together.
        let mut sources = BTreeMap::new();
        let mut pictured: Vec<(String, Vec<&Person>)> = vec![];
        for (n, (day, who)) in [
            ("2008-03-01", vec![0, 1]),
            ("2008-04-01", vec![0, 1]),
            ("2008-05-01", vec![0, 1]),
            ("2015-03-01", vec![1, 2]),
            ("2015-04-01", vec![1, 2]),
            ("2015-05-01", vec![1, 2]),
        ]
        .into_iter()
        .enumerate()
        {
            let id = format!("p{n}");
            sources.insert(
                id.clone(),
                Asset {
                    id: id.clone(),
                    ..dated(day)
                },
            );
            pictured.push((id, who.into_iter().map(|i| &people[i]).collect()));
        }
        let typed = BTreeSet::new();
        let dates = Dates {
            sources: &sources,
            typed: &typed,
        };
        let whose = Whose {
            automatic: BTreeSet::new(),
            others: BTreeSet::new(),
            partner: BTreeSet::new(),
            owner: BTreeSet::new(),
        };
        let in_photo: BTreeMap<&str, Vec<&Person>> = pictured
            .iter()
            .map(|(id, who)| (id.as_str(), who.clone()))
            .collect();
        assert!(circles(&people, &[], &in_photo, dates, &whose).is_empty());
    }

    #[test]
    fn a_placed_year_ends_an_open_question_and_others_photos_ask_none() {
        let base = |id: &str, kind, first: &str, last: &str| Spot {
            id: id.into(),
            kind,
            period: Some((first.into(), last.into())),
            photos: BTreeSet::new(),
            days: BTreeSet::new(),
            time: None,
            away: false,
            general_area: None,
            area: None,
            street: None,
            inside: vec![],
            very_near: vec![],
            nearby: vec![],
            clues: vec![],
            matched: None,
            local: None,
            shared: 0,
            owner_pictured: false,
            point: None,
        };
        // A home and a workplace in 2009 only.
        let spots = [
            base("S001", SpotKind::Home, "2009-01-10", "2009-12-20"),
            base("S002", SpotKind::Work, "2009-02-02", "2009-11-30"),
        ];
        let sources: BTreeMap<String, Asset> = [
            ("a", "2008-05-01"),
            ("b", "2009-05-01"),
            ("c", "2010-05-01"),
            ("shared", "2004-05-01"),
            ("shared-with-owner", "2002-05-01"),
        ]
        .into_iter()
        .map(|(id, day)| {
            (
                id.to_owned(),
                Asset {
                    id: id.into(),
                    ..dated(day)
                },
            )
        })
        .collect();
        let typed = BTreeSet::new();
        let dates = Dates {
            sources: &sources,
            typed: &typed,
        };
        let whose = Whose {
            automatic: BTreeSet::new(),
            others: ["shared", "shared-with-owner"].map(str::to_owned).into(),
            partner: BTreeSet::new(),
            owner: BTreeSet::from(["shared-with-owner".to_owned()]),
        };
        let stretches = open_questions(dates, &spots, &BTreeMap::new(), &whose);
        let years: Vec<String> = stretches.iter().map(Stretch::years).collect();
        // 2009 is placed, so 2008 and 2010 are asked apart. Someone else's
        // photos from 2004 ask nothing; the owner's own life in 2002 does.
        assert_eq!(years, ["2002", "2008", "2010"]);
    }

    #[test]
    fn a_camera_used_on_one_day_only_is_flagged_unless_another_checks_its_date() {
        let mut sources = BTreeMap::new();
        let mut devices = BTreeMap::new();
        let mut add = |id: String, day: &str, device: &str| {
            sources.insert(
                id.clone(),
                Asset {
                    id: id.clone(),
                    ..dated(day)
                },
            );
            devices.insert(id, device.to_owned());
        };
        for i in 0..30 {
            add(format!("hired{i}"), "2015-04-25", "Pentax K-3");
            add(format!("guest{i}"), "2018-06-21", "Nikon D850");
            add(format!("friend{i}"), "2013-08-24", "Olympus E-M5");
            add(format!("family{i}"), "2011-02-12", "Leica Q2");
        }
        // The rest of the library: a phone used on many days.
        for month in 3..=5 {
            for d in 1..=28 {
                add(
                    format!("pad-{month}-{d}"),
                    &format!("2005-{month:02}-{d:02}"),
                    "Pixel 3",
                );
            }
        }
        for (i, day) in [
            "2015-04-23",
            "2018-06-21",
            "2018-06-22",
            "2013-08-26",
            "2015-04-14",
            "2011-02-13",
        ]
        .iter()
        .enumerate()
        {
            add(format!("phone{i}"), day, "Pixel 3");
        }
        // Few photos on one day: a friend's snap, not flagged.
        add("snap".into(), "2018-02-02", "iPhone X");
        let devices: BTreeMap<&str, String> = devices
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        let typed = BTreeSet::new();
        let dates = Dates {
            sources: &sources,
            typed: &typed,
        };
        let whose = Whose {
            automatic: BTreeSet::new(),
            others: BTreeSet::new(),
            partner: BTreeSet::new(),
            owner: BTreeSet::new(),
        };
        // A friend in the friend's camera's photos is on the phone two days
        // later; a guest at the hired camera's event is on the phone only
        // eleven days before it. The owner, and someone pictured on most
        // days, check nothing: they are near any date by chance.
        let (owner, friend, guest, often) = (
            person("Ada Quill", true, 9, false),
            person("Mo Field", false, 2, false),
            person("Jo Rivers", false, 2, false),
            person("Pat Often", false, 40, false),
        );
        let in_photo: BTreeMap<&str, Vec<&Person>> = BTreeMap::from([
            ("friend3", vec![&friend, &owner]),
            ("phone3", vec![&friend]),
            ("hired7", vec![&guest]),
            ("phone4", vec![&guest]),
            ("family2", vec![&owner, &often]),
            ("phone5", vec![&owner, &often]),
        ]);
        let found = one_day_cameras(&devices, dates, &whose, &in_photo);
        let check = |day: &str| found[day].iter().map(|c| c.check).collect::<Vec<_>>();
        assert_eq!(found.len(), 4);
        assert_eq!(check("2015-04-25"), [Check::Unchecked]);
        assert_eq!(check("2018-06-21"), [Check::Cameras]);
        assert_eq!(check("2013-08-24"), [Check::People]);
        assert_eq!(check("2011-02-12"), [Check::Unchecked]);
        let line = |day: &str| found[day].iter().map(OneDay::describe).collect::<Vec<_>>();
        assert_eq!(
            line("2015-04-25"),
            [
                "Pentax K-3 (30 photos), the only day it was used; no other camera took a photo that day, and no one in its photos is in other photos within 3 days, so the date is unchecked and may be wrong"
            ]
        );
        assert_eq!(
            line("2013-08-24"),
            [
                "Olympus E-M5 (30 photos), the only day it was used; people in its photos are in other cameras' photos within 3 days, so the date is likely right"
            ]
        );
        assert_eq!(
            line("2018-06-21"),
            [
                "Nikon D850 (30 photos), the only day it was used; other cameras took photos that day too"
            ]
        );
        // Only the unchecked camera carries a warning in the cameras list.
        let list = cameras(&devices, dates, &whose, &found);
        assert!(
            list.contains(&format!(
                "- Pentax K-3: 30 photos on 1 day, 2015-04-25; the only day it was used, and {}\n",
                unchecked()
            )),
            "{list}"
        );
        for line in [
            "- Nikon D850: 30 photos on 1 day, 2018-06-21\n",
            "- Olympus E-M5: 30 photos on 1 day, 2013-08-24\n",
        ] {
            assert!(list.contains(line), "{list}");
        }
    }
}
