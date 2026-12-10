use library_atlas::{
    animals::{
        SceneStatus, Species, household,
        identity::{self, Acceptance, Appearance, EvaluationScope, Policy, SceneEvidence},
    },
    store::Store,
};
use std::collections::BTreeSet;

fn strings(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|s| s.to_string()).collect()
}
fn policy() -> Policy {
    let mut policy = Policy {
        generation: "fixture-generation".into(),
        dimensions: 2,
        merge_cosine: 0.99,
        uncertain_cosine: 0.8,
        duplicate_box_iou: 0.95,
        acceptance: Acceptance {
            generation: "fixture-generation".into(),
            decision_fingerprint: String::new(),
            scope: EvaluationScope::Engineering,
            development_manifest: "fictional-development".into(),
            acceptance_manifest: "fictional-acceptance".into(),
            development_households: strings(&["fictional-training"]),
            acceptance_households: strings(&["fictional-heldout"]),
            independent_identities: 2,
            accepted_links: 2,
            pairwise_merge_precision: 1.,
            cross_day_attachment_recall: 1.,
            constraint_violations: 0,
            background_false_links: 0,
        },
    };
    policy.acceptance.decision_fingerprint = policy.decision_fingerprint().unwrap();
    policy
}
fn row(id: &str, source: &str, day: &str, vector: [f64; 2]) -> Appearance {
    Appearance {
        observation_id: id.into(),
        source_id: source.into(),
        species: Species::Dog,
        day: Some(day.into()),
        generation: "fixture-generation".into(),
        box_normalized: [0., 0., 0.4, 0.4],
        detection_confidence: 0.9,
        scene: SceneEvidence {
            status: SceneStatus::Physical,
            evidence_ids: strings(&["fictional-source-region"]),
            root_source_ids: strings(&[source]),
            mirror_or_uncertain_reflection: false,
        },
        vector: vector.into(),
    }
}

#[test]
fn same_frame_cannot_links_survive_similar_animal_bridges_and_duplicate_boxes() {
    let a = row("a", "frame1", "day1", [1., 0.]);
    let mut b = row("b", "frame1", "day1", [1., 0.]);
    b.box_normalized = [0.6, 0.6, 0.4, 0.4];
    let c = row("c", "frame2", "day2", [1., 0.]);
    let mut duplicate = a.clone();
    duplicate.observation_id = "duplicate".into();
    duplicate.detection_confidence = 0.8;
    let groups = identity::group(&[a, b, c, duplicate], &policy(), None).unwrap();
    assert_eq!(groups.groups.len(), 2);
    assert!(groups.cannot_links.contains(&("a".into(), "b".into())));
    assert_eq!(groups.duplicate_of["duplicate"], "a");
    assert!(
        groups
            .groups
            .iter()
            .all(|g| !(g.members.contains("a") && g.members.contains("b")))
    );
    assert!(!groups.uncertain.is_empty());
}

#[test]
fn depictions_background_unknown_and_mirrors_do_not_establish_identity() {
    let mut rows = vec![row("physical", "p", "d1", [1., 0.])];
    for (id, status) in [
        ("poster", SceneStatus::Depicted),
        ("toy", SceneStatus::Toy),
        ("background", SceneStatus::Unknown),
    ] {
        let mut r = row(id, "p", "d2", [1., 0.]);
        r.scene.status = status;
        rows.push(r);
    }
    let mut mirror = row("mirror", "p", "d1", [1., 0.]);
    mirror.scene.mirror_or_uncertain_reflection = true;
    rows.push(mirror);
    let g = identity::group(&rows, &policy(), None).unwrap();
    assert_eq!(g.groups.len(), 1);
    assert_eq!(g.excluded.len(), 4);
    assert!(g.cannot_links.is_empty());
    assert!(household::associations(&g, &rows, &[]).unwrap().is_empty());
}

#[test]
fn changed_generations_never_mix_and_matching_requires_multiple_days() {
    let a = row("a", "one", "day1", [1., 0.]);
    let mut b = row("b", "two", "day2", [1., 0.]);
    b.generation = "different".into();
    let c = row("c", "three", "day1", [1., 0.]);
    let g = identity::group(&[a, b, c], &policy(), None).unwrap();
    assert_eq!(g.groups.len(), 2);
    assert_eq!(g.excluded["b"], "incompatible_embedding_generation");
    assert!(
        g.uncertain
            .iter()
            .any(|a| a.reason == "needs_independent_day")
    );
}

