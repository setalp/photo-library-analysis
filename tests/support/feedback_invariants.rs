//! Compare both review surfaces and the resulting report with an independent
//! list of intended edits, reopening the store after each transition.
use super::{
    Store,
    feedback::{self, Feedback},
    fixture, publication, scouting,
};
use serde_json::json;
use std::{collections::BTreeSet, path::Path};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum Change {
    NamePerson,
    NamePet,
    MergePet,
    HidePet,
}
use Change::*;

fn sequences(remaining: &mut [Change], prefix: &mut Vec<Change>) {
    if remaining.is_empty() {
        exercise(prefix);
        return;
    }
    for i in 0..remaining.len() {
        remaining.swap(0, i);
        prefix.push(remaining[0]);
        sequences(&mut remaining[1..], prefix);
        prefix.pop();
        remaining.swap(0, i);
    }
}

#[test]
fn every_order_of_people_pet_name_merge_and_hide_round_trips() {
    sequences(&mut [NamePerson, NamePet, MergePet, HidePet], &mut vec![]);
}

fn exercise(order: &[Change]) {
    let root = tempfile::tempdir().unwrap();
    let (store, people) = fixture(root.path(), 3);
    scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
    feedback::prepare(&store, Path::new("/unavailable-fixture-worker"), 0).unwrap();
    let original = feedback::review(&store).unwrap().groups;
    let [pet, other, hidden] = [0, 1, 2].map(|i| &original[i]);
    drop(store);
    let open = || Store::open(&root.path().join("run")).unwrap();
    let mut active = Vec::new();
    for (change, undo) in order
        .iter()
        .map(|c| (*c, false))
        .chain(order.iter().rev().map(|c| (*c, true)))
    {
        let store = open();
        let before = feedback::review(&store).unwrap();
        let persons = scouting::review_groups(&store, true).unwrap();
        if undo {
            assert_eq!(active.pop(), Some(change));
        } else {
            active.push(change);
        }
        let saved = if change == NamePerson {
            if undo {
                scouting::undo_last_checked(
                    &store,
                    Some(persons["revision"].as_str().unwrap().into()),
                )
                .unwrap();
            } else {
                scouting::feedback(&store,"review_person",json!({"keep":people[1],"remove":[],"label":"Sam","expected_revision":persons["revision"]})).unwrap();
            }
            before
        } else {
            let expected_revision = before.revision;
            let request = match change {
                HidePet => Feedback::Visibility {
                    groups: vec![hidden.id.clone()],
                    hidden: !undo,
                    expected_revision,
                },
                _ if undo => Feedback::Undo { expected_revision },
                _ => Feedback::Edit {
                    keep: pet.id.clone(),
                    merging: if change == MergePet {
                        vec![other.id.clone()]
                    } else {
                        vec![]
                    },
                    label: (change == NamePet).then(|| "Milo".to_owned()),
                    expected_revision,
                },
            };
            let saved = feedback::apply(&store, &request).unwrap();
            assert_eq!(scouting::review_groups(&store, true).unwrap(), persons);
            saved
        };
        drop(store);
        let store = open();
        let after = feedback::review(&store).unwrap();
        assert_eq!(saved.revision, after.revision);
        let group = after.groups.iter().find(|g| g.id == pet.id).unwrap();
        let named = active.contains(&NamePet);
        let merged = active.contains(&MergePet);
        let mut members = pet.members.clone();
        if merged {
            members.extend(other.members.clone());
        }
        assert_eq!(group.members, members, "{order:?}, active={active:?}");
        assert_eq!(group.label.as_deref(), named.then_some("Milo"));
        assert_eq!(after.hidden.contains(&hidden.id), active.contains(&HidePet));
        assert_eq!(after.can_undo, named || merged);
        let latest = active.iter().rev().find(|c| **c != NamePerson);
        assert_eq!(
            after.last_hidden.as_ref(),
            (latest == Some(&HidePet)).then_some(&hidden.id)
        );
        let report = publication::derive(&store).unwrap().1;
        let scope = report.scope.as_ref().unwrap();
        assert_eq!(scope.owner.as_ref().unwrap().id, people[0]);
        assert_eq!(
            scope.named_subject_ids.contains(&people[1]),
            active.contains(&NamePerson)
        );
        if active.contains(&NamePerson) {
            assert!(
                report
                    .entities
                    .iter()
                    .any(|e| e.subject.id == people[1] && e.display_label == "Sam")
            );
        }
        assert_eq!(report.animals.len(), usize::from(named));
        if named {
            let card = &report.animals[0];
            assert_eq!(card.display_label, "Milo");
            assert_eq!(card.occurrences.len(), members.len());
            assert_eq!(
                card.occurrences
                    .iter()
                    .map(|o| &o.observation_id)
                    .collect::<BTreeSet<_>>(),
                members.iter().collect()
            );
        }
    }
}

