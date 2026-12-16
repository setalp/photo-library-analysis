//! Which photos of people the model sample takes, and in what order.
use library_atlas::{
    model::{Asset, Inventory, Metadata},
    sampling,
    scouting::{Face, Person},
};

fn asset(id: &str, day: &str) -> Asset {
    Asset {
        id: id.into(),
        kind: "still".into(),
        copies: vec![],
        metadata: Metadata::default(),
        capture_day: Some(day.into()),
        capture_utc: None,
        date_conflict: false,
        gps: None,
        gps_conflict: false,
        origin: "camera".into(),
    }
}
fn face(asset: &str, pixels: f64) -> Face {
    Face {
        id: format!("{asset}/{pixels}"),
        asset: asset.into(),
        index: 0,
        box_normalized: vec![0., 0., 0.1, 0.1],
        detection_confidence: 0.9,
        embedding: vec![],
        thumbnail: String::new(),
        pixels: Some(pixels),
        sharpness: Some(100.),
    }
}
fn person(id: &str, label: Option<&str>, owner: bool, faces: Vec<Face>) -> Person {
    Person {
        id: id.into(),
        label: label.map(Into::into),
        owner,
        distinct_assets: faces.len(),
        faces,
        basis: "fixture".into(),
        different_from: vec![],
    }
}

/// Fictional library: the owner, a partner photographed often (mostly alone,
/// a few times with the owner), and a group photo with a third person.
fn library() -> (Vec<Asset>, Vec<Person>) {
    let assets = vec![
        asset("solo-2019", "2019-05-01"),
        asset("solo-2019b", "2019-06-01"),
        asset("solo-2021", "2021-05-01"),
        asset("pair-2019", "2019-07-01"),
        asset("pair-2022", "2022-07-01"),
        asset("group-2020", "2020-01-01"),
        asset("owner-alone", "2020-02-01"),
    ];
    let owner = person(
        "owner",
        None,
        true,
        vec![
            face("pair-2019", 200.),
            face("pair-2022", 90.),
            face("group-2020", 300.),
            face("owner-alone", 300.),
        ],
    );
    let partner = person(
        "partner",
        Some("Alex"),
        false,
        vec![
            face("solo-2019", 400.),
            face("solo-2019b", 500.),
            face("solo-2021", 300.),
            face("pair-2019", 150.),
            face("pair-2022", 160.),
            face("group-2020", 400.),
        ],
    );
    let friend = person("friend", Some("Sam"), false, vec![face("group-2020", 200.)]);
    let stranger = person("unnamed", None, false, vec![face("group-2020", 100.)]);
    (assets, vec![owner, partner, friend, stranger])
}

#[test]
fn photos_with_the_owner_are_picked_first_one_year_at_a_time() {
    let (assets, people) = library();
    let refs: Vec<_> = assets.iter().collect();
    let pairs = sampling::owner_pairs(&refs, &people, 10, |_| usize::MAX, "seed");
    // Named people take turns; the partner's turn goes to a two-person photo
    // (the larger face first), and the friend's to the only photo they share.
    assert_eq!(pairs.len(), 3);
    assert!(pairs[..2].contains(&"pair-2022".to_string()));
    assert!(pairs[..2].contains(&"group-2020".to_string()));
    assert_eq!(pairs[2], "pair-2019");
    assert!(pairs.contains(&"group-2020".to_string()));
    assert!(
        !pairs
            .iter()
            .any(|p| p.starts_with("solo") || p == "owner-alone")
    );
    assert_eq!(
        sampling::owner_pairs(&refs, &people, 1, |_| usize::MAX, "seed").len(),
        1
    );
}

#[test]
fn recurring_people_get_their_clearest_photos_first() {
    let (assets, people) = library();
    let refs: Vec<_> = assets.iter().collect();
    let inv = Inventory {
        format: library_atlas::model::FORMAT.into(),
        run_id: String::new(),
        snapshot: String::new(),
        complete: true,
        coverage: Default::default(),
        assets: assets.clone(),
        issues: vec![],
    };
    let order = sampling::context_order(0, &refs, &inv, &people, "seed");
    let position = |id: &str| order.iter().position(|o| o == id).unwrap();
    // The partner's first pick is a photo with the owner, not the larger solo.
    assert!(position("pair-2019") < position("solo-2019b"));
    // Within 2019, the larger, clearer solo comes before the smaller one.
    assert!(position("solo-2019b") < position("solo-2019"));
    // Every photo is still offered once.
    assert_eq!(order.len(), assets.len());
}

fn placed(asset: &str, x: f64, pixels: f64) -> Face {
    Face {
        box_normalized: vec![x, 0.3, 0.1, 0.1],
        ..face(asset, pixels)
    }
}

