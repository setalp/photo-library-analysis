//! The cloud evidence pack on a made-up run with planted names and numbers:
//! bank and card numbers may not reach the pack, nor anyone the owner did not
//! name; names, identity and phone numbers, emails, addresses, usernames and
//! links are sent as written. Every name and value here is fictional.
use library_atlas::{
    cloud_pack::{self, Choices},
    model::{Asset, FORMAT, Inventory, Metadata},
    prediction::{jobs, policy::EffortPolicy},
    scouting,
    store::Store,
};
use serde_json::json;
use std::collections::BTreeSet;

/// Who is in each photo, by person number: 0 owner, 1 Rina (named), 2 Jordan
/// (named, then hidden), 3 Sam (renamed), 4 Tobias (one name only), 5 Maelis
/// (named), 6 someone never named.
const PHOTOS: &[(&str, [f64; 2], &[usize], &str)] = &[
    (
        "2021-03-02",
        [41.1500, -8.6100],
        &[0, 1, 6],
        "Dinner with Rina Ferreira at home, flat 12 Rua Nova",
    ),
    (
        "2021-03-02",
        [41.1501, -8.6101],
        &[0, 1, 2],
        "Jordan's birthday! call him on 07700 900461",
    ),
    (
        "2021-07-14",
        [41.1502, -8.6102],
        &[0, 3, 6],
        "Sam and me. His card 4111 1111 1111 1111",
    ),
    (
        "2022-01-05",
        [38.7223, -9.1393],
        &[0, 4],
        "Hiking with Tobias near Sintra",
    ),
    (
        "2022-01-06",
        [38.7224, -9.1394],
        &[0, 5],
        "Lunch with Maelis Quorndon, Alfama",
    ),
    (
        "2022-05-01",
        [41.1500, -8.6100],
        &[0, 1],
        "Coffee with May; Rina's email rina.ferreira@example.org",
    ),
    (
        "2022-05-02",
        [41.1500, -8.6100],
        &[0, 5],
        "Passport N1234567 and PAN ABCDE1234F, phone (555) 010-0199",
    ),
    (
        "2023-09-14",
        [41.1600, -8.6200],
        &[0, 3],
        "Samuel Okafor's new job, desk 4. Order 5555555555554444 arrived",
    ),
    (
        "2023-09-15",
        [41.1600, -8.6200],
        &[0, 1, 5, 6],
        "Rina and Maelis at the café, €4.50 each",
    ),
    (
        "2024-02-10",
        [41.1700, -8.6300],
        &[0],
        "Account 0012-3456-7890 at Banco Fictício, IFSC FICT0001234",
    ),
    // No location, so its text lands in Part 5 rather than under a place.
    (
        "2024-06-01",
        NO_GPS,
        &[0, 1],
        "Rina's mobile +44 7700 900123, IBAN GB29 NWBK 6016 1331 9268 19, @rina_p92 https://example.net/u/rina?id=55",
    ),
];
const NO_GPS: [f64; 2] = [0.0, 0.0];
const PEOPLE: usize = 7;
/// Never in the pack: card and bank account numbers, and the coordinates of
/// any spot.
const PLANTED: &[&str] = &[
    "4111",
    "0012-3456",
    "3456-7890",
    "GB29",
    "NWBK",
    "6016",
    "41.15",
    "-8.61",
    "38.72",
    "-9.13",
    "41.16",
    "41.17",
];
/// Sent as written: names, identity, phone and order numbers, a bank's
/// branch code, emails, house numbers, usernames and links.
const AS_WRITTEN: &[&str] = &[
    "Rina Ferreira",
    "Samuel Okafor",
    "Hiking with Tobias near Sintra",
    "Jordan's birthday! call him on 07700 900461",
    "flat 12 Rua Nova",
    "Coffee with May; Rina's email rina.ferreira@example.org",
    "Passport N1234567 and PAN ABCDE1234F, phone (555) 010-0199",
    "Order 5555555555554444 arrived",
    "Sam and me. His card CARD-01",
    "Account BANK-0",
    "IFSC FICT0001234",
    "Rina's mobile +44 7700 900123, IBAN BANK-0",
    "@rina_p92 https://example.net/u/rina?id=55",
];

