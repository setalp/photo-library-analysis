//! The evidence pack for the optional cloud dossier. Offline and read-only:
//! it rebuilds the findings with this build's rules, replaces bank and card
//! numbers with labels, and returns text. The app sends it. Everything else
//! goes as written, every name the owner gave included; people without a
//! name are left out.
//!
//! The pack writes no photo, coordinate or distance of its own. The filter is
//! the only guard: the finished pack is not read again before it is sent.
mod life;
mod names;
mod numbers;
mod people;
mod places;
mod text;

use crate::maps::InstalledPack;
use crate::model::Asset;
use crate::prediction::{
    CandidateValue, DateValue, DossierEntity, EntityOrigin, Prediction, SubjectRef,
    index::EvidenceIndex,
    publication::{self, DossierSnapshot},
};
use crate::store::Store;
use anyhow::{Context, Result, ensure};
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
const OWNER_PROMPT: &str = include_str!("../contracts/cloud-owner-v1.prompt.txt");
const RESEARCH_PROMPT: &str = include_str!("../contracts/cloud-research-v1.prompt.txt");
/// Sent after a person's first answer, in the same conversation, and only when it found a
/// page about them: every search is billed, and most of them went on people with no page.
const RESEARCH_MORE_PROMPT: &str = include_str!("../contracts/cloud-research-more-v1.prompt.txt");
/// Homes and workplaces whose building Google Maps is asked for: those with
/// photos on the most days.
const BUILDINGS_LIMIT: usize = 20;
// Ceilings for a very large library, not cuts: nothing is meant to be left
// out for space. Each is several times what a twenty-year library with tens
// of thousands of photos needs; the day-by-day part, which grows with every
// day someone is pictured, has the most room. Together with the front matter
// they stay under `TOTAL_LIMIT` (checked below), so the pack never fails for
// its size: the photo text, the least of it, takes the room left.
const REPORT_LIMIT: usize = 100_000;
const EVIDENCE_LIMIT: usize = 250_000;
const PLACES_LIMIT: usize = 750_000;
const DAYS_LIMIT: usize = 500_000;
/// The partner's trips part.
const PARTNER_LIMIT: usize = 50_000;
const TOTAL_LIMIT: usize = 2_000_000;
/// Room kept for the header, people and value labels.
const FRONT_MATTER: usize = 170_000;
/// The people list and the private values list, inside `FRONT_MATTER` with the
/// header, however many people and values a large library has.
const PEOPLE_LIMIT: usize = 120_000;
const LEGEND_LIMIT: usize = 40_000;
/// Dates set aside listed in the header, most photos first, so it stays well
/// inside `FRONT_MATTER`: a ceiling for a library of scanned prints each given
/// its own date by hand; the rest are counted.
const SET_ASIDE_DATES: usize = 100;
const _: () = assert!(
    REPORT_LIMIT
        + EVIDENCE_LIMIT
        + PLACES_LIMIT
        + DAYS_LIMIT
        + PARTNER_LIMIT
        + life::YEARS_LIMIT
        + life::CAMERAS_LIMIT
        + life::AMOUNTS_LIMIT
        + life::CIRCLES_LIMIT
        + life::QUESTIONS_LIMIT
        + FRONT_MATTER
        < TOTAL_LIMIT
);
/// Text lines per photo in the photo text part: a ceiling for a photo full
/// of text, not a cut.
const LINES_PER_PHOTO: usize = 40;
/// Text lines for a photo of a document: its fields, each label beside its value.
const DOCUMENT_LINES: usize = 80;

/// What the app tells the engine, from a private file it writes: only the
/// day. The owner makes no other choice; everything goes but bank and card
/// numbers and people without a name.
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
/// batch of old prints), one from a reset camera clock or one in conflict is
/// no date at all.
#[derive(Clone, Copy)]
struct Dates<'a> {
    sources: &'a BTreeMap<String, Asset>,
    /// Photos whose date is not when they were taken (see `SetAside`).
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
    /// Photos whose date was typed in by hand or set by a reset camera clock
    /// (see `Dates`).
    typed: BTreeSet<String>,
    /// The header's note on those dates (see `SetAside::note`).
    dates_note: String,
}

/// Photos whose date is not when they were taken: typed in by hand, set by a
/// reset camera clock, or a camera's default that import left undated.
struct SetAside {
    typed: BTreeSet<String>,
    reset: BTreeSet<String>,
}
impl SetAside {
    fn read(sources: &BTreeMap<String, Asset>) -> SetAside {
        use crate::prediction::photo_dates;
        SetAside {
            typed: photo_dates::typed_in(sources),
            reset: photo_dates::clock_resets(sources),
        }
    }
    /// For the header: each date set aside, with how many photos carry it
    /// and why, so a screenshot or another app that files photos under it is
    /// not taken at its word.
    fn note(&self, sources: &BTreeMap<String, Asset>) -> String {
        let mut groups = BTreeMap::<(String, &str), usize>::new();
        for asset in sources.values() {
            let day = || asset.capture_day.clone();
            let found = if let Some(day) = crate::metadata::cleared_placeholder(asset) {
                Some((day, "a camera's default date"))
            } else if self.reset.contains(&asset.id) {
                day().map(|d| (d, "set by a camera whose clock had been reset"))
            } else if self.typed.contains(&asset.id) {
                day().map(|d| (d, "typed in by hand or given on upload"))
            } else {
                None
            };
            if let Some(key) = found {
                *groups.entry(key).or_default() += 1;
            }
        }
        if groups.is_empty() {
            return String::new();
        }
        let groups = by_count(groups);
        let mut list: Vec<String> = groups
            .iter()
            .take(SET_ASIDE_DATES)
            .map(|((day, why), n)| format!("{day} ({}, {why})", count(*n, "photo")))
            .collect();
        if let Some(rest) = groups.get(SET_ASIDE_DATES..).filter(|r| !r.is_empty()) {
            let photos = rest.iter().map(|(_, n)| n).sum();
            list.push(format!(
                "and {} with {}",
                count(rest.len(), "more date"),
                count(photos, "photo")
            ));
        }
        format!(
            "- Dates set aside, as they are not when the photos were taken: {}. Those photos appear here undated. An app, album, memory or screenshot that files photos under one of these dates is wrong about them: never date a person, place or event from it.\n",
            list.join("; ")
        )
    }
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
    let set_aside = SetAside::read(&index.sources);
    let dates_note = set_aside.note(&index.sources);
    let typed: BTreeSet<String> = set_aside.typed.union(&set_aside.reset).cloned().collect();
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
        dates_note,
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
    /// One web research request about the owner, then one per named adult, most days first, sent after
    /// the Google Maps requests and before the dossier, the same way (see
    /// `life::research`).
    pub research: Value,
}

