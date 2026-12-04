use super::*;

// Normalize common paraphrases, then retain open-ended actions and short user
// captions. The original sentence and its source survive normalization.
pub(super) fn topic(text: &str, caption: bool) -> Option<String> {
    let t = text.trim().trim_end_matches(['.', '!']).to_lowercase();
    if t.len() < 4
        || t.chars().count() > 88
        || t.contains(['@', '/', '\\', ':', '<', '>'])
        || t.chars().any(|c| c.is_ascii_digit())
        || [
            "not ",
            "possibly",
            "appears to",
            "background",
            "on screen",
            "screenshot",
            "phone number",
            "patient",
            "diagnos",
            "prescription",
            "digital camera",
            "camera phone",
            "shot on ",
            "auto-generated",
            "dcim",
            "default caption",
            "passport",
            "aadhaar",
            "address",
            "face id",
        ]
        .iter()
        .any(|s| t.contains(s))
    {
        return None;
    }
    for (label, terms) in [
        (
            "playing music",
            &[
                "playing the guitar",
                "playing guitar",
                "playing piano",
                "tocando la guitarra",
                "गिटार बजा",
            ][..],
        ),
        (
            "cycling",
            &["riding a bicycle", "riding a bike", "cycling", "ciclismo"][..],
        ),
        (
            "pottery",
            &[
                "throwing pottery",
                "shaping clay",
                "making pottery",
                "cerámica",
            ][..],
        ),
        ("cooking", &["cooking", "preparing food", "खाना बना"][..]),
        ("hiking", &["trekking", "hiking", "senderismo"][..]),
    ] {
        if terms.iter().any(|s| t.contains(s)) {
            return Some(label.into());
        }
    }
    if !caption
        && [
            "sitting",
            "standing",
            "looking",
            "smiling",
            "wearing",
            "posing",
            "leaning",
            "holding",
            "reaching",
            "facing",
            "walking",
            "lying",
            "pointing",
            "resting",
            "kneeling",
            "taking a selfie",
            "taking a mirror selfie",
            "unknown",
            "none",
            "unclear",
        ]
        .iter()
        .any(|s| t.starts_with(s))
    {
        return None;
    }
    let words = t
        .split_whitespace()
        .filter(|s| !matches!(*s, "a" | "an" | "the"))
        .collect::<Vec<_>>();
    (!words.is_empty() && words.len() <= 8).then(|| words.join(" "))
}
pub(super) fn add(
    ix: &Index,
    inv: &Inventory,
    ocr: &BTreeMap<String, Value>,
    claims: &[&Claim],
    out: &mut Vec<Claim>,
) {
    let mut rows = BTreeMap::<(Option<String>, String), BTreeMap<String, String>>::new();
    for (s, g) in &ix.scenes {
        if !ix.ordinary(s) {
            continue;
        }
        for r in g.observation.person_observations.iter().flatten() {
            if let (Some(p), Some(t)) = (ix.face_person.get(&r.face_id), topic(&r.action, false)) {
                rows.entry((Some(p.clone()), t))
                    .or_default()
                    .insert(s.clone(), r.action.clone());
            }
        }
    }
    for a in &inv.assets {
        if ix.restricted.contains(&a.id)
            || !ix.dates.contains_key(&a.id)
            || ix.scenes.contains_key(&a.id) && !ix.ordinary(&a.id)
        {
            continue;
        }
        for v in a
            .metadata
            .values
            .iter()
            .filter(|v| v.field == "description")
            .filter_map(|v| v.value.as_str())
        {
            if let Some(t) = topic(v, true) {
                rows.entry((None, t))
                    .or_default()
                    .insert(a.id.clone(), v.into());
            }
        }
    }
    recurring_subjects(ix, ocr, out);
    for ((person, label), sources) in rows {
        let ids = ix.independent(sources.keys().cloned());
        let days = ix.days(&ids);
        if days.len() < 2 {
            continue;
        }
        let name = person.as_ref().and_then(|p| ix.names.get(p));
        let title = format!(
            "{} · {label}",
            name.map(String::as_str).unwrap_or("Recurring caption")
        );
        let detail = if let Some(n) = name {
            format!(
                "{n} is pictured participating in this activity on {} separate dates.",
                days.len()
            )
        } else {
            format!(
                "Similar captions recur on {} dates. Their wording links these photos to a common topic.",
                days.len()
            )
        };
        let quote = &sources[ids.first().unwrap()];
        let mut evidence = vec![
            ix.sentence(
                format!(
                    "From {} to {}. One saved description reads “{quote}”.",
                    days.first().unwrap(),
                    days.last().unwrap()
                ),
                &ids,
            ),
            ix.sentence(
                "Source of the quoted description.".into(),
                &[ids.first().unwrap().clone()].into_iter().collect(),
            ),
        ];
        if person.is_some() {
            for (tag, label) in [
                ("home", "residential"),
                ("work", "work"),
                ("study", "education"),
                ("social", "social"),
            ] {
                let places: Sources = ids.iter().filter(|s| ix.clear(s, tag)).cloned().collect();
                let tagged = ix.days(&places).len();
                if tagged >= 2 {
                    evidence.push(ix.comparison(format!("The person is pictured doing this in {label} settings on {tagged} of {} checked activity dates.", days.len()), &ids, &places));
                }
            }
        }
        let named_activity = person.is_some();
        let mut finding = question(
            ComparisonSection::Interests,
            "activities",
            person.into_iter().collect(),
            title,
            detail,
            "The pattern describes photographed occasions. Frequency in everyday life and ownership remain open.",
            65 + days.len().min(10),
            evidence,
        );
        finding.context["comparison"] = json!({"kind":if named_activity {"named_activity"} else {"related_caption"},"activity_days":days.len()});
        out.push(finding);
    }
    for c in claims.iter().filter(|c| {
        c.predicate != KIND
            && (c.domain == "work_education"
                || c.predicate == "event"
                    && !claims.iter().any(|other| {
                        other.predicate == "stated_occasion" && other.source_ids == c.source_ids
                    })
                || c.review.is_some() && c.domain == "relationships")
    }) {
        if c.status == "unresolved" || c.source_ids.is_empty() {
            continue;
        }
        let ids = c.source_ids.iter().cloned().collect();
        let doc = !c.fact_ids.is_empty();
        out.push(question(
            ComparisonSection::Chapters,
            if doc { "life_events" } else { "relationships" },
            c.subjects.clone(),
            c.title.clone(),
            c.detail.clone(),
            if doc {
                "A record concerns its stated subject. An invitation alone records a planned event."
            } else {
                "The stated role applies within the period supplied."
            },
            92,
            vec![ix.sentence(format!("{} · {}", c.attribution, c.period), &ids)],
        ));
    }
}

