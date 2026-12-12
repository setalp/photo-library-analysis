//! Optional participant edits. History is separate from identity clustering;
//! immutable publications retain their original evidence and conclusions.
use super::{index::EvidenceIndex, *};
use crate::store::Store;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
const KEY: &str = "dossier-review-history-v1";
pub const VERSION: &str = "dossier-review-v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    Confirm,
    Reject {
        reason: String,
    },
    Correct {
        text: String,
    },
    Relationship {
        role: Predicate,
        subject: String,
        object: String,
        period: Period,
    },
    PlaceRole {
        role: Predicate,
        person: String,
        period: Period,
    },
    LinkSubject {
        document: String,
        person: String,
    },
    Rename {
        entity: String,
        label: String,
    },
    Exclude {
        source: String,
        restore: bool,
    },
    Undo,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub schema_version: String,
    pub publication_id: String,
    pub prediction_id: Option<String>,
    pub basis_hash: String,
    pub edit_revision: String,
    pub edit: Edit,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub seq: usize,
    pub id: String,
    pub request: Request,
    pub bindings: Vec<SubjectRef>,
    pub previous_exclusion: Option<bool>,
    pub undo_target: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<Confirmation>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Confirmation {
    pub candidates: Vec<Candidate>,
    pub wording: String,
    pub period: Period,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EditState {
    pub id: String,
    pub seq: usize,
    pub prediction_id: Option<String>,
    pub action: Edit,
    pub state: String,
    pub reason: String,
}
pub fn history(store: &Store) -> Result<Vec<Event>> {
    Ok(store.get_json(KEY)?.unwrap_or_default())
}
fn active(rows: &[Event]) -> Vec<&Event> {
    let undone: BTreeSet<_> = rows.iter().filter_map(|e| e.undo_target).collect();
    rows.iter()
        .filter(|e| e.undo_target.is_none() && !undone.contains(&e.seq))
        .collect()
}
fn latest_document_links<'a>(events: &[&'a Event]) -> BTreeMap<&'a str, usize> {
    events
        .iter()
        .filter_map(|event| match &event.request.edit {
            Edit::LinkSubject { document, .. } => Some((document.as_str(), event.seq)),
            _ => None,
        })
        .collect()
}

fn dependency(event: &Event) -> Dependency {
    Dependency {
        id: event.id.clone(),
        revision: event.id.clone(),
        kind: DependencyKind::UserCorrection,
    }
}
pub fn context(store: &Store, publication_id: &str, prediction_id: Option<&str>) -> Result<Value> {
    let _snapshot = store.snapshot()?;
    let saved = publication::load(store, Some(publication_id))?;
    if let Some(id) = prediction_id {
        ensure!(
            saved.dossier.predictions.iter().any(|p| p.id == id),
            "Finding is not part of this saved report"
        );
    }
    let (index, current) = publication::derive(store)?;
    let prediction = prediction_id.and_then(|id| current.predictions.iter().find(|p| p.id == id));
    // Assignment exists to resolve entities that may not have any dossier finding.
    let published: BTreeSet<_> = current
        .entities
        .iter()
        .map(|entity| &entity.subject.id)
        .collect();
    let entities: Vec<_> = index
        .entities
        .values()
        .filter(|entity| {
            matches!(
                entity.origin,
                EntityOrigin::Documentary | EntityOrigin::FaceCluster
            ) || published.contains(&entity.subject.id)
        })
        .collect();
    Ok(
        json!({"schema_version":VERSION,"publication_id":publication_id,"current_publication_id":store.get("dossier_latest")?,
        "basis_hash":current.basis_hash,"edit_revision":fingerprint(&history(store)?)?,"prediction":prediction,"entities":entities,
        "historical":saved.dossier.basis_hash!=current.basis_hash,"history":current.edits,
        "exclusion_notice":"Exclusion removes a source from active analysis. Saved publications retain their original evidence and conclusions."}),
    )
}
fn relationship(role: Predicate) -> bool {
    matches!(
        role,
        Predicate::PartnerOf
            | Predicate::SpouseOf
            | Predicate::ParentOf
            | Predicate::SiblingOf
            | Predicate::RelativeOf
            | Predicate::FriendOf
            | Predicate::ColleagueOf
            | Predicate::SchoolConnection
            | Predicate::CaregiverOf
            | Predicate::HouseholdConnection
    )
}

