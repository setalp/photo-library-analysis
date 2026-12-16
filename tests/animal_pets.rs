//! Fictional library patterns for "possible pet" guesses. Names, places and
//! dates are invented.
use library_atlas::{
    animals::{SceneStatus, Species, SpeciesCandidate},
    model::{Asset, Metadata},
    prediction::{
        animal_domain::{self, AnimalCard, IdentityState, Occurrence},
        index::EvidenceIndex,
        scope::DossierScope,
        *,
    },
};
use std::collections::{BTreeMap, BTreeSet};

fn subject(id: &str, kind: SubjectKind) -> SubjectRef {
    SubjectRef {
        kind,
        id: id.into(),
        generation: "fixture-generation".into(),
        membership_revision: None,
    }
}

fn entity(id: &str, kind: SubjectKind, label: &str, owner: bool) -> DossierEntity {
    DossierEntity {
        subject: subject(id, kind),
        entity_revision: "fixture".into(),
        display_label: label.into(),
        aliases: vec![],
        origin: EntityOrigin::FaceCluster,
        owner,
        source_subject_links: BTreeSet::new(),
        thumbnail_source: None,
        distinct_days: 1,
        coverage: BTreeMap::new(),
    }
}

struct Library {
    index: EvidenceIndex,
    cards: Vec<AnimalCard>,
}

impl Library {
    fn new() -> Self {
        let mut index = EvidenceIndex {
            scope: None,
            appearances: Default::default(),
            schema_version: "dossier-evidence-index-v1".into(),
            revision: String::new(),
            entities: BTreeMap::new(),
            evidence: BTreeMap::new(),
            sources: BTreeMap::new(),
            providers: BTreeMap::new(),
        };
        for (id, label, owner) in [("alex", "Alex Morgan", true), ("sam", "Sam Morgan", false)] {
            index
                .entities
                .insert(id.into(), entity(id, SubjectKind::Person, label, owner));
        }
        index.scope = Some(DossierScope {
            version: "fixture".into(),
            owner: Some(subject("alex", SubjectKind::Person)),
            named_subject_ids: ["alex", "sam", "rex", "tom", "stray"]
                .map(String::from)
                .into(),
            status: "fixture".into(),
            owner_source_ids: BTreeSet::new(),
            owner_document_source_ids: BTreeSet::new(),
            relevant_source_ids: BTreeSet::new(),
        });
        Self {
            index,
            cards: vec![],
        }
    }

    /// One sighting per (day, people in the same photo).
    fn animal(&mut self, id: &str, species: Species, sightings: &[(&str, &[&str])]) {
        let mut occurrences = vec![];
        for (n, (day, people)) in sightings.iter().enumerate() {
            let source = format!("{id}-photo-{n}");
            self.index.sources.insert(
                source.clone(),
                Asset {
                    id: source.clone(),
                    kind: "still".into(),
                    copies: vec![],
                    metadata: Metadata::default(),
                    capture_day: Some((*day).into()),
                    capture_utc: None,
                    date_conflict: false,
                    gps: None,
                    gps_conflict: false,
                    origin: "fictional".into(),
                },
            );
            for person in *people {
                self.index
                    .appearances
                    .entry((*person).into())
                    .or_default()
                    .insert(source.clone());
            }
            occurrences.push(Occurrence {
                observation_id: format!("{id}-sighting-{n}"),
                source_id: source,
                scene_status: SceneStatus::Unknown,
                bbox: [0.1, 0.1, 0.5, 0.5],
                thumbnail: String::new(),
                detector_generation: "fixture-detector".into(),
                scene_evidence_ids: BTreeSet::new(),
                participant_link: false,
                embedding_available: None,
            });
        }
        let mut entity = entity(id, SubjectKind::Animal, id, false);
        entity.origin = EntityOrigin::AnimalCluster;
        self.index.entities.insert(id.into(), entity);
        self.cards.push(AnimalCard {
            subject: subject(id, SubjectKind::Animal),
            display_label: id.into(),
            species_candidates: vec![SpeciesCandidate {
                species,
                score: 0.9,
            }],
            identity_state: IdentityState::Experimental,
            empirical_validation: DomainCoverage {
                state: CoverageState::Unavailable,
                reason: "fixture".into(),
                examined_sources: sightings.len(),
            },
            occurrences,
            first_day: None,
            last_day: None,
            uncertain_associations: vec![],
            predecessor_revisions: BTreeSet::new(),
            associated_people: BTreeSet::new(),
            associated_places: BTreeSet::new(),
        });
    }

