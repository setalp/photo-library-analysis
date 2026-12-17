//! The evidence pack for the optional cloud dossier. Offline and read-only:
//! it rebuilds the findings with this build's rules, filters every line for
//! possible children's names and bank and card numbers, and returns text. The
//! app sends it. Everything else goes as written.
//!
//! The pack writes no photo, coordinate or distance of its own. A final check
//! reads the finished pack again; if a possible child's name or a bank or
//! card number survived, no pack is made.
mod names;
mod numbers;
mod people;
mod places;
mod text;

use crate::model::Asset;
use crate::prediction::{
    CandidateValue, DateValue, DossierEntity, EntityOrigin, Prediction, SubjectRef,
    index::EvidenceIndex,
    publication::{self, DossierSnapshot},
};
use crate::store::Store;
use anyhow::{Context, Result, bail, ensure};
use names::{Names, UNCLEAR};
use numbers::Numbers;
use people::{People, Person};
use places::Spot;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

pub const VERSION: &str = "cloud-pack-v1";

/// The instructions sent with the pack, built in so the app always sends the
/// version this engine was made with.
const DOSSIER_PROMPT: &str = include_str!("../contracts/cloud-dossier-v1.prompt.txt");
const STATEMENTS_PROMPT: &str = include_str!("../contracts/cloud-statements-v1.prompt.txt");
const BUILDINGS_PROMPT: &str = include_str!("../contracts/cloud-buildings-v1.prompt.txt");
/// Homes and workplaces whose building Google Maps is asked for: those with
/// photos on the most days.
const BUILDINGS_LIMIT: usize = 12;
// Ceilings for a very large library, not cuts: nothing is meant to be left
// out for space. A library with about 860 places and 234 months needs about
// 430,000 characters in all (places 185,000, months 75,000, photo text 105,000).
const REPORT_LIMIT: usize = 200_000;
const EVIDENCE_LIMIT: usize = 300_000;
const PLACES_LIMIT: usize = 800_000;
const MONTHS_LIMIT: usize = 300_000;
const TOTAL_LIMIT: usize = 2_000_000;
/// Room kept for the header, people and value labels.
const FRONT_MATTER: usize = 150_000;
/// The people list and the private values list, inside `FRONT_MATTER` with the
/// header, however many people and values a large library has.
const PEOPLE_LIMIT: usize = 100_000;
const LEGEND_LIMIT: usize = 40_000;
/// Text lines per photo in the photo text part: a ceiling for a photo full
/// of text, not a cut.
const LINES_PER_PHOTO: usize = 40;
/// Text lines for a photo of a document: its fields, each label beside its value.
const DOCUMENT_LINES: usize = 80;
/// The partner's trips part.
const PARTNER_LIMIT: usize = 100_000;

/// What the app tells the engine, from a private file it writes: only the
/// day. The owner makes no other choice; everything goes but possible
/// children's names and bank and card numbers.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choices {
    /// The day the pack is for, "YYYY-MM-DD". Ages are worked out from it, so
    /// the same run and day give the same pack.
    pub today: String,
}
impl Choices {
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).context("Cannot read the choices file")?;
        let choices: Self =
            serde_json::from_slice(&bytes).context("The choices file is not valid")?;
        choices.check()?;
        Ok(choices)
    }
    fn check(&self) -> Result<()> {
        ensure!(
            chrono::NaiveDate::parse_from_str(&self.today, "%Y-%m-%d").is_ok(),
            "The choices file needs today's date as YYYY-MM-DD"
        );
        Ok(())
    }
    fn today_year(&self) -> i32 {
        self.today[..4].parse().unwrap_or(0)
    }
}

/// Photo dates to trust: a date typed in by hand ("1 January 2005" on a
/// batch of old prints) or one in conflict is no date at all.
#[derive(Clone, Copy)]
struct Dates<'a> {
    sources: &'a BTreeMap<String, Asset>,
    /// Photos whose date was typed in by hand.
    typed: &'a BTreeSet<String>,
}
impl<'a> Dates<'a> {
    fn day(self, id: &str) -> Option<&'a str> {
        let asset = self.sources.get(id)?;
        asset
            .capture_day
            .as_deref()
            .filter(|_| !asset.date_conflict && !self.typed.contains(id))
    }
    fn year(self, id: &str) -> Option<i32> {
        self.day(id)?.get(..4)?.parse().ok()
    }
    /// Every photo with a date to trust, and its day.
    fn dated(self) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.sources
            .keys()
            .filter_map(move |id| Some((id.as_str(), self.day(id)?)))
    }
}

/// Folded words, split at anything that is not part of a word (see `names::name_char`).
fn words(text: &str) -> Vec<String> {
    names::fold(text)
        .split(|c: char| !names::name_char(c))
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

struct Run {
    index: EvidenceIndex,
    dossier: DossierSnapshot,
    people: People,
    /// Photos whose date was typed in by hand (see `Dates`).
    typed: BTreeSet<String>,
}
impl Run {
    fn dates(&self) -> Dates<'_> {
        Dates {
            sources: &self.index.sources,
            typed: &self.typed,
        }
    }
}
fn load(store: &Store, choices: &Choices) -> Result<Run> {
    choices.check()?;
    let (index, dossier) = publication::derive(store)?;
    ensure!(
        index
            .scope
            .as_ref()
            .and_then(|s| s.owner.as_ref())
            .is_some(),
        "This run has no owner, so there is no dossier to send"
    );
    let typed = crate::prediction::photo_dates::typed_in(&index.sources);
    let dates = Dates {
        sources: &index.sources,
        typed: &typed,
    };
    let people = people::collect(store, &index, dates, choices)?;
    Ok(Run {
        index,
        dossier,
        people,
        typed,
    })
}

pub struct Pack {
    pub text: String,
    /// Counts for checking; no names, values or text.
    pub stats: Value,
    /// Exactly what the dossier request sends: the instructions, then the pack.
    pub send: String,
    /// The statement instructions; the app adds the pack and the dossier.
    pub statements_prompt: String,
    /// What each label stands for, the people and the places, for the owner's
    /// own screens on this Mac. Never sent.
    pub legend: Value,
    /// One Google Maps request per home and workplace, sent before the
    /// dossier in the same conversation (see `buildings`).
    pub buildings: Value,
}

/// Numbers, then names, so the name step sees the text as the final check
/// will ("May" beside a number is a date only if the number is still there).
/// A unit naming a possible child's school is dropped whole.
struct Filter<'a> {
    names: &'a Names,
    numbers: Numbers,
    /// Names of each school a possible child is pictured at, as words: text
    /// holding one is dropped. Elsewhere schools are named as they are: the
    /// owner's own school and a friend's college stay in the pack.
    school_names: Vec<Vec<String>>,
}
/// Numbers, then names, then numbers again until nothing changes: a name
/// swapped for a label can set a number apart ("Mia4111 1111 1111 1111"
/// becomes "P-03 4111 1111 1111 1111", the card now a word of its own), which
/// the number rules must then see.
fn filter_text(numbers: &mut Numbers, names: &Names, text: &str, protect: &[&str]) -> String {
    let mut out = numbers.filter(text);
    for _ in 0..3 {
        let next = numbers.filter(&names.filter(&out, protect));
        if next == out {
            break;
        }
        out = next;
    }
    out
}

impl Filter<'_> {
    /// Filtered text may stay unless it names a possible child's school.
    fn allowed(&self, text: &str) -> bool {
        !places::names_any(text, &self.school_names)
    }
    fn clean(&mut self, text: &str, protect: &[&str]) -> Option<String> {
        let named = filter_text(&mut self.numbers, self.names, text, protect);
        self.allowed(&named).then_some(named)
    }
    /// Photo text: lines are joined so a number split over lines is found; a
    /// line naming someone by an ordinary word ("May") is then dropped.
    fn photo(&mut self, lines: &[&str]) -> Vec<String> {
        if lines.is_empty() {
            return vec![];
        }
        let joined = self.numbers.filter(&lines.join("\n"));
        let mut kept = vec![];
        'line: for line in joined.lines() {
            let mut line = line.to_owned();
            for _ in 0..3 {
                let Some(named) = self.names.filter_photo_line(&line) else {
                    continue 'line;
                };
                let next = self.numbers.filter(&named);
                if next == line {
                    break;
                }
                line = next;
            }
            if self.allowed(&line) {
                kept.push(line);
            }
        }
        kept
    }
}

/// Writes a file only the user can read, replacing it whole. A new
/// temporary file is created readable by its owner only, then moved in place.
pub fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::io::Write as _;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path).context("Cannot write the pack")?;
    Ok(())
}

/// Photos where someone who could be under 18 is pictured, and photos taken
/// at a school where such a child is pictured.
struct Children<'a> {
    pictured: BTreeSet<String>,
    at_school: BTreeSet<&'a str>,
}

/// Where located photos were taken, as the places part gives it.
struct Located<'a> {
    /// The general area of each photo's spot.
    areas: BTreeMap<&'a str, &'a str>,
    /// Photos at trip stops.
    trips: BTreeSet<&'a str>,
}
impl<'a> Located<'a> {
    fn new(spots: &'a [Spot]) -> Self {
        Located {
            areas: spots
                .iter()
                .filter_map(|s| Some((s, s.general_area.as_deref()?)))
                .flat_map(|(s, area)| s.photos.iter().map(move |p| (p.as_str(), area)))
                .collect(),
            trips: spots
                .iter()
                .filter(|s| s.away)
                .flat_map(|s| s.photos.iter().map(String::as_str))
                .collect(),
        }
    }
}

