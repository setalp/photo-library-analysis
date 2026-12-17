//! Saved source evidence, independent of display names and runtime ledgers.
use super::*;
use crate::{
    connected, evidence, evidence_units, grounding::Grounded, model::Asset, scouting, store::Store,
};
use anyhow::Result;
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceIndex {
    pub schema_version: String,
    pub revision: String,
    pub entities: BTreeMap<String, DossierEntity>,
    pub evidence: BTreeMap<String, EvidenceRecord>,
    pub sources: BTreeMap<String, Asset>,
    pub providers: BTreeMap<String, ProviderState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<scope::DossierScope>,
    /// Person ID to every scanned photo holding one of their faces. Derived
    /// transport for library statistics; never saved or fingerprinted.
    #[serde(skip)]
    pub appearances: BTreeMap<String, BTreeSet<String>>,
}
pub fn capture_date(asset: &Asset) -> Option<DateValue> {
    if asset.date_conflict {
        return None;
    }
    let date = chrono::NaiveDate::parse_from_str(asset.capture_day.as_deref()?, "%Y-%m-%d").ok()?;
    Some(DateValue::Day {
        year: date.year(),
        month: date.month() as u8,
        day: date.day() as u8,
        calendar: "gregorian".into(),
        source_offset: None,
    })
}

/// Canonical copy closure also covers sources with no face/text evidence rows.
pub(crate) fn source_copy_units(
    store: &Store,
    sources: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>> {
    let mut parents = super::roots::Roots::default();
    let mut q = store.db.prepare("SELECT left_asset,right_asset FROM lineage WHERE confirmed=1 ORDER BY left_asset,right_asset")?;
    for pair in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (a, b) = pair?;
        // An excluded intermediate copy does not make its surviving copies
        // independent again; only the output is scoped to active sources.
        parents.join(&a, &b);
    }
    Ok(sources
        .iter()
        .map(|s| (s.clone(), parents.label(s)))
        .collect())
}
fn source_period(asset: &Asset) -> Period {
    let date = capture_date(asset);
    Period {
        start: date.clone(),
        end: date,
    }
}

