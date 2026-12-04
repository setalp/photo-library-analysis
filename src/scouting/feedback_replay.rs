use super::{Edit, Face, Person, Rejection, conflicts};
use crate::face_clustering;
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeSet;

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

pub(super) fn apply(
    persons: &mut Vec<Person>,
    (seq, action, body): &Edit,
    rejected: &[Rejection],
) -> Result<()> {
    match action.as_str() {
        "auto_group" => {
            let merges: Vec<face_clustering::Merge> =
                serde_json::from_value(body["merges"].clone())?;
            for merge in merges {
                // Replay only when every group still matches the saved decision.
                if !merge.members.iter().all(|member| {
                    persons.iter().any(|p| {
                        p.id == member.person && {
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
                p.label = body["label"].as_str().map(str::to_owned);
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
                persons.push(Person::new(
                    format!("PS{seq}"),
                    vec![face],
                    "participant-split",
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn separate_conflicts(persons: &mut Vec<Person>, rejected: &[Rejection]) {
    // Undoing a split still leaves later rejections in effect. Keep the
    // original label and owner on the first group, with stable IDs for the rest.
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
        let mut parts = parts.into_iter();
        if let Some(first) = parts.next() {
            person.faces = first;
            separated.push(person);
            separated.extend(parts.map(|faces| {
                Person::new(
                    format!("PR{}", &faces[0].id[1..]),
                    faces,
                    "participant-rejection",
                )
            }));
        }
    }
    *persons = separated;
}

pub(super) fn describe_people(persons: &mut [Person], rejected: &[Rejection]) {
    for i in 0..persons.len() {
        let mut different_from: Vec<_> = persons
            .iter()
            .filter(|p| p.id != persons[i].id && conflicts(&persons[i].faces, &p.faces, rejected))
            .map(|p| p.id.clone())
            .collect();
        different_from.sort();
        persons[i].different_from = different_from;
        persons[i].distinct_assets = persons[i]
            .faces
            .iter()
            .map(|f| &f.asset)
            .collect::<BTreeSet<_>>()
            .len();
    }
}
