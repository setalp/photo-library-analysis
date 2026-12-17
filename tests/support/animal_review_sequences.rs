use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Name(usize),
    Hide(usize),
}

fn visibility(s: &feedback::Review, id: &str, hidden: bool) -> Feedback {
    Feedback::Visibility {
        groups: vec![id.into()],
        hidden,
        expected_revision: s.revision.clone(),
    }
}

// Exercise every interleaving of two name changes and one hide. Compare
// against a plain stack, including after relaunch and an intervening restore.
#[test]
fn menu_follows_action_order_after_reopen() {
    use Action::*;
    for position in 0..=2 {
        for restore in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut store = fixture(root.path());
            let initial = frozen_subset(&store, 3);
            let ids: Vec<_> = initial.groups.iter().map(|g| g.id.clone()).collect();
            let mut actions = vec![Name(0), Name(2)];
            actions.insert(position, Hide(1));
            let mut snap = initial;
            for &action in &actions {
                let change = match action {
                    Name(i) => edit(
                        &snap,
                        snap.groups.iter().position(|g| g.id == ids[i]).unwrap(),
                        vec![],
                        Some(["Milo", "", "Otis"][i]),
                    ),
                    Hide(i) => visibility(&snap, &ids[i], true),
                };
                snap = feedback::apply(&store, &change).unwrap();
            }
            if restore {
                feedback::apply(&store, &visibility(&snap, &ids[1], false)).unwrap();
                actions.retain(|a| *a != Hide(1));
            }
            loop {
                drop(store);
                store = Store::open(&root.path().join("run")).unwrap();
                let review = feedback::review(&store).unwrap();
                assert_eq!(review.hidden.contains(&ids[1]), actions.contains(&Hide(1)));
                for i in [0, 2] {
                    assert_eq!(
                        review
                            .groups
                            .iter()
                            .find(|g| g.id == ids[i])
                            .unwrap()
                            .label
                            .is_some(),
                        actions.contains(&Name(i))
                    );
                }
                assert_eq!(
                    review.can_undo,
                    actions.iter().any(|a| matches!(a, Name(_)))
                );
                assert_eq!(
                    review.last_hidden.as_ref(),
                    (actions.last() == Some(&Hide(1))).then_some(&ids[1]),
                    "{actions:?}"
                );
                if actions.pop().is_none() {
                    break;
                }
                let undo = if let Some(id) = &review.last_hidden {
                    visibility(&review, id, false)
                } else {
                    Feedback::Undo {
                        expected_revision: review.revision,
                    }
                };
                feedback::apply(&store, &undo).unwrap();
            }
        }
    }
}

#[test]
fn restore_one_after_undo_leaves_each_other_sibling_hidden() {
    for early in [1, 2] {
        for restore in [0, 1, 2] {
            let root = tempfile::tempdir().unwrap();
            let store = fixture(root.path());
            let frozen = frozen_subset(&store, early);
            reveal_late(&store);
            let snapshot = feedback::review(&store).unwrap();
            let original = &frozen.groups[0];
            let late = snapshot
                .groups
                .iter()
                .find(|g| frozen.groups.iter().all(|f| f.id != g.id))
                .unwrap();
            let ids = [original.id.clone(), late.id.clone()];
            let merged = feedback::apply(
                &store,
                &Feedback::Edit {
                    keep: ids[0].clone(),
                    merging: vec![ids[1].clone()],
                    label: None,
                    expected_revision: snapshot.revision,
                },
            )
            .unwrap();
            let hidden = feedback::apply(&store, &visibility(&merged, &ids[0], true)).unwrap();
            let split = feedback::apply(
                &store,
                &Feedback::Undo {
                    expected_revision: hidden.revision,
                },
            )
            .unwrap();
            assert_eq!(split.hidden.len(), 2);
            if restore == 2 {
                let all_visible = feedback::apply(
                    &store,
                    &Feedback::Visibility {
                        groups: ids.to_vec(),
                        hidden: false,
                        expected_revision: split.revision,
                    },
                )
                .unwrap();
                assert!(all_visible.hidden.is_empty());
                assert!(all_visible.last_hidden.is_none());
                continue;
            }
            let partial =
                feedback::apply(&store, &visibility(&split, &ids[restore], false)).unwrap();
            assert_eq!(partial.hidden, vec![ids[1 - restore].clone()]);
            let all_visible =
                feedback::apply(&store, &visibility(&partial, &ids[1 - restore], false)).unwrap();
            assert!(all_visible.hidden.is_empty());
        }
    }
}

#[test]
fn dismissed_merge_guard_survives_temporary_exclusion_in_both_directions() {
    for (left, right) in [(0, 1), (1, 0)] {
        let root = tempfile::tempdir().unwrap();
        let store = fixture(root.path());
        let initial = frozen_subset(&store, 3);
        let ids: Vec<_> = initial.groups.iter().map(|g| g.id.clone()).collect();
        let source = initial.groups[1].photo_ids.first().unwrap();
        let dismissed = feedback::apply(
            &store,
            &Feedback::Review {
                keep: ids[left].clone(),
                merging: vec![],
                label: None,
                dismissed: BTreeSet::from([ids[right].clone()]),
                expected_revision: initial.revision,
            },
        )
        .unwrap();
        feedback::apply(
            &store,
            &Feedback::Edit {
                keep: ids[2].clone(),
                merging: vec![ids[1].clone()],
                label: None,
                expected_revision: dismissed.revision,
            },
        )
        .unwrap();
        for excluded in [false, true, false] {
            support::exclude(&store, source, excluded);
            let snapshot = feedback::review(&store).unwrap();
            for (a, b) in [(0, 2), (2, 0)] {
                let primary = snapshot.groups.iter().find(|g| g.id == ids[a]).unwrap();
                assert!(primary.incompatible_groups.contains(&ids[b]));
                assert!(
                    primary
                        .suggested_groups
                        .iter()
                        .all(|other| other.id != ids[b])
                );
                let request = Feedback::Edit {
                    keep: ids[a].clone(),
                    merging: vec![ids[b].clone()],
                    label: None,
                    expected_revision: snapshot.revision.clone(),
                };
                assert!(feedback::apply(&store, &request).is_err());
                assert_eq!(
                    feedback::review(&store).unwrap().revision,
                    snapshot.revision
                );
            }
        }
    }
}