/// Fictional Morgan family in Springfield: the owner, Alex Morgan with many
/// photos together, Sam Morgan with one, and Jordan once with both.
fn morgans() -> (Vec<Asset>, Vec<Person>) {
    let days = [
        ("alex-1", "2019-05-01"),
        ("alex-2", "2019-05-01"),
        ("alex-3", "2019-08-01"),
        ("alex-4", "2020-05-01"),
        ("alex-5", "2021-05-01"),
        ("alex-6", "2022-05-01"),
        ("alex-close", "2023-01-01"),
        ("trio", "2018-01-01"),
        ("sam-1", "2017-03-01"),
    ];
    let assets = days.iter().map(|(id, day)| asset(id, day)).collect();
    let owner = person(
        "owner",
        None,
        true,
        days.iter().map(|(id, _)| placed(id, 0.15, 200.)).collect(),
    );
    let mut alex_faces: Vec<_> = ["alex-1", "alex-3", "alex-4", "alex-5", "alex-6", "trio"]
        .into_iter()
        .map(|id| placed(id, 0.6, 200.))
        .collect();
    // A larger face from the same day as alex-1.
    alex_faces.push(placed("alex-2", 0.6, 300.));
    // The largest face, but overlapping the owner's: no left and right.
    alex_faces.push(placed("alex-close", 0.17, 500.));
    let alex = person("alex", Some("Alex Morgan"), false, alex_faces);
    let sam = person(
        "sam",
        Some("Sam Morgan"),
        false,
        vec![placed("sam-1", 0.6, 120.)],
    );
    let jordan = person(
        "jordan",
        Some("Jordan"),
        false,
        vec![placed("trio", 0.85, 150.)],
    );
    (assets, vec![owner, alex, sam, jordan])
}

#[test]
fn each_named_person_gets_a_few_of_their_best_photos_with_the_owner() {
    let (assets, people) = morgans();
    let refs: Vec<_> = assets.iter().collect();
    let all = sampling::owner_pairs(&refs, &people, 100, |_| usize::MAX, "seed");
    assert_eq!(all.len(), 9);
    let pairs = sampling::owner_pairs(&refs, &people, 100, sampling::pair_quota, "seed");
    // Sam's only photo and Jordan's only photo are taken.
    assert!(pairs.contains(&"sam-1".to_string()));
    assert!(pairs.contains(&"trio".to_string()));
    // Alex stops at four photos with the owner, the shared trio included.
    let with_alex = pairs
        .iter()
        .filter(|p| p.starts_with("alex") || *p == "trio")
        .count();
    assert_eq!(with_alex, sampling::pair_quota(0));
    assert_eq!(pairs.len(), 5);
    // Side-by-side faces first: the overlapping crop is left out despite its
    // larger face, and one occasion does not take two of Alex's turns.
    assert!(!pairs.contains(&"alex-close".to_string()));
    assert!(pairs.contains(&"alex-2".to_string()));
    assert!(!pairs.contains(&"alex-1".to_string()));
    // A small share still reaches everyone before anyone gets a second.
    let three = sampling::owner_pairs(&refs, &people, 3, sampling::pair_quota, "seed");
    assert!(three.contains(&"sam-1".to_string()) && three.contains(&"trio".to_string()));
}

#[test]
fn the_thirty_people_most_photographed_with_the_owner_get_tiered_shares() {
    // Fictional Springfield neighbours: person n shares 40 - n photos with the
    // owner, each a two-person photo on its own day.
    let mut assets = vec![];
    let mut owner_faces = vec![];
    let mut people = vec![];
    for n in 0..32 {
        let mut faces = vec![];
        for k in 0..40 - n {
            let id = format!("p{n:02}-{k:02}");
            assets.push(asset(&id, &format!("{}-01-{:02}", 1990 + n, k % 28 + 1)));
            owner_faces.push(placed(&id, 0.15, 200.));
            faces.push(placed(&id, 0.6, 200.));
        }
        let name = format!("Morgan {n}");
        people.push(person(
            &format!("p{n:02}"),
            Some(name.as_str()),
            false,
            faces,
        ));
    }
    people.push(person("owner", None, true, owner_faces));
    let refs: Vec<_> = assets.iter().collect();
    let pairs = sampling::owner_pairs(&refs, &people, 1_000, sampling::pair_quota, "seed");
    let count = |n: usize| {
        pairs
            .iter()
            .filter(|p| p.starts_with(&format!("p{n:02}-")))
            .count()
    };
    for n in 0..12 {
        assert_eq!(count(n), 4, "person {n}");
    }
    for n in 12..30 {
        assert_eq!(count(n), 2, "person {n}");
    }
    // Everyone after the first thirty gets one.
    assert_eq!((count(30), count(31)), (1, 1));
    assert_eq!(pairs.len(), sampling::PAIR_PHOTOS + 2);
    assert_eq!(sampling::PAIR_PHOTOS, 84);
    // A smaller share still gives the first thirty one photo each first.
    let short = sampling::owner_pairs(&refs, &people, 30, sampling::pair_quota, "seed");
    assert!((0..30).all(|n| short.iter().any(|p| p.starts_with(&format!("p{n:02}-")))));
}
