//! Who is in the pack and what each is called: the owner, and everyone the
//! owner named, by that name. Everyone else is left out entirely: people
//! without a name, and names read from documents, unless the name is the
//! owner's or one the owner gave someone (then it is them). The text such a
//! name was read from is still sent as photo text. Names are never hidden: a
//! possible child named at review is sent too, and researched lightly.
//! Life-stage readings flag anyone who could be under 18 today.
use super::names::fold;
use super::{Choices, Dates, words};
use crate::prediction::{
    EntityOrigin, EvidenceFeature, index::EvidenceIndex, pair_scene, relationship_scene,
};
use crate::store::Store;
use anyhow::Result;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub(crate) struct Person {
    pub(crate) id: String,
    /// What the pack calls them: their name, or "the owner" for an owner
    /// without one.
    pub(crate) label: String,
    /// The name given at review.
    pub(crate) name: Option<String>,
    pub(crate) owner: bool,
    /// Researched on the web: anyone but the owner with a full name of two
    /// words or more; a possible child only lightly.
    pub(crate) researched: bool,
    pub(crate) photos: usize,
    pub(crate) days: usize,
    /// The first and last year they are pictured, for the pack's people part.
    pub(crate) years: Option<(i32, i32)>,
    pub(crate) possible_child: bool,
}

pub(crate) struct People {
    pub(crate) list: Vec<Person>,
    /// The owner's other names in the run (see `owner_names`), for the web research.
    pub(crate) owner_names: Vec<String>,
    by_id: BTreeMap<String, usize>,
    /// Names read from documents that are only the owner's own name: the owner.
    as_owner: BTreeSet<String>,
    /// Names read from documents that are a name the owner gave someone: that
    /// person's id.
    as_named: BTreeMap<String, String>,
    /// People left out: no name, or a name read from documents that is not
    /// the owner's or one the owner gave.
    left_out: BTreeSet<String>,
}
impl People {
    pub(crate) fn new(list: Vec<Person>) -> Self {
        let by_id = list
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.clone(), i))
            .collect();
        People {
            list,
            owner_names: vec![],
            by_id,
            as_owner: BTreeSet::new(),
            as_named: BTreeMap::new(),
            left_out: BTreeSet::new(),
        }
    }
    pub(crate) fn get(&self, id: &str) -> Option<&Person> {
        self.by_id.get(id).map(|&i| &self.list[i])
    }
    pub(crate) fn owner(&self) -> Option<&Person> {
        self.list.iter().find(|p| p.owner)
    }
    /// What the pack calls this person, or None for someone left out.
    pub(crate) fn label(&self, id: &str) -> Option<String> {
        match self.get(id) {
            Some(person) => Some(person.label.clone()),
            None if self.as_owner.contains(id) => {
                Some(self.owner().map_or("the owner".into(), |o| o.label.clone()))
            }
            None => self
                .as_named
                .get(id)
                .and_then(|named| self.get(named))
                .map(|p| p.label.clone()),
        }
    }
    /// Someone the pack leaves out: no finding or line about them is sent.
    pub(crate) fn left_out(&self, id: &str) -> bool {
        self.left_out.contains(id)
    }
    #[cfg(test)]
    pub(crate) fn leave_out(&mut self, id: &str) {
        self.left_out.insert(id.to_owned());
    }
}

/// A name the run has held: who it was given to when known, and whether the
/// edit that gave it still stands (it was not undone).
struct Known {
    person: Option<String>,
    name: String,
    standing: bool,
}