    /// The owner's home photographed on Saturday evenings through 2022.
    fn weekly_home_photos(&mut self, home: [f64; 2]) {
        let first = chrono::NaiveDate::from_ymd_opt(2022, 1, 1).unwrap();
        for week in 0..52 {
            let day = (first + chrono::Duration::weeks(week))
                .format("%Y-%m-%d")
                .to_string();
            let id = format!("home-photo-{week}");
            self.index.sources.insert(
                id.clone(),
                Asset {
                    id,
                    kind: "still".into(),
                    copies: vec![],
                    metadata: Metadata::default(),
                    capture_utc: Some(format!("{day}T19:00:00Z")),
                    capture_day: Some(day),
                    date_conflict: false,
                    gps: Some(home),
                    gps_conflict: false,
                    origin: "fictional".into(),
                },
            );
        }
    }

    fn rows(&mut self) -> BTreeMap<String, (String, String)> {
        animal_domain::possible_pets(&mut self.index, &self.cards, &BTreeSet::new())
            .unwrap()
            .into_iter()
            .map(|p| {
                p.validate(&self.index.evidence).unwrap();
                assert_eq!(p.domain, "animals");
                assert!(p.candidates.iter().all(|c| c.leading));
                (p.subjects[0].id.clone(), (p.wording, p.detail))
            })
            .collect()
    }
}

#[test]
fn several_pets_another_persons_dog_and_a_one_off_animal() {
    let mut library = Library::new();
    // Rex: with Alex across two years.
    library.animal(
        "rex",
        Species::Dog,
        &[
            ("2021-03-01", &["alex"]),
            ("2021-09-12", &["alex"]),
            ("2022-04-02", &[]),
            ("2022-08-20", &["alex"]),
        ],
    );
    // A cat with Alex over a few months: a second pet.
    library.animal(
        "tom",
        Species::Cat,
        &[
            ("2023-01-05", &["alex"]),
            ("2023-02-10", &["alex"]),
            ("2023-02-20", &["alex"]),
        ],
    );
    // Sam's dog, always pictured with Sam.
    library.animal(
        "sams-dog",
        Species::Dog,
        &[
            ("2020-06-01", &["sam"]),
            ("2020-12-25", &["sam"]),
            ("2021-06-01", &[]),
        ],
    );
    // A street cat photographed once.
    library.animal("stray", Species::Cat, &[("2022-05-05", &[])]);
    library
        .index
        .scope
        .as_mut()
        .unwrap()
        .named_subject_ids
        .insert("sams-dog".into());
    let rows = library.rows();
    assert_eq!(rows["rex"].0, "Probably your pet");
    assert!(rows["rex"].1.contains("photos with you on 3 days"));
    assert!(rows["rex"].1.contains("not confirmed"));
    assert_eq!(rows["tom"].0, "Possibly your pet");
    assert_eq!(rows["sams-dog"].0, "Possibly Sam Morgan's pet");
    // No photo is located, so where the dog lives is unknown.
    assert!(
        rows["sams-dog"]
            .1
            .contains("Mostly photographed with Sam Morgan, on 2 days"),
        "{}",
        rows["sams-dog"].1
    );
    assert!(!rows["sams-dog"].1.contains("home"));
    assert!(!rows.contains_key("stray"));
}

#[test]
fn unnamed_animals_outside_the_dossier_and_ownerless_libraries_get_no_row() {
    let mut library = Library::new();
    library.animal(
        "unlisted",
        Species::Dog,
        &[
            ("2021-03-01", &["alex"]),
            ("2021-09-12", &["alex"]),
            ("2022-08-20", &["alex"]),
        ],
    );
    assert!(library.rows().is_empty());
    library.index.scope = None;
    library.cards[0].subject.id = "rex".into();
    assert!(library.rows().is_empty());
}

