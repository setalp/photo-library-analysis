use super::*;

pub(super) fn add_activities(
    observations: &BTreeMap<String, Value>,
    people: &[scouting::Person],
    dates: &BTreeMap<String, String>,
    claims: &mut Vec<Claim>,
) {
    let face_to_person: BTreeMap<_, _> = people
        .iter()
        .flat_map(|p| p.faces.iter().map(move |f| (f.id.as_str(), p.id.as_str())))
        .collect();
    let themes: [(&str, &[&str]); 11] = [
        (
            "Time with animals",
            &[
                "petting a",
                "walking a dog",
                "holding a dog",
                "holding a cat",
            ],
        ),
        ("Reading", &["reading a book", "reading a newspaper"]),
        (
            "Photography",
            &[
                "taking a photograph",
                "taking photographs",
                "using a camera",
            ],
        ),
        ("Hiking", &["hiking", "trekking"]),
        ("Cycling", &["cycling", "riding a bicycle", "riding a bike"]),
        ("Swimming", &["swimming"]),
        (
            "Playing sport",
            &[
                "playing football",
                "playing soccer",
                "playing cricket",
                "playing tennis",
                "playing badminton",
                "playing basketball",
            ],
        ),
        (
            "Making music",
            &[
                "playing guitar",
                "playing the guitar",
                "playing piano",
                "playing the piano",
                "singing",
            ],
        ),
        ("Cooking", &["cooking", "preparing food", "stirring"]),
        (
            "Learning or teaching",
            &["teaching", "attending a class", "studying"],
        ),
        (
            "Celebration",
            &[
                "cutting a cake",
                "blowing out candles",
                "graduation ceremony",
                "wedding ceremony",
            ],
        ),
    ];
    let mut groups = BTreeMap::<(String, String), BTreeMap<String, String>>::new();
    for (source, value) in observations {
        let Ok(g) = serde_json::from_value::<Grounded>(value.clone()) else {
            continue;
        };
        if g.observation.medium != "photograph" || g.observation.layout != "single_scene" {
            continue;
        }
        let details = g
            .observation
            .visible
            .iter()
            .map(|r| (r.face_id.as_deref(), r.detail.as_str()))
            .chain(
                g.observation
                    .person_observations
                    .iter()
                    .flatten()
                    .map(|r| (Some(r.face_id.as_str()), r.action.as_str())),
            );
        for (face, detail) in details {
            let Some(person) = face.and_then(|f| face_to_person.get(f)) else {
                continue;
            };
            let text = detail.to_lowercase();
            for (theme, terms) in themes {
                if terms.iter().any(|term| text.contains(term))
                    && ![
                        "not ",
                        "appears to",
                        "possibly",
                        "poster",
                        "screen",
                        "background",
                        "watching",
                    ]
                    .iter()
                    .any(|s| text.contains(s))
                {
                    groups
                        .entry((person.to_string(), theme.into()))
                        .or_default()
                        .insert(source.clone(), detail.to_string());
                }
            }
        }
    }
    for ((person, theme), rows) in groups {
        let sources: Vec<_> = rows.keys().cloned().collect();
        let days: BTreeSet<_> = sources.iter().filter_map(|s| dates.get(s)).collect();
        let repeated = days.len() >= 2;
        let p = people.iter().find(|p| p.id == person).unwrap();
        let label = p.label.as_deref().unwrap_or("Unnamed person");
        let mut c = new_claim(
            if theme == "Celebration" {
                "life_events"
            } else {
                "activities"
            },
            vec![person],
            format!("{theme} · {label}"),
            format!(
                "Saved visual observations associate this person with {theme} in {} images across {} dated days. {}",
                sources.len(),
                days.len(),
                if repeated {
                    "This is a candidate recurring activity, not a personality trait."
                } else {
                    "A single occasion does not establish a lasting interest."
                }
            ),
            if repeated {
                "proposed interpretation"
            } else {
                "observed pattern"
            },
            sources,
            dates,
        );
        c.attribution="model-described action linked to a visible face; review source to confirm participation".into();
        c.predicate = theme.to_lowercase().replace(' ', "_");
        c.alternatives=vec!["A visual description or face match may be wrong. Attendance at an event does not establish the person's role in it.".into()];
        claims.push(c);
    }
}