/// Builds the pack. `packs_root` holds the offline map packs; without them
/// no spot is named.
pub fn pack(store: &Store, choices: &Choices, packs_root: Option<&Path>) -> Result<Pack> {
    let run = load(store, choices)?;
    let Run {
        index,
        dossier,
        people,
        ..
    } = &run;
    let dates = run.dates();
    let scope = index.scope.as_ref().expect("checked in load");
    let visual = crate::visual::records(store)?;

    // Evidence a finding already uses is left out of the photo text part.
    let used: BTreeSet<String> = dossier
        .predictions
        .iter()
        .flat_map(|p| &p.candidates)
        .flat_map(|c| c.support.iter().chain(&c.opposition))
        .cloned()
        .collect();
    let mut numbers = Numbers::default();
    text::known_values(index, dates, &visual, &mut numbers);
    let mut lines = text::by_photo(
        index,
        &visual,
        &scope.owner_document_source_ids,
        &used,
        &mut |text| numbers.filter(text),
    );
    let whose = Whose::read(index, people);
    // A collage or animation the photo service made repeats other photos' text.
    lines.retain(|id, _| !whose.automatic.contains(id));

    // Photos showing someone who could be under 18.
    let child_photos: BTreeSet<String> = people
        .list
        .iter()
        .filter(|p| p.possible_child)
        .filter_map(|p| index.appearances.get(&p.id))
        .flatten()
        .cloned()
        .collect();
    let (spots, away) = build_spots(index, dates, &lines, &child_photos, &whose, packs_root);
    // The spots' map names are public: the final check never reads them as names.
    let map_names: Vec<&str> = spots.iter().flat_map(Spot::place_names).collect();
    let mut filter = Filter {
        names: &people.names,
        numbers,
        // No word of a school a child is pictured at is sent anywhere; text
        // naming any school is dropped where a possible child is pictured.
        school_names: spots
            .iter()
            .flat_map(|s| s.school_names.iter().cloned())
            .collect(),
    };
    let children = Children {
        pictured: child_photos,
        at_school: spots
            .iter()
            .filter(|s| s.child_school)
            .flat_map(|s| s.photos.iter().map(String::as_str))
            .collect(),
    };

    let findings: Vec<&Prediction> = dossier
        .predictions
        .iter()
        .filter(|p| !p.wording.is_empty())
        .collect();
    let finding_ids: BTreeMap<&str, String> = findings
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id.as_str(), format!("F-{:02}", i + 1)))
        .collect();
    let place_labels = place_labels(dossier, &spots, &mut filter.numbers);
    let labels = Labels {
        people,
        dossier,
        places: &place_labels,
    };

    let report = report(dossier, &findings, &labels, &mut filter)?;
    let (evidence, written) = evidence(index, &findings, &finding_ids, &labels, &mut filter);
    let (places, shown_clues) = places_part(&spots, &findings, &finding_ids, &written, &mut filter);
    let located = Located::new(&spots);
    let pictured = pictured_in(index, &people.list);
    let partner = partner_trips(index, &pictured, &whose, &located.areas, &away);
    let months = months(
        dates,
        &pictured,
        &lines,
        &located,
        &whose,
        &children,
        &mut filter,
    );
    let so_far: usize = [&report, &evidence, &places, &partner, &months]
        .iter()
        .map(|p| p.text.len())
        .sum();
    let room = TOTAL_LIMIT.saturating_sub(so_far + FRONT_MATTER);
    let photo_text = photo_text(
        dates,
        &lines,
        &spots,
        &shown_clues,
        &children,
        &mut filter,
        room,
    );

    let content = [
        ("report", &report),
        ("evidence", &evidence),
        ("places", &places),
        ("partner trips", &partner),
        ("months", &months),
        ("photo text", &photo_text),
    ];
    let body: String = content.iter().map(|(_, p)| p.text.as_str()).collect();
    // The final check reads the people part without the owner's usernames and
    // other names: made only from the owner's own name and words, they may
    // hold a surname a hidden relative shares ("first.last"), and are still
    // the owner's. They are added once the check has passed.
    let people_checked = people_part(&people.list, &body, "");
    let values = values_part(&filter.numbers, &body);
    let parts: Vec<(&str, &str)> = content
        .iter()
        .map(|(name, p)| (*name, p.text.as_str()))
        .chain([
            ("people", people_checked.as_str()),
            ("labels", values.as_str()),
        ])
        .collect();
    final_check(&parts, &labels, &filter.numbers, &map_names)?;

    let mut text = header(&labels.owner(), &choices.today);
    text.push_str(&people_part(&people.list, &body, &owner_research(people)));
    text.push_str(&values);
    text.push_str(&body);
    ensure!(
        text.len() <= TOTAL_LIMIT,
        "The pack is larger than its limit"
    );
    Ok(Pack {
        buildings: buildings(&spots),
        send: DOSSIER_PROMPT.to_owned() + &text,
        statements_prompt: STATEMENTS_PROMPT.to_owned(),
        legend: private_legend(&text, &filter.numbers, people, &spots),
        stats: json!({
            "version": VERSION,
            "characters": text.len(),
            "exact_spots": spots.iter().filter(|s| s.exact).count(),
        }),
        text,
    })
}

/// The final check, on every part but this file's own fixed wording: if
/// anything private survived, no pack is made. Map names and place labels
/// are never read as hidden names.
fn final_check(
    parts: &[(&str, &str)],
    labels: &Labels,
    numbers: &Numbers,
    map_names: &[&str],
) -> Result<()> {
    let mut protect: Vec<&str> = map_names.to_vec();
    protect.extend(labels.places.values().map(String::as_str));
    for entity in &labels.dossier.entities {
        if matches!(
            entity.origin,
            EntityOrigin::Episode | EntityOrigin::Geographic
        ) {
            protect.push(episode_place(&entity.display_label));
        }
    }
    let mut problems = vec![];
    for (name, text) in parts {
        problems.extend(check(name, text, &labels.people.names, numbers, &protect));
    }
    if !problems.is_empty() {
        problems.truncate(40);
        bail!(
            "The pack was not made, because the final check found: {}",
            problems.join("; ")
        );
    }
    Ok(())
}

/// What each label in the finished pack stands for, the people and the
/// places, for the owner's own screens on this Mac. Never sent.
fn private_legend(text: &str, numbers: &Numbers, people: &People, spots: &[Spot]) -> Value {
    let values: serde_json::Map<String, Value> = numbers
        .values
        .iter()
        .filter(|(label, _)| mentions(text, label))
        .map(|(label, value)| {
            let description = numbers.legend.get(label);
            (
                label.clone(),
                json!({"value": value, "description": description}),
            )
        })
        .collect();
    // The owner, and each P-label in the pack: everyone else is there by name.
    let persons: Vec<Value> = people
        .list
        .iter()
        .filter(|p| p.owner || (p.labelled() && mentions(text, &p.label)))
        .map(|p| {
            json!({"label": p.label, "name": p.name, "owner": p.owner,
                "possible_child": p.possible_child})
        })
        .collect();
    // "town" is the general area, under the key the app reads.
    let places: Vec<Value> = spots
        .iter()
        .map(|s| {
            json!({"id": s.id, "kind": s.kind_name().to_lowercase(), "days": s.days.len(),
                "photos": s.photos.len(), "exact": s.exact, "town": s.general_area,
                "local": s.local, "child_school": s.child_school, "in_pack": mentions(text, &s.id)})
        })
        .collect();
    json!({"version": VERSION, "values": values, "people": persons,
        "unclear": UNCLEAR, "spots": places})
}

/// The requests that ask Google Maps for the building at each home and
/// workplace, in pack order: the spot, its busiest point (the one position
/// that leaves this Mac, and only to Google Maps) and the request text with
/// what the offline map has there. The owner's own places only.
fn buildings(spots: &[Spot]) -> Value {
    let mut asked: Vec<&Spot> = spots.iter().filter(|s| s.point.is_some()).collect();
    asked.sort_by_key(|s| std::cmp::Reverse(s.days.len()));
    asked.truncate(BUILDINGS_LIMIT);
    let asked: BTreeSet<&str> = asked.iter().map(|s| s.id.as_str()).collect();
    let list: Vec<Value> = spots
        .iter()
        .filter(|s| asked.contains(s.id.as_str()))
        .filter_map(|s| Some((s, s.point?, s.period.as_ref()?)))
        .map(|(s, [lat, lon], (first, last))| {
            let kind = match s.kind {
                places::SpotKind::Work => "workplace",
                _ => "home",
            };
            let input = BUILDINGS_PROMPT
                .trim_end()
                .replace("{{SPOT}}", &s.id)
                .replace("{{KIND}}", kind)
                .replace("{{FIRST}}", first)
                .replace("{{LAST}}", last)
                .replace("{{HINTS}}", &places::map_hints(s));
            let round = |x: f64| (x * 1e5).round() / 1e5;
            json!({"spot": s.id, "kind": kind, "latitude": round(lat),
                "longitude": round(lon), "input": input})
        })
        .collect();
    json!({"version": VERSION, "spots": list})
}

/// Whose each photo is, as far as the library says.
struct Whose {
    /// Made by the photo service itself: left out everywhere.
    automatic: BTreeSet<String>,
    /// Shared in by a partner or from someone's shared album.
    others: BTreeSet<String>,
    /// Shared in by the partner account: one person's camera.
    partner: BTreeSet<String>,
    /// Photos the owner is pictured in.
    owner: BTreeSet<String>,
}
impl Whose {
    fn read(index: &EvidenceIndex, people: &People) -> Whose {
        use crate::metadata::{Provenance, provenance};
        let mut whose = Whose {
            automatic: BTreeSet::new(),
            others: BTreeSet::new(),
            partner: BTreeSet::new(),
            owner: people
                .list
                .iter()
                .filter(|p| p.owner)
                .filter_map(|p| index.appearances.get(&p.id))
                .flatten()
                .cloned()
                .collect(),
        };
        for (id, asset) in &index.sources {
            match provenance(asset) {
                Provenance::Automatic => {
                    whose.automatic.insert(id.clone());
                }
                p if p.from_others() => {
                    whose.others.insert(id.clone());
                    if p == Provenance::Partner {
                        whose.partner.insert(id.clone());
                    }
                }
                _ => {}
            }
        }
        whose
    }
}