#[test]
fn a_late_physical_veto_blocks_extending_a_merge_but_allows_undo() {
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path());
    let initial = frozen_subset(&store, 3);
    let merge = edit(&initial, 0, vec![initial.groups[1].id.clone()], None);
    feedback::apply(&store, &merge).unwrap();
    let mut physical = cached_membership(&store, "fixture-generation", false);
    physical.cannot_links.insert((
        initial.groups[0].members.first().unwrap().clone(),
        initial.groups[1].members.first().unwrap().clone(),
    ));
    identity::persist(&store, &physical).unwrap();
    let updated = feedback::review(&store).unwrap();
    let keep = updated
        .groups
        .iter()
        .position(|g| g.members.len() == 2)
        .unwrap();
    assert!(updated.groups[keep].has_conflicting_sightings);
    assert!(updated.groups[keep].suggested_groups.is_empty());
    let other = initial.groups[2].id.clone();
    for next in [
        edit(&updated, keep, vec![other], None),
        edit(&updated, keep, vec![], Some("Milo")),
    ] {
        assert!(feedback::apply(&store, &next).is_err());
    }
    let undone = feedback::apply(
        &store,
        &Feedback::Undo {
            expected_revision: updated.revision,
        },
    )
    .unwrap();
    assert_eq!(undone.groups.len(), 3);
    assert!(undone.groups.iter().all(|g| !g.has_conflicting_sightings));
}

// Compare the engine with a list of the original singleton groups. Saving a
// visibility change never changes which sightings are in a group. Undoing
// identity changes must preserve all unrelated hides, even across a relaunch.
#[test]
fn late_group_boundaries_survive_nested_merges_hides_and_undo() {
    for early in 0..=3 {
        for reverse in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let store = fixture(root.path());
            frozen_subset(&store, early);
            reveal_late(&store);
            let mut review = feedback::review(&store).unwrap();
            let mut ids: Vec<_> = review.groups.iter().map(|g| g.id.clone()).collect();
            if reverse {
                ids.reverse();
            }
            let members: Vec<_> = ids
                .iter()
                .map(|id| {
                    review
                        .groups
                        .iter()
                        .find(|g| g.id == *id)
                        .unwrap()
                        .members
                        .clone()
                })
                .collect();
            drop(store);
            let step = |request: Feedback, expected: &[&[usize]], hidden: &[usize]| {
                let store = Store::open(&root.path().join("run")).unwrap();
                let saved = feedback::apply(&store, &request).unwrap();
                drop(store);
                let store = Store::open(&root.path().join("run")).unwrap();
                let next = feedback::review(&store).unwrap();
                assert_eq!(saved.revision, next.revision);
                assert_eq!(
                    next.groups.len(),
                    expected.len(),
                    "{early} {reverse} {expected:?}"
                );
                for part in expected {
                    let g = next.groups.iter().find(|g| g.id == ids[part[0]]).unwrap();
                    assert_eq!(
                        g.members,
                        part.iter().flat_map(|i| members[*i].clone()).collect()
                    );
                }
                assert_eq!(
                    next.hidden.iter().collect::<BTreeSet<_>>(),
                    hidden.iter().map(|i| &ids[*i]).collect()
                );
                next
            };
            let all: &[&[usize]] = &[&[0], &[1], &[2]];
            let pair: &[&[usize]] = &[&[0, 1], &[2]];
            for (i, expected) in [(1, pair), (2, &[&[0, 1, 2][..]][..])] {
                review = step(
                    Feedback::Edit {
                        keep: ids[0].clone(),
                        merging: vec![ids[i].clone()],
                        label: None,
                        expected_revision: review.revision,
                    },
                    expected,
                    &[],
                );
            }
            review = step(visibility(&review, &ids[0], true), &[&[0, 1, 2]], &[0]);
            review = step(
                Feedback::Undo {
                    expected_revision: review.revision,
                },
                pair,
                &[0, 2],
            );
            review = step(
                Feedback::Undo {
                    expected_revision: review.revision,
                },
                all,
                &[0, 1, 2],
            );
            let mut hidden = vec![0, 1, 2];
            for i in [1, 0, 2] {
                hidden.retain(|n| *n != i);
                review = step(visibility(&review, &ids[i], false), all, &hidden);
            }
        }
    }
}

#[test]
fn inline_undo_keeps_the_address_of_late_groups_with_a_partial_cache() {
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path());
    frozen_subset(&store, 1);
    cached_membership(&store, "fixture-generation", false);
    reveal_late(&store);
    let mut review = feedback::review(&store).unwrap();
    for group in review.groups.clone() {
        let hidden = feedback::apply(&store, &visibility(&review, &group.id, true)).unwrap();
        assert_eq!(hidden.last_hidden.as_ref(), Some(&group.id));
        assert_eq!(hidden.hidden, std::slice::from_ref(&group.id));
        review = feedback::apply(&store, &visibility(&hidden, &group.id, false)).unwrap();
        assert!(review.hidden.is_empty());
        assert!(
            review
                .groups
                .iter()
                .any(|g| g.id == group.id && g.members == group.members)
        );
    }
}