// Every identity here is a bitmask over four authored sightings. The oracle
// has no engine group IDs, cache lookups or knowledge of the persistence format.
#[test]
fn generated_histories_keep_every_sighting_addressable_and_publish_exact_names() {
    use std::collections::BTreeMap;
    for seed in 1..=12u64 {
        let root = tempfile::tempdir().unwrap();
        let (store, people) = fixture(root.path(), 4);
        scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
        feedback::prepare(&store, Path::new("/unused"), 0).unwrap();
        let initial = feedback::review(&store).unwrap();
        let ids: Vec<_> = initial
            .groups
            .iter()
            .map(|g| g.members.first().unwrap().clone())
            .collect();
        let bits = |g: &feedback::ReviewGroup| {
            g.members
                .iter()
                .map(|m| 1u8 << ids.iter().position(|i| i == m).unwrap())
                .sum::<u8>()
        };
        let mut want: BTreeMap<u8, String> = [1, 2, 4, 8]
            .into_iter()
            .map(|i| (i, String::new()))
            .collect();
        let mut past = Vec::new();
        let mut hidden = 0u8;
        let mut rng = seed;
        let mut next = |n: usize| {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            (rng >> 32) as usize % n
        };
        drop(store);
        for step in 0..20 {
            let open = || Store::open(&root.path().join("run")).unwrap();
            let store = open();
            let view = feedback::review(&store).unwrap();
            let key = |mask| {
                view.groups
                    .iter()
                    .find(|g| bits(g) == mask)
                    .unwrap()
                    .id
                    .clone()
            };
            let mut groups: Vec<_> = want.keys().copied().collect();
            let selected = groups.swap_remove(next(groups.len()));
            let expected_revision = view.revision.clone();
            let op = next(6);
            let request = if op < 2 && !past.is_empty() {
                want = past.pop().unwrap();
                Feedback::Undo { expected_revision }
            } else if selected & hidden != 0 || (op == 2 && want[&selected].is_empty()) {
                hidden ^= selected;
                Feedback::Visibility {
                    groups: vec![key(selected)],
                    hidden: selected & hidden != 0,
                    expected_revision,
                }
            } else {
                past.push(want.clone());
                groups.retain(|m| m & hidden == 0);
                let mut merging = vec![];
                let mut combined = selected;
                if op == 3 && !groups.is_empty() {
                    let other = groups[next(groups.len())];
                    combined |= other;
                    merging.push(key(other));
                    want.remove(&other);
                }
                let name = if op == 4 {
                    format!("Pet {step}")
                } else {
                    String::new()
                };
                want.remove(&selected);
                want.insert(combined, name.clone());
                Feedback::Edit {
                    keep: key(selected),
                    merging,
                    label: Some(name),
                    expected_revision,
                }
            };
            feedback::apply(&store, &request).unwrap();
            drop(store);
            let store = open();
            let view = feedback::review(&store).unwrap();
            assert_eq!(view.groups.len(), want.len(), "seed {seed}, step {step}");
            assert_eq!(
                view.groups
                    .iter()
                    .map(|g| &g.id)
                    .collect::<BTreeSet<_>>()
                    .len(),
                want.len()
            );
            let mut expected = vec![];
            for g in &view.groups {
                let mask = bits(g);
                let name = &want[&mask];
                assert_eq!(g.label.as_deref().unwrap_or(""), name);
                assert_eq!(
                    view.hidden.contains(&g.id),
                    name.is_empty() && hidden & mask != 0
                );
            }
            for (mask, name) in &want {
                if !name.is_empty() {
                    for (i, id) in ids.iter().enumerate() {
                        if mask & (1 << i) != 0 {
                            expected.push((id.clone(), name.clone()));
                        }
                    }
                }
            }
            let report = publication::derive(&store).unwrap().1;
            let mut actual: Vec<_> = report
                .animals
                .iter()
                .flat_map(|card| {
                    card.occurrences
                        .iter()
                        .map(|o| (o.observation_id.clone(), card.display_label.clone()))
                })
                .collect();
            expected.sort();
            actual.sort();
            assert_eq!(actual, expected, "seed {seed}, step {step}");
        }
    }
}