impl EvidenceIndex {
    pub fn analytical_revision(&self) -> Result<String> {
        // One derivation asks for this about ten times, mostly over unchanged
        // inputs (providers are not part of it), and each answer canonicalizes
        // every library photo's metadata. A plain digest of the same inputs,
        // written straight to the hasher, finds the repeats; the canonical
        // fingerprint itself is unchanged.
        use sha2::{Digest, Sha256};
        use std::cell::RefCell;
        thread_local! {
            static LAST: RefCell<Option<(Vec<u8>, String)>> = const { RefCell::new(None) };
        }
        struct HashWriter(Sha256);
        impl std::io::Write for HashWriter {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.update(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let inputs = self.revision_inputs();
        let mut writer = HashWriter(Sha256::new());
        serde_json::to_writer(&mut writer, &(&inputs, &self.scope))?;
        let key = writer.0.finalize().to_vec();
        if let Some(saved) = LAST.with(|last| {
            last.borrow()
                .as_ref()
                .filter(|(saved, _)| *saved == key)
                .map(|(_, revision)| revision.clone())
        }) {
            return Ok(saved);
        }
        let basis = fingerprint(&inputs)?;
        drop(inputs);
        let revision = match &self.scope {
            Some(scope) => fingerprint(&(&basis, scope))?,
            None => basis,
        };
        LAST.with(|last| *last.borrow_mut() = Some((key, revision.clone())));
        Ok(revision)
    }
    /// What the analytical revision covers. Display labels, thumbnail choices
    /// and provider queue state are absent.
    #[allow(clippy::type_complexity)]
    fn revision_inputs(
        &self,
    ) -> (
        Vec<&String>,
        Vec<(&SubjectRef, &String, &Vec<Alias>, &BTreeSet<Dependency>)>,
        Vec<(
            &String,
            &Option<String>,
            &Option<String>,
            bool,
            &Option<[f64; 2]>,
            bool,
            &crate::model::Metadata,
        )>,
    ) {
        (
            self.evidence.keys().collect::<Vec<_>>(),
            self.entities
                .values()
                .map(|e| {
                    (
                        &e.subject,
                        &e.entity_revision,
                        &e.aliases,
                        &e.source_subject_links,
                    )
                })
                .collect::<Vec<_>>(),
            self.sources
                .values()
                .map(|a| {
                    (
                        &a.id,
                        &a.capture_day,
                        &a.capture_utc,
                        a.date_conflict,
                        &a.gps,
                        a.gps_conflict,
                        &a.metadata,
                    )
                })
                .collect::<Vec<_>>(),
        )
    }
    pub fn insert(&mut self, mut row: EvidenceRecord) -> Result<String> {
        row.id = row.content_id()?;
        row.validate()?;
        let id = row.id.clone();
        self.evidence.insert(id.clone(), row);
        Ok(id)
    }
}

pub(crate) fn row(
    asset: &Asset,
    feature: EvidenceFeature,
    version: &str,
    units: &evidence_units::EvidenceUnits,
    binding: BindingReliability,
) -> EvidenceRecord {
    EvidenceRecord {
        id: String::new(),
        feature,
        producer_version: version.into(),
        sources: vec![SourceRegion {
            source_id: asset.id.clone(),
            region_id: None,
            bbox: None,
            utf8_span: None,
        }],
        root_sources: BTreeSet::from([asset.id.clone()]),
        copy_units: BTreeSet::from([asset.id.clone()]),
        episode_units: BTreeSet::from([units
            .source_units
            .get(&asset.id)
            .map(|u| u.episode_id.clone())
            .unwrap_or_else(|| format!("source-episode-{}", asset.id))]),
        dependencies: BTreeSet::new(),
        binding,
        transcription: TranscriptionQuality::NotApplicable,
        observed: source_period(asset),
    }
}
pub(crate) fn coverage() -> BTreeMap<String, DomainCoverage> {
    [
        "relationships",
        "places",
        "work_education",
        "travel",
        "dates",
        "identity",
        "animals",
    ]
    .into_iter()
    .map(|domain| {
        (
            domain.into(),
            DomainCoverage {
                state: CoverageState::NotAssessed,
                reason: "Not assessed yet".into(),
                examined_sources: 0,
            },
        )
    })
    .collect()
}
pub(crate) fn documentary(
    index: &mut EvidenceIndex,
    source: &str,
    name: &str,
) -> Result<SubjectRef> {
    // Same spelling in unrelated sources is deliberately not an identity merge.
    let normalized = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let id = format!("document-person-{}", fingerprint(&(source, &normalized))?);
    let subject = SubjectRef {
        kind: SubjectKind::Person,
        id: id.clone(),
        generation: "document-entities-v1".into(),
        membership_revision: None,
    };
    index.entities.entry(id).or_insert(DossierEntity {
        subject: subject.clone(),
        entity_revision: fingerprint(&(source, &normalized))?,
        display_label: name.into(),
        aliases: vec![],
        origin: EntityOrigin::Documentary,
        owner: false,
        source_subject_links: BTreeSet::new(),
        thumbnail_source: None,
        distinct_days: 0,
        coverage: coverage(),
    });
    Ok(subject)
}

#[derive(Default)]
struct AppearanceParts {
    descriptions: BTreeSet<String>,
    clothing: BTreeSet<String>,
    actions: BTreeSet<String>,
    expressions: BTreeSet<String>,
    interactions: BTreeSet<(String, Option<SubjectRef>)>,
    faces: BTreeSet<String>,
}
fn visual_fragment(value: &str, limit: usize) -> Option<String> {
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    (!value.is_empty() && value.chars().count() <= limit && !value.chars().any(char::is_control))
        .then_some(value)
}
fn joined_visual(fragments: &BTreeSet<String>, limit: usize) -> String {
    let mut result = String::new();
    let mut length = 0;
    for fragment in fragments {
        let size = fragment.chars().count() + usize::from(!result.is_empty()) * 2;
        if length + size > limit {
            continue;
        }
        if !result.is_empty() {
            result.push_str("; ");
        }
        result.push_str(fragment);
        length += size;
    }
    result
}
fn visible_description(visible: &crate::grounding::Visible) -> Option<String> {
    let subject = visual_fragment(&visible.subject, 120).unwrap_or_default();
    let detail = visual_fragment(&visible.detail, 320).unwrap_or_default();
    match (subject.is_empty(), detail.is_empty()) {
        (true, true) => None,
        (true, false) => Some(detail),
        (false, true) => Some(subject),
        (false, false) => Some(format!("{subject}: {detail}")),
    }
}

/// Producer of "pictured together" rows read from reviewed face matches alone.
pub const FACE_COPRESENCE: &str = "face-copresence-v1";
/// More reviewed people than this in one unobserved photo is a group shot:
/// it says little about any one pair.
const FACE_COPRESENCE_MAX: usize = 4;

fn person_appearances(
    asset: &Asset,
    observation: &Grounded,
    members: &[&(SubjectRef, String)],
    units: &evidence_units::EvidenceUnits,
) -> Vec<EvidenceRecord> {
    let observation = &observation.observation;
    if observation.medium != "photograph" || observation.layout != "single_scene" {
        return vec![];
    }
    let faces: BTreeMap<_, _> = members
        .iter()
        .map(|member| (member.1.as_str(), &member.0))
        .collect();
    let mut people = BTreeMap::<SubjectRef, AppearanceParts>::new();
    for visible in observation.visible.iter().take(6) {
        let Some(face) = visible.face_id.as_deref() else {
            continue;
        };
        let Some(subject) = faces.get(face) else {
            continue;
        };
        if let Some(description) = visible_description(visible) {
            let parts = people.entry((*subject).clone()).or_default();
            parts.descriptions.insert(description);
            parts.faces.insert(face.into());
        }
    }
    for person in observation.person_observations.iter().flatten().take(3) {
        let Some(subject) = faces.get(person.face_id.as_str()) else {
            continue;
        };
        let parts = people.entry((*subject).clone()).or_default();
        parts.faces.insert(person.face_id.clone());
        for (value, into) in [
            (&person.clothing, &mut parts.clothing),
            (&person.action, &mut parts.actions),
            (&person.expression, &mut parts.expressions),
        ] {
            if let Some(value) = visual_fragment(value, 90) {
                into.insert(value);
            }
        }
        if let Some(interaction) = visual_fragment(&person.interaction, 90) {
            let other = match person.with_face_id.as_deref() {
                None => None,
                Some(face) => {
                    let Some(other) = faces.get(face).filter(|other| other.id != subject.id) else {
                        // An unresolved/depicted/self target cannot be silently
                        // replaced with another person present in the photograph.
                        continue;
                    };
                    parts.faces.insert(face.into());
                    Some((*other).clone())
                }
            };
            parts.interactions.insert((interaction, other));
        }
    }
    let count = faces
        .values()
        .map(|subject| subject.semantic_key())
        .collect::<BTreeSet<_>>()
        .len();
    // Unlinked narrative may describe another person in any language. Keep it
    // in the saved observation, never assign it to every face-bound actor.
    // Targeted scene observations independently describe image-wide surroundings.
    let scene = format!("Detected people with source-supported presence: {count}.");
    people
        .into_iter()
        .take(PERSON_APPEARANCE_ROW_LIMIT)
        .filter_map(|(subject, parts)| {
            let description =
                joined_visual(&parts.descriptions, PERSON_APPEARANCE_DESCRIPTION_LIMIT);
            let clothing = joined_visual(&parts.clothing, PERSON_APPEARANCE_DETAIL_LIMIT);
            let action = joined_visual(&parts.actions, PERSON_APPEARANCE_DETAIL_LIMIT);
            let expression = joined_visual(&parts.expressions, PERSON_APPEARANCE_DETAIL_LIMIT);
            let interaction = joined_visual(
                &parts
                    .interactions
                    .iter()
                    .map(|(text, _)| text.clone())
                    .collect(),
                PERSON_APPEARANCE_DETAIL_LIMIT,
            );
            if [&description, &clothing, &action, &expression, &interaction]
                .iter()
                .all(|s| s.is_empty())
            {
                return None;
            }
            let targets: BTreeSet<_> = parts
                .interactions
                .iter()
                .map(|(_, other)| other.clone())
                .collect();
            let with_subject = (targets.len() == 1)
                .then(|| targets.into_iter().next().flatten())
                .flatten();
            let mut record = row(
                asset,
                EvidenceFeature::PersonAppearance {
                    subject: subject.clone(),
                    description,
                    clothing,
                    action,
                    expression,
                    interaction,
                    with_subject: with_subject.clone(),
                    scene: scene.clone(),
                },
                PERSON_APPEARANCE_VERSION,
                units,
                BindingReliability::SourceBound,
            );
            record.sources = parts
                .faces
                .into_iter()
                .map(|face| SourceRegion {
                    source_id: asset.id.clone(),
                    region_id: Some(face),
                    bbox: None,
                    utf8_span: None,
                })
                .collect();
            for person in std::iter::once(&subject).chain(with_subject.iter()) {
                record.dependencies.insert(Dependency {
                    id: person.id.clone(),
                    revision: person
                        .membership_revision
                        .clone()
                        .unwrap_or_else(|| person.generation.clone()),
                    kind: DependencyKind::Entity,
                });
            }
            Some(record)
        })
        .collect()
}

/// Links the owner to each member of a recurring group of named people, one
/// row per member photo inside the group's years. The owner holds the camera,
/// so these people are rarely pictured with the owner; without this row a
/// colleague or classmate never reaches the relationship guess.
fn library_circles(
    index: &mut EvidenceIndex,
    reviewed: &BTreeSet<String>,
    units: &evidence_units::EvidenceUnits,
) -> Result<()> {
    let Some(owner) = index
        .entities
        .values()
        .find(|e| e.owner)
        .map(|e| e.subject.clone())
    else {
        return Ok(());
    };
    let named: BTreeSet<_> = reviewed
        .iter()
        .filter(|id| **id != owner.id)
        .cloned()
        .collect();
    let circles = super::circles::find(&index.appearances, &index.sources, &named);
    let circles = super::circles::with_owner(circles, &index.appearances, &owner.id);
    for circle in circles {
        for (member, photos) in &circle.photos {
            let Some(subject) = index.entities.get(member).map(|e| e.subject.clone()) else {
                continue;
            };
            for photo in photos {
                let Some(asset) = index.sources.get(photo).cloned() else {
                    continue;
                };
                index.insert(row(
                    &asset,
                    EvidenceFeature::Context {
                        feature: ContextFeature::LibraryCircle,
                        subjects: vec![owner.clone(), subject.clone()],
                        polarity: Polarity::Positive,
                    },
                    super::circles::VERSION,
                    units,
                    BindingReliability::SourceBound,
                ))?;
            }
        }
    }
    Ok(())
}

pub fn build(store: &Store) -> Result<EvidenceIndex> {
    let _snapshot = store.snapshot()?;
    let inventory = evidence::active_inventory(store)?;
    let units = evidence_units::build(&inventory);
    let sources: BTreeMap<_, _> = inventory
        .assets
        .iter()
        .map(|a| (a.id.clone(), a.clone()))
        .collect();
    let mut index = EvidenceIndex {
        schema_version: "dossier-evidence-index-v1".into(),
        revision: String::new(),
        entities: BTreeMap::new(),
        evidence: BTreeMap::new(),
        sources,
        providers: BTreeMap::new(),
        scope: None,
        appearances: BTreeMap::new(),
    };
    let generation = store
        .get("scout_version")?
        .unwrap_or_else(|| "native-unavailable".into());
    let mut by_source = BTreeMap::<String, Vec<(SubjectRef, String)>>::new();
    // The owner and the people the owner named at review.
    let mut reviewed = BTreeSet::<String>::new();
    for person in scouting::people(store)? {
        let faces: Vec<_> = person
            .faces
            .iter()
            .filter(|f| index.sources.contains_key(&f.asset))
            .collect();
        if faces.is_empty() {
            continue;
        }
        if person.owner
            || person
                .label
                .as_deref()
                .is_some_and(|l| !l.trim().is_empty())
        {
            reviewed.insert(person.id.clone());
        }
        let membership = fingerprint(&faces.iter().map(|f| &f.id).collect::<BTreeSet<_>>())?;
        let subject = SubjectRef {
            kind: SubjectKind::Person,
            id: person.id.clone(),
            generation: generation.clone(),
            membership_revision: Some(membership.clone()),
        };
        for face in &faces {
            by_source
                .entry(face.asset.clone())
                .or_default()
                .push((subject.clone(), face.id.clone()));
            index
                .appearances
                .entry(person.id.clone())
                .or_default()
                .insert(face.asset.clone());
        }
        let days = faces
            .iter()
            .filter_map(|f| index.sources[&f.asset].capture_day.as_ref())
            .collect::<BTreeSet<_>>()
            .len();
        index.entities.insert(
            person.id.clone(),
            DossierEntity {
                subject,
                entity_revision: membership,
                display_label: person
                    .label
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        format!(
                            "Person {}",
                            person
                                .id
                                .chars()
                                .rev()
                                .take(6)
                                .collect::<String>()
                                .chars()
                                .rev()
                                .collect::<String>()
                        )
                    }),
                aliases: vec![],
                origin: EntityOrigin::FaceCluster,
                owner: person.owner,
                source_subject_links: BTreeSet::new(),
                thumbnail_source: faces.first().map(|f| f.asset.clone()),
                distinct_days: days,
                coverage: coverage(),
            },
        );
    }
    let mut observations = crate::visual::records(store)?;
    observations.extend(super::discovery::records(store)?);
    // Publication policy is applied identically to initial and follow-up evidence.
    crate::publication::apply(&mut observations);
    for asset in &inventory.assets {
        for value in asset
            .metadata
            .values
            .iter()
            .filter(|v| matches!(v.field.as_str(), "description" | "caption"))
        {
            if let Some(literal) = value.value.as_str().filter(|s| !s.trim().is_empty()) {
                index.insert(row(
                    asset,
                    EvidenceFeature::SourceText {
                        literal: literal.into(),
                        source_kind: value.field.clone(),
                    },
                    "metadata-text-v1",
                    &units,
                    BindingReliability::SourceBound,
                ))?;
            }
        }
        let Some(observation) = observations
            .get(&asset.id)
            .and_then(|v| serde_json::from_value::<Grounded>(v.clone()).ok())
        else {
            // The owner holds the camera, so photos of the two of them are
            // rare and few of them are ever observed. A face match the owner
            // reviewed still shows who was there; without it a person in a
            // hundred photos never reaches the relationship guess.
            let together: BTreeSet<_> = by_source
                .get(&asset.id)
                .into_iter()
                .flatten()
                .filter(|(s, _)| reviewed.contains(&s.id))
                .map(|(s, _)| s.clone())
                .collect();
            if together.len() > 1 && together.len() <= FACE_COPRESENCE_MAX {
                index.insert(row(
                    asset,
                    EvidenceFeature::Context {
                        feature: ContextFeature::Copresence,
                        subjects: together.into_iter().collect(),
                        polarity: Polarity::Positive,
                    },
                    FACE_COPRESENCE,
                    &units,
                    BindingReliability::SourceBound,
                ))?;
            }
            continue;
        };
        let members: Vec<_> = by_source
            .get(&asset.id)
            .into_iter()
            .flatten()
            .filter(|(_, face)| observation.observation.supports_presence(face))
            .collect();
        let subjects: Vec<_> = members
            .iter()
            .map(|(s, _)| s.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for appearance in person_appearances(asset, &observation, &members, &units) {
            index.insert(appearance)?;
        }
        if subjects.len() > 1 {
            // Group membership is stored once, never materialized as a crowd clique.
            index.insert(row(
                asset,
                EvidenceFeature::Context {
                    feature: ContextFeature::Copresence,
                    subjects: subjects.clone(),
                    polarity: Polarity::Positive,
                },
                crate::grounding::VERSION,
                &units,
                BindingReliability::SourceBound,
            ))?;
        }
        let settings = crate::context_observation::signals(&observation);
        // Individual appearance and functional scene cues remain separate from
        // pair interactions; a school appearance does not imply student status.
        for (person, face) in &members {
            for feature in std::iter::once(ContextFeature::ScenePresence).chain(
                [
                    ("home", ContextFeature::DomesticScene),
                    ("work", ContextFeature::WorkplaceScene),
                    ("school", ContextFeature::EducationalScene),
                    ("college", ContextFeature::EducationalScene),
                ]
                .into_iter()
                .filter(|(setting, _)| settings.contains_key(*setting))
                .map(|(_, feature)| feature),
            ) {
                let mut evidence = row(
                    asset,
                    EvidenceFeature::Context {
                        feature,
                        subjects: vec![person.clone()],
                        polarity: Polarity::Positive,
                    },
                    crate::context_observation::VERSION,
                    &units,
                    BindingReliability::SourceBound,
                );
                evidence.sources[0].region_id = Some(face.clone());
                index.insert(evidence)?;
            }
        }
        for interaction in observation.observation.person_observations.iter().flatten() {
            let Some(other) = interaction.with_face_id.as_ref() else {
                continue;
            };
            if interaction.interaction.trim().is_empty() {
                continue;
            }
            let Some((left, _)) = members
                .iter()
                .find(|(_, face)| face == &interaction.face_id)
                .copied()
            else {
                continue;
            };
            let Some((right, _)) = members.iter().find(|(_, face)| face == other).copied() else {
                continue;
            };
            if left.id == right.id {
                continue;
            }
            let mut pair = vec![left.clone(), right.clone()];
            pair.sort();
            let mut features = vec![];
            if settings.contains_key("home") {
                features.push(ContextFeature::DomesticRoutine);
            }
            if settings.contains_key("work") {
                features.push(ContextFeature::ProfessionalInteraction);
            }
            if settings.contains_key("school") || settings.contains_key("college") {
                features.push(ContextFeature::EducationalInteraction);
            }
            if settings.contains_key("social") {
                features.push(ContextFeature::SocialInteraction);
            }
            if settings.contains_key("celebration") {
                features.push(ContextFeature::Celebration);
            }
            if units.source_units.get(&asset.id).is_some_and(|u| {
                units
                    .episodes
                    .iter()
                    .any(|e| e.id == u.episode_id && e.away_candidate)
            }) {
                features.push(ContextFeature::PairedTravel);
            }
            for feature in features {
                index.insert(row(
                    asset,
                    EvidenceFeature::Context {
                        feature,
                        subjects: pair.clone(),
                        polarity: Polarity::Positive,
                    },
                    crate::context_observation::VERSION,
                    &units,
                    BindingReliability::SourceBound,
                ))?;
            }
        }
    }
    library_circles(&mut index, &reviewed, &units)?;
    let mut ocr = crate::verification::records(store)?;
    ocr.retain(|s, _| index.sources.contains_key(s));
    for (source, record) in &ocr {
        for (i, text) in record["ocr"].as_array().into_iter().flatten().enumerate() {
            let Some(literal) = text["text"].as_str().filter(|s| !s.trim().is_empty()) else {
                continue;
            };
            let mut record = row(
                &index.sources[source],
                EvidenceFeature::SourceText {
                    literal: literal.into(),
                    source_kind: if scouting::text_only(text) {
                        "ocr_text_only"
                    } else {
                        "ocr"
                    }
                    .into(),
                },
                "saved-ocr-v1",
                &units,
                BindingReliability::SourceBound,
            );
            record.sources[0].region_id = Some(format!("T{}", i + 1));
            record.transcription = if policy::reliable_ocr(text) {
                TranscriptionQuality::SupportedOcr
            } else {
                TranscriptionQuality::UncertainOcr
            };
            record.sources[0].bbox = text
                .get("box")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            // Older OCR records may omit geometry. Invalid geometry is never adopted.
            record.sources[0].bbox = record.sources[0]
                .bbox
                .filter(|b| crate::animals::valid_box(b));
            index.insert(record)?;
        }
    }
    // The library's usual date order, worked out once for all facts.
    let date_order = super::domains::DateOrder::default();
    for fact in connected::document_facts(store, &ocr)? {
        let Some(asset) = index.sources.get(&fact.source).cloned() else {
            continue;
        };
        let field = super::domains::canonical_field(&fact.kind, &fact.label);
        let readings = &ocr[&fact.source]["ocr"];
        let reading = |id: &String| {
            let i = id
                .strip_prefix('T')?
                .parse::<usize>()
                .ok()?
                .checked_sub(1)?;
            readings.get(i)
        };
        let holder_uncertain = fact
            .subject_regions
            .iter()
            .any(|id| !reading(id).is_some_and(policy::reliable_ocr));
        let needs_review = holder_uncertain
            || fact
                .regions
                .iter()
                .chain(&fact.subject_regions)
                .filter_map(reading)
                .any(|r| {
                    scouting::text_only(r)
                        && (!policy::reliable_ocr(r) || policy::sensitive_field(&field))
                });
        let region = |id: &String| SourceRegion {
            source_id: fact.source.clone(),
            region_id: Some(id.clone()),
            bbox: None,
            utf8_span: None,
        };
        let transcription = if !needs_review
            && fact
                .confidence
                .is_some_and(|c| (policy::OCR_USABLE_CONFIDENCE..=1.).contains(&c))
        {
            TranscriptionQuality::SupportedOcr
        } else {
            TranscriptionQuality::UncertainOcr
        };
        if !fact.subject.trim().is_empty() {
            let holder = documentary(&mut index, &fact.source, &fact.subject)?;
            let mut record = row(
                &asset,
                EvidenceFeature::LiteralField {
                    field,
                    literal: fact.value.clone(),
                    normalized: None,
                    subject: holder.clone(),
                    document_role: "holder".into(),
                },
                &fact.method,
                &units,
                BindingReliability::SourceBound,
            );
            record.sources = fact
                .regions
                .iter()
                .chain(
                    fact.subject_regions
                        .iter()
                        .filter(|id| !fact.regions.contains(id)),
                )
                .map(region)
                .collect();
            record.transcription = transcription;
            if record.sources.is_empty() {
                record.sources.push(SourceRegion {
                    source_id: fact.source.clone(),
                    region_id: None,
                    bbox: None,
                    utf8_span: None,
                });
            }
            let evidence_id = index.insert(record)?;
            // The stated printed date is evidence, never borrowed from capture
            // metadata or silently used as employment/address validity.
            if !fact.document_date.trim().is_empty() {
                let mut date = row(
                    &asset,
                    EvidenceFeature::Date {
                        value: super::domains::parse_date_in(
                            &fact.document_date,
                            date_order.month_first(&index.sources, Some(&asset.id)),
                        ),
                        subject: Some(holder.clone()),
                        role: "document_date".into(),
                    },
                    &fact.method,
                    &units,
                    BindingReliability::SourceBound,
                );
                date.transcription = transcription;
                index.insert(date)?;
            }
            if !fact.subject_quote.trim().is_empty() && fact.subject_quote.contains(&fact.subject) {
                let mut name = row(
                    &asset,
                    EvidenceFeature::LiteralField {
                        field: "name".into(),
                        literal: fact.subject.clone(),
                        normalized: Some(super::domains::normalize_name(&fact.subject)),
                        subject: holder.clone(),
                        document_role: "holder".into(),
                    },
                    &fact.method,
                    &units,
                    BindingReliability::SourceBound,
                );
                if !fact.subject_regions.is_empty() {
                    name.sources = fact.subject_regions.iter().map(region).collect();
                }
                name.transcription = if fact.subject_regions.is_empty() {
                    transcription
                } else if holder_uncertain {
                    TranscriptionQuality::UncertainOcr
                } else {
                    TranscriptionQuality::SupportedOcr
                };
                index.insert(name)?;
            }
            if let Some(entity) = index.entities.get_mut(&holder.id) {
                entity.source_subject_links.insert(Dependency {
                    id: evidence_id.clone(),
                    revision: evidence_id.clone(),
                    kind: DependencyKind::Observed,
                });
            }
        }
        let explicit = fact
            .relationship
            .as_ref()
            .map(|r| (r.subject.clone(), r.object.clone(), r.role.as_str()));
        let literal_relation = match fact.label.to_lowercase().as_str() {
            "father" | "father's name" | "mother" | "mother's name" | "parent" => {
                Some((fact.value.clone(), fact.subject.clone(), "parent_of"))
            }
            "spouse" | "spouse's name" | "husband" | "wife" => {
                Some((fact.subject.clone(), fact.value.clone(), "spouse_of"))
            }
            _ => None,
        };
        if let Some((left, right, role)) = explicit.or(literal_relation) {
            if left.trim().is_empty() || right.trim().is_empty() {
                continue;
            }
            let (left, right, role) = if role == "child_of" {
                (right, left, "parent_of")
            } else {
                (left, right, role)
            };
            let predicate = match role {
                "parent_of" => Predicate::ParentOf,
                "partner_of" => Predicate::PartnerOf,
                "spouse_of" => Predicate::SpouseOf,
                "sibling_of" => Predicate::SiblingOf,
                "extended_family_of" => Predicate::RelativeOf,
                _ => continue,
            };
            let a = documentary(&mut index, &fact.source, &left)?;
            let b = documentary(&mut index, &fact.source, &right)?;
            if a.id != b.id {
                let mut statement = row(
                    &asset,
                    EvidenceFeature::Statement {
                        predicate,
                        subject: a,
                        object: Some(b),
                        polarity: Polarity::Positive,
                        literal: fact.quote.clone(),
                        speaker: None,
                    },
                    &fact.method,
                    &units,
                    BindingReliability::SourceBound,
                );
                statement.transcription = transcription;
                index.insert(statement)?;
            }
        }
    }
    // Copy closure is computed once for all sources. Confirmed transitive links
    // share a root; multiple features/episodes cannot inflate that support.
    let copy_units = source_copy_units(store, &index.sources.keys().cloned().collect())?;
    let rows = std::mem::take(&mut index.evidence);
    let mut remap = BTreeMap::new();
    for (old, mut record) in rows {
        record.copy_units = record
            .root_sources
            .iter()
            .map(|s| copy_units[s].clone())
            .collect();
        let id = index.insert(record)?;
        remap.insert(old, id);
    }
    for entity in index.entities.values_mut() {
        entity.source_subject_links = entity
            .source_subject_links
            .iter()
            .map(|d| {
                let mut d = d.clone();
                if let Some(id) = remap.get(&d.id) {
                    d.id = id.clone();
                    d.revision = id.clone();
                }
                d
            })
            .collect();
    }
    for (provider, version) in [
        ("source_evidence", "dossier-evidence-index-v1"),
        ("literal_documents", connected::extraction::VALIDATOR_V2),
    ] {
        index.providers.insert(
            provider.into(),
            ProviderState::Available {
                version: version.into(),
            },
        );
    }
    super::enrichment::apply_saved(store, &mut index)?;
    index.revision = index.analytical_revision()?;
    Ok(index)
}