pub(crate) fn collect(
    store: &Store,
    index: &EvidenceIndex,
    dates: Dates,
    choices: &Choices,
) -> Result<People> {
    let groups = crate::scouting::people(store)?;
    let current: BTreeMap<&str, &str> = groups
        .iter()
        .filter_map(|g| Some((g.id.as_str(), g.label.as_deref()?.trim())))
        .filter(|(_, l)| !l.is_empty())
        .collect();
    let readings = age_readings(store, index, dates)?;

    let mut list = Vec::new();
    let mut left_out = BTreeSet::new();
    // Names read from documents: the owner, someone the owner named, or no one.
    let mut documents: Vec<(&String, &str)> = Vec::new();
    for (id, entity) in &index.entities {
        match entity.origin {
            EntityOrigin::FaceCluster => {}
            EntityOrigin::Documentary => {
                documents.push((id, entity.display_label.trim()));
                continue;
            }
            _ => continue,
        }
        let name = current.get(id.as_str()).map(|s| s.to_string());
        if name.is_none() && !entity.owner {
            left_out.insert(id.clone());
            continue;
        }
        let photos = index.appearances.get(id).map_or(0, BTreeSet::len);
        let years = index.appearances.get(id).and_then(|assets| {
            let years: Vec<i32> = assets.iter().filter_map(|a| dates.year(a)).collect();
            Some((*years.iter().min()?, *years.iter().max()?))
        });
        let mine = readings.get(id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
        let possible_child = !entity.owner && possible_child(mine, choices.today_year());
        list.push(Person {
            id: id.clone(),
            label: String::new(),
            name,
            owner: entity.owner,
            researched: false,
            photos,
            days: entity.distinct_days,
            years,
            possible_child,
        });
    }
    let known = known_names(store, index, &groups)?;
    let owner_names = owner_names(list.iter().find(|p| p.owner), &known);
    let all_owner_names: Vec<&str> = list
        .iter()
        .filter(|p| p.owner)
        .filter_map(|p| p.name.as_deref())
        .chain(owner_names.iter().map(String::as_str))
        .collect();
    let (as_owner, as_named, documents_out) = documents_of(&documents, &list, &all_owner_names);
    left_out.extend(documents_out);

    // Most-pictured first, so the list reads the same way for the same library.
    list.sort_by(|a, b| {
        (
            std::cmp::Reverse(a.days),
            std::cmp::Reverse(a.photos),
            &a.id,
        )
            .cmp(&(
                std::cmp::Reverse(b.days),
                std::cmp::Reverse(b.photos),
                &b.id,
            ))
    });
    for person in &mut list {
        // Research needs a full name.
        person.researched = !person.owner && person.name.as_deref().is_some_and(searchable);
        person.label = person.name.clone().unwrap_or_else(|| "the owner".into());
    }
    let mut people = People::new(list);
    people.owner_names = owner_names;
    people.as_owner = as_owner;
    people.as_named = as_named;
    people.left_out = left_out;
    Ok(people)
}

/// Whether a name is full enough to search for, titles aside.
pub(crate) fn searchable(name: &str) -> bool {
    full_name(&bare_words(name))
}

/// Whose each name read from documents is: someone's the owner named when it
/// is their name, titles and case aside; else the owner's when it is a full
/// name and every word is one of the owner's names (`owner_names`); else no
/// one's, and it is left out. A name the owner gave two people is no one's,
/// and so is one that is both someone's and the owner's own: a father "Idris
/// Bello" is never his son "Tariq Idris Bello". Returns the owner's, the
/// named people's (with whose) and the left out.
fn documents_of(
    documents: &[(&String, &str)],
    list: &[Person],
    owner_names: &[&str],
) -> (BTreeSet<String>, BTreeMap<String, String>, BTreeSet<String>) {
    let owner_words: BTreeSet<String> = owner_names.iter().copied().flat_map(name_words).collect();
    let owner_full: BTreeSet<BTreeSet<String>> =
        owner_names.iter().copied().map(bare_words).collect();
    let mut given = BTreeMap::<BTreeSet<String>, Option<&str>>::new();
    for person in list.iter().filter(|p| !p.owner) {
        if let Some(name) = person.name.as_deref() {
            given
                .entry(bare_words(name))
                .and_modify(|id| *id = None)
                .or_insert(Some(&person.id));
        }
    }
    let mut as_owner = BTreeSet::new();
    let mut as_named = BTreeMap::new();
    let mut out = BTreeSet::new();
    for (id, name) in documents {
        let words = bare_words(name);
        let given = Some(&words)
            .filter(|w| !w.is_empty())
            .and_then(|w| given.get(w));
        match given {
            Some(Some(named)) if !owner_full.contains(&words) => {
                as_named.insert((*id).clone(), (*named).to_owned());
            }
            Some(_) => {
                out.insert((*id).clone());
            }
            None if subset(name, &owner_words) => {
                as_owner.insert((*id).clone());
            }
            None => {
                out.insert((*id).clone());
            }
        }
    }
    (as_owner, as_named, out)
}

/// A name's words of two letters or more, folded.
fn name_words(name: &str) -> Vec<String> {
    words(name)
        .into_iter()
        .filter(|w| w.chars().count() >= 2)
        .collect()
}
/// A name's words without titles: "Ms JO RIVERS" and "Jo Rivers" are one name.
pub(super) fn bare_words(name: &str) -> BTreeSet<String> {
    name_words(name)
        .into_iter()
        .filter(|w| !TITLES.contains(&w.as_str()))
        .collect()
}
/// Whether `name` is a full name, titles and initials aside, and every word
/// is one of `kept`: "Mr Jo Rivers" is Jo Rivers. One word alone ("Mr
/// Rivers", "R. RIVERS") may be anyone in the family, so it is no one's.
fn subset(name: &str, kept: &BTreeSet<String>) -> bool {
    let w = bare_words(name);
    full_name(&w) && w.iter().all(|w| kept.contains(w))
}
/// A name's words, titles aside, that name one person: two words or more, or
/// one of two characters or more in Chinese, Japanese or Korean script, which
/// writes a whole name without a space ("王伟", "김민준"). One word in other
/// scripts is a first name or a family name, which many people share.
fn full_name(words: &BTreeSet<String>) -> bool {
    let whole = |w: &String| {
        w.chars().count() >= 2
            && w.chars().all(|c| {
                matches!(c,
                    '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}'
                    | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{2FA1F}')
            })
    };
    words.len() >= 2 || words.iter().next().is_some_and(whole)
}
/// Words written beside a name on documents, folded. Not ones that are also
/// names or common name words ("Sri", "Kumari", "Don", "Pan", "Tuan", "Eng").
const TITLES: &[&str] = &[
    "mr", "mrs", "ms", "miss", "mx", "dr", "prof", "sir", "madam", "jr", "shri", "smt", "mme",
    "mlle", "herr", "frau", "sr", "sra", "srta", "sig", "sigra", "dott", "dhr", "mevr", "drs",
    "ir", "pani", "bapak", "ibu", "encik", "puan", "adv",
];

/// The owner's other names in the run, each once, in the order given:
/// earlier names at review, Google people tags matched to them, and names read
/// for them from documents. Undone edits are left out.
fn owner_names(owner: Option<&Person>, known: &[Known]) -> Vec<String> {
    let Some(owner) = owner else {
        return vec![];
    };
    let current = owner.name.as_deref().unwrap_or_default().trim();
    let mut seen = BTreeSet::from([fold(current)]);
    known
        .iter()
        .filter(|k| k.standing && k.person.as_deref() == Some(owner.id.as_str()))
        .map(|k| k.name.trim())
        .filter(|n| !n.is_empty() && seen.insert(fold(n)))
        .map(str::to_owned)
        .collect()
}

/// Every name the run has ever held, with the person it was given to when known.
fn known_names(
    store: &Store,
    index: &EvidenceIndex,
    groups: &[crate::scouting::Person],
) -> Result<Vec<Known>> {
    let mut known = Vec::new();
    let rows = store.feedback_rows()?;
    let undone: BTreeSet<i64> = rows
        .iter()
        .filter(|(_, action, _)| action == "undo")
        .filter_map(|(_, _, body)| serde_json::from_str::<Value>(body).ok()?["seq"].as_i64())
        .collect();
    // Every review edit, including renamed, merged, hidden and undone ones.
    for (seq, action, body) in rows {
        let Ok(body) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        let person = body["person"]
            .as_str()
            .or_else(|| body["keep"].as_str())
            .map(str::to_owned)
            .filter(|_| action != "undo");
        let mut labels = Vec::new();
        strings_under(&body, &mut labels);
        for label in labels {
            known.push(Known {
                person: person.clone(),
                name: label,
                standing: action != "undo" && !undone.contains(&seq),
            });
        }
    }
    // Google people tags: the group a tag was matched to, or nobody.
    let suggested = crate::scouting::tag_suggestions(store, groups).unwrap_or_default();
    let by_tag: BTreeMap<String, &String> = suggested.iter().map(|(g, t)| (fold(t), g)).collect();
    if let Some(tags) = store.snapshot()?.people_tags()? {
        for tag in tags.into_values().flatten() {
            known.push(Known {
                person: by_tag.get(&fold(&tag)).map(|g| g.to_string()),
                name: tag,
                standing: true,
            });
        }
    }
    for (id, entity) in &index.entities {
        if matches!(
            entity.origin,
            EntityOrigin::FaceCluster | EntityOrigin::Documentary
        ) {
            for alias in &entity.aliases {
                known.push(Known {
                    person: Some(id.clone()),
                    name: alias.literal.clone(),
                    standing: true,
                });
            }
        }
    }
    Ok(known)
}
/// Strings under any "label" or "name" key, at any depth.
fn strings_under(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                match (key.as_str(), value) {
                    ("label" | "name" | "names", Value::String(s)) => out.push(s.clone()),
                    ("label" | "name" | "names", Value::Array(items)) => {
                        out.extend(items.iter().filter_map(Value::as_str).map(str::to_owned))
                    }
                    _ => strings_under(value, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| strings_under(v, out)),
        _ => {}
    }
}

/// Each life stage's youngest possible age; generous, since a teenager can be read as an adult.
fn youngest(stage: &str) -> Option<i32> {
    Some(match stage {
        "baby" => 0,
        "child" => 1,
        "teen" => 11,
        "young_adult" => 16,
        "middle_adult" => 30,
        "older_adult" => 50,
        _ => return None,
    })
}
/// Readings showing someone is an adult today needed to rule out a younger
/// reading: one reading can be wrong, two from photos that agree rarely are.
const ADULT_PROOFS: usize = 2;
/// Under 18 today: a reading allows it (photo year, stage: its youngest age
/// plus the years since is under 18), and fewer than `ADULT_PROOFS` readings
/// show an adult today. A friend read as a young adult in photos from 15
/// years ago is an adult now, however young a recent photo looks.
fn possible_child(readings: &[(i32, String)], today_year: i32) -> bool {
    let today =
        |(year, stage): &(i32, String)| youngest(stage).map(|age| age + (today_year - year));
    let allows = readings.iter().filter_map(today).any(|age| age < 18);
    let adult = readings
        .iter()
        .filter_map(today)
        .filter(|&age| age >= 18)
        .count();
    allows && adult < ADULT_PROOFS
}

/// Life-stage readings per person, from pair photos and relationship scenes.
/// Photos whose date is typed in or in conflict give no year.
fn age_readings(
    store: &Store,
    index: &EvidenceIndex,
    dates: Dates,
) -> Result<BTreeMap<String, Vec<(i32, String)>>> {
    let mut readings = BTreeMap::<String, Vec<(i32, String)>>::new();
    for row in pair_scene::current_rows(store, index).unwrap_or_default() {
        if let Some(y) = dates.year(&row.source) {
            readings
                .entry(row.other.clone())
                .or_default()
                .push((y, row.other_stage.clone()));
        }
    }
    for record in index.evidence.values() {
        let EvidenceFeature::PersonAppearance {
            subject,
            description,
            ..
        } = &record.feature
        else {
            continue;
        };
        let Some(stage) = relationship_scene::life_stage_of(description) else {
            continue;
        };
        for source in &record.root_sources {
            if let Some(y) = dates.year(source) {
                readings
                    .entry(subject.id.clone())
                    .or_default()
                    .push((y, stage.to_owned()));
            }
        }
    }
    Ok(readings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(id: &str, name: Option<&str>) -> Person {
        Person {
            id: id.into(),
            label: name.unwrap_or("the owner").into(),
            name: name.map(str::to_owned),
            owner: false,
            researched: false,
            photos: 1,
            days: 1,
            years: None,
            possible_child: false,
        }
    }
    fn known(person: Option<&str>, name: &str) -> Known {
        Known {
            person: person.map(str::to_owned),
            name: name.into(),
            standing: true,
        }
    }

    #[test]
    fn labels_are_names_and_left_out_people_have_none() {
        let mut owner = person("me", Some("Ilsa Ferreira"));
        owner.owner = true;
        let mut child = person("c", Some("Mia Ferreira"));
        child.possible_child = true;
        let mut people = People::new(vec![owner, person("a", Some("Maelis Quorndon")), child]);
        people.as_owner.insert("d-me".into());
        people.left_out.insert("u".into());
        assert_eq!(people.label("c").as_deref(), Some("Mia Ferreira"));
        assert_eq!(people.label("d-me").as_deref(), Some("Ilsa Ferreira"));
        assert_eq!(people.label("u"), None);
        assert!(people.left_out("u") && !people.left_out("a"));
    }

    #[test]
    fn a_document_name_of_the_owners_words_and_a_title_is_the_owner() {
        let owner: BTreeSet<String> = ["ilsa", "ferreira"].map(str::to_owned).into();
        for name in [
            "Ilsa Ferreira",
            "MR ILSA FERREIRA",
            "Dr Ferreira Ilsa",
            "Sra. Ilsa Ferreira",
            "Prof. ILSA FERREIRA",
        ] {
            assert!(subset(name, &owner), "{name}");
        }
        // One word alone may be a relative's name, or anyone's.
        for name in [
            "Rina Ferreira",
            "Mr",
            "Ms Rina",
            "Ms. Ilsa",
            "R. FERREIRA",
            "Mrs Ferreira",
        ] {
            assert!(!subset(name, &owner), "{name}");
        }
    }

    #[test]
    fn a_document_name_is_the_owner_someone_named_or_no_one() {
        let mut owner = person("me", Some("Ilsa Ferreira"));
        owner.owner = true;
        let list = [
            owner,
            person("a", Some("Maelis Quorndon")),
            person("b", Some("Tobias Renn")),
            person("c", Some("Tobias Renn")),
        ];
        let ids: Vec<String> = (0..6).map(|i| format!("d{i}")).collect();
        let documents: Vec<(&String, &str)> = ids
            .iter()
            .zip([
                "MS ILSA FERREIRA",
                "maelis quorndon",
                "Ms. Maelis Quorndon",
                "Odile Varga",
                "Tobias Renn",
                "Maelis",
            ])
            .collect();
        let (as_owner, as_named, out) = documents_of(&documents, &list, &["Ilsa Ferreira"]);
        assert_eq!(as_owner, BTreeSet::from(["d0".to_owned()]));
        assert_eq!(
            as_named,
            BTreeMap::from([("d1".to_owned(), "a".to_owned()), ("d2".into(), "a".into())])
        );
        // Not a name the owner gave, a name given twice, or only part of one.
        assert_eq!(out, ["d3", "d4", "d5"].map(str::to_owned).into());

        let mut people = People::new(list.to_vec());
        people.as_named = as_named;
        people.left_out = out;
        assert_eq!(people.label("d2").as_deref(), Some("Maelis Quorndon"));
        assert!(people.label("d3").is_none() && people.left_out("d3"));
    }

    #[test]
    fn a_relatives_name_inside_the_owners_is_the_relatives() {
        let mut owner = person("me", Some("Tariq Idris Bello"));
        owner.owner = true;
        let list = [
            owner,
            person("f", Some("Idris Bello")),
            person("t", Some("Tobias Renn")),
        ];
        let ids: Vec<String> = (0..4).map(|i| format!("d{i}")).collect();
        let documents: Vec<(&String, &str)> = ids
            .iter()
            .zip([
                "MR IDRIS BELLO",
                "Tariq Idris Bello",
                "Tariq Bello",
                "Tobias Renn",
            ])
            .collect();
        // The owner bears a named person's name too: no one can tell whose it is.
        let owners = ["Tariq Idris Bello", "Tobias Renn"];
        let (as_owner, as_named, out) = documents_of(&documents, &list, &owners);
        assert_eq!(as_owner, ["d1", "d2"].map(str::to_owned).into());
        assert_eq!(
            as_named,
            BTreeMap::from([("d0".to_owned(), "f".to_owned())])
        );
        assert_eq!(out, BTreeSet::from(["d3".to_owned()]));
    }

    #[test]
    fn one_word_is_a_full_name_only_in_scripts_written_without_spaces() {
        let full = |name: &str| full_name(&bare_words(name));
        for name in ["王伟", "김민준", "やまだ", "Jo Rivers", "Mr Jo Rivers"] {
            assert!(full(name), "{name}");
        }
        for name in ["Rivers", "Dr Rivers", "王", "Mr", ""] {
            assert!(!full(name), "{name}");
        }
        let owner: BTreeSet<String> = BTreeSet::from(["王伟".to_owned()]);
        assert!(subset("王伟", &owner) && !subset("王", &owner) && !subset("王伟明", &owner));
    }

    #[test]
    fn the_owners_other_names_leave_out_undone_ones() {
        let mut owner = person("me", Some("Ilsa Ferreira"));
        owner.owner = true;
        let mut undone = known(Some("me"), "Sam Quorne");
        undone.standing = false;
        let known = vec![
            known(Some("me"), "Ilsa"),
            known(Some("me"), "I. R. Ferreira"),
            known(Some("me"), "ILSA FERREIRA"), // the current name again
            known(Some("me"), "i. r. ferreira"),
            known(Some("b"), "Rin"),
            undone,
        ];
        assert_eq!(
            owner_names(Some(&owner), &known),
            ["Ilsa", "I. R. Ferreira"]
        );
    }

    #[test]
    fn anyone_who_could_be_under_18_today_is_a_possible_child() {
        let r = |y: i32, s: &str| (y, s.to_owned());
        assert!(possible_child(&[r(2010, "child")], 2026));
        assert!(possible_child(&[r(2020, "teen")], 2026));
        assert!(possible_child(&[r(2025, "young_adult")], 2026));
        assert!(possible_child(
            &[r(2012, "middle_adult"), r(2020, "teen")],
            2026
        ));
        assert!(!possible_child(&[r(2014, "teen"), r(2019, "teen")], 2026));
        assert!(!possible_child(&[r(2024, "middle_adult")], 2026));
        assert!(!possible_child(&[r(2020, "unclear")], 2026));
        assert!(!possible_child(&[], 2026));
        // A college friend since 2009, read young in a recent photo, is an adult.
        assert!(!possible_child(
            &[
                r(2009, "young_adult"),
                r(2011, "teen"),
                r(2025, "young_adult")
            ],
            2026
        ));
        // A child seen growing up stays a possible child.
        assert!(possible_child(
            &[r(2014, "baby"), r(2018, "child"), r(2025, "teen")],
            2026
        ));
    }
}