fn recurring_subjects(ix: &Index, ocr: &BTreeMap<String, Value>, out: &mut Vec<Claim>) {
    let mut subjects = BTreeMap::<(String, String), BTreeMap<String, String>>::new();
    for (s, g) in &ix.scenes {
        if !ix.ordinary(s) || !ix.dates.contains_key(s) {
            continue;
        }
        let rows = &g.observation.visible;
        let mut counts = BTreeMap::<String, (usize, String)>::new();
        for v in rows {
            let name = v.subject.to_lowercase().replace('_', " ");
            let name = name.trim();
            if v.face_id.is_some()
                || name.len() < 3
                || name.len() > 35
                || !name.chars().all(|c| c.is_alphabetic() || c == ' ')
                || name.split_whitespace().any(|w| {
                    matches!(
                        w,
                        "person"
                            | "people"
                            | "man"
                            | "woman"
                            | "child"
                            | "face"
                            | "background"
                            | "foreground"
                            | "scene"
                            | "setting"
                            | "unspecified"
                            | "null"
                            | "unknown"
                            | "object"
                            | "structure"
                            | "body"
                            | "clothing"
                            | "wear"
                            | "hair"
                            | "wall"
                            | "walls"
                            | "floor"
                            | "room"
                            | "furniture"
                            | "sky"
                            | "building"
                            | "light"
                            | "table"
                            | "terrain"
                            | "window"
                            | "door"
                            | "ground"
                            | "ceiling"
                            | "tree"
                            | "vegetation"
                            | "text"
                            | "sign"
                            | "screen"
                            | "hand"
                            | "skin"
                            | "logo"
                            | "shirt"
                    )
                })
            {
                continue;
            }
            let lower = v.detail.to_lowercase();
            if [
                "not ",
                "in the background",
                "possibly",
                "printed",
                "pictured on",
                "portrait of",
                "on a screen",
            ]
            .iter()
            .any(|w| lower.contains(w))
            {
                continue;
            }
            let row = counts.entry(name.into()).or_insert((0, v.detail.clone()));
            row.0 += 1;
        }
        for (label, (n, quote)) in counts {
            let prominent = n >= 2 && n * 3 >= rows.len()
                || rows
                    .first()
                    .is_some_and(|r| r.subject.eq_ignore_ascii_case(&label))
                    && n * 2 >= rows.len();
            if prominent {
                subjects
                    .entry(("pictured subject".into(), label))
                    .or_default()
                    .insert(s.clone(), quote);
            }
        }
    }
    // Only expressly labeled, non-private project/community names. An organization
    // printed on a piece of paper is a mention, not a membership or a job.
    for (s, v) in ocr {
        if ix.restricted.contains(s) || !ix.dates.contains_key(s) {
            continue;
        }
        for r in v["ocr"].as_array().into_iter().flatten() {
            if r["confidence"].as_f64().unwrap_or(0.) < 0.8 {
                continue;
            }
            let Some((key, name)) = r["text"].as_str().and_then(|t| t.split_once([':', '：']))
            else {
                continue;
            };
            let kind = match key.trim().to_lowercase().as_str() {
                "project" | "proyecto" | "परियोजना" => "project",
                "club" | "team" | "क्लब" => "club or team",
                "organization" | "organisation" | "organización" => "organization",
                _ => continue,
            };
            let name = name.trim();
            if name.len() < 3
                || name.chars().count() > 50
                || !name
                    .chars()
                    .all(|c| c.is_alphabetic() || matches!(c, ' ' | '-' | '’' | '\''))
            {
                continue;
            }
            subjects
                .entry((kind.into(), name.to_lowercase()))
                .or_default()
                .insert(s.clone(), name.into());
        }
    }
    for ((kind, label), rows) in subjects {
        let ids = ix.independent(rows.keys().cloned());
        let days = ix.days(&ids);
        if days.len() < if kind == "pictured subject" { 3 } else { 2 } {
            continue;
        }
        let visual = kind == "pictured subject";
        let first = days.first().unwrap();
        let last = days.last().unwrap();
        let text = if visual {
            format!(
                "The saved scene descriptions repeatedly feature the subject “{label}” on {} separate dates, from {first} to {last}.",
                days.len()
            )
        } else {
            format!(
                "The {kind} name “{label}” appears in saved text on {} distinct capture dates, from {first} to {last}.",
                days.len()
            )
        };
        let mut ev = vec![ix.sentence(text, &ids)];
        let eg = ev[0].examples[0].clone();
        ev.push(ix.sentence(
            if visual {
                format!("One scene description reads “{}”", rows[&eg])
            } else {
                format!("The printed {kind} field reads “{}”", rows[&eg])
            },
            &[eg].into_iter().collect(),
        ));
        if visual {
            // Show independent scenes with their surroundings. Object frequency alone
            // cannot distinguish an interest from traffic or documentation.
            // Consider every checked single scene that actually describes this subject,
            // then diversify examples by action and setting before applying the limit.
            let mut candidates = Vec::new();
            for (id, g) in &ix.scenes {
                if !ix.ordinary(id) || !ix.dates.contains_key(id) {
                    continue;
                }
                let label_word = |s: &str| {
                    s.split(|c: char| !c.is_alphanumeric())
                        .any(|w| w.eq_ignore_ascii_case(&label))
                };
                let Some(subject) = g
                    .observation
                    .visible
                    .iter()
                    .find(|r| r.subject.eq_ignore_ascii_case(&label) || label_word(&r.detail))
                else {
                    continue;
                };
                let text = subject.detail.trim();
                if text.is_empty()
                    || ["printed", "on a screen", "photograph of", "no visible"]
                        .iter()
                        .any(|s| text.to_lowercase().contains(s))
                {
                    continue;
                }
                let setting = g
                    .observation
                    .visible
                    .iter()
                    .filter(|r| r.detail != text)
                    .map(|r| r.detail.as_str())
                    .next()
                    .unwrap_or("");
                let excerpt = format!("{text} {setting}");
                let features: BTreeSet<_> = excerpt
                    .split(|c: char| !c.is_alphabetic())
                    .filter(|s| s.len() >= 4)
                    .map(str::to_lowercase)
                    .collect();
                candidates.push((id, excerpt, features));
            }
            let mut seen = BTreeSet::new();
            let mut dates = Dates::new();
            for _ in 0..4 {
                let choice = candidates
                    .iter()
                    .enumerate()
                    .filter(|(_, (s, _, _))| !dates.contains(&ix.dates[*s]))
                    .max_by_key(|(_, (_, _, f))| {
                        (
                            f.difference(&seen).count().min(15),
                            std::cmp::Reverse(f.intersection(&seen).count()),
                        )
                    });
                let Some((index, _)) = choice else { break };
                let (source, excerpt, features) = candidates.swap_remove(index);
                dates.insert(ix.dates[source]);
                seen.extend(features);
                ev.push(ix.sentence(
                    format!("{}: {excerpt}", ix.dates[source]),
                    &[source.clone()].into_iter().collect(),
                ));
            }
        }
        let mut topic = question(
            ComparisonSection::Interests,
            "activities",
            vec![],
            format!(
                "{} · {label}",
                if visual {
                    "Recurring subject"
                } else {
                    "Recurring mention"
                }
            ),
            if visual {
                format!(
                    "The count covers dates when “{label}” was a prominent subject. The examples also draw on the wider set of checked photographs where it appears."
                )
            } else {
                format!("This {kind} is a recurring reference in the library.")
            },
            if visual {
                "The images alone leave ownership and personal involvement open."
            } else {
                "The text may refer to someone else’s work or affiliation."
            },
            55 + days.len().min(12),
            ev,
        );
        topic.context["comparison"] =
            json!({"kind":"recurring_subject","prominent_days":days.len()});
        out.push(topic);
    }
}