/// The spots, and the photos of each trip away from home.
fn build_spots(
    index: &EvidenceIndex,
    dates: Dates,
    lines: &BTreeMap<String, Vec<text::Line>>,
    child_photos: &BTreeSet<String>,
    whose: &Whose,
    packs_root: Option<&Path>,
) -> (Vec<Spot>, Vec<Vec<String>>) {
    use crate::prediction::routine;
    let inventory = crate::model::Inventory {
        format: crate::model::FORMAT.into(),
        run_id: String::new(),
        snapshot: String::new(),
        complete: true,
        coverage: Default::default(),
        assets: index.sources.values().cloned().collect(),
        issues: vec![],
    };
    let units = crate::evidence_units::build(&inventory);
    let away_episodes: Vec<Vec<String>> = units
        .episodes
        .iter()
        .filter(|e| e.away_candidate)
        .map(|e| e.source_ids.clone())
        .collect();
    let away: BTreeSet<String> = away_episodes.iter().flatten().cloned().collect();
    let offset = crate::metadata::library_offset_minutes(index.sources.values());
    let photos = index
        .sources
        .values()
        .filter(|a| !a.gps_conflict && !whose.automatic.contains(&a.id))
        .filter_map(|a| {
            Some(places::Photo {
                id: a.id.clone(),
                position: a.gps?,
                day: dates.day(&a.id).map(str::to_owned),
                hour: routine::local_time(a, offset).map(|t| chrono::Timelike::hour(&t)),
            })
        })
        .collect();
    let bases = routine::bases(&index.sources, &units)
        .into_iter()
        .map(|b| places::Base {
            kind: match b.kind {
                routine::Kind::Home => places::SpotKind::Home,
                routine::Kind::Work => places::SpotKind::Work,
            },
            anchor: b.anchor,
            photos: b.source_ids,
            first: b.first,
            last: b.last,
        })
        .collect();
    let packs = packs_root
        .and_then(|root| crate::maps::installed_packs(root).ok())
        .unwrap_or_default();
    let mut lookup = |at: [f64; 2]| {
        let query = crate::maps::PlaceQuery {
            coordinate: Some(crate::maps::Coordinate {
                latitude_deg: at[0],
                longitude_deg: at[1],
            }),
            measured_accuracy_m: None,
            capture_spread_m: None,
            source_name: None,
        };
        crate::maps::resolve_in(&packs, &query)
            .map(|r| {
                r.candidates
                    .into_iter()
                    .map(|c| places::Nearby {
                        name: c.name,
                        kind: c.kind,
                        contained: c.contained,
                        distance_m: c.distance_m,
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    // The general area: the neighbourhood the installed maps name nearest, with its
    // region and country; without a map, the nearest town in the bundled list,
    // which is only a point and can be a village a few kilometres off.
    let mut areas = BTreeMap::<(i64, i64), Option<String>>::new();
    let mut general_area = |at: [f64; 2]| {
        let key = ((at[0] * 500.).round() as i64, (at[1] * 500.).round() as i64);
        areas
            .entry(key)
            .or_insert_with(|| {
                let place = crate::localities::resolve(at[0], at[1]);
                let area = crate::maps::nearest_area(
                    &packs,
                    crate::maps::Coordinate {
                        latitude_deg: at[0],
                        longitude_deg: at[1],
                    },
                );
                area_name(area, place)
            })
            .clone()
    };
    let inputs = places::Inputs {
        photos,
        bases,
        away: &away,
        lines,
        child_photos,
        others: &whose.others,
        owner_pictured: &whose.owner,
    };
    let spots = places::spots(&inputs, &mut lookup, &mut general_area);
    (spots, away_episodes)
}

/// "Boavista, Porto, Portugal" from a map's neighbourhood, or the bundled
/// town list's "Matosinhos, Porto, Portugal" without one. The list holds a
/// city's districts as well as the city, with no way to tell them apart, so
/// it never names a map neighbourhood's town.
fn area_name(area: Option<String>, place: Option<crate::localities::Place>) -> Option<String> {
    let mut parts: Vec<String> = vec![];
    match (area, &place) {
        (Some(area), _) => parts.push(area),
        (None, Some(place)) => parts.push(place.locality.clone()),
        (None, None) => return None,
    }
    if let Some(place) = place {
        for wider in [place.region, place.country] {
            if !wider.is_empty() && !parts.contains(&wider) {
                parts.push(wider);
            }
        }
    }
    Some(parts.join(", "))
}

/// What the pack calls each place the report names: its own label when its
/// spot is exact, else its area.
fn place_labels(
    dossier: &DossierSnapshot,
    spots: &[Spot],
    numbers: &mut Numbers,
) -> BTreeMap<String, String> {
    let mut labels = BTreeMap::new();
    for site in &dossier.geography.sites {
        let label = match places::spot_for(spots, &site.source_ids) {
            Some(spot) if spot.exact && !spot.child_school => numbers.filter(&site.display_label),
            Some(spot) => format!("somewhere {}", spot.where_general()),
            None => "an unnamed place".into(),
        };
        labels.insert(site.subject.id.clone(), label);
    }
    labels
}

struct Labels<'a> {
    people: &'a People,
    dossier: &'a DossierSnapshot,
    places: &'a BTreeMap<String, String>,
}
impl Labels<'_> {
    fn owner(&self) -> String {
        self.people
            .owner()
            .map(|o| o.label.clone())
            .unwrap_or_else(|| "the owner".into())
    }
    /// None when it names a possible child's school.
    fn of(&self, entity: &DossierEntity, filter: &mut Filter) -> Option<String> {
        let id = &entity.subject.id;
        match entity.origin {
            EntityOrigin::FaceCluster | EntityOrigin::Documentary => match self.people.get(id) {
                Some(p) => Some(p.label.clone()),
                // A name on documents that is only the owner's own name.
                None => Some(self.owner()),
            },
            EntityOrigin::Geographic => Some(
                self.places
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| "an unnamed place".into()),
            ),
            EntityOrigin::Episode => filter.clean(
                &entity.display_label,
                &[episode_place(&entity.display_label)],
            ),
            _ => filter.clean(&entity.display_label, &[]),
        }
    }
    fn by_id(&self, id: &str, filter: &mut Filter) -> Option<String> {
        match self.dossier.entities.iter().find(|e| e.subject.id == id) {
            Some(entity) => self.of(entity, filter),
            None => match self.people.get(id) {
                Some(p) => Some(p.label.clone()),
                None => Some("someone".into()),
            },
        }
    }
    /// Place labels a finding's text may hold, original and as sent.
    fn place_swaps(&self, prediction: &Prediction) -> Vec<(String, String)> {
        let mut swaps: Vec<(String, String)> = mentioned(prediction)
            .filter_map(|s| {
                let entity = self.dossier.entities.iter().find(|e| e.subject == *s)?;
                let sent = self.places.get(&s.id)?;
                (entity.display_label != *sent)
                    .then(|| (entity.display_label.clone(), sent.clone()))
            })
            .collect();
        swaps.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
        swaps.dedup();
        swaps
    }
    /// The finding's text with its places as sent, then filtered with those places kept.
    fn text(&self, prediction: &Prediction, text: &str, filter: &mut Filter) -> Option<String> {
        let mut text = text.to_owned();
        for (from, to) in self.place_swaps(prediction) {
            text = text.replace(from.as_str(), &to);
        }
        let mut protect: Vec<String> = prediction
            .subjects
            .iter()
            .filter_map(|s| self.places.get(&s.id).cloned())
            .collect();
        for subject in &prediction.subjects {
            if let Some(entity) = self.dossier.entities.iter().find(|e| e.subject == *subject)
                && entity.origin == EntityOrigin::Episode
            {
                protect.push(episode_place(&entity.display_label).to_owned());
            }
        }
        let protect: Vec<&str> = protect.iter().map(String::as_str).collect();
        // A finding about someone who could be under 18 never names a school.
        let child =
            mentioned(prediction).any(|s| self.people.get(&s.id).is_some_and(|p| p.possible_child));
        filter
            .clean(&text, &protect)
            .filter(|t| !(child && places::school_like(t)))
    }
}

/// Who and what a finding is about: its subjects, then each candidate's object.
fn mentioned(prediction: &Prediction) -> impl Iterator<Item = &SubjectRef> {
    prediction.subjects.iter().chain(
        prediction
            .candidates
            .iter()
            .filter_map(|c| c.object.as_ref()),
    )
}

/// The place an episode's label starts with: "Lisbon" in "Lisbon · March
/// 2022". A site's label is its place alone.
fn episode_place(label: &str) -> &str {
    label.split(" · ").next().unwrap_or_default()
}

/// The report, rendered again from filtered findings, without the written profile.
fn report(
    dossier: &DossierSnapshot,
    findings: &[&Prediction],
    labels: &Labels,
    filter: &mut Filter,
) -> Result<Part> {
    let scope = dossier.scope.as_ref().context("The report has no owner")?;
    let mut entities = vec![];
    for entity in &dossier.entities {
        if let Some(label) = labels.of(entity, filter) {
            let mut entity = entity.clone();
            entity.display_label = label;
            entity.aliases.clear();
            entities.push(entity);
        }
    }
    let mut predictions = vec![];
    for &prediction in findings {
        let (Some(wording), Some(detail)) = (
            labels.text(prediction, &prediction.wording, filter),
            labels.text(prediction, &prediction.detail, filter),
        ) else {
            continue;
        };
        let mut prediction = prediction.clone();
        prediction.wording = wording;
        prediction.detail = detail;
        prediction.source_examples.clear();
        predictions.push(prediction);
    }
    let mut animals = dossier.animals.clone();
    animals.retain_mut(|a| match filter.clean(&a.display_label, &[]) {
        Some(label) => {
            a.display_label = label;
            true
        }
        None => false,
    });
    let rendered = publication::reader::render_owner(
        &entities,
        &predictions,
        &dossier.sources,
        &animals,
        scope,
        None,
    )?;
    // Its title line is replaced by the pack's own heading.
    let body = rendered.lines().skip(1).map(|l| {
        if l.starts_with('#') {
            format!("#{l}\n")
        } else {
            format!("{l}\n")
        }
    });
    Ok(fit(
        "## Part 1. The local report, filtered\n\n",
        body,
        REPORT_LIMIT,
    ))
}

fn predicate(predicate: &crate::prediction::Predicate) -> String {
    serde_json::to_value(predicate)
        .ok()
        .and_then(|v| v.as_str().map(|s| s.replace('_', " ")))
        .unwrap_or_default()
}
fn date_text(date: &DateValue) -> String {
    match date {
        DateValue::Day {
            year, month, day, ..
        } => format!("{year}-{month:02}-{day:02}"),
        DateValue::Month { year, month, .. } => format!("{year}-{month:02}"),
        DateValue::Year { year, .. } => year.to_string(),
        DateValue::RecurringWindow { .. } => "every year".into(),
        DateValue::Unknown { .. } => "unknown".into(),
    }
}

/// Per finding: the guess, the alternatives, the reason, dates and counts.
/// Also the ids of the findings written: one can be left out whole.
fn evidence<'a>(
    index: &EvidenceIndex,
    findings: &[&'a Prediction],
    ids: &BTreeMap<&str, String>,
    labels: &Labels,
    filter: &mut Filter,
) -> (Part, BTreeSet<&'a str>) {
    let (mut items, mut written) = (vec![], vec![]);
    'finding: for &prediction in findings {
        let Some(wording) = labels.text(prediction, &prediction.wording, filter) else {
            continue;
        };
        let mut item = format!(
            "### {} · {} · {}\n",
            ids[prediction.id.as_str()],
            prediction.domain,
            wording
        );
        let about: Vec<String> = prediction
            .subjects
            .iter()
            .filter_map(|s| labels.by_id(&s.id, filter))
            .collect();
        if about.len() < prediction.subjects.len() {
            continue;
        }
        // Only who and what the heading does not already say.
        let about: Vec<&str> = about
            .iter()
            .map(String::as_str)
            .filter(|a| !mentions(&wording, a))
            .collect();
        let period = &prediction.period;
        let days: BTreeSet<&str> = period
            .source_ids
            .iter()
            .filter_map(|s| index.sources.get(s)?.capture_day.as_deref())
            .collect();
        let when = match (&period.observed.start, &period.observed.end) {
            (Some(a), Some(b)) if a == b => date_text(a),
            (Some(a), Some(b)) => format!("{} to {}", date_text(a), date_text(b)),
            (Some(a), None) => format!("from {}", date_text(a)),
            (None, Some(b)) => format!("until {}", date_text(b)),
            (None, None) => "no dates".into(),
        };
        let mut line = String::from("- ");
        if !about.is_empty() {
            let _ = write!(line, "About {} · ", about.join("; "));
        }
        let _ = writeln!(
            line,
            "{} on {}, {when}",
            count(period.source_ids.len(), "photo"),
            count(days.len(), "day")
        );
        item.push_str(&line);
        let mut candidates: Vec<_> = prediction.candidates.iter().collect();
        candidates.sort_by_key(|c| !c.leading);
        let score = |c: &crate::prediction::types::Candidate| {
            format!(
                "{}; {} for, {} against",
                format!("{:?}", c.assessment).to_lowercase(),
                c.support.len(),
                c.opposition.len()
            )
        };
        let (mut equal, mut others) = (vec![], vec![]);
        let mut leader: Option<(String, String)> = None;
        let mut leader_object = String::new();
        let mut reason = None;
        for candidate in candidates.iter().take(10) {
            let value = match &candidate.value {
                CandidateValue::Role => String::new(),
                CandidateValue::Date { value } => date_text(value),
                CandidateValue::Literal { field, value, .. } => {
                    format!("{}: {value}", field.replace('_', " "))
                }
                CandidateValue::Association { status } => status.replace('_', " "),
            };
            let object = match &candidate.object {
                Some(o) => match labels.by_id(&o.id, filter) {
                    // The heading already names it.
                    Some(label) if mentions(&wording, &label) => String::new(),
                    Some(label) => format!(" {label}"),
                    None => continue 'finding,
                },
                None => String::new(),
            };
            let Some(value) = filter.clean(&value, &[]) else {
                continue 'finding;
            };
            let guess = format!(
                "{}{object}{}{}",
                predicate(&candidate.predicate),
                if value.is_empty() { "" } else { ": " },
                value,
            );
            match &leader {
                None if candidate.leading => {
                    leader_object = object.clone();
                    leader = Some((guess, score(candidate)));
                    reason = labels
                        .text(prediction, &candidate.assessment_reason, filter)
                        .filter(|r| !r.is_empty() && !internal_reason(r));
                }
                // "partner, parent, sibling", without repeating whose.
                Some((_, lead)) if *lead == score(candidate) => equal.push(
                    guess
                        .strip_suffix(&leader_object)
                        .filter(|_| !leader_object.is_empty())
                        .unwrap_or(&guess)
                        .trim_end_matches(" of")
                        .to_owned(),
                ),
                _ => others.push(format!("{guess} ({})", score(candidate))),
            }
        }
        if let Some((guess, score)) = &leader {
            let _ = write!(item, "- Guess: {guess} ({score})");
            if !equal.is_empty() {
                let _ = write!(item, "; as well supported: {}", equal.join("; "));
            }
            item.push('\n');
        }
        if !others.is_empty() {
            let _ = writeln!(item, "- Also considered: {}", others.join("; "));
        }
        // The basis often repeats the reason and the photo count; send the rest.
        let basis = labels
            .text(prediction, &prediction.detail, filter)
            .map(|d| new_basis(&d, reason.as_deref()))
            .unwrap_or_default();
        let why: Vec<&str> = [reason.as_deref().unwrap_or_default(), basis.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        if !why.is_empty() {
            let _ = writeln!(item, "- Reason: {}", why.join(" "));
        }
        item.push('\n');
        items.push(item);
        written.push(prediction.id.as_str());
    }
    let part = fit(
        "## Part 2. Evidence for each finding\n\n",
        items.into_iter(),
        EVIDENCE_LIMIT,
    );
    // `fit` keeps a leading run of items.
    let written = written.into_iter().take(part.kept).collect();
    (part, written)
}

/// A reason the engine gives itself ("Deterministic source-backed
/// candidate"): it tells a reader nothing.
fn internal_reason(reason: &str) -> bool {
    let lower = reason.to_lowercase();
    lower.starts_with("deterministic") || lower.contains("source-backed")
}

/// What a finding's basis adds: without the reason it repeats, sentences
/// counting its photos (the line above counts them) or internal wording.
fn new_basis(basis: &str, reason: Option<&str>) -> String {
    let mut rest = basis.trim();
    if let Some(reason) = reason {
        rest = rest.strip_prefix(reason.trim()).unwrap_or(rest).trim();
    }
    rest.split_inclusive(". ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| !(s.starts_with("From ") && s.contains("photo")))
        .filter(|s| !internal_reason(s))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The places part, and each shown spot's clue lines, so Part 5 does not
/// repeat them. A spot cites only the findings Part 2 wrote.
fn places_part(
    spots: &[Spot],
    findings: &[&Prediction],
    ids: &BTreeMap<&str, String>,
    written: &BTreeSet<&str>,
    filter: &mut Filter,
) -> (Part, BTreeSet<(String, String)>) {
    let mut by_photo = BTreeMap::<&str, BTreeSet<&str>>::new();
    for prediction in findings.iter().filter(|p| written.contains(p.id.as_str())) {
        for source in &prediction.period.source_ids {
            by_photo
                .entry(source)
                .or_default()
                .insert(&ids[prediction.id.as_str()]);
        }
    }
    let rendered: Vec<(String, Vec<String>)> = spots
        .iter()
        .map(|spot| {
            let found: BTreeSet<&str> = spot
                .photos
                .iter()
                .filter_map(|p| by_photo.get(p.as_str()))
                .flatten()
                .copied()
                .collect();
            let found: Vec<String> = found.into_iter().map(str::to_owned).collect();
            let (text, shown) =
                places::render(spot, &found, &mut |line| filter.photo(&[line]).pop());
            (text + "\n", shown)
        })
        .collect();
    let part = fit(
        "## Part 3. Places\n\n",
        rendered.iter().map(|(text, _)| text.clone()),
        PLACES_LIMIT,
    );
    // `fit` keeps a leading run of items, so the shown spots are the first ones.
    let shown = spots
        .iter()
        .zip(&rendered)
        .take(part.kept)
        .flat_map(|(spot, (_, lines))| lines.iter().map(|l| (spot.id.clone(), l.clone())))
        .collect();
    (part, shown)
}

/// Areas with counts, their shared region given once: "Boavista (50),
/// Cedofeita (11) in Porto, Portugal; Lumiar (3) in Lisbon, Portugal".
fn near(counts: &BTreeMap<String, usize>, n: usize) -> String {
    let list = by_count(counts.iter().map(|(name, n)| (name.as_str(), *n)));
    let mut groups: Vec<(&str, Vec<String>)> = vec![];
    for (name, count) in list.into_iter().take(n) {
        let (area, wider) = name.split_once(", ").unwrap_or((name, ""));
        // In brackets: "Layout 50" would read as a street address.
        let item = format!("{area} ({count})");
        match groups.iter_mut().find(|(w, _)| *w == wider) {
            Some((_, items)) => items.push(item),
            None => groups.push((wider, vec![item])),
        }
    }
    groups
        .into_iter()
        .map(|(wider, items)| {
            if wider.is_empty() {
                items.join(", ")
            } else {
                format!("{} in {wider}", items.join(", "))
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Most first, then by name.
fn by_count<K: Ord>(counts: impl IntoIterator<Item = (K, usize)>) -> Vec<(K, usize)> {
    let mut list: Vec<(K, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    list
}

/// The people pictured in each photo.
fn pictured_in<'a>(
    index: &'a EvidenceIndex,
    people: &'a [Person],
) -> BTreeMap<&'a str, Vec<&'a Person>> {
    let mut in_photo = BTreeMap::<&str, Vec<&Person>>::new();
    for person in people {
        for photo in index.appearances.get(&person.id).into_iter().flatten() {
            in_photo.entry(photo).or_default().push(person);
        }
    }
    in_photo
}

/// Who is pictured in some photos: listed people by label, counted in
/// photos, and how many others.
#[derive(Default)]
struct Pictured<'a> {
    listed: BTreeMap<&'a str, usize>,
    /// Everyone else, by id.
    rare: BTreeSet<&'a str>,
}
impl<'a> Pictured<'a> {
    fn add(&mut self, person: &'a Person) {
        if person.listed() {
            *self.listed.entry(&person.label).or_default() += 1;
        } else {
            self.rare.insert(&person.id);
        }
    }
    /// "Jo Rivers (2), P-03 (1), 4 seen rarely", with the `most` most pictured.
    fn describe(&self, most: usize) -> String {
        let mut who: Vec<String> = by_count(self.listed.iter().map(|(label, n)| (*label, *n)))
            .into_iter()
            .take(most)
            .map(|(label, n)| format!("{label} ({n})"))
            .collect();
        if !self.rare.is_empty() {
            who.push(format!("{} seen rarely", self.rare.len()));
        }
        who.join(", ")
    }
}

/// Trips in the photos the partner account shared in. Google Photos shares
/// with one partner at a time, so they are one person's: their trips, unless
/// the owner went too. Only trips the owner's own photos did not already make
/// the owner's are listed, newest first, each with who is pictured and where
/// the owner's own camera was on those days.
fn partner_trips(
    index: &EvidenceIndex,
    in_photo: &BTreeMap<&str, Vec<&Person>>,
    whose: &Whose,
    areas: &BTreeMap<&str, &str>,
    away: &[Vec<String>],
) -> Part {
    // As the local report counts a trip: two days or five photos with a place.
    let trip = |photos: usize, days: usize| days >= 2 || photos >= 5;
    let day_of = |id: &str| {
        index
            .sources
            .get(id)
            .filter(|a| !a.date_conflict)
            .and_then(|a| a.capture_day.as_deref())
    };
    let located = |id: &str| {
        index
            .sources
            .get(id)
            .is_some_and(|a| a.gps.is_some() && !a.gps_conflict && !a.date_conflict)
            && day_of(id).is_some()
    };
    let own = |id: &str| !whose.others.contains(id) && !whose.automatic.contains(id);
    let away_photos: BTreeSet<&str> = away.iter().flatten().map(String::as_str).collect();
    let mut own_by_day = BTreeMap::<&str, Vec<&str>>::new();
    for id in index.sources.keys().filter(|id| own(id)) {
        if let Some(day) = day_of(id) {
            own_by_day.entry(day).or_default().push(id);
        }
    }
    let mut trips = vec![];
    for episode in away {
        let here: BTreeSet<&str> = episode.iter().map(String::as_str).collect();
        let theirs: Vec<&str> = here
            .iter()
            .copied()
            .filter(|id| whose.partner.contains(*id) && located(id))
            .collect();
        let days: BTreeSet<&str> = theirs.iter().filter_map(|id| day_of(id)).collect();
        let mine: Vec<&str> = here
            .iter()
            .copied()
            .filter(|id| own(id) && located(id))
            .collect();
        let my_days: BTreeSet<&str> = mine.iter().filter_map(|id| day_of(id)).collect();
        if !trip(theirs.len(), days.len()) || trip(mine.len(), my_days.len()) {
            continue;
        }
        let (Some(first), Some(last)) = (days.first(), days.last()) else {
            continue;
        };
        let mut line = if first == last {
            format!("- {first}")
        } else {
            format!("- {first} to {last}")
        };
        let mut counts = BTreeMap::<String, usize>::new();
        for id in &theirs {
            if let Some(area) = areas.get(id) {
                *counts.entry((*area).to_owned()).or_default() += 1;
            }
        }
        if !counts.is_empty() {
            let _ = write!(line, ", near {}", near(&counts, 2));
        }
        let _ = write!(
            line,
            ": {} on {}",
            count(theirs.len(), "photo"),
            count(days.len(), "day")
        );
        let mut pictured = Pictured::default();
        let mut owner = 0;
        for person in theirs
            .iter()
            .flat_map(|id| in_photo.get(id).into_iter().flatten())
        {
            if person.owner {
                owner += 1;
            }
            pictured.add(person);
        }
        let who = pictured.describe(5);
        if !who.is_empty() {
            let _ = write!(line, "; pictured {who}");
        }
        if owner > 0 {
            let _ = write!(line, "; the owner is in {}", count(owner, "photo"));
        }
        // Where the owner's own camera was on each of those days.
        let (mut there, mut trip_elsewhere, mut usual, mut unplaced, mut none) = (0, 0, 0, 0, 0);
        for day in &days {
            let photos = own_by_day.get(day).map(Vec::as_slice).unwrap_or(&[]);
            if photos.is_empty() {
                none += 1;
            } else if photos.iter().any(|id| here.contains(id)) {
                there += 1;
            } else if photos.iter().any(|id| away_photos.contains(id)) {
                trip_elsewhere += 1;
            } else if photos.iter().any(|id| located(id)) {
                usual += 1;
            } else {
                unplaced += 1;
            }
        }
        let camera: Vec<String> = [
            (there, "here too"),
            (trip_elsewhere, "on another trip"),
            (usual, "at home or the usual places"),
            (unplaced, "photos without a place"),
            (none, "no photos"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{what} on {}", count(n, "day")))
        .collect();
        let _ = writeln!(line, ". The owner's own camera: {}", camera.join(", "));
        trips.push((last.to_string(), line));
    }
    trips.sort_by(|a, b| b.0.cmp(&a.0));
    fit(
        "## Part 3b. Trips in the partner's photos\n\n\
Photos the partner account shared in (one person, taken on their camera), on trips the owner's own photos do not show. They are the partner's trips; the owner went too only if pictured, or if their own camera was there.\n\n",
        trips.into_iter().map(|(_, line)| line),
        PARTNER_LIMIT,
    )
}

/// Month by month, newest first: photos on trips, at other times, and shared
/// in by others, each with its areas and people; then albums.
fn months(
    dates: Dates,
    in_photo: &BTreeMap<&str, Vec<&Person>>,
    lines: &BTreeMap<String, Vec<text::Line>>,
    located: &Located,
    whose: &Whose,
    children: &Children,
    filter: &mut Filter,
) -> Part {
    /// Photos of one kind in a month: on trips, at other times, or someone else's.
    #[derive(Default)]
    struct Group<'a> {
        photos: usize,
        areas: BTreeMap<String, usize>,
        pictured: Pictured<'a>,
    }
    #[derive(Default)]
    struct Month<'a> {
        photos: usize,
        days: BTreeMap<&'a str, usize>,
        /// Trips, other times, shared in by others.
        groups: [Group<'a>; 3],
        albums: BTreeSet<&'a str>,
    }
    let mut months = BTreeMap::<&str, Month>::new();
    for (id, day) in dates.dated() {
        if whose.automatic.contains(id) {
            continue;
        }
        let Some(month) = day.get(..7) else { continue };
        let entry = months.entry(month).or_default();
        entry.photos += 1;
        *entry.days.entry(day).or_default() += 1;
        let group = &mut entry.groups[if whose.others.contains(id) {
            2
        } else if located.trips.contains(id) {
            0
        } else {
            1
        }];
        group.photos += 1;
        // The area of the spot the photo belongs to, so months and places agree.
        if let Some(area) = located.areas.get(id) {
            *group.areas.entry((*area).to_owned()).or_default() += 1;
        }
        for person in in_photo.get(id).into_iter().flatten() {
            group.pictured.add(person);
        }
        if !children.at_school.contains(id) {
            let child = children.pictured.contains(id);
            for line in lines
                .get(id)
                .into_iter()
                .flatten()
                .filter(|l| l.source == text::Source::Album)
                .filter(|l| !(child && places::school_like(&l.text)))
            {
                entry.albums.insert(&line.text);
            }
        }
    }
    // Each month in full, and short: fewer areas, people and albums. Older
    // months go short until every month fits; only then are the oldest dropped.
    // Album titles are the owner's own words: a full month keeps them all,
    // and even a short month keeps two.
    let mut describe = |data: &Month, full: bool| {
        let (areas, names) = if full { (8, 10) } else { (2, 3) };
        let mut item = format!(
            "- {} on {}",
            count(data.photos, "photo"),
            count(data.days.len(), "day")
        );
        let busy: Vec<String> = by_count(data.days.iter().map(|(day, n)| (*day, *n)))
            .into_iter()
            .take(if full { 2 } else { 1 })
            .filter(|(_, n)| *n >= 10)
            .map(|(d, n)| format!("{d}: {n}"))
            .collect();
        if !busy.is_empty() {
            let _ = write!(item, "; busiest {}", busy.join(", "));
        }
        item.push('\n');
        for (group, what) in
            data.groups
                .iter()
                .zip(["On trips", "Other times", "Shared in by others"])
        {
            if group.photos == 0 {
                continue;
            }
            let mut line = format!("- {what}: {}", count(group.photos, "photo"));
            if !group.areas.is_empty() {
                let _ = write!(line, ", near {}", near(&group.areas, areas));
            }
            let who = group.pictured.describe(names);
            if !who.is_empty() {
                let _ = write!(line, "; pictured {who}");
            }
            let _ = writeln!(item, "{line}");
        }
        let albums: Vec<String> = data
            .albums
            .iter()
            .take(if full { data.albums.len() } else { 2 })
            .filter_map(|a| filter.clean(a, &[]))
            .collect();
        if !albums.is_empty() {
            let _ = writeln!(item, "- Albums: {}", albums.join("; "));
        }
        item
    };
    let heading = "## Part 4. Month by month\n\nPeople after \"pictured\" are counted in photos; the owner appears by name.\n\n";
    // The month on its own line: next to a count it reads as one long number.
    let mut items: Vec<String> = vec![];
    let mut short: Vec<String> = vec![];
    for (month, data) in months.iter().rev() {
        items.push(format!("### {month}\n{}", describe(data, true)));
        short.push(format!("### {month}\n{}", describe(data, false)));
    }
    let mut size = heading.len() + items.iter().map(String::len).sum::<usize>() + 64;
    for (item, short) in items.iter_mut().zip(&short).rev() {
        if size <= MONTHS_LIMIT {
            break;
        }
        size -= item.len() - short.len().min(item.len());
        *item = short.clone();
    }
    fit(heading, items.into_iter(), MONTHS_LIMIT)
}

/// Text no finding uses: captions first, then text in photos; newest first.
fn photo_text(
    dates: Dates,
    lines: &BTreeMap<String, Vec<text::Line>>,
    spots: &[Spot],
    shown_clues: &BTreeSet<(String, String)>,
    children: &Children,
    filter: &mut Filter,
    limit: usize,
) -> Part {
    let spot_of: BTreeMap<&str, &str> = spots
        .iter()
        .flat_map(|s| s.photos.iter().map(move |p| (p.as_str(), s.id.as_str())))
        .collect();
    let shown = |id: &str, l: &text::Line| {
        spot_of
            .get(id)
            .is_some_and(|s| shown_clues.contains(&((*s).to_owned(), l.text.clone())))
    };
    // Fragments a reader made of a shop sign or a blurred page say nothing.
    let fresh = |id: &str, l: &text::Line| {
        !l.used && l.source != text::Source::Album && !shown(id, l) && l.worth
    };
    // Captions first, then text in photos, then text on screens; newest first.
    let mut order: Vec<(u8, u8, std::cmp::Reverse<&str>, &String)> = lines
        .iter()
        .filter(|(id, l)| l.iter().any(|l| fresh(id, l)))
        .map(|(id, l)| {
            let caption = l
                .iter()
                .any(|l| fresh(id, l) && l.source == text::Source::Caption);
            let screen = l.iter().any(|l| l.screen);
            (
                u8::from(screen),
                u8::from(!caption),
                std::cmp::Reverse(dates.day(id).unwrap_or("")),
                id,
            )
        })
        .collect();
    order.sort();
    let items = order
        .into_iter()
        .filter_map(|(screen, _, std::cmp::Reverse(day), id)| {
            let school_or_child =
                children.at_school.contains(id.as_str()) || children.pictured.contains(id);
            let most = if lines[id].iter().any(|l| l.document) {
                DOCUMENT_LINES
            } else {
                LINES_PER_PHOTO
            };
            let chosen: Vec<&text::Line> = lines[id]
                .iter()
                .filter(|l| fresh(id, l))
                .filter(|l| !(school_or_child && places::school_like(&l.text)))
                .take(most)
                .collect();
            let texts: Vec<&str> = chosen.iter().map(|l| l.text.as_str()).collect();
            let kept = filter.photo(&texts);
            if kept.is_empty() {
                return None;
            }
            let mut head = if day.is_empty() {
                "undated".to_owned()
            } else {
                day.to_owned()
            };
            if let Some(spot) = spot_of.get(id.as_str()) {
                let _ = write!(head, " · {spot}");
            }
            let kinds: BTreeSet<&str> = chosen
                .iter()
                .map(|l| {
                    if screen == 1 && l.source == text::Source::Sign {
                        "text on a screenshot"
                    } else {
                        l.source.name()
                    }
                })
                .collect();
            let kinds: Vec<&str> = kinds.into_iter().collect();
            Some(format!(
                "- {head} · {}: {}\n",
                kinds.join(" and "),
                kept.join(" | ")
            ))
        });
    fit(
        "## Part 5. Other text from photos (not used by a finding or shown under a place)\n\n",
        items,
        limit,
    )
}

/// "1 photo", "3 photos".
fn count(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// One part of the pack.
struct Part {
    text: String,
    /// How many items fit: always the leading ones.
    kept: usize,
}

/// Adds items while they fit; says how many more did not.
fn fit(heading: &str, items: impl Iterator<Item = String>, limit: usize) -> Part {
    let mut text = heading.to_owned();
    let (mut kept, mut dropped) = (0, 0);
    for item in items {
        if dropped == 0 && text.len() + item.len() + 64 <= limit {
            text.push_str(&item);
            kept += 1;
        } else {
            dropped += 1;
        }
    }
    if dropped > 0 {
        let _ = writeln!(text, "_{dropped} more left out for space._");
    }
    text.push('\n');
    Part { text, kept }
}

fn header(owner: &str, today: &str) -> String {
    format!(
        "# Evidence pack about {owner}\n\n\
Made on the owner's Mac by Library Atlas ({VERSION}) on {today}, from their photo library. No photo left the Mac.\n\n\
How to read it:\n\
- People are named as the owner knows them. Possible children and people without a name are P-01, P-02 and so on; P-00 means one of them, unclear who. Only the owner and people listed as \"researched lightly\" may be researched on the web.\n\
- BANK-01 and CARD-01 stand for bank account and card numbers; the same value always has the same label. Every other number, address, link and position is as written. \"(digits hidden)\" marks the removed end of a card or account number.\n\
- Places are given with their street and the places a map names in and around them, except a school where a possible child is pictured: only its area, \"near\" the nearest neighbourhood on a map, then the region and country.\n\
- \"Shared in by others\" marks photos a partner or someone's shared album brought into the library: taken on their camera.\n\
- F-01 and so on are findings; S001 and so on are spots where photos were taken.\n\
- Sensitive guesses are allowed about the owner only.\n\n",
    )
}

/// The people the pack mentions, by label, with counts and age flags.
/// `owner_extra` follows the owner's own line: their other names and the
/// usernames to try.
fn people_part(list: &[Person], body: &str, owner_extra: &str) -> String {
    let listed = list
        .iter()
        .filter(|p| p.owner || p.researched || mentions(body, &p.label));
    // The owner first, so a long list never cuts them; then most days first.
    let (owner, others): (Vec<&Person>, Vec<&Person>) = listed.partition(|p| p.owner);
    let lines = owner
        .into_iter()
        .map(|p| {
            let line = person_line(p);
            format!("{}{owner_extra}\n", line.trim_end())
        })
        .chain(others.into_iter().map(person_line));
    fit("## People\n\n", lines, PEOPLE_LIMIT).text
}

/// For the owner's line: their other names in the run, and the usernames
/// people most often make from their name, for the web research to try.
/// Nobody is asked for a username.
fn owner_research(people: &People) -> String {
    let Some(owner) = people.owner() else {
        return String::new();
    };
    let mut text = String::new();
    if !people.owner_names.is_empty() {
        let _ = write!(text, "; also goes by {}", people.owner_names.join(", "));
    }
    let guesses = owner
        .name
        .as_deref()
        .map(username_guesses)
        .unwrap_or_default();
    if !guesses.is_empty() {
        let _ = write!(text, "; usernames to try: {}", guesses.join(", "));
    }
    text
}

/// The usernames most often made from a full name: "adaquillfeather",
/// "ada.quillfeather", "ada_quillfeather", "aquillfeather", "adaq" and
/// "quillfeatherada", from the first and last names. A name in another
/// script, or of one word, gives none.
fn username_guesses(full_name: &str) -> Vec<String> {
    let words: Vec<String> = full_name
        .split_whitespace()
        .map(names::fold)
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .collect();
    let (Some(first), Some(last)) = (words.first(), words.last()) else {
        return vec![];
    };
    if words.len() < 2
        || !words
            .iter()
            .all(|w| w.chars().all(|c| c.is_ascii_alphanumeric()))
    {
        return vec![];
    }
    let initial = |w: &str| w.chars().next().map(String::from).unwrap_or_default();
    let mut out: Vec<String> = vec![];
    for guess in [
        format!("{first}{last}"),
        format!("{first}.{last}"),
        format!("{first}_{last}"),
        format!("{}{last}", initial(first)),
        format!("{first}{}", initial(last)),
        format!("{last}{first}"),
    ] {
        if !out.contains(&guess) {
            out.push(guess);
        }
    }
    out
}

fn person_line(person: &Person) -> String {
    let mut text = String::new();
    {
        let who = if person.owner {
            "the owner"
        } else if person.from_documents {
            "a name read from documents"
        } else if person.name.is_some() {
            "named by the owner"
        } else {
            "not named"
        };
        let _ = write!(text, "- {}: {who}", person.label);
        // A possible child's name stays on the Mac.
        if person.labelled() && person.name.is_some() {
            text.push_str(" (name kept on the Mac)");
        }
        if person.researched {
            text.push_str("; researched lightly");
        } else if !person.owner {
            text.push_str("; no web research");
        }
        if person.photos > 0 {
            let _ = write!(
                text,
                "; in {} on {}",
                count(person.photos, "photo"),
                count(person.days, "day")
            );
        }
        if let Some((a, b)) = person.years {
            let _ = write!(text, ", {a}–{b}");
        }
        if person.possible_child {
            text.push_str("; possibly under 18");
        }
        text.push('\n');
    }
    text
}
/// The label as a whole word: "P-1" is not inside "P-12".
fn mentions(body: &str, label: &str) -> bool {
    !label.is_empty()
        && body.match_indices(label).any(|(at, _)| {
            let before = body[..at].chars().next_back();
            let after = body[at + label.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
}

/// The "Private values" part: what each value label in the pack stands for.
fn values_part(numbers: &Numbers, body: &str) -> String {
    let used: Vec<(&String, &String)> = numbers
        .legend
        .iter()
        .filter(|(label, _)| mentions(body, label))
        .collect();
    if used.is_empty() {
        return String::new();
    }
    let lines = used
        .into_iter()
        .map(|(label, description)| format!("- {label}: {description}\n"));
    fit("## Private values\n\n", lines, LEGEND_LIMIT).text
}

/// What still looks private in one part: a possible child's name, or a bank
/// account or card number. Kinds and line numbers only.
fn check(
    part: &str,
    text: &str,
    names: &Names,
    numbers: &Numbers,
    protect: &[&str],
) -> Vec<String> {
    let mut problems: Vec<String> = names.problems(text, protect);
    problems.extend(numbers.problems(text));
    problems
        .into_iter()
        .map(|p| format!("{part}, {p}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_partners_trips_are_listed_as_theirs() {
        let asset = |id: &str, day: &str, gps: Option<[f64; 2]>| crate::model::Asset {
            id: id.into(),
            kind: "still".into(),
            copies: vec![],
            metadata: Default::default(),
            capture_day: Some(day.into()),
            capture_utc: Some(format!("{day}T12:00:00Z")),
            date_conflict: false,
            gps,
            gps_conflict: false,
            origin: "camera".into(),
        };
        let lisbon = Some([38.7139, -9.1334]);
        let porto = Some([41.1500, -8.6100]);
        let mut sources = BTreeMap::new();
        let mut partner = BTreeSet::new();
        let (mut lisbon_trip, mut madrid_trip, mut faro_trip) = (vec![], vec![], vec![]);
        // The partner's weekend in Lisbon, the owner's camera at home.
        for n in 0..6 {
            let id = format!("l{n}");
            let day = if n < 3 { "2025-03-01" } else { "2025-03-02" };
            sources.insert(id.clone(), asset(&id, day, lisbon));
            partner.insert(id.clone());
            lisbon_trip.push(id);
        }
        for (id, day) in [("h1", "2025-03-01"), ("h2", "2025-03-02")] {
            sources.insert(id.into(), asset(id, day, porto));
        }
        // Madrid: both cameras there, so the owner's own trip, not listed.
        for n in 0..5 {
            for (who, mine) in [("m", false), ("o", true)] {
                let id = format!("{who}{n}");
                sources.insert(
                    id.clone(),
                    asset(&id, "2024-05-10", Some([40.4168, -3.7038])),
                );
                if !mine {
                    partner.insert(id.clone());
                }
                madrid_trip.push(id);
            }
        }
        // Faro, one busy day, no photos of the owner's own.
        for n in 0..5 {
            let id = format!("f{n}");
            sources.insert(
                id.clone(),
                asset(&id, "2023-08-20", Some([37.0194, -7.9304])),
            );
            partner.insert(id.clone());
            faro_trip.push(id);
        }
        let person = |id: &str, label: &str, owner: bool| Person {
            id: id.into(),
            label: label.into(),
            name: Some(label.into()),
            owner,
            researched: !owner,
            from_documents: false,
            photos: 10,
            days: 10,
            years: Some((2020, 2025)),
            possible_child: false,
        };
        let people = vec![
            person("p0", "Ada Quillfeather", true),
            person("p1", "Jo Rivers", false),
        ];
        let index = EvidenceIndex {
            schema_version: String::new(),
            revision: String::new(),
            entities: BTreeMap::new(),
            evidence: BTreeMap::new(),
            sources,
            providers: BTreeMap::new(),
            scope: None,
            appearances: BTreeMap::from([
                ("p0".into(), BTreeSet::from(["l4".to_owned()])),
                (
                    "p1".into(),
                    BTreeSet::from(["l0".to_owned(), "l1".to_owned(), "f2".to_owned()]),
                ),
            ]),
        };
        let whose = Whose {
            automatic: BTreeSet::new(),
            others: partner.clone(),
            partner,
            owner: BTreeSet::from(["l4".to_owned()]),
        };
        let areas: BTreeMap<&str, &str> = lisbon_trip
            .iter()
            .map(|id| (id.as_str(), "Alfama, Lisbon, Portugal"))
            .collect();
        let Part { text: part, kept } = partner_trips(
            &index,
            &pictured_in(&index, &people),
            &whose,
            &areas,
            &[faro_trip, lisbon_trip.clone(), madrid_trip],
        );
        assert_eq!(kept, 2, "{part}");
        assert!(!part.contains("left out for space"), "{part}");
        assert!(
            part.starts_with("## Part 3b. Trips in the partner's photos"),
            "{part}"
        );
        let lines: Vec<&str> = part.lines().filter(|l| l.starts_with("- ")).collect();
        assert_eq!(
            lines[0],
            "- 2025-03-01 to 2025-03-02, near Alfama (6) in Lisbon, Portugal: 6 photos on 2 days; \
pictured Jo Rivers (2), Ada Quillfeather (1); the owner is in 1 photo. \
The owner's own camera: at home or the usual places on 2 days"
        );
        assert_eq!(
            lines[1],
            "- 2023-08-20: 5 photos on 1 day; pictured Jo Rivers (1). The owner's own camera: no photos on 1 day"
        );
        assert!(!part.contains("2024-05-10"), "{part}");
    }

    #[test]
    fn a_long_people_list_and_many_private_values_still_fit() {
        let person = |n: usize, owner: bool| Person {
            id: format!("p{n}"),
            label: if owner {
                "Ada Quillfeather".into()
            } else {
                format!("P-{n:03}")
            },
            name: None,
            owner,
            researched: false,
            from_documents: false,
            photos: 40,
            days: 4000 - n,
            years: Some((2010, 2026)),
            possible_child: false,
        };
        let mut list: Vec<Person> = (1..=3000).map(|n| person(n, false)).collect();
        list.push(person(0, true));
        let body: String = (1..=3000)
            .map(|n| format!("P-{n:03} and BANK-{n:03}. "))
            .collect();
        let part = people_part(&list, &body, "; usernames to try: adaquillfeather");
        assert!(part.len() <= PEOPLE_LIMIT, "{}", part.len());
        assert!(
            part.starts_with("## People\n\n- Ada Quillfeather: the owner"),
            "{part:.80}"
        );
        assert!(
            part.lines()
                .nth(2)
                .is_some_and(|l| l.ends_with("2010–2026; usernames to try: adaquillfeather")),
            "{part:.200}"
        );
        assert!(part.contains("more left out for space"));
        let mut numbers = Numbers::default();
        for n in 1..=3000 {
            numbers.legend.insert(
                format!("BANK-{n:03}"),
                "a bank account number on a document".into(),
            );
        }
        let values = values_part(&numbers, &body);
        assert!(values.len() <= LEGEND_LIMIT && values.contains("more left out for space"));
        let room = header("Ada Quillfeather", "2026-12-16").len();
        assert!(room + PEOPLE_LIMIT + LEGEND_LIMIT <= FRONT_MATTER, "{room}");
    }

    #[test]
    fn usernames_are_guessed_from_a_full_name_in_latin_letters() {
        assert_eq!(
            username_guesses("Ada María Quillfeather"),
            [
                "adaquillfeather",
                "ada.quillfeather",
                "ada_quillfeather",
                "aquillfeather",
                "adaq",
                "quillfeatherada"
            ]
        );
        assert!(username_guesses("Ada").is_empty());
        assert!(username_guesses("山田 太郎").is_empty());
    }

    fn spot(id: &str, kind: places::SpotKind, days: usize, point: Option<[f64; 2]>) -> Spot {
        Spot {
            id: id.into(),
            kind,
            period: (kind != places::SpotKind::Other).then(|| ("2019-05".into(), "2023-10".into())),
            photos: BTreeSet::new(),
            days: (0..days).map(|d| format!("2020-01-{d:02}")).collect(),
            time: None,
            away: false,
            general_area: Some("Porto, Portugal".into()),
            area: None,
            exact: true,
            street: Some("Rua Nova".into()),
            inside: vec![],
            very_near: vec!["Edifício Aurora".into()],
            nearby: vec![],
            child_school: false,
            school_names: vec![],
            clues: vec![],
            matched: None,
            local: None,
            shared: 0,
            owner_pictured: true,
            point,
        }
    }

    fn empty_index() -> EvidenceIndex {
        EvidenceIndex {
            schema_version: String::new(),
            revision: String::new(),
            entities: BTreeMap::new(),
            evidence: BTreeMap::new(),
            sources: BTreeMap::new(),
            providers: BTreeMap::new(),
            scope: None,
            appearances: BTreeMap::new(),
        }
    }

    fn empty_dossier() -> DossierSnapshot {
        serde_json::from_value(json!({
            "schema_version": "", "input_revision": "", "basis_hash": "", "entities": [],
            "predictions": [], "evidence": {}, "sources": {}, "summary": [], "providers": {},
            "policy_versions": {}, "identity_lineage": [], "maps": [],
            "geography": {"schema_version": "", "revision": "", "sites": [], "lineage": [],
                "lookup_deferred": 0}
        }))
        .unwrap()
    }

    /// The contract fixture's first finding: p1 is p2's parent, from one photo.
    fn parent_finding(id: &str, wording: &str, object: &str) -> Prediction {
        let fixture: Value = serde_json::from_str(include_str!(
            "../contracts/predictive-dossier-v1.fixture.json"
        ))
        .unwrap();
        let mut finding: Prediction =
            serde_json::from_value(fixture["predictions"][0].clone()).unwrap();
        finding.id = id.into();
        finding.wording = wording.into();
        finding.candidates[0].object.as_mut().unwrap().id = object.into();
        finding
    }

    fn people(list: &[(&str, &str, bool)]) -> People {
        let list = list
            .iter()
            .map(|&(id, label, owner)| Person {
                id: id.into(),
                label: label.into(),
                name: None,
                owner,
                researched: false,
                from_documents: false,
                photos: 1,
                days: 1,
                years: None,
                possible_child: false,
            })
            .collect();
        People::new(list, Names::new(&[]))
    }

    #[test]
    fn a_label_inside_a_longer_label_is_not_taken_as_named() {
        let people = people(&[("p1", "Ada Quillfeather", true), ("p2", "P-10", false)]);
        let dossier = empty_dossier();
        let places = BTreeMap::new();
        let labels = Labels {
            people: &people,
            dossier: &dossier,
            places: &places,
        };
        let mut filter = Filter {
            names: &people.names,
            numbers: Numbers::default(),
            school_names: vec![],
        };
        // The heading names P-100, not P-10.
        let finding = parent_finding("f1", "Possible parent of P-100", "p2");
        let ids = BTreeMap::from([("f1", "F-01".to_owned())]);
        let (part, written) = evidence(&empty_index(), &[&finding], &ids, &labels, &mut filter);
        assert!(
            part.text.contains("- About Ada Quillfeather; P-10 · ")
                && part.text.contains("- Guess: parent of P-10 ("),
            "{}",
            part.text
        );
        assert_eq!(written, BTreeSet::from(["f1"]));
    }

    #[test]
    fn places_cite_only_findings_the_evidence_part_wrote() {
        let people = people(&[("p1", "Ada Quillfeather", true), ("p2", "P-01", false)]);
        let dossier = empty_dossier();
        let places = BTreeMap::new();
        let labels = Labels {
            people: &people,
            dossier: &dossier,
            places: &places,
        };
        let mut filter = Filter {
            names: &people.names,
            numbers: Numbers::default(),
            school_names: vec![vec!["lumiar".into()]],
        };
        // The second names a possible child's school, so Part 2 leaves it out whole.
        let kept = parent_finding("f1", "Possible parent", "p2");
        let dropped = parent_finding("f2", "Possible parent, met at Lumiar", "p2");
        let findings = [&kept, &dropped];
        let ids = BTreeMap::from([("f1", "F-01".to_owned()), ("f2", "F-02".to_owned())]);
        let (part, written) = evidence(&empty_index(), &findings, &ids, &labels, &mut filter);
        assert!(
            part.text.contains("### F-01") && !part.text.contains("F-02"),
            "{}",
            part.text
        );
        let mut at = spot("S001", places::SpotKind::Home, 1, None);
        at.photos = kept.period.source_ids.clone();
        let (places, _) = places_part(&[at], &findings, &ids, &written, &mut filter);
        assert!(
            places.text.contains("- Findings: F-01\n"),
            "{}",
            places.text
        );
    }

    #[test]
    fn google_maps_is_asked_about_homes_and_workplaces_with_most_days_first() {
        use places::SpotKind::{Home, Other, Work};
        let mut spots = vec![
            spot("S001", Home, 40, Some([41.170_004, -8.63])),
            spot("S002", Work, 30, Some([41.16, -8.62])),
            spot("S003", Other, 50, None),
        ];
        for n in 0..BUILDINGS_LIMIT {
            spots.push(spot(&format!("S1{n:02}"), Home, 1, Some([41.0, -8.0])));
        }
        let asked = buildings(&spots);
        let list = asked["spots"].as_array().unwrap();
        assert_eq!(list.len(), BUILDINGS_LIMIT);
        assert_eq!(
            (&list[0]["spot"], &list[1]["kind"]),
            (&json!("S001"), &json!("workplace"))
        );
        assert_eq!(
            (&list[0]["latitude"], &list[0]["longitude"]),
            (&json!(41.17), &json!(-8.63))
        );
        let input = list[0]["input"].as_str().unwrap();
        assert!(input.starts_with("S001 is the owner's home from 2019-05 to 2023-10."));
        assert!(input.contains(
            "The offline map says it is Rua Nova, near Porto, Portugal. Very near: Edifício Aurora."
        ));
        assert!(input.ends_with("S001 | building or none | runner-up or none | street | neighbourhood | city | how sure: high, medium or low | why, in a few words"));
        assert!(!list.iter().any(|s| s["spot"] == "S003"));
        assert!(!input.contains("{{") && !input.contains("41.17"));
    }

    #[test]
    fn labels_are_found_as_whole_words() {
        assert!(mentions("with P-1 and P-12.", "P-1"));
        assert!(!mentions("with P-12.", "P-1"));
        assert!(mentions("P-03", "P-03"));
    }

    #[test]
    fn items_past_the_limit_are_counted_not_cut() {
        let items = ["a".repeat(10), "b".repeat(10), "c".into()];
        let Part { text, kept } = fit("H\n", items.into_iter(), 80);
        assert_eq!(kept, 1);
        assert!(text.contains("2 more left out") && !text.contains(&"b".repeat(10)));
    }

    #[test]
    fn choices_hold_only_the_date() {
        let choices = Choices {
            today: "16 Dec".into(),
        };
        assert!(choices.check().is_err());
        let choices: Choices = serde_json::from_str(r#"{"today":"2026-12-16"}"#).unwrap();
        assert!(choices.check().is_ok() && choices.today_year() == 2026);
        // The owner makes no other choice: an old file is refused, not half read.
        for old in [
            r#"{"today":"2026-12-16","agreed":["a"]}"#,
            r#"{"today":"2026-12-16","sensitive":true}"#,
        ] {
            assert!(serde_json::from_str::<Choices>(old).is_err(), "{old}");
        }
    }

    #[test]
    fn the_people_part_says_who_is_researched() {
        let person = |label: &str, name: Option<&str>| Person {
            id: label.into(),
            label: label.into(),
            name: name.map(str::to_owned),
            owner: false,
            researched: false,
            from_documents: false,
            photos: 2,
            days: 2,
            years: Some((2021, 2022)),
            possible_child: false,
        };
        let mut owner = person("Ada Quillfeather", Some("Ada Quillfeather"));
        owner.owner = true;
        let mut full = person("Maelis Quorndon", Some("Maelis Quorndon"));
        full.researched = true;
        let mut document = person("Odile Varga", Some("Odile Varga"));
        document.from_documents = true;
        let mut child = person("P-02", Some("Mia Ferreira"));
        child.possible_child = true;
        let list = [
            owner,
            full,
            person("Tobias", Some("Tobias")),
            document,
            person("P-01", None),
            child,
        ];
        let body = "Tobias, Odile Varga, P-01 and P-02";
        let part = people_part(&list, body, "; usernames to try: adaquillfeather");
        assert_eq!(
            part,
            "## People\n\n\
- Ada Quillfeather: the owner; in 2 photos on 2 days, 2021–2022; usernames to try: adaquillfeather\n\
- Maelis Quorndon: named by the owner; researched lightly; in 2 photos on 2 days, 2021–2022\n\
- Tobias: named by the owner; no web research; in 2 photos on 2 days, 2021–2022\n\
- Odile Varga: a name read from documents; no web research; in 2 photos on 2 days, 2021–2022\n\
- P-01: not named; no web research; in 2 photos on 2 days, 2021–2022\n\
- P-02: named by the owner (name kept on the Mac); no web research; in 2 photos on 2 days, 2021–2022; possibly under 18\n\n"
        );
    }
}

#[cfg(test)]
mod random_text {
    use super::names::{NamedPerson, Names};
    use super::numbers::Numbers;

    /// Messy text from pieces that have tripped the filters: punctuation runs,
    /// digits with separators, masks, emails, positions, names and other scripts.
    fn messy(seed: &mut u64, pieces: usize) -> String {
        const PARTS: &[&str] = &[
            "...",
            "--",
            "/",
            " ",
            " ",
            "\n",
            "-",
            ".",
            ",",
            "(",
            ")",
            "+",
            "@",
            "*",
            "x",
            "X",
            "#",
            ":",
            "%",
            "0",
            "1",
            "12",
            "123",
            "4567",
            "90012",
            "2019",
            "05",
            "2019-05-12",
            "41.15",
            "-8.61",
            "N",
            "AB",
            "Rina",
            "rina",
            "Ferreira",
            "Sam",
            "May",
            "Jordan",
            "Ilsa",
            "street",
            "flat",
            "ending",
            "card",
            "mail",
            "example.org",
            "é",
            "मीरा",
            "@",
            "_",
            "www.",
            "https://",
            "?id=",
            "/u/",
            "GB29 NWBK ",
            "6016 1331 ",
            "NL91ABNA04",
            "DE89 ",
            "山田",
            "太郎",
            "€",
            "—",
            "…",
            "P-03",
            "\u{a0}",
            "ı",
            "İ",
            "ß",
            "°",
            "'",
            "\"",
            " N",
            " W",
            "41.1500",
            "-8.6100",
            "Lat ",
            "8CHJ5CC6",
            "+2V",
            "C:\\",
            "/Volumes/",
            "~/",
            ".pdf",
            ".jpg",
            "＠",
            "(at)",
            "(dot)",
            "–",
            "\u{202F}",
            "\t",
            "\u{200B}",
            "\u{AD}",
            "\u{301}",
            "straße ",
            "Hauptstr. ",
            "No ",
            "김민수",
            "민수",
            "님",
            "ben",
            "s ",
            "Rinaben",
            "RinaFerreira",
            "ونوريد",
            "Tobias",
            "Kane",
            "і",
            "sports day",
            "School",
            "instagram.com/",
            "http:/",
            "07700 900",
            "card",
            "a/c no ",
            "ending ",
            "@",
            "Mia",
            "Lindqvist",
            "लक्ष्मी",
            "4111 1111 ",
            "5555555555554444",
        ];
        let mut out = String::new();
        for _ in 0..pieces {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            out.push_str(PARTS[(*seed % PARTS.len() as u64) as usize]);
        }
        out
    }

    #[test]
    fn every_filtered_text_passes_the_final_check() {
        let names = Names::new(&[
            NamedPerson {
                names: vec!["Ilsa Ferreira".into()],
                label: None,
            },
            NamedPerson {
                names: vec!["Rina Ferreira".into()],
                label: Some("P-03".into()),
            },
            NamedPerson {
                names: vec!["김민수".into(), "نوريد قاسل".into()],
                label: Some("P-04".into()),
            },
            NamedPerson {
                names: vec!["Mia Lindqvist".into(), "लक्ष्मी राव".into()],
                label: Some("P-06".into()),
            },
            NamedPerson {
                names: vec!["Tobias Kane".into()],
                label: Some("P-05".into()),
            },
            NamedPerson {
                names: vec!["Sam".into(), "May".into(), "Jordan Lee".into()],
                label: Some("P-04".into()),
            },
            NamedPerson {
                names: vec!["मीरा जोशी".into(), "山田太郎".into()],
                label: Some("P-05".into()),
            },
        ]);
        // More rounds or another seed on request: PACK_RANDOM_ROUNDS, PACK_RANDOM_SEED.
        let number = |name: &str, default: u64| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(default)
        };
        let mut seed = number("PACK_RANDOM_SEED", 0x9E37_79B9_7F4A_7C15);
        for round in 0..number("PACK_RANDOM_ROUNDS", 20_000) as usize {
            let text = messy(&mut seed, 1 + round % 40);
            let mut numbers = Numbers::default();
            numbers.add_known(super::numbers::Kind::Bank, "0012 3456 7890", "test");
            let out = super::filter_text(&mut numbers, &names, &text, &[]);
            let problems = super::check("random", &out, &names, &numbers, &[]);
            assert!(problems.is_empty(), "{text:?} became {out:?}: {problems:?}");
        }
    }
}

/// The cases an independent review found getting past the filters, kept as
/// checks, with what the filters now leave as written. Every name and value
/// is made up; hidden names stand for possible children.
#[cfg(test)]
mod leak_cases {
    use super::names::{NamedPerson, Names};
    use super::numbers::{Kind, Numbers};

    fn names() -> Names {
        let person = |name: &str, label: Option<&str>| NamedPerson {
            names: vec![name.into()],
            label: label.map(str::to_owned),
        };
        Names::new(&[
            person("Orla Pennyworth", None),
            person("Mia Ferreira", None),
            person("Rina D'Souza", Some("P-03")),
            person("Agnès Duval", Some("P-04")),
            person("Nguyễn Thị Hương", Some("P-05")),
            person("Aslı Yılmaz", Some("P-06")),
            person("Lena Strauß", Some("P-07")),
            person("Ștefan Popescu", Some("P-08")),
            person("김민수", Some("P-09")),
            person("نوريد قاسل", Some("P-10")),
            person("Renée Okafor", Some("P-11")),
            person("Đorđe Marković", Some("P-13")),
            person("Tobias Kane", Some("P-14")),
            person("王小明", Some("P-15")),
            person("山田太郎", Some("P-16")),
            person("Siobhan O'Brien", Some("P-17")),
            person("लक्ष्मी राव", Some("P-18")),
            person("Mira Lindqvist", Some("P-19")),
        ])
    }

    /// Filters `text`; nothing in `gone` may remain, and the final check passes.
    fn hidden(text: &str, gone: &[&str]) -> String {
        let names = names();
        let mut numbers = Numbers::default();
        let out = super::filter_text(&mut numbers, &names, text, &[]);
        for g in gone {
            assert!(
                !out.contains(g),
                "{g:?} survived in {out:?} (from {text:?})"
            );
        }
        let problems = super::check("case", &out, &names, &numbers, &[]);
        assert!(problems.is_empty(), "{text:?} became {out:?}: {problems:?}");
        if std::env::var_os("SHOW_CASES").is_some() {
            println!("{text:?}\n  -> {out:?}");
        }
        out
    }
    /// Sent as written, apart from one spelling for look-alike characters.
    fn kept(text: &str) {
        let out = super::filter_text(&mut Numbers::default(), &names(), text, &[]);
        assert_eq!(out, super::numbers::prepare(text), "{text:?}");
    }

    #[test]
    fn bank_and_card_numbers_in_every_spacing_and_script() {
        for (text, gone) in [
            ("Card 4111–1111–1111–1111", &["1111"][..]),
            ("Card 4111 - 1111 - 1111 - 1111", &["1111"]),
            ("Card 4111\u{202F}1111\u{202F}1111\u{202F}1111", &["1111"]),
            (
                "card ４１１１ １１１１ １１１１ １１１１",
                &["１１１１", "1111"],
            ),
            ("Visa 4111 1111 1111 2002", &["1111", "2002"]),
            ("Card 4111 1111 1111\n1111 exp 09/27", &["1111\n"]),
            ("IBAN GB29  NWBK  6016  1331  9268  19", &["GB29", "6016"]),
            (
                "IBAN GB29\u{a0}\u{a0}NWBK 6016 1331 9268 19",
                &["GB29", "6016"],
            ),
            ("IBAN gb29 nwbk 6016 1331 9268 19", &["gb29", "6016"]),
            ("A/c no.\u{a0}0012\u{2009}3456\u{2009}7890", &["3456"]),
            ("A/C No. | 12345678", &["12345678"]),
            ("Account number\n12345678", &["12345678"]),
            ("NIB 0035 0000 1234 5678 9012 3", &["1234"]),
            ("Acc 12345678 at the bank", &["12345678"]),
            ("Card ending 4242", &["4242"]),
            ("Mia4111 1111 1111 1111", &["1111", "Mia4"]),
        ] {
            hidden(text, gone);
        }
        // Identity, phone and other long numbers, amounts and branch codes
        // are sent as written.
        for text in [
            "Call 07700 900122 or 07700\t900123",
            "Call 0044 7700 900122",
            "Mob. 07700 - 900124, Tel (555) 010-0199",
            "12.05.2019 987 654 321",
            "NI number QQ 12 34 56 C",
            "SSN 123–45–6789",
            "Aadhaar १२३४ ५६७८ ९०१२",
            "Passport N1234567 and PAN ABCDE1234F9",
            "Bank transfer of 1.250.000,00",
            "IFSC FICT0001234",
            "Offer ends in 45 minutes",
            "Order 5555555555554444 arrived",
        ] {
            kept(text);
        }
    }

    #[test]
    fn positions_paths_addresses_and_links_are_sent_as_written() {
        for text in [
            "We were at 41°09'00.4\"N 8°36'36.2\"W",
            "Lat 41.150 Long -8.610",
            "Plus code 8CHJ5CC6+2V Porto",
            "Saved to C:\\Users\\someone\\Pictures\\beach.tif",
            "Original: /Volumes/Backup/Lisbon trip/DSC_0042.NEF",
            "write to someone@mail.example or someone @ mail.example",
            "see instagram.com/someonephoto and https://example.org/u/someone?id=55",
            "Lindenstraße 42, Kerkstraat 12, Storgatan 4 i Malmö, Hauptstr. 5",
            "follow @someone_92",
            // Temperatures, times, prices, years and a lone "@".
            "25°C in May 2021",
            "fever 36.6°",
            "lunch @ 1pm",
            "€1,250 for 2015–2024",
            "10:30 to 12:45",
        ] {
            kept(text);
        }
    }

    #[test]
    fn names_in_every_form() {
        for (text, gone) in [
            ("Rinas birthday", &["Rina"][..]),
            ("Rinaben came over", &["Rina"]),
            ("Dinner at the DSouzas", &["Souza"]),
            ("#HappyBirthdayRina", &["Rina"]),
            ("#happybirthdayrina", &["rina"]),
            ("RinaDSouza", &["Rina"]),
            ("Rina19", &["Rina"]),
            ("Ri\u{200B}na D'Souza", &["Ri", "Souza"]),
            ("Ri\u{AD}na", &["Ri"]),
            ("Rіna D'Souza", &["Rіna"]),
            ("Agne\u{300}s", &["Agne"]),
            ("Rene\u{301}e", &["Rene"]),
            ("Nguyen Thi Huong", &["Huong", "Nguyen"]),
            ("Huong", &["Huong"]),
            ("Asli Yilmaz", &["Asli", "Yilmaz"]),
            ("Lena Strauss", &["Lena", "Strauss"]),
            ("Stefan Popescu", &["Stefan"]),
            ("Djordje Markovic", &["Djordje"]),
            ("Dorde Markovic", &["Dorde"]),
            ("김민수님 생일", &["김민수"]),
            ("민수랑 같이", &["민수"]),
            ("ونوريد", &["نوريد"]),
            ("لنوريد", &["نوريد"]),
            ("Rina Dsouza", &["Rina", "souza"]),
            ("dsouza family", &["dsouza"]),
            ("小明的生日", &["小明"]),
            ("太郎くんの誕生日", &["太郎"]),
            ("Obrien wedding", &["Obrien"]),
            ("लक्ष्मी का जन्मदिन", &["लक", "ष्मी"]),
            ("@miralindqvist", &["mira", "lindqvist"]),
            ("miralindqvist2015", &["mira"]),
            ("#happybirthdaymira", &["mira"]),
        ] {
            hidden(text, gone);
        }
        kept("Orla Pennyworth met Jo Rivers and Mia Ferreira");
    }

    #[test]
    fn a_known_value_split_over_lines_is_found_before_lines_are_cut() {
        let mut numbers = Numbers::default();
        numbers.add_known(Kind::Bank, "0012 3456 7890", "a bank account number");
        let out = numbers.filter("Paid from 0012 3456\n7890 since May");
        assert_eq!(out, "Paid from BANK-01 since May");
        // Another long number is sent as written.
        let text = "Call Jo on 07700\n900125 after six";
        assert_eq!(numbers.filter(text), text);
    }

    #[test]
    fn a_name_joined_to_a_number_is_filtered_before_the_number_is_judged() {
        let names = Names::new(&[NamedPerson {
            names: vec!["Mia Ferreira".into()],
            label: Some("P-03".into()),
        }]);
        let mut numbers = Numbers::default();
        let out = super::filter_text(&mut numbers, &names, "Card of Mia4111 1111 1111 1111", &[]);
        assert_eq!(out, "Card of P-03 CARD-01");
        assert!(super::check("case", &out, &names, &numbers, &[]).is_empty());
    }

    #[test]
    fn a_childs_school_is_hidden_everywhere_and_other_schools_stay() {
        let names = names();
        let mut filter = super::Filter {
            names: &names,
            numbers: Numbers::default(),
            school_names: vec![vec!["mary".into()]],
        };
        for line in [
            "Report card from St Mary's Primary School",
            "St Mary's sports day, so proud",
        ] {
            assert!(filter.photo(&[line]).is_empty(), "{line:?}");
            assert!(filter.clean(line, &[]).is_none(), "{line:?}");
        }
        // The owner's own school, or a reunion, is not a child's: the photo
        // text and place parts drop school text only where a child is pictured.
        for line in [
            "Class of 2004 reunion, Lakeside High School",
            "桜小学校 同窓会",
        ] {
            assert_eq!(filter.photo(&[line]), [line]);
            assert_eq!(filter.clean(line, &[]).as_deref(), Some(line));
        }
        assert_eq!(filter.photo(&["Lunch with Ankita"]), ["Lunch with Ankita"]);
    }
}
