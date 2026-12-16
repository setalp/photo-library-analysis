//! Observed animal/person/place co-occurrence; ownership remains a hypothesis.
use super::SceneStatus;
use super::identity::{Appearance, Membership};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedContext {
    pub observation_id: String,
    pub source_id: String,
    pub episode_id: String,
    pub episode_units: BTreeSet<String>,
    pub day: String,
    pub place_id: Option<String>,
    pub person_ids: BTreeSet<String>,
    pub root_source_ids: BTreeSet<String>,
    pub copy_units: BTreeSet<String>,
    pub evidence_ids: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Association {
    pub animal_id: String,
    pub generation: String,
    pub membership_revision: String,
    pub person_id: Option<String>,
    pub place_id: Option<String>,
    pub days: BTreeSet<String>,
    pub episodes: BTreeSet<String>,
    pub root_source_ids: BTreeSet<String>,
    pub copy_units: BTreeSet<String>,
    pub evidence_ids: BTreeSet<String>,
    pub alternatives: Vec<String>,
}

pub fn associations(
    membership: &Membership,
    appearances: &[Appearance],
    contexts: &[ObservedContext],
) -> Result<Vec<Association>> {
    // A valid provisional membership can nominate weak household suggestions.
    // Acceptance is an empirical-quality attribute, not an evidence gate.
    super::identity::validate_revision(membership)?;
    let appearance: BTreeMap<_, _> = appearances
        .iter()
        .map(|a| (a.observation_id.as_str(), a))
        .collect();
    let mut result = BTreeMap::new();
    let mut components =
        BTreeMap::<(String, Option<String>, Option<String>), Vec<BTreeSet<String>>>::new();
    for group in &membership.groups {
        for c in contexts
            .iter()
            .filter(|c| group.members.contains(&c.observation_id))
        {
            let Some(a) = appearance.get(c.observation_id.as_str()) else {
                continue;
            };
            ensure!(
                c.source_id == a.source_id
                    && c.root_source_ids.contains(&c.source_id)
                    && !c.evidence_ids.is_empty()
                    && !c.episode_id.is_empty()
                    && !c.day.is_empty(),
                "Animal association lacks observed source provenance"
            );
            ensure!(
                !c.copy_units.is_empty() && c.episode_units.contains(&c.episode_id),
                "Animal association lacks canonical copy/episode provenance"
            );
            ensure!(
                a.generation == group.generation
                    && a.scene.status == SceneStatus::Physical
                    && !a.scene.mirror_or_uncertain_reflection
                    && !a.scene.evidence_ids.is_empty(),
                "Animal household evidence must be physical and generation compatible"
            );
            let people = std::iter::once(None).chain(c.person_ids.iter().cloned().map(Some));
            for person in people {
                let key = (group.id.clone(), person.clone(), c.place_id.clone());
                let mut roots: BTreeSet<_> = c
                    .copy_units
                    .iter()
                    .map(|s| format!("copy/{s}"))
                    .chain(c.root_source_ids.iter().map(|s| format!("source/{s}")))
                    .collect();
                roots.extend(c.episode_units.iter().map(|s| format!("episode/{s}")));
                let connected = components.entry(key.clone()).or_default();
                let mut i = 0;
                while i < connected.len() {
                    if !roots.is_disjoint(&connected[i]) {
                        roots.extend(connected.remove(i));
                        i = 0;
                    } else {
                        i += 1;
                    }
                }
                connected.push(roots);
                let row = result.entry(key).or_insert_with(|| Association {
                    animal_id: group.id.clone(),
                    generation: group.generation.clone(),
                    membership_revision: group.membership_revision.clone(),
                    person_id: person,
                    place_id: c.place_id.clone(),
                    days: BTreeSet::new(),
                    episodes: BTreeSet::new(),
                    root_source_ids: BTreeSet::new(),
                    copy_units: BTreeSet::new(),
                    evidence_ids: BTreeSet::new(),
                    alternatives: vec![
                        "household_pet".into(),
                        "neighbor_or_visitor_animal".into(),
                        "pet_sitting".into(),
                        "shared_residence".into(),
                    ],
                });
                row.days.insert(c.day.clone());
                row.episodes.extend(c.episode_units.iter().cloned());
                row.copy_units.extend(c.copy_units.iter().cloned());
                row.root_source_ids
                    .extend(c.root_source_ids.iter().cloned());
                row.root_source_ids
                    .extend(a.scene.root_source_ids.iter().cloned());
                row.evidence_ids.extend(c.evidence_ids.iter().cloned());
                row.evidence_ids
                    .extend(a.scene.evidence_ids.iter().cloned());
            }
        }
    }
    // A burst, repeated poster, or one visit cannot become a recurring household feature.
    Ok(result
        .into_iter()
        .filter(|(key, r)| {
            r.days.len() >= 2 && components.get(key).is_some_and(|groups| groups.len() >= 2)
        })
        .map(|(_, row)| row)
        .collect())
}

/// Days the same animal must be seen, at the owner's home or with the owner,
/// before it is guessed to be the owner's pet.
pub const PET_MIN_DAYS: usize = 3;
/// A pet guess needs more than one visit's worth of time between sightings.
pub const PET_MIN_SPAN_DAYS: i64 = 30;
/// "Probably" rather than "possibly": seen over at least this long.
pub const PET_LIKELY_SPAN_DAYS: i64 = 90;
/// Without any location or people to go by, only long recurrence suggests a pet.
pub const PET_RECURRENCE_DAYS: usize = 4;
pub const PET_RECURRENCE_SPAN_DAYS: i64 = 180;
/// Days with another person that make the animal theirs rather than the owner's.
pub const OTHER_PET_MIN_DAYS: usize = 2;

/// What the library shows about one animal (a named animal or a consistent
/// group of sightings). Counts are distinct capture days.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PetBasis {
    pub days: BTreeSet<String>,
    /// Days seen in a photo located at the owner's home of that period.
    pub home_days: BTreeSet<String>,
    /// Days seen in a located photo away from the owner's home of that
    /// period, nearby (across town) or far.
    pub away_days: BTreeSet<String>,
    /// The `away_days` beyond the home's local area: trips and visits, not
    /// walks in nearby parks.
    pub far_days: BTreeSet<String>,
    /// Days seen in a photo that also shows the owner.
    pub owner_days: BTreeSet<String>,
    /// Days seen in a photo with each other named person.
    pub people_days: BTreeMap<String, BTreeSet<String>>,
    /// Days seen at each recurring place beyond the home's local area.
    pub away_place_days: BTreeMap<String, BTreeSet<String>>,
    pub named_by_user: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PetGuess {
    /// The owner's own pet; `likely` when the pattern is long and settled.
    Owner { likely: bool },
    /// Mostly pictured with one other person, never at the owner's home:
    /// perhaps a family member's or friend's pet.
    OtherPerson { person_id: String },
    /// Seen over a long time, mostly at one place away from the owner's home
    /// (a relative's house, a holiday home, a regular walk).
    RecurringAway { place_id: String },
}

fn span_days(days: &BTreeSet<String>) -> i64 {
    let parse = |d: &String| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok();
    match (days.first().and_then(parse), days.last().and_then(parse)) {
        (Some(first), Some(last)) => (last - first).num_days(),
        _ => 0,
    }
}

impl PetBasis {
    pub fn span_days(&self) -> i64 {
        span_days(&self.days)
    }
    /// Most of its photo days are located, so "never at the owner's home"
    /// is known rather than assumed.
    pub fn mostly_located(&self) -> bool {
        (self.home_days.len() + self.away_days.len()) * 2 >= self.days.len()
    }
    pub fn years(&self) -> BTreeSet<&str> {
        self.days.iter().filter_map(|d| d.get(..4)).collect()
    }
}

/// A guess, never a fact: one sighting, a street or zoo animal photographed on
/// one outing, or an animal seen only on trips gives no guess.
pub fn guess_pet(basis: &PetBasis) -> Option<PetGuess> {
    let days = basis.days.len();
    if days < 2 {
        return None;
    }
    let span = basis.span_days();
    // Never at the owner's home and mostly with one other named person: their
    // pet, even when the owner is in those photos too (visiting a friend and
    // their dog). "Never at home" is known only when most of its photo days
    // are located; without locations, the owner must be in fewer of them
    // than that person. Ties go to no such guess.
    let located = basis.mostly_located();
    if basis.home_days.is_empty() {
        let mut people: Vec<_> = basis
            .people_days
            .iter()
            .filter(|(_, d)| d.len() >= OTHER_PET_MIN_DAYS && d.len() * 2 >= days)
            .collect();
        people.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
        if let Some((person, d)) = people.first()
            && people.get(1).is_none_or(|(_, e)| e.len() < d.len())
            && if located {
                basis.owner_days.len() <= d.len()
            } else {
                basis.owner_days.len() < d.len()
            }
        {
            return Some(PetGuess::OtherPerson {
                person_id: (*person).clone(),
            });
        }
    }
    let household: BTreeSet<_> = basis.home_days.union(&basis.owner_days).collect();
    // A user-named animal already matters to the owner: two household days do.
    let needed = if basis.named_by_user { 2 } else { PET_MIN_DAYS };
    if household.len() >= needed && (span >= PET_MIN_SPAN_DAYS || basis.named_by_user) {
        let likely = household.len() >= PET_MIN_DAYS && span >= PET_LIKELY_SPAN_DAYS;
        return Some(PetGuess::Owner { likely });
    }
    if days >= PET_RECURRENCE_DAYS && span >= PET_RECURRENCE_SPAN_DAYS {
        // Only days beyond the local area count as away here: a dog walked
        // in several nearby parks is still the owner's.
        let located = basis.home_days.len() + basis.away_days.len();
        if basis.far_days.len() * 2 > located {
            // Mostly away: at one recurring place, someone else's animal there.
            return basis
                .away_place_days
                .iter()
                .filter(|(_, d)| d.len() * 2 > basis.far_days.len() && d.len() >= PET_MIN_DAYS)
                .max_by(|a, b| a.1.len().cmp(&b.1.len()).then(b.0.cmp(a.0)))
                .map(|(place, _)| PetGuess::RecurringAway {
                    place_id: place.clone(),
                });
        }
        // Long recurrence in the owner's own photos, not mostly away from home.
        return Some(PetGuess::Owner { likely: false });
    }
    None
}

#[cfg(test)]
mod pet_tests {
    use super::*;

    fn days(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|d| (*d).into()).collect()
    }

    #[test]
    fn a_named_friends_dog_photographed_with_the_owner_is_the_friends() {
        let visits = days(&["2020-05-01", "2020-09-12", "2021-02-20"]);
        let basis = PetBasis {
            days: visits.clone(),
            away_days: visits.clone(),
            owner_days: visits.clone(),
            people_days: [("sam".to_string(), visits.clone())].into(),
            named_by_user: true,
            ..PetBasis::default()
        };
        assert_eq!(
            guess_pet(&basis),
            Some(PetGuess::OtherPerson {
                person_id: "sam".into()
            })
        );
        // Without locations nothing shows it is never at the owner's home:
        // the owner's own dog, photographed with a partner, stays the owner's.
        let unlocated = PetBasis {
            away_days: BTreeSet::new(),
            ..basis
        };
        assert!(matches!(
            guess_pet(&unlocated),
            Some(PetGuess::Owner { .. })
        ));
    }

    #[test]
    fn single_sightings_and_one_outing_never_become_pets() {
        let once = PetBasis {
            days: days(&["2020-05-01"]),
            home_days: days(&["2020-05-01"]),
            ..PetBasis::default()
        };
        assert_eq!(guess_pet(&once), None);
        let zoo = PetBasis {
            days: days(&["2020-05-01", "2020-05-02"]),
            away_days: days(&["2020-05-01", "2020-05-02"]),
            ..PetBasis::default()
        };
        assert_eq!(guess_pet(&zoo), None);
    }

    #[test]
    fn recurring_at_home_is_the_owners_pet_and_long_patterns_are_likely() {
        let pet = PetBasis {
            days: days(&["2021-01-03", "2021-06-10", "2022-02-01", "2022-03-01"]),
            home_days: days(&["2021-01-03", "2021-06-10", "2022-02-01"]),
            ..PetBasis::default()
        };
        assert_eq!(guess_pet(&pet), Some(PetGuess::Owner { likely: true }));
        let recent = PetBasis {
            days: days(&["2021-01-03", "2021-02-10", "2021-02-20"]),
            home_days: days(&["2021-01-03", "2021-02-10", "2021-02-20"]),
            ..PetBasis::default()
        };
        assert_eq!(guess_pet(&recent), Some(PetGuess::Owner { likely: false }));
    }

    #[test]
    fn another_persons_animal_and_a_regular_place_are_not_the_owners_pet() {
        let mut friend = PetBasis {
            days: days(&["2021-01-03", "2021-06-10", "2022-02-01"]),
            away_days: days(&["2021-01-03", "2021-06-10", "2022-02-01"]),
            ..PetBasis::default()
        };
        friend
            .people_days
            .insert("sam".into(), days(&["2021-01-03", "2021-06-10"]));
        assert_eq!(
            guess_pet(&friend),
            Some(PetGuess::OtherPerson {
                person_id: "sam".into()
            })
        );
        let far = days(&["2019-01-03", "2019-08-10", "2020-02-01", "2020-12-24"]);
        let mut visits = PetBasis {
            days: far.clone(),
            away_days: far.clone(),
            far_days: far,
            ..PetBasis::default()
        };
        visits.away_place_days.insert(
            "place-a".into(),
            days(&["2019-01-03", "2019-08-10", "2020-12-24"]),
        );
        assert_eq!(
            guess_pet(&visits),
            Some(PetGuess::RecurringAway {
                place_id: "place-a".into()
            })
        );
    }

    #[test]
    fn long_recurrence_without_location_is_a_weak_owner_guess() {
        let unlocated = PetBasis {
            days: days(&["2018-01-03", "2018-09-10", "2019-02-01", "2019-12-01"]),
            ..PetBasis::default()
        };
        assert_eq!(
            guess_pet(&unlocated),
            Some(PetGuess::Owner { likely: false })
        );
        let named = PetBasis {
            days: days(&["2021-01-03", "2021-01-10"]),
            owner_days: days(&["2021-01-03", "2021-01-10"]),
            named_by_user: true,
            ..PetBasis::default()
        };
        assert_eq!(guess_pet(&named), Some(PetGuess::Owner { likely: false }));
    }
}