#[test]
fn long_recurrence_alone_is_only_a_rough_guess() {
    let mut library = Library::new();
    library.animal(
        "rex",
        Species::Dog,
        &[
            ("2018-01-03", &[]),
            ("2018-09-10", &[]),
            ("2019-02-01", &[]),
            ("2019-12-01", &[]),
        ],
    );
    let rows = library.rows();
    assert_eq!(rows["rex"].0, "Possibly your pet");
    assert!(rows["rex"].1.contains("rough guess"));
}

#[test]
fn a_friends_dog_across_town_is_not_the_owners() {
    // Fictional Springfield: Alex's home photographed on Saturday evenings
    // through 2022; Sam's dog photographed with Alex and Sam at Sam's house,
    // five kilometres away, on three days.
    let (home, friend) = ([10.0, 20.0], [10.045, 20.0]);
    let mut library = Library::new();
    library.weekly_home_photos(home);
    library.animal(
        "rex",
        Species::Dog,
        &[
            ("2022-03-05", &["alex", "sam"]),
            ("2022-06-04", &["alex", "sam"]),
            ("2022-10-08", &["alex", "sam"]),
        ],
    );
    for n in 0..3 {
        let source = library
            .index
            .sources
            .get_mut(&format!("rex-photo-{n}"))
            .unwrap();
        source.gps = Some(friend);
    }
    let rows = library.rows();
    assert_eq!(rows["rex"].0, "Possibly Sam Morgan's pet", "{rows:?}");
    assert!(rows["rex"].1.contains("never at your home"), "{rows:?}");
}

#[test]
fn the_owners_dog_walked_in_nearby_parks_keeps_its_guess() {
    // Fictional Springfield: Alex's dog photographed twice at home and
    // otherwise on walks in three parks two to five kilometres away.
    let home = [10.0, 20.0];
    let parks = [[10.02, 20.0], [10.0, 20.03], [10.045, 20.0]];
    let mut library = Library::new();
    library.weekly_home_photos(home);
    let sightings: [(&str, &[&str]); 8] = [
        ("2022-02-05", &[]),
        ("2022-03-05", &[]),
        ("2022-04-09", &[]),
        ("2022-05-07", &[]),
        ("2022-08-06", &[]),
        ("2022-09-10", &[]),
        ("2022-10-08", &[]),
        ("2022-12-03", &[]),
    ];
    library.animal("rex", Species::Dog, &sightings);
    for n in 0..sightings.len() {
        let source = library
            .index
            .sources
            .get_mut(&format!("rex-photo-{n}"))
            .unwrap();
        source.gps = Some(if n < 2 { home } else { parks[n % parks.len()] });
    }
    let rows = library.rows();
    assert_eq!(rows["rex"].0, "Possibly your pet", "{rows:?}");
    assert!(rows["rex"].1.contains("At your home on 2 days"), "{rows:?}");
}

#[test]
fn a_dog_seen_only_near_home_is_not_said_to_have_no_location() {
    // Fictional Springfield: a dog photographed only at one park three
    // kilometres from Alex's home, with nobody, over most of a year.
    let (home, park) = ([10.0, 20.0], [10.027, 20.0]);
    let mut library = Library::new();
    library.weekly_home_photos(home);
    let sightings: [(&str, &[&str]); 5] = [
        ("2022-02-05", &[]),
        ("2022-04-09", &[]),
        ("2022-06-04", &[]),
        ("2022-09-10", &[]),
        ("2022-12-03", &[]),
    ];
    library.animal("rex", Species::Dog, &sightings);
    for n in 0..sightings.len() {
        let source = library
            .index
            .sources
            .get_mut(&format!("rex-photo-{n}"))
            .unwrap();
        source.gps = Some(park);
    }
    let rows = library.rows();
    assert_eq!(rows["rex"].0, "Possibly your pet", "{rows:?}");
    assert!(!rows["rex"].1.contains("no location"), "{rows:?}");
    assert!(
        rows["rex"].1.contains("near your home but not at it"),
        "{rows:?}"
    );
}