fn run() -> (tempfile::TempDir, Store, Vec<String>) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let assets: Vec<Asset> = PHOTOS
        .iter()
        .enumerate()
        .map(|(n, (day, gps, _, caption))| {
            let mut metadata = Metadata::default();
            metadata.add("sidecar", "description", json!(caption));
            Asset {
                id: format!("source-{n}"),
                kind: "still".into(),
                copies: vec![],
                metadata,
                capture_day: Some((*day).into()),
                capture_utc: Some(format!("{day}T19:00:00Z")),
                date_conflict: false,
                gps: (*gps != NO_GPS).then_some(*gps),
                gps_conflict: false,
                origin: "camera".into(),
            }
        })
        .collect();
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "cloud-pack-fixture".into(),
        complete: true,
        coverage: Default::default(),
        issues: vec![],
        assets,
    };
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO snapshots(id,body) VALUES(?,?)",
                rusqlite::params![inventory.snapshot, serde_json::to_string(&inventory)?],
            )?;
            tx.set("inventory", &inventory.snapshot)?;
            tx.set("scout_version", "cloud-pack-fixture")?;
            for (n, (_, _, people, _)) in PHOTOS.iter().enumerate() {
                let faces: Vec<_> = people
                    .iter()
                    .enumerate()
                    .map(|(i, person)| {
                        let mut embedding = vec![0.0; PEOPLE];
                        embedding[*person] = 1.0;
                        json!({"box":[0.05 + i as f64 * 0.3,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":embedding,"thumbnail":""})
                    })
                    .collect();
                tx.execute(
                    "INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','cloud-pack-fixture','done',?,1)",
                    rusqlite::params![format!("faces-{n}"), format!("source-{n}"), json!({"faces":faces}).to_string()],
                )?;
                let observed = json!({"observation":{"medium":"photograph","layout":"single_scene","visible":[{"subject":"people","detail":"People at a table","face_id":null}],"documentary":[],"uncertainties":[]},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fictional engineering fixture","native_fields":[]});
                tx.execute(
                    "INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','cloud-pack-fixture','done',1,'{}',?)",
                    rusqlite::params![format!("observe-{n}"), format!("source-{n}"), observed.to_string()],
                )?;
            }
            let all: BTreeSet<String> = (0..PHOTOS.len()).map(|n| format!("source-{n}")).collect();
            jobs::freeze(tx, EffortPolicy::freeze(10, all))?;
            Ok(())
        })
        .unwrap();
    scouting::freeze_identity_base(&store).unwrap();
    let groups = scouting::people(&store).unwrap();
    // Each person's group, found by a photo they are in.
    let ids: Vec<String> = (0..PEOPLE)
        .map(|person| {
            let (n, index) = PHOTOS
                .iter()
                .enumerate()
                .find_map(|(n, p)| p.2.iter().position(|x| *x == person).map(|i| (n, i)))
                .unwrap();
            groups
                .iter()
                .find(|g| {
                    g.faces
                        .iter()
                        .any(|f| f.asset == format!("source-{n}") && f.index == index)
                })
                .unwrap()
                .id
                .clone()
        })
        .collect();
    let feedback = |action: &str, body: serde_json::Value| {
        scouting::feedback(&store, action, body.clone())
            .unwrap_or_else(|e| panic!("{action} {body}: {e}"))
    };
    feedback("owner", json!({"person": ids[0]}));
    feedback("name", json!({"person": ids[0], "label": "Ada Q"}));
    feedback(
        "name",
        json!({"person": ids[0], "label": "Ada Quillfeather"}),
    );
    feedback("name", json!({"person": ids[1], "label": "Rina Ferreira"}));
    feedback("name", json!({"person": ids[2], "label": "Jordan Lee"}));
    feedback("name", json!({"person": ids[3], "label": "Sam"}));
    feedback("name", json!({"person": ids[3], "label": "Samuel Okafor"}));
    feedback("name", json!({"person": ids[4], "label": "Tobias"}));
    feedback(
        "name",
        json!({"person": ids[5], "label": "Maelis Quorndon"}),
    );
    feedback("hide", json!({"people": [ids[2]]}));
    (root, store, ids)
}

fn feedback(store: &Store, action: &str, body: serde_json::Value) {
    scouting::feedback(store, action, body.clone())
        .unwrap_or_else(|e| panic!("{action} {body}: {e}"));
}

fn choices() -> Choices {
    serde_json::from_value(json!({"today": "2026-12-16"})).unwrap()
}

#[test]
fn the_pack_calls_the_owner_by_their_photos_name_and_lists_their_other_names() {
    let (_root, store, ids) = run();
    let pack = cloud_pack::pack(&store, &choices(), None).unwrap();
    assert!(
        pack.text
            .starts_with("# Evidence pack about Ada Quillfeather\n"),
        "{}",
        pack.text.lines().next().unwrap_or_default()
    );
    // The research gets the owner's earlier names, and usernames made from
    // their name.
    let line = pack
        .text
        .lines()
        .find(|l| l.starts_with("- Ada Quillfeather: the owner"))
        .unwrap_or_default();
    assert!(line.contains("; also goes by Ada Q;"), "{line}");
    assert!(
        line.contains("; usernames to try: adaquillfeather, ada.quillfeather, ada_quillfeather, aquillfeather, adaq, quillfeatherada"),
        "{line}"
    );
    // Renamed, the earlier names are listed once each. A surname the owner
    // shares with someone else (Rina Ferreira) stands alone in
    // "ada.ferreira", and is still the owner's.
    feedback(
        &store,
        "name",
        json!({"person": ids[0], "label": "Ada Ferreira"}),
    );
    feedback(
        &store,
        "name",
        json!({"person": ids[0], "label": "Ada Ferreira"}),
    );
    let pack = cloud_pack::pack(&store, &choices(), None).unwrap();
    let line = pack
        .text
        .lines()
        .find(|l| l.starts_with("- Ada Ferreira: the owner"))
        .unwrap_or_default();
    assert!(
        line.contains("; also goes by Ada Q, Ada Quillfeather;")
            && line.contains(
                "usernames to try: adaferreira, ada.ferreira, ada_ferreira, aferreira, adaf, ferreiraada"
            ),
        "{line}"
    );
}

#[test]
fn only_bank_and_card_numbers_are_kept_back() {
    let (_root, store, _ids) = run();
    let before = store.revision_token().unwrap();
    let pack = cloud_pack::pack(&store, &choices(), None).unwrap();
    assert_eq!(
        store.revision_token().unwrap(),
        before,
        "Building the pack is read-only"
    );
    let text = &pack.text;
    // To read the made-up pack: SHOW_PACK=1 cargo test --test cloud_pack -- --nocapture
    if std::env::var_os("SHOW_PACK").is_some() {
        println!("{text}");
    }
    for planted in PLANTED {
        assert!(
            !text.contains(planted),
            "{planted:?} reached the pack:\n{text}"
        );
    }
    for written in AS_WRITTEN {
        assert!(
            text.contains(written),
            "{written:?} is not in the pack as written:\n{text}"
        );
    }
    // Someone never named is left out entirely: no label, line or count.
    let people = &text[text.find("## People").unwrap()..];
    let people = &people[..people[1..].find("\n## ").unwrap()];
    assert!(
        !text.contains("P-0") && !text.contains("not named"),
        "{text}"
    );
    assert!(!text.contains("seen rarely"), "{text}");
    // Everyone with a full name may be researched; anyone else is not.
    let lines = [
        "- Ada Quillfeather: the owner",
        "- Rina Ferreira: named by the owner; may be researched",
        "- Maelis Quorndon: named by the owner; may be researched",
        "- Samuel Okafor: named by the owner; may be researched",
        "- Tobias: named by the owner; no web research",
    ];
    assert_eq!(
        people.lines().filter(|l| l.starts_with("- ")).count(),
        lines.len()
    );
    for line in lines {
        assert!(people.contains(line), "{line:?} in {people}");
    }
    // Each person's line says where and with whom they are pictured.
    assert!(
        people.contains("- Maelis Quorndon: named by the owner; may be researched; in 3 photos on 3 days, 2022–2023; photos by year 2022 (2), 2023 (1); pictured only now and then; pictured most around ")
            && people.contains("most often in photos with Ada Quillfeather (3)"),
        "{people}"
    );
    // The overview comes before the detail: the years, then the amounts.
    let years = text.find("## Year by year").unwrap();
    let amounts = text.find("## Amounts read in photos").unwrap();
    assert!(years < amounts && amounts < text.find("## Part 1").unwrap());
    assert!(
        text.contains("- 2023-09-15, a photo: Rina and Maelis at the café, €4.50 each\n"),
        "{text}"
    );
    assert!(text.len() <= 280_000);
    assert_eq!(pack.stats["characters"], text.len());
    // One research request per adult who may be researched, most days first, each
    // naming the owner and its person, with no spot label and nobody else's request.
    let (about_owner, research) = pack.research["people"]
        .as_array()
        .unwrap()
        .split_first()
        .unwrap();
    // The owner's own request comes first.
    assert_eq!(about_owner["id"], "R00");
    assert_eq!(about_owner["name"], "Ada Quillfeather");
    assert_eq!(about_owner["owner"], true);
    let input = about_owner["input"].as_str().unwrap();
    assert!(
        input.contains("Research Ada Quillfeather on the web") && !input.contains("Tobias"),
        "{input}"
    );
    // Everyone else's research starts from the owner's, so it says who its pages name.
    assert!(input.contains("People named above whom these pages name too"));
    assert!(!input.contains("{{"), "{input}");
    // The owner is researched in one request; the others get a second look once found.
    assert!(about_owner["more"].is_null());
    assert!(research.iter().all(|r| r["owner"] == false));
    let names: Vec<&str> = research
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    let days = |name: &str| {
        let line = people
            .lines()
            .find(|l| l.starts_with(&format!("- {name}:")))
            .unwrap();
        let photos = &line[line.find(" on ").unwrap() + 4..];
        photos[..photos.find(' ').unwrap()]
            .parse::<usize>()
            .unwrap()
    };
    assert!(
        names.windows(2).all(|w| days(w[0]) >= days(w[1])),
        "{names:?} in {people}"
    );
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        ["Maelis Quorndon", "Rina Ferreira", "Samuel Okafor"],
        "Not the owner, nor anyone with no web research"
    );
    for (i, request) in research.iter().enumerate() {
        let input = request["input"].as_str().unwrap();
        assert_eq!(request["id"], format!("R{:02}", i + 1));
        assert!(input.starts_with("Ada Quillfeather is having their life story written"));
        assert!(input.contains(&format!(
            "Research one person in their life on the web, {}",
            names[i]
        )));
        assert!(
            !input.contains("S00") && !input.contains("Tobias"),
            "{input}"
        );
        assert!(input.contains("at most 10 queries in all"));
        // It starts from the owner's own research, and shared names alone prove nothing.
        assert!(input.contains("If the owner's research names a page"));
        assert!(input.contains("too young or not yet born"));
        // The owner may spell a name differently from the person's own pages.
        assert!(input.contains("their full name without quotes"));
        assert!(!input.contains("{{"), "{input}");
        let more = request["more"].as_str().unwrap();
        assert!(
            more.starts_with(&format!("You found {}.", names[i])),
            "{more}"
        );
        assert!(more.contains("at most 8 queries in all") && !more.contains("{{"));
        assert!(input.contains("If no page has two, write only \"Match: no page fits\""));
    }
}

#[test]
fn the_same_run_and_day_give_the_same_pack() {
    let (_root, store, _ids) = run();
    let first = cloud_pack::pack(&store, &choices(), None).unwrap().text;
    let second = cloud_pack::pack(&store, &choices(), None).unwrap().text;
    assert_eq!(first, second);
}

#[test]
fn the_request_text_prompts_and_private_legend() {
    let (_root, store, _ids) = run();
    let pack = cloud_pack::pack(&store, &choices(), None).unwrap();
    // Exactly what is sent: the instructions, then the pack.
    assert!(pack.send.ends_with(&pack.text));
    assert!(pack.send.starts_with("You are an investigator"));
    // The app says how many statements to write, and drops hedged ones.
    let statements = &pack.statements_prompt;
    assert!(
        statements.contains("Always write as many as asked for") && !statements.contains("110")
    );
    for hedge in [
        "probably", "perhaps", "maybe", "may have", "might", "seems", "likely",
    ] {
        assert!(statements.contains(hedge), "{hedge}");
    }
    // Sensitive guesses about the owner: the dossier marks them; statements
    // stay plain for True or False.
    assert!(pack.send.contains("say plainly that it is a guess"));
    assert!(
        statements.contains("plain statement")
            && !statements.contains("say plainly that it is a guess")
    );
    // The dossier is a story: no labels, sources or spot table; and both
    // warn about default dates.
    assert!(
        pack.send
            .contains("Never write any of these labels in the file")
    );
    assert!(pack.send.contains("Do not cite sources") && !pack.send.contains("Spot names"));
    for text in [&pack.send, statements] {
        assert!(text.contains("round date"), "{text}");
    }
    // Both take nothing from one card or screenshot, nor a start from a first
    // photo; the dossier neither guesses employers nor looks again for someone
    // research did not find.
    for text in [&pack.send, statements] {
        assert!(text.contains("- One card, receipt, ticket"), "{text}");
        assert!(text.contains("regularly pictured from"), "{text}");
        assert!(text.contains("the owner was born into"), "{text}");
    }
    assert!(pack.send.contains("Never search a list of employers"));
    assert!(pack.send.contains("do not search for them again"));
    // Both say what the labels stand for, and who may be researched.
    for text in [&pack.send, statements] {
        assert!(text.contains("Only bank and card numbers"), "{text}");
        assert!(!text.contains("{{"), "{text}");
    }
    assert!(
        pack.send.contains("\"may be researched\"") && pack.send.contains("\"researched lightly\"")
    );
    // The legend says what labels stand for, on this Mac only.
    let legend = &pack.legend;
    let values = legend["values"].as_object().unwrap();
    assert!(!values.is_empty());
    for (label, entry) in values {
        assert!(
            label.starts_with("BANK-") || label.starts_with("CARD-"),
            "{label}"
        );
        assert!(
            pack.text.contains(label.as_str()),
            "{label} is not in the pack"
        );
        let value = entry["value"].as_str().unwrap();
        assert!(
            !pack.text.contains(value),
            "{label}'s value reached the pack"
        );
    }
    // People: the owner only. Everyone else is in the pack by name.
    let people = legend["people"].as_array().unwrap();
    assert_eq!(
        people,
        &[json!({"label": "Ada Quillfeather", "name": "Ada Quillfeather", "owner": true})]
    );
    let spots = legend["spots"].as_array().unwrap();
    assert!(spots.iter().any(|s| s["in_pack"] == true));
    assert_eq!(pack.stats["spots"].as_u64(), Some(spots.len() as u64));
    assert!(
        spots
            .iter()
            .all(|s| s["id"].as_str().unwrap().starts_with('S'))
    );
    // Google Maps is asked only about homes and workplaces.
    for asked in pack.buildings["spots"].as_array().unwrap() {
        assert!(
            spots
                .iter()
                .any(|s| s["id"] == asked["spot"] && (s["kind"] == "home" || s["kind"] == "work"))
        );
    }
}
