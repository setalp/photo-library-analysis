//! Reviewed identities are replayed before a new batch of face evidence is attached.
//! Immutable epochs preserve the order in which evidence and feedback became available.
use super::{Edit, Face, Person, active_edits, feedback_replay, rejections};
use crate::{evidence, face_clustering, model::digest, store::Store};
mod attachment;
use anyhow::{Result, ensure};
use attachment::{Decision, MatchPolicy, MatchReferences, attach};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "atlas-reviewed-identity-2";
const HISTORY_KEY: &str = "identity_v2_history";

#[derive(Clone, Serialize, Deserialize)]
struct Epoch {
    feedback_through: i64,
    basis: String,
    decisions: Vec<Decision>,
    #[serde(default, skip_serializing_if = "MatchPolicy::is_legacy")]
    matching_policy: MatchPolicy,
}
#[derive(Clone, Serialize, Deserialize)]
struct History {
    version: String,
    average: f64,
    strongest: f64,
    base: Vec<Vec<String>>,
    faces: BTreeMap<String, String>,
    epochs: Vec<Epoch>,
}
fn signature(f: &Face) -> Result<String> {
    // Face IDs contain an ordinal, so detect changed geometry/embedding under a saved ID.
    Ok(digest(&serde_json::to_vec(
        &json!({"asset":f.asset,"index":f.index,"box":f.box_normalized,"embedding":f.embedding}),
    )?))
}
fn person(faces: Vec<Face>) -> Person {
    Person::new(format!("P{}", &faces[0].id[1..]), faces, VERSION)
}

fn edits_through(actions: &[Edit], through: i64) -> &[Edit] {
    // Active edits are already in feedback sequence order.
    &actions[..actions.partition_point(|edit| edit.0 <= through)]
}

/// Replay only the feedback that preceded this epoch. Later undo removes its target
/// from `active_edits`; later splits/rejections are applied at their recorded point.
fn apply_actions(
    persons: &mut Vec<Person>,
    actions: &[Edit],
    after: i64,
    through: i64,
    reviewed_faces: &mut BTreeSet<String>,
) -> Result<()> {
    let prefix = edits_through(actions, through);
    for (index, edit) in prefix.iter().enumerate().filter(|(_, edit)| edit.0 > after) {
        // A later explicit split/rejection must not prevent the earlier grouping
        // from existing at the point where that split addressed it.
        feedback_replay::apply(persons, edit, &rejections(&prefix[..=index])?)?;
        let (_, action, body) = edit;
        let target = match action.as_str() {
            "name" | "owner" => body["person"].as_str(),
            "merge" | "merge_many" | "review_person" => body["keep"].as_str(),
            _ => None,
        };
        if let Some(group) = target.and_then(|id| persons.iter().find(|p| p.id == id))
            && (group.label.is_some() || group.owner)
        {
            // A named or owner group is a reference only as it existed at the
            // participant edit. Automatic additions are not new exemplars.
            reviewed_faces.extend(group.faces.iter().map(|face| face.id.clone()));
        }
    }
    feedback_replay::separate_conflicts(persons, &rejections(prefix)?);
    Ok(())
}

fn epoch_basis(
    persons: &[Person],
    hidden: &BTreeSet<String>,
    quarantined: &BTreeSet<String>,
    rejected: &[Edit],
    excluded: &BTreeSet<String>,
    references: Option<&MatchReferences>,
) -> Result<String> {
    let groups:Vec<_>=persons.iter().map(|p|json!({"person":p.id,"faces":p.faces.iter().map(|f|&f.id).collect::<BTreeSet<_>>()})).collect();
    let reject_rows: Vec<_> = rejected.iter().filter(|(_, a, _)| a == "reject").collect();
    let mut body = json!({"version":VERSION,"groups":groups,"hidden":hidden,"quarantined":quarantined,"rejections":reject_rows,"excluded":excluded});
    if let Some(references) = references {
        body["reviewed_attachment"] = json!({
            "faces":references.reviewed_faces,
            "identified":persons.iter().filter(|p|p.label.is_some()||p.owner).map(|p|&p.id).collect::<BTreeSet<_>>()
        });
    }
    Ok(digest(&serde_json::to_vec(&body)?))
}

fn replay_decisions(
    persons: &mut Vec<Person>,
    decisions: &[Decision],
    index: &BTreeMap<String, Face>,
    quarantined: &mut BTreeSet<String>,
) -> Result<()> {
    for d in decisions {
        let face = index[&d.face].clone();
        if d.outcome == "attached" {
            let target = persons
                .iter_mut()
                .find(|p| p.id == d.person)
                .ok_or_else(|| anyhow::anyhow!("Recorded identity target no longer exists"))?;
            target.faces.push(face);
        } else {
            ensure!(
                ["new_identity", "ambiguous", "hidden_ambiguity"].contains(&d.outcome.as_str()),
                "Unknown saved identity outcome"
            );
            let p = person(vec![face]);
            ensure!(p.id == d.person, "Saved identity decision changed");
            persons.push(p);
            if d.outcome == "hidden_ambiguity" {
                quarantined.insert(d.face.clone());
            }
        }
    }
    Ok(())
}