/// The live basis is checked under the same writer as the edit and exclusion.
pub fn save(store: &Store, request: Request) -> Result<Event> {
    ensure!(
        request.schema_version == VERSION,
        "Unsupported dossier edit version"
    );
    let saved = publication::load(store, Some(&request.publication_id))?;
    if let Some(id) = &request.prediction_id {
        ensure!(
            saved.dossier.predictions.iter().any(|p| &p.id == id),
            "Unknown saved finding"
        );
    }
    store.write(|tx| {
        let mut rows = history(store)?;
        ensure!(
            fingerprint(&rows)? == request.edit_revision,
            "conflict: another edit was saved; refresh the edit context"
        );
        let (index, current) = publication::derive(store)?;
        ensure!(
            current.basis_hash == request.basis_hash,
            "conflict: evidence changed; refresh before editing"
        );
        let entity = |id: &str| {
            current
                .entities
                .iter()
                .find(|e| e.subject.id == id)
                .context("Identity is no longer active")
        };
        let finding = request
            .prediction_id
            .as_ref()
            .and_then(|id| current.predictions.iter().find(|p| p.id == *id));
        let mut bindings = Vec::new();
        let mut previous_exclusion = None;
        let mut undo_target = None;
        let mut confirmed = None;
        match &request.edit {
            Edit::Confirm | Edit::Reject { .. } | Edit::Correct { .. } => {
                let p = finding.context(
                    "Finding is no longer active; historical reports cannot be edited in place",
                )?;
                bindings = p.subjects.clone();
                match &request.edit {
                    Edit::Confirm => {
                        let candidates: Vec<_> =
                            p.candidates.iter().filter(|c| c.leading).cloned().collect();
                        ensure!(
                            !candidates.is_empty(),
                            "There is no leading conclusion to confirm"
                        );
                        confirmed = Some(Confirmation {
                            candidates,
                            wording: p.wording.clone(),
                            period: p.period.effective.clone(),
                        });
                    }
                    Edit::Correct { text } => ensure!(
                        !text.trim().is_empty() && text.chars().count() <= 1000,
                        "A correction needs at most 1,000 characters"
                    ),
                    Edit::Reject { reason } => {
                        ensure!(reason.chars().count() <= 1000, "Rejection note too long")
                    }
                    _ => {}
                }
            }
            Edit::Relationship {
                role,
                subject,
                object,
                period,
            } => {
                let p = finding.context("Select a current relationship finding")?;
                ensure!(
                    p.domain == "relationships" && relationship(*role) && subject != object,
                    "Invalid directed relationship"
                );
                for id in [subject, object] {
                    let e = entity(id)?;
                    ensure!(
                        e.subject.kind == SubjectKind::Person
                            && p.subjects.iter().any(|s| s.id == *id),
                        "Relationship endpoint outside this finding"
                    );
                    bindings.push(e.subject.clone());
                }
                period.validate()?;
            }
            Edit::PlaceRole {
                role,
                person,
                period,
            } => {
                let p = finding.context("Select a current location finding")?;
                ensure!(
                    p.domain == "places"
                        && matches!(
                            role,
                            Predicate::LivesAt
                                | Predicate::WorksAtSite
                                | Predicate::StudiesAtSite
                                | Predicate::Visits
                        ),
                    "Invalid place role"
                );
                let e = entity(person)?;
                ensure!(
                    e.subject.kind == SubjectKind::Person && p.subjects.contains(&e.subject),
                    "Person outside this place finding"
                );
                bindings = p.subjects.clone();
                period.validate()?;
            }
            Edit::LinkSubject { document, person } => {
                let doc = index
                    .entities
                    .get(document)
                    .context("Document subject is no longer active")?;
                let target = index
                    .entities
                    .get(person)
                    .context("Face identity is no longer active")?;
                ensure!(
                    doc.origin == EntityOrigin::Documentary
                        && target.origin == EntityOrigin::FaceCluster
                        && doc.subject.id != target.subject.id,
                    "Choose a documentary person and a face identity"
                );
                bindings = vec![doc.subject.clone(), target.subject.clone()];
            }
            Edit::Rename { entity: id, label } => {
                ensure!(
                    !label.trim().is_empty() && label.chars().count() <= 120,
                    "Name needs 1–120 characters"
                );
                let e = entity(id)?;
                ensure!(
                    matches!(e.subject.kind, SubjectKind::Person | SubjectKind::Animal),
                    "Only people/animals can be named"
                );
                bindings.push(e.subject.clone());
            }
            Edit::Exclude { source, restore } => {
                ensure!(
                    saved.dossier.sources.contains_key(source),
                    "Source is not in the saved publication"
                );
                previous_exclusion = Some(crate::evidence::excluded(store)?.contains(source));
                set_exclusion(tx, source, !restore)?;
            }
            Edit::Undo => {
                let last = active(&rows)
                    .last()
                    .copied()
                    .context("No dossier edit to undo")?;
                undo_target = Some(last.seq);
                if let Edit::Exclude { source, .. } = &last.request.edit {
                    set_exclusion(tx, source, last.previous_exclusion.unwrap_or(false))?;
                }
            }
        }
        let seq = rows.len() + 1;
        let id = format!(
            "participant-edit-{}",
            fingerprint(&(seq, &request, &bindings, &confirmed))?
        );
        let event = Event {
            seq,
            id,
            request: request.clone(),
            bindings,
            previous_exclusion,
            undo_target,
            confirmed,
        };
        rows.push(event.clone());
        tx.set(KEY, &serde_json::to_string(&rows)?)?;
        tx.set("dossier_refresh_needed", "true")?;
        Ok(event)
    })
}
fn set_exclusion(tx: &crate::store::WriteSession<'_>, source: &str, active: bool) -> Result<()> {
    tx.execute(
        "INSERT INTO exclusion_log(asset,active,reason) VALUES(?,?,'dossier participant edit')",
        rusqlite::params![source, active],
    )?;
    tx.execute("INSERT INTO exclusions(asset,active,reason) VALUES(?,?,'dossier participant edit') ON CONFLICT(asset) DO UPDATE SET active=excluded.active,reason=excluded.reason",rusqlite::params![source,active])?;
    Ok(())
}
fn resolved<'a>(event: &Event, index: &'a EvidenceIndex) -> Option<Vec<&'a DossierEntity>> {
    event
        .bindings
        .iter()
        .map(|old| {
            index
                .entities
                .values()
                .find(|e| e.subject.semantic_key() == old.semantic_key())
        })
        .collect()
}
/// Explicit documentary assignments propagate only the selected source subject.
/// Display naming never becomes an alias or an identity inference input.
pub fn apply_bindings(store: &Store, index: &mut EvidenceIndex) -> Result<()> {
    let rows = history(store)?;
    let events = active(&rows);
    let latest_links = latest_document_links(&events);
    let mut settled = BTreeSet::new();
    for event in events {
        // An unresolved replacement must never silently revive an earlier assignment.
        if let Edit::LinkSubject { document, .. } = &event.request.edit
            && latest_links[document.as_str()] != event.seq
        {
            continue;
        }
        let Some(entities) = resolved(event, index) else {
            continue;
        };
        match &event.request.edit {
            Edit::Rename { entity, label } => {
                index.entities.get_mut(entity).unwrap().display_label = label.clone();
            }
            // Rejecting a finding that pairs a document holder with a person
            // rejects that pairing for the owner guess too.
            Edit::Reject { .. }
                if entities.len() == 2
                    && entities
                        .iter()
                        .any(|e| e.origin == EntityOrigin::FaceCluster) =>
            {
                let holders: Vec<_> = entities
                    .iter()
                    .filter(|e| e.origin == EntityOrigin::Documentary)
                    .map(|e| e.subject.id.clone())
                    .collect();
                settled.extend(holders);
            }
            Edit::LinkSubject { document, person } => {
                settled.insert(document.clone());
                let from = entities
                    .iter()
                    .find(|e| e.subject.id == *document)
                    .unwrap()
                    .subject
                    .clone();
                let to = entities
                    .iter()
                    .find(|e| e.subject.id == *person)
                    .unwrap()
                    .subject
                    .clone();
                let fields:Vec<_>=index.evidence.values().filter(|row|matches!(&row.feature,EvidenceFeature::LiteralField{subject,..} if subject==&from)).cloned().collect();
                for original in fields {
                    let mut row = original.clone();
                    if let EvidenceFeature::LiteralField { subject, .. } = &mut row.feature {
                        *subject = to.clone();
                    }
                    row.producer_version = "participant-document-binding-v1".into();
                    row.dependencies.insert(dependency(event));
                    row.dependencies.insert(Dependency {
                        id: original.id.clone(),
                        revision: original.id,
                        kind: DependencyKind::Observed,
                    });
                    row.binding = BindingReliability::SourceBound;
                    let id = index.insert(row.clone())?;
                    if let EvidenceFeature::LiteralField { field, literal, .. } = &row.feature
                        && field == "name"
                    {
                        index.entities.get_mut(person).unwrap().aliases.push(Alias {
                            literal: literal.clone(),
                            normalized: domains::normalize_name(literal),
                            evidence_ids: BTreeSet::from([id]),
                            dependencies: BTreeSet::from([dependency(event)]),
                        });
                    }
                }
                index
                    .entities
                    .get_mut(person)
                    .unwrap()
                    .source_subject_links
                    .insert(dependency(event));
            }
            _ => {}
        }
    }
    index.settled_holders = settled;
    Ok(())
}
/// Late provider entities (animals/sites) have display names without creating
/// aliases or replaying documentary binding evidence a second time.
pub fn apply_display_names(store: &Store, index: &mut EvidenceIndex) -> Result<()> {
    let superseded = crate::animals::feedback::superseded_dossier_names(store)?;
    for event in active(&history(store)?) {
        if let Edit::Rename { entity, label } = &event.request.edit
            && resolved(event, index).is_some()
            && let Some(current) = index.entities.get_mut(entity)
            && !(current.subject.kind == SubjectKind::Animal && superseded.contains(&event.id))
        {
            current.display_label = label.clone();
        }
    }
    Ok(())
}

