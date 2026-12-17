use super::{Edit, Face, Person, Rejection, conflicts};
use crate::face_clustering;
use anyhow::Result;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn hidden_faces(actions: &[Edit]) -> Result<BTreeSet<String>> {
    // Dismissals bind to face IDs so undoing an earlier merge or split cannot
    // bring back a dismissed person under a different ID.
    Ok(actions
        .iter()
        .filter(|(_, action, _)| action == "hide")
        .map(|(_, _, body)| serde_json::from_value::<Vec<String>>(body["faces"].clone()))
        .collect::<serde_json::Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect())
}

/// Facts about the subjects actually resolved at the time of each edit.
/// A selective Undo can change their group handles.
#[derive(Default)]
pub(super) struct Replay {
    pub reviewed_faces: BTreeSet<String>,
    pub partition_by_face: BTreeMap<String, i64>,
    pub separated: Vec<Rejection>,
}

pub(super) fn apply(
    persons: &mut Vec<Person>,
    (seq, action, body): &Edit,
    rejected: &[Rejection],
    replay: &mut Replay,
) -> Result<Option<String>> {
    match action.as_str() {
        "hide" | "boundary" => {
            // Selectively undoing an earlier split may put the two halves
            // back together. The later hide applies only to its original half.
            let hidden = serde_json::from_value::<BTreeSet<String>>(body["partition"].clone())?;
            let mut separate = Vec::new();
            for p in persons.iter_mut() {
                if !p.faces.iter().any(|f| hidden.contains(&f.id)) {
                    continue;
                }
                if p.faces.iter().all(|f| hidden.contains(&f.id)) {
                    anyhow::ensure!(
                        action != "hide"
                            || body["only_unnamed"] != true
                            || (!p.owner && p.label.is_none()),
                        "This would hide a restored identity. Restore the hidden group first."
                    );
                    continue;
                }
                anyhow::ensure!(
                    !p.owner && p.label.is_none(),
                    "Undo would hide part of a named person"
                );
                let (cut, remaining): (Vec<_>, Vec<_>) = std::mem::take(&mut p.faces)
                    .into_iter()
                    .partition(|f| hidden.contains(&f.id));
                if action == "hide" {
                    replay
                        .partition_by_face
                        .extend(cut.iter().map(|f| (f.id.clone(), *seq)));
                }
                p.faces = remaining;
                separate.push(Person::new(
                    format!("PH{seq}-{}", cut[0].id),
                    cut,
                    "participant-split",
                ));
            }
            persons.extend(separate);
        }
        "decision" => {
            return super::review::apply_decision(
                persons,
                *seq,
                serde_json::from_value(body.clone())?,
                replay,
            );
        }
        "auto_group" => {
            let merges: Vec<face_clustering::Merge> =
                serde_json::from_value(body["merges"].clone())?;
            for merge in merges {
                // Replay only when every group still matches the saved decision.
                if !merge.members.iter().all(|member| {
                    persons.iter().any(|p| {
                        p.id == member.person &&
                        // An earlier Undo can restore a protected secondary
                        // identity that this refinement must no longer absorb.
                        (p.id == merge.keep || (!p.owner && p.label.is_none())) && {
                            let mut ids: Vec<_> = p.faces.iter().map(|f| &f.id).collect();
                            ids.sort();
                            ids.into_iter().eq(&member.faces)
                        }
                    })
                }) {
                    continue;
                }
                for member in merge.members.iter().filter(|m| m.person != merge.keep) {
                    let index = persons.iter().position(|p| p.id == member.person).unwrap();
                    let keep = persons.iter().find(|p| p.id == merge.keep).unwrap();
                    if conflicts(&keep.faces, &persons[index].faces, rejected) {
                        continue;
                    }
                    let removed = persons.remove(index);
                    let keep = persons.iter_mut().find(|p| p.id == merge.keep).unwrap();
                    keep.faces.extend(removed.faces);
                    if !keep.basis.starts_with("participant") {
                        keep.basis = super::identity::VERSION.into();
                    }
                }
            }
        }
        "name" => {
            if let Some(p) = persons
                .iter_mut()
                .find(|p| Some(p.id.as_str()) == body["person"].as_str())
            {
                p.label = body["label"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
        }
        "owner" => {
            for p in persons.iter_mut() {
                p.owner = Some(p.id.as_str()) == body["person"].as_str();
            }
        }
        "merge" | "merge_many" | "review_person" => {
            let keep_id = body["keep"].as_str().unwrap_or("");
            let removes: Vec<_> = if action == "merge" {
                body["remove"].as_str().into_iter().collect()
            } else {
                body["remove"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect()
            };
            for remove in removes {
                let Some(index) = persons.iter().position(|p| p.id == remove) else {
                    continue;
                };
                let Some(keep) = persons.iter().find(|p| p.id == keep_id) else {
                    break;
                };
                if keep_id == remove || conflicts(&keep.faces, &persons[index].faces, rejected) {
                    continue;
                }
                let removed = persons.remove(index);
                let keep = persons.iter_mut().find(|p| p.id == keep_id).unwrap();
                keep.faces.extend(removed.faces);
                keep.owner |= removed.owner;
                keep.basis = "participant-merge".into();
            }
            if let Some(label) = body["label"].as_str()
                && let Some(keep) = persons.iter_mut().find(|p| p.id == keep_id)
            {
                keep.label = (!label.trim().is_empty()).then(|| label.trim().to_owned());
            }
            if action == "review_person"
                && let Some(owner) = body["owner"].as_bool()
            {
                if owner && persons.iter().any(|p| p.id == keep_id) {
                    for p in persons.iter_mut() {
                        p.owner = p.id == keep_id;
                    }
                } else if let Some(keep) = persons.iter_mut().find(|p| p.id == keep_id) {
                    keep.owner = false;
                }
            }
        }
        "split" => {
            let face_id = body["face"].as_str().unwrap_or("");
            if let Some((person, index)) = persons
                .iter_mut()
                .filter(|p| p.faces.len() > 1)
                .find_map(|p| {
                    let index = p.faces.iter().position(|f| f.id == face_id)?;
                    Some((p, index))
                })
            {
                let face = person.faces.remove(index);
                // Legacy rows only stored the removed face. Capture its actual
                // siblings here, before subsequent merges and attachments.
                replay.separated.push(Rejection {
                    left: person.faces.iter().map(|f| f.id.clone()).collect(),
                    right: BTreeSet::from([face.id.clone()]),
                });
                persons.push(Person::new(
                    format!("PS{seq}"),
                    vec![face],
                    "participant-split",
                ));
            }
        }
        _ => {}
    }
    let target = match action.as_str() {
        "name" | "owner" => body["person"].as_str(),
        "merge" | "merge_many" | "review_person" => body["keep"].as_str(),
        _ => None,
    };
    Ok(target.map(str::to_owned))
}

pub(super) fn separate_conflicts(
    persons: &mut Vec<Person>,
    rejected: &[Rejection],
    seq: Option<i64>,
) -> Result<()> {
    // Undoing a split still leaves later rejections in effect. An earlier
    // label on the reunited group does not identify either half safely.
    let mut separated = Vec::new();
    for mut person in std::mem::take(persons) {
        let mut parts: Vec<Vec<Face>> = Vec::new();
        for face in std::mem::take(&mut person.faces) {
            if let Some(part) = parts
                .iter_mut()
                .find(|part| !conflicts(part, std::slice::from_ref(&face), rejected))
            {
                part.push(face);
            } else {
                parts.push(vec![face]);
            }
        }
        anyhow::ensure!(
            parts.len() <= 1 || seq.is_none() || (!person.owner && person.label.is_none()),
            "Undo would divide a named person. Undo the later dismissal first."
        );
        let mut parts = parts.into_iter();
        if let Some(first) = parts.next() {
            person.faces = first;
            separated.push(person);
            separated.extend(parts.map(|faces| {
                Person::new(
                    match seq {
                        Some(seq) => format!("PR{seq}-{}", &faces[0].id[1..]),
                        None => format!("PR{}", &faces[0].id[1..]),
                    },
                    faces,
                    "participant-rejection",
                )
            }));
        }
    }
    *persons = separated;
    Ok(())
}

pub(super) fn describe_people(persons: &mut [Person], rejected: &[Rejection]) {
    let by_face: std::collections::BTreeMap<_, _> = persons
        .iter()
        .enumerate()
        .flat_map(|(i, p)| p.faces.iter().map(move |f| (&f.id, i)))
        .collect();
    let mut edges = vec![BTreeSet::new(); persons.len()];
    for r in rejected {
        let left: BTreeSet<_> = r.left.iter().filter_map(|f| by_face.get(f)).collect();
        let right: BTreeSet<_> = r.right.iter().filter_map(|f| by_face.get(f)).collect();
        for &a in left {
            for &&b in &right {
                edges[a].insert(persons[b].id.clone());
                edges[b].insert(persons[a].id.clone());
            }
        }
    }
    for (p, links) in persons.iter_mut().zip(edges) {
        p.different_from = links.into_iter().collect();
        p.distinct_assets = p
            .faces
            .iter()
            .map(|f| &f.asset)
            .collect::<BTreeSet<_>>()
            .len();
    }
}