pub(super) fn people(store: &Store, faces: Vec<Face>, persist: bool) -> Result<Vec<Person>> {
    let index: BTreeMap<_, _> = faces.iter().map(|f| (f.id.clone(), f.clone())).collect();
    let excluded = evidence::excluded(store)?;
    let actions = active_edits(store)?;
    let latest: i64 = store
        .db
        .query_row("SELECT COALESCE(max(seq),0) FROM feedback", [], |r| {
            r.get(0)
        })?;
    let saved = store.get(HISTORY_KEY)?;
    let mut history = if let Some(saved) = &saved {
        serde_json::from_str::<History>(saved)?
    } else {
        ensure!(
            latest == 0,
            "Reviewed identity history is missing; feedback cannot be replayed against a new base"
        );
        let eligible = faces
            .iter()
            .filter(|f| !excluded.contains(&f.asset))
            .cloned()
            .collect();
        let mut groups = face_clustering::initial(eligible);
        groups.extend(
            faces
                .iter()
                .filter(|f| excluded.contains(&f.asset))
                .map(|f| vec![f.clone()]),
        );
        History {
            version: VERSION.into(),
            average: face_clustering::AVERAGE,
            strongest: face_clustering::STRONG,
            base: groups
                .iter()
                .map(|g| g.iter().map(|f| f.id.clone()).collect())
                .collect(),
            faces: faces
                .iter()
                .map(|f| Ok((f.id.clone(), signature(f)?)))
                .collect::<Result<_>>()?,
            epochs: vec![],
        }
    };
    ensure!(
        history.version == VERSION
            && history.average == face_clustering::AVERAGE
            && history.strongest == face_clustering::STRONG,
        "Frozen identity policy changed"
    );
    let mut represented = BTreeSet::new();
    for group in &history.base {
        ensure!(!group.is_empty(), "Empty saved identity group");
        for id in group {
            ensure!(
                represented.insert(id.clone()),
                "Face appears more than once in identity history"
            );
        }
    }
    for epoch in &history.epochs {
        for decision in &epoch.decisions {
            ensure!(
                represented.insert(decision.face.clone()),
                "Face appears more than once in identity history"
            );
        }
    }
    ensure!(
        represented == history.faces.keys().cloned().collect(),
        "Identity history does not account for its recorded faces"
    );
    for (id, sig) in &history.faces {
        ensure!(
            index
                .get(id)
                .is_some_and(|f| signature(f).as_ref().is_ok_and(|s| s == sig)),
            "Previously recorded face evidence changed or disappeared"
        );
    }
    let mut persons: Vec<_> = history
        .base
        .iter()
        .map(|ids| person(ids.iter().map(|id| index[id].clone()).collect()))
        .collect();
    let mut through = 0;
    let mut quarantined = BTreeSet::new();
    let mut reviewed_faces = BTreeSet::new();
    for epoch in &history.epochs {
        ensure!(
            epoch.feedback_through >= through && epoch.feedback_through <= latest,
            "Invalid identity feedback epoch"
        );
        apply_actions(
            &mut persons,
            &actions,
            through,
            epoch.feedback_through,
            &mut reviewed_faces,
        )?;
        through = epoch.feedback_through;
        let prefix = edits_through(&actions, through);
        let hidden = feedback_replay::hidden_faces(prefix)?;
        let rejected = rejections(prefix)?;
        let references =
            MatchReferences::for_policy(epoch.matching_policy, &persons, &reviewed_faces);
        if epoch.basis
            == epoch_basis(
                &persons,
                &hidden,
                &quarantined,
                prefix,
                &excluded,
                references.as_ref(),
            )?
        {
            replay_decisions(&mut persons, &epoch.decisions, &index, &mut quarantined)?;
        } else {
            // An explicit undo/exclusion can change the interpretation, while the
            // originally recorded attachment remains available in history.
            for d in &epoch.decisions {
                attach(
                    &mut persons,
                    index[&d.face].clone(),
                    &hidden,
                    &mut quarantined,
                    &excluded,
                    &rejected,
                    references.as_ref(),
                );
            }
        }
    }
    apply_actions(&mut persons, &actions, through, latest, &mut reviewed_faces)?;
    let hidden = feedback_replay::hidden_faces(&actions)?;
    let rejected = rejections(&actions)?;
    let pending: Vec<_> = faces
        .into_iter()
        .filter(|f| !history.faces.contains_key(&f.id))
        .collect();
    if !pending.is_empty() {
        let matching_policy = if reviewed_faces.is_empty() {
            MatchPolicy::Legacy
        } else {
            MatchPolicy::ReviewedReferences
        };
        let references = MatchReferences::for_policy(matching_policy, &persons, &reviewed_faces);
        let basis = epoch_basis(
            &persons,
            &hidden,
            &quarantined,
            &actions,
            &excluded,
            references.as_ref(),
        )?;
        let mut decisions = Vec::new();
        for face in pending {
            history.faces.insert(face.id.clone(), signature(&face)?);
            decisions.push(attach(
                &mut persons,
                face,
                &hidden,
                &mut quarantined,
                &excluded,
                &rejected,
                references.as_ref(),
            ));
        }
        history.epochs.push(Epoch {
            feedback_through: latest,
            basis,
            decisions,
            matching_policy,
        });
    }
    if persist {
        let body = serde_json::to_string(&history)?;
        if saved.as_deref() != Some(&body) {
            store.write(|tx| tx.set(HISTORY_KEY, &body))?;
        }
        if store.get("identity_clustering_policy")?.is_none() {
            store.write(|tx| {
                tx.set(
                "identity_clustering_policy",
                &json!({"version":VERSION,"average":history.average,"strong":history.strongest})
                    .to_string(),
            )
            })?;
        }
    }
    feedback_replay::separate_conflicts(&mut persons, &rejected);
    persons.retain(|p| {
        !p.faces
            .iter()
            .any(|f| hidden.contains(&f.id) || quarantined.contains(&f.id))
    });
    feedback_replay::describe_people(&mut persons, &rejected);
    persons.sort_by(|a, b| {
        b.owner
            .cmp(&a.owner)
            .then(b.distinct_assets.cmp(&a.distinct_assets))
            .then(a.id.cmp(&b.id))
    });
    Ok(persons)
}