/// Bank and card numbers become labels; everything else goes as written.
struct Filter {
    numbers: Numbers,
}
impl Filter {
    fn clean(&mut self, text: &str) -> String {
        self.numbers.filter(text)
    }
    /// Photo text: lines are joined so a number split over lines is found.
    fn photo(&mut self, lines: &[&str]) -> Vec<String> {
        if lines.is_empty() {
            return vec![];
        }
        let joined = self.numbers.filter(&lines.join("\n"));
        joined.lines().map(str::to_owned).collect()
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

/// Where located photos were taken, as the places part gives it.
struct Located<'a> {
    /// The general area of each photo's spot.
    areas: BTreeMap<&'a str, &'a str>,
    /// Photos with a position: every photo in a spot.
    placed: BTreeSet<&'a str>,
    /// Photos at trip stops.
    trips: BTreeSet<&'a str>,
}
impl<'a> Located<'a> {
    fn new(spots: &'a [Spot]) -> Self {
        Located {
            placed: spots
                .iter()
                .flat_map(|s| s.photos.iter().map(String::as_str))
                .collect(),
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
    // Opened once: opening checks every file of every pack.
    let packs = packs_root
        .and_then(|root| crate::maps::installed_packs(root).ok())
        .unwrap_or_default();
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

    let (spots, away) = build_spots(index, dates, &lines, &whose, &packs);
    let mut filter = Filter { numbers };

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
    let place_labels = place_labels(dossier, &mut filter.numbers);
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
    let partner = partner_trips(index, dates, &pictured, &whose, &located.areas, &away);
    let devices = life::devices(&index.sources);
    let one_day = life::one_day_cameras(&devices, dates, &whose, &pictured);
    let months = months(
        dates,
        &pictured,
        &lines,
        &located,
        &whose,
        &one_day,
        &mut filter,
    );
    let whereabouts = life::whereabouts(
        &people.list,
        &index.appearances,
        &spots,
        &pictured,
        dates,
        &whose,
    );
    let years = life::years(dates, &spots, &located, &pictured, &whose, &devices);
    let circles = life::circles(&people.list, &spots, &pictured, dates, &whose);
    let stretches = life::open_questions(dates, &spots, &pictured, &whose);
    let cameras = life::cameras(&devices, dates, &whose, &one_day);
    let amounts = life::amounts(dates, &lines, &mut |l| filter.photo(l));
    let glance = years
        + &life::questions_part(&stretches)
        + &life::circles_part(&circles)
        + &cameras
        + &amounts;
    // The owner first: their own history settles more of the story than anyone
    // else's.
    let about_owner = people.owner().and_then(|owner| {
        life::owner_request(
            OWNER_PROMPT,
            owner,
            &people.owner_names,
            &usernames(owner),
            dates,
            &spots,
            &located,
            &whose,
            &circles,
            &stretches,
        )
    });
    let about_others = life::research(
        RESEARCH_PROMPT,
        &labels.owner(),
        &people.list,
        &whereabouts,
        &circles,
        &stretches,
    );
    let research: Vec<Value> = about_owner
        .into_iter()
        .map(|request| (request, true))
        .chain(about_others.into_iter().map(|request| (request, false)))
        .map(|((id, name, input), owner)| {
            let more = (!owner).then(|| RESEARCH_MORE_PROMPT.trim_end().replace("{{NAME}}", &name));
            json!({"id": id, "name": name, "owner": owner, "input": input, "more": more})
        })
        .collect();
    let pets = life::pets_part(&dossier.animals, dates, &whose, &mut |l| filter.clean(l));
    let whereabouts: BTreeMap<String, String> = whereabouts
        .iter()
        .map(|(id, around)| (id.clone(), around.line()))
        .collect();
    let so_far: usize = glance.len()
        + pets.len()
        + [&report, &evidence, &places, &partner, &months]
            .iter()
            .map(|p| p.text.len())
            .sum::<usize>();
    let room = TOTAL_LIMIT.saturating_sub(so_far + FRONT_MATTER);
    let photo_text = photo_text(dates, &lines, &spots, &shown_clues, &mut filter, room);

    let content = [
        ("report", &report),
        ("evidence", &evidence),
        ("places", &places),
        ("partner trips", &partner),
        ("months", &months),
        ("photo text", &photo_text),
    ];
    let body: String = content.iter().map(|(_, p)| p.text.as_str()).collect();
    let body = glance + &body;
    let values = values_part(&filter.numbers, &body);
    let mut text = header(&labels.owner(), &choices.today, &run.dates_note);
    text.push_str(&people_part(
        &people.list,
        &owner_research(people),
        &whereabouts,
    ));
    text.push_str(&pets);
    text.push_str(&values);
    text.push_str(&body);
    ensure!(
        text.len() <= TOTAL_LIMIT,
        "The pack is larger than its limit"
    );
    Ok(Pack {
        buildings: buildings(&spots),
        research: json!({"version": VERSION, "people": research}),
        send: DOSSIER_PROMPT.to_owned() + &text,
        statements_prompt: STATEMENTS_PROMPT.to_owned(),
        legend: private_legend(&text, &filter.numbers, people, &spots),
        stats: json!({
            "version": VERSION,
            "characters": text.len(),
            "spots": spots.len(),
        }),
        text,
    })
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
    // The owner: everyone else is there by name.
    let persons: Vec<Value> = people
        .owner()
        .map(|p| json!({"label": p.label, "name": p.name, "owner": true}))
        .into_iter()
        .collect();
    // "town" is the general area, under the key the app reads.
    let places: Vec<Value> = spots
        .iter()
        .map(|s| {
            json!({"id": s.id, "kind": s.kind_name().to_lowercase(), "days": s.days.len(),
                "photos": s.photos.len(), "town": s.general_area, "local": s.local,
                "in_pack": mentions(text, &s.id)})
        })
        .collect();
    json!({"version": VERSION, "values": values, "people": persons, "spots": places})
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
    /// Whether a photo tells of the owner's own life: not made by the photo
    /// service, and not shared in by someone else unless the owner is in it.
    fn owners_life(&self, id: &str) -> bool {
        !self.automatic.contains(id) && (!self.others.contains(id) || self.owner.contains(id))
    }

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
    whose: &Whose,
    packs: &[InstalledPack],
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
        crate::maps::resolve_in(packs, &query)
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
                    packs,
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

/// What the pack calls each place the report names: its own label, as written.
fn place_labels(dossier: &DossierSnapshot, numbers: &mut Numbers) -> BTreeMap<String, String> {
    dossier
        .geography
        .sites
        .iter()
        .map(|site| (site.subject.id.clone(), numbers.filter(&site.display_label)))
        .collect()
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
    /// None for someone the pack leaves out.
    fn of(&self, entity: &DossierEntity, filter: &mut Filter) -> Option<String> {
        let id = &entity.subject.id;
        match entity.origin {
            EntityOrigin::FaceCluster | EntityOrigin::Documentary => self.people.label(id),
            EntityOrigin::Geographic => Some(
                self.places
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| "an unnamed place".into()),
            ),
            _ => Some(filter.clean(&entity.display_label)),
        }
    }
    fn by_id(&self, id: &str, filter: &mut Filter) -> Option<String> {
        match self.dossier.entities.iter().find(|e| e.subject.id == id) {
            Some(entity) => self.of(entity, filter),
            None if self.people.left_out(id) => None,
            None => Some(self.people.label(id).unwrap_or_else(|| "someone".into())),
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
    /// The finding's text with its places as sent, then filtered. None for a
    /// finding about someone the pack leaves out, or whose guess is them.
    fn text(&self, prediction: &Prediction, text: &str, filter: &mut Filter) -> Option<String> {
        let leading = prediction
            .candidates
            .iter()
            .filter(|c| c.leading)
            .filter_map(|c| c.object.as_ref());
        if prediction
            .subjects
            .iter()
            .chain(leading)
            .any(|s| self.people.left_out(&s.id))
        {
            return None;
        }
        let mut text = text.to_owned();
        for (from, to) in self.place_swaps(prediction) {
            text = text.replace(from.as_str(), &to);
        }
        Some(filter.clean(&text))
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
    for animal in &mut animals {
        animal.display_label = filter.clean(&animal.display_label);
        // The pets part gives their years, a stray early photo apart.
        (animal.first_day, animal.last_day) = (None, None);
    }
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
    for &prediction in findings {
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
                    // Someone left out: not an alternative worth sending.
                    None => continue,
                },
                None => String::new(),
            };
            let value = filter.clean(&value);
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

/// The heading over the places written as one line each.
const BRIEF_PLACES: &str = "### Places on one day with nothing read in their photos\n\n\
One line each: the place, its day, its photos, where it is, and what the map says it is inside and very near.\n\n";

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
    // The brief places come last, under a heading of their own.
    let mut headed = false;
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
            if !places::brief(spot) {
                return (text + "\n", shown);
            }
            if std::mem::replace(&mut headed, true) {
                return (text, shown);
            }
            (BRIEF_PLACES.to_owned() + &text, shown)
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

/// Who is pictured in some photos, by name, counted in photos. People
/// without a name are not in the pack's list, so never here.
#[derive(Default)]
struct Pictured<'a> {
    named: BTreeMap<&'a str, usize>,
}
impl<'a> Pictured<'a> {
    fn add(&mut self, person: &'a Person) {
        *self.named.entry(&person.label).or_default() += 1;
    }
    /// "Jo Rivers (2), Mia Rivers (1)", with the `most` most pictured.
    fn describe(&self, most: usize) -> String {
        by_count(self.named.iter().map(|(label, n)| (*label, *n)))
            .into_iter()
            .take(most)
            .map(|(label, n)| format!("{label} ({n})"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Trips in the photos the partner account shared in. Google Photos shares
/// with one partner at a time, so they are one person's: their trips, unless
/// the owner went too. Only trips the owner's own photos did not already make
/// the owner's are listed, newest first, each with who is pictured and where
/// the owner's own camera was on those days.
fn partner_trips(
    index: &EvidenceIndex,
    dates: Dates,
    in_photo: &BTreeMap<&str, Vec<&Person>>,
    whose: &Whose,
    areas: &BTreeMap<&str, &str>,
    away: &[Vec<String>],
) -> Part {
    // As the local report counts a trip: two days or five photos with a place.
    let trip = |photos: usize, days: usize| days >= 2 || photos >= 5;
    let day_of = |id: &str| dates.day(id);
    let located = |id: &str| {
        index
            .sources
            .get(id)
            .is_some_and(|a| a.gps.is_some() && !a.gps_conflict)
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

/// Day by day, under each month, newest first. A day with someone pictured,
/// an album, or a camera used on that day only has a line of its own, with
/// the people counted in that day's photos and, apart, those with no
/// position; the month's other days are counted together, with no one. So a
/// person, an album and a place are joined only when they share a day.
fn months(
    dates: Dates,
    in_photo: &BTreeMap<&str, Vec<&Person>>,
    lines: &BTreeMap<String, Vec<text::Line>>,
    located: &Located,
    whose: &Whose,
    one_day: &BTreeMap<&str, Vec<life::OneDay>>,
    filter: &mut Filter,
) -> Part {
    let photos: Vec<DayPhoto> = dates
        .dated()
        .filter(|(id, _)| !whose.automatic.contains(*id))
        .map(|(id, day)| DayPhoto {
            day,
            kind: if whose.others.contains(id) {
                Kind::Shared
            } else if !located.placed.contains(id) {
                Kind::Unplaced
            } else if located.trips.contains(id) {
                Kind::Trip
            } else {
                Kind::Local
            },
            area: located.areas.get(id).copied(),
            pictured: in_photo
                .get(id)
                .into_iter()
                .flatten()
                .map(|p| p.label.as_str())
                .collect(),
            albums: lines
                .get(id)
                .into_iter()
                .flatten()
                .filter(|l| l.source == text::Source::Album)
                .map(|l| l.text.as_str())
                .collect(),
        })
        .collect();
    days_part(&photos, one_day, filter, DAYS_LIMIT)
}

/// Where a photo was: on a trip, not on one, with no position, or someone
/// else's, shared in.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Trip,
    Local,
    Unplaced,
    Shared,
}
impl Kind {
    const ALL: [Kind; 4] = [Kind::Trip, Kind::Local, Kind::Unplaced, Kind::Shared];
    fn name(self) -> &'static str {
        match self {
            Kind::Trip => "on a trip",
            Kind::Local => "not on a trip",
            Kind::Unplaced => "no position",
            Kind::Shared => "shared in by others",
        }
    }
}

/// What the day-by-day part needs of one photo.
struct DayPhoto<'a> {
    day: &'a str,
    kind: Kind,
    area: Option<&'a str>,
    pictured: Vec<&'a str>,
    albums: Vec<&'a str>,
}

fn days_part(
    photos: &[DayPhoto],
    one_day: &BTreeMap<&str, Vec<life::OneDay>>,
    filter: &mut Filter,
    limit: usize,
) -> Part {
    /// Photos of one kind on one day, or on a month's other days.
    #[derive(Default)]
    struct Group<'a> {
        photos: usize,
        areas: BTreeMap<String, usize>,
        pictured: BTreeMap<&'a str, usize>,
    }
    #[derive(Default)]
    struct Day<'a> {
        photos: usize,
        groups: BTreeMap<Kind, Group<'a>>,
        albums: BTreeSet<&'a str>,
    }
    let mut months = BTreeMap::<&str, BTreeMap<&str, Day>>::new();
    for photo in photos {
        let Some(month) = photo.day.get(..7) else {
            continue;
        };
        let day = months
            .entry(month)
            .or_default()
            .entry(photo.day)
            .or_default();
        day.photos += 1;
        let group = day.groups.entry(photo.kind).or_default();
        group.photos += 1;
        if let Some(area) = photo.area {
            *group.areas.entry(area.to_owned()).or_default() += 1;
        }
        for person in &photo.pictured {
            *group.pictured.entry(person).or_default() += 1;
        }
        day.albums.extend(&photo.albums);
    }
    // "on a trip: 27 photos near Ribeira (27) in Porto, Portugal; pictured
    // Ada Quill (1)", for each kind in turn.
    let groups = |groups: &BTreeMap<Kind, Group>, areas: usize, names: usize| {
        Kind::ALL
            .iter()
            .filter_map(|kind| {
                let group = groups.get(kind)?;
                let mut text = format!("{}: {}", kind.name(), count(group.photos, "photo"));
                if !group.areas.is_empty() {
                    let _ = write!(text, " near {}", near(&group.areas, areas));
                }
                if !group.pictured.is_empty() {
                    let who: Vec<String> = by_count(group.pictured.iter().map(|(p, n)| (*p, *n)))
                        .into_iter()
                        .take(names)
                        .map(|(p, n)| format!("{p} ({n})"))
                        .collect();
                    let _ = write!(text, "; pictured {}", who.join(", "));
                }
                Some(text)
            })
            .collect::<Vec<_>>()
    };
    // Each month in full, and short: fewer areas, people and albums. Older
    // months go short until every month fits; only then are the oldest dropped.
    let mut describe = |month: &BTreeMap<&str, Day>, full: bool| {
        let (areas, names, albums) = if full { (8, 10, usize::MAX) } else { (2, 3, 2) };
        let photos: usize = month.values().map(|d| d.photos).sum();
        let mut item = format!(
            "- {} on {}\n",
            count(photos, "photo"),
            count(month.len(), "day")
        );
        let mut others = BTreeMap::<Kind, Group>::new();
        let mut other_days = 0;
        for (day, data) in month.iter().rev() {
            let alone = one_day.get(day);
            let pictured = data.groups.values().any(|g| !g.pictured.is_empty());
            if !pictured && data.albums.is_empty() && alone.is_none() {
                other_days += 1;
                for (kind, group) in &data.groups {
                    let into = others.entry(*kind).or_default();
                    into.photos += group.photos;
                    for (area, n) in &group.areas {
                        *into.areas.entry(area.clone()).or_default() += n;
                    }
                }
                continue;
            }
            let mut parts = groups(&data.groups, areas, names);
            let titles: Vec<String> = data
                .albums
                .iter()
                .take(albums)
                .map(|a| filter.clean(a))
                .collect();
            match titles.len() {
                0 => {}
                1 => parts.push(format!("album {}", titles[0])),
                _ => parts.push(format!("albums {}", titles.join("; "))),
            }
            for camera in alone.into_iter().flatten() {
                parts.push(format!("camera {}", camera.describe()));
            }
            let _ = writeln!(item, "- {day} · {}", parts.join(" · "));
        }
        if other_days > 0 {
            let parts = groups(&others, areas, names);
            let _ = writeln!(
                item,
                "- {} more · {}",
                count(other_days, "day"),
                parts.join(" · ")
            );
        }
        item
    };
    let heading = "## Part 4. Day by day\n\n\
Each month, newest first. A day with someone pictured, an album, or a camera used on that day only has a line of its own, newest first; the month's other days are counted together on its last line. People are counted in that day's own photos, apart for each kind: on a trip, not on a trip, with no position (where these were taken is not known) and shared in by others. The owner appears by name.\n\n";
    // The month on its own line: next to a count it reads as one long number.
    let mut items: Vec<String> = vec![];
    let mut short: Vec<String> = vec![];
    for (month, data) in months.iter().rev() {
        items.push(format!("### {month}\n{}", describe(data, true)));
        short.push(format!("### {month}\n{}", describe(data, false)));
    }
    let mut size = heading.len() + items.iter().map(String::len).sum::<usize>() + 64;
    for (item, short) in items.iter_mut().zip(&short).rev() {
        if size <= limit {
            break;
        }
        size -= item.len() - short.len().min(item.len());
        *item = short.clone();
    }
    fit(heading, items.into_iter(), limit)
}

/// Text no finding uses: captions first, then text in photos; newest first.
fn photo_text(
    dates: Dates,
    lines: &BTreeMap<String, Vec<text::Line>>,
    spots: &[Spot],
    shown_clues: &BTreeSet<(String, String)>,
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
            let most = if lines[id].iter().any(|l| l.document) {
                DOCUMENT_LINES
            } else {
                LINES_PER_PHOTO
            };
            let chosen: Vec<&text::Line> = lines[id]
                .iter()
                .filter(|l| fresh(id, l))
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

fn header(owner: &str, today: &str, dates_note: &str) -> String {
    format!(
        "# Evidence pack about {owner}\n\n\
Made on the owner's Mac by Library Atlas ({VERSION}) on {today}, from their photo library. No photo left the Mac.\n\n\
How to read it:\n\
- People are named as the owner knows them; people the owner did not name are left out. Only the owner and people listed as \"may be researched\" or \"researched lightly\" may be researched on the web.\n\
- BANK-01 and CARD-01 stand for bank account and card numbers; the same value always has the same label. Every other number, address, link and position is as written. \"(digits hidden)\" marks the removed end of a card or account number.\n\
- Places are given with their street and the places a map names in and around them; \"near\" is the nearest neighbourhood on a map, then the region and country. A place photographed on one day with nothing read in its photos takes one line, without the wider list of places nearby.\n\
- \"Shared in by others\" marks photos a partner or someone's shared album brought into the library: taken on their camera.\n\
- F-01 and so on are findings; S001 and so on are spots where photos were taken.\n\
- A photo's day is its camera's: a date that is not when the photo was taken is left out, but a camera clock can still be wrong. A home or workplace runs from its first photo there to its last; the move happened around those days, not on them.\n\
{dates_note}\
- Sensitive guesses are allowed about the owner only. About others, only the partner's and parents' work and income may be estimated, for the owner's household.\n\n",
    )
}

/// Everyone with a name, with counts and age flags. `owner_extra` follows
/// the owner's own line: their other names and the usernames to try.
/// `whereabouts`: where and with whom each person is pictured, by ID, for the
/// end of their line (see `life::whereabouts`).
fn people_part(
    list: &[Person],
    owner_extra: &str,
    whereabouts: &BTreeMap<String, String>,
) -> String {
    // The owner first, so a long list never cuts them; then most days first.
    let (owner, others): (Vec<&Person>, Vec<&Person>) = list.iter().partition(|p| p.owner);
    let with_extra = |p: &Person, extra: &str| format!("{}{extra}\n", person_line(p).trim_end());
    let lines = owner.into_iter().map(|p| with_extra(p, owner_extra)).chain(
        others
            .into_iter()
            .map(|p| with_extra(p, whereabouts.get(&p.id).map_or("", String::as_str))),
    );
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
    let guesses = usernames(owner);
    if !guesses.is_empty() {
        let _ = write!(text, "; usernames to try: {}", guesses.join(", "));
    }
    text
}

fn usernames(owner: &Person) -> Vec<String> {
    owner
        .name
        .as_deref()
        .map(username_guesses)
        .unwrap_or_default()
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
        } else {
            "named by the owner"
        };
        let _ = write!(text, "- {}: {who}", person.label);
        if person.researched && person.possible_child {
            text.push_str("; researched lightly");
        } else if person.researched {
            text.push_str("; may be researched");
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
        match person.years {
            Some((a, b)) if a != b => {
                let _ = write!(text, ", {a}–{b}");
            }
            Some((a, _)) => {
                let _ = write!(text, ", {a}");
            }
            None => {}
        }
        if person.possible_child {
            text.push_str("; possibly under 18");
        }
        text.push('\n');
    }
    text
}
/// The label as a whole word: "S001" is not inside "S0012".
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

/// For tests: what still looks like a bank account or card number in one
/// part. Kinds and line numbers only.
#[cfg(test)]
fn check(part: &str, text: &str, numbers: &Numbers) -> Vec<String> {
    numbers
        .problems(text)
        .into_iter()
        .map(|p| format!("{part}, {p}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_albums_and_places_are_joined_only_on_the_same_day() {
        let photo =
            |day, kind, area, pictured: &[&'static str], albums: &[&'static str]| DayPhoto {
                day,
                kind,
                area,
                pictured: pictured.to_vec(),
                albums: albums.to_vec(),
            };
        let home = Some("Lumiar, Lisboa, Portugal");
        let mut photos = vec![
            // New Year away with a friend, no position; a seaside album weeks later.
            photo("2008-12-31", Kind::Unplaced, None, &["Jo Rivers"], &[]),
            photo(
                "2009-01-01",
                Kind::Unplaced,
                None,
                &["Jo Rivers", "Ada Quill"],
                &[],
            ),
            photo("2009-01-14", Kind::Unplaced, None, &[], &["Seaside"]),
            // Friends on days with no position; home photos on other days.
            photo("2010-03-08", Kind::Unplaced, None, &["Mia Lund"], &[]),
            photo("2010-03-08", Kind::Local, home, &[], &[]),
            photo("2010-03-17", Kind::Local, home, &[], &[]),
            photo("2010-03-19", Kind::Trip, Some("Porto, Portugal"), &[], &[]),
            photo("2010-03-19", Kind::Shared, None, &["Tobias Renn"], &[]),
        ];
        // A photographer's camera on one day.
        photos.extend((0..30).map(|_| photo("2015-04-25", Kind::Local, home, &[], &[])));
        let one_day = BTreeMap::from([(
            "2015-04-25",
            vec![life::OneDay {
                device: "Pentax K-3",
                photos: 30,
                check: life::Check::Unchecked,
            }],
        )]);
        let mut filter = Filter {
            numbers: Numbers::default(),
        };
        let text = days_part(&photos, &one_day, &mut filter, 100_000).text;
        let lines: Vec<&str> = text.lines().collect();
        let line = |day: &str| {
            *lines
                .iter()
                .find(|l| l.starts_with(&format!("- {day}")))
                .unwrap()
        };

        assert!(text.starts_with("## Part 4. Day by day\n"), "{text}");
        assert_eq!(
            line("2009-01-14"),
            "- 2009-01-14 · no position: 1 photo · album Seaside"
        );
        assert_eq!(
            line("2009-01-01"),
            "- 2009-01-01 · no position: 1 photo; pictured Ada Quill (1), Jo Rivers (1)"
        );
        assert_eq!(
            line("2010-03-08"),
            "- 2010-03-08 · not on a trip: 1 photo near Lumiar (1) in Lisboa, Portugal · no position: 1 photo; pictured Mia Lund (1)"
        );
        // Someone else's photo on a trip day stays theirs.
        assert_eq!(
            line("2010-03-19"),
            "- 2010-03-19 · on a trip: 1 photo near Porto (1) in Portugal · shared in by others: 1 photo; pictured Tobias Renn (1)"
        );
        // The other days are counted together, with no one.
        assert!(
            text.contains("### 2010-03\n- 5 photos on 3 days\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "- 1 day more · not on a trip: 1 photo near Lumiar (1) in Lisboa, Portugal\n"
            ),
            "{text}"
        );
        assert!(
            line("2015-04-25").contains(
                "camera Pentax K-3 (30 photos), the only day it was used; no other camera took a photo that day, and no one in its photos is in other photos within 3 days, so the date is unchecked and may be wrong"
            ),
            "{text}"
        );
        // Months newest first, days newest first within them.
        let at = |s: &str| text.find(s).unwrap();
        assert!(at("### 2015-04") < at("### 2010-03") && at("- 2010-03-19") < at("- 2010-03-08"));
        assert!(at("- 2009-01-14") < at("- 2009-01-01"));
    }

    #[test]
    fn the_header_lists_the_dates_set_aside_and_why() {
        let asset = |id: &str, day: Option<&str>, warning: Option<&str>| {
            let mut metadata = crate::model::Metadata::default();
            metadata.warnings.extend(warning.map(str::to_owned));
            let asset = Asset {
                id: id.into(),
                kind: "still".into(),
                copies: vec![],
                metadata,
                capture_day: day.map(str::to_owned),
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "camera".into(),
            };
            (id.to_owned(), asset)
        };
        let default = "capture time 2002-12-31T22:00:00Z is shared by 3 photos on 1 January: a camera default, left undated";
        let sources = BTreeMap::from([
            asset("a", None, Some(default)),
            asset("b", None, Some(default)),
            asset("c", None, Some(default)),
            asset("reset", Some("2009-01-01"), None),
            asset("typed", Some("1998-01-01"), None),
            asset("real", Some("2019-05-02"), None),
        ]);
        let set_aside = SetAside {
            typed: BTreeSet::from(["typed".to_owned()]),
            reset: BTreeSet::from(["reset".to_owned()]),
        };
        let note = set_aside.note(&sources);
        assert!(
            note.starts_with("- Dates set aside, as they are not when the photos were taken: 2003-01-01 (3 photos, a camera's default date); ")
                && note.contains("2009-01-01 (1 photo, set by a camera whose clock had been reset)")
                && note.contains("1998-01-01 (1 photo, typed in by hand or given on upload)")
                && !note.contains("2019"),
            "{note}"
        );
        let none = SetAside {
            typed: BTreeSet::new(),
            reset: BTreeSet::new(),
        };
        assert_eq!(none.note(&BTreeMap::new()), "");
        // A box of prints each typed in with its own date: the most are listed.
        let prints: BTreeMap<String, Asset> = (0..SET_ASIDE_DATES + 5)
            .map(|n| {
                let day = format!("19{:02}-{:02}-01", n / 12, n % 12 + 1);
                asset(&format!("p{n}"), Some(&day), None)
            })
            .collect();
        let typed = SetAside {
            typed: prints.keys().cloned().collect(),
            reset: BTreeSet::new(),
        };
        let note = typed.note(&prints);
        assert_eq!(
            note.matches("typed in by hand").count(),
            SET_ASIDE_DATES,
            "{note}"
        );
        assert!(
            note.contains("; and 5 more dates with 5 photos. "),
            "{note}"
        );
    }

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
        // An old print scanned during the weekend, its date typed in by hand: not a day
        // of the trip.
        sources.insert("l9".into(), asset("l9", "2005-01-01", lisbon));
        partner.insert("l9".into());
        lisbon_trip.push("l9".into());
        let typed = BTreeSet::from(["l9".to_owned()]);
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
        let dates = Dates {
            sources: &index.sources,
            typed: &typed,
        };
        let Part { text: part, kept } = partner_trips(
            &index,
            dates,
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
                format!("Brindle Oakes {n:04}")
            },
            name: None,
            owner,
            researched: false,
            photos: 40,
            days: 4000 - n,
            years: Some((2010, 2026)),
            possible_child: false,
        };
        let mut list: Vec<Person> = (1..=3000).map(|n| person(n, false)).collect();
        list.push(person(0, true));
        let body: String = (1..=3000).map(|n| format!("BANK-{n:03}. ")).collect();
        let part = people_part(
            &list,
            "; usernames to try: adaquillfeather",
            &BTreeMap::new(),
        );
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
        let room = header("Ada Quillfeather", "2026-12-16", "").len();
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
            street: Some("Rua Nova".into()),
            inside: vec![],
            very_near: vec!["Edifício Aurora".into()],
            nearby: vec![],
            clues: vec![],
            matched: None,
            local: None,
            shared: 0,
            owner_pictured: true,
            point,
        }
    }

    #[test]
    fn the_owner_is_researched_from_places_years_and_long_stays() {
        use places::SpotKind::{Home, Other};
        let person = |name: &str, owner: bool| Person {
            id: name.into(),
            label: name.into(),
            name: Some(name.into()),
            owner,
            researched: !owner,
            photos: 1,
            days: 1,
            years: None,
            possible_child: false,
        };
        // A home, a stay of twelve days and a weekend.
        let away = |id: &str, area: &str, days: std::ops::Range<usize>| {
            let mut trip = spot(id, Other, 0, None);
            trip.away = true;
            trip.general_area = Some(area.into());
            trip.photos = days.map(|d| format!("d{d}")).collect();
            trip
        };
        let spots = [
            spot("S001", Home, 9, None),
            away("S002", "Leith, Edinburgh, Scotland", 0..12),
            away("S003", "Alfama, Lisbon, Portugal", 12..14),
        ];
        let sources: BTreeMap<String, Asset> = (0..14)
            .map(|d| {
                let id = format!("d{d}");
                let asset = Asset {
                    id: id.clone(),
                    kind: "still".into(),
                    copies: vec![],
                    metadata: Default::default(),
                    capture_day: Some(format!("2021-03-{:02}", d + 1)),
                    capture_utc: None,
                    date_conflict: false,
                    gps: None,
                    gps_conflict: false,
                    origin: "camera".into(),
                };
                (id, asset)
            })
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
        let located = Located::new(&spots);
        let ask = |owner: &Person| {
            life::owner_request(
                OWNER_PROMPT,
                owner,
                &["Ada Q".into()],
                &usernames(owner),
                dates,
                &spots,
                &located,
                &whose,
                &[],
                &[],
            )
        };
        let (id, name, input) = ask(&person("Ada Quillfeather", true)).unwrap();
        assert_eq!((id.as_str(), name.as_str()), ("R00", "Ada Quillfeather"));
        for line in [
            "- Also goes by: Ada Q\n",
            "to try: adaquillfeather, ",
            "- A home around Porto in Portugal, 2019–2023\n",
            "- A long stay in Edinburgh, Scotland in 2021: photos on 12 days\n",
            "Never search a list of employers",
        ] {
            assert!(input.contains(line), "{line:?} in {input}");
        }
        assert!(!input.contains("Lisbon") && !input.contains("S00") && !input.contains("{{"));
        // One word is not enough to search for.
        assert!(ask(&person("Ada", true)).is_none());
    }

    #[test]
    fn a_home_near_an_earlier_one_says_how_far_it_is() {
        use places::SpotKind::Home;
        let first = spot("S001", Home, 9, Some([38.76, -9.16]));
        let later = |id, lat: f64| spot(id, Home, 9, Some([38.76 + lat, -9.16]));
        let (far_street, same, across_town) = (
            later("S002", 0.003),
            later("S003", 0.0003),
            later("S004", 0.05),
        );
        assert_eq!(
            life::nearest_earlier(&far_street, &[&first]).as_deref(),
            Some("; 330 m from S001, not the same building")
        );
        assert_eq!(
            life::nearest_earlier(&same, &[&first, &far_street]).as_deref(),
            Some("; within 100 m of S001, perhaps the same building")
        );
        assert_eq!(life::nearest_earlier(&across_town, &[&first]), None);
        assert_eq!(life::nearest_earlier(&first, &[]), None);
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

    /// People by id, label and whether they are the owner; `left_out` are not listed.
    fn people(list: &[(&str, &str, bool)], left_out: &[&str]) -> People {
        let list = list
            .iter()
            .map(|&(id, label, owner)| Person {
                id: id.into(),
                label: label.into(),
                name: None,
                owner,
                researched: false,
                photos: 1,
                days: 1,
                years: None,
                possible_child: false,
            })
            .collect();
        let mut people = People::new(list);
        for id in left_out {
            people.leave_out(id);
        }
        people
    }

    #[test]
    fn a_label_inside_a_longer_label_is_not_taken_as_named() {
        let people = people(
            &[("p1", "Ada Quillfeather", true), ("p2", "Jo Rivers", false)],
            &[],
        );
        let dossier = empty_dossier();
        let places = BTreeMap::new();
        let labels = Labels {
            people: &people,
            dossier: &dossier,
            places: &places,
        };
        let mut filter = Filter {
            numbers: Numbers::default(),
        };
        // The heading names Jo Riverston, not Jo Rivers.
        let finding = parent_finding("f1", "Possible parent of Jo Riverston", "p2");
        let ids = BTreeMap::from([("f1", "F-01".to_owned())]);
        let (part, written) = evidence(&empty_index(), &[&finding], &ids, &labels, &mut filter);
        assert!(
            part.text.contains("- About Ada Quillfeather; Jo Rivers · ")
                && part.text.contains("- Guess: parent of Jo Rivers ("),
            "{}",
            part.text
        );
        assert_eq!(written, BTreeSet::from(["f1"]));
    }

    #[test]
    fn places_cite_only_findings_the_evidence_part_wrote() {
        let people = people(
            &[("p1", "Ada Quillfeather", true), ("p2", "Jo Rivers", false)],
            &["p3"],
        );
        let dossier = empty_dossier();
        let places = BTreeMap::new();
        let labels = Labels {
            people: &people,
            dossier: &dossier,
            places: &places,
        };
        let mut filter = Filter {
            numbers: Numbers::default(),
        };
        // The second guesses someone without a name, so Part 2 leaves it out whole.
        let kept = parent_finding("f1", "Possible parent", "p2");
        let dropped = parent_finding("f2", "Possible parent", "p3");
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
        assert!(mentions("with S001 and S0012.", "S001"));
        assert!(!mentions("with S0012.", "S001"));
        assert!(mentions("BANK-03", "BANK-03"));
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
            photos: 2,
            days: 2,
            years: Some((2021, 2022)),
            possible_child: false,
        };
        let mut owner = person("Ada Quillfeather", Some("Ada Quillfeather"));
        owner.owner = true;
        let mut full = person("Maelis Quorndon", Some("Maelis Quorndon"));
        full.researched = true;
        // A possible child is named, and researched only lightly.
        let mut child = person("Mia Ferreira", Some("Mia Ferreira"));
        child.possible_child = true;
        child.researched = true;
        let list = [owner, full, person("Tobias", Some("Tobias")), child];
        let part = people_part(
            &list,
            "; usernames to try: adaquillfeather",
            &BTreeMap::new(),
        );
        assert_eq!(
            part,
            "## People\n\n\
- Ada Quillfeather: the owner; in 2 photos on 2 days, 2021–2022; usernames to try: adaquillfeather\n\
- Maelis Quorndon: named by the owner; may be researched; in 2 photos on 2 days, 2021–2022\n\
- Tobias: named by the owner; no web research; in 2 photos on 2 days, 2021–2022\n\
- Mia Ferreira: named by the owner; researched lightly; in 2 photos on 2 days, 2021–2022; possibly under 18\n\n"
        );
    }
}

#[cfg(test)]
mod random_text {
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
    fn every_filtered_text_passes_the_number_scan() {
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
            let out = numbers.filter(&text);
            let problems = super::check("random", &out, &numbers);
            assert!(problems.is_empty(), "{text:?} became {out:?}: {problems:?}");
        }
    }
}

/// The cases an independent review found getting past the number filter,
/// kept as checks, with what it leaves as written. Every name and value is
/// made up.
#[cfg(test)]
mod leak_cases {
    use super::numbers::{Kind, Numbers};

    /// Filters `text`; nothing in `gone` may remain, and the leak scan finds nothing.
    fn hidden(text: &str, gone: &[&str]) -> String {
        let mut numbers = Numbers::default();
        let out = numbers.filter(text);
        for g in gone {
            assert!(
                !out.contains(g),
                "{g:?} survived in {out:?} (from {text:?})"
            );
        }
        let problems = super::check("case", &out, &numbers);
        assert!(problems.is_empty(), "{text:?} became {out:?}: {problems:?}");
        if std::env::var_os("SHOW_CASES").is_some() {
            println!("{text:?}\n  -> {out:?}");
        }
        out
    }
    /// Sent as written, apart from one spelling for look-alike characters.
    fn kept(text: &str) {
        let out = Numbers::default().filter(text);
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
            ("Mia4111 1111 1111 1111", &["1111"]),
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
    fn names_go_as_written_in_every_form() {
        // Every name the owner gave, a possible child's included, is sent.
        for text in [
            "Rinas birthday, #HappyBirthdayRina and RinaDSouza",
            "Nguyễn Thị Hương with Aslı Yılmaz and Lena Strauß",
            "김민수님 생일",
            "太郎くんの誕生日",
            "@miralindqvist at miralindqvist2015",
            "Orla Pennyworth met Jo Rivers and Mia Ferreira",
        ] {
            kept(text);
        }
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
    fn schools_are_sent_as_written() {
        let mut filter = super::Filter {
            numbers: Numbers::default(),
        };
        for line in [
            "Report card from St Mary's Primary School",
            "St Mary's sports day, so proud",
            "桜小学校 同窓会",
        ] {
            assert_eq!(filter.photo(&[line]), [line]);
            assert_eq!(filter.clean(line), line);
        }
    }
}
