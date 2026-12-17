//! Who is in the pack and what each is called. The owner and every named
//! adult are called by their name, and an adult with a full name is
//! researched lightly; possible children and people without a name are
//! P-labels. Every name ever given to a possible child is collected, so a
//! renamed or merged one is still hidden. Life-stage readings flag anyone who
//! could be under 18 today.
use super::names::{NamedPerson, Names, UNCLEAR, fold};
use super::{Choices, Dates, words};
use crate::prediction::{
    EntityOrigin, EvidenceFeature, index::EvidenceIndex, pair_scene, relationship_scene,
};
use crate::store::Store;
use anyhow::Result;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// People with no name are counted by label when pictured on this many days.
const LISTED_DAYS: usize = 3;

#[derive(Clone, Debug)]
pub(crate) struct Person {
    pub(crate) id: String,
    /// What the pack calls them: their name, or P-NN for a possible child or
    /// someone without a name.
    pub(crate) label: String,
    /// The name given at review or read from documents.
    pub(crate) name: Option<String>,
    pub(crate) owner: bool,
    /// Researched lightly on the web: an adult the owner named with a full
    /// name of two words or more, not read only from documents.
    pub(crate) researched: bool,
    pub(crate) from_documents: bool,
    pub(crate) photos: usize,
    pub(crate) days: usize,
    /// The first and last year they are pictured, for the pack's people part.
    pub(crate) years: Option<(i32, i32)>,
    pub(crate) possible_child: bool,
}
impl Person {
    /// Counted by label in the pack: the owner, anyone named, and anyone
    /// pictured on `LISTED_DAYS` days or more.
    pub(crate) fn listed(&self) -> bool {
        self.owner || self.name.is_some() || self.days >= LISTED_DAYS
    }
    /// Whose names are hidden: a possible child.
    pub(crate) fn hidden(&self) -> bool {
        !self.owner && self.possible_child
    }
    /// Called by a P-label in the pack: a possible child, or someone without a name.
    pub(crate) fn labelled(&self) -> bool {
        !self.owner && (self.possible_child || self.name.is_none())
    }
}

pub(crate) struct People {
    pub(crate) list: Vec<Person>,
    pub(crate) names: Names,
    /// The owner's other names in the run (see `owner_names`), for the web research.
    pub(crate) owner_names: Vec<String>,
    by_id: BTreeMap<String, usize>,
}
impl People {
    pub(crate) fn new(list: Vec<Person>, names: Names) -> Self {
        let by_id = list
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.clone(), i))
            .collect();
        People {
            list,
            names,
            owner_names: vec![],
            by_id,
        }
    }
    pub(crate) fn get(&self, id: &str) -> Option<&Person> {
        self.by_id.get(id).map(|&i| &self.list[i])
    }
    pub(crate) fn owner(&self) -> Option<&Person> {
        self.list.iter().find(|p| p.owner)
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
    for (id, entity) in &index.entities {
        let documentary = match entity.origin {
            EntityOrigin::FaceCluster => false,
            EntityOrigin::Documentary => true,
            _ => continue,
        };
        let name = if documentary {
            Some(entity.display_label.trim().to_owned()).filter(|n| !n.is_empty())
        } else {
            current.get(id.as_str()).map(|s| s.to_string())
        };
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
            from_documents: documentary,
            photos,
            days: entity.distinct_days,
            years,
            possible_child,
        });
    }
    let known = known_names(store, index, &groups)?;
    let child_names = hidden_names(&list, &known);
    let owner_names = owner_names(list.iter().find(|p| p.owner), &known, &child_names);
    // A name read from documents that is only the owner's own name is not a person.
    let owner_words: BTreeSet<String> = list
        .iter()
        .filter(|p| p.owner)
        .filter_map(|p| p.name.as_deref())
        .chain(owner_names.iter().map(String::as_str))
        .flat_map(name_words)
        .collect();
    list.retain(|p| {
        !(p.from_documents && p.name.as_deref().is_some_and(|n| subset(n, &owner_words)))
    });
    taken_for_children(&mut list, &child_names);

    // Most-pictured first, so the numbers mean the same thing for the same library.
    list.sort_by(|a, b| {
        (
            a.from_documents,
            std::cmp::Reverse(a.days),
            std::cmp::Reverse(a.photos),
            &a.id,
        )
            .cmp(&(
                b.from_documents,
                std::cmp::Reverse(b.days),
                std::cmp::Reverse(b.photos),
                &b.id,
            ))
    });
    let mut next = 0;
    for person in &mut list {
        // Research needs a full name, given in Photos: two words or more.
        person.researched = !person.owner
            && !person.from_documents
            && !person.possible_child
            && person
                .name
                .as_deref()
                .is_some_and(|n| name_words(n).len() >= 2);
        person.label = if person.owner {
            person.name.clone().unwrap_or_else(|| "the owner".into())
        } else if let Some(name) = person.name.clone().filter(|_| !person.possible_child) {
            name
        } else {
            next += 1;
            format!("P-{next:02}")
        };
    }
    let names = Names::new(&named_people(&list, &known));
    let mut people = People::new(list, names);
    people.owner_names = owner_names;
    Ok(people)
}