#[test]
fn merge_split_lineage_and_names_do_not_mutate_membership_or_prior_revisions() {
    let a = row("a", "one", "day1", [1., 0.]);
    let mut b = row("b", "two", "day2", [0., 1.]);
    let initial = identity::group(&[a.clone(), b.clone()], &policy(), None).unwrap();
    let initial_ids: BTreeSet<_> = initial.groups.iter().map(|g| g.id.clone()).collect();
    b.vector = vec![1., 0.];
    let merged = identity::group(&[a.clone(), b.clone()], &policy(), Some(&initial)).unwrap();
    assert_eq!(merged.groups.len(), 1);
    assert_eq!(merged.groups[0].predecessors.len(), 2);
    assert!(initial_ids.contains(&merged.groups[0].id));
    let unchanged = identity::group(&[a.clone(), b.clone()], &policy(), Some(&merged)).unwrap();
    assert_eq!(merged, unchanged);
    b.vector = vec![0., 1.];
    let split = identity::group(&[a, b], &policy(), Some(&merged)).unwrap();
    assert_eq!(split.groups.len(), 2);
    assert_eq!(
        split
            .groups
            .iter()
            .map(|g| &g.id)
            .collect::<BTreeSet<_>>()
            .len(),
        2
    );
    assert!(split.groups.iter().any(|g| g.id == merged.groups[0].id));
    assert!(split.groups.iter().all(|g| {
        g.predecessors
            .contains(&merged.groups[0].membership_revision)
    }));
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let first = identity::persist(&store, &initial).unwrap();
    identity::persist(&store, &split).unwrap();
    identity::set_name(&store, &split.groups[0].id, "Fictional dog").unwrap();
    assert_eq!(identity::current(&store).unwrap().unwrap(), split);
    let preserved = store
        .get(&format!("animal_identity_revision:{first}"))
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<identity::Membership>(&preserved).unwrap(),
        initial
    );
}

#[test]
fn acceptance_is_nonvacuous_and_engineering_scores_cannot_enable_production() {
    assert_eq!(
        policy().decision_fingerprint().unwrap(),
        "4195943c2acf2681b2a6c19456eef20f215c2fa4f315bad300181e38d6ee4018"
    );
    let mut bound = policy();
    bound.acceptance.scope = EvaluationScope::HouseholdHeldOut;
    assert!(bound.production_ready());
    bound.merge_cosine = 0.9;
    assert!(!bound.production_ready());
    bound.merge_cosine = 0.99;
    bound.generation = "different-generation".into();
    assert!(!bound.production_ready());
    let mut a = policy().acceptance;
    assert!(!a.quality_passed());
    a.scope = EvaluationScope::HouseholdHeldOut;
    assert!(a.quality_passed());
    a.accepted_links = 0;
    assert!(!a.quality_passed());
    a.accepted_links = 2;
    a.cross_day_attachment_recall = 0.79;
    assert!(!a.quality_passed());
    a.cross_day_attachment_recall = 0.8;
    a.background_false_links = 1;
    assert!(!a.quality_passed());
    a.background_false_links = 0;
    a.acceptance_households = a.development_households.clone();
    assert!(!a.quality_passed());
}

#[test]
fn household_features_share_roots_and_offer_alternatives_without_owner_or_home_input() {
    let rows = vec![
        row("a", "one", "day1", [1., 0.]),
        row("b", "two", "day2", [1., 0.]),
    ];
    let mut p = policy();
    p.acceptance.scope = EvaluationScope::HouseholdHeldOut;
    let g = identity::group(&rows, &p, None).unwrap();
    let contexts: Vec<_> = rows
        .iter()
        .map(|r| household::ObservedContext {
            observation_id: r.observation_id.clone(),
            source_id: r.source_id.clone(),
            episode_id: format!("episode-{}", r.source_id),
            episode_units: strings(&[&format!("episode-{}", r.source_id)]),
            day: r.day.clone().unwrap(),
            place_id: Some("observed-place".into()),
            person_ids: strings(&["observed-person"]),
            root_source_ids: strings(&[&r.source_id]),
            copy_units: strings(&[&r.source_id]),
            evidence_ids: strings(&["observed-context"]),
        })
        .collect();
    let features = household::associations(&g, &rows, &contexts).unwrap();
    assert_eq!(features.len(), 2);
    assert!(features.iter().all(|f| f.root_source_ids.len() == 2
        && f.episodes.len() == 2
        && f.alternatives.contains(&"pet_sitting".into())));
    assert!(
        household::associations(&g, &rows, &contexts[..1])
            .unwrap()
            .is_empty()
    );
}