#[test]
fn losing_the_acknowledgement_or_failing_the_receipt_write_cannot_duplicate_or_tear_an_edit() {
    use super::FixtureStore;
    use library_atlas::review;
    let root = tempfile::tempdir().unwrap();
    let (s, people) = fixture(root.path(), 2);
    feedback::prepare(&s, Path::new("/unused"), 0).unwrap();
    let before = review::snapshot(&s).unwrap();
    let pet = &before["animals"]["groups"][0]["id"];
    let commands = [
        json!({"domain":"person","action":"review_person","id":"save-person","body":{"expected_revision":before["people"]["revision"],"keep":people[0],"remove":[],"owner":true,"label":"Sam"}}),
        json!({"domain":"animal","id":"save-pet","body":{"action":"edit","expected_revision":before["animals"]["revision"],"keep":pet,"label":"Milo"}}),
    ];
    s.seed("CREATE TRIGGER fail_receipt BEFORE INSERT ON state WHEN NEW.key LIKE 'review-action:%' BEGIN SELECT RAISE(ABORT,'no space'); END",[]).unwrap();
    for command in &commands {
        assert!(
            review::change(&s, command.clone())
                .unwrap_err()
                .to_string()
                .contains("no space")
        );
        assert_eq!(review::snapshot(&s).unwrap(), before);
    }
    s.seed("DROP TRIGGER fail_receipt", []).unwrap();
    for command in &commands {
        review::change(&s, command.clone()).unwrap();
    }
    drop(s);
    let s = Store::open(&root.path().join("run")).unwrap();
    let saved = review::snapshot(&s).unwrap();
    assert_ne!(saved["token"], before["token"]);
    for mut command in commands {
        review::change(&s, command.clone()).unwrap();
        command["body"]["label"] = json!("Wrong");
        assert!(review::change(&s, command.clone()).is_err());
        command["id"] = json!("new-id");
        assert!(review::change(&s, command).is_err());
    }
    assert_eq!(review::snapshot(&s).unwrap(), saved);
}

#[test]
fn desktop_commands_round_trip_in_distinct_processes() {
    use serde_json::Value;
    let root = tempfile::tempdir().unwrap();
    let (s, people) = fixture(root.path(), 3);
    feedback::prepare(&s, Path::new("/unused"), 0).unwrap();
    drop(s);
    let call = |args: &[&str]| -> Value {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_library-atlas"))
            .arg("--work")
            .arg(root.path().join("run"))
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let before = call(&["review-snapshot"]);
    let rank = call(&[
        "suggest-people",
        &people[0],
        "--expected-revision",
        before["people"]["revision"].as_str().unwrap(),
        "--separate",
        "[]",
    ]);
    assert_eq!(rank["person"], people[0]);
    let pet = &before["animals"]["groups"][0]["id"];
    let first = json!({"id":"people-click","domain":"person","action":"review_person","body":{"keep":people[0],"owner":true,"label":"Sam","remove":[],"dismissed":[people[1]],"separate":[],"expected_revision":before["people"]["revision"]}});
    let second = json!({"id":"pet-click","domain":"animal","action":"animal","body":{"action":"review","keep":pet,"label":"Milo","merging":[],"dismissed":[],"expected_revision":before["animals"]["revision"]}});
    for request in [first, second] {
        let change = || call(&["review-change", "--json", &request.to_string()]);
        assert_eq!(change(), change());
    }
    let after = call(&["review-snapshot"]);
    assert_eq!(after["people"]["groups"][0]["label"], "Sam");
    assert_eq!(
        after["people"]["groups"][0]["different_from"],
        json!([people[1]])
    );
    assert_eq!(after["animals"]["groups"][0]["label"], "Milo");
    assert_ne!(before["token"], after["token"]);
}
