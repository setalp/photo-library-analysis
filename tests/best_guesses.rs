use library_atlas::connected::guesses::{Signals, relationship};

#[test]
fn picks_a_leading_relationship_and_scales_strength_with_repeated_context() {
    let mut s = Signals {
        days: 4,
        months: 3,
        span_days: 90,
        source_groups: 4,
        shared_contacts: 2,
        ..Default::default()
    };
    let first = relationship(&s);
    assert_eq!(first.label, "Recurring connection");
    assert_eq!(first.strength, "low");
    assert!(!first.alternatives.is_empty());
    s.social_days = 3;
    assert_eq!(relationship(&s).strength, "moderate");
    s.work_days = 4;
    assert_eq!(relationship(&s).label, "Likely colleagues");
    s.study_days = 5;
    assert_eq!(relationship(&s).label, "Likely study peers");
}
#[test]
fn one_event_many_images_or_known_copies_do_not_imply_close_friends() {
    let one_event = Signals {
        days: 1,
        months: 1,
        span_days: 0,
        source_groups: 90,
        shared_contacts: 25,
        ..Default::default()
    };
    assert_eq!(relationship(&one_event).label, "Shared-photo connection");
    assert_eq!(relationship(&one_event).strength, "low");
    let known_copies = Signals {
        days: 30,
        months: 9,
        span_days: 300,
        source_groups: 1,
        work_days: 20,
        ..Default::default()
    };
    assert_eq!(relationship(&known_copies).label, "Recurring connection");
}
#[test]
fn composites_do_not_create_real_world_relationship_guesses() {
    let s = Signals {
        days: 30,
        months: 8,
        span_days: 500,
        source_groups: 30,
        work_days: 20,
        known_composite_only: true,
        ..Default::default()
    };
    assert_eq!(relationship(&s).label, "Image association");
}
#[test]
fn fallback_without_setting_evidence_describes_only_the_observed_connection() {
    let s = Signals {
        days: 50,
        months: 24,
        span_days: 1000,
        source_groups: 40,
        social_days: 12,
        ..Default::default()
    };
    let g = relationship(&s);
    assert_eq!(g.label, "Recurring connection");
    assert_eq!(g.strength, "moderate");
    assert!(!g.label.contains("partner"));
    assert!(!g.label.contains("spouse"));
    assert!(!g.label.contains("parent"));
}