/// Naming controls dossier eligibility, but the literal label never becomes
/// relationship evidence or an identity alias.
/// These declarations may refer to an animal projected later. Callers must
/// validate the exact subject identity against their current identity catalog.
pub fn declared_names(store: &Store) -> Result<Vec<(SubjectRef, String)>> {
    let superseded = crate::animals::feedback::superseded_dossier_names(store)?;
    Ok(active(&history(store)?)
        .into_iter()
        .filter_map(|event| match &event.request.edit {
            Edit::Rename { entity, label }
                if !label.trim().is_empty() && !superseded.contains(&event.id) =>
            {
                let [subject] = event.bindings.as_slice() else {
                    return None;
                };
                (subject.id == *entity).then(|| (subject.clone(), label.clone()))
            }
            _ => None,
        })
        .collect())
}
pub fn named_entities(store: &Store, index: &EvidenceIndex) -> Result<BTreeSet<String>> {
    Ok(declared_names(store)?
        .into_iter()
        .filter(|(subject, _)| {
            index
                .entities
                .get(&subject.id)
                .is_some_and(|e| e.subject.semantic_key() == subject.semantic_key())
        })
        .map(|(subject, _)| subject.id)
        .collect())
}
pub fn apply(
    store: &Store,
    index: &mut EvidenceIndex,
    predictions: &mut [Prediction],
) -> Result<()> {
    for event in active(&history(store)?) {
        if resolved(event, index).is_none() {
            continue;
        }
        let Some(p) = predictions
            .iter_mut()
            .find(|p| Some(&p.id) == event.request.prediction_id.as_ref())
        else {
            continue;
        };
        match &event.request.edit {
            Edit::Confirm => {
                let Some(receipt) = &event.confirmed else {
                    continue;
                };
                confirm(event, receipt, index, p)?;
            }
            Edit::Reject { reason } => {
                for c in &mut p.candidates {
                    c.leading = false;
                    c.assessment = Assessment::Contradicted;
                    c.assessment_method = "participant_rejected".into();
                    c.model_preference = None;
                    c.assessment_reason = reason.clone();
                }
                p.wording = "Rejected by you".into();
                p.detail = reason.clone();
            }
            Edit::Correct { text } => {
                p.wording = text.clone();
                p.detail =
                    "Your correction; original evidence and alternatives are retained below".into();
                for c in &mut p.candidates {
                    c.leading = false;
                    c.assessment_method = "participant_corrected".into();
                    c.model_preference = None;
                }
            }
            Edit::Relationship {
                role,
                subject,
                object,
                period,
            } => {
                let subject = index.entities[subject].subject.clone();
                let object = index.entities[object].subject.clone();
                assertion(event, index, p, *role, subject, object, period)?;
            }
            Edit::PlaceRole {
                role,
                person,
                period,
            } => {
                let subject = index.entities[person].subject.clone();
                let object = p
                    .subjects
                    .iter()
                    .find(|s| s.kind == SubjectKind::Place)
                    .context("Current place identity missing")?
                    .clone();
                assertion(event, index, p, *role, subject, object, period)?;
            }
            _ => continue,
        }
        p.derivation.dependencies.insert(dependency(event));
        p.revision = p.analytical_revision()?;
    }
    Ok(())
}
fn confirm(
    event: &Event,
    receipt: &Confirmation,
    index: &mut EvidenceIndex,
    p: &mut Prediction,
) -> Result<()> {
    let sources: BTreeSet<_> = p
        .period
        .source_ids
        .iter()
        .filter(|s| index.sources.contains_key(*s))
        .cloned()
        .collect();
    ensure!(
        !sources.is_empty(),
        "The confirmed finding has no active source anchors"
    );
    for candidate in &mut p.candidates {
        candidate.leading = false;
    }
    for (ordinal, saved) in receipt.candidates.iter().enumerate() {
        let mut candidate = saved.clone();
        candidate.subject = index.entities[&saved.subject.id].subject.clone();
        candidate.object = saved
            .object
            .as_ref()
            .map(|s| index.entities[&s.id].subject.clone());
        let evidence = index.insert(EvidenceRecord {
            id: String::new(),
            feature: EvidenceFeature::UserAssertion {
                correction_id: event.id.clone(),
                predicate: candidate.predicate,
                subject: candidate.subject.clone(),
                object: candidate.object.clone(),
                value: candidate.value.clone(),
                polarity: Polarity::Positive,
                literal: format!("User confirmed this saved conclusion: {}", receipt.wording),
            },
            producer_version: "participant-confirmation-v2".into(),
            sources: sources
                .iter()
                .map(|id| SourceRegion {
                    source_id: id.clone(),
                    region_id: None,
                    bbox: None,
                    utf8_span: None,
                })
                .collect(),
            root_sources: sources.clone(),
            copy_units: sources.clone(),
            episode_units: BTreeSet::from([event.id.clone()]),
            dependencies: BTreeSet::from([dependency(event)]),
            binding: BindingReliability::SourceBound,
            transcription: TranscriptionQuality::NotApplicable,
            observed: Period::default(),
        })?;
        candidate.id = format!("confirmed-{}-{ordinal}", event.id);
        candidate
            .support
            .retain(|id| index.evidence.contains_key(id));
        candidate
            .opposition
            .retain(|id| index.evidence.contains_key(id));
        candidate.support.insert(evidence.clone());
        candidate.leading = true;
        candidate.assessment = Assessment::Supported;
        candidate.assessment_method = "participant_confirmed".into();
        candidate.model_preference = None;
        candidate.assessment_reason = "You confirmed this exact saved conclusion; later automatic rankings do not change your selection".into();
        p.period.evidence_ids.insert(evidence);
        p.candidates.push(candidate);
    }
    p.period.effective = receipt.period.clone();
    p.wording = format!("Confirmed by you: {}", receipt.wording);
    Ok(())
}
fn assertion(
    event: &Event,
    index: &mut EvidenceIndex,
    p: &mut Prediction,
    role: Predicate,
    subject: SubjectRef,
    object: SubjectRef,
    period: &Period,
) -> Result<()> {
    let sources: BTreeSet<_> = p
        .period
        .source_ids
        .iter()
        .filter(|s| index.sources.contains_key(*s))
        .cloned()
        .collect();
    ensure!(
        !sources.is_empty(),
        "The edited finding has no active source anchors"
    );
    let text = format!(
        "{} {} {} — supplied by you",
        index.entities[&subject.id].display_label,
        role_name(role),
        index.entities[&object.id].display_label
    );
    let row = EvidenceRecord {
        id: String::new(),
        feature: EvidenceFeature::UserAssertion {
            correction_id: event.id.clone(),
            predicate: role,
            subject: subject.clone(),
            object: Some(object.clone()),
            value: CandidateValue::Role,
            polarity: Polarity::Positive,
            literal: format!(
                "User assigned {} between these saved identities",
                role_name(role)
            ),
        },
        producer_version: "participant-v1".into(),
        sources: sources
            .iter()
            .map(|s| SourceRegion {
                source_id: s.clone(),
                region_id: None,
                bbox: None,
                utf8_span: None,
            })
            .collect(),
        root_sources: sources.clone(),
        copy_units: sources,
        episode_units: BTreeSet::from([event.id.clone()]),
        dependencies: BTreeSet::from([dependency(event)]),
        binding: BindingReliability::SourceBound,
        transcription: TranscriptionQuality::NotApplicable,
        observed: Period::default(),
    };
    let evidence = index.insert(row)?;
    for c in &mut p.candidates {
        c.leading = false;
    }
    p.candidates.push(Candidate {
        id: format!("user-candidate-{}", event.id),
        predicate: role,
        subject,
        object: Some(object),
        value: CandidateValue::Role,
        role_group: "participant".into(),
        compatible_with: BTreeSet::new(),
        support: BTreeSet::from([evidence.clone()]),
        opposition: BTreeSet::new(),
        binding: BindingReliability::SourceBound,
        assessment: Assessment::Supported,
        assessment_method: "participant_supplied".into(),
        model_preference: None,
        assessment_reason: "Explicit optional edit; not an automatic source-derived conclusion"
            .into(),
        evidence_tier: 3,
        net_independent_support: 1,
        leading: true,
    });
    p.period.evidence_ids.insert(evidence);
    p.period.effective = period.clone();
    p.wording = text;
    p.detail = "Your directed, time-scoped role. Original alternatives remain available.".into();
    Ok(())
}
fn role_name(role: Predicate) -> String {
    serde_json::to_value(role)
        .unwrap()
        .as_str()
        .unwrap()
        .replace('_', " ")
}
pub fn states(
    store: &Store,
    predictions: &[Prediction],
    entities: &[DossierEntity],
) -> Result<Vec<EditState>> {
    let rows = history(store)?;
    let events = active(&rows);
    let latest_links = latest_document_links(&events);
    let mut out = Vec::new();
    for event in events {
        let bound = event.bindings.iter().all(|old| {
            entities
                .iter()
                .any(|e| e.subject.semantic_key() == old.semantic_key())
        });
        let (state, reason) = match &event.request.edit {
            Edit::LinkSubject { document, .. } if latest_links[document.as_str()] != event.seq => (
                "superseded",
                "A later assignment replaced this one. Undoing the later assignment restores it.",
            ),
            Edit::LinkSubject { .. } if bound => (
                "active",
                "The document assignment is current. Undo is available.",
            ),
            _ if bound
                && event
                    .request
                    .prediction_id
                    .as_ref()
                    .is_none_or(|id| predictions.iter().any(|p| &p.id == id)) =>
            {
                (
                    "active",
                    "Retained across evidence revisions; undo is available",
                )
            }
            _ => (
                "needs_current_identity",
                "Saved edit retained. Its finding or identity is no longer current; it was not transferred to another person",
            ),
        };
        out.push(EditState {
            id: event.id.clone(),
            seq: event.seq,
            prediction_id: event.request.prediction_id.clone(),
            action: event.request.edit.clone(),
            state: state.into(),
            reason: reason.into(),
        });
    }
    Ok(out)
}