/// A name's words of two letters or more, folded.
fn name_words(name: &str) -> Vec<String> {
    words(name)
        .into_iter()
        .filter(|w| w.chars().count() >= 2)
        .collect()
}
fn subset(name: &str, kept: &BTreeSet<String>) -> bool {
    let w = name_words(name);
    !w.is_empty() && w.iter().all(|w| kept.contains(w))
}
/// Whether `name` holds every word of any of these full names (two words or more).
fn holds_any(name: &str, full_names: &[Vec<String>]) -> bool {
    let have: BTreeSet<String> = name_words(name).into_iter().collect();
    full_names
        .iter()
        .any(|f| f.len() >= 2 && f.iter().all(|w| have.contains(w)))
}

/// Every name a possible child has held: their own, and each the run's
/// history gave them.
fn hidden_names(list: &[Person], known: &[Known]) -> Vec<String> {
    let children: BTreeSet<&str> = list
        .iter()
        .filter(|p| p.hidden())
        .map(|p| p.id.as_str())
        .collect();
    list.iter()
        .filter(|p| p.hidden())
        .filter_map(|p| p.name.clone())
        .chain(
            known
                .iter()
                .filter(|k| k.person.as_deref().is_some_and(|p| children.contains(p)))
                .map(|k| k.name.clone()),
        )
        .collect()
}

/// Anyone else whose name holds a possible child's full name is taken for
/// that child and hidden too: "Mia Ferreira" read from her school report, or
/// an adult given her name. Only the owner keeps their own name.
fn taken_for_children(list: &mut [Person], child_names: &[String]) {
    let full: Vec<Vec<String>> = child_names.iter().map(|n| name_words(n)).collect();
    for person in list.iter_mut().filter(|p| !p.owner && !p.possible_child) {
        if person.name.as_deref().is_some_and(|n| holds_any(n, &full)) {
            person.possible_child = true;
        }
    }
}

/// The owner's other names in the run, each once, in the order given:
/// earlier names at review, Google people tags matched to them, and names read
/// for them from documents. Undone edits are left out, and so is any name
/// holding a word of a possible child's name that is not also a word of the
/// owner's own name, since the list goes out after the final check.
fn owner_names(owner: Option<&Person>, known: &[Known], child_names: &[String]) -> Vec<String> {
    let Some(owner) = owner else {
        return vec![];
    };
    let current = owner.name.as_deref().unwrap_or_default().trim();
    let hidden = Names::new(&[NamedPerson {
        names: child_names.to_vec(),
        label: Some(UNCLEAR.into()),
    }]);
    let own: Vec<&str> = current.split_whitespace().collect();
    let mut seen = BTreeSet::from([fold(current)]);
    known
        .iter()
        .filter(|k| k.standing && k.person.as_deref() == Some(owner.id.as_str()))
        .map(|k| k.name.trim())
        .filter(|n| !n.is_empty() && hidden.filter(n, &own) == *n && seen.insert(fold(n)))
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

/// Names sent as written: the owner's, and every name of anyone not hidden.
/// A possible child's names, earlier ones included, are replaced by their
/// label. A name from the run's history given to nobody in the list now
/// (hidden at review, undone, an unmatched tag) is no one known to be a
/// child, and is left as written. A name holding a possible child's full name
/// is the child's, wherever it was given ("Mia Ferreira", once an adult's
/// name by mistake): only the owner's own name is kept whatever it holds.
fn named_people(people: &[Person], known: &[Known]) -> Vec<NamedPerson> {
    let full: Vec<Vec<String>> = hidden_names(people, known)
        .iter()
        .map(|n| name_words(n))
        .collect();
    let kept = |name: &str| NamedPerson {
        names: vec![name.to_owned()],
        label: None,
    };
    let mut out: Vec<NamedPerson> = vec![];
    for person in people {
        let Some(name) = person.name.as_deref() else {
            continue;
        };
        if person.hidden() {
            out.push(NamedPerson {
                names: vec![name.to_owned()],
                label: Some(person.label.clone()),
            });
        } else if person.owner || !holds_any(name, &full) {
            out.push(kept(name));
        }
    }
    let by_id: BTreeMap<&str, &Person> = people.iter().map(|p| (p.id.as_str(), p)).collect();
    for k in known {
        let Some(person) = k.person.as_deref().and_then(|id| by_id.get(id)) else {
            continue;
        };
        if person.hidden() {
            out.push(NamedPerson {
                names: vec![k.name.clone()],
                label: Some(person.label.clone()),
            });
        } else if !holds_any(&k.name, &full) {
            out.push(kept(&k.name));
        }
    }
    out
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

    /// Someone named `name` (or nobody), with the pack's label for them.
    fn person(id: &str, label: &str, name: Option<&str>) -> Person {
        Person {
            id: id.into(),
            label: label.into(),
            name: name.map(str::to_owned),
            owner: false,
            researched: false,
            from_documents: false,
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
    /// The owner; two adults; a name read from a document; a possible
    /// child; someone unnamed.
    fn everyone() -> Vec<Person> {
        let mut owner = person("me", "Ilsa Ferreira", Some("Ilsa Ferreira"));
        owner.owner = true;
        let mut document = person("d", "Odile Varga", Some("Odile Varga"));
        document.from_documents = true;
        let mut child = person("c", "P-01", Some("Mia Ferreira"));
        child.possible_child = true;
        vec![
            owner,
            person("a", "Maelis Quorndon", Some("Maelis Quorndon")),
            person("b", "Rina Ferreira", Some("Rina Ferreira")),
            document,
            child,
            person("u", "P-02", None),
        ]
    }

    #[test]
    fn only_a_possible_childs_names_are_hidden() {
        let people = everyone();
        assert_eq!(
            people.iter().map(Person::labelled).collect::<Vec<_>>(),
            [false, false, false, false, true, true]
        );
        let known = vec![
            known(Some("b"), "Rin"),             // an adult renamed
            known(Some("c"), "Mimi"),            // the child, renamed
            known(Some("gone"), "Jordan Lee"),   // hidden at review
            known(None, "Ottoline"),             // undone, or an unmatched tag
            known(Some("me"), "I. R. Ferreira"), // the owner's earlier name
        ];
        let names = Names::new(&named_people(&people, &known));
        let adults =
            "Ilsa Ferreira, Maelis Quorndon, Rina Ferreira, Rin, Odile Varga, Jordan Lee, Ottoline";
        assert_eq!(names.filter(adults, &[]), adults);
        assert_eq!(
            names.filter("Mia Ferreira, Mia, Mimi, Ferreira", &[]),
            "P-01, P-01, P-01, P-00"
        );
        // The final check finds a child's earlier name, by line only.
        assert_eq!(
            names.problems("Maelis met Rin.\nMimi came.", &[]),
            ["line 2: a hidden name"]
        );
    }

    #[test]
    fn a_childs_full_name_wins_wherever_else_it_was_given() {
        let mut people = everyone();
        // A school report read as "Mia Ferreira", and an adult once given her name.
        let mut report = person("r", "Mia Ferreira", Some("Mia Ferreira"));
        report.from_documents = true;
        people.push(report);
        let known = vec![known(Some("a"), "Mia Ferreira")];
        let child_names = hidden_names(&people, &known);
        taken_for_children(&mut people, &child_names);
        assert!(people.iter().find(|p| p.id == "r").unwrap().possible_child);
        assert!(!people.iter().find(|p| p.id == "a").unwrap().possible_child);
        people.last_mut().unwrap().label = "P-03".into();
        let names = Names::new(&named_people(&people, &known));
        let out = names.filter("Mia Ferreira's report, with Maelis Quorndon", &[]);
        assert_eq!(out, "P-00's report, with Maelis Quorndon");
        assert!(names.problems(&out, &[]).is_empty());
        assert!(!names.problems("Mia Ferreira's report", &[]).is_empty());
    }

    #[test]
    fn the_owners_other_names_leave_out_a_childs_and_undone_ones() {
        let people = everyone();
        let mut undone = known(Some("me"), "Sam Quorne");
        undone.standing = false;
        let known = vec![
            known(Some("me"), "Ilsa"),
            known(Some("me"), "I. R. Ferreira"),
            known(Some("me"), "ILSA FERREIRA"), // the current name again
            known(Some("me"), "i. r. ferreira"),
            known(Some("me"), "Mia"), // a possible child's name, given by mistake
            known(Some("b"), "Rin"),
            undone,
        ];
        let child_names = hidden_names(&people, &known);
        assert_eq!(
            owner_names(people.first(), &known, &child_names),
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
